//! Find Usages, Highlight Usages and Rename (roadmap §2.7, §2.8).

use std::path::{Path, PathBuf};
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
            // On a declaration (`size: float = 1.5`): that binding.
            let at = file.scopes.binding_at(offset).map(|(_, b)| b.range).filter(|r| *r == tok.text_range());
            Some(class_attribute(db, &inf, &def, &name, at).unwrap_or(Symbol::Name { def, name }))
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
            // `Point(x=1)` of a dataclass: the field `x`.
            _ => {
                let (cls, decl) = generated_init_field(db, &inf, file, &parent, &name)?;
                Some(Symbol::Member { owner: Type::Instance(cls, vec![]), name, decl: Some(decl) })
            }
        },
        SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF | SyntaxKind::PARAM | SyntaxKind::STAR_PARAM | SyntaxKind::STAR_STAR_PARAM | SyntaxKind::IMPORT_ALIAS | SyntaxKind::GLOBAL_STMT | SyntaxKind::NONLOCAL_STMT | SyntaxKind::MATCH_CAPTURE_PATTERN | SyntaxKind::MATCH_AS_PATTERN | SyntaxKind::MATCH_STAR_PATTERN => {
            // A definition site: the binding at this position.
            let (id, b) = file.scopes.binding_at(offset)?;
            if b.range != tok.text_range() {
                return None;
            }
            let def = Definition { file: file.clone(), binding: id };
            // Methods and nested classes declared in a class body are members.
            if matches!(parent.kind(), SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF) {
                if let Some(sym) = class_attribute(db, &inf, &def, &name, Some(tok.text_range())) {
                    return Some(sym);
                }
            }
            Some(Symbol::Name { def, name })
        }
        _ => None,
    }
}

/// A name bound in a class body is a class attribute (`size = 1`, the
/// dataclass field `x: float`, a method, a nested class): a member, so its
/// usages include `self.size` and `Unit.size` besides the bare name inside
/// the class body. `at` is the declaration under the caret, if any.
fn class_attribute(db: &Analysis, inf: &Inferer<'_>, def: &Definition, name: &str, at: Option<TextRange>) -> Option<Symbol> {
    let b = def.binding();
    if matches!(b.kind, BindingKind::Import(_) | BindingKind::Global | BindingKind::Nonlocal | BindingKind::Del | BindingKind::TypeParam) {
        return None;
    }
    let cls = enclosing_class_of_binding(&def.file, b.scope)?;
    let owner = Type::Instance(cls, vec![]);
    let decl = match at {
        Some(r) => (def.file.clone(), r),
        None => member_decl(db, inf, &owner, name).unwrap_or_else(|| (def.file.clone(), b.range)),
    };
    Some(Symbol::Member { owner, name: name.to_string(), decl: Some(decl) })
}

/// The keyword argument `kw` (named `name`) of a call constructing a
/// dataclass-like class through its generated `__init__` (`Point(x=1)`): the
/// class and the declaration of the field it sets.
fn generated_init_field(db: &Analysis, inf: &Inferer<'_>, file: &Arc<FileInfo>, kw: &SyntaxNode, name: &str) -> Option<(crate::types::ClassRef, (Arc<FileInfo>, TextRange))> {
    let call = kw.parent().filter(|p| p.kind() == SyntaxKind::ARG_LIST).and_then(|l| l.parent()).and_then(ast::CallExpr::cast)?;
    let Type::Class(cls, _) = inf.type_of_expr(file, &call.callee()?) else { return None };
    let (sig, _) = inf.generated_constructor(&cls)?;
    sig.params.iter().find(|p| p.name == name).filter(|p| !matches!(p.kind, crate::types::ParamKind::PositionalOnly | crate::types::ParamKind::VarArgs | crate::types::ParamKind::KwArgs))?;
    let decl = member_decl(db, inf, &Type::Instance(cls.clone(), vec![]), name)?;
    Some((cls, decl))
}

/// Whether `a` and `b` are the same class or one derives from the other.
fn related_classes(inf: &Inferer<'_>, a: &crate::types::ClassRef, b: &crate::types::ClassRef) -> bool {
    a == b || inf.mro(a).contains(b) || inf.mro(b).contains(a)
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
    /// For a method: its name. Calls through a receiver of unknown type
    /// (`obj.grow(by=1)`) are matched by it, as method usages are; a plain
    /// function is only called through names that resolve to it.
    method_name: Option<String>,
    /// For `__init__` / `__new__`: the class and the method, whose
    /// subclasses inherit the constructor (`Big(size=1)`).
    constructor: Option<(ast::ClassDef, ast::FuncDef)>,
    /// For a method: its class (calls on receivers related to it through the
    /// MRO match, as method usages do: a mixin calling `self.greet(name=…)`).
    owner: Option<crate::types::ClassRef>,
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
    let mut constructor = None;
    if matches!(func.name_text().as_str(), "__init__" | "__new__") {
        if let Some(class_scope) = scope.parent.map(|p| scopes.scope(p)).filter(|s| s.kind == ScopeKind::Class) {
            callee_names.extend(class_scope.name.as_ref().map(|n| n.to_string()));
            constructor = crate::refactor::node_with_range(&def.file.parse.syntax_node(), class_scope.range).and_then(ast::ClassDef::cast).map(|c| (c, func.clone()));
        }
    }
    let method_name = func.is_method().then(|| func.name_text());
    let owner = scope.parent.map(|p| scopes.scope(p)).filter(|s| s.kind == ScopeKind::Class).map(|s| crate::types::ClassRef { file: def.file.id, range: s.range, name: s.name.clone().unwrap_or_default() });
    Some(KeywordParam { callee_names, func_range: func.syntax().text_range(), method_name, constructor, owner })
}

