use super::super::drupal::{self, DrupalProject};
use crate::php::{
    db::{FunctionContext, PhpDb, PhpExtension},
    names::NameContext,
    types::PhpType,
};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
use std::{collections::BTreeSet, path::Path, sync::Arc};
const HOOK: &str = "Drupal\\Core\\Hook\\Attribute\\Hook";
/// A loaded source-only project snapshot. Hook argument types are read live
/// from the semantic API-file model, including imports and authored PHPDoc.
pub struct DrupalContext {
    pub project: Arc<DrupalProject>,
}
impl DrupalContext {
    pub fn new(project: Arc<DrupalProject>) -> Self {
        Self { project }
    }
}
fn kind(n: &PhpSyntaxNode) -> Option<N> {
    n.kind().node()
}
fn value(node: &PhpSyntaxNode) -> Option<String> {
    crate::php::doctrine::dql::literal(node.text().to_string().trim()).map(|v| v.0)
}
fn attributes(
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
    method: &str,
    class_level: bool,
) -> Option<BTreeSet<String>> {
    let mut hooks = BTreeSet::new();
    for attr in node
        .children()
        .filter_map(ast::AttributeGroup::cast)
        .flat_map(|g| g.attributes().collect::<Vec<_>>())
    {
        let name = attr.name()?;
        let name =
            NameContext::at(root, name.text_range().start()).resolve_class_name(&name.text());
        if !name.eq_ignore_ascii_case(HOOK) {
            continue;
        }
        let args: Vec<_> = attr.args()?.args().collect();
        let mut hook = None;
        let mut target = None;
        for (i, arg) in args.iter().enumerate() {
            let named = arg.name().map(|n| n.name());
            let expr = arg.value()?;
            if named.as_deref() == Some("hook") || named.is_none() && i == 0 {
                hook = Some(value(expr.syntax())?);
            } else if named.as_deref() == Some("method") || named.is_none() && i == 1 {
                target = Some(value(expr.syntax())?);
            }
        }
        let target = target.unwrap_or_else(|| {
            if class_level {
                "__invoke".into()
            } else {
                method.into()
            }
        });
        if target.eq_ignore_ascii_case(method) {
            let hook = hook?;
            if hook.is_empty() || !hook.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            hooks.insert(hook);
        }
    }
    Some(hooks)
}
impl PhpExtension for DrupalContext {
    fn function_context(
        &self,
        db: &PhpDb,
        path: &Path,
        function: &PhpSyntaxNode,
    ) -> Option<FunctionContext> {
        if self.project.hooks.len() > 20000 || self.project.extensions.len() > 4096 {
            return None;
        }
        let parse = db.parse(path)?;
        let root = parse.syntax_node();
        let mut names = BTreeSet::new();
        if kind(function) == Some(N::FunctionDecl) {
            if path.file_name()?.to_str()?.ends_with(".api.php") {
                return None;
            }
            let module = drupal::module_of(path)?;
            if !self
                .project
                .extensions
                .iter()
                .any(|e| e.name == module && path.starts_with(&e.dir))
            {
                return None;
            }
            if !NameContext::at(&root, function.text_range().start())
                .namespace
                .is_empty()
            {
                return None;
            }
            let name = ast::FunctionDecl::cast(function.clone())?.name()?.name();
            names.insert(name.strip_prefix(&format!("{module}_"))?.to_string());
        } else if kind(function) == Some(N::MethodDecl) {
            if !path.starts_with(&self.project.root)
                && !self
                    .project
                    .extensions
                    .iter()
                    .any(|e| path.starts_with(&e.dir))
            {
                return None;
            }
            let method = function
                .children()
                .find(|n| kind(n) == Some(N::Identifier))?
                .text()
                .to_string();
            names.extend(attributes(&root, function, method.trim(), false)?);
            let class = function
                .ancestors()
                .skip(1)
                .find_map(ast::ClassLike::cast)?;
            names.extend(attributes(&root, class.syntax(), method.trim(), true)?);
        } else {
            return None;
        }
        if names.is_empty() || names.len() > 16 {
            return None;
        }
        let mut facts: Option<Vec<Option<PhpType>>> = None;
        for name in names {
            let mut exact: Vec<_> = self
                .project
                .hooks
                .iter()
                .filter(|h| h.name == name)
                .map(|h| (h.name.clone(), h.path.clone()))
                .collect();
            let api_name = format!("hook_{name}");
            let indexed = db.source().function_files(&api_name);
            if indexed.len() > 256 {
                return None;
            }
            // An index update can reveal a new exact API contract before the
            // background project metadata refresh. Read its real source model.
            for path in indexed {
                if !path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".api.php"))
                    || (!path.starts_with(&self.project.root)
                        && !self
                            .project
                            .extensions
                            .iter()
                            .any(|e| path.starts_with(&e.dir)))
                {
                    continue;
                }
                // A Composer path repository (vendor/drupal/core ->
                // ../../core) indexes the same API file twice; identical
                // text under another path is that file, not a second contract.
                let same_file = |existing: &Path| {
                    existing == path
                        || db
                            .text(existing)
                            .zip(db.text(&path))
                            .is_some_and(|(a, b)| a == b)
                };
                if !exact.iter().any(|(_, existing)| same_file(existing)) {
                    exact.push((name.clone(), path));
                }
            }
            let matching = if exact.is_empty() {
                self.project
                    .hooks
                    .iter()
                    .filter(|h| h.matches(&name))
                    .map(|h| (h.name.clone(), h.path.clone()))
                    .collect()
            } else {
                exact
            };
            if matching.len() != 1 {
                return None;
            }
            let (name, path) = &matching[0];
            if !path.file_name()?.to_str()?.ends_with(".api.php") {
                return None;
            }
            let model = db.file_model(path)?;
            let api_name = format!("hook_{name}");
            let functions: Vec<_> = model
                .functions
                .iter()
                .filter(|f| f.fqn.eq_ignore_ascii_case(&api_name))
                .collect();
            if functions.len() != 1 || functions[0].params.len() > 256 {
                return None;
            }
            let params: Vec<_> = functions[0]
                .params
                .iter()
                .map(|p| {
                    if p.ty == PhpType::Mixed {
                        None
                    } else {
                        Some(p.ty.clone())
                    }
                })
                .collect();
            if facts.as_ref().is_some_and(|existing| existing != &params) {
                return None;
            }
            facts = Some(params);
        }
        Some(FunctionContext {
            this_type: None,
            parameters: facts?,
            ..Default::default()
        })
    }
    fn stamp(&self) -> u64 {
        Arc::as_ptr(&self.project) as usize as u64
    }
}
