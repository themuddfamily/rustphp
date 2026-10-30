//! Native PHP refactorings (roadmap §2.9 / P4): Rename, Extract, Inline,
//! Move, Change Signature and Pull Up / Push Down on the PHP CST
//! (`rustphp_syntax::php`) and semantic model (`rustphp_semantic::php`).
//!
//! Every refactoring returns a [`PhpRefactoring`]: [`FileOp`]s the IDE
//! previews and applies as one undoable change (edits refer to the current
//! file texts and are applied before file moves). Planning never writes.

pub mod blade;
pub mod change_signature;
pub mod extract;
pub mod file_move;
pub mod inline;
pub mod members;
pub mod movement;
pub mod occurrences;
pub mod other;
pub mod rename;
pub(crate) mod syntax;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rustphp_core::TextRange;
use rustphp_semantic::php::PhpDb;

pub use crate::refactor2::FileOp;
use crate::TextEdit;

/// A PSR-4 root: classes of namespace `prefix` live under `dir`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Psr4Root {
    /// Namespace prefix without the trailing `\` (empty: every class).
    pub prefix: String,
    pub dir: PathBuf,
}

/// The project a refactoring sees: the semantic database (with the open
/// editors as overlays), the project's PHP files that may be edited and the
/// PSR-4 roots.
#[derive(Clone, Copy)]
pub struct PhpWorkspace<'a> {
    pub db: &'a PhpDb,
    pub files: &'a [PathBuf],
    pub roots: &'a [Psr4Root],
}

impl PhpWorkspace<'_> {
    /// The file a class should live in per PSR-4 (most specific root).
    pub fn psr4_path(&self, fqn: &str) -> Option<PathBuf> {
        let fqn = fqn.trim_start_matches('\\');
        let root = self
            .roots
            .iter()
            .filter(|r| {
                r.prefix.is_empty()
                    || fqn.len() > r.prefix.len()
                        && fqn[..r.prefix.len()].eq_ignore_ascii_case(&r.prefix)
                        && fqn.as_bytes()[r.prefix.len()] == b'\\'
            })
            .max_by_key(|r| r.prefix.len())?;
        let rest = if root.prefix.is_empty() {
            fqn
        } else {
            &fqn[root.prefix.len() + 1..]
        };
        let mut path = root.dir.clone();
        for part in rest.split('\\') {
            path.push(part);
        }
        path.set_extension("php");
        Some(path)
    }

    pub(crate) fn text(&self, path: &Path) -> Option<std::sync::Arc<str>> {
        self.db.text(path)
    }
}

/// A planned PHP refactoring.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpRefactoring {
    pub title: String,
    pub ops: Vec<FileOp>,
    /// Problems the user should confirm (conflicts, usages not updated).
    pub warnings: Vec<String>,
}

impl PhpRefactoring {
    /// The edits of `path` (tests, single-file previews).
    pub fn edits_for(&self, path: &Path) -> Vec<TextEdit> {
        self.ops
            .iter()
            .filter_map(|op| match op {
                FileOp::Edit(p, edits) if p == path => Some(edits.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// The number of changed places.
    pub fn usages(&self) -> usize {
        self.ops
            .iter()
            .map(|op| match op {
                FileOp::Edit(_, edits) => edits.len(),
                _ => 1,
            })
            .sum()
    }
}

/// Collects edits per file (deduplicated, sorted, non-overlapping).
#[derive(Default)]
pub(crate) struct EditSet {
    files: BTreeMap<PathBuf, Vec<TextEdit>>,
}

impl EditSet {
    pub(crate) fn add(&mut self, path: &Path, range: TextRange, text: impl Into<String>) {
        let text = text.into();
        let edits = self.files.entry(path.to_path_buf()).or_default();
        if !edits.iter().any(|(r, t)| *r == range && *t == text) {
            edits.push((range, text));
        }
    }

    /// The file operations; fails on overlapping edits.
    pub(crate) fn into_ops(self) -> Result<Vec<FileOp>, String> {
        let mut ops = Vec::new();
        for (path, mut edits) in self.files {
            edits.sort_by_key(|(r, _)| (r.start(), r.end()));
            for pair in edits.windows(2) {
                if pair[0].0.end() > pair[1].0.start() {
                    return Err(format!(
                        "conflicting changes in {} at offset {}",
                        path.display(),
                        u32::from(pair[1].0.start())
                    ));
                }
            }
            if !edits.is_empty() {
                ops.push(FileOp::Edit(path, edits));
            }
        }
        Ok(ops)
    }
}

/// Applies sorted, non-overlapping edits to a text.
pub fn apply_edits(text: &str, edits: &[TextEdit]) -> String {
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|(r, _)| (r.start(), r.end()));
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (range, new) in sorted {
        let start = usize::from(range.start());
        out.push_str(&text[last..start]);
        out.push_str(new);
        last = usize::from(range.end());
    }
    out.push_str(&text[last..]);
    out
}

/// Whether `name` is a valid PHP identifier (without `$`).
pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic() || !c.is_ascii())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric() || !c.is_ascii())
}

/// Whether `name` is a valid (possibly qualified) namespace name.
pub fn is_namespace_name(name: &str) -> bool {
    !name.is_empty() && name.trim_start_matches('\\').split('\\').all(is_identifier)
}

const RESERVED: &[&str] = &[
    "abstract",
    "and",
    "array",
    "as",
    "break",
    "callable",
    "case",
    "catch",
    "class",
    "clone",
    "const",
    "continue",
    "declare",
    "default",
    "do",
    "echo",
    "else",
    "elseif",
    "empty",
    "enddeclare",
    "endfor",
    "endforeach",
    "endif",
    "endswitch",
    "endwhile",
    "enum",
    "eval",
    "exit",
    "die",
    "extends",
    "final",
    "finally",
    "fn",
    "for",
    "foreach",
    "function",
    "global",
    "goto",
    "if",
    "implements",
    "include",
    "include_once",
    "instanceof",
    "insteadof",
    "interface",
    "isset",
    "list",
    "match",
    "namespace",
    "new",
    "or",
    "print",
    "private",
    "protected",
    "public",
    "readonly",
    "require",
    "require_once",
    "return",
    "static",
    "switch",
    "throw",
    "trait",
    "try",
    "unset",
    "use",
    "var",
    "while",
    "xor",
    "yield",
    "self",
    "parent",
    "int",
    "float",
    "bool",
    "string",
    "true",
    "false",
    "null",
    "void",
    "iterable",
    "object",
    "mixed",
    "never",
];

/// Names a class, interface, trait or enum cannot have.
pub fn is_reserved_class_name(name: &str) -> bool {
    RESERVED.contains(&name.to_ascii_lowercase().as_str())
}
