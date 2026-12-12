//! Working-tree status computed off the UI thread (roadmap §4.1, Performance).
//!
//! `git status` on a large checkout (WordPress, Drupal) takes seconds in
//! libgit2's `git_diff_index_to_workdir`. A [`StatusService`] owns a worker
//! thread that computes it; the UI only ever reads the last published
//! [`StatusSnapshot`] (a mutex-guarded `Arc` clone) and files requests:
//!
//! * [`StatusHandle::request_paths`] — paths reported by the file watcher;
//!   recomputed with a literal pathspec and merged into the cached result.
//! * [`StatusHandle::request_full`] — a full refresh (coalesced: any number of
//!   requests made while one is pending result in one walk).
//! * [`StatusHandle::invalidate`] — after the IDE itself changed the repository
//!   (commit, checkout, rollback…): results of walks already running are
//!   discarded (cancelled) and a fresh full refresh follows.
//! * [`StatusHandle::tick`] — periodic full refresh, at most every
//!   `max(min_full_interval, 4 × last full duration)`.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::{status_map_of, FileStatus, GitRepo, StatusEntry};

thread_local! {
    static SYNC_STATUS_CALLS: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn note_sync_status_call() {
    SYNC_STATUS_CALLS.with(|calls| calls.set(calls.get() + 1));
}

/// Test hook: how many full libgit2 status walks ([`GitRepo::status`],
/// [`GitRepo::status_map`]) ran on the calling thread. UI tests assert that
/// frames leave it unchanged.
pub fn sync_status_calls_on_current_thread() -> usize {
    SYNC_STATUS_CALLS.with(Cell::get)
}

/// One published working-tree status.
#[derive(Debug, Default)]
pub struct StatusSnapshot {
    /// Changed files, sorted by path.
    pub entries: Vec<StatusEntry>,
    /// Per-path status including propagated directory status. A refresh
    /// that found the same entries publishes the previous map again.
    pub map: Arc<HashMap<PathBuf, FileStatus>>,
    /// Current branch (status bar), read with the same refresh.
    pub branch: Option<String>,
    /// Increases with every published snapshot.
    pub generation: u64,
}

/// Counters for tests and diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusStats {
    pub full_runs: u64,
    pub partial_runs: u64,
    /// Results computed but dropped because [`StatusHandle::invalidate`] ran meanwhile.
    pub discarded: u64,
    pub last_full: Duration,
}

struct State {
    pending_full: bool,
    pending_paths: BTreeSet<PathBuf>,
    /// Bumped by `invalidate`; a walk started under an older epoch is discarded.
    epoch: u64,
    shutdown: bool,
    busy: bool,
    snapshot: Arc<StatusSnapshot>,
    has_snapshot: bool,
    last_full_finished: Option<Instant>,
    stats: StatusStats,
    /// Test hook: the worker parks after computing, before publishing.
    hold: bool,
    held: bool,
}

struct Shared {
    root: PathBuf,
    min_full_interval: Duration,
    coalesce: Duration,
    state: Mutex<State>,
    wake: Condvar,
    published: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// Cheap, cloneable access to a running [`StatusService`]. Every method only
/// takes a short mutex; none touches the repository.
#[derive(Clone)]
pub struct StatusHandle(Arc<Shared>);

impl std::fmt::Debug for StatusHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("StatusHandle").field(&self.0.root).finish()
    }
}

impl StatusHandle {
    pub fn root(&self) -> &Path {
        &self.0.root
    }

    /// The last published status (empty before the first walk finished).
    pub fn snapshot(&self) -> Arc<StatusSnapshot> {
        self.0.lock().snapshot.clone()
    }

    /// Whether a status has been published yet.
    pub fn has_snapshot(&self) -> bool {
        self.0.lock().has_snapshot
    }

    pub fn generation(&self) -> u64 {
        self.0.lock().snapshot.generation
    }

    pub fn stats(&self) -> StatusStats {
        self.0.lock().stats
    }

    /// Whether a walk is running or requested.
    pub fn is_busy(&self) -> bool {
        let state = self.0.lock();
        state.busy || state.pending_full || !state.pending_paths.is_empty()
    }

    /// Requests a full refresh; coalesced with pending requests.
    pub fn request_full(&self) {
        let mut state = self.0.lock();
        state.pending_full = true;
        state.pending_paths.clear();
        drop(state);
        self.0.wake.notify_all();
    }

    /// The repository changed under the IDE's own hands: drop the result of
    /// any walk in flight and refresh fully.
    ///
    /// Returns the generation current at the invalidation: every snapshot
    /// published later reflects a walk started after it.
    pub fn invalidate(&self) -> u64 {
        let mut state = self.0.lock();
        state.epoch += 1;
        state.pending_full = true;
        state.pending_paths.clear();
        let generation = state.snapshot.generation;
        drop(state);
        self.0.wake.notify_all();
        generation
    }

