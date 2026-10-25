//! The manage.py tool window is part of the optional Python build only.
use super::*;

#[derive(Default)]
pub(super) struct State;

impl IdeApp {
    pub(super) fn open_manage_py_console(&mut self) {
        self.set_status("Python manage.py tools are not part of this build");
    }

    pub(super) fn manage_py_claims(&mut self, _ctx: &egui::Context, _action: Action) -> bool {
        false
    }

    pub(super) fn manage_py_console_view(&mut self, ui: &mut egui::Ui) {
        let _ = &self.manage_py;
        ui.label("Python manage.py tools are not part of this build");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_only_build_never_opens_manage_py() {
        let mut app = IdeApp::new_welcome(Settings::default());
        app.open_manage_py_console();
        assert_ne!(app.bottom, Some(BottomTool::ManagePy));
        assert!(!app.manage_py_claims(&egui::Context::default(), Action::CodeCompletion));
    }
}
