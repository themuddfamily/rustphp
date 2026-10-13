//! Actual PTY/App focus and announcement ownership; no shell input injection.
use super::*;
use std::time::{Duration, Instant};

struct Fixture {
    app: IdeApp,
    ctx: egui::Context,
    _root: tempfile::TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for tab in &mut self.app.terminal_panel.tabs {
            tab.terminal.kill();
        }
    }
}
fn fixture() -> Option<Fixture> {
    let python = ["python3", "python"]
        .into_iter()
        .find_map(|name| which::which(name).ok())?;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("π.py");
    std::fs::write(&path, "π = 1\n").unwrap();
    let mut settings = Settings::default();
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().into()));
    app.open_file(&path);
    app.bottom = Some(BottomTool::Terminal);
    app.theme = UiTheme::high_contrast();
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    ctx.enable_accesskit();
    let mut fixture = Fixture {
        app,
        ctx,
        _root: root,
    };
    fixture
        .app
        .terminal_panel
        .open_command(
            "Unicode PTY",
            &python.to_string_lossy(),
            &[
                "-c".into(),
                "import sys,time; sys.stdout.write('π😀'); sys.stdout.flush(); time.sleep(60)"
                    .into(),
            ],
            fixture._root.path(),
            &[],
        )
        .unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !fixture.app.terminal_panel.tabs[0]
        .terminal
        .contents()
        .contains("π😀")
    {
        fixture.app.terminal_panel.poll();
        assert!(Instant::now() < until, "actual PTY output");
        std::thread::sleep(Duration::from_millis(10));
    }
    Some(fixture)
}
fn frame(
    app: &mut IdeApp,
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 800.0))),
            ..Default::default()
        },
        |ui| {
            app.global_shortcuts(ui);
            egui::CentralPanel::default().show(ui, |ui| app.bottom_panel(ui));
            app.dialogs(ui.ctx());
        },
    );
    let update = output.platform_output.accesskit_update.clone().unwrap();
    output.drop_without_applying_deltas();
    update
}
fn focus_controls() -> Vec<egui::Event> {
    let modifiers = egui::Modifiers::CTRL | egui::Modifiers::ALT;
    vec![
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::Key {
            key: egui::Key::F6,
            physical_key: Some(egui::Key::F6),
            pressed: true,
            repeat: false,
            modifiers,
        },
        egui::Event::Key {
            key: egui::Key::F6,
            physical_key: Some(egui::Key::F6),
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}
#[test]
fn actual_terminal_group_announces_unicode_and_keyboard_returns_to_tool_controls() {
    let Some(mut fixture) = fixture() else {
        return;
    };
    let ctx = fixture.ctx.clone();
    let app = &mut fixture.app;
    frame(app, &ctx, 0.0, vec![]);
    let update = frame(app, &ctx, 0.1, vec![]);
    assert!(app.terminal_panel.focused);
    let (status_id, status) = update
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::Status
                && node
                    .label()
                    .is_some_and(|text| text.starts_with("Terminal Unicode PTY."))
        })
        .unwrap();
    assert!(status.label().unwrap().contains("π😀"));
    assert!(status.label().unwrap().contains("Ctrl Alt F6"));
    assert!(update
        .nodes
        .iter()
        .any(|(_, node)| node.role() == egui::accesskit::Role::Group
            && node.label() == Some("Terminal Unicode PTY")
            && node.children().contains(status_id)));
    let controls = frame(app, &ctx, 0.2, focus_controls());
    assert!(
        !app.terminal_panel.focused,
        "actual CtrlAltF6 escapes terminal's Tab lock without sending shell keys"
    );
    assert!(controls.nodes.iter().any(|(_, node)| node
        .label()
        .is_some_and(|text| text.starts_with("Terminal tool window controls. Press Tab"))));
    assert_eq!(app.tabs[0].state.doc.text(), "π = 1\n");
    assert!(!app.tabs[0].state.doc.can_undo());
}
#[test]
fn actual_settings_owner_suppresses_terminal_status_before_settings_paints() {
    let Some(mut fixture) = fixture() else {
        return;
    };
    let ctx = fixture.ctx.clone();
    let app = &mut fixture.app;
    frame(app, &ctx, 0.0, vec![]);
    frame(app, &ctx, 0.1, vec![]);
    assert!(app.terminal_panel.focused);
    app.handle_action(Action::Settings, &ctx);
    assert!(!matches!(app.dialog, Dialog::None));
    let update = frame(app, &ctx, 0.2, vec![]);
    assert!(!update
        .nodes
        .iter()
        .any(|(_, node)| node.role() == egui::accesskit::Role::Status
            && node
                .label()
                .is_some_and(|text| text.starts_with("Terminal Unicode PTY."))));
    assert_eq!(app.tabs[0].state.doc.text(), "π = 1\n");
    assert!(!app.tabs[0].state.doc.can_undo());
}

fn menu_key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    vec![
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        },
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}
#[test]
fn actual_terminal_keyboard_menu_exposes_select_all_and_preserves_source() {
    let Some(mut fixture) = fixture() else { return };
    let ctx = fixture.ctx.clone();
    let app = &mut fixture.app;
    frame(app, &ctx, 0.0, vec![]);
    frame(app, &ctx, 0.1, vec![]);
    assert!(app.terminal_panel.focused);
    let sessions = app.run_panel.sessions.len();
    frame(
        app,
        &ctx,
        0.2,
        menu_key(egui::Key::F10, egui::Modifiers::SHIFT),
    );
    let menu = frame(app, &ctx, 0.3, vec![]);
    assert!(egui::Popup::is_any_open(&ctx));
    for label in ["Paste Ctrl+Shift+V", "Select All"] {
        assert!(
            menu.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label)),
            "{label}"
        );
    }
    assert_eq!(
        app.run_panel.sessions.len(),
        sessions,
        "ShiftF10 must not run source"
    );
    frame(
        app,
        &ctx,
        0.4,
        menu_key(egui::Key::Escape, egui::Modifiers::NONE),
    );
    assert!(!egui::Popup::is_any_open(&ctx));
    assert_eq!(app.tabs[0].state.doc.text(), "π = 1\n");
    assert!(!app.tabs[0].state.doc.can_undo());
}
