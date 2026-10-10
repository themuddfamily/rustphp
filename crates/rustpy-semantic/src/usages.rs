//! Find Usages, Highlight Usages and Rename (roadmap §2.7, §2.8).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rayon::prelude::*;
use rustpy_core::{Cancelled, ProgressReporter, TextRange, TextSize};
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::{SyntaxKind, SyntaxNode};

use crate::db::{Analysis, FileInfo};
use crate::features::{ident_at, keyword_target, KeywordTarget};
use crate::infer::{Definition, Inferer};
use crate::scope::{BindingKind, ScopeKind};
use crate::types::Type;

/// One usage of a symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub path: PathBuf,
    pub range: TextRange,
    pub line: usize,
    pub line_text: String,
    pub is_write: bool,
    pub is_definition: bool,
}

/// The symbol under the caret, resolved to its definition(s).
#[derive(Clone, Debug)]
pub enum Symbol {
    /// A name bound in a scope (variable, function, class, parameter, import).
    /// Keyword arguments at call sites resolve to the parameter they name.
    Name { def: Definition, name: String },
    /// An attribute/member of a class or module.
    Member { owner: Type, name: String, decl: Option<(Arc<FileInfo>, TextRange)> },
    /// A keyword argument by name only. [`symbol_at`] never produces it: a
    /// keyword whose callee cannot be resolved has no symbol, since matching
    /// every same-named keyword in the project would hit unrelated calls.
    Keyword { name: String },
}

impl Symbol {
    pub fn name(&self) -> &str {
        match self {
            Symbol::Name { name, .. } | Symbol::Member { name, .. } | Symbol::Keyword { name } => name,
        }
    }
}