    /// Recomputes the status of `paths` (files or directories, absolute).
    /// Paths inside `.git` (index, HEAD, refs) or outside the work tree, and
    /// paths before the first full walk, turn into a full refresh.
    pub fn request_paths<I: IntoIterator<Item = PathBuf>>(&self, paths: I) {
        let root = &self.0.root;
        let mut state = self.0.lock();
        let mut changed = false;
        for path in paths {
            match classify(root, &path) {
                Request::Ignore => {}
                Request::Full => {
                    state.pending_full = true;
                    changed = true;
                }
                Request::Path(rel) => {
                    if !state.pending_full {
                        state.pending_paths.insert(rel);
                        changed = true;
                    }
                }
            }
        }
        if state.pending_full {
            state.pending_paths.clear();
        }
        drop(state);
        if changed {
            self.0.wake.notify_all();
        }
    }

    /// Periodic refresh: a full walk once the last one is older than
    /// `max(min_full_interval, 4 × its duration)`.
    pub fn tick(&self) {
        let mut state = self.0.lock();
        if state.busy || state.pending_full {
            return;
        }
        let interval = self.0.min_full_interval.max(state.stats.last_full * 4);
        if state
            .last_full_finished
            .is_none_or(|finished| finished.elapsed() >= interval)
        {
            state.pending_full = true;
            state.pending_paths.clear();
            drop(state);
            self.0.wake.notify_all();
        }
    }

    /// Test hook: while `hold` is set the worker parks after computing a
    /// result and before publishing it.
    #[doc(hidden)]
    pub fn hold_results_for_tests(&self, hold: bool) {
        self.0.lock().hold = hold;
        self.0.wake.notify_all();
    }

    /// Test hook: waits until the worker parked a computed result.
    #[doc(hidden)]
    pub fn wait_held_for_tests(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.0.lock();
        while !state.held {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .0
                .published
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poison| poison.into_inner())
                .0;
        }
        true
    }

    /// Blocks until a snapshot newer than `generation` is published and no
    /// work is pending (tests and command-line tools only).
    pub fn wait_idle_after(&self, generation: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.0.lock();
        loop {
            let idle = !state.busy && !state.pending_full && state.pending_paths.is_empty();
            if idle && state.snapshot.generation > generation {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .0
                .published
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poison| poison.into_inner())
                .0;
        }
    }
}

/// Owns the status worker of one repository; dropping it stops the worker
/// (without waiting for a walk in flight, whose result is discarded).
pub struct StatusService {
    handle: StatusHandle,
}

impl StatusService {
    /// Starts the worker for the repository whose work tree is `root` and
    /// requests the first full walk.
    pub fn start(root: PathBuf) -> StatusService {
        Self::with_intervals(root, Duration::from_secs(5), Duration::from_millis(40))
    }

    /// [`StatusService::start`] with an explicit minimum full-refresh interval
    /// and request-coalescing window.
    pub fn with_intervals(
        root: PathBuf,
        min_full_interval: Duration,
        coalesce: Duration,
    ) -> StatusService {
        let shared = Arc::new(Shared {
            root,
            min_full_interval,
            coalesce,
            state: Mutex::new(State {
                pending_full: true,
                pending_paths: BTreeSet::new(),
                epoch: 0,
                shutdown: false,
                busy: false,
                snapshot: Arc::new(StatusSnapshot::default()),
                has_snapshot: false,
                last_full_finished: None,
                stats: StatusStats::default(),
                hold: false,
                held: false,
            }),
            wake: Condvar::new(),
            published: Condvar::new(),
        });
        let worker = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("vcs-status".into())
            .spawn(move || run(worker));
        if let Err(error) = spawned {
            log::warn!("cannot start the VCS status worker: {error}");
        }
        StatusService {
            handle: StatusHandle(shared),
        }
    }

    pub fn handle(&self) -> StatusHandle {
        self.handle.clone()
    }
}

impl std::ops::Deref for StatusService {
    type Target = StatusHandle;
    fn deref(&self) -> &StatusHandle {
        &self.handle
    }
}

