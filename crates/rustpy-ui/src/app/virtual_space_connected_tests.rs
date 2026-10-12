use super::*;
use crate::editor::view::{self, ViewConfig};
fn frame(app: &mut IdeApp, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
    ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 720.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            // Production ordering: keyboard owners run before editor input;
            // the real chooser paints after the editor and consumes its keys.
            app.global_shortcuts(ui);
            egui::CentralPanel::default().show(ui, |ui| {
                let opts = app.edit_options();
                let request_focus = std::mem::take(&mut app.focus_editor);
                let cfg = ViewConfig {
                    scheme: &app.scheme,
                    theme: &app.theme,
                    settings: &app.settings.editor,
                    opts: &opts,
                    keymap: &app.keymap,
                    font_size: 14.0,
                    search_highlights: &[],
                    request_focus,
                    run_lines: &[],
                    line_changes: &[],
                    breakpoints: &[],
                    exec_line: None,
                    inline_values: &[],
                    bookmarks: &[],
                    annotations: None,
                    coverage: &[],
                    keyboard: app.editor_keyboard(),
                };
                let tab = &mut app.tabs[app.active.unwrap()];
                let actions = view::show(ui, &mut tab.state, &mut tab.view, &cfg);
                for action in actions {
                    if let view::ViewEvent::Action(action) = action {
                        app.handle_action(action, ui.ctx());
                    }
                }
            });
            app.draw_choice_popup(ui.ctx());
        },
    )
    .drop_without_applying_deltas();
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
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
fn plain(keycode: egui::Key) -> Vec<egui::Event> {
    key(keycode, egui::Modifiers::NONE)
}

#[test]
fn real_tab_after_virtual_abbreviation_materializes_gap_instead_of_expanding() {
    let mut app = IdeApp::new(Settings::default(), None);
    app.settings.editor.allow_caret_after_end_of_line = true;
    app.templates = templates::builtin_templates();
    app.push_tab(EditorState::from_text("iter", Language::Python));
    app.tabs[0].state.set_virtual_space_policy(true, true);
    app.tabs[0]
        .state
        .set_virtual_carets(vec![crate::editor::state::virtual_space::VirtualCaret {
            anchor: rustpy_core::Position::new(0, 8),
            head: rustpy_core::Position::new(0, 8),
        }]);
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    frame(&mut app, &ctx, 0.0, vec![]);
    assert!(app.tabs[0].view.focused);
    assert_eq!(app.tabs[0].state.doc.text(), "iter");
    frame(&mut app, &ctx, 0.1, plain(egui::Key::Tab));
    assert_eq!(app.tabs[0].state.doc.text(), "iter        ");
    assert!(app.template_session.is_none());
    assert_eq!(
        app.tabs[0].state.virtual_caret(0).head,
        rustpy_core::Position::new(0, 12)
    );
    assert!(app.dispatch_editor_action(Action::Undo));
    assert_eq!(app.tabs[0].state.doc.text(), "iter");
    assert_eq!(
        app.tabs[0].state.virtual_caret(0).head,
        rustpy_core::Position::new(0, 8)
    );
    assert!(!app.tabs[0].state.doc.can_undo());
}