/// Identifies the symbol at `offset`.
pub fn symbol_at(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Option<Symbol> {
    let offset = crate::clamp_offset(file, offset);
    let inf = Inferer::new(db);
    let tok = ident_at(file, offset)?;
    let parent = tok.parent()?;
    let name = tok.text().to_string();
    match parent.kind() {
        SyntaxKind::NAME_EXPR => {
            let scope = file.scopes.scope_at(offset);
            let def = inf.resolve_name(file, scope, &name)?;
            Some(Symbol::Name { def, name })
        }
        SyntaxKind::ATTRIBUTE_EXPR => {
            let attr = ast::AttributeExpr::cast(parent)?;
            if attr.attr().as_ref() != Some(&tok) {
                return None;
            }
            let owner = inf.type_of_expr(file, &attr.object()?);
            let decl = member_decl(db, &inf, &owner, &name);
            Some(Symbol::Member { owner, name, decl })
        }
        SyntaxKind::KEYWORD_ARG => match keyword_target(db, &inf, file, &tok) {
            KeywordTarget::Param(def) => Some(Symbol::Name { def, name }),
            _ => None,
        },
        SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF | SyntaxKind::PARAM | SyntaxKind::STAR_PARAM | SyntaxKind::STAR_STAR_PARAM | SyntaxKind::IMPORT_ALIAS | SyntaxKind::GLOBAL_STMT | SyntaxKind::NONLOCAL_STMT | SyntaxKind::MATCH_CAPTURE_PATTERN | SyntaxKind::MATCH_AS_PATTERN | SyntaxKind::MATCH_STAR_PATTERN => {
            // A definition site: the binding at this position.
            let (id, b) = file.scopes.binding_at(offset)?;
            if b.range != tok.text_range() {
                return None;
            }
            // Methods/attributes declared in a class body are members.
            if let Some(cls) = enclosing_class_of_binding(file, b.scope) {
                if parent.kind() == SyntaxKind::FUNC_DEF {
                    return Some(Symbol::Member { owner: Type::Instance(cls, vec![]), name, decl: Some((file.clone(), tok.text_range())) });
                }
            }
            Some(Symbol::Name { def: Definition { file: file.clone(), binding: id }, name })
        }
        _ => None,
    }
}

fn enclosing_class_of_binding(file: &FileInfo, scope: crate::scope::ScopeId) -> Option<crate::types::ClassRef> {
    let s = file.scopes.scope(scope);
    if s.kind == crate::scope::ScopeKind::Class {
        return Some(crate::types::ClassRef { file: file.id, range: s.range, name: s.name.clone().unwrap_or_default() });
    }
    None
}

fn member_decl(db: &Analysis, inf: &Inferer<'_>, owner: &Type, name: &str) -> Option<(Arc<FileInfo>, TextRange)> {
    match owner {
        Type::Super { after, receiver } => {
            let (classes, _) = inf.super_mro(after, receiver)?;
            let m = classes.iter().find_map(|(cls, _)| inf.class_info(cls).and_then(|info| info.members.get(name).cloned()))?;
            Some((db.file(m.file)?, m.range))
        }
        Type::Instance(c, args) | Type::Class(c, args) => {
            for (cls, _) in inf.mro_with_args(c, args) {
                if let Some(info) = inf.class_info(&cls) {
                    if let Some(m) = info.members.get(name) {
                        let f = db.file(m.file)?;
                        return Some((f, m.range));
                    }
                }
            }
            None
        }
        Type::Module(fid) => {
            let m = db.file(*fid)?;
            let def = inf.resolve_in_module(&m, name, 0)?;
            Some((def.file.clone(), def.binding().range))
        }
        _ => None,
    }
}

fn line_info(file: &FileInfo, range: TextRange) -> (usize, String) {
    let start: usize = range.start().into();
    let text = &file.text;
    let line = text[..start.min(text.len())].matches('\n').count();
    let line_start = text[..start.min(text.len())].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = text[line_start..].find('\n').map(|i| line_start + i).unwrap_or(text.len());
    (line, text[line_start..line_end].to_string())
}

/// A usage of `range` in `file`, with its line for display.
pub fn usage_at(file: &FileInfo, range: TextRange, is_write: bool, is_definition: bool) -> Usage {
    let (line, line_text) = line_info(file, range);
    Usage { path: file.path.clone(), range, line, line_text, is_write, is_definition }
}

/// A function parameter that keyword arguments at call sites can name.
struct KeywordParam {
    /// Callee names of calls to the function: its name, plus the class name
    /// for `__init__` / `__new__` (`Box(size=1)`).
    callee_names: Vec<String>,
    /// The `def` statement (for the docstring).
    func_range: TextRange,
}

/// `def` is a parameter that can be passed by keyword (not `self`/`cls`,
/// positional-only, `*args` or `**kwargs`).
fn keyword_param(def: &Definition) -> Option<KeywordParam> {
    let b = def.binding();
    if b.kind != BindingKind::Param {
        return None;
    }
    let scopes = &def.file.scopes;
    let scope = scopes.scope(b.scope);
    if scope.kind != ScopeKind::Function {
        return None;
    }
    let func = crate::refactor::node_with_range(&def.file.parse.syntax_node(), scope.range).and_then(ast::FuncDef::cast)?;
    let params = func.params()?;
    let (mut found, mut first, mut slash_after) = (false, false, false);
    let mut plain_seen = 0;
    for p in params.params() {
        match &p {
            ast::AnyParam::Slash(_) if found => slash_after = true,
            ast::AnyParam::Plain(pp) => {
                if pp.name().map(|t| t.text_range()) == Some(b.range) {
                    found = true;
                    first = plain_seen == 0;
                }
                plain_seen += 1;
            }
            _ => {}
        }
    }
    if !found || slash_after || (first && func.is_method() && !func.has_decorator("staticmethod")) {
        return None;
    }
    let mut callee_names = vec![func.name_text()];
    if matches!(func.name_text().as_str(), "__init__" | "__new__") {
        if let Some(class_scope) = scope.parent.map(|p| scopes.scope(p)).filter(|s| s.kind == ScopeKind::Class) {
            callee_names.extend(class_scope.name.as_ref().map(|n| n.to_string()));
        }
    }
    Some(KeywordParam { callee_names, func_range: func.syntax().text_range() })
}

/// Name of the function called with the keyword argument `kw` (`f` / `obj.f`).
fn callee_name(kw: &SyntaxNode) -> Option<String> {
    let call = kw.parent().filter(|p| p.kind() == SyntaxKind::ARG_LIST)?.parent().and_then(ast::CallExpr::cast)?;
    match call.callee()? {
        ast::Expr::Name(n) => Some(n.name_text()),
        ast::Expr::Attribute(a) => Some(a.attr_text()),
        _ => None,
    }
}

/// Ranges of the parameter `name` in the docstring of the function at
/// `func_range`: Sphinx `:param name:` / `:param type name:` / `:type
/// name:`, Google `name (type):` / `name:` and NumPy `name : type` entries.
pub(crate) fn docstring_param_ranges(file: &FileInfo, func_range: TextRange, name: &str) -> Vec<TextRange> {
    let Some(func) = crate::refactor::node_with_range(&file.parse.syntax_node(), func_range).and_then(ast::FuncDef::cast) else { return Vec::new() };
    let Some(doc) = func.docstring() else { return Vec::new() };
    let r = doc.syntax().text_range();
    let start = usize::from(r.start());
    let Some(text) = file.text.get(start..usize::from(r.end())) else { return Vec::new() };
    let mut out = Vec::new();
    let mut pos = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let lead = line.len() - trimmed.len();
        let name_at = if let Some(rest) = trimmed.strip_prefix(':') {
            // `:param name:`, `:param str name:`, `:type name:`
            rest.find(':').and_then(|end| {
                let field = rest[..end].trim_end();
                let mut words = field.split_whitespace();
                let kind = words.next()?;
                let is_param_field = matches!(kind, "param" | "parameter" | "arg" | "argument" | "key" | "keyword" | "type") && words.next().is_some();
                (is_param_field && field.ends_with(name) && field[..field.len() - name.len()].ends_with(' ')).then(|| 1 + field.len() - name.len())
            })
        } else {
            let rest = trimmed.strip_prefix(name);
            rest.filter(|rest| rest.starts_with(" (") || rest.starts_with(':') || rest.starts_with(" :")).map(|_| 0)
        };
        if let Some(at) = name_at {
            let s = start + pos + lead + at;
            out.push(TextRange::new(TextSize::new(s as u32), TextSize::new((s + name.len()) as u32)));
        }
        pos += line.len();
    }
    out
}

