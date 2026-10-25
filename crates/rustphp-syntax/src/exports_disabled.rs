//! Python `__all__` evaluation is unavailable in PHP-only builds. Preserve the
//! shared CST-facing API so indexing and semantic clients can compile without
//! pulling the Python export evaluator into the default application.

use crate::{ast, SyntaxNode};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exports {
    pub names: Vec<String>,
    pub exact: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SequenceKind {
    List,
    Tuple,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedExportValue {
    String {
        value: String,
        exact: bool,
    },
    Sequence {
        exports: Exports,
        kind: SequenceKind,
    },
}

pub const MAX_NAMES: usize = 20_000;
pub const MAX_TEXT: usize = 1 << 20;
pub const MAX_STEPS: usize = 250_000;

pub fn evaluate(_root: &SyntaxNode) -> Option<Exports> {
    None
}

pub fn evaluate_with(
    _root: &SyntaxNode,
    _resolver: &mut impl FnMut(&ast::Expr) -> Option<ResolvedExportValue>,
) -> Option<Exports> {
    None
}

pub fn evaluate_binding_with(
    _root: &SyntaxNode,
    _binding_name: &str,
    _resolver: &mut impl FnMut(&ast::Expr) -> Option<ResolvedExportValue>,
) -> Option<ResolvedExportValue> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_exports_are_not_evaluated_in_php_only_builds() {
        let root = crate::parse("__all__ = ['hidden']\n").syntax_node();
        assert_eq!(evaluate(&root), None);
        let mut called = false;
        assert_eq!(
            evaluate_with(&root, &mut |_| {
                called = true;
                None
            }),
            None
        );
        assert!(!called, "a PHP-only build must not resolve Python exports");
        assert_eq!(evaluate_binding_with(&root, "__all__", &mut |_| None), None);
        assert!(crate::php::parse("<?php class Greeter {}\n")
            .errors()
            .is_empty());
    }
}
