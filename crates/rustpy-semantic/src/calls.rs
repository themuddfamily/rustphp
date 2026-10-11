//! Call sites of a function across the project (Change Signature, call
//! hierarchy): every call whose callee resolves to the function, plus calls
//! through receivers whose type is unknown.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use rustpy_core::TextRange;
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::SyntaxKind;

use crate::db::{Analysis, FileInfo};
use crate::infer::Inferer;
use crate::edit_helpers::{node_with_range, token_at};
use crate::types::{ClassRef, Signature, Type};
use crate::usages;

/// One call of a function.
#[derive(Clone, Debug)]
pub struct CallSite {
    pub file: Arc<FileInfo>,
    pub call: ast::CallExpr,
    /// Leading parameters bound implicitly: 1 for `obj.method(...)`,
    /// `Class.classmethod(...)` and constructor calls `Class(...)`, else 0
    /// (functions, static methods, `Class.method(obj, ...)`).
    pub implicit: usize,
    /// The callee's type is unknown (a method called on an untyped
    /// receiver): it may call another function with the same name.
    pub unresolved: bool,
}

impl CallSite {
    pub fn args(&self) -> Option<ast::ArgList> {
        self.call.arg_list()
    }

    /// 1-based line of the call.
    pub fn line(&self) -> usize {
        let at = usize::from(self.call.syntax().text_range().start()).min(self.file.text.len());
        self.file.text[..at].matches('\n').count() + 1
    }
}

fn is_this(sig: &Signature, file: &FileInfo, func: &ast::FuncDef) -> bool {
    sig.def.as_ref().is_some_and(|d| d.file == file.id && d.range == func.syntax().text_range())
}

/// A subclass whose constructor is an inherited `__init__` / `__new__`.
pub(crate) struct InheritingClass {
    pub file: Arc<FileInfo>,
    /// The class name token.
    pub name_range: TextRange,
    pub name: String,
}

/// Subclasses of `class` (transitively, in `file` and `project_files`) that
/// inherit its constructor `func` instead of defining their own: for `class
/// Big(Box): pass`, `Big(1)` calls `Box.__init__`.
pub(crate) fn classes_inheriting(db: &Analysis, file: &Arc<FileInfo>, class: &ast::ClassDef, func: &ast::FuncDef, project_files: &[PathBuf]) -> Vec<InheritingClass> {
    let inf = Inferer::new(db);
    let mut files: Vec<Arc<FileInfo>> = vec![file.clone()];
    for p in project_files {
        if p.extension().and_then(|e| e.to_str()) == Some("py") && *p != file.path {
            files.extend(db.file_for_path(p));
        }
    }
    let root = ClassRef { file: file.id, range: class.syntax().text_range(), name: class.name_text().into() };
    let mut seen: HashSet<ClassRef> = HashSet::from([root.clone()]);
    let mut queue = vec![root];
    let mut out = Vec::new();
    while let Some(c) = queue.pop() {
        // Only files that mention the class can derive from it.
        let candidates: Vec<Arc<FileInfo>> = files.iter().filter(|f| f.text.contains(c.name.as_str())).cloned().collect();
        for sub in crate::hierarchy::direct_subclasses(db, &c, &candidates) {
            if seen.len() > 1000 || !seen.insert(sub.clone()) {
                continue;
            }
            // `Sub(...)` passes its arguments to the inherited `__init__` even when
            // `Sub` defines only `__new__`.
            let inherits = inf.constructor(&sub).as_ref().and_then(|t| t.signature()).is_some_and(|s| is_this(s, file, func))
                || (func.name_text() == "__init__" && inf.lookup_member(&crate::types::Type::Class(sub.clone(), Vec::new()), "__init__").as_ref().and_then(|t| t.signature()).is_some_and(|s| is_this(s, file, func)));
            let Some(f) = db.file(sub.file) else { continue };
            let Some(name) = node_with_range(&f.parse.syntax_node(), sub.range).and_then(ast::ClassDef::cast).and_then(|d| d.name()) else { continue };
            if inherits {
                out.push(InheritingClass { file: f.clone(), name_range: name.text_range(), name: name.text().to_string() });
                queue.push(sub);
            }
        }
    }
    out
}