/// The imported-name token of an import binding (`helper` in `from m import
/// helper as h`), which is what renaming `helper` must change.
fn imported_name_range(file: &FileInfo, b: &crate::scope::Binding) -> Option<TextRange> {
    let node = crate::refactor::node_with_range(&file.parse.syntax_node(), b.node_range)?;
    let alias = node.ancestors().find_map(ast::ImportAlias::cast)?;
    alias.name_token().map(|t| t.text_range())
}

/// Usages of the symbol at `offset` within the same file (Highlight Usages).
pub fn usages_in_file(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Vec<Usage> {
    let offset = crate::clamp_offset(file, offset);
    let Some(sym) = symbol_at(db, file, offset) else { return Vec::new() };
    usages_of_in_file(db, &sym, file)
}

fn usages_of_in_file(db: &Analysis, sym: &Symbol, file: &Arc<FileInfo>) -> Vec<Usage> {
    let inf = Inferer::new(db);
    let mut out = Vec::new();
    match sym {
        Symbol::Name { def, name } => {
            let target = inf.follow_imports(def.clone());
            // Definition(s) in this file: of the symbol, and of the definition
            // an import of it leads to (unless imported under another name).
            let mut defs = vec![def.clone()];
            if (target.file.path != def.file.path || target.binding != def.binding) && target.binding().name.as_str() == name {
                defs.push(target.clone());
            }
            for d in defs.iter().filter(|d| d.file.path == file.path) {
                let b = d.binding();
                for id in file.scopes.bindings_in(b.scope, &b.name) {
                    let bb = file.scopes.binding(*id);
                    if bb.is_definition() && !out.iter().any(|u: &Usage| u.range == bb.range) {
                        out.push(usage_at(file, bb.range, true, true));
                    }
                }
            }
            for r in &file.scopes.references {
                if r.name.as_str() != name {
                    continue;
                }
                let resolved = inf.resolve_name(file, r.scope, name).map(|d| inf.follow_imports(d));
                let matches = resolved.as_ref().is_some_and(|d| d.file.path == target.file.path && d.binding == target.binding);
                if matches {
                    out.push(usage_at(file, r.range, r.is_write, false));
                }
            }
            // `module.name` through an import of the defining module.
            if target.binding().scope == target.file.scopes.module_scope() && target.binding().name.as_str() == name {
                for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::ATTRIBUTE_EXPR) {
                    let Some(attr) = ast::AttributeExpr::cast(node.clone()) else { continue };
                    let Some(tok) = attr.attr().filter(|t| t.text() == name) else { continue };
                    let Some(obj) = attr.object() else { continue };
                    if matches!(inf.type_of_expr(file, &obj), Type::Module(m) if m == target.file.id) {
                        let is_write = node.parent().is_some_and(|p| matches!(p.kind(), SyntaxKind::ASSIGN_STMT | SyntaxKind::ANN_ASSIGN_STMT | SyntaxKind::AUG_ASSIGN_STMT) && p.children().next().as_ref() == Some(&node));
                        out.push(usage_at(file, tok.text_range(), is_write, false));
                    }
                }
            }
            // Imports of the symbol in this file (`from m import name [as alias]`).
            for (i, b) in file.scopes.bindings.iter().enumerate() {
                if let BindingKind::Import(info) = &b.kind {
                    if info.name.as_deref() == Some(name.as_str()) {
                        let d = inf.follow_imports(Definition { file: file.clone(), binding: crate::scope::BindingId(i as u32) });
                        if d.file.path == target.file.path && d.binding == target.binding {
                            let range = imported_name_range(file, b).unwrap_or(b.range);
                            if !out.iter().any(|u| u.range == range || u.range == b.range) {
                                out.push(usage_at(file, range, false, false));
                            }
                        }
                    }
                }
            }
            // A parameter: keyword arguments naming it at call sites, and its docstring entries.
            if let Some(kp) = keyword_param(def) {
                for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::KEYWORD_ARG) {
                    let Some(tok) = ast::token(&node, SyntaxKind::IDENT).filter(|t| t.text() == name) else { continue };
                    let hit = match keyword_target(db, &inf, file, &tok) {
                        KeywordTarget::Param(d) => d.file.path == def.file.path && d.binding == def.binding,
                        // An untyped receiver (`obj.method(key=1)`): matched by the callee name, like method usages.
                        KeywordTarget::Unresolved => callee_name(&node).is_some_and(|c| kp.callee_names.contains(&c)),
                        KeywordTarget::NoParam => false,
                    };
                    if hit {
                        out.push(usage_at(file, tok.text_range(), false, false));
                    }
                }
                if def.file.path == file.path {
                    for r in docstring_param_ranges(file, kp.func_range, name) {
                        out.push(usage_at(file, r, false, false));
                    }
                }
            }
        }
        Symbol::Member { owner, name, decl } => {
            // Declaration in this file.
            if let Some((f, r)) = decl {
                if f.path == file.path {
                    out.push(usage_at(file, *r, true, true));
                }
            }
            let owner_class = owner.class_ref().cloned();
            for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::ATTRIBUTE_EXPR) {
                let Some(attr) = ast::AttributeExpr::cast(node.clone()) else { continue };
                let Some(tok) = attr.attr() else { continue };
                if tok.text() != name {
                    continue;
                }
                let Some(obj) = attr.object() else { continue };
                let base = inf.type_of_expr(file, &obj);
                let same = match (&base, owner) {
                    (Type::Module(a), Type::Module(b)) => a == b,
                    _ => match (base.class_ref(), owner_class.as_ref()) {
                        (Some(a), Some(b)) => a == b || inf.mro(a).iter().any(|c| c == b) || inf.mro(b).iter().any(|c| c == a),
                        _ => base.is_unknown(),
                    },
                };
                if same {
                    let is_write = node.parent().is_some_and(|p| matches!(p.kind(), SyntaxKind::ASSIGN_STMT | SyntaxKind::ANN_ASSIGN_STMT | SyntaxKind::AUG_ASSIGN_STMT) && p.children().next().as_ref() == Some(&node));
                    out.push(usage_at(file, tok.text_range(), is_write, false));
                }
            }
            // Methods declared in subclasses/same class body with this name (overrides) are definitions.
            if let Some(cls) = owner_class {
                for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::FUNC_DEF) {
                    let Some(f) = ast::FuncDef::cast(node.clone()) else { continue };
                    if f.name_text() != *name || !f.is_method() {
                        continue;
                    }
                    let Some(class_node) = node.parent().and_then(|b| b.parent()) else { continue };
                    let this = crate::types::ClassRef { file: file.id, range: class_node.text_range(), name: Default::default() };
                    let related = this.range == cls.range && file.id == cls.file || inf.mro(&crate::types::ClassRef { file: file.id, range: class_node.text_range(), name: ast::ClassDef::cast(class_node.clone()).map(|c| c.name_text().into()).unwrap_or_default() }).iter().any(|c| c.file == cls.file && c.range == cls.range);
                    if related {
                        if let Some(t) = f.name() {
                            if !out.iter().any(|u| u.range == t.text_range()) {
                                out.push(usage_at(file, t.text_range(), true, true));
                            }
                        }
                    }
                }
            }
        }
        Symbol::Keyword { name } => {
            for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::KEYWORD_ARG) {
                if let Some(t) = ast::token(&node, SyntaxKind::IDENT) {
                    if t.text() == name {
                        out.push(usage_at(file, t.text_range(), false, false));
                    }
                }
            }
        }
    }
    out.sort_by_key(|u| u.range.start());
    out.dedup_by_key(|u| u.range);
    out
}

