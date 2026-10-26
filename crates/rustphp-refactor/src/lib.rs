//! Python and PHP source refactorings (roadmap §2.9).

#[cfg(feature = "python")]
pub mod change_signature;
#[cfg(feature = "python")]
pub mod conversions;
#[cfg(feature = "python")]
pub mod extraction;
#[cfg(feature = "python")]
pub mod generation;
#[cfg(feature = "python")]
pub mod inline;
#[cfg(feature = "python")]
pub mod members;
#[cfg(feature = "python")]
pub mod movement;
pub mod php;
#[cfg(feature = "python")]
pub mod refactor;
#[cfg(feature = "python")]
pub mod refactor2;
#[cfg(feature = "python")]
pub mod rename;
#[cfg(feature = "python")]
pub mod rename_family;
#[cfg(feature = "python")]
pub mod rename_framework;
#[cfg(feature = "python")]
pub mod safe_delete;

/// A text replacement, structurally identical to the Python semantic edit type.
/// Kept independent of Python-only semantic helpers for PHP refactorings.
pub type TextEdit = (rustphp_core::TextRange, String);

/// File operations are shared by PHP refactoring previews even without Python.
#[cfg(not(feature = "python"))]
pub mod refactor2 {
    use std::path::PathBuf;

    use crate::TextEdit;

    /// A planned file-system / text operation. Edits precede file moves.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum FileOp {
        Create(PathBuf, String),
        Delete(PathBuf),
        Move(PathBuf, PathBuf),
        Edit(PathBuf, Vec<TextEdit>),
    }
}

/// The captured project boundary and file inventory for a multi-file edit plan.
#[derive(Clone, Copy)]
pub struct ProjectEditContext<'a> {
    pub root: &'a std::path::Path,
    pub files: &'a [std::path::PathBuf],
}

#[cfg(all(test, feature = "python"))]
mod refactor_tests;

#[cfg(all(test, not(feature = "python")))]
mod php_only_tests {
    use std::path::PathBuf;

    use crate::php::{FileOp, PhpRefactoring};

    #[test]
    fn php_file_operations_remain_available_without_python() {
        let path = PathBuf::from("example.php");
        let plan = PhpRefactoring {
            title: "Create PHP file".into(),
            ops: vec![FileOp::Create(path.clone(), "<?php".into())],
            warnings: vec![],
        };
        assert_eq!(plan.usages(), 1);
        assert!(plan.edits_for(&path).is_empty());
        assert!(matches!(&plan.ops[0], FileOp::Create(p, _) if p == &path));

        let edit = (
            rustphp_core::TextRange::new(0.into(), 0.into()),
            "<?php".into(),
        );
        let edited = PhpRefactoring {
            ops: vec![FileOp::Edit(path.clone(), vec![edit.clone()])],
            ..plan
        };
        assert_eq!(edited.edits_for(&path), vec![edit]);
    }
}
