//! The project's changed files, derived once per VCS status snapshot.
//!
//! Find in Files ("Changed files" scope) and the coverage panel ("only
//! modified files") both want the paths with a VCS status plus the modified
//! buffers. Deriving them every frame cloned and sorted every path with a
//! status: with 10,000 untracked files that was 150–400 ms per frame on
//! Windows (path comparison parses components there), found by the Windows
//! performance acceptance. The lists are now rebuilt only when the shared
//! status snapshot or the set of modified buffers changes.
use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

type StatusMap = HashMap<PathBuf, rustphp_vcs::FileStatus>;

#[derive(Default)]
pub(super) struct ChangedFiles {
    /// The snapshot the lists were derived from (kept, so its allocation
    /// cannot be reused by a different snapshot).
    status: Option<Arc<StatusMap>>,
    /// The modified buffers the lists were derived from.
    modified: Vec<PathBuf>,
    /// Counts rebuilds; 0 before the first one.
    revision: u64,
    /// Changed (not unmodified, deleted or ignored) files and modified
    /// buffers, sorted and without duplicates.
    changed: Vec<PathBuf>,
    /// Every path with a VCS status, and the modified buffers.
    with_status: HashSet<PathBuf>,
    /// The list handed to Find in Files (its allocation and length), to
    /// notice when a restored search replaced it.
    search_applied: Option<(usize, usize)>,
    /// The revision handed to the coverage panel.
    coverage_applied: u64,
}

impl ChangedFiles {
    /// Rebuilds the lists when `status` is another snapshot or `modified`
    /// differs; returns whether it did.
    fn refresh(&mut self, status: Option<&Arc<StatusMap>>, modified: Vec<PathBuf>) -> bool {
        let same_status = match (&self.status, status) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if self.revision != 0 && same_status && self.modified == modified {
            return false;
        }
        let mut changed: Vec<PathBuf> = status
            .map(|status| {
                status
                    .iter()
                    .filter(|(_, status)| {
                        !matches!(
                            status,
                            rustphp_vcs::FileStatus::Unmodified
                                | rustphp_vcs::FileStatus::Deleted
                                | rustphp_vcs::FileStatus::Ignored
                        )
                    })
                    .map(|(path, _)| path.clone())
                    .collect()
            })
            .unwrap_or_default();
        changed.extend(modified.iter().cloned());
        // By the paths' text, not component by component (the same order
        // for these normalized absolute paths except around separators, and
        // several times cheaper on Windows).
        changed.sort_unstable_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
        changed.dedup();
        let mut with_status: HashSet<PathBuf> = status
            .map(|status| status.keys().cloned().collect())
            .unwrap_or_default();
        with_status.extend(modified.iter().cloned());
        self.status = status.cloned();
        self.modified = modified;
        self.changed = changed;
        self.with_status = with_status;
        self.revision += 1;
        true
    }
}

impl IdeApp {
    fn refresh_changed_files(&mut self) {
        let modified: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| tab.state.doc.is_modified())
            .filter_map(|tab| tab.state.path.clone())
            .collect();
        let status = self
            .project
            .as_ref()
            .map(|project| &project.tree.vcs_status);
        self.changed_files.refresh(status, modified);
    }

    /// Keeps Find in Files' changed-files list current (every frame, cheap).
    pub(super) fn sync_search_changed_files(&mut self) {
        self.refresh_changed_files();
        let current = &self.find_in_files.features.changed_files;
        let identity = (current.as_ptr() as usize, current.len());
        if self.changed_files.search_applied != Some(identity) {
            self.find_in_files.features.changed_files = self.changed_files.changed.clone();
            let applied = &self.find_in_files.features.changed_files;
            self.changed_files.search_applied = Some((applied.as_ptr() as usize, applied.len()));
        }
    }

    /// Keeps the coverage panel's modified files current; `reset` when the
    /// panel dropped its set (another project root).
    pub(super) fn sync_coverage_modified_files(&mut self, reset: bool) {
        self.refresh_changed_files();
        if reset || self.changed_files.coverage_applied != self.changed_files.revision {
            self.coverage_panel.modified_files = self.changed_files.with_status.clone();
            self.changed_files.coverage_applied = self.changed_files.revision;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_vcs::FileStatus;

    fn snapshot(entries: &[(&str, FileStatus)]) -> Arc<StatusMap> {
        Arc::new(
            entries
                .iter()
                .map(|(path, status)| (PathBuf::from(path), *status))
                .collect(),
        )
    }

    #[test]
    fn lists_are_rebuilt_only_for_a_new_snapshot_or_other_modified_buffers() {
        let status = snapshot(&[
            ("/p/b.php", FileStatus::Modified),
            ("/p/a.php", FileStatus::Untracked),
            ("/p/same.php", FileStatus::Unmodified),
            ("/p/gone.php", FileStatus::Deleted),
        ]);
        let mut files = ChangedFiles::default();
        assert!(files.refresh(Some(&status), vec!["/p/b.php".into(), "/p/open.php".into()]));
        assert_eq!(
            files.changed,
            ["/p/a.php", "/p/b.php", "/p/open.php"].map(PathBuf::from)
        );
        assert_eq!(files.with_status.len(), 5);
        assert!(files.with_status.contains(Path::new("/p/gone.php")));
        // The same snapshot and buffers: nothing is cloned or sorted again.
        assert!(!files.refresh(Some(&status), vec!["/p/b.php".into(), "/p/open.php".into()]));
        assert_eq!(files.revision, 1);
        // A saved buffer, then a new snapshot with equal content, then none.
        assert!(files.refresh(Some(&status), vec![]));
        assert_eq!(files.changed, ["/p/a.php", "/p/b.php"].map(PathBuf::from));
        let again = Arc::new((*status).clone());
        assert!(files.refresh(Some(&again), vec![]));
        assert!(files.refresh(None, vec![]));
        assert!(files.changed.is_empty() && files.with_status.is_empty());
        assert_eq!(files.revision, 4);
    }
}