/// Whether the keyword argument `kw` belongs to a call `obj.<method>(...)`
/// whose receiver's type is unknown.
fn untyped_receiver_call(inf: &Inferer<'_>, file: &Arc<FileInfo>, kw: &SyntaxNode, method: &str, owner: Option<&crate::types::ClassRef>) -> bool {
    let Some(call) = kw.parent().filter(|p| p.kind() == SyntaxKind::ARG_LIST).and_then(|l| l.parent()).and_then(ast::CallExpr::cast) else { return false };
    let Some(ast::Expr::Attribute(a)) = call.callee() else { return false };
    if a.attr_text() != method {
        return false;
    }
    let Some(receiver) = a.object().map(|o| inf.type_of_expr(file, &o)) else { return false };
    if receiver.is_unknown() {
        return true;
    }
    // A receiver whose class is related to the method's class through the MRO
    // (a mixin method calling `self.greet(name=...)` that a subclass defines).
    match (receiver.class_ref(), owner) {
        (Some(r), Some(o)) => r == o || inf.mro(r).iter().any(|c| c == o) || inf.mro(o).iter().any(|c| c == r),
        _ => false,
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

/// The import alias node of an import binding (`helper as h` in `from m
/// import helper as h`).
fn import_alias_of(file: &FileInfo, b: &crate::scope::Binding) -> Option<ast::ImportAlias> {
    let node = crate::refactor::node_with_range(&file.parse.syntax_node(), b.node_range)?;
    node.ancestors().find_map(ast::ImportAlias::cast)
}

fn same_binding(a: &Definition, b: &Definition) -> bool {
    a.binding == b.binding && a.file.path == b.file.path
}

/// One step through a `from m import name` binding: the binding of `name`
/// in `m` (which may be another import).
fn import_hop(inf: &Inferer<'_>, d: &Definition) -> Option<Definition> {
    let BindingKind::Import(info) = &d.binding().kind else { return None };
    let name = info.name.as_ref()?;
    let module = inf.db.module_relative(&d.file, info.level, info.module.trim_start_matches('.'))?;
    inf.resolve_in_module(&module, name, 0)
}

/// Whether an import binding gives its target another local name (`from m
/// import helper as h`, `import json as j`); `helper as helper` does not.
fn is_renaming_alias(b: &crate::scope::Binding) -> bool {
    match &b.kind {
        BindingKind::Import(info) => info.alias.is_some() && b.name.as_str() != info.name.as_deref().unwrap_or(info.module.as_str()),
        _ => false,
    }
}

/// The binding a name comes from: `def` itself, or what it imports when the
/// import keeps the name (`from m import helper`, `from m import helper as
/// helper`). An alias that renames (`as h`), a module import and an import
/// that does not resolve are their own origin.
pub(crate) fn name_origin(inf: &Inferer<'_>, def: &Definition) -> Definition {
    let mut cur = def.clone();
    for _ in 0..16 {
        let b = cur.binding();
        let BindingKind::Import(info) = &b.kind else { break };
        if info.name.as_deref() != Some(b.name.as_str()) {
            break;
        }
        match import_hop(inf, &cur) {
            Some(next) => cur = next,
            None => break,
        }
    }
    cur
}

/// Whether the binding `start` is `anchor` or imports it under `name`
/// through imports that keep the name. An import of another name (`from a
/// import h as helper`) starts a different local name, even when it leads
/// to the same definition.
fn reaches(inf: &Inferer<'_>, start: Definition, anchor: &Definition, name: &str) -> bool {
    let mut cur = start;
    for _ in 0..16 {
        if same_binding(&cur, anchor) {
            return true;
        }
        let BindingKind::Import(info) = &cur.binding().kind else { return false };
        if info.name.as_deref() != Some(name) {
            return false;
        }
        match import_hop(inf, &cur) {
            Some(next) => cur = next,
            None => return false,
        }
    }
    false
}

/// Usages in `file` of the binding `anchor` (named `name`): references that
/// resolve to it directly or through imports that keep the name,
/// `module.name` of modules that define or re-export it, and the imports
/// of it (the imported name, plus the alias of `name as name`).
fn reaching_usages(inf: &Inferer<'_>, file: &Arc<FileInfo>, anchor: &Definition, name: &str) -> Vec<Usage> {
    let mut out = Vec::new();
    for r in &file.scopes.references {
        if r.name.as_str() == name && inf.resolve_name(file, r.scope, name).is_some_and(|d| reaches(inf, d, anchor, name)) {
            out.push(usage_at(file, r.range, r.is_write, false));
        }
    }
    if anchor.binding().scope == anchor.file.scopes.module_scope() {
        for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::ATTRIBUTE_EXPR) {
            let Some(attr) = ast::AttributeExpr::cast(node.clone()) else { continue };
            let Some(tok) = attr.attr().filter(|t| t.text() == name) else { continue };
            let Some(obj) = attr.object() else { continue };
            let Type::Module(m) = inf.type_of_expr(file, &obj) else { continue };
            let Some(module) = inf.db.file(m) else { continue };
            if inf.resolve_in_module(&module, name, 0).is_some_and(|d| reaches(inf, d, anchor, name)) {
                let is_write = node.parent().is_some_and(|p| matches!(p.kind(), SyntaxKind::ASSIGN_STMT | SyntaxKind::ANN_ASSIGN_STMT | SyntaxKind::AUG_ASSIGN_STMT) && p.children().next().as_ref() == Some(&node));
                out.push(usage_at(file, tok.text_range(), is_write, false));
            }
        }
    }
    for (i, b) in file.scopes.bindings.iter().enumerate() {
        let BindingKind::Import(info) = &b.kind else { continue };
        if info.name.as_deref() != Some(name) || !reaches(inf, Definition { file: file.clone(), binding: crate::scope::BindingId(i as u32) }, anchor, name) {
            continue;
        }
        match import_alias_of(file, b) {
            Some(alias) => {
                if let Some(t) = alias.name_token() {
                    out.push(usage_at(file, t.text_range(), false, false));
                }
                if let Some(a) = alias.alias().filter(|a| a.text() == name) {
                    out.push(usage_at(file, a.text_range(), false, false));
                }
            }
            None => out.push(usage_at(file, b.range, false, false)),
        }
    }
    out
}

/// Usages in other project files of the module-level import binding `def`
/// (a re-export such as `from .core import Engine` in `pkg/__init__.py`):
/// `from pkg import Engine`, `pkg.Engine`, and names reaching it through
/// further imports or star imports. Removing the import breaks them.
pub fn reexport_usages(db: &Analysis, def: &Definition, project_files: &[PathBuf]) -> Vec<Usage> {
    let BindingKind::Import(info) = &def.binding().kind else { return Vec::new() };
    if def.binding().scope != def.file.scopes.module_scope() {
        return Vec::new();
    }
    // `from . import core` / `import pkg.core` in a package: the name is a
    // submodule, and `from pkg import core` elsewhere loads it by itself, so
    // those importers do not depend on this line.
    if let Some(name) = &info.name {
        let module = info.module.trim_start_matches('.');
        let dotted = if module.is_empty() { name.to_string() } else { format!("{module}.{name}") };
        if db.module_relative(&def.file, info.level, &dotted).is_some() {
            return Vec::new();
        }
    } else {
        return Vec::new();
    }
    let inf = Inferer::new(db);
    let name = def.binding().name.to_string();
    let mut seen: std::collections::HashSet<&Path> = std::collections::HashSet::from([def.file.path.as_path()]);
    let mut out = Vec::new();
    for path in project_files {
        if path.extension().and_then(|e| e.to_str()) != Some("py") || !seen.insert(path.as_path()) {
            continue;
        }
        let Some(f) = db.file_for_path(path) else { continue };
        if f.text.contains(name.as_str()) {
            out.extend(reaching_usages(&inf, &f, def, &name));
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.range.start().cmp(&b.range.start())));
    out.dedup_by(|a, b| a.path == b.path && a.range == b.range);
    out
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
            // The binding the name comes from: the definition an import of
            // it leads to, or the alias that introduces it (`as h`).
            let origin = name_origin(&inf, def);
            let mut defs = vec![def.clone()];
            if !same_binding(&origin, def) {
                defs.push(origin.clone());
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
            out.extend(reaching_usages(&inf, file, &origin, name));
            // A parameter: keyword arguments naming it at call sites, and its docstring entries.
            if let Some(kp) = keyword_param(def) {
                for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::KEYWORD_ARG) {
                    let Some(tok) = ast::token(&node, SyntaxKind::IDENT).filter(|t| t.text() == name) else { continue };
                    let hit = match keyword_target(db, &inf, file, &tok) {
                        KeywordTarget::Param(d) => same_binding(&d, def),
                        // A method called on a receiver of unknown type
                        // (`obj.method(key=1)`) matches by the method name, like
                        // method usages. A name that does not resolve
                        // (`greet(name=1)` of a missing package) is another function.
                        KeywordTarget::Unresolved => kp.method_name.as_deref().is_some_and(|m| untyped_receiver_call(&inf, file, &node, m, kp.owner.as_ref())),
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
            if let Some(cls) = &owner_class {
                // The name bound in the body of a related class (`size = 1`,
                // the dataclass field `x: float`, a nested class, a property
                // and its setter) and its bare-name uses in that body
                // (`@size.setter`, `double = size * 2`).
                for (si, s) in file.scopes.scopes.iter().enumerate() {
                    let ids = file.scopes.bindings_in(crate::scope::ScopeId(si as u32), name);
                    if s.kind != ScopeKind::Class || ids.is_empty() {
                        continue;
                    }
                    let this = crate::types::ClassRef { file: file.id, range: s.range, name: s.name.clone().unwrap_or_default() };
                    if !related_classes(&inf, &this, cls) {
                        continue;
                    }
                    for id in ids {
                        let b = file.scopes.binding(*id);
                        if b.is_definition() && !matches!(b.kind, BindingKind::Import(_)) {
                            out.push(usage_at(file, b.range, true, true));
                        }
                    }
                    for r in file.scopes.references.iter().filter(|r| r.resolved.is_some_and(|id| ids.contains(&id))) {
                        out.push(usage_at(file, r.range, r.is_write, false));
                    }
                }
                // A dataclass field: the keyword arguments setting it through the
                // generated `__init__` (`Point(x=1)`, also of subclasses).
                for node in file.parse.syntax_node().descendants().filter(|n| n.kind() == SyntaxKind::KEYWORD_ARG) {
                    let Some(tok) = ast::token(&node, SyntaxKind::IDENT).filter(|t| t.text() == name) else { continue };
                    if let Some((called, _)) = generated_init_field(db, &inf, file, &node, name) {
                        if related_classes(&inf, &called, cls) {
                            out.push(usage_at(file, tok.text_range(), false, false));
                        }
                    }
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
///
/// For callers that wait for the answer (the UI thread: Show Usages, Go to
/// Declaration on a definition, Call Hierarchy, Safe Delete, Change
/// Signature): the files are scanned in parallel in the caller's rayon pool
/// (the global one), never behind the background scans of
/// [`rustpy_core::parallel`].
pub fn find_usages(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, project_files: &[PathBuf]) -> Vec<Usage> {
    search_usages(db, file, offset, project_files, &ProgressReporter::new()).unwrap_or_default()
}

/// [`find_usages`] as a background task: project files are scanned in
/// parallel in the background scan pool (results keep the order of a
/// sequential scan), the scan is reported to `progress`, and it stops with
/// `Err(Cancelled)` once `progress` is cancelled. Only files whose text
/// mentions the name are parsed.
pub fn find_usages_with_progress(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, project_files: &[PathBuf], progress: &ProgressReporter) -> Result<Vec<Usage>, Cancelled> {
    rustpy_core::parallel::in_background_pool(|| search_usages(db, file, offset, project_files, progress))
}

/// The search behind [`find_usages`] and [`find_usages_with_progress`], in
/// the current rayon pool.
fn search_usages(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, project_files: &[PathBuf], progress: &ProgressReporter) -> Result<Vec<Usage>, Cancelled> {
    progress.check()?;
    let offset = crate::clamp_offset(file, offset);
    let Some(sym) = symbol_at(db, file, offset) else { return Ok(Vec::new()) };
    let name = sym.name().to_string();
    let mut out = usages_of_in_file(db, &sym, file);
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    seen.insert(file.path.clone());
    let inf = Inferer::new(db);
    let origin = match &sym {
        Symbol::Name { def, .. } => Some(name_origin(&inf, def)),
        _ => None,
    };
    // The symbol's own file, and the file its name comes from.
    let def_files: Vec<Arc<FileInfo>> = match &sym {
        // (Not the origin when it is a stub or library file: its internal uses
        // are no project usages.)
        Symbol::Name { def, .. } => [Some(def.file.clone()), origin.as_ref().map(|o| o.file.clone()).filter(|f| !is_library_file(db, f))].into_iter().flatten().collect(),
        Symbol::Member { decl, .. } => decl.iter().map(|(f, _)| f.clone()).collect(),
        Symbol::Keyword { .. } => Vec::new(),
    };
    for df in def_files {
        if seen.insert(df.path.clone()) {
            out.extend(usages_of_in_file(db, &sym, &df));
        }
    }
    // Local symbols (function scope) never escape their file, except
    // parameters: keyword arguments name them at call sites anywhere.
    let mut callee_names: Vec<String> = Vec::new();
    if let (Symbol::Name { def, .. }, Some(origin)) = (&sym, &origin) {
        let s = origin.file.scopes.scope(origin.binding().scope);
        if !matches!(s.kind, ScopeKind::Module | ScopeKind::Class) {
            match keyword_param(def) {
                Some(kp) => {
                    callee_names = kp.callee_names;
                    // Subclasses inheriting the constructor are called by their own name (`Big(size=1)`).
                    if let Some((class, func)) = &kp.constructor {
                        callee_names.extend(crate::calls::classes_inheriting(db, &def.file, class, func, project_files).into_iter().map(|c| c.name));
                    }
                }
                None => return Ok(out),
            }
        }
    }
    progress.check()?;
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

/// Whether the usages of `sym` can be in other files: module and class
/// members, and parameters (keyword arguments name them at call sites
/// anywhere); local variables never escape their function. The same test
/// as [`find_usages_with_progress`] makes.
fn escapes_file(db: &Analysis, sym: &Symbol) -> bool {
    match sym {
        Symbol::Name { def, .. } => {
            let origin = name_origin(&Inferer::new(db), def);
            let s = origin.file.scopes.scope(origin.binding().scope);
            matches!(s.kind, ScopeKind::Module | ScopeKind::Class) || keyword_param(def).is_some()
        }
        Symbol::Member { .. } | Symbol::Keyword { .. } => true,
    }
}

/// Whether Find Usages of the symbol at `offset` searches the project's other
/// files. When it does not (a local variable), callers can skip listing them
/// and run the search right away.
pub fn searches_project(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> bool {
    symbol_at(db, file, crate::clamp_offset(file, offset)).is_some_and(|sym| escapes_file(db, &sym))
}

/// Text edits for renaming the symbol at `offset`, grouped by file.
/// Rename edits grouped by file: `(path, [(range, new text)])`.
pub type RenameEdits = Vec<(PathBuf, Vec<(TextRange, String)>)>;

/// Whether `f` belongs to a library rather than to the project: bundled
/// stubs, the interpreter's search paths outside the project, and installed
/// packages or virtual environments inside it (the usual `.venv`). Project
/// code on the interpreter path (an editable install's `src`) stays project code.
fn is_library_file(db: &Analysis, f: &FileInfo) -> bool {
    if f.path.starts_with("<typeshed>") {
        return true;
    }
    match db.resolver.roots.iter().filter(|r| f.path.starts_with(r)).max_by_key(|r| r.components().count()) {
        Some(root) => in_environment(&f.path, root),
        None => db.resolver.search_paths.iter().any(|p| f.path.starts_with(p)),
    }
}

/// Whether `path` lies in an installed-packages directory or a virtual
/// environment below the project root `root` (the root itself never counts).
fn in_environment(path: &Path, root: &Path) -> bool {
    path.ancestors().skip(1).take_while(|d| *d != root && d.starts_with(root)).any(|d| {
        matches!(d.file_name().and_then(|n| n.to_str()), Some("site-packages" | "dist-packages")) || d.join("pyvenv.cfg").is_file() || d.join("conda-meta").is_dir()
    })
}

/// Refuses symbols that renaming at their usages would break: definitions
/// in libraries (renaming `len` or `list.append` would only rewrite the
/// project's calls), module imports (`import os`: use Rename Module) and
/// imports that do not resolve. Local import aliases (`as h`) can be renamed.
pub fn check_rename_target(db: &Analysis, sym: &Symbol) -> Result<(), String> {
    match sym {
        Symbol::Name { def, name } => {
            let origin = name_origin(&Inferer::new(db), def);
            match &origin.binding().kind {
                // A local alias (`as h`) is just a name.
                BindingKind::Import(_) if is_renaming_alias(origin.binding()) => Ok(()),
                BindingKind::Import(info) if info.name.is_none() => Err(format!("'{name}' names a module: use Refactor › Rename Module to rename it")),
                BindingKind::Import(_) => Err(format!("Cannot resolve the definition of '{name}'")),
                _ if is_library_file(db, &origin.file) => Err(format!("Cannot rename '{name}': it is defined in a library ({})", origin.file.path.display())),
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
    rename_check(db, file, offset).map(|_| ())
}

/// `name` is a Python identifier and not a keyword.
pub fn check_identifier(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    if !chars.next().is_some_and(rustpy_core::is_ident_start) || !chars.all(rustpy_core::is_ident_continue) {
        return Err(format!("'{name}' is not a valid Python identifier"));
    }
    if crate::features::PYTHON_KEYWORDS.contains(&name) {
        return Err(format!("'{name}' is a keyword"));
    }
    Ok(())
}

/// What a new name for a symbol must satisfy, worked out from the code
/// before the rename: an in-place rename checks the typed name against it
/// when every occurrence already shows that name.
#[derive(Clone, Debug, Default)]
pub struct RenameCheck {
    /// The symbol's name before the rename.
    pub old_name: String,
    /// Names the symbol cannot take, with the reason.
    taken: Vec<(String, String)>,
}

impl RenameCheck {
    /// Only the identifier and keyword rules: a name a refactoring has just
    /// introduced (Extract Variable & co.) may reuse an existing name.
    pub fn identifier_only(old_name: &str) -> Self {
        Self { old_name: old_name.to_string(), taken: Vec::new() }
    }

    /// Whether the symbol can be renamed to `new_name`.
    pub fn check(&self, new_name: &str) -> Result<(), String> {
        check_identifier(new_name)?;
        if new_name != self.old_name {
            if let Some((_, why)) = self.taken.iter().find(|(n, _)| n == new_name) {
                return Err(why.clone());
            }
        }
        Ok(())
    }
}

/// The checks a new name for the symbol at `offset` must pass (after
/// [`check_rename_target`] for the symbol itself): renaming a name onto
/// another name of its scope, or a member onto another member of its class
/// or a base class, would merge two symbols.
pub fn rename_check(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Result<RenameCheck, String> {
    let offset = crate::clamp_offset(file, offset);
    let sym = symbol_at(db, file, offset).ok_or("Cannot find a symbol to rename")?;
    check_rename_target(db, &sym)?;
    let inf = Inferer::new(db);
    let old_name = sym.name().to_string();
    let mut taken: Vec<(String, String)> = Vec::new();
    let mut take = |n: &str, why: String| {
        if n != old_name && !taken.iter().any(|(t, _)| t == n) {
            taken.push((n.to_string(), why));
        }
    };
    match &sym {
        Symbol::Name { def, name } => {
            let origin = name_origin(&inf, def);
            for d in [def, &origin] {
                for n in d.file.scopes.scope(d.binding().scope).bindings.keys() {
                    take(n.as_str(), format!("'{n}' is already defined in the scope of '{name}'"));
                }
            }
        }
        Symbol::Member { owner: Type::Module(m), name, .. } => {
            // `module.name`: the other names of that module.
            if let Some(f) = db.file(*m) {
                for n in f.scopes.scope(f.scopes.module_scope()).bindings.keys() {
                    take(n.as_str(), format!("'{n}' is already defined in the scope of '{name}'"));
                }
            }
        }
        Symbol::Member { owner, .. } => {
            // Members of the class and of its bases in the project (overriding a
            // library method such as `__eq__` stays possible).
            let mro = owner.class_ref().map(|c| inf.mro(c)).unwrap_or_default();
            for cls in mro.iter() {
                let Some(info) = inf.class_info(cls) else { continue };
                if db.file(cls.file).is_some_and(|f| is_library_file(db, &f)) {
                    continue;
                }
                for n in info.members.keys() {
                    take(n.as_str(), format!("'{n}' is already defined in class '{}'", cls.name));
                }
            }
        }
        Symbol::Keyword { .. } => {}
    }
    Ok(RenameCheck { old_name, taken })
}

/// The edits renaming the symbol at `offset` to `new_name`, for callers
/// that wait for them (the usage search runs in the caller's rayon pool,
/// like [`find_usages`]).
pub fn rename(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, new_name: &str, project_files: &[PathBuf]) -> Result<RenameEdits, String> {
    rename_using(db, file, offset, new_name, project_files, &ProgressReporter::new(), search_usages)
}

/// [`rename`] as a background task: the usage search runs in the background
/// scan pool (like [`find_usages_with_progress`]), reported to (and
/// cancelled through) `progress`.
pub fn rename_with_progress(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, new_name: &str, project_files: &[PathBuf], progress: &ProgressReporter) -> Result<RenameEdits, String> {
    rename_using(db, file, offset, new_name, project_files, progress, find_usages_with_progress)
}

/// Signature of [`search_usages`] and [`find_usages_with_progress`].
type UsageSearch = fn(&Analysis, &Arc<FileInfo>, TextSize, &[PathBuf], &ProgressReporter) -> Result<Vec<Usage>, Cancelled>;

fn rename_using(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, new_name: &str, project_files: &[PathBuf], progress: &ProgressReporter, search: UsageSearch) -> Result<RenameEdits, String> {
    let offset = crate::clamp_offset(file, offset);
    check_identifier(new_name)?;
    rename_check(db, file, offset)?.check(new_name)?;
    if let Some(sym) = symbol_at(db, file, offset) {
        check_rename_target(db, &sym)?;
    }
    let usages = search(db, file, offset, project_files, progress).map_err(|_| "Rename was cancelled".to_string())?;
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
    fn renaming_a_parameter_updates_keywords_through_a_mixin() {
        // `self` is typed as the mixin, which has no `greet`: the keyword still
        // belongs to the subclass's method (MRO-related receiver).
        let main = "class GreeterMixin:\n    def hello(self):\n        return self.greet(name=\"x\")\n\n\nclass Host(GreeterMixin):\n    def greet(self, name):\n        return name\n\n\nHost().hello()\n";
        let (db, paths) = setup(&[("main.py", main)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let at = TextSize::new((main.find("def greet(self, name)").unwrap() + "def greet(self, ".len()) as u32);
        let r = rename(&db, &f, at, "who", &paths).unwrap();
        let out = apply(main, edits_for(&r, "main.py"));
        assert!(out.contains("self.greet(who=\"x\")") && out.contains("def greet(self, who):"), "{out}");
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

    /// Renames the symbol at the first `needle` in `name` and returns the new text of `name`.
    fn rename_at(files: &[(&str, &str)], name: &str, needle: &str, new_name: &str) -> Result<String, String> {
        let (db, paths) = setup(files);
        let src = files.iter().find(|(n, _)| *n == name).unwrap().1;
        let f = db.file_for_path(&PathBuf::from(format!("/proj/{name}"))).unwrap();
        let r = rename(&db, &f, TextSize::new(src.find(needle).unwrap() as u32), new_name, &paths)?;
        Ok(apply(src, edits_for(&r, name)))
    }

    #[test]
    fn class_attributes_are_renamed_from_their_declaration() {
        // QA: Shift+F6 on `size` in the class body renamed only the declaration.
        let src = "class Unit:\n    size: float = 1.5\n\n    def over(self):\n        return self.size\n\n\nprint(Unit().over(), Unit.size)\n";
        let expect = "class Unit:\n    zsize: float = 1.5\n\n    def over(self):\n        return self.zsize\n\n\nprint(Unit().over(), Unit.zsize)\n";
        assert_eq!(rename_at(&[("ca.py", src)], "ca.py", "size:", "zsize").unwrap(), expect);
        // The same from either usage.
        assert_eq!(rename_at(&[("ca.py", src)], "ca.py", "size\n", "zsize").unwrap(), expect);
        assert_eq!(rename_at(&[("ca.py", src)], "ca.py", "size)", "zsize").unwrap(), expect);
        // The declaration is found as the usages' declaration (Highlight Usages, in-place rename).
        let (db, paths) = setup(&[("ca.py", src)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let u = usages_in_file(&db, &f, TextSize::new(src.find("size:").unwrap() as u32));
        assert_eq!(u.len(), 3, "{u:?}");
        assert!(u[0].is_definition && !u[1].is_definition && !u[2].is_definition, "{u:?}");
    }

    #[test]
    fn dataclass_fields_are_renamed_with_attribute_and_constructor_keyword_uses() {
        let src = "from dataclasses import dataclass\n\n\n@dataclass\nclass Point:\n    x: float = 0.0\n    y: float = 0.0\n\n    def distance_to(self, other: \"Point\") -> float:\n        dx, dy = self.x - other.x, self.y - other.y\n        return (dx ** 2 + dy ** 2) ** 0.5\n\n\n@dataclass\nclass Point3(Point):\n    z: float = 0.0\n\n\np = Point(x=1.0, y=2.0)\nq = Point3(x=3.0, z=1.0)\nprint(p.x, q.x)\n\n\ndef make(x):\n    return Point(x=x)\n";
        let expect = "from dataclasses import dataclass\n\n\n@dataclass\nclass Point:\n    xpos: float = 0.0\n    y: float = 0.0\n\n    def distance_to(self, other: \"Point\") -> float:\n        dx, dy = self.xpos - other.xpos, self.y - other.y\n        return (dx ** 2 + dy ** 2) ** 0.5\n\n\n@dataclass\nclass Point3(Point):\n    z: float = 0.0\n\n\np = Point(xpos=1.0, y=2.0)\nq = Point3(xpos=3.0, z=1.0)\nprint(p.xpos, q.xpos)\n\n\ndef make(x):\n    return Point(xpos=x)\n";
        assert_eq!(rename_at(&[("pt.py", src)], "pt.py", "x: float", "xpos").unwrap(), expect);
        assert_eq!(rename_at(&[("pt.py", src)], "pt.py", "x - other", "xpos").unwrap(), expect);
        // From a constructor keyword (also through the subclass's generated `__init__`).
        assert_eq!(rename_at(&[("pt.py", src)], "pt.py", "x=1.0", "xpos").unwrap(), expect);
        assert_eq!(rename_at(&[("pt.py", src)], "pt.py", "x=3.0", "xpos").unwrap(), expect);
        // A class with its own `__init__` keeps its parameter names.
        let own = "class P:\n    x: float = 0.0\n\n    def __init__(self, x=0.0):\n        self.x = x\n\n\nP(x=1.0).x\n";
        assert_eq!(rename_at(&[("own.py", own)], "own.py", "x: float", "xpos").unwrap(), "class P:\n    xpos: float = 0.0\n\n    def __init__(self, x=0.0):\n        self.xpos = x\n\n\nP(x=1.0).xpos\n");
    }

    #[test]
    fn class_variables_rename_in_the_class_body_and_related_classes() {
        let src = "class Greeter:\n    count = 0\n    double = count * 2\n\n    def __init__(self):\n        Greeter.count += 1\n        print(self.count)\n\n\nclass Loud(Greeter):\n    count = 10\n\n\nclass Other:\n    count = 5\n\n\nprint(Loud.count, Other.count, Other().count)\n";
        let expect = "class Greeter:\n    total = 0\n    double = total * 2\n\n    def __init__(self):\n        Greeter.total += 1\n        print(self.total)\n\n\nclass Loud(Greeter):\n    total = 10\n\n\nclass Other:\n    count = 5\n\n\nprint(Loud.total, Other.count, Other().count)\n";
        assert_eq!(rename_at(&[("g.py", src)], "g.py", "count = 0", "total").unwrap(), expect);
        assert_eq!(rename_at(&[("g.py", src)], "g.py", "count * 2", "total").unwrap(), expect);
        // A nested class is a member too.
        let nested = "class Outer:\n    class Meta:\n        ordering = 1\n\n    meta = Meta\n\n\nprint(Outer.Meta.ordering, Outer().Meta)\n";
        assert_eq!(rename_at(&[("n.py", nested)], "n.py", "Meta:", "Options").unwrap(), "class Outer:\n    class Options:\n        ordering = 1\n\n    meta = Options\n\n\nprint(Outer.Options.ordering, Outer().Options)\n");
    }

    #[test]
    fn a_property_rename_includes_its_setter_decorator() {
        let src = "class Box:\n    def __init__(self):\n        self._size = 0\n\n    @property\n    def size(self):\n        return self._size\n\n    @size.setter\n    def size(self, value):\n        self._size = value\n\n\nb = Box()\nb.size = 3\n";
        let expect = "class Box:\n    def __init__(self):\n        self._size = 0\n\n    @property\n    def volume(self):\n        return self._size\n\n    @volume.setter\n    def volume(self, value):\n        self._size = value\n\n\nb = Box()\nb.volume = 3\n";
        assert_eq!(rename_at(&[("b.py", src)], "b.py", "size(self):", "volume").unwrap(), expect);
        assert_eq!(rename_at(&[("b.py", src)], "b.py", "size = 3", "volume").unwrap(), expect);
    }

    #[test]
    fn rename_checks_refuse_existing_names() {
        // QA: in-place renaming `excited` to `name` produced `def greet(name, name=False)`.
        let src = "def greet(name, excited=False):\n    if excited:\n        return name.upper()\n    return name\n\n\nprint(greet(\"bob\", excited=True))\n";
        let (db, paths) = setup(&[("rn4.py", src)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let check = rename_check(&db, &f, TextSize::new(src.find("excited=F").unwrap() as u32)).unwrap();
        assert_eq!(check.old_name, "excited");
        assert_eq!(check.check("name").unwrap_err(), "'name' is already defined in the scope of 'excited'");
        assert!(check.check("loud").is_ok());
        assert!(check.check("excited").is_ok(), "keeping the name is no conflict");
        assert!(check.check("1x").unwrap_err().contains("not a valid Python identifier"));
        assert!(check.check("").unwrap_err().contains("not a valid Python identifier"));
        assert!(check.check("lambda").unwrap_err().contains("keyword"));
        // The Rename dialog runs the same check.
        assert_eq!(rename_at(&[("rn4.py", src)], "rn4.py", "excited=F", "name").unwrap_err(), "'name' is already defined in the scope of 'excited'");
        // A member cannot take the name of another member of its class or a base.
        let cls = "class Base:\n    def area(self):\n        return 0\n\n\nclass Unit(Base):\n    size = 1\n\n    def __init__(self):\n        self.label = ''\n\n    def over(self):\n        return self.size\n";
        let (db, paths) = setup(&[("u.py", cls)]);
        let f = db.file_for_path(&paths[0]).unwrap();
        let check = rename_check(&db, &f, TextSize::new(cls.find("size = 1").unwrap() as u32)).unwrap();
        for taken in ["over", "label", "area"] {
            assert!(check.check(taken).unwrap_err().contains("is already defined in class"), "{taken}");
        }
        assert!(check.check("width").is_ok());
        // Library methods may be overridden.
        assert!(check.check("__eq__").is_ok());
        // Through `module.name`: the module's other names.
        let main = "def helper():\n    return 1\n\n\nclass Box:\n    pass\n";
        let other = "import main\n\nmain.helper()\n";
        let (db, paths) = setup(&[("main.py", main), ("other.py", other)]);
        let o = db.file_for_path(&paths[1]).unwrap();
        let check = rename_check(&db, &o, TextSize::new(other.find("helper").unwrap() as u32)).unwrap();
        assert_eq!(check.check("Box").unwrap_err(), "'Box' is already defined in the scope of 'helper'");
        assert!(check.check("assist").is_ok());
        assert!(rename(&db, &o, TextSize::new(other.find("helper").unwrap() as u32), "Box", &paths).is_err());
        // Identifier rules alone for an introduced name.
        let introduced = RenameCheck::identifier_only("value");
        assert!(introduced.check("name").is_ok());
        assert!(introduced.check("for").is_err());
    }
}
