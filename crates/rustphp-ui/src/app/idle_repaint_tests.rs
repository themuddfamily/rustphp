//! An idle IDE must not repaint every frame: once its background work is
//! done, only the caret blink (one frame per half period) wakes it.
use super::*;
use std::time::{Duration, Instant};

/// One full IDE frame at `time`; the delay egui asks the host to wait before
/// the next one (`Duration::MAX` when nothing is scheduled).
fn frame(app: &mut IdeApp, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) -> Duration {
    let mut native = eframe::Frame::_new_kittest();
    let output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1300.0, 850.0))),
            ..Default::default()
        },
        |ui| eframe::App::ui(app, ui, &mut native),
    );
    let delay = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(Duration::MAX, |v| v.repaint_delay);
    output.drop_without_applying_deltas();
    delay
}

/// Set in the child process that runs the measurement.
const ISOLATED: &str = "RUSTPHP_IDLE_REPAINT_CHILD";

#[test]
fn an_idle_app_with_no_pending_work_waits_for_the_caret_blink() {
    // The status bar polls while the process-wide task manager runs anything,
    // and other tests in this binary start tasks there. Measure in a process of
    // our own, so only this app's work counts (a slow CI runner made unrelated
    // tasks overlap the measurement).
    if std::env::var_os(ISOLATED).is_none() {
        let name = concat!(
            module_path!(),
            "::an_idle_app_with_no_pending_work_waits_for_the_caret_blink"
        );
        let name = name.split_once("::").map_or(name, |(_, rest)| rest);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(ISOLATED, "1");
        // The child is a separate IDE process: give it a configuration directory of
        // its own (the test isolation picks one per process) instead of sharing this
        // process's directory with the tests running here meanwhile.
        if std::env::var_os("RUSTPHP_CONFIG_DIR").is_some_and(|dir| {
            std::path::Path::new(&dir) == crate::test_isolation::config_dir(std::process::id())
        }) {
            child.env_remove("RUSTPHP_CONFIG_DIR");
        }
        let output = child.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.status.success() && text.contains("test result: ok. 1 passed"),
            "isolated idle measurement failed:\n{text}"
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.py");
    std::fs::write(
        &path,
        "import os\n\n\ndef main():\n    print(os.getcwd())\n",
    )
    .unwrap();
    let mut settings = Settings::default();
    // This measures an idle editor's caret timer, not an optional framework
    // detection balloon that may arrive after the first idle-looking frames.
    settings.testing.notify_detection = false;
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().to_path_buf()));
    app.open_file(&path);
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    let started = Instant::now();
    let now = || started.elapsed().as_secs_f64();
    frame(&mut app, &ctx, now(), vec![]);
    // First let startup work (analysis, indexes, tool windows) settle. It can
    // replace panels or post notifications; the idle measurement starts only
    // after a user focuses the editor in the settled window.
    let mut startup_idle = 0;
    while started.elapsed() < Duration::from_secs(60) && startup_idle < 8 {
        let delay = frame(&mut app, &ctx, now(), vec![]);
        startup_idle = if delay >= Duration::from_millis(100) {
            startup_idle + 1
        } else {
            0
        };
        std::thread::sleep(delay.min(Duration::from_millis(600)));
    }
    assert_eq!(startup_idle, 8, "startup work never settled");
    // Focus the editor through an actual pointer gesture (the caret blinks only there).
    let click = |pressed| egui::Event::PointerButton {
        pos: Pos2::new(700.0, 300.0),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut app,
        &ctx,
        now(),
        vec![
            egui::Event::PointerMoved(Pos2::new(700.0, 300.0)),
            click(true),
        ],
    );
    frame(&mut app, &ctx, now(), vec![click(false)]);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        app.active.map(|i| app.tabs[i].view.id),
        "the pointer gesture must focus the editor before measuring its blink"
    );
    // Run frames as a host would, sleeping for the requested delay.
    let mut idle_run = 0;
    let mut delays = Vec::new();
    // Focus changes after the click (frame, focused id, editor focused).
    let mut focus_changes = Vec::new();
    let mut last_focus = ctx.memory(|m| m.focused());
    // Where the previous frame's repaint requests came from (egui records the caller).
    let mut causes = Vec::new();
    // Tasks seen running during the measurement (they make the status bar poll).
    let mut seen_tasks = std::collections::BTreeSet::new();
    // Deployment uploads queued by file-system events (each keeps a 100 ms poll),
    // and whether a watcher burst was still settling.
    let mut seen_transfers = std::collections::BTreeSet::new();
    let mut fs_dirty_frames = 0;
    while started.elapsed() < Duration::from_secs(60) && idle_run < 8 {
        let delay = frame(&mut app, &ctx, now(), vec![]);
        let focus = ctx.memory(|m| m.focused());
        if focus != last_focus {
            focus_changes.push((
                delays.len(),
                focus,
                app.active.is_some_and(|i| app.tabs[i].view.focused),
            ));
            last_focus = focus;
        }
        delays.push(delay);
        causes.push(
            ctx.repaint_causes()
                .iter()
                .map(|cause| format!("{}:{}", cause.file, cause.line))
                .collect::<std::collections::BTreeSet<_>>(),
        );
        seen_tasks.extend(
            rustphp_core::TaskManager::global()
                .running()
                .iter()
                .map(|task| task.title.clone()),
        );
        seen_transfers.extend(
            app.deploy
                .pending_transfers()
                .into_iter()
                .map(|(_, label, paths)| format!("{label}: {paths}")),
        );
        fs_dirty_frames += usize::from(app.fs_dirty_since.is_some());
        if delay >= Duration::from_millis(100) {
            idle_run += 1;
        } else {
            idle_run = 0;
        }
        std::thread::sleep(delay.min(Duration::from_millis(600)));
    }
    let recent: Vec<_> = delays.iter().rev().take(12).collect();
    assert!(
        idle_run >= 8,
        "an idle app kept asking for frames sooner than 100 ms: {recent:?}; running tasks: {:?} (seen while measuring: {seen_tasks:?}); repaint requests of the preceding frames: {:?}; queued deployment changes seen: {seen_transfers:?}; frames with an unsettled watcher burst: {fs_dirty_frames}/{}; external changes: {:?}",
        rustphp_core::TaskManager::global()
            .running()
            .iter()
            .map(|task| task.title.clone())
            .collect::<Vec<_>>(),
        causes.iter().rev().take(6).collect::<Vec<_>>(),
        delays.len(),
        app.external_changes
    );
    // Idle frames wait for the blink: about half a period, never immediate,
    // and the blink itself is still scheduled (not stalled).
    let last = *delays.last().unwrap();
    assert!(
        last <= Duration::from_millis(600),
        "blink not scheduled: {last:?}; focus {:?}, editor view {:?}, focused view {}, dialog none {}, bottom {:?}, delays {recent:?}, focus changes {focus_changes:?}, notifications {:?}",
        ctx.memory(|m| m.focused()),
        app.active.map(|i| app.tabs[i].view.id),
        app.active.is_some_and(|i| app.tabs[i].view.focused),
        matches!(app.dialog, Dialog::None),
        app.bottom,
        app.notifications.items().iter().map(|n| (n.title.clone(), n.posted)).collect::<Vec<_>>(),
    );
}
