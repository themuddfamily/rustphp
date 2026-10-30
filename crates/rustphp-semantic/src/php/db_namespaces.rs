//! Cached namespace declarations and prefixes. A source may know declarations
//! without proving an exhaustive inventory; absence then remains unknown.
use super::*;
use rustphp_syntax::php::PhpNodeKind as N;
use std::collections::BTreeSet;
/// Candidate declaration files and whether their inventory proves absence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamespaceFiles {
    pub files: Vec<PathBuf>,
    pub complete: bool,
}
#[derive(Clone)]
pub(super) struct Facts {
    prefixes: BTreeSet<String>,
    complete: bool,
}
impl Facts {
    pub(super) fn from_root(root: &PhpSyntaxNode, complete: bool) -> Self {
        let mut prefixes = BTreeSet::new();
        for node in root
            .descendants()
            .filter(|n| n.kind().node() == Some(N::NamespaceDecl))
        {
            if let Some(name) = node.children().find(|n| n.kind().node() == Some(N::Name)) {
                let mut name = super::super::names::compact_text(&name)
                    .trim_matches('\\')
                    .to_ascii_lowercase();
                while !name.is_empty() {
                    prefixes.insert(name.clone());
                    if let Some((parent, _)) = name.rsplit_once('\\') {
                        name = parent.into()
                    } else {
                        break;
                    }
                }
            }
        }
        Self { prefixes, complete }
    }
    pub(super) fn parse(text: &str) -> Self {
        let parsed = parse(text);
        Self::from_root(&parsed.syntax_node(), parsed.errors().is_empty())
    }
}
#[derive(Default)]
pub(super) struct Inventory {
    by_file: FxHashMap<PathBuf, Facts>,
    by_prefix: FxHashMap<String, BTreeSet<PathBuf>>,
    incomplete: usize,
}
impl Inventory {
    pub(super) fn replace(&mut self, path: PathBuf, facts: Facts) {
        self.remove(&path);
        if !facts.complete {
            self.incomplete += 1
        }
        for prefix in &facts.prefixes {
            self.by_prefix
                .entry(prefix.clone())
                .or_default()
                .insert(path.clone());
        }
        self.by_file.insert(path, facts);
    }
    pub(super) fn remove(&mut self, path: &Path) {
        if let Some(old) = self.by_file.remove(path) {
            if !old.complete {
                self.incomplete -= 1
            }
            for prefix in old.prefixes {
                if let Some(files) = self.by_prefix.get_mut(&prefix) {
                    files.remove(path);
                    if files.is_empty() {
                        self.by_prefix.remove(&prefix);
                    }
                }
            }
        }
    }
    pub(super) fn files(&self, namespace: &str) -> NamespaceFiles {
        NamespaceFiles {
            files: self
                .by_prefix
                .get(&namespace.trim_matches('\\').to_ascii_lowercase())
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            complete: self.incomplete == 0,
        }
    }
}
impl PhpDb {
    /// Whether a namespace or one of its descendants is declared. `None` means
    /// the source/overlay inventory cannot prove absence, never "undefined".
    /// Source lookup is indexed and overlay updates compute their prefixes once.
    pub fn namespace_exists(&self, namespace: &str) -> Option<bool> {
        let namespace = namespace.trim_matches('\\').to_ascii_lowercase();
        if namespace.is_empty() {
            return Some(true);
        }
        let overlay = self.overlay_namespaces.read();
        if overlay
            .by_prefix
            .get(&namespace)
            .is_some_and(|files| !files.is_empty())
        {
            return Some(true);
        }
        let source = self.source.namespace_files(&namespace);
        if source.as_ref().is_some_and(|evidence| {
            evidence
                .files
                .iter()
                .any(|path| !overlay.by_file.contains_key(path))
        }) {
            return Some(true);
        }
        if source.as_ref().is_none_or(|evidence| !evidence.complete) || overlay.incomplete != 0 {
            None
        } else {
            Some(false)
        }
    }
}
#[cfg(test)]
#[path = "db_namespaces_tests.rs"]
mod tests;
