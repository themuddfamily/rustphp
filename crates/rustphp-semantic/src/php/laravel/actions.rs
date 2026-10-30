//! Native controller-array action intelligence, separate from route-name keys.
//! Laravel UrlGenerator::formatAction prefixes array actions with '\\' and joins
//! their VALUES in insertion order. String class names are runtime FQNs; only
//! Foo::class is resolved through PHP namespace/use rules.
//! https://laravel.com/docs/12.x/urls#urls-for-controller-actions
//! https://github.com/laravel/framework/blob/12.x/src/Illuminate/Routing/UrlGenerator.php
use super::{Route, Toks};
use crate::php::{
    db::{SymbolKind, SymbolScope},
    model::{ClassInfo, ClassKind, Location, Visibility},
    names::{compact_text, NameContext, NameRole},
    query, MemberKind, PhpDb, PhpType,
};
use rustphp_core::{CancellationToken, TextRange, TextSize};
use rustphp_syntax::php::{
    ast::{self, Expr, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionSlot {
    Controller,
    Method { controller: String },
}
#[derive(Clone, Debug)]
pub struct ActionContext {
    pub slot: ActionSlot,
    pub value: String,
    pub range: TextRange,
    pub prefix: String,
    path: PathBuf,
    source: Arc<str>,
    suffix: String,
    method: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionTarget {
    pub name: String,
    pub insert: String,
    pub detail: String,
    pub location: Location,
    pub registered: bool,
}
/// One request's native DB and actual registered/configured metadata. No query
/// mutates the DB or executes Laravel, routes, autoloaders, or application code.
pub struct ActionProject<'a> {
    pub db: &'a PhpDb,
    pub routes: &'a [Route],
    pub facade_aliases: &'a BTreeMap<String, String>,
    pub source_paths: &'a [PathBuf],
    pub cancellation: Option<&'a CancellationToken>,
}
impl ActionProject<'_> {
    fn cancelled(&self) -> bool {
        self.cancellation.is_some_and(|c| c.is_cancelled())
    }
    pub fn context(&self, path: &Path, offset: TextSize) -> Option<ActionContext> {
        if self.cancelled() {
            return None;
        }
        let source = self.db.text(path)?;
        if source.len() > 2 * 1024 * 1024 || usize::from(offset) > source.len() {
            return None;
        }
        let toks = Toks::new(&source);
        let (i, value, range) = (0..toks.len()).find_map(|i| {
            let (v, r) = toks.string(i)?;
            (r.start() <= offset && offset <= r.end()).then_some((i, v, r))
        })?;
        let mut repaired = None;
        let mut text = source.as_ref();
        if !super::is_closed_string(toks.text(i)) {
            if usize::from(offset) != source.len() || toks.range(i).end() != offset {
                return None;
            }
            let quote = toks.text(i).chars().next()?;
            repaired = Some(format!("{source}{quote}]);"));
            text = repaired.as_ref()?.as_str();
        }
        let root = if repaired.is_some() {
            rustphp_syntax::php::parse(text).syntax_node()
        } else {
            self.db.parse(path)?.syntax_node()
        };
        let token = root.token_at_offset(range.start()).right_biased()?;
        let item = token.parent()?.ancestors().find_map(ast::ArrayItem::cast)?;
        let array = item.syntax().parent().and_then(ast::ArrayExpr::cast)?;
        let arg = array.syntax().ancestors().find_map(ast::Arg::cast)?;
        if unwrap(arg.value()?.syntax()).text_range() != array.syntax().text_range() {
            return None;
        }
        let arglist = arg.syntax().parent().and_then(ast::ArgList::cast)?;
        if arglist.is_first_class_callable() || arglist.is_partial_application() {
            return None;
        }
        let call = arglist.syntax().parent()?;
        let names = NameContext::at(&root, call.text_range().start());
        let params = framework_call(self, path, &call, &names)?;
        let args: Vec<_> = arglist.args().collect();
        if args.iter().any(|a| a.is_spread()) {
            return None;
        }
        let mut selected = None;
        let mut used = BTreeSet::new();
        let mut positional = 0;
        let mut named = false;
        for a in &args {
            let index = if let Some(name) = a.name() {
                named = true;
                params.iter().position(|p| *p == name.name())?
            } else {
                if named {
                    return None;
                }
                let n = positional;
                positional += 1;
                n
            };
            if index >= params.len() || !used.insert(index) {
                return None;
            }
            if a.syntax().text_range() == arg.syntax().text_range() {
                selected = Some(index);
            }
        }
        if selected != Some(0) {
            return None;
        }
        let values = tuple_values(&array)?;
        let selected_value = item.value()?;
        let index = values.iter().position(|v| {
            v.syntax()
                .text_range()
                .contains_range(selected_value.syntax().text_range())
        })?;
        if index > 1 {
            return None;
        }
        // The literal must be the whole tuple value, not part of concatenation.
        let expr = unwrap(values[index].syntax());
        if !matches!(expr.kind().node(), Some(N::Literal))
            || !expr.text_range().contains_range(toks.range(i))
        {
            return None;
        }
        let method = if index == 0 && values.len() == 2 {
            Some(crate::php::types::decode_string(&compact_text(
                values[1].syntax(),
            ))?)
        } else {
            None
        };
        let slot = if index == 0 {
            ActionSlot::Controller
        } else {
            ActionSlot::Method {
                controller: controller(self, path, &values[0], &names)?,
            }
        };
        let value = crate::php::types::decode_string(toks.text(i)).unwrap_or(value);
        let from = usize::from(range.start());
        let mut prefix = super::unquote(
            source.get(from..usize::from(offset))?,
            toks.text(i).chars().next()?,
        );
        if offset == range.end() {
            prefix = value.clone();
        }
        let suffix = super::unquote(
            source.get(usize::from(offset)..usize::from(range.end()))?,
            toks.text(i).chars().next()?,
        );
        let _ = repaired; // private recovery never changes the captured/editor DB.
        Some(ActionContext {
            slot,
            value,
            range,
            prefix,
            path: path.to_owned(),
            source,
            suffix,
            method,
        })
    }
    pub fn complete(&self, context: &ActionContext) -> Vec<ActionTarget> {
        if self.cancelled()
            || self
                .db
                .text(&context.path)
                .is_none_or(|s| s.as_ref() != context.source.as_ref())
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        match &context.slot {
            ActionSlot::Method { controller } => {
                let Some(class) = unique_class(self.db, controller) else {
                    return out;
                };
                for member in self.db.members(&class.self_type()).into_iter().take(2048) {
                    if self.cancelled() {
                        return Vec::new();
                    }
                    let Some(method) = &member.method else {
                        continue;
                    };
                    if member.kind != MemberKind::Method
                        || member.magic
                        || member.visibility != Visibility::Public
                        || method.is_abstract
                        || member.name.starts_with("__")
                            && !member.name.eq_ignore_ascii_case("__invoke")
                    {
                        continue;
                    }
                    if physical_method(self.db, &class, &member.name, &mut BTreeSet::new(), 0)
                        .as_ref()
                        != Some(&member.location)
                    {
                        continue;
                    }
                    if !member
                        .name
                        .to_ascii_lowercase()
                        .starts_with(&context.prefix.to_ascii_lowercase())
                    {
                        continue;
                    }
                    let registered = self.routes.iter().any(|r| {
                        r.controller.as_ref().is_some_and(|(c, m)| {
                            c.eq_ignore_ascii_case(controller)
                                && m.eq_ignore_ascii_case(&member.name)
                        })
                    });
                    out.push(ActionTarget {
                        name: member.name.clone(),
                        insert: member.name.clone(),
                        detail: format!(
                            "{}::{}{}",
                            member.class.fqn,
                            member.name,
                            route_detail(self.routes, controller, Some(&member.name))
                        ),
                        location: member.location,
                        registered,
                    });
                }
            }
            ActionSlot::Controller => {
                let mut classes: BTreeSet<String> = self
                    .routes
                    .iter()
                    .filter_map(|r| r.controller.as_ref().map(|(c, _)| c.clone()))
                    .collect();
                classes.extend(
                    self.db
                        .source()
                        .symbols("", 4096)
                        .into_iter()
                        .filter(|s| s.kind == SymbolKind::Class)
                        .map(|s| s.fqn),
                );
                for path in self.source_paths.iter().take(128) {
                    if let Some(model) = self.db.file_model(path) {
                        classes.extend(
                            model
                                .classes
                                .iter()
                                .filter(|c| c.kind == ClassKind::Class)
                                .map(|c| c.fqn.clone()),
                        );
                    }
                }
                let mut classes: Vec<_> = classes.into_iter().collect();
                classes.sort_by_key(|fqn| {
                    (
                        !self.routes.iter().any(|r| {
                            r.controller
                                .as_ref()
                                .is_some_and(|(c, _)| c.eq_ignore_ascii_case(fqn))
                        }),
                        fqn.clone(),
                    )
                });
                for fqn in classes {
                    if self.cancelled() {
                        return Vec::new();
                    }
                    if !fqn.to_ascii_lowercase().starts_with(
                        context
                            .prefix
                            .trim_start_matches('\\')
                            .to_ascii_lowercase()
                            .as_str(),
                    ) {
                        continue;
                    }
                    let Some(class) = unique_class(self.db, &fqn)
                        .filter(|c| c.kind == ClassKind::Class && !c.is_abstract)
                    else {
                        continue;
                    };
                    if let Some(method) = context.method.as_ref().filter(|m| !m.is_empty()) {
                        let Some(member) =
                            self.db
                                .member(&class.self_type(), MemberKind::Method, method)
                        else {
                            continue;
                        };
                        if member.magic
                            || member.visibility != Visibility::Public
                            || member.method.as_ref().is_none_or(|m| m.is_abstract)
                            || physical_method(self.db, &class, method, &mut BTreeSet::new(), 0)
                                .as_ref()
                                != Some(&member.location)
                        {
                            continue;
                        }
                    }
                    let registered = self.routes.iter().any(|r| {
                        r.controller
                            .as_ref()
                            .is_some_and(|(c, _)| c.eq_ignore_ascii_case(&fqn))
                    });
                    out.push(ActionTarget {
                        name: fqn.clone(),
                        insert: fqn.replace('\\', "\\\\"),
                        detail: format!("{}{}", fqn, route_detail(self.routes, &fqn, None)),
                        location: class.location.clone(),
                        registered,
                    });
                    if out.len() >= 500 {
                        break;
                    }
                }
            }
        }
        out.retain_mut(|target| {
            if context.suffix.is_empty() {
                return true;
            }
            let Some(prefix) = target.name.strip_suffix(&context.suffix) else {
                return false;
            };
            target.insert = if matches!(context.slot, ActionSlot::Controller) {
                prefix.replace('\\', "\\\\")
            } else {
                prefix.to_owned()
            };
            true
        });
        out.sort_by(|a, b| (!a.registered, &a.name).cmp(&(!b.registered, &b.name)));
        out.truncate(500);
        out
    }
    pub fn resolve(&self, context: &ActionContext) -> Option<Location> {
        let mut exact = context.clone();
        exact.prefix = context.value.clone();
        let candidates: Vec<_> = self
            .complete(&exact)
            .into_iter()
            .filter(|c| {
                c.name
                    .eq_ignore_ascii_case(context.value.trim_start_matches('\\'))
            })
            .collect();
        (candidates.len() == 1).then(|| candidates[0].location.clone())
    }
}
fn unique_class(db: &PhpDb, name: &str) -> Option<Arc<ClassInfo>> {
    let class = db.class(name)?;
    if db
        .class_declaration_files(name)
        .iter()
        .any(|p| p != &class.location.path)
    {
        return None;
    }
    let model = db.file_model(&class.location.path)?;
    (model
        .classes
        .iter()
        .filter(|c| c.fqn.eq_ignore_ascii_case(name))
        .count()
        == 1)
        .then_some(class)
}
fn unwrap(node: &PhpSyntaxNode) -> PhpSyntaxNode {
    let mut out = node.clone();
    while out.kind().node() == Some(N::ParenExpr) {
        let Some(child) = out.first_child() else {
            break;
        };
        out = child;
    }
    out
}
fn tuple_values(array: &ast::ArrayExpr) -> Option<Vec<Expr>> {
    let items: Vec<_> = array.items().collect();
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut next = 0i64;
    let mut out = Vec::new();
    for item in items {
        let text = compact_text(item.syntax());
        if text.contains("...") || text.starts_with('&') {
            return None;
        }
        let key = if let Some(key) = item.key() {
            let raw = compact_text(key.syntax());
            if let Some(n) = crate::php::types::parse_integer(&raw) {
                if n == i64::MAX {
                    return None;
                }
                next = next.max(n + 1);
                n.to_string()
            } else {
                let text = crate::php::types::decode_string(&raw)?;
                let key = crate::php::types::array_key(&PhpType::StringLiteral(text))?;
                if let Some(n) = crate::php::types::parse_integer(&key) {
                    if n == i64::MAX {
                        return None;
                    }
                    next = next.max(n + 1);
                }
                key
            }
        } else {
            let key = next.to_string();
            next = next.checked_add(1)?;
            key
        };
        if !seen.insert(key) {
            return None;
        }
        out.push(item.value()?);
    }
    Some(out)
}
fn controller(
    project: &ActionProject<'_>,
    path: &Path,
    expr: &Expr,
    names: &NameContext,
) -> Option<String> {
    let node = unwrap(expr.syntax());
    let written = if let Some(fetch) = ast::ClassConstFetch::cast(node.clone()) {
        if !fetch.name()?.name().eq_ignore_ascii_case("class") {
            return None;
        }
        let class = fetch.class()?;
        if class.kind().node() != Some(N::Name) {
            return None;
        }
        let raw = compact_text(&class);
        match raw.to_ascii_lowercase().as_str() {
            "self" => query::enclosing_class(project.db, path, &class)?
                .fqn
                .clone(),
            "parent" => query::enclosing_class(project.db, path, &class)?
                .parent
                .clone()?,
            "static" => {
                let class = query::enclosing_class(project.db, path, &class)?;
                if !class.is_final {
                    return None;
                }
                class.fqn.clone()
            }
            _ => names.resolve_class_name(&raw),
        }
    } else {
        crate::php::types::decode_string(&compact_text(&node))?
            .trim_start_matches('\\')
            .to_owned()
    };
    unique_class(project.db, &written).map(|c| c.fqn.clone())
}
fn helper(db: &PhpDb, names: &NameContext, written: &str, expected: &str) -> bool {
    for candidate in names.resolve_function_or_constant(written, NameRole::Function) {
        if let Some(function) = db.function(&candidate) {
            return function.fqn.eq_ignore_ascii_case(expected)
                && db
                    .source()
                    .origin(&function.location.path)
                    .is_some_and(|s| s != SymbolScope::Project)
                && db
                    .source()
                    .function_files(&candidate)
                    .iter()
                    .all(|p| p == &function.location.path);
        }
        if candidate.eq_ignore_ascii_case(expected) {
            return true;
        }
    }
    false
}
fn framework_call(
    project: &ActionProject<'_>,
    path: &Path,
    node: &PhpSyntaxNode,
    names: &NameContext,
) -> Option<Vec<&'static str>> {
    match node.kind().node()? {
        N::FuncCall => {
            let call = ast::FuncCall::cast(node.clone())?;
            let name = compact_text(call.name()?.syntax());
            helper(project.db, names, &name, "action").then_some(vec![
                "name",
                "parameters",
                "absolute",
            ])
        }
        N::StaticCall => {
            let call = ast::StaticCall::cast(node.clone())?;
            if !call.name()?.name().eq_ignore_ascii_case("action") {
                return None;
            }
            let class = call.class()?;
            if class.kind().node() != Some(N::Name) {
                return None;
            }
            let mut fqn = names.resolve_class_name(&compact_text(&class));
            if project.db.class(&fqn).is_none() {
                if let Some(alias) = project.facade_aliases.get(&fqn) {
                    fqn = alias.clone();
                }
            }
            if project.db.class(&fqn).is_some_and(|c| {
                project.db.source().origin(&c.location.path) == Some(SymbolScope::Project)
            }) {
                return None;
            }
            if fqn.eq_ignore_ascii_case("Illuminate\\Support\\Facades\\URL") {
                Some(vec!["action", "parameters", "absolute"])
            } else if fqn.eq_ignore_ascii_case("Illuminate\\Support\\Facades\\Redirect") {
                Some(vec!["action", "parameters", "status", "headers"])
            } else {
                None
            }
        }
        N::MethodCall => {
            let call = ast::MethodCall::cast(node.clone())?;
            if !call.name()?.name().eq_ignore_ascii_case("action") {
                return None;
            }
            let receiver = call.object()?;
            if let Some(factory) = ast::FuncCall::cast(receiver.syntax().clone()) {
                if factory.args()?.args().next().is_some() {
                    return None;
                }
                let name = compact_text(factory.name()?.syntax());
                if helper(project.db, names, &name, "redirect") {
                    return Some(vec!["action", "parameters", "status", "headers"]);
                }
                if helper(project.db, names, &name, "url") {
                    return Some(vec!["action", "parameters", "absolute"]);
                }
            }
            let parsed = project.db.parse(path)?;
            let unit = query::unit_at(
                project.db,
                path,
                &parsed.syntax_node(),
                receiver.syntax().text_range().start(),
            );
            let ty = unit.types.type_of(receiver.syntax())?;
            let PhpType::Named { fqn, .. } = ty else {
                return None;
            };
            unique_class(project.db, fqn)?;
            let member = project.db.member(ty, MemberKind::Method, "action")?;
            if member.magic
                || member.visibility != Visibility::Public
                || project.db.source().origin(&member.class.location.path)
                    == Some(SymbolScope::Project)
            {
                return None;
            }
            if member
                .class
                .fqn
                .eq_ignore_ascii_case("Illuminate\\Routing\\UrlGenerator")
            {
                Some(vec!["action", "parameters", "absolute"])
            } else if member
                .class
                .fqn
                .eq_ignore_ascii_case("Illuminate\\Routing\\Redirector")
            {
                Some(vec!["action", "parameters", "status", "headers"])
            } else {
                None
            }
        }
        _ => None,
    }
}
fn route_detail(routes: &[Route], class: &str, method: Option<&str>) -> String {
    routes
        .iter()
        .find(|r| {
            r.controller.as_ref().is_some_and(|(c, m)| {
                c.eq_ignore_ascii_case(class)
                    && method.is_none_or(|method| m.eq_ignore_ascii_case(method))
            })
        })
        .map_or(String::new(), |r| {
            format!(" · {} /{}", r.methods.join("|"), r.uri)
        })
}
#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;

