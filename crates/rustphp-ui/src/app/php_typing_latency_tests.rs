//! PHP typing and completion latency on the performance driver's 5,000-line
//! top-level script (qa/performance `active_document`): complete IDE frames
//! on the UI thread, with completion and inlay hints computed off it as in
//! production.
//!
//! Release builds only (`cargo test --release`): an unoptimised build says
//! nothing about the targets. The bounds are the roadmap's keystroke frame
//! p95 under 16 ms and a lookup costing the UI thread well under the 100 ms
//! popup target, as UI-thread CPU time (a loaded machine delays a frame
//! without making it cost more).
use super::*;
use std::time::{Duration, Instant};

/// The driver's active document: 4,998 assignments and a final read.
pub(super) fn driver_script() -> String {
    let mut text = String::from("<?php\n");
    for i in 0..4998 {
        text.push_str(&format!("$value_{i:04} = {i};\n"));
    }
    text.push_str("$result = $value_4997;\n");
    text
}

fn frame(app: &mut IdeApp, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
    let mut native = eframe::Frame::_new_kittest();
    ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1300.0, 850.0))),
            ..Default::default()
        },
        |ui| eframe::App::ui(app, ui, &mut native),
    )
    .drop_without_applying_deltas();
}

/// CPU time the calling thread has used so far (a loaded machine delays a
/// frame without making it cost more).
fn thread_cpu_time() -> Option<Duration> {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid, writable timespec.
        let ok = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } == 0;
        ok.then(|| Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn cpu(run: impl FnOnce()) -> Duration {
    let before = thread_cpu_time();
    let started = Instant::now();
    run();
    match (before, thread_cpu_time()) {
        (Some(before), Some(after)) => after.saturating_sub(before),
        _ => started.elapsed(),
    }
}

fn percentile(samples: &mut [Duration], p: f64) -> Duration {
    samples.sort_unstable();
    samples[((samples.len() - 1) as f64 * p).round() as usize]
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

struct Fixture {
    app: IdeApp,
    ctx: egui::Context,
    time: f64,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("active.php");
        std::fs::write(&path, driver_script()).unwrap();
        let mut settings = Settings::default();
        settings.web_development.enabled = false;
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&path);
        app.php_native.async_in_tests = true;
        let index = app.active.unwrap();
        let end = app.tabs[index].state.doc.len();
        app.tabs[index]
            .state
            .set_carets(vec![crate::editor::Caret::at(end)]);
        app.focus_editor = true;
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut fixture = Self {
            app,
            ctx,
            time: 0.0,
            _dir: dir,
        };
        // Warm-up: first layout, the index and the first background analyses.
        for _ in 0..20 {
            fixture.idle(0.5);
        }
        fixture.settle();
        fixture.app.focus_editor = true;
        fixture.idle(0.5);
        assert_eq!(
            fixture.ctx.memory(|m| m.focused()),
            Some(fixture.app.tabs[index].view.id),
            "the editor must own keyboard focus before measuring"
        );
        fixture
    }

    fn idle(&mut self, step: f64) {
        self.time += step;
        frame(&mut self.app, &self.ctx, self.time, vec![]);
    }

    fn busy(&self) -> bool {
        self.app.php_native.completion_busy()
            || self.app.php_editor.hints_busy()
            || self.app.php_inspections.busy()
    }

    /// Lets the background analyses of the current text finish and land.
    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            self.idle(0.5);
            if !self.busy() {
                self.idle(0.5);
                if !self.busy() {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "background analyses never settled"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn input(&mut self, events: Vec<egui::Event>) -> Duration {
        self.time += 0.04;
        let (app, ctx, time) = (&mut self.app, &self.ctx, self.time);
        cpu(|| frame(app, ctx, time, events))
    }
}

/// Keystrokes at the end of the script (`x`, Backspace) and Ctrl+Space
/// lookups, as the driver types them: the UI thread's own time per frame.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release-only latency bounds (cargo test --release)"
)]
fn typing_and_completion_in_the_five_thousand_line_script_stay_off_the_ui_thread() {
    let mut f = Fixture::new();
    let mut idle = Vec::new();
    for _ in 0..10 {
        let (app, ctx) = (&mut f.app, &f.ctx);
        f.time += 0.04;
        let time = f.time;
        idle.push(cpu(|| frame(app, ctx, time, vec![])));
    }
    let idle_p50 = percentile(&mut idle, 0.5);
    let mut typing = Vec::new();
    let mut popup_frames = Vec::new();
    let mut popup_walls = Vec::new();
    for round in 0..12 {
        // Ctrl+Space: the request frame and the frame that opens the lookup
        // with the worker's result (the task's end wakes the UI; the frames
        // this loop runs while waiting stand in for that wake-up and are
        // not the lookup's cost).
        let started = Instant::now();
        let mut ui = f.input(vec![key(egui::Key::Space, egui::Modifiers::COMMAND)]);
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut opening = Duration::ZERO;
        while !f.app.completion.visible {
            assert!(
                Instant::now() < deadline,
                "the lookup never opened (round {round})"
            );
            std::thread::sleep(Duration::from_millis(1));
            let (app, ctx) = (&mut f.app, &f.ctx);
            f.time += 0.004;
            let time = f.time;
            opening = cpu(|| frame(app, ctx, time, vec![]));
        }
        ui += opening;
        let (app, ctx) = (&mut f.app, &f.ctx);
        f.time += 0.004;
        let time = f.time;
        ui += cpu(|| frame(app, ctx, time, vec![]));
        popup_walls.push(started.elapsed());
        popup_frames.push(ui);
        f.input(vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
        // A character and its deletion, each one frame.
        typing.push(f.input(vec![egui::Event::Text("x".into())]));
        typing.push(f.input(vec![key(egui::Key::Backspace, egui::Modifiers::NONE)]));
        // A typing pause: the background analyses start and finish.
        f.settle();
    }
    let typing_p95 = percentile(&mut typing, 0.95);
    let popup_ui_p95 = percentile(&mut popup_frames, 0.95);
    let popup_wall_p95 = percentile(&mut popup_walls, 0.95);
    eprintln!(
        "php 5,000-line script: idle frame p50 {idle_p50:?}; keystroke frame p95 {typing_p95:?}; \
         lookup UI-thread time p95 {popup_ui_p95:?}, wall p95 {popup_wall_p95:?}"
    );
    assert!(
        typing_p95 < Duration::from_millis(16),
        "keystroke frame p95 {typing_p95:?} (idle frame {idle_p50:?})"
    );
    assert!(
        popup_ui_p95 < Duration::from_millis(40),
        "the lookup cost the UI thread {popup_ui_p95:?} (idle frame {idle_p50:?})"
    );
}
