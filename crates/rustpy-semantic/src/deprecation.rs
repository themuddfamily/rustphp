//! Semantic queries for PEP 702 deprecation metadata.

use crate::db::FileInfo;
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::{SyntaxKind, SyntaxNode};
use smol_str::SmolStr;

/// Names of the `@deprecated` definitions of `f` (a deprecated
/// `__init__`/`__new__` also names its class), cached with the file version.
pub fn deprecated_names(f: &FileInfo) -> &[SmolStr] {
    f.deprecated_names.get_or_init(|| {
        let mut out: Vec<SmolStr> = Vec::new();
        if !f.text.contains("deprecated") {
            return out;
        }
        let name = |n: &SyntaxNode| {
            n.children_with_tokens()
                .filter_map(|e| e.into_token())
                .find(|t| t.kind() == SyntaxKind::IDENT)
                .map(|t| SmolStr::new(t.text()))
        };
        for def in f
            .parse
            .syntax_node()
            .descendants()
            .filter(|n| matches!(n.kind(), SyntaxKind::FUNC_DEF | SyntaxKind::CLASS_DEF))
        {
            if deprecation_message(&def).is_none() {
                continue;
            }
            let Some(def_name) = name(&def) else { continue };
            if matches!(def_name.as_str(), "__init__" | "__new__") {
                if let Some(class) = def
                    .ancestors()
                    .skip(1)
                    .find(|n| n.kind() == SyntaxKind::CLASS_DEF)
                    .and_then(|c| name(&c))
                {
                    out.push(class);
                }
            }
            out.push(def_name);
        }
        out.sort();
        out.dedup();
        out
    })
}

/// `Some(message)` when a `def`/`class` is decorated with `@deprecated`
/// (any `deprecated` / `x.deprecated` decorator, called or bare).
pub fn deprecation_message(def: &SyntaxNode) -> Option<String> {
    let decorators: Vec<ast::Decorator> = match def.kind() {
        SyntaxKind::FUNC_DEF => ast::FuncDef::cast(def.clone())?.decorators().collect(),
        SyntaxKind::CLASS_DEF => ast::ClassDef::cast(def.clone())?.decorators().collect(),
        _ => return None,
    };
    for d in decorators {
        let Some(name) = d.name_text() else { continue };
        if name != "deprecated" && !name.ends_with(".deprecated") {
            continue;
        }
        // The message: the first argument, implicit concatenation included.
        let message = match d.expr() {
            Some(ast::Expr::Call(c)) => c
                .arg_list()
                .and_then(|l| l.args().next())
                .and_then(|a| a.value())
                .map(|v| {
                    v.syntax()
                        .descendants_with_tokens()
                        .filter_map(|e| e.into_node())
                        .filter_map(ast::StringExpr::cast)
                        .map(|s| s.value())
                        .collect::<String>()
                })
                .unwrap_or_default(),
            _ => String::new(),
        };
        return Some(message);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Analysis;
    use std::path::Path;

    #[test]
    fn deprecated_names_cache_belongs_to_each_file_version() {
        let db = Analysis::for_project(Path::new("/proj"));
        let text = "from typing_extensions import deprecated\nclass Api:\n    @deprecated('use run()')\n    def __init__(self): pass\n    @deprecated('x')\n    def start(self): pass\n";
        let id = db.set_file_text(Path::new("/proj/lib.py"), text);
        let file = db.file(id).unwrap();
        assert!(file.deprecated_names.get().is_none());
        assert_eq!(
            deprecated_names(&file)
                .iter()
                .map(|n| n.as_str())
                .collect::<Vec<_>>(),
            vec!["Api", "__init__", "start"]
        );
        let cached = file.deprecated_names.get().unwrap();
        assert!(std::ptr::eq(deprecated_names(&file), cached.as_slice()));
        db.set_file_text(Path::new("/proj/lib.py"), &format!("{text}\n"));
        let next = db.file(id).unwrap();
        assert!(next.deprecated_names.get().is_none());
        assert_eq!(deprecated_names(&next), deprecated_names(&file));
    }
}