/// Calls of `func` (defined in `file`) in `file` and `project_files`, in
/// file order. Calls that resolve to another function (an override, a
/// same-named function elsewhere) are left out.
pub fn function_call_sites(db: &Analysis, file: &Arc<FileInfo>, func: &ast::FuncDef, project_files: &[PathBuf]) -> Vec<CallSite> {
    let Some(name_tok) = func.name() else { return Vec::new() };
    let inf = Inferer::new(db);
    let is_method = func.is_method();
    let is_static = func.has_decorator("staticmethod");
    let is_classmethod = func.has_decorator("classmethod");
    let mut found = usages::find_usages(db, file, name_tok.text_range().start(), project_files);
    // `Class(...)` calls `__init__` / `__new__`, and so does `Sub(...)` for
    // a subclass that inherits it.
    let class_def = func.syntax().parent().and_then(|b| b.parent()).and_then(ast::ClassDef::cast).filter(|_| matches!(func.name_text().as_str(), "__init__" | "__new__"));
    let mut constructor_names: Vec<String> = Vec::new();
    if let Some(class) = &class_def {
        if let Some(class_tok) = class.name() {
            found.extend(usages::find_usages(db, file, class_tok.text_range().start(), project_files));
            constructor_names.push(class_tok.text().to_string());
        }
        for sub in classes_inheriting(db, file, class, func, project_files) {
            found.extend(usages::find_usages(db, &sub.file, sub.name_range.start(), project_files));
            constructor_names.push(sub.name);
        }
    }
    let mut seen: HashSet<(PathBuf, TextRange)> = HashSet::new();
    let mut out = Vec::new();
    for u in found.iter().filter(|u| !u.is_definition) {
        let Some(f) = (if u.path == file.path { Some(file.clone()) } else { db.file_for_path(&u.path) }) else { continue };
        let Some(tok) = token_at(&f.parse.syntax_node(), u.range.start()) else { continue };
        let Some(callee) = tok.parent().filter(|p| matches!(p.kind(), SyntaxKind::NAME_EXPR | SyntaxKind::ATTRIBUTE_EXPR)) else { continue };
        if callee.kind() == SyntaxKind::ATTRIBUTE_EXPR && ast::AttributeExpr::cast(callee.clone()).and_then(|a| a.attr()).as_ref() != Some(&tok) {
            continue;
        }
        let Some(call) = callee.parent().and_then(ast::CallExpr::cast) else { continue };
        let Some(callee_expr) = call.callee().filter(|c| c.syntax().text_range() == callee.text_range()) else { continue };
        if !seen.insert((u.path.clone(), call.syntax().text_range())) {
            continue;
        }
        let constructor = constructor_names.iter().any(|n| tok.text() == n) && tok.text() != func.name_text();
        let (implicit, unresolved) = match inf.type_of_expr(&f, &callee_expr) {
            Type::Function(s) if is_this(&s, file, func) => (0, false),
            Type::BoundMethod(s, _) if is_this(&s, file, func) => (1, false),
            Type::Class(c, _) if constructor => match inf.constructor(&c).as_ref().and_then(|t| t.signature()) {
                Some(s) if is_this(s, file, func) => (1, false),
                _ => continue,
            },
            Type::Function(_) | Type::BoundMethod(..) | Type::Class(..) => continue,
            Type::Overloaded(v) if !v.iter().any(|s| is_this(s, file, func)) => continue,
            _ => {
                let via_attr = callee.kind() == SyntaxKind::ATTRIBUTE_EXPR;
                (usize::from(constructor || (via_attr && is_method && !is_static) || is_classmethod), true)
            }
        };
        out.push(CallSite { file: f, call, implicit, unresolved });
    }
    out.sort_by(|a, b| a.file.path.cmp(&b.file.path).then(a.call.syntax().text_range().start().cmp(&b.call.syntax().text_range().start())));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn finds_calls_across_files_with_binding() {
        let db = Analysis::for_project(Path::new("/proj"));
        let main = "class Box:\n    def __init__(self, size):\n        self.size = size\n\n    def grow(self, by):\n        self.size += by\n\n\nclass Big(Box):\n    def grow(self, by):\n        pass\n\n\ndef make(n):\n    return Box(n)\n";
        let other = "from main import Box, Big, make\n\n\ndef run(b: Box, big: Big, anything):\n    b.grow(1)\n    Box.grow(b, 2)\n    big.grow(3)\n    anything.grow(4)\n    make(5)\n    return Box(size=6)\n";
        let mp = PathBuf::from("/proj/main.py");
        let op = PathBuf::from("/proj/other.py");
        db.set_file_text(&mp, main);
        db.set_file_text(&op, other);
        let f = db.file_for_path(&mp).unwrap();
        let files = vec![mp.clone(), op.clone()];
        let func_at = |needle: &str| f.parse.syntax_node().descendants().filter_map(ast::FuncDef::cast).find(|d| d.syntax().text().to_string().starts_with(needle)).unwrap();
        let text = |c: &CallSite| c.call.syntax().text().to_string();
        let grow = function_call_sites(&db, &f, &func_at("def grow(self, by):\n        self"), &files);
        let shown: Vec<(String, usize, bool)> = grow.iter().map(|c| (text(c), c.implicit, c.unresolved)).collect();
        // The override's call is not a call of Box.grow; the untyped receiver is flagged.
        assert_eq!(shown, vec![("b.grow(1)".to_string(), 1, false), ("Box.grow(b, 2)".to_string(), 0, false), ("anything.grow(4)".to_string(), 1, true)]);
        let init = function_call_sites(&db, &f, &func_at("def __init__"), &files);
        let shown: Vec<(String, usize)> = init.iter().map(|c| (text(c), c.implicit)).collect();
        assert_eq!(shown, vec![("Box(n)".to_string(), 1), ("Box(size=6)".to_string(), 1)]);
        let make = function_call_sites(&db, &f, &func_at("def make"), &files);
        assert_eq!(make.iter().map(|c| (text(c), c.implicit, c.line())).collect::<Vec<_>>(), vec![("make(5)".to_string(), 0, 9)]);
    }
}
