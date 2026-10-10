//! Accessibility in the application (roadmap §1.6): the High Contrast theme.
//! (Alt+1 and the Project view's keyboard handling are in `app.rs` and
//! `project_tree.rs`.)

use super::*;

impl IdeApp {
    /// Selects UI theme `name` ("Dark", "Light" or "High Contrast"). High
    /// Contrast brings the High Contrast editor scheme; leaving it brings back
    /// the scheme last used with the new theme. Does not save.
    pub(super) fn set_ui_theme(&mut self, name: &str, ctx: &egui::Context) {
        if name == self.theme.name() {
            return;
        }
        if name != "High Contrast" {
            self.switch_theme(name != "Light", ctx);
            return;
        }
        // Remember the scheme in use, to restore it when High Contrast is left.
        if self.scheme.dark == self.theme.dark && !self.theme.high_contrast {
            if self.theme.dark {
                self.settings.appearance.dark_scheme = self.scheme.name.clone();
            } else {
                self.settings.appearance.light_scheme = self.scheme.name.clone();
            }
        }
        self.theme = UiTheme::high_contrast();
        self.settings.appearance.theme = "High Contrast".into();
        if let Some(s) = settings_ui::scheme_by_name("High Contrast") {
            self.scheme = s;
        }
        self.settings.editor.color_scheme = self.scheme.name.clone();
        self.apply_ui_font_size(ctx);
    }
}
