//! A captured clipboard choice is tied to one document incarnation and selection.
use super::*;
use crate::editor::{string_paste, Caret};

pub(super) struct Prompt {
    document: rustpy_text::DocumentId,
    version: u64,
    carets: Vec<Caret>,
    text: String,
    payload: Option<crate::editor::commands::clipboard_payload::ClipboardPayload>,
    plan: string_paste::StringPastePlan,
}
#[derive(Copy, Clone)]
pub(super) enum Choice {
    Normal,
    Escaped,
    Raw,
    Cancel,
}
impl IdeApp {
    pub(super) fn open_string_paste(&mut self, index: usize, text: &str) -> bool {
        if !matches!(self.dialog, Dialog::None) {
            return false;
        }
        // Harmless literal text keeps the ordinary paste path without prompting.
        if !text
            .chars()
            .any(|c| c == '\\' || c == '\'' || c == '"' || c.is_control())
        {
            return false;
        }
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        let Some(plan) = string_paste::prepare(&tab.state, text) else {
            return false;
        };
        self.dialog = Dialog::StringPaste(Prompt {
            document: tab.state.doc.identity(),
            version: tab.state.doc.version(),
            carets: tab.state.carets.clone(),
            text: text.to_owned(),
            payload: self.clipboard_payload.clone(),
            plan,
        });
        true
    }
    pub(super) fn string_paste_events(&mut self, index: usize, events: &[ViewEvent]) {
        for event in events {
            if let ViewEvent::StringPaste(text) = event {
                self.open_string_paste(index, text);
            }
        }
    }
    fn finish_string_paste(&mut self, prompt: Prompt, choice: Choice) {
        if matches!(choice, Choice::Cancel) {
            self.focus_editor = true;
            return;
        }
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.state.doc.identity() == prompt.document)
        else {
            self.set_status("Paste target is no longer open");
            return;
        };
        let state = &self.tabs[index].state;
        if state.doc.version() != prompt.version
            || state.carets != prompt.carets
            || string_paste::prepare(state, &prompt.text).is_none()
        {
            self.set_status("Paste target changed; paste again");
            self.focus_editor = true;
            return;
        }
        let opts = self.edit_options_for(index);
        match choice {
            Choice::Normal => {
                self.tabs[index]
                    .state
                    .paste_payload(&prompt.text, prompt.payload.as_ref(), &opts)
            }
            Choice::Escaped | Choice::Raw => {
                let choice = if matches!(choice, Choice::Raw) {
                    prompt.plan.raw
                } else {
                    Some(prompt.plan.escaped)
                };
                if let Some(choice) = choice {
                    self.tabs[index].state.apply(
                        vec![choice.edit],
                        vec![Caret::at(choice.caret)],
                        rustpy_text::EditGroup::Separate,
                        Some("Paste"),
                    );
                }
            }
            Choice::Cancel => unreachable!(),
        }
        self.focus_editor = true;
    }
    pub(super) fn draw_string_paste(&mut self, ctx: &egui::Context, prompt: Prompt) {
        let mut selected = None;
        let mut open = true;
        let raw_available = prompt.plan.raw.is_some();
        ctx.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                selected = Some(Choice::Cancel);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::N) {
                selected = Some(Choice::Normal);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::R) && raw_available {
                selected = Some(Choice::Raw);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::E)
                || input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            {
                selected = Some(Choice::Escaped);
            }
        });
        egui::Window::new("Paste into Python String")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Treat clipboard text as literal string content?");
                ui.label(format!(
                    "Value preview: {}",
                    prompt.plan.value.chars().take(80).collect::<String>()
                ));
                ui.label(
                    "Escaped preserves the pasted value; Raw converts the whole string when safe.",
                );
                ui.horizontal(|ui| {
                    if ui.button("Normal (N)").clicked() {
                        selected = Some(Choice::Normal);
                    }
                    if ui.button("Escaped (Enter / E)").clicked() {
                        selected = Some(Choice::Escaped);
                    }
                    if ui
                        .add_enabled(raw_available, egui::Button::new("Raw (R)"))
                        .clicked()
                    {
                        selected = Some(Choice::Raw);
                    }
                    if ui.button("Cancel (Esc)").clicked() {
                        selected = Some(Choice::Cancel);
                    }
                });
            });
        if !open {
            selected = Some(Choice::Cancel);
        }
        match selected {
            Some(choice) => self.finish_string_paste(prompt, choice),
            None => self.dialog = Dialog::StringPaste(prompt),
        }
    }
}