/// Native member lists serve completion even for incomplete/errorful programs.
/// Navigation additionally needs one physical trait/parent export, never the
/// first of conflicting traits. Adaptations retain the backing declaration.
pub(crate) fn physical_method(
    db: &PhpDb,
    class: &ClassInfo,
    name: &str,
    visiting: &mut BTreeSet<String>,
    depth: usize,
) -> Option<Location> {
    physical_export(db, class, name, visiting, depth)
        .ok()
        .flatten()
}
fn physical_export(
    db: &PhpDb,
    class: &ClassInfo,
    name: &str,
    visiting: &mut BTreeSet<String>,
    depth: usize,
) -> Result<Option<Location>, ()> {
    if depth > 32
        || class.traits.len() > 128
        || class.trait_aliases.len() > 128
        || !visiting.insert(class.fqn.to_ascii_lowercase())
    {
        return Err(());
    }
    let result = (|| {
        let own: Vec<_> = class
            .methods
            .iter()
            .filter(|m| !m.magic && m.name.eq_ignore_ascii_case(name))
            .collect();
        if !own.is_empty() {
            return if own.len() == 1 {
                Ok(Some(own[0].location.clone()))
            } else {
                Err(())
            };
        }
        let suppressed = |trait_name: &str, method: &str| {
            class.trait_precedences.iter().any(|p| {
                p.method.eq_ignore_ascii_case(method)
                    && p.use_traits
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(trait_name))
                    && p.instead_of
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(trait_name))
            })
        };
        let mut candidates = Vec::new();
        for alias in class.trait_aliases.iter().filter(|a| {
            a.alias
                .as_ref()
                .is_some_and(|a| a.eq_ignore_ascii_case(name))
        }) {
            let mut found = false;
            for fqn in &class.traits {
                if !alias.use_traits.iter().any(|t| t.eq_ignore_ascii_case(fqn))
                    || alias
                        .trait_fqn
                        .as_ref()
                        .is_some_and(|t| !t.eq_ignore_ascii_case(fqn))
                    || alias.trait_fqn.is_none() && suppressed(fqn, &alias.method)
                {
                    continue;
                }
                let trait_ = unique_class(db, fqn).ok_or(())?;
                if let Some(location) =
                    physical_export(db, &trait_, &alias.method, visiting, depth + 1)?
                {
                    found = true;
                    candidates.push(location);
                }
            }
            if !found {
                return Err(());
            }
        }
        for fqn in &class.traits {
            if suppressed(fqn, name) {
                continue;
            }
            let trait_ = unique_class(db, fqn).ok_or(())?;
            if let Some(location) = physical_export(db, &trait_, name, visiting, depth + 1)? {
                candidates.push(location);
            }
        }
        candidates.sort_by(|a, b| (&a.path, a.range.start()).cmp(&(&b.path, b.range.start())));
        candidates.dedup();
        if !candidates.is_empty() {
            return if candidates.len() == 1 {
                Ok(Some(candidates.remove(0)))
            } else {
                Err(())
            };
        }
        let Some(parent) = &class.parent else {
            return Ok(None);
        };
        let parent = unique_class(db, parent).ok_or(())?;
        physical_export(db, &parent, name, visiting, depth + 1)
    })();
    visiting.remove(&class.fqn.to_ascii_lowercase());
    result
}
