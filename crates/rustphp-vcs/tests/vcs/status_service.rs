//! Working-tree status off the UI thread: the background `StatusService`
//! matches a synchronous `git status`, merges watcher paths incrementally,
//! coalesces bursts, discards results invalidated while computing, and its
//! UI-side calls stay fast on a 20k-file repository while a walk runs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustphp_vcs::{FileStatus, GitRepo, StatusService};

const WAIT: Duration = Duration::from_secs(120);

/// A committed repository with `files` files spread over 100 directories.
fn repo_with_files(files: usize) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("work");
    std::fs::create_dir_all(&root).unwrap();
    let repo = git2::Repository::init(&root).unwrap();
    for i in 0..files {
        let dir = root.join(format!("src/d{:03}", i % 100));
        if i < 100 {
            std::fs::create_dir_all(&dir).unwrap();
        }
        std::fs::write(
            dir.join(format!("f{i}.php")),
            format!("<?php\n// file {i}\n"),
        )
        .unwrap();
    }
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = git2::Signature::now("Ann", "ann@example.com").unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .unwrap();
    let root = rustphp_core::vfs::canonicalize_plain(&root).unwrap();
    let root = GitRepo::discover(&root).unwrap().root().to_path_buf();
    (tmp, root)
}

fn file(root: &Path, i: usize) -> PathBuf {
    root.join(format!("src/d{:03}/f{i}.php", i % 100))
}

fn quiet(root: &Path) -> StatusService {
    StatusService::with_intervals(
        root.to_path_buf(),
        Duration::from_secs(3600),
        Duration::from_millis(20),
    )
}

#[test]
fn background_status_matches_synchronous_status() {
    let (_tmp, root) = repo_with_files(30);
    std::fs::write(file(&root, 3), "changed").unwrap();
    std::fs::remove_file(file(&root, 4)).unwrap();
    std::fs::create_dir_all(root.join("new/deep")).unwrap();
    std::fs::write(
        root.join("new/deep/x.txt"),
        "unrelated text, not a rename of f4",
    )
    .unwrap();
    let service = quiet(&root);
    assert!(service.wait_idle_after(0, WAIT));
    let snapshot = service.snapshot();
    let repo = GitRepo::discover(&root).unwrap();
    let mut expected = repo.status().unwrap();
    expected.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(snapshot.entries, expected);
    assert_eq!(*snapshot.map, repo.status_map());
    assert_eq!(snapshot.branch, repo.current_branch());
    assert_eq!(
        snapshot.map.get(&root.join("new")),
        Some(&FileStatus::Untracked)
    );
    assert_eq!(
        snapshot.map.get(&root.join("src")),
        Some(&FileStatus::Modified)
    );
}

#[test]
fn watcher_paths_update_the_cache_incrementally() {
    let (_tmp, root) = repo_with_files(30);
    let service = quiet(&root);
    assert!(service.wait_idle_after(0, WAIT));
    assert!(service.snapshot().entries.is_empty());
    let full_runs = service.stats().full_runs;

    // A modified file and a new untracked folder, reported by the watcher.
    std::fs::write(file(&root, 7), "edited").unwrap();
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(root.join("lib/new.php"), "<?php").unwrap();
    let generation = service.generation();
    service.request_paths([file(&root, 7), root.join("lib")]);
    assert!(service.wait_idle_after(generation, WAIT));
    let snapshot = service.snapshot();
    assert_eq!(
        snapshot.map.get(&file(&root, 7)),
        Some(&FileStatus::Modified)
    );
    assert_eq!(
        snapshot.map.get(&root.join("lib/new.php")),
        Some(&FileStatus::Untracked)
    );
    assert_eq!(
        snapshot.map.get(&root.join("lib")),
        Some(&FileStatus::Untracked)
    );
    let stats = service.stats();
    assert_eq!(stats.full_runs, full_runs, "no full walk for watcher paths");
    assert!(stats.partial_runs >= 1);

    // Reverting the file clears it; the untracked file stays.
    std::fs::write(file(&root, 7), "<?php\n// file 7\n").unwrap();
    let generation = service.generation();
    service.request_paths([file(&root, 7)]);
    assert!(service.wait_idle_after(generation, WAIT));
    let snapshot = service.snapshot();
    assert_eq!(snapshot.map.get(&file(&root, 7)), None);
    assert!(snapshot.map.contains_key(&root.join("lib/new.php")));
    assert_eq!(service.stats().full_runs, full_runs);

    // A deleted tracked file.
    std::fs::remove_file(file(&root, 8)).unwrap();
    let generation = service.generation();
    service.request_paths([file(&root, 8)]);
    assert!(service.wait_idle_after(generation, WAIT));
    assert_eq!(
        service.snapshot().map.get(&file(&root, 8)),
        Some(&FileStatus::Deleted)
    );
}

