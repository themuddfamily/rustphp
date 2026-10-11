//! PEP 8 naming conventions (`PyPep8Naming`) and missing docstrings
//! (`PyMissingOrEmptyDocstring`).

use std::sync::Arc;

use rustpy_core::{Severity, TextRange};
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::SyntaxKind;

use super::{body_insert_point, ts, QuickFix, Sink};
use rustpy_semantic::db::FileInfo;
use rustpy_semantic::scope::{BindingKind, ScopeKind};

const NAMING: &str = "PyPep8Naming";
const DOCSTRING: &str = "PyMissingOrEmptyDocstring";

fn has_upper(s: &str) -> bool {
    s.chars().any(|c| c.is_uppercase())
}

fn is_dunder(s: &str) -> bool {
    s.starts_with("__") && s.ends_with("__")
}

/// Methods of classes with explicit bases may override inherited names
/// (`setUp`, `assertEqual`); PEP 8 allows keeping those.
fn may_override(f: &ast::FuncDef) -> bool {
    f.is_method()
        && f.syntax()
            .ancestors()
            .find_map(ast::ClassDef::cast)
            .is_some_and(|c| !c.bases().is_empty())
}

pub(super) fn run(file: &Arc<FileInfo>, sink: &mut Sink) {
    let root = file.parse.syntax_node();
    for node in root.descendants() {
        match node.kind() {
            SyntaxKind::FUNC_DEF => {
                let Some(f) = ast::FuncDef::cast(node.clone()) else {
                    continue;
                };
                let Some(name_tok) = f.name() else { continue };
                let name = name_tok.text();
                if may_override(&f) || is_dunder(name) {
                    continue;
                }
                if has_upper(name) {
                    sink.push(
                        name_tok.text_range(),
                        Severity::WeakWarning,
                        NAMING,
                        "Function name should be lowercase",
                        Vec::new(),
                    );
                }
                if let Some(params) = f.params() {
                    for p in params.params() {
                        if let Some(t) = p.name() {
                            if has_upper(t.text()) {
                                sink.push(
                                    t.text_range(),
                                    Severity::WeakWarning,
                                    NAMING,
                                    "Argument name should be lowercase",
                                    Vec::new(),
                                );
                            }
                        }
                    }
                }
            }
            SyntaxKind::CLASS_DEF => {
                let Some(c) = ast::ClassDef::cast(node.clone()) else {
                    continue;
                };
                let Some(name_tok) = c.name() else { continue };
                let name = name_tok.text();
                let core = name.trim_matches('_');
                let bad =
                    core.chars().next().is_some_and(|ch| ch.is_lowercase()) || core.contains('_');
                if bad && !core.is_empty() {
                    sink.push(
                        name_tok.text_range(),
                        Severity::WeakWarning,
                        NAMING,
                        "Class names should use CapWords convention",
                        Vec::new(),
                    );
                }
            }
            _ => {}
        }
    }
    // Variables in functions.
    let text: &str = &file.text;
    for b in &file.scopes.bindings {
        if !matches!(
            b.kind,
            BindingKind::Assignment | BindingKind::For | BindingKind::With | BindingKind::Walrus
        ) {
            continue;
        }
        if file.scopes.scope(b.scope).kind != ScopeKind::Function
            || !has_upper(&b.name)
            || is_dunder(&b.name)
        {
            continue;
        }
        // `Point = namedtuple(...)` / `T = TypeVar(...)` / `Alias = SomeClass` define type-like names.
        if let Some(v) = b.value {
            let vt = text[usize::from(v.start())..usize::from(v.end())].trim();
            let head: String = vt
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
                .collect();
            let last = head.rsplit('.').next().unwrap_or("");
            if last.chars().next().is_some_and(|c| c.is_uppercase())
                || matches!(last, "namedtuple" | "type" | "TypeVar" | "NewType")
            {
                continue;
            }
        }
        sink.push(
            b.range,
            Severity::WeakWarning,
            NAMING,
            "Variable in function should be lowercase",
            Vec::new(),
        );
    }
}

/// Missing docstrings for public modules, classes and functions.
pub(super) fn docstrings(file: &Arc<FileInfo>, sink: &mut Sink) {
    let text: &str = &file.text;
    let root = file.parse.syntax_node();
    let Some(module) = ast::Module::cast(root.clone()) else {
        return;
    };
    let public_module = !file
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.starts_with('_') && s != "__init__");
    if public_module && module.docstring().is_none() && module.statements().next().is_some() {
        let fix = QuickFix {
            title: "Insert docstring stub".into(),
            edits: vec![(
                TextRange::empty(ts(0)),
                "\"\"\"TODO: describe this module.\"\"\"\n".into(),
            )],
        };
        sink.push(
            TextRange::empty(ts(0)),
            Severity::WeakWarning,
            DOCSTRING,
            "Missing docstring",
            vec![fix],
        );
    }
    for node in root.descendants() {
        let (name_tok, body, what) = match node.kind() {
            SyntaxKind::FUNC_DEF => {
                let Some(f) = ast::FuncDef::cast(node.clone()) else {
                    continue;
                };
                let Some(t) = f.name() else { continue };
                if f.docstring().is_some()
                    || f.has_decorator("overload")
                    || f.has_decorator("typing.overload")
                {
                    continue;
                }
                if t.text().starts_with('_') || t.text().starts_with("test") {
                    continue;
                }
                // Nested functions are not public API.
                if node
                    .ancestors()
                    .skip(1)
                    .any(|a| a.kind() == SyntaxKind::FUNC_DEF)
                {
                    continue;
                }
                (t, f.body(), "function")
            }
            SyntaxKind::CLASS_DEF => {
                let Some(c) = ast::ClassDef::cast(node.clone()) else {
                    continue;
                };
                let Some(t) = c.name() else { continue };
                if c.docstring().is_some() || t.text().starts_with('_') {
                    continue;
                }
                (t, c.body(), "class")
            }
            _ => continue,
        };
        let mut fixes = Vec::new();
        if let Some((at, indent)) = body.as_ref().and_then(|b| body_insert_point(text, b)) {
            let stub = format!(
                "{indent}\"\"\"TODO: describe {} {}.\"\"\"\n",
                what,
                name_tok.text()
            );
            // The stub must come first: insert at the body start (before any statement).
            let body_start: usize = body
                .as_ref()
                .and_then(|b| b.statements().next())
                .map(|s| s.text_range().start().into())
                .unwrap_or(at);
            let at = super::line_start(text, body_start.min(at.max(body_start)));
            fixes.push(QuickFix {
                title: "Insert docstring stub".into(),
                edits: vec![(TextRange::empty(ts(at)), stub)],
            });
        }
        sink.push(
            name_tok.text_range(),
            Severity::WeakWarning,
            DOCSTRING,
            "Missing docstring",
            fixes,
        );
    }
}