/// Find Usages across the project: the symbol's file plus every project
/// file whose text mentions the name (then verified semantically).
pub fn find_usages(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, project_files: &[PathBuf]) -> Vec<Usage> {
    find_usages_with_progress(db, file, offset, project_files, &ProgressReporter::new()).unwrap_or_default()
}

/// [`find_usages`] as a background task: project files are scanned in
/// parallel (results keep the order of a sequential scan), the scan is
/// reported to `progress`, and it stops with `Err(Cancelled)` once
/// `progress` is cancelled. Only files whose text mentions the name are
/// parsed.
pub fn find_usages_with_progress(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, project_files: &[PathBuf], progress: &ProgressReporter) -> Result<Vec<Usage>, Cancelled> {
    progress.check()?;
    let offset = crate::clamp_offset(file, offset);
    let Some(sym) = symbol_at(db, file, offset) else { return Ok(Vec::new()) };
    let name = sym.name().to_string();
    let mut out = usages_of_in_file(db, &sym, file);
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    seen.insert(file.path.clone());
    let def_file = match &sym {
        Symbol::Name { def, .. } => Some(def.file.clone()),
        Symbol::Member { decl, .. } => decl.as_ref().map(|(f, _)| f.clone()),
        Symbol::Keyword { .. } => None,
    };
    if let Some(df) = def_file {
        if seen.insert(df.path.clone()) {
            out.extend(usages_of_in_file(db, &sym, &df));
        }
    }
    let Some(callee_names) = project_scope(&sym) else { return Ok(out) };
    let candidates: Vec<&PathBuf> = project_files.iter().filter(|p| seen.insert((*p).clone()) && p.extension().and_then(|e| e.to_str()) == Some("py")).collect();
    let total = candidates.len();
    let scanned = AtomicUsize::new(0);
    let per_file: Vec<Vec<Usage>> = candidates
        .par_iter()
        .map(|path| {
            if progress.is_cancelled() {
                return Vec::new();
            }
            let done = scanned.fetch_add(1, Ordering::Relaxed) + 1;
            if done % 16 == 1 || done == total {
                progress.set_step(done, total);
                progress.set_details(path.display().to_string());
            }
            // Cheap text test before parsing: most files never mention the name.
            let Some(text) = db.current_text(path) else { return Vec::new() };
            if !text.contains(name.as_str()) {
                return Vec::new();
            }
            if !callee_names.is_empty() && !callee_names.iter().any(|c| text.contains(c.as_str())) {
                return Vec::new();
            }
            let Some(other) = db.file_for_path(path) else { return Vec::new() };
            usages_of_in_file(db, &sym, &other)
        })
        .collect();
    progress.check()?;
    out.extend(per_file.into_iter().flatten());
    Ok(out)
}

