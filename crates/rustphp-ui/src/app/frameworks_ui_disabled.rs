//! PHP-only handlers for Python framework panel actions.
use super::*;

impl IdeApp {
    pub(super) fn open_frameworks(&mut self) {
        self.set_status("Python framework support requires the python feature");
    }

    pub(super) fn framework_run_policy(&self, _cfg: &mut RunConfig) {}

    pub(super) fn framework_model_saved(&mut self, _path: &Path) {}

    pub(super) fn framework_shell(&mut self, _django: bool) {
        self.set_status("Python framework shells require the python feature");
    }

    pub(super) fn framework_settings_page(&mut self, ui: &mut egui::Ui) {
        ui.label("Python framework support requires the python feature");
    }

    pub(super) fn framework_template_related(&mut self) -> bool {
        false
    }

    pub(super) fn framework_create_template(&mut self, _name: &str) {}

    pub(super) fn framework_document_completion(&mut self, _explicit: bool) -> bool {
        false
    }

    // These are called after PHP/Twig/Blade navigation has had its chance.
    pub(super) fn template_url_declaration(&mut self, _offset: TextSize) -> bool {
        false
    }

    pub(super) fn jinja_macro_navigation(&mut self, _offset: TextSize) -> bool {
        false
    }

    pub(super) fn template_link_navigation(&mut self, _offset: TextSize) -> bool {
        false
    }
}
