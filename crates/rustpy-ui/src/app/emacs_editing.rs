//! Application route for the shared Emacs kill ring; ordinary clipboard actions stay separate.
use super::*;
use crate::editor::emacs::Kill;

impl IdeApp {
    /// Called only after the action dispatcher has established active-editor ownership.
    /// Returns whether this is an Emacs action, including a refused/no-op command.
    pub(super) fn emacs_action(&mut self, action: Action, ctx: &egui::Context) -> bool {
        let command = match action {
            Action::EmacsKillLine => Some(Kill::LineForward),
            Action::EmacsKillWordForward => Some(Kill::WordForward),
            Action::EmacsKillWordBackward => Some(Kill::WordBackward),
            Action::EmacsKillRegion => Some(Kill::Region),
            Action::EmacsCopyRegion | Action::EmacsYank | Action::EmacsYankPop
            | Action::EmacsTranspose => None,
            _ => return false,
        };
        if !matches!(self.dialog, Dialog::None) {
            self.emacs_editing.interrupt();
            return true;
        }
        let Some(index) = self.active.filter(|&index| index < self.tabs.len()) else {
            self.emacs_editing.interrupt();
            return true;
        };
        let options = self.edit_options_for(index);
        let publish = if let Some(command) = command {
            self.emacs_editing.kill(&mut self.tabs[index].state, command, &options)
        } else {
            match action {
                Action::EmacsCopyRegion => self.emacs_editing.copy_region(&self.tabs[index].state),
                Action::EmacsYank => {
                    self.emacs_editing.yank(&mut self.tabs[index].state);
                    false
                }
                Action::EmacsYankPop => {
                    self.emacs_editing.yank_pop(&mut self.tabs[index].state);
                    false
                }
                Action::EmacsTranspose => {
                    self.emacs_editing.transpose(&mut self.tabs[index].state);
                    false
                }
                _ => unreachable!(),
            }
        };
        if publish {
            if let Some(text) = self.emacs_editing.latest_text() {
                ctx.copy_text(text.clone());
                self.remember_copied(text);
            }
        }
        self.focus_editor = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, IdeApp) {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.txt");
        let second = directory.path().join("second.txt");
        std::fs::write(&first, "alpha beta\n").unwrap();
        std::fs::write(&second, "target\n").unwrap();
        let mut settings = Settings::default();
        settings.trust_project(directory.path());
        let mut app = IdeApp::new(settings, Some(directory.path().to_path_buf()));
        app.open_file(&first);
        app.open_file(&second);
        app.active = Some(0);
        (directory, app)
    }

    #[test]
    fn kills_publish_clipboard_and_yank_ring_crosses_documents_without_disk_edits() {
        let (directory, mut app) = app();
        let context = egui::Context::default();
        assert!(app.emacs_action(Action::EmacsKillLine, &context));
        assert_eq!(app.tabs[0].state.doc.text(), "\n");
        assert_eq!(app.clipboard_history.first().map(String::as_str), Some("alpha beta"));
        assert!(context.output_mut(|output| output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text == "alpha beta")
        })));
        app.active = Some(1);
        assert!(app.emacs_action(Action::EmacsYank, &context));
        assert_eq!(app.tabs[1].state.doc.text(), "alpha betatarget\n");
        assert_eq!(std::fs::read_to_string(directory.path().join("first.txt")).unwrap(), "alpha beta\n");
        assert_eq!(std::fs::read_to_string(directory.path().join("second.txt")).unwrap(), "target\n");
    }

    #[test]
    fn modal_and_missing_active_owner_never_replay_a_yank() {
        let (_directory, mut app) = app();
        let context = egui::Context::default();
        app.emacs_action(Action::EmacsKillLine, &context);
        app.active = Some(1);
        let before = app.tabs[1].state.doc.text();
        app.dialog = Dialog::GoToLine(String::new());
        assert!(app.emacs_action(Action::EmacsYank, &context));
        assert_eq!(app.tabs[1].state.doc.text(), before);
        app.dialog = Dialog::None;
        app.active = None;
        assert!(app.emacs_action(Action::EmacsYank, &context));
        assert_eq!(app.tabs[1].state.doc.text(), before);
    }
}
