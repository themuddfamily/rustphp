//! Editor actions that need the application (roadmap §1.2, §1.3, §1.6):
//! Cut / Copy / Paste run as actions (Edit menu, editor context menu, Find
//! Action and the Shift+Delete / Ctrl+Insert / Shift+Insert chords, which
//! egui only turns into clipboard events on Windows), macro recording of
//! actions the editor performs itself, and the docstring stub that Enter
//! inside `"""|"""` under a `def` inserts.

use super::*;

/// Text on the system clipboard (`None` when it is empty or unavailable).
fn read_system_clipboard() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    cb.get_text()
        .ok()
        .map(|t| t.replace("\r\n", "\n"))
        .filter(|t| !t.is_empty())
}

impl IdeApp {
    /// Adds copied text to *Paste from History*.
    pub(super) fn remember_copied(&mut self, text: String) {
        if !text.is_empty() {
            self.clipboard_history.retain(|t| t != &text);
            self.clipboard_history.insert(0, text);
            self.clipboard_history.truncate(30);
        }
    }

    /// Text to paste: the system clipboard, else the latest copy inside the IDE.
    pub(super) fn clipboard_text(&self) -> Option<String> {
        read_system_clipboard().or_else(|| self.clipboard_history.first().cloned())
    }

    /// Cut / Copy / Paste on the active editor.
    pub(super) fn clipboard_action(&mut self, action: Action, ctx: &egui::Context) {
        let Some(i) = self.active.filter(|&i| i < self.tabs.len()) else {
            return;
        };
        match action {
            Action::Cut | Action::Copy => {
                let text = if action == Action::Cut {
                    self.tabs[i].state.cut()
                } else {
                    self.tabs[i].state.copy_text()
                };
                if text.is_empty() {
                    return;
                }
                ctx.copy_text(text.clone());
                self.remember_copied(text);
            }
            _ => {
                let Some(text) = self.clipboard_text() else {
                    self.set_status("The clipboard is empty");
                    return;
                };
                if text.len() > view::LARGE_PASTE_BYTES {
                    self.dialog = Dialog::ConfirmPaste(text);
                    return;
                }
                let opts = self.edit_options();
                self.tabs[i].state.paste(&text, &opts);
            }
        }
        self.focus_editor = true;
    }

    /// A clipboard chord pressed while another widget (a text field) has the
    /// keyboard focus becomes egui's own clipboard event for that widget.
    pub(super) fn forward_clipboard_chord(
        ui: &mut egui::Ui,
        action: Action,
        key: egui::Key,
        mods: egui::Modifiers,
    ) {
        let event = match action {
            Action::Cut => Some(egui::Event::Cut),
            Action::Copy => Some(egui::Event::Copy),
            _ => read_system_clipboard().map(egui::Event::Paste),
        };
        ui.input_mut(|i| {
            if let Some(pos) = i.events.iter().position(|e| matches!(e, egui::Event::Key { key: k, pressed: true, modifiers: m, .. } if *k == key && *m == mods)) {
                match event {
                    Some(ev) => i.events[pos] = ev,
                    None => {
                        i.events.remove(pos);
                    }
                }
            }
        });
    }

    /// An action the editor view ran itself (keyboard or context menu).
    pub(super) fn editor_action_performed(&mut self, i: usize, action: Action) {
        self.learn_observe(action);
        self.macro_record_action(action);
        // Escape in the editor closes the find bar too (and still drops extra
        // carets and the selection), as in PyCharm.
        if action == Action::Escape && self.find.visible {
            self.close_find_bar();
        }
        if action == Action::Enter
            && self.settings.editor.insert_docstring_stub
            && self.active == Some(i)
            && self
                .tabs
                .get_mut(i)
                .is_some_and(|t| t.state.prepare_docstring_stub())
        {
            let version = self.tabs[i].state.doc.version();
            self.generate_docstring();
            if self.tabs[i].state.doc.version() != version {
                // Enter was pressed: continue on the summary line under the quotes.
                self.tabs[i].state.caret_to_docstring_summary();
            }
        }
    }
}
