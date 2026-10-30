//! Captured PHP/Blade workspace for occurrences and checked Rename. Wrappers
//! live only in a private semantic database; every returned edit uses host bytes.
use super::{
    occurrences::{self, Occurrence, Search, Symbol},
    rename::{self, RenameOptions, RenameTarget},
    FileOp, PhpRefactoring, PhpWorkspace, Psr4Root,
};
use rustphp_core::{CancellationToken, TextRange, TextSize};
use rustphp_semantic::php::{db::PhpExtension, PhpDb};
use rustphp_syntax::blade::php::Projection;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};
fn explicit_alias(
    root: &rustphp_syntax::php::PhpSyntaxNode,
    offset: TextSize,
    name: &str,
    role: rustphp_syntax::php::ast::UseKind,
) -> bool {
    use rustphp_syntax::php::{
        ast::{self, PhpAstNode},
        PhpNodeKind as N,
    };
    fn walk(
        list: &rustphp_syntax::php::PhpSyntaxNode,
        offset: TextSize,
        role: ast::UseKind,
        aliases: &mut std::collections::BTreeSet<String>,
    ) {
        for node in list.children() {
            if node.text_range().start() > offset {
                break;
            }
            match node.kind().node() {
                Some(N::NamespaceDecl) => {
                    if let Some(body) = node
                        .children()
                        .find(|child| child.kind().node() == Some(N::Block))
                    {
                        if body.text_range().contains_inclusive(offset) {
                            aliases.clear();
                            walk(&body, offset, role, aliases);
                            return;
                        }
                    } else {
                        aliases.clear();
                    }
                }
                Some(N::UseDecl) => {
                    let Some(decl) = ast::UseDecl::cast(node) else {
                        continue;
                    };
                    let clauses: Vec<_> = decl
                        .clauses()
                        .chain(
                            decl.groups()
                                .flat_map(|group| group.clauses().collect::<Vec<_>>()),
                        )
                        .collect();
                    for clause in clauses {
                        if clause.own_kind().unwrap_or(decl.kind()) != role {
                            continue;
                        }
                        if let Some(alias) = clause.alias() {
                            let name = alias.name();
                            aliases.insert(if role == ast::UseKind::Const {
                                name
                            } else {
                                name.to_ascii_lowercase()
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut aliases = std::collections::BTreeSet::new();
    walk(root, offset, role, &mut aliases);
    aliases.contains(&if role == ast::UseKind::Const {
        name.to_string()
    } else {
        name.to_ascii_lowercase()
    })
}

pub struct Workspace {
    pub db: PhpDb,
    pub files: Vec<PathBuf>,
    roots: Vec<Psr4Root>,
    pub inputs: BTreeMap<PathBuf, Option<String>>,
    pub projections: BTreeMap<PathBuf, Projection>,
}
pub struct CheckedRename {
    pub plan: PhpRefactoring,
    pub inputs: BTreeMap<PathBuf, Option<String>>,
}
impl Workspace {
    pub fn capture(
        ws: &PhpWorkspace,
        overlays: &[(PathBuf, String)],
        extensions: Vec<Arc<dyn PhpExtension>>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Self, String> {
        Self::capture_with_directives(ws, overlays, extensions, &[], cancel)
    }
    pub fn capture_with_directives(
        ws: &PhpWorkspace,
        overlays: &[(PathBuf, String)],
        extensions: Vec<Arc<dyn PhpExtension>>,
        custom: &[rustphp_syntax::blade::CustomDirective],
        cancel: Option<&CancellationToken>,
    ) -> Result<Self, String> {
        rustphp_syntax::blade::validate_directives(custom)?;
        let db = PhpDb::new(ws.db.source().clone());
        for extension in extensions {
            db.add_extension(extension);
        }
        let mut files = ws.files.to_vec();
        for (path, _) in overlays {
            if !files.contains(path) {
                files.push(path.clone());
            }
        }
        files.sort();
        files.dedup();
        let mut inputs = BTreeMap::new();
        let mut projections = BTreeMap::new();
        for path in &files {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err("Blade workspace capture cancelled".into());
            }
            let text = overlays
                .iter()
                .find(|(file, _)| file == path)
                .map(|(_, text)| text.clone())
                .or_else(|| ws.db.text(path).map(|text| text.to_string()))
                .ok_or_else(|| {
                    format!("Cannot capture {} for PHP/Blade references", path.display())
                })?;
            inputs.insert(path.clone(), Some(text.clone()));
            if path.to_string_lossy().ends_with(".blade.php") {
                let projection = rustphp_syntax::blade::php::project_with(&text, custom, cancel)
                    .ok_or_else(|| {
                        format!(
                            "Cannot safely project {} for Rename/references",
                            path.display()
                        )
                    })?;
                db.set_overlay(path, &projection.text);
                projections.insert(path.clone(), projection);
            } else {
                db.set_overlay(path, &text);
            }
        }
        Ok(Self {
            db,
            files,
            roots: ws.roots.to_vec(),
            inputs,
            projections,
        })
    }
    pub fn ws(&self) -> PhpWorkspace<'_> {
        PhpWorkspace {
            db: &self.db,
            files: &self.files,
            roots: &self.roots,
        }
    }
    pub fn offset(&self, path: &Path, host: TextSize) -> Option<TextSize> {
        match self.projections.get(path) {
            Some(projection) => projection.host_to_php(host),
            None => Some(host),
        }
    }
    pub fn range(&self, path: &Path, php: TextRange) -> Option<TextRange> {
        match self.projections.get(path) {
            Some(projection) => projection
                .service_binding(php)
                .map(|binding| binding.host)
                .or_else(|| projection.host_range(php)),
            None => Some(php),
        }
    }
    pub fn doc_source(&self, path: &Path, host: TextRange) -> bool {
        let Some(projection) = self.projections.get(path) else {
            return false;
        };
        let Some(at) = projection.host_to_php(host.start()) else {
            return false;
        };
        self.db
            .parse(path)
            .and_then(|parse| {
                rustphp_syntax::php::query::significant_token_at(&parse.syntax_node(), at)
            })
            .is_some_and(|token| {
                token.kind().token() == Some(rustphp_syntax::php::PhpTokenKind::DocComment)
            })
    }
    /// Variable scope identities span generated delimiters. Expose their host
    /// envelope, not the generated PHP offsets; actual edits remain strict.
    pub fn host_symbol(&self, mut symbol: Symbol) -> Option<Symbol> {
        if let Symbol::Variable {
            path,
            scopes,
            param_of,
            ..
        } = &mut symbol
        {
            if let Some(projection) = self.projections.get(path) {
                for scope in scopes {
                    if scope.start() == TextSize::new(0)
                        && usize::from(scope.end()) == projection.text.len()
                    {
                        let length = self
                            .inputs
                            .get(path)
                            .and_then(|text| text.as_ref())
                            .map(String::len)?;
                        *scope = TextRange::new(TextSize::new(0), TextSize::new(length as u32));
                        continue;
                    }
                    let spans: Vec<_> = projection
                        .segments
                        .iter()
                        .filter_map(|segment| {
                            let start = scope.start().max(segment.php.start());
                            let end = scope.end().min(segment.php.end());
                            (start < end).then(|| {
                                TextRange::new(
                                    segment.host.start() + (start - segment.php.start()),
                                    segment.host.start() + (end - segment.php.start()),
                                )
                            })
                        })
                        .collect();
                    let start = spans.iter().map(|range| range.start()).min()?;
                    let end = spans.iter().map(|range| range.end()).max()?;
                    *scope = TextRange::new(start, end);
                }
            }
            if let Some(owner) = param_of.take() {
                *param_of = Some(Box::new(self.host_symbol(*owner)?));
            }
        }
        Some(symbol)
    }
    pub fn target(&self, path: &Path, host: TextSize) -> Result<RenameTarget, String> {
        let at = self
            .offset(path, host)
            .ok_or("Select a copied PHP symbol inside Blade")?;
        let mut target = rename::rename_target(&self.ws(), path, at)
            .ok_or("Nothing renameable at this PHP/Blade position")?;
        target.symbol = self
            .host_symbol(target.symbol)
            .ok_or("The variable scope has no original Blade source")?;
        Ok(target)
    }
    /// Alias/self references belong in Find Usages, but must not be renamed:
    /// changing the import's target preserves its explicitly chosen alias.
    pub fn alias_occurrences(&self, symbol: &Symbol) -> Vec<Occurrence> {
        use rustphp_semantic::php::Resolved;
        let target = match symbol {
            Symbol::Class { fqn } | Symbol::Function { fqn } | Symbol::Constant { fqn } => fqn,
            _ => return Vec::new(),
        };
        let short = target.rsplit('\\').next().unwrap_or(target);
        let mut out = Vec::new();
        for path in &self.files {
            let Some(parse) = self.db.parse(path) else {
                continue;
            };
            for node in parse
                .syntax_node()
                .descendants()
                .filter(|node| node.kind().node() == Some(rustphp_syntax::php::PhpNodeKind::Name))
            {
                let Some(token) = rustphp_syntax::php::ast::significant_tokens(&node).last() else {
                    continue;
                };
                let last = token.text().rsplit('\\').next().unwrap_or(token.text());
                if if matches!(symbol, Symbol::Constant { .. }) {
                    last == short
                } else {
                    last.eq_ignore_ascii_case(short)
                } {
                    continue;
                }
                let matches = match (
                    symbol,
                    rustphp_semantic::php::resolve_at(&self.db, path, token.text_range().start()),
                ) {
                    (Symbol::Class { .. }, Some(Resolved::Class { fqn, .. }))
                    | (Symbol::Function { .. }, Some(Resolved::Function { fqn, .. })) => {
                        fqn.eq_ignore_ascii_case(target)
                    }
                    (Symbol::Constant { .. }, Some(Resolved::Constant { fqn, .. })) => {
                        fqn == *target
                    }
                    _ => false,
                };
                if matches {
                    out.push(Occurrence {
                        path: path.clone(),
                        range: TextRange::new(
                            token.text_range().end() - TextSize::of(last),
                            token.text_range().end(),
                        ),
                        kind: occurrences::OccurrenceKind::Reference,
                    });
                }
            }
        }
        out
    }
    pub fn occurrences(
        &self,
        path: &Path,
        host: TextSize,
        search: Search,
    ) -> Result<(Symbol, Vec<Occurrence>), String> {
        let at = self
            .offset(path, host)
            .ok_or("Select a PHP symbol inside Blade")?;
        let symbol = occurrences::symbol_at(&self.ws(), path, at, true)
            .ok_or("No PHP symbol at this position")?;
        let mut raw = occurrences::occurrences(&self.ws(), &symbol, search);
        raw.extend(self.alias_occurrences(&symbol));
        let found = raw
            .into_iter()
            .filter_map(|mut occurrence| {
                occurrence.range = self.range(&occurrence.path, occurrence.range)?;
                if self.doc_source(&occurrence.path, occurrence.range) {
                    occurrence.kind = occurrences::OccurrenceKind::Doc;
                }
                Some(occurrence)
            })
            .collect::<Vec<_>>();
        let mut found = found;
        found.sort_by(|a, b| {
            (&a.path, a.range.start(), a.range.end()).cmp(&(
                &b.path,
                b.range.start(),
                b.range.end(),
            ))
        });
        found.dedup_by(|a, b| a.path == b.path && a.range == b.range);
        Ok((
            self.host_symbol(symbol)
                .ok_or("Cannot map variable scope")?,
            found,
        ))
    }
    pub fn rename(
        &self,
        path: &Path,
        host: TextSize,
        new_name: &str,
        options: RenameOptions,
    ) -> Result<CheckedRename, String> {
        let at = self
            .offset(path, host)
            .ok_or("Select a PHP symbol inside Blade")?;
        let symbol = occurrences::symbol_at(&self.ws(), path, at, options.hierarchy)
            .ok_or("Nothing to rename")?;
        if let Symbol::Variable { path, .. } = &symbol {
            if self
                .projections
                .get(path)
                .is_some_and(|projection| projection.unproven_service_bindings)
            {
                return Err("Cannot rename a variable while Blade service binding names are escaped or dynamic; no changes planned".into());
            }
        }
        let mut plan = rename::rename(&self.ws(), path, at, new_name, options)?;
        // Explicit aliases survive a target rename even when their spelling
        // equals the original short name (including case-only aliases).
        use rustphp_syntax::php::ast::UseKind;
        let binding = match &symbol {
            Symbol::Class { fqn } => Some((fqn, UseKind::Class)),
            Symbol::Function { fqn } => Some((fqn, UseKind::Function)),
            Symbol::Constant { fqn } => Some((fqn, UseKind::Const)),
            _ => None,
        };
        if let Some((fqn, role)) = binding {
            let short = fqn.rsplit('\\').next().unwrap_or(fqn);
            for operation in &mut plan.ops {
                if let FileOp::Edit(file, edits) = operation {
                    let Some(parse) = self.db.parse(file) else {
                        continue;
                    };
                    let root = parse.syntax_node();
                    let Some(text) = self.db.text(file) else {
                        continue;
                    };
                    edits.retain(|(range, _)| {
                        if text[..usize::from(range.start())].ends_with('\\') {
                            return true;
                        }
                        let Some(token) =
                            rustphp_syntax::php::query::significant_token_at(&root, range.start())
                        else {
                            return true;
                        };
                        if token.parent_ancestors().any(|node| {
                            node.kind().node() == Some(rustphp_syntax::php::PhpNodeKind::UseDecl)
                        }) {
                            return true;
                        }
                        if token.kind().token()
                            == Some(rustphp_syntax::php::PhpTokenKind::ConstantEncapsedString)
                        {
                            return true;
                        }
                        let names =
                            rustphp_semantic::php::names::NameContext::at(&root, range.start());
                        let same = match role {
                            UseKind::Class => {
                                names.resolve_class_name(short).eq_ignore_ascii_case(fqn)
                            }
                            UseKind::Function => names
                                .resolve_function_or_constant(
                                    short,
                                    rustphp_semantic::php::names::NameRole::Function,
                                )
                                .iter()
                                .any(|name| name.eq_ignore_ascii_case(fqn)),
                            UseKind::Const => names
                                .resolve_function_or_constant(
                                    short,
                                    rustphp_semantic::php::names::NameRole::Constant,
                                )
                                .contains(fqn),
                        };
                        !(same && explicit_alias(&root, range.start(), short, role))
                    });
                }
            }
        }
        self.map_plan(plan)
    }
    pub fn map_plan(&self, mut plan: PhpRefactoring) -> Result<CheckedRename, String> {
        let mut inputs = self.inputs.clone();
        let mut mapped = Vec::new();
        for operation in plan.ops {
            match operation {
                FileOp::Edit(path, edits) => {
                    if !inputs.contains_key(&path) {
                        return Err(format!("Rename would edit uncaptured {}", path.display()));
                    }
                    let mut unique = BTreeMap::new();
                    for (range, mut text) in edits {
                        let service = self
                            .projections
                            .get(&path)
                            .and_then(|projection| projection.service_binding(range));
                        if service.is_some() {
                            let name=text.strip_prefix('$').filter(|name|super::is_identifier(name)&&*name!="this").ok_or("A Blade service binding requires a valid PHP variable replacement; no changes planned")?;
                            text = name.to_string();
                        }
                        let host=self.range(&path,range).ok_or_else(||format!("Rename would edit generated Blade syntax or cross fragments in {}; no changes planned",path.display()))?;
                        let key = (host.start(), host.end());
                        if unique.get(&key).is_some_and(|previous| previous != &text) {
                            return Err("Conflicting mapped Blade rename edits".into());
                        }
                        unique.insert(key, text);
                    }
                    let mut end = TextSize::new(0);
                    let mut edits = Vec::new();
                    for ((start, finish), text) in unique {
                        if start < end {
                            return Err("Overlapping mapped Blade rename edits".into());
                        }
                        end = finish;
                        edits.push((TextRange::new(start, finish), text));
                    }
                    mapped.push(FileOp::Edit(path, edits));
                }
                FileOp::Create(path, text) => {
                    if inputs.get(&path).is_some_and(Option::is_some) || path.exists() {
                        return Err(format!(
                            "Rename destination already exists: {}",
                            path.display()
                        ));
                    }
                    inputs
                        .entry(path.clone())
                        .or_insert_with(|| std::fs::read_to_string(&path).ok());
                    mapped.push(FileOp::Create(path, text));
                }
                FileOp::Move(from, to) => {
                    if !inputs.contains_key(&from) {
                        return Err("Rename would move an uncaptured file".into());
                    }
                    if from != to && (inputs.get(&to).is_some_and(Option::is_some) || to.exists()) {
                        return Err(format!(
                            "Rename destination already exists: {}",
                            to.display()
                        ));
                    }
                    inputs
                        .entry(to.clone())
                        .or_insert_with(|| std::fs::read_to_string(&to).ok());
                    mapped.push(FileOp::Move(from, to));
                }
                FileOp::Delete(path) => {
                    if !inputs.contains_key(&path) {
                        return Err("Rename would delete an uncaptured file".into());
                    }
                    mapped.push(FileOp::Delete(path));
                }
            }
        }
        plan.ops = mapped;
        Ok(CheckedRename { plan, inputs })
    }
}

#[cfg(test)]
#[path = "blade_tests.rs"]
mod tests;