/// Which other project files Find Usages of `sym` searches: `None` when it
/// stays in its own file (local symbols never escape their function), else
/// the callee names a file must mention to be searched (empty: any file
/// mentioning the name). Parameters are local too, except that keyword
/// arguments name them at call sites anywhere.
fn project_scope(sym: &Symbol) -> Option<Vec<String>> {
    if let Symbol::Name { def, .. } = sym {
        let s = def.file.scopes.scope(def.binding().scope);
        if !matches!(s.kind, ScopeKind::Module | ScopeKind::Class) {
            return keyword_param(def).map(|kp| kp.callee_names);
        }
    }
    Some(Vec::new())
}

/// Whether Find Usages of the symbol at `offset` searches the project's other
/// files. When it does not (a local variable), callers can skip listing them
/// and run the search right away.
pub fn searches_project(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> bool {
    symbol_at(db, file, crate::clamp_offset(file, offset)).is_some_and(|sym| project_scope(&sym).is_some())
}

/// Text edits for renaming the symbol at `offset`, grouped by file.
/// Rename edits grouped by file: `(path, [(range, new text)])`.
pub type RenameEdits = Vec<(PathBuf, Vec<(TextRange, String)>)>;

/// Whether `f` belongs to a library (bundled stubs or the interpreter's
/// search paths) rather than to the project.
fn is_library_file(db: &Analysis, f: &FileInfo) -> bool {
    f.path.starts_with("<typeshed>") || (db.resolver.search_paths.iter().any(|p| f.path.starts_with(p)) && !db.resolver.roots.iter().any(|r| f.path.starts_with(r)))
}

/// Refuses symbols that renaming at their usages would break: definitions
/// in libraries (renaming `len` or `list.append` would only rewrite the
/// project's calls), module imports (`import os`: use Rename Module) and
/// imports that do not resolve. Local import aliases (`as h`) can be renamed.
pub fn check_rename_target(db: &Analysis, sym: &Symbol) -> Result<(), String> {
    match sym {
        Symbol::Name { def, name } => {
            if matches!(&def.binding().kind, BindingKind::Import(info) if info.alias.is_some()) {
                return Ok(());
            }
            let target = Inferer::new(db).follow_imports(def.clone());
            match &target.binding().kind {
                BindingKind::Import(info) if info.name.is_none() => Err(format!("'{name}' names a module: use Refactor › Rename Module to rename it")),
                BindingKind::Import(_) => Err(format!("Cannot resolve the definition of '{name}'")),
                _ if is_library_file(db, &target.file) => Err(format!("Cannot rename '{name}': it is defined in a library ({})", target.file.path.display())),
                _ => Ok(()),
            }
        }
        Symbol::Member { name, decl: Some((f, _)), .. } if is_library_file(db, f) => Err(format!("Cannot rename '{name}': it is defined in a library ({})", f.path.display())),
        _ => Ok(()),
    }
}

/// [`check_rename_target`] for the symbol at `offset` (UIs call it before
/// starting an in-place rename).
pub fn check_rename_at(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Result<(), String> {
    match symbol_at(db, file, offset) {
        Some(sym) => check_rename_target(db, &sym),
        None => Err("Cannot find a symbol to rename".into()),
    }
}

pub fn rename(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, new_name: &str, project_files: &[PathBuf]) -> Result<RenameEdits, String> {
    rename_with_progress(db, file, offset, new_name, project_files, &ProgressReporter::new())
}

/// [`rename`] with the usage search reported to (and cancelled through) `progress`.
pub fn rename_with_progress(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, new_name: &str, project_files: &[PathBuf], progress: &ProgressReporter) -> Result<RenameEdits, String> {
    let offset = crate::clamp_offset(file, offset);
    if !rustpy_core::is_ident_start(new_name.chars().next().unwrap_or(' ')) || !new_name.chars().all(rustpy_core::is_ident_continue) {
        return Err(format!("'{new_name}' is not a valid Python identifier"));
    }
    if crate::features::PYTHON_KEYWORDS.contains(&new_name) {
        return Err(format!("'{new_name}' is a keyword"));
    }
    if let Some(sym) = symbol_at(db, file, offset) {
        check_rename_target(db, &sym)?;
        // Renaming onto another name of the same scope would merge two symbols.
        if let Symbol::Name { def, name } = &sym {
            if name != new_name && !def.file.scopes.bindings_in(def.binding().scope, new_name).is_empty() {
                return Err(format!("'{new_name}' is already defined in the scope of '{name}'"));
            }
        }
    }
    let usages = find_usages_with_progress(db, file, offset, project_files, progress).map_err(|_| "Rename was cancelled".to_string())?;
    if usages.is_empty() {
        return Err("Cannot find a symbol to rename".into());
    }
    let mut by_file: RenameEdits = Vec::new();
    for u in usages {
        match by_file.iter_mut().find(|(p, _)| *p == u.path) {
            Some((_, edits)) => edits.push((u.range, new_name.to_string())),
            None => by_file.push((u.path.clone(), vec![(u.range, new_name.to_string())])),
        }
    }
    for (_, edits) in &mut by_file {
        edits.sort_by_key(|(r, _)| r.start());
        edits.dedup_by_key(|(r, _)| *r);
    }
    Ok(by_file)
}

/// Applies rename edits computed for `old_name` to `text` (the current
/// contents of a file that is not open), refusing when any edited range no
/// longer holds `old_name`: the file changed since it was analysed, and
/// applying the offsets anyway would corrupt it.
pub fn apply_rename_edits(text: &str, edits: &[(TextRange, String)], old_name: &str) -> Result<String, String> {
    for (r, _) in edits {
        if text.get(usize::from(r.start())..usize::from(r.end())) != Some(old_name) {
            return Err(format!("the file changed since it was analysed (expected '{old_name}' at offset {})", usize::from(r.start())));
        }
    }
    crate::refactor::try_apply_edits(text, edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn setup(files: &[(&str, &str)]) -> (Analysis, Vec<PathBuf>) {
        let db = Analysis::for_project(Path::new("/proj"));
        let mut paths = Vec::new();
        for (name, src) in files {
            let p = PathBuf::from(format!("/proj/{name}"));
            db.set_file_text(&p, src);
            paths.push(p);
        }
        (db, paths)
    }

    fn apply(src: &str, edits: &[(TextRange, String)]) -> String {
        crate::refactor::apply_edits(src, edits)
    }

    fn edits_for<'a>(r: &'a RenameEdits, path: &str) -> &'a [(TextRange, String)] {
        r.iter().find(|(p, _)| p.ends_with(path)).map(|(_, e)| e.as_slice()).unwrap_or(&[])
    }

    #[test]
    fn highlights_and_finds_usages() {
        let main = "def helper(x):\n    y = x + 1\n    return y\n\nclass Box:\n    def __init__(self):\n        self.size = 1\n    def grow(self):\n        self.size += 1\n\nb = Box()\nb.grow()\nprint(b.size, helper(2))\n";
        let other = "from main import helper, Box\n\nhelper(3)\nBox().size\n";
        let (db, paths) = setup(&[("main.py", main), ("other.py", other)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let at = |needle: &str| TextSize::new(main.find(needle).unwrap() as u32);
        // local variable y: definition + usage
        let u = usages_in_file(&db, &f, at("y = x"));
        assert_eq!(u.len(), 2);
        assert!(u[0].is_definition);
        // helper: 2 in main (def + call), plus import + call in other
        let u = find_usages(&db, &f, at("helper(2)"), &paths);
        assert_eq!(u.iter().filter(|u| u.path.ends_with("main.py")).count(), 2);
        assert_eq!(u.iter().filter(|u| u.path.ends_with("other.py")).count(), 2);
        // member size: declaration (self.size = 1), aug-assign, read in main, read in other
        let u = find_usages(&db, &f, at("size, helper"), &paths);
        assert_eq!(u.len(), 4, "{u:?}");
        let r = rename(&db, &f, at("helper(2)"), "assist", &paths).unwrap();
        assert_eq!(r.len(), 2);
        assert!(rename(&db, &f, at("helper(2)"), "1bad", &paths).is_err());
        assert!(rename(&db, &f, at("helper(2)"), "class", &paths).is_err());
        // Renaming onto an existing name of the same scope is refused.
        assert!(rename(&db, &f, at("helper(2)"), "Box", &paths).unwrap_err().contains("already defined"));
    }

    #[test]
    fn rename_through_an_aliased_import_edits_the_imported_name() {
        let main = "def helper():\n    return 1\n";
        let other = "from main import helper as h\nfrom main import helper\n\nh()\nhelper()\n";
        let (db, paths) = setup(&[("main.py", main), ("other.py", other)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let r = rename(&db, &f, TextSize::new(4), "assist", &paths).unwrap();
        assert_eq!(apply(other, edits_for(&r, "other.py")), "from main import assist as h\nfrom main import assist\n\nh()\nassist()\n");
        // Starting from the import in the other file renames the definition too.
        let o = db.file_for_path(&paths[1]).unwrap();
        let at_import = TextSize::new(other.find("helper\n").unwrap() as u32);
        let r = rename(&db, &o, at_import, "assist", &paths).unwrap();
        assert_eq!(apply(main, edits_for(&r, "main.py")), "def assist():\n    return 1\n");
        assert_eq!(apply(other, edits_for(&r, "other.py")), "from main import assist as h\nfrom main import assist\n\nh()\nassist()\n");
    }

    #[test]
    fn module_attribute_usages_are_found_from_the_definition() {
        let main = "def helper():\n    return 1\n";
        let other = "import main\nimport main as m\n\nmain.helper()\nm.helper()\nobj.helper()\n";
        let (db, paths) = setup(&[("main.py", main), ("other.py", other)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let r = rename(&db, &f, TextSize::new(4), "assist", &paths).unwrap();
        assert_eq!(apply(other, edits_for(&r, "other.py")), "import main\nimport main as m\n\nmain.assist()\nm.assist()\nobj.helper()\n");
    }

    #[test]
    fn renaming_a_parameter_updates_keyword_arguments_project_wide() {
        let main = "def greet(name, excited=False):\n    \"\"\"Say hi.\n\n    :param name: who\n    :param excited: loud\n    \"\"\"\n    return 'hi ' + name\n\n\ngreet('bob')\ngreet(name='ann')\n";
        let other = "from main import greet\n\n\ndef g(name):\n    return name\n\n\ngreet(name='x', excited=True)\ng(name='z')\nmystery.call(name='q')\nsorted([], key=len)\n";
        let (db, paths) = setup(&[("main.py", main), ("other.py", other)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let o = db.file_for_path(&paths[1]).unwrap();
        let expect_main = "def greet(person, excited=False):\n    \"\"\"Say hi.\n\n    :param person: who\n    :param excited: loud\n    \"\"\"\n    return 'hi ' + person\n\n\ngreet('bob')\ngreet(person='ann')\n";
        let expect_other = "from main import greet\n\n\ndef g(name):\n    return name\n\n\ngreet(person='x', excited=True)\ng(name='z')\nmystery.call(name='q')\nsorted([], key=len)\n";
        // From the definition.
        let r = rename(&db, &f, TextSize::new(main.find("name,").unwrap() as u32), "person", &paths).unwrap();
        assert_eq!(apply(main, edits_for(&r, "main.py")), expect_main);
        assert_eq!(apply(other, edits_for(&r, "other.py")), expect_other);
        // From a keyword argument in another file.
        let r = rename(&db, &o, TextSize::new(other.find("name='x'").unwrap() as u32), "person", &paths).unwrap();
        assert_eq!(apply(main, edits_for(&r, "main.py")), expect_main);
        assert_eq!(apply(other, edits_for(&r, "other.py")), expect_other);
        // The unrelated `g(name=...)` keyword resolves to `g`'s own parameter.
        let u = find_usages(&db, &o, TextSize::new(other.find("name='z'").unwrap() as u32), &paths);
        assert!(u.iter().all(|u| u.path.ends_with("other.py")), "{u:?}");
        assert_eq!(u.len(), 3, "{u:?}");
        // A keyword of an unresolvable callee is not a symbol (no blanket rename).
        assert!(rename(&db, &o, TextSize::new(other.find("name='q'").unwrap() as u32), "k", &paths).is_err());
        // A library parameter is not renamed through the project's calls.
        assert!(rename(&db, &o, TextSize::new(other.find("key=").unwrap() as u32), "k", &paths).unwrap_err().contains("library"));
    }

    #[test]
    fn library_symbols_and_module_imports_are_not_renamed() {
        let src = "import os\nimport json as j\n\nprint(len(os.sep), j.dumps(1))\nitems = []\nitems.append(1)\n";
        let (db, paths) = setup(&[("m.py", src)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let at = |needle: &str| TextSize::new(src.find(needle).unwrap() as u32);
        assert!(rename(&db, &f, at("len("), "size", &paths).unwrap_err().contains("library"));
        assert!(rename(&db, &f, at("append"), "push", &paths).unwrap_err().contains("library"));
        assert!(rename(&db, &f, at("os.sep"), "system", &paths).unwrap_err().contains("Rename Module"));
        // A local alias is just a name.
        let r = rename(&db, &f, at("j.dumps"), "js", &paths).unwrap();
        assert_eq!(apply(src, edits_for(&r, "m.py")), "import os\nimport json as js\n\nprint(len(os.sep), js.dumps(1))\nitems = []\nitems.append(1)\n");
    }

    #[test]
    fn constructor_and_method_keyword_arguments() {
        let src = "class Box:\n    def __init__(self, size):\n        self.size = size\n\n    def grow(self, by=1):\n        self.size += by\n\n\nb = Box(size=2)\nb.grow(by=3)\n\n\ndef use(x):\n    x.grow(by=4)\n";
        let (db, paths) = setup(&[("m.py", src)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let r = rename(&db, &f, TextSize::new(src.find("size):").unwrap() as u32), "capacity", &paths).unwrap();
        assert_eq!(apply(src, edits_for(&r, "m.py")), "class Box:\n    def __init__(self, capacity):\n        self.size = capacity\n\n    def grow(self, by=1):\n        self.size += by\n\n\nb = Box(capacity=2)\nb.grow(by=3)\n\n\ndef use(x):\n    x.grow(by=4)\n");
        // Untyped receivers match by method name, like method renames do.
        let u = usages_in_file(&db, &f, TextSize::new(src.find("by=1").unwrap() as u32));
        assert_eq!(u.len(), 4, "{u:?}");
    }

    #[test]
    fn usages_follow_closed_files_on_disk() {
        let dir = tempdir::TempDir::new("rustpy-usages").unwrap();
        let root = dir.path();
        let main = root.join("main.py");
        let other = root.join("other.py");
        std::fs::write(&main, "def helper():\n    return 1\n").unwrap();
        std::fs::write(&other, "from main import helper\n\nhelper()\n").unwrap();
        let db = Analysis::for_project(root);
        let files = vec![main.clone(), other.clone()];
        let f = db.file_for_path(&main).unwrap();
        assert_eq!(find_usages(&db, &f, TextSize::new(4), &files).len(), 3);
        // A call added on disk after the first search is found, at its current offset.
        std::fs::write(&other, "from main import helper\n\nprint('a longer line first')\nhelper()\nhelper()\n").unwrap();
        let u = find_usages(&db, &f, TextSize::new(4), &files);
        let in_other: Vec<&Usage> = u.iter().filter(|u| u.path == other).collect();
        assert_eq!(in_other.len(), 3, "{u:?}");
        assert!(in_other.iter().all(|u| u.line_text.contains("helper")), "{u:?}");
    }

    #[test]
    fn project_search_is_ordered_and_parses_only_files_that_mention_the_name() {
        let dir = tempdir::TempDir::new("rustpy-usages").unwrap();
        let root = dir.path();
        std::fs::write(root.join("main.py"), "def helper():\n    return 1\n").unwrap();
        let mut files = vec![root.join("main.py")];
        for i in 0..40 {
            let p = root.join(format!("m{i:02}.py"));
            let src = if i % 2 == 0 { format!("from main import helper\n\nV{i} = helper() + helper()\n") } else { format!("W{i} = {i}\n") };
            std::fs::write(&p, src).unwrap();
            files.push(p);
        }
        // Listed out of order: results follow this order, file by file.
        files.reverse();
        let db = Analysis::for_project(root);
        let f = db.file_for_path(&root.join("main.py")).unwrap();
        let progress = ProgressReporter::new();
        let u = find_usages_with_progress(&db, &f, TextSize::new(4), &files, &progress).unwrap();
        assert_eq!(u.len(), 1 + 20 * 3, "the definition, plus an import and two calls per importer");
        assert_eq!(u, find_usages(&db, &f, TextSize::new(4), &files), "deterministic");
        let order: Vec<&PathBuf> = u.iter().map(|u| &u.path).fold(Vec::new(), |mut acc, p| {
            if acc.last() != Some(&p) {
                acc.push(p);
            }
            acc
        });
        let expected: Vec<&PathBuf> = std::iter::once(&files[40]).chain(files.iter().filter(|p| std::fs::read_to_string(p).unwrap().contains("helper") && !p.ends_with("main.py"))).collect();
        assert_eq!(order, expected);
        assert_eq!(progress.progress().2, Some(1.0));
        // The 20 files without `helper` were read but never parsed into the cache.
        let (cached, _) = db.cached_disk_files();
        assert_eq!(cached, 21, "main.py and the 20 importers");
    }

    #[test]
    fn only_symbols_visible_outside_their_file_search_the_project() {
        let main = "def helper(count, *, scale=1):\n    local = count * scale\n    return local\n\nclass Box:\n    size = 1\n\nhelper(2, scale=3)\n";
        let (db, paths) = setup(&[("main.py", main)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let at = |needle: &str| TextSize::new(main.find(needle).unwrap() as u32);
        assert!(searches_project(&db, &f, at("helper")), "module-level function");
        assert!(searches_project(&db, &f, at("Box")), "class");
        assert!(searches_project(&db, &f, at("size")), "class attribute");
        assert!(!searches_project(&db, &f, at("local =")), "local variable");
        assert!(searches_project(&db, &f, at("scale=1")), "keyword parameter: call sites anywhere name it");
        // Local searches need no project files and match a project-wide search.
        assert_eq!(find_usages(&db, &f, at("local ="), &[]), find_usages(&db, &f, at("local ="), &paths));
    }

    #[test]
    fn usage_search_and_rename_stop_when_cancelled() {
        let main = "def helper():\n    return 1\n";
        let other = "from main import helper\n\nhelper()\n";
        let (db, paths) = setup(&[("main.py", main), ("other.py", other)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let cancelled = ProgressReporter::new();
        cancelled.token().cancel();
        assert_eq!(find_usages_with_progress(&db, &f, TextSize::new(4), &paths, &cancelled), Err(Cancelled));
        assert_eq!(rename_with_progress(&db, &f, TextSize::new(4), "assist", &paths, &cancelled).unwrap_err(), "Rename was cancelled");
        let live = ProgressReporter::new();
        assert_eq!(rename_with_progress(&db, &f, TextSize::new(4), "assist", &paths, &live).unwrap(), rename(&db, &f, TextSize::new(4), "assist", &paths).unwrap());
    }

    #[test]
    fn rename_edits_refuse_changed_text() {
        let text = "x = helper()\n";
        let edits = vec![(TextRange::new(TextSize::new(4), TextSize::new(10)), "assist".to_string())];
        assert_eq!(apply_rename_edits(text, &edits, "helper").unwrap(), "x = assist()\n");
        assert!(apply_rename_edits("x = 1\n", &edits, "helper").is_err());
        assert!(apply_rename_edits("é = helper()\n", &edits, "helper").is_err());
    }

    #[test]
    fn docstring_parameter_entries() {
        let src = "def f(name, other):\n    \"\"\"Doc.\n\n    :param name: a\n    :param str name: b\n    :type name: str\n    name (str): c\n    name : str\n    names: not this\n    :param other: d\n    \"\"\"\n";
        let (db, paths) = setup(&[("d.py", src)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let func = f.parse.syntax_node().descendants().find(|n| n.kind() == SyntaxKind::FUNC_DEF).unwrap();
        let found: Vec<&str> = docstring_param_ranges(&f, func.text_range(), "name").iter().map(|r| &src[usize::from(r.start())..usize::from(r.end())]).collect();
        assert_eq!(found, vec!["name"; 5]);
    }
}
