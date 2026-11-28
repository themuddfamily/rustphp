//! Git status on the UI thread: frames, the Local Changes view, the commit
//! dialog refresh and watcher bursts only read the background snapshot; the
//! counting hook proves no libgit2 work-tree walk runs on the frame thread.
use super::*;
use std::time::{Duration, Instant};

fn git(repo: &GitRepo, args: &[&str]) {
    let mut all = vec![
        "-c",
        "user.name=Ann",
        "-c",
        "user.email=ann@example.com",
        "-c",
        "commit.gpgsign=false",
    ];
    all.extend_from_slice(args);
    repo.run_git(&all).unwrap();
}

/// A committed repository with `files` PHP files over 100 folders.
fn repository(files: usize) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::plain_path::canonicalize(tmp.path())
        .unwrap()
        .join("work");
    std::fs::create_dir_all(&root).unwrap();
    let repo = GitRepo::init(&root).unwrap();
    for i in 0..files {
        let dir = root.join(format!("src/d{:03}", i % 100));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("f{i}.php")), format!("<?php\n// {i}\n")).unwrap();
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "init"]);
    let root = repo.root().to_path_buf();
    (tmp, root)
}

fn file(root: &Path, i: usize) -> PathBuf {
    root.join(format!("src/d{:03}/f{i}.php", i % 100))
}

fn app_for(root: &Path) -> IdeApp {
    let mut settings = Settings::default();
    settings.trust_project(root);
    IdeApp::new(settings, Some(root.into()))
}

/// One frame's VCS work: the project-tree/branch refresh and the Git tool
/// window (Local Changes) painting.
fn frame(app: &mut IdeApp, ctx: &egui::Context, now: f64) {
    app.refresh_git(now);
    let root = app.project.as_ref().unwrap().root.clone();
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let git = app.project.as_ref().and_then(|p| p.git.as_ref());
        let _ = app.git_panel.ui(ui, &app.theme, git, &root, now);
    });
    output.drop_without_applying_deltas();
}

fn frames_until(
    app: &mut IdeApp,
    ctx: &egui::Context,
    now: &mut f64,
    done: impl Fn(&IdeApp) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !done(app) {
        assert!(
            Instant::now() < deadline,
            "background status never arrived: tree {:?}, panel {:?}, branch {:?}, feed {:?}",
            app.project.as_ref().map(|p| p.tree.vcs_status.clone()),
            app.git_panel.entries,
            app.project.as_ref().map(|p| p.git_branch.clone()),
            app.git_panel.status_feed.as_ref().map(|f| (
                f.root().to_path_buf(),
                f.generation(),
                f.stats()
            )),
        );
        frame(app, ctx, *now);
        *now += 0.05;
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn status(app: &IdeApp, path: &Path) -> Option<rustphp_vcs::FileStatus> {
    app.project.as_ref()?.tree.vcs_status.get(path).copied()
}

#[test]
fn frames_read_cached_git_status_and_never_walk_the_work_tree() {
    let (_tmp, root) = repository(20);
    std::fs::write(file(&root, 3), "edited").unwrap();
    std::fs::write(root.join("new.php"), "<?php").unwrap();
    let mut app = app_for(&root);
    let ctx = egui::Context::default();
    let mut now = 0.0;
    let walks = rustphp_vcs::sync_status_calls_on_current_thread();

    // Project tree colours, Local Changes and the status-bar branch arrive.
    frames_until(&mut app, &ctx, &mut now, |app| {
        status(app, &file(&root, 3)) == Some(rustphp_vcs::FileStatus::Modified)
            && app
                .git_panel
                .entries
                .iter()
                .any(|e| e.path == file(&root, 3))
            && app
                .git_panel
                .entries
                .iter()
                .any(|e| e.path == root.join("new.php"))
            && app.project.as_ref().unwrap().git_branch.is_some()
    });
    assert_eq!(
        status(&app, &root.join("new.php")),
        Some(rustphp_vcs::FileStatus::Untracked)
    );
    assert_eq!(
        status(&app, &root.join("src")),
        Some(rustphp_vcs::FileStatus::Modified)
    );

    // An edit reported by the file watcher is merged incrementally.
    let feed = app.git_panel.status_feed.clone().unwrap();
    let full_runs = feed.stats().full_runs;
    std::fs::write(file(&root, 9), "typed").unwrap();
    app.vcs_status_feeds.note_paths(&[file(&root, 9)]);
    frames_until(&mut app, &ctx, &mut now, |app| {
        status(app, &file(&root, 9)) == Some(rustphp_vcs::FileStatus::Modified)
    });
    assert_eq!(
        feed.stats().full_runs,
        full_runs,
        "no full walk for one watcher path"
    );

    // Opening the commit dialog refreshes in the background; Commit waits
    // for the fresh list instead of committing from a stale one.
    std::fs::write(file(&root, 11), "also").unwrap();
    let git_root = root.clone();
    let repo = GitRepo::discover(&git_root).unwrap();
    app.git_panel.message = "msg".into();
    app.git_panel.refresh(&repo, now);
    assert!(app.git_panel.status_refreshing());
    assert!(!app.git_panel.can_commit());
    frames_until(&mut app, &ctx, &mut now, |app| {
        !app.git_panel.status_refreshing()
            && app
                .git_panel
                .entries
                .iter()
                .any(|e| e.path == file(&root, 11))
    });
    assert!(app.git_panel.can_commit());

    // The IDE forced a refresh (after checkout, rollback…): still background.
    app.project.as_mut().unwrap().git_refreshed = -100.0;
    let generation = feed.generation();
    frames_until(&mut app, &ctx, &mut now, |_| feed.generation() > generation);

    assert_eq!(
        rustphp_vcs::sync_status_calls_on_current_thread(),
        walks,
        "a frame walked the work tree with libgit2 on the UI thread"
    );
}

// A latency bound on a 20 000-file repository: debug builds (and Windows file
// creation) take minutes before the first frame.
// `frames_read_cached_git_status_and_never_walk_the_work_tree` keeps the
// UI-thread property in every build.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release-only latency bounds (cargo test --release)"
)]
fn frame_side_git_refresh_stays_under_5ms_on_a_20k_file_repository() {
    let (_tmp, root) = repository(20_000);
    for i in (0..20_000).step_by(1_000) {
        std::fs::write(file(&root, i), "modified").unwrap();
    }
    let mut app = app_for(&root);
    let mut worst = 0.0f64;
    let mut frames = 0;
    let mut now = 0.0;
    let deadline = Instant::now() + Duration::from_secs(180);
    while status(&app, &file(&root, 1_000)).is_none() {
        assert!(Instant::now() < deadline, "background status never arrived");
        let started = Instant::now();
        app.refresh_git(now);
        worst = worst.max(started.elapsed().as_secs_f64());
        frames += 1;
        now += 0.05;
        std::thread::sleep(Duration::from_millis(5));
    }
    let tree = &app.project.as_ref().unwrap().tree.vcs_status;
    // The modified PHP files (the IDE may add its own untracked `.rustphp` files).
    assert_eq!(
        tree.keys()
            .filter(|p| p.starts_with(root.join("src")) && p.extension().is_some())
            .count(),
        20
    );
    eprintln!(
        "20k-file repository: worst refresh_git frame call {:.3} ms over {frames} frames",
        worst * 1e3
    );
    assert!(
        worst < 0.005,
        "frame-side Git refresh took {:.3} ms",
        worst * 1e3
    );
}
