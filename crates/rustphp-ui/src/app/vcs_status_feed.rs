//! Background Git working-tree status for the project tree colours, the
//! Local Changes view, the commit dialog and the status-bar branch.
//!
//! Frames only read the snapshots published by one [`StatusService`] per
//! repository (the project repository and any extra Git roots from the VCS
//! mappings); file-watcher paths and IDE operations file requests with it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rustphp_vcs::{GitRepo, StatusHandle, StatusService};

use super::IdeApp;

/// Gutter cache: (file, snapshot generations it is valid for, HEAD text).
type HeadText = (PathBuf, Vec<(PathBuf, u64)>, Option<std::sync::Arc<str>>);

#[derive(Default)]
pub(super) struct VcsStatusFeeds {
    /// Work-tree root → its status worker.
    services: HashMap<PathBuf, StatusService>,
    /// Mapped VCS root → the work tree containing it (`None`: not under Git).
    discovered: HashMap<PathBuf, Option<PathBuf>>,
    /// `(root, generation)` of the snapshots merged into the project tree.
    applied: Vec<(PathBuf, u64)>,
    /// HEAD text of the active file for the gutter, valid for `applied`.
    head_text: Option<HeadText>,
}

impl VcsStatusFeeds {
    fn handle(&mut self, root: &Path) -> StatusHandle {
        self.services
            .entry(root.to_path_buf())
            .or_insert_with(|| StatusService::start(root.to_path_buf()))
            .handle()
    }

    /// Handles for the project repository (first) and the other mapped Git
    /// roots; workers of roots no longer in use stop.
    fn sync<'a>(
        &mut self,
        main: &Path,
        mapped: impl IntoIterator<Item = &'a PathBuf>,
    ) -> Vec<StatusHandle> {
        let mut roots = vec![main.to_path_buf()];
        for root in mapped {
            if root == main {
                continue;
            }
            let work_tree = self
                .discovered
                .entry(root.clone())
                .or_insert_with(|| GitRepo::discover(root).map(|repo| repo.root().to_path_buf()))
                .clone();
            if let Some(work_tree) = work_tree {
                if !roots.contains(&work_tree) {
                    roots.push(work_tree);
                }
            }
        }
        self.services.retain(|root, _| roots.contains(root));
        roots.iter().map(|root| self.handle(root)).collect()
    }

    pub(super) fn clear(&mut self) {
        self.services.clear();
        self.discovered.clear();
        self.applied.clear();
        self.head_text = None;
    }

    /// `path` as committed in HEAD, cached until the next status snapshot
    /// (a commit or checkout publishes one).
    pub(super) fn head_text(&mut self, repo: &GitRepo, path: &Path) -> Option<std::sync::Arc<str>> {
        if let Some((cached, key, text)) = &self.head_text {
            if cached == path && *key == self.applied {
                return text.clone();
            }
        }
        let text = repo
            .head_text(path)
            .map(|text| std::sync::Arc::<str>::from(text.as_str()));
        self.head_text = Some((path.to_path_buf(), self.applied.clone(), text.clone()));
        text
    }

    /// File-watcher paths: recomputed incrementally by the owning repository.
    pub(super) fn note_paths(&self, paths: &[PathBuf]) {
        for service in self.services.values() {
            let root = service.root();
            // Watcher paths arrive with symlinks resolved.
            let canonical = crate::plain_path::canonicalize(root)
                .ok()
                .filter(|c| c != root);
            let mine: Vec<PathBuf> = paths
                .iter()
                .filter_map(|path| {
                    if path.starts_with(root) {
                        Some(path.clone())
                    } else {
                        let rel = path.strip_prefix(canonical.as_ref()?).ok()?;
                        Some(root.join(rel))
                    }
                })
                .collect();
            if !mine.is_empty() {
                service.request_paths(mine);
            }
        }
    }

    /// The watcher lost events: every repository walks fully.
    pub(super) fn note_rescan(&self) {
        for service in self.services.values() {
            service.request_full();
        }
    }

    /// Whether a background walk is running or requested.
    pub(super) fn any_busy(&self) -> bool {
        self.services.values().any(|service| service.is_busy())
    }

    /// The project repository's feed, if one runs.
    pub(super) fn main_handle(&self, root: &Path) -> Option<StatusHandle> {
        self.services.get(root).map(|service| service.handle())
    }
}

impl IdeApp {
    /// Keeps the project tree's VCS colours and the status-bar branch in step
    /// with the background status (see [`VcsStatusFeeds`]); never walks the
    /// work tree on the UI thread.
    pub(super) fn refresh_vcs_status(&mut self, now: f64) {
        let Some(p) = &mut self.project else {
            self.vcs_status_feeds.clear();
            self.git_panel.status_feed = None;
            return;
        };
        let Some(git) = &p.git else {
            self.vcs_status_feeds.clear();
            self.git_panel.status_feed = None;
            return;
        };
        let forced = p.git_refreshed < 0.0;
        if forced {
            // The repository or the mappings changed: rediscover mapped roots.
            self.vcs_status_feeds.discovered.clear();
        }
        let handles = self
            .vcs_status_feeds
            .sync(git.root(), self.vcs_workspace.mappings.roots.iter());
        if forced {
            for handle in &handles {
                handle.invalidate();
            }
            p.git_refreshed = now;
        } else if now - p.git_refreshed > 2.0 {
            for handle in &handles {
                handle.tick();
            }
            p.git_refreshed = now;
        }
        self.git_panel.status_feed = handles.first().cloned();
        let current: Vec<(PathBuf, u64)> = handles
            .iter()
            .map(|handle| (handle.root().to_path_buf(), handle.generation()))
            .collect();
        if current == self.vcs_status_feeds.applied {
            return;
        }
        self.vcs_status_feeds.applied = current;
        let snapshots: Vec<_> = handles.iter().map(StatusHandle::snapshot).collect();
        let mappings = &self.vcs_workspace.mappings;
        let only_git = mappings
            .providers
            .values()
            .all(|provider| *provider == rustphp_vcs::provider::Provider::Git);
        let status = if snapshots.len() == 1 && only_git {
            // The common case shares the snapshot's map: no per-refresh copy.
            snapshots[0].map.clone()
        } else {
            let mut status = (*snapshots[0].map).clone();
            for snapshot in &snapshots[1..] {
                status.extend(snapshot.map.iter().map(|(k, v)| (k.clone(), *v)));
            }
            status.retain(|path, _| {
                mappings
                    .provider_for(path)
                    .is_none_or(|(_, provider)| provider == rustphp_vcs::provider::Provider::Git)
            });
            std::sync::Arc::new(status)
        };
        p.tree.vcs_status = status;
        if handles[0].has_snapshot() {
            p.git_branch = snapshots[0].branch.clone();
        }
        // HEAD may have moved: recompute the gutter markers.
        self.line_changes = None;
    }
}
