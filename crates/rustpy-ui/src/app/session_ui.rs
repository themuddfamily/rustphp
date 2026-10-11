//! Shared editor-session restoration for project reopen and task contexts.
use super::*;
use crate::editor::session::SessionPosition;

impl IdeApp {
    pub(super) fn restore_editor_session(&mut self, file: &rustpy_settings::OpenFileState) {
        self.open_file(&file.path);
        let normalized = rustpy_core::vfs::normalize_path(&file.path);
        let Some(index) = self.active.filter(|&i| self.tabs.get(i).is_some_and(|tab| tab.state.path.as_deref() == Some(normalized.as_path()))) else { return };
        let loaded = !self.is_large_file_placeholder(index);
        let tab = &mut self.tabs[index];
        tab.view.restore_session_position(&mut tab.state, SessionPosition::from(file), loaded);
        tab.pinned = file.pinned;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(broken: bool) -> (tempfile::TempDir, IdeApp, rustpy_settings::OpenFileState) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.py");
        let text = (0..100).map(|n| format!("value_{n} = {n}\n")).collect::<String>();
        std::fs::write(&path, text).unwrap();
        let saved = rustpy_settings::OpenFileState { path: path.clone(), caret_line: 3, caret_column: 2, scroll_line: 45, pinned: true };
        let mut workspace = Workspace { open_files: vec![saved.clone()], active_file: Some(path), ..Default::default() };
        if broken {
            let path = dir.path().join("broken.py");
            std::fs::write(&path, b"# coding: utf-8\nvalue = '\xff'\n").unwrap();
            workspace.open_files.push(rustpy_settings::OpenFileState { path, caret_line: 99, caret_column: 9, scroll_line: 88, pinned: false });
        }
        workspace.save(dir.path()).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        let app = IdeApp::new(settings, Some(dir.path().to_path_buf()));
        (dir, app, saved)
    }

    #[test]
    fn project_and_task_sessions_keep_independent_scroll_before_layout() {
        let (dir, mut app, saved) = fixture(false);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.current_context().open_files, vec![saved.clone()]);
        app.save_workspace();
        assert_eq!(Workspace::load(dir.path()).open_files, vec![saved.clone()]);
        let context = app.current_context();
        app.restore_context(context, true);
        assert_eq!(app.current_context().open_files, vec![saved]);
    }

    #[test]
    fn rejected_session_file_does_not_replace_previous_caret_scroll_or_pin() {
        let (_dir, app, saved) = fixture(true);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.current_context().open_files, vec![saved]);
    }

    #[test]
    fn go_to_line_on_empty_placeholder_cancels_saved_positions_before_completion() {
        let (_dir, mut app, saved) = fixture(false);
        let tab = &mut app.tabs[0];
        tab.state = EditorState::from_text("", Language::Python);
        tab.state.path = Some(saved.path.clone());
        tab.view.restore_session_position(&mut tab.state, SessionPosition::from(&saved), false);
        app.dialog = Dialog::GoToLine("10".into());
        let ctx = egui::Context::default();
        let input = egui::RawInput { events: vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }], ..Default::default() };
        let _ = ctx.run(input, |ctx| app.dialogs(ctx));
        assert!(matches!(app.dialog, Dialog::None));
        let tab = &mut app.tabs[0];
        tab.state = EditorState::from_text(&(0..100).map(|n| format!("value_{n} = {n}\n")).collect::<String>(), Language::Python);
        tab.state.path = Some(saved.path);
        tab.view.complete_session_load(&mut tab.state);
        assert_eq!(tab.state.primary_position(), rustpy_core::Position::new(0, 0));
        assert_eq!(tab.view.session_position(&tab.state).scroll_line, 0);
    }

}
