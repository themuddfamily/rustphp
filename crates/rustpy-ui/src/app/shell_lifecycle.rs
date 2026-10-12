//! Shell hooks distinguish File Exit from native Close Window. The shell owns
//! global orchestration; standalone apps keep their existing local close guards.
use super::IdeApp;
impl IdeApp {
    #[cfg(test)]
    pub(crate) fn testing_edit_active_document(&mut self, text: &str) {
        let active = self.active.expect("test requires an active editor");
        self.tabs[active].state.doc.insert(0, text);
    }
    pub(crate) fn manage_shell_lifecycle(&mut self) {
        self.shell_managed_window = true;
    }
    pub(crate) fn take_global_quit_request(&mut self) -> bool {
        std::mem::take(&mut self.shell_global_quit_requested)
    }
    pub(crate) fn defer_coordinated_close(&mut self, defer: bool) {
        self.shell_defer_committed_close = defer;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Action;
    use crate::app::Dialog;
    #[test]
    fn managed_file_exit_preserves_dirty_editor_for_global_guards_and_native_close_stays_local() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dirty.txt");
        std::fs::write(&path, "original").unwrap();
        let mut app = IdeApp::new_welcome(rustpy_settings::Settings::default());
        app.open_file(&path);
        app.tabs[0].state.doc.insert(0, "dirty ");
        app.manage_shell_lifecycle();
        let ctx = egui::Context::default();
        app.handle_action(Action::Exit, &ctx);
        assert!(app.take_global_quit_request());
        assert!(!app.take_global_quit_request());
        assert!(!app.exit_requested);
        assert!(app.tabs[0].has_unsaved_changes());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
        assert!(matches!(app.dialog, Dialog::None));
        app.request_exit();
        assert!(!app.take_global_quit_request());
        assert!(!app.exit_requested);
        assert!(
            app.layout.exit_prompt.is_some()
                || matches!(
                    app.dialog,
                    Dialog::ConfirmClose {
                        then_exit: true,
                        ..
                    }
                )
        );
    }
}
