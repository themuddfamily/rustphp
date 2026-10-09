//! Find Usages, Highlight Usages and Rename (roadmap §2.7, §2.8).

use std::path::PathBuf;
use std::sync::Arc;

use rustpy_core::{TextRange, TextSize};
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::SyntaxKind;

use crate::db::{Analysis, FileInfo};
use crate::features::ident_at;
use crate::infer::{Definition, Inferer};
use crate::scope::BindingKind;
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
    Name { def: Definition, name: String },
    /// An attribute/member of a class or module.
    Member { owner: Type, name: String, decl: Option<(Arc<FileInfo>, TextRange)> },
    /// A keyword argument naming a parameter.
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
        SyntaxKind::KEYWORD_ARG => Some(Symbol::Keyword { name }),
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
            let same_file = Arc::ptr_eq(&def.file, file) || def.file.path == file.path;
            // Definition(s) and references in this file that resolve to the definition.
            if same_file {
                let b = def.binding();
                for id in file.scopes.bindings_in(b.scope, name) {
                    let bb = file.scopes.binding(*id);
                    if bb.is_definition() {
                        let (line, line_text) = line_info(file, bb.range);
                        out.push(Usage { path: file.path.clone(), range: bb.range, line, line_text, is_write: true, is_definition: true });
                    }
                }
            }
            for r in &file.scopes.references {
                if r.name.as_str() != name {
                    continue;
                }
                let resolved = inf.resolve_name(file, r.scope, name).map(|d| inf.follow_imports(d));
                let target = inf.follow_imports(def.clone());
                let matches = resolved.as_ref().is_some_and(|d| d.file.path == target.file.path && d.binding == target.binding);
                if matches {
                    let (line, line_text) = line_info(file, r.range);
                    out.push(Usage { path: file.path.clone(), range: r.range, line, line_text, is_write: r.is_write, is_definition: false });
                }
            }
            // Imports of the symbol in this file (`from m import name`).
            for (i, b) in file.scopes.bindings.iter().enumerate() {
                if let BindingKind::Import(info) = &b.kind {
                    if info.name.as_deref() == Some(name.as_str()) {
                        let d = inf.follow_imports(Definition { file: file.clone(), binding: crate::scope::BindingId(i as u32) });
                        let target = inf.follow_imports(def.clone());
                        if d.file.path == target.file.path && d.binding == target.binding && !out.iter().any(|u| u.range == b.range) {
                            let (line, line_text) = line_info(file, b.range);
                            out.push(Usage { path: file.path.clone(), range: b.range, line, line_text, is_write: false, is_definition: false });
                        }
                    }
                }
            }
        }
        Symbol::Member { owner, name, decl } => {
            // Declaration in this file.
            if let Some((f, r)) = decl {
                if f.path == file.path {
                    let (line, line_text) = line_info(file, *r);
                    out.push(Usage { path: file.path.clone(), range: *r, line, line_text, is_write: true, is_definition: true });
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
                    let (line, line_text) = line_info(file, tok.text_range());
                    out.push(Usage { path: file.path.clone(), range: tok.text_range(), line, line_text, is_write, is_definition: false });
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
                                let (line, line_text) = line_info(file, t.text_range());
                                out.push(Usage { path: file.path.clone(), range: t.text_range(), line, line_text, is_write: true, is_definition: true });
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
                        let (line, line_text) = line_info(file, t.text_range());
                        out.push(Usage { path: file.path.clone(), range: t.text_range(), line, line_text, is_write: false, is_definition: false });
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
    let offset = crate::clamp_offset(file, offset);
    let Some(sym) = symbol_at(db, file, offset) else { return Vec::new() };
    let name = sym.name().to_string();
    let mut out = usages_of_in_file(db, &sym, file);
    // Local symbols (function scope) never escape their file.
    let local = match &sym {
        Symbol::Name { def, .. } => {
            let s = def.file.scopes.scope(def.binding().scope);
            !matches!(s.kind, crate::scope::ScopeKind::Module | crate::scope::ScopeKind::Class)
        }
        _ => false,
    };
    if local {
        return out;
    }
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
    for path in project_files {
        if !seen.insert(path.clone()) {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("py") {
            continue;
        }
        let Some(other) = db.file_for_path(path) else { continue };
        if !other.text.contains(name.as_str()) {
            continue;
        }
        out.extend(usages_of_in_file(db, &sym, &other));
    }
    out
}

/// Text edits for renaming the symbol at `offset`, grouped by file.
/// Rename edits grouped by file: `(path, [(range, new text)])`.
pub type RenameEdits = Vec<(PathBuf, Vec<(TextRange, String)>)>;

pub fn rename(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize, new_name: &str, project_files: &[PathBuf]) -> Result<RenameEdits, String> {
    let offset = crate::clamp_offset(file, offset);
    if !rustpy_core::is_ident_start(new_name.chars().next().unwrap_or(' ')) || !new_name.chars().all(rustpy_core::is_ident_continue) {
        return Err(format!("'{new_name}' is not a valid Python identifier"));
    }
    if crate::features::PYTHON_KEYWORDS.contains(&new_name) {
        return Err(format!("'{new_name}' is a keyword"));
    }
    let usages = find_usages(db, file, offset, project_files);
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
    }
}