impl Drop for StatusService {
    fn drop(&mut self) {
        let mut state = self.handle.0.lock();
        state.shutdown = true;
        state.epoch += 1;
        drop(state);
        self.handle.0.wake.notify_all();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Ignore,
    Full,
    Path(PathBuf),
}

/// What a changed `path` asks of the status cache.
fn classify(root: &Path, path: &Path) -> Request {
    let Some(rel) = crate::relative_to_root(root, path) else {
        return Request::Ignore;
    };
    let mut components = rel.components();
    match components.next() {
        None => Request::Full,
        Some(first) if first.as_os_str() == ".git" => {
            // New objects alone change no status; index, HEAD and refs do.
            if components
                .next()
                .is_some_and(|c| c.as_os_str() == "objects")
            {
                Request::Ignore
            } else {
                Request::Full
            }
        }
        Some(_) => Request::Path(rel.to_path_buf()),
    }
}

enum Job {
    Full,
    Paths(Vec<PathBuf>),
}

fn run(shared: Arc<Shared>) {
    let mut repo: Option<GitRepo> = None;
    loop {
        // Wait for work, then let a burst of requests (watcher storms) gather.
        let mut state = shared.lock();
        while !state.shutdown && !state.pending_full && state.pending_paths.is_empty() {
            state = shared
                .wake
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
        }
        if state.shutdown {
            return;
        }
        if !shared.coalesce.is_zero() {
            drop(state);
            std::thread::sleep(shared.coalesce);
            state = shared.lock();
            if state.shutdown {
                return;
            }
        }
        let job = if state.pending_full || !state.has_snapshot {
            Job::Full
        } else {
            Job::Paths(
                std::mem::take(&mut state.pending_paths)
                    .into_iter()
                    .collect(),
            )
        };
        if matches!(job, Job::Full) {
            state.pending_paths.clear();
        }
        state.pending_full = false;
        state.busy = true;
        let epoch = state.epoch;
        let base = state.snapshot.clone();
        drop(state);

        if repo.is_none() {
            repo = GitRepo::discover(&shared.root);
        }
        let started = Instant::now();
        let computed = repo.as_ref().map(|repo| match &job {
            Job::Full => {
                let entries = repo.status_limited(&[]).unwrap_or_default();
                (entries, repo.current_branch())
            }
            Job::Paths(paths) => {
                let fresh = repo.status_limited(paths).unwrap_or_default();
                (
                    merge(&shared.root, &base.entries, paths, fresh),
                    base.branch.clone(),
                )
            }
        });
        let elapsed = started.elapsed();
        // Sorted and mapped before the lock is taken: the UI thread reads
        // the generation every frame and must not wait for 10,000 paths.
        // An unchanged status keeps the previous map (the same allocation),
        // so what is derived from it per snapshot is not derived again.
        let (mut entries, branch) = computed.unwrap_or_default();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let map = if base.entries == entries {
            base.map.clone()
        } else {
            Arc::new(status_map_of(&shared.root, &entries))
        };

        let mut state = shared.lock();
        while state.hold && !state.shutdown {
            state.held = true;
            shared.published.notify_all();
            state = shared
                .wake
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
        }
        state.held = false;
        state.busy = false;
        if state.shutdown {
            return;
        }
        if state.epoch != epoch {
            state.stats.discarded += 1;
            drop(state);
            shared.published.notify_all();
            continue;
        }
        match job {
            Job::Full => {
                state.stats.full_runs += 1;
                state.stats.last_full = elapsed;
                state.last_full_finished = Some(Instant::now());
            }
            Job::Paths(_) => state.stats.partial_runs += 1,
        }
        let generation = state.snapshot.generation + 1;
        state.snapshot = Arc::new(StatusSnapshot {
            entries,
            map,
            branch,
            generation,
        });
        state.has_snapshot = true;
        drop(state);
        shared.published.notify_all();
    }
}

/// Replaces the cached entries for `paths` (relative, files or directories)
/// with `fresh`, the pathspec-limited status of exactly those paths.
fn merge(
    root: &Path,
    base: &[StatusEntry],
    paths: &[PathBuf],
    fresh: Vec<StatusEntry>,
) -> Vec<StatusEntry> {
    let covered: Vec<PathBuf> = paths.iter().map(|p| root.join(p)).collect();
    let touched = |path: &Path| covered.iter().any(|c| path.starts_with(c));
    let mut out: Vec<StatusEntry> = base
        .iter()
        .filter(|e| !touched(&e.path) && !e.old_path.as_deref().is_some_and(touched))
        .cloned()
        .collect();
    out.extend(fresh);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(root: &Path, path: &str, status: FileStatus) -> StatusEntry {
        StatusEntry {
            path: root.join(path),
            status,
            staged: false,
            old_path: None,
        }
    }

    #[test]
    fn merge_replaces_only_requested_paths_and_their_children() {
        let root = Path::new("/r");
        let base = vec![
            entry(root, "a.php", FileStatus::Modified),
            entry(root, "dir/b.php", FileStatus::Untracked),
            entry(root, "keep.php", FileStatus::Added),
        ];
        let merged = merge(
            root,
            &base,
            &[PathBuf::from("a.php"), PathBuf::from("dir")],
            vec![entry(root, "dir/c.php", FileStatus::Untracked)],
        );
        let paths: Vec<_> = merged.iter().map(|e| e.path.clone()).collect();
        assert_eq!(
            paths,
            vec![root.join("keep.php"), root.join("dir/c.php")],
            "a.php became clean, dir/b.php was replaced by dir/c.php"
        );
    }

    #[test]
    fn git_internal_paths_turn_into_a_full_refresh() {
        let root = Path::new("/r");
        assert_eq!(classify(root, Path::new("/r/.git/index")), Request::Full);
        assert_eq!(classify(root, Path::new("/r/.git/HEAD")), Request::Full);
        assert_eq!(
            classify(root, Path::new("/r/.git/objects/ab/cd")),
            Request::Ignore
        );
        assert_eq!(classify(root, Path::new("/r")), Request::Full);
        assert_eq!(
            classify(root, Path::new("/elsewhere/a.php")),
            Request::Ignore
        );
        assert_eq!(
            classify(root, Path::new("/r/src/a.php")),
            Request::Path(PathBuf::from("src/a.php"))
        );
    }
}