#[test]
fn request_bursts_coalesce_into_one_walk() {
    let (_tmp, root) = repo_with_files(30);
    let service = StatusService::with_intervals(
        root.clone(),
        Duration::from_secs(3600),
        Duration::from_millis(300),
    );
    assert!(service.wait_idle_after(0, WAIT));
    let before = service.stats();
    let generation = service.generation();
    for i in 0..200 {
        std::fs::write(file(&root, i % 30), format!("burst {i}")).unwrap();
        service.request_paths([file(&root, i % 30)]);
        if i % 50 == 0 {
            service.request_full();
        }
        service.tick();
    }
    assert!(service.wait_idle_after(generation, WAIT));
    let after = service.stats();
    assert_eq!(
        (after.full_runs + after.partial_runs) - (before.full_runs + before.partial_runs),
        1,
        "a burst of 200 watcher events and 4 full requests is one walk: {after:?}"
    );
    assert_eq!(service.snapshot().entries.len(), 30);
}

#[test]
fn invalidate_discards_a_result_computed_before_the_change() {
    let (_tmp, root) = repo_with_files(30);
    let service = quiet(&root);
    assert!(service.wait_idle_after(0, WAIT));
    service.hold_results_for_tests(true);
    service.request_full();
    assert!(
        service.wait_held_for_tests(WAIT),
        "the walk computed a result"
    );
    // The IDE commits/rolls back meanwhile: the parked result is stale.
    std::fs::write(file(&root, 1), "after").unwrap();
    let generation = service.generation();
    service.invalidate();
    service.hold_results_for_tests(false);
    assert!(service.wait_idle_after(generation, WAIT));
    let stats = service.stats();
    assert_eq!(stats.discarded, 1, "{stats:?}");
    assert_eq!(
        service.generation(),
        generation + 1,
        "only the fresh walk was published"
    );
    assert_eq!(
        service.snapshot().map.get(&file(&root, 1)),
        Some(&FileStatus::Modified)
    );
}

#[test]
fn dropping_the_service_stops_the_worker_without_blocking() {
    let (_tmp, root) = repo_with_files(30);
    let service = quiet(&root);
    let handle = service.handle();
    let started = Instant::now();
    drop(service);
    assert!(started.elapsed() < Duration::from_millis(50));
    // The handle stays usable (it just never updates again).
    let _ = handle.snapshot();
}

