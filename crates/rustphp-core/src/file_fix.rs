//! Quick fixes that change project files other than the open document:
//! framework "Create view / route / translation key / service" actions.
//! Paths are relative to the project root; the IDE validates and applies
//! them (open documents are edited in their buffers, others on disk).

use std::path::{Component, Path, PathBuf};

/// One change of a [`FileFix`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChange {
    /// A new file; the fix is not applied when it already exists.
    Create { path: PathBuf, contents: String },
    /// `text` inserted at byte `offset` of the file's current text
    /// (the text the fix was computed from).
    Insert {
        path: PathBuf,
        offset: usize,
        text: String,
    },
}

impl FileChange {
    pub fn path(&self) -> &Path {
        match self {
            FileChange::Create { path, .. } | FileChange::Insert { path, .. } => path,
        }
    }
}

/// A titled set of file changes and where to put the caret afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFix {
    pub title: String,
    pub changes: Vec<FileChange>,
    /// The file to open and the caret offset in its changed text.
    pub open: Option<(PathBuf, usize)>,
}

impl FileFix {
    /// Every path is a plain relative path inside the project.
    pub fn is_safe(&self) -> bool {
        self.changes.iter().all(|c| safe_relative(c.path()))
            && self.open.as_ref().is_none_or(|(p, _)| safe_relative(p))
    }
}

/// A relative path without `..`, root or prefix components.
pub fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// `text` with `insert` at `offset` (`None` when the offset is not a
/// character boundary of `text`).
pub fn apply_insert(text: &str, offset: usize, insert: &str) -> Option<String> {
    if !text.is_char_boundary(offset) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + insert.len());
    out.push_str(&text[..offset]);
    out.push_str(insert);
    out.push_str(&text[offset..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_escaping_paths_and_applies_inserts() {
        let fix = |path: &str| FileFix {
            title: "x".into(),
            changes: vec![FileChange::Create {
                path: path.into(),
                contents: String::new(),
            }],
            open: None,
        };
        assert!(fix("resources/views/a.blade.php").is_safe());
        assert!(!fix("../outside.php").is_safe());
        assert!(!fix("/etc/passwd").is_safe());
        assert!(!fix("").is_safe());
        assert_eq!(apply_insert("ab", 1, "X").as_deref(), Some("aXb"));
        assert_eq!(apply_insert("é", 1, "X"), None);
    }
}
