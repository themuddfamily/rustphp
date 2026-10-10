//! Accessibility in the application (roadmap §1.6): the Project view from the
//! keyboard (Alt+1 gives it the keyboard, a second Alt+1 hides it) and the
//! High Contrast theme.

use super::*;

impl IdeApp {
    /// Alt+1 (Project): shows the Project view and gives it the keyboard; when
    /// it already has the keyboard, hides it and returns to the editor (PyCharm).
    pub(super) fn toggle_project_view(&mut self, ctx: &egui::Context) {
        let shown = self.left_tool == LeftTool::Project && self.settings.appearance.show_tool_window_bars;
        let focused = self.project.as_ref().is_some_and(|p| p.tree.has_focus(ctx));
        if shown && focused {
            self.settings.appearance.show_tool_window_bars = false;
            self.focus_editor = true;
            return;
        }
        self.left_tool = LeftTool::Project;
        self.settings.appearance.show_tool_window_bars = true;
        if let Some(p) = &mut self.project {
            p.tree.request_focus();
        }
    }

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