#[cfg(test)]
mod tests {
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
                    app.string_paste_events(app.active.unwrap(), &actions);
                    for action in actions {
                        if let view::ViewEvent::Action(action) = action {
                            app.handle_action(action, ui.ctx());
                        }
                    }
                });
                app.dialogs(ui.ctx());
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

    fn fixture() -> (IdeApp, egui::Context) {
        let mut app = IdeApp::new(Settings::default(), None);
        app.push_tab(EditorState::from_text("x = 'πEND'", Language::Python));
        app.tabs[0]
            .state
            .set_carets(vec![Caret::at(TextSize::new(7))]);
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        frame(&mut app, &ctx, 0.0, vec![]);
        assert!(app.tabs[0].view.focused);
        (app, ctx)
    }
    fn paste(app: &mut IdeApp, ctx: &egui::Context) {
        frame(app, ctx, 0.1, vec![egui::Event::Paste("C:\temp".into())]);
        assert!(matches!(app.dialog, Dialog::StringPaste(_)));
        assert_eq!(app.tabs[0].state.doc.text(), "x = 'πEND'");
        assert!(!app.tabs[0].state.doc.can_undo());
    }
    #[test]
    fn real_paste_frame_escape_choice_is_one_undo_and_preserves_literal_value() {
        let (mut app, ctx) = fixture();
        paste(&mut app, &ctx);
        let selections = app.tabs[0].state.selections();
        frame(&mut app, &ctx, 0.2, plain(egui::Key::Enter));
        assert!(matches!(app.dialog, Dialog::None));
        assert_eq!(app.tabs[0].state.doc.text(), "x = 'πC:\\tempEND'");
        assert!(app.tabs[0].state.undo());
        assert_eq!(app.tabs[0].state.doc.text(), "x = 'πEND'");
        assert_eq!(app.tabs[0].state.selections(), selections);
        assert!(!app.tabs[0].state.doc.can_undo());
        assert!(app.tabs[0].state.redo());
        assert_eq!(app.tabs[0].state.doc.text(), "x = 'πC:\\tempEND'");
    }
    #[test]
    fn real_raw_choice_converts_whole_string_and_normal_choice_is_explicit() {
        let (mut app, ctx) = fixture();
        paste(&mut app, &ctx);
        frame(&mut app, &ctx, 0.2, plain(egui::Key::R));
        assert_eq!(app.tabs[0].state.doc.text(), "x = r'πC:\tempEND'");
        let (mut app, ctx) = fixture();
        paste(&mut app, &ctx);
        frame(&mut app, &ctx, 0.2, plain(egui::Key::N));
        assert_eq!(app.tabs[0].state.doc.text(), "x = 'πC:\tempEND'");
    }
    #[test]
    fn real_cancel_owns_keyboard_and_preserves_document_selection_history() {
        let (mut app, ctx) = fixture();
        paste(&mut app, &ctx);
        let selections = app.tabs[0].state.selections();
        frame(
            &mut app,
            &ctx,
            0.2,
            vec![egui::Event::Text("blocked".into())],
        );
        assert_eq!(app.tabs[0].state.doc.text(), "x = 'πEND'");
        frame(&mut app, &ctx, 0.3, plain(egui::Key::Escape));
        assert!(matches!(app.dialog, Dialog::None));
        assert_eq!(app.tabs[0].state.doc.text(), "x = 'πEND'");
        assert_eq!(app.tabs[0].state.selections(), selections);
        assert!(!app.tabs[0].state.doc.can_undo());
    }
    #[test]
    fn stale_version_or_selection_refuses_prepared_choice() {
        for text_mutation in [false, true] {
            let (mut app, ctx) = fixture();
            paste(&mut app, &ctx);
            if text_mutation {
                let opts = app.edit_options();
                app.tabs[0].state.insert_text("changed", &opts);
            } else {
                app.tabs[0]
                    .state
                    .set_carets(vec![Caret::at(TextSize::new(5))]);
            }
            let before = app.tabs[0].state.doc.text();
            let selections = app.tabs[0].state.selections();
            frame(&mut app, &ctx, 0.2, plain(egui::Key::Enter));
            assert!(matches!(app.dialog, Dialog::None));
            assert_eq!(app.tabs[0].state.doc.text(), before);
            assert_eq!(app.tabs[0].state.selections(), selections);
            assert!(app
                .status
                .as_ref()
                .is_some_and(|(message, _)| message.contains("changed")));
        }
    }
    #[test]
    fn replaced_document_or_new_readonly_guard_refuses_choice() {
        for replacement in [false, true] {
            let (mut app, ctx) = fixture();
            paste(&mut app, &ctx);
            if replacement {
                let carets = app.tabs[0].state.carets.clone();
                app.tabs[0].state = EditorState::from_text("x = 'πEND'", Language::Python);
                app.tabs[0].state.set_carets(carets);
            } else {
                app.tabs[0].state.doc.set_read_only(true);
            }
            frame(&mut app, &ctx, 0.2, plain(egui::Key::R));
            assert!(matches!(app.dialog, Dialog::None));
            assert_eq!(app.tabs[0].state.doc.text(), "x = 'πEND'");
            assert!(!app.tabs[0].state.doc.can_undo());
        }
    }
}
