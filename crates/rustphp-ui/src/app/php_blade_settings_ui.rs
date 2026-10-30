//! Project-persisted custom directive rows, independent of template code style.
use super::*;
use rustphp_project::php::blade::{BladeSettings, CustomDirective};
#[derive(Default)]
pub(super) struct State {
    root: Option<PathBuf>,
    settings: BladeSettings,
    error: Option<String>,
}
impl IdeApp {
    pub(super) fn page_php_blade(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.project.as_ref().map(|project| project.root.clone()) else {
            ui.label(crate::i18n::tr_static("Open a project to configure Blade."));
            return;
        };
        let state = &mut self.settings_ui.php.blade;
        if state.root.as_ref() != Some(&root) {
            state.root = Some(root.clone());
            match BladeSettings::read(&root) {
                Ok(settings) => {
                    state.settings = settings;
                    state.error = None;
                }
                Err(error) => {
                    state.settings = BladeSettings::default();
                    state.error = Some(error);
                }
            }
        }
        ui.heading(crate::i18n::tr_static("Custom Blade directives"));
        let mut remove = None;
        egui::Grid::new("php-blade-directives")
            .striped(true)
            .show(ui, |ui| {
                for label in [
                    "Directive name",
                    "Closing directive",
                    "Else directive",
                    "PHP arguments",
                    "Conditional block",
                ] {
                    ui.label(crate::i18n::tr_static(label));
                }
                ui.end_row();
                for (index, directive) in state.settings.custom_directives.iter_mut().enumerate() {
                    ui.add(egui::TextEdit::singleline(&mut directive.name).desired_width(115.0));
                    let mut end = directive.end.clone().unwrap_or_default();
                    if ui
                        .add(egui::TextEdit::singleline(&mut end).desired_width(115.0))
                        .changed()
                    {
                        directive.end = (!end.is_empty()).then_some(end);
                    }
                    let mut branch = directive.branch.clone().unwrap_or_default();
                    if ui
                        .add(egui::TextEdit::singleline(&mut branch).desired_width(115.0))
                        .changed()
                    {
                        directive.branch = (!branch.is_empty()).then_some(branch);
                    }
                    ui.checkbox(&mut directive.php_arguments, "");
                    ui.checkbox(&mut directive.conditional, "");
                    if ui.button(crate::i18n::tr_static("Remove")).clicked() {
                        remove = Some(index);
                    }
                    ui.end_row();
                }
            });
        if let Some(index) = remove {
            state.settings.custom_directives.remove(index);
        }
        if ui.button(crate::i18n::tr_static("Add directive")).clicked() {
            state
                .settings
                .custom_directives
                .push(CustomDirective::default());
        }
        let save = ui
            .button(crate::i18n::tr_static("Save Blade directives"))
            .clicked();
        if let Some(error) = &state.error {
            ui.colored_label(self.theme.error, error);
        }
        if save {
            let mut settings = state.settings.clone();
            for directive in &mut settings.custom_directives {
                directive.name = directive.name.trim().trim_start_matches('@').to_string();
                for name in [&mut directive.end, &mut directive.branch] {
                    if let Some(value) = name {
                        *value = value.trim().trim_start_matches('@').to_string();
                        if value.is_empty() {
                            *name = None;
                        }
                    }
                }
            }
            match settings.save(&root) {
                Ok(()) => {
                    state.settings = settings.clone();
                    state.error = None;
                    for tab in &mut self.tabs {
                        if tab.state.language == Language::Blade {
                            tab.state
                                .set_blade_directives(settings.custom_directives.clone());
                        }
                    }
                    self.set_status(crate::i18n::tr_static("Blade directives saved."));
                }
                Err(error) => state.error = Some(error),
            }
        }
    }
}
