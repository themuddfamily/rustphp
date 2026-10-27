//! Python `__all__` evaluation is unavailable in PHP-only builds. Preserve
//! neutral export records and the explicit unavailable CST adapter.

use crate::SyntaxNode;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_exports_are_not_evaluated_in_php_only_builds() {
        let root = crate::parse("__all__ = ['hidden']\n").syntax_node();
        assert_eq!(evaluate(&root), None);
        assert!(crate::php::parse("<?php class Greeter {}\n")
            .errors()
            .is_empty());
    }
}