/// The frame-side calls (`snapshot`, `generation`, `request_paths`, `tick`)
/// return in under 5 ms on a 20k-file repository, even while a full walk runs.
#[test]
fn frame_side_calls_are_fast_on_a_large_repository() {
    let (_tmp, root) = repo_with_files(20_000);
    for i in (0..20_000).step_by(997) {
        std::fs::write(file(&root, i), "modified").unwrap();
    }
    let repo = GitRepo::discover(&root).unwrap();
    let sync = Instant::now();
    let expected = repo.status_map();
    let sync = sync.elapsed();

    let service = quiet(&root);
    let mut worst = Duration::ZERO;
    let mut calls = 0;
    let mut saw_busy = false;
    let deadline = Instant::now() + WAIT;
    while !service.has_snapshot() && Instant::now() < deadline {
        saw_busy |= service.is_busy();
        let started = Instant::now();
        let snapshot = service.snapshot();
        let _ = service.generation();
        service.request_paths([file(&root, 5)]);
        service.tick();
        let _ = snapshot.map.get(&file(&root, 5));
        worst = worst.max(started.elapsed());
        calls += 1;
        std::thread::sleep(Duration::from_micros(500));
    }
    assert!(service.wait_idle_after(0, WAIT));
    assert!(saw_busy);
    assert_eq!(*service.snapshot().map, expected);

    std::fs::write(file(&root, 12_345), "edited").unwrap();
    let generation = service.generation();
    let partial = Instant::now();
    service.request_paths([file(&root, 12_345)]);
    assert!(service.wait_idle_after(generation, WAIT));
    let partial = partial.elapsed();
    assert_eq!(
        service.snapshot().map.get(&file(&root, 12_345)),
        Some(&FileStatus::Modified)
    );
    eprintln!(
        "20k files: synchronous status_map {sync:?}; background full walk {:?}; \
         worst frame-side call {worst:?} over {calls} calls during the walk; \
         watcher-path refresh (incl. 20 ms coalescing) {partial:?}",
        service.stats().last_full
    );
    assert!(
        worst < Duration::from_millis(5),
        "frame-side call took {worst:?}"
    );
}

/// Before/after on a real checkout (not run by default):
/// `RUSTPHP_STATUS_TIMING_REPO=<work tree> cargo test -p rustphp-vcs --test vcs -- --ignored --nocapture status_service::`
#[test]
#[ignore]
fn status_timing_on_an_external_repository() {
    let Some(root) = std::env::var_os("RUSTPHP_STATUS_TIMING_REPO") else {
        return;
    };
    let repo = GitRepo::discover(Path::new(&root)).unwrap();
    let root = repo.root().to_path_buf();
    let mut sync = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        let map = repo.status_map();
        sync.push((started.elapsed(), map.len()));
    }
    let service = quiet(&root);
    let mut worst = Duration::ZERO;
    while !service.has_snapshot() {
        let started = Instant::now();
        let _ = service.snapshot();
        service.tick();
        worst = worst.max(started.elapsed());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(service.wait_idle_after(0, WAIT));
    let probe = root.join("index.php");
    let generation = service.generation();
    let started = Instant::now();
    service.request_paths([probe]);
    assert!(service.wait_idle_after(generation, WAIT));
    eprintln!(
        "{}: synchronous status_map (old per-refresh UI cost) {sync:?}; background full walk {:?}; \
         worst frame-side call during it {worst:?}; one watcher path {:?}",
        root.display(),
        service.stats().last_full,
        started.elapsed()
    );
}

/// A refresh that finds the same status publishes a new generation with the
/// previous map (same allocation): what the UI derives per map (changed-files
/// lists, the Git panel's entries) is not derived again every few seconds.
#[test]
fn an_unchanged_refresh_publishes_the_previous_map() {
    let (_tmp, root) = repo_with_files(30);
    std::fs::write(root.join("untracked.php"), "<?php").unwrap();
    let service = quiet(&root);
    assert!(service.wait_idle_after(0, WAIT));
    let first = service.snapshot();
    assert_eq!(first.entries.len(), 1);

    let generation = service.invalidate();
    assert!(service.wait_idle_after(generation, WAIT));
    let second = service.snapshot();
    assert!(second.generation > first.generation);
    assert_eq!(second.entries, first.entries);
    assert!(std::sync::Arc::ptr_eq(&second.map, &first.map));

    std::fs::write(file(&root, 2), "edited").unwrap();
    let generation = service.invalidate();
    assert!(service.wait_idle_after(generation, WAIT));
    let third = service.snapshot();
    assert_eq!(third.entries.len(), 2);
    assert!(!std::sync::Arc::ptr_eq(&third.map, &second.map));
    assert_eq!(*third.map, GitRepo::discover(&root).unwrap().status_map());
}
