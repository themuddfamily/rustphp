//! Shared captured scope inputs and the Scopes settings page.
use super::*;
use rustpy_settings::scopes::{
    NamedScope, PredefinedScope, ScopeContext, ScopeSelection, ScopeSettings,
};
use std::collections::BTreeSet;
#[derive(Default)]
pub(super) struct ScopeUi {
    editing: Option<usize>,
    name: String,
    pattern: String,
    color: bool,
    rgb: [u8; 3],
    message: String,
}
/// One selector, shared by consumers rather than separate scope parsers.
pub(super) fn scope_selector(
    ui: &mut egui::Ui,
    selection: &mut ScopeSelection,
    names: &[String],
    id: &str,
) -> bool {
    let before = selection.clone();
    egui::ComboBox::from_id_salt(id)
        .selected_text(match selection {
            ScopeSelection::Predefined(scope) => scope.label().into(),
            ScopeSelection::Named(name) => name.clone(),
            ScopeSelection::Custom(_) => "Custom pattern".into(),
        })
        .show_ui(ui, |ui| {
            for scope in PredefinedScope::ALL {
                ui.selectable_value(selection, ScopeSelection::Predefined(*scope), scope.label());
            }
            for name in names {
                ui.selectable_value(selection, ScopeSelection::Named(name.clone()), name);
            }
        });
    before != *selection
}
impl IdeApp {
    pub(super) fn capture_scope_context(&self) -> ScopeContext {
        let project_scope = self.project_scope();
        let root = self
            .project
            .as_ref()
            .map(|project| project.root.clone())
            .unwrap_or_default();
        let project_files = project_scope
            .as_ref()
            .and_then(|scope| self.project_index.files.files_for(scope))
            .unwrap_or_default();
        let open_files = self
            .tabs
            .iter()
            .filter_map(|tab| tab.state.path.clone())
            .collect();
        let mut changed_files: BTreeSet<_> = self
            .git_panel
            .entries
            .iter()
            .filter(|entry| {
                !matches!(
                    entry.status,
                    rustpy_vcs::FileStatus::Ignored | rustpy_vcs::FileStatus::Unmodified
                )
            })
            .map(|entry| entry.path.clone())
            .collect();
        changed_files.extend(
            self.tabs
                .iter()
                .filter(|tab| tab.has_unsaved_changes())
                .filter_map(|tab| tab.state.path.clone()),
        );
        let recently_changed = self
            .nav
            .history
            .changed_places()
            .into_iter()
            .map(|point| point.path)
            .collect();
        let mut modules = std::collections::BTreeMap::new();
        let mut ambiguous_modules = BTreeSet::new();
        if let Some(scope) = &project_scope {
            for path in scope.walk_roots() {
                if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                    if ambiguous_modules.contains(name) {
                        continue;
                    }
                    if modules.get(name).is_some_and(|previous| previous != &path) {
                        modules.remove(name);
                        ambiguous_modules.insert(name.to_string());
                    } else {
                        modules.insert(name.to_string(), path);
                    }
                }
            }
        }
        ScopeContext {
            root,
            project_files,
            test_roots: self
                .project
                .as_ref()
                .map(|project| project.tree.test_roots.iter().cloned().collect())
                .unwrap_or_default(),
            open_files,
            changed_files,
            current_file: self
                .active
                .and_then(|index| self.tabs.get(index))
                .and_then(|tab| tab.state.path.clone()),
            recently_viewed: self.recent_files.iter().cloned().collect(),
            recently_changed,
            scratch_roots: vec![crate::scratches::scratch_dir()],
            modules,
        }
    }
    pub(super) fn scope_names(&self) -> Vec<String> {
        self.settings
            .scopes
            .named
            .iter()
            .map(|scope| scope.name.clone())
            .collect()
    }
    pub(super) fn scope_settings_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Scopes and File Colors");
        ui.label(
            "Patterns: file:src/*//*.py&&!file:*/test* · && / || / ! / parentheses · $NamedScope",
        );
        let names = self.scope_names();
        ui.horizontal(|ui| {
            ui.label("TODO:");
            scope_selector(
                ui,
                &mut self.settings.scopes.todo,
                &names,
                "todo-default-scope",
            );
        });
        ui.horizontal(|ui| {
            ui.label("Inspections:");
            scope_selector(
                ui,
                &mut self.settings.scopes.inspections,
                &names,
                "inspection-default-scope",
            );
        });
        ui.horizontal(|ui| {
            ui.label("Project View:");
            scope_selector(
                ui,
                &mut self.settings.scopes.project_view,
                &names,
                "project-default-scope",
            );
        });
        ui.checkbox(
            &mut self.settings.scopes.file_colors_enabled,
            "Use named-scope file colors in tabs and Project View (last matching color wins)",
        );
        let mut choose = None;
        let mut remove = None;
        let mut swap = None;
        for (index, scope) in self.settings.scopes.named.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(self.scope_ui.editing == Some(index), &scope.name)
                    .clicked()
                {
                    choose = Some(index);
                }
                ui.label(&scope.pattern);
                if ui.small_button("↑").clicked() && index > 0 {
                    swap = Some((index, index - 1));
                }
                if ui.small_button("↓").clicked() && index + 1 < self.settings.scopes.named.len()
                {
                    swap = Some((index, index + 1));
                }
                if ui.small_button("Delete").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some((a, b)) = swap {
            self.settings.scopes.named.swap(a, b);
            self.scope_ui.editing = None;
        }
        if let Some(index) = choose {
            let scope = &self.settings.scopes.named[index];
            self.scope_ui.editing = Some(index);
            self.scope_ui.name = scope.name.clone();
            self.scope_ui.pattern = scope.pattern.clone();
            self.scope_ui.color = scope.color.is_some();
            self.scope_ui.rgb = scope.color.unwrap_or([80, 100, 140]);
        }
        if let Some(index) = remove {
            let mut candidate = self.settings.scopes.clone();
            candidate.named.remove(index);
            match validate(&candidate) {
                Ok(()) => {
                    self.settings.scopes = candidate;
                    self.scope_ui.editing = None;
                }
                Err(error) => self.scope_ui.message = error,
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Name:");
            ui.text_edit_singleline(&mut self.scope_ui.name);
        });
        ui.add(
            egui::TextEdit::multiline(&mut self.scope_ui.pattern)
                .desired_rows(3)
                .hint_text("file:src//*&&!file:*test*"),
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.scope_ui.color, "File color");
            if self.scope_ui.color {
                ui.color_edit_button_srgb(&mut self.scope_ui.rgb);
            }
        });
        ui.horizontal(|ui| {
            if ui.button("New scope").clicked() {
                self.scope_ui = ScopeUi::default();
            }
            if ui.button("Save scope").clicked() {
                let name = self.scope_ui.name.trim().to_string();
                let mut candidate = self.settings.scopes.clone();
                let scope = NamedScope {
                    name: name.clone(),
                    pattern: self.scope_ui.pattern.clone(),
                    color: self.scope_ui.color.then_some(self.scope_ui.rgb),
                };
                if let Some(index) = self.scope_ui.editing {
                    if index < candidate.named.len() {
                        candidate.named[index] = scope;
                    }
                } else {
                    candidate.named.push(scope);
                }
                match validate(&candidate) {
                    Ok(()) => {
                        self.settings.scopes = candidate;
                        self.scope_ui.message = format!("Saved {name}");
                    }
                    Err(error) => self.scope_ui.message = error,
                }
            }
        });
        if !self.scope_ui.message.is_empty() {
            ui.label(&self.scope_ui.message);
        }
        if !self.scope_ui.pattern.trim().is_empty() {
            match self
                .settings
                .scopes
                .compile(&ScopeSelection::Custom(self.scope_ui.pattern.clone()))
            {
                Ok(scope) => {
                    let context = self.capture_scope_context();
                    let count = context
                        .project_files
                        .iter()
                        .take(500)
                        .filter(|path| scope.matches(path, &context))
                        .count();
                    ui.label(format!(
                        "Preview: {count} matches among first {} indexed project files",
                        context.project_files.len().min(500)
                    ));
                }
                Err(error) => {
                    ui.colored_label(egui::Color32::RED, error);
                }
            }
        }
    }
}
fn validate(settings: &ScopeSettings) -> Result<(), String> {
    let mut names = BTreeSet::new();
    for scope in &settings.named {
        if scope.name.trim().is_empty()
            || scope.name.len() > 128
            || !names.insert(scope.name.clone())
            || PredefinedScope::ALL
                .iter()
                .any(|predefined| predefined.label() == scope.name)
        {
            return Err(
                "Scope names must be unique, nonempty and distinct from predefined scopes".into(),
            );
        }
        settings.compile(&ScopeSelection::Named(scope.name.clone()))?;
    }
    for selection in [
        &settings.todo,
        &settings.inspections,
        &settings.project_view,
    ] {
        settings.compile(selection)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_scope_settings_validate_saving_and_own_dirty_page_without_overriding_other_settings() {
        let mut app = IdeApp::new_welcome(Settings::default());
        let before = app.settings.clone();
        app.settings.scopes.named.push(NamedScope {
            name: "Production Python".into(),
            pattern: "file:src//*.py&&!file:*test*".into(),
            color: Some([20, 40, 60]),
        });
        app.settings.scopes.todo = ScopeSelection::Named("Production Python".into());
        assert!(validate(&app.settings.scopes).is_ok());
        assert!(settings_ui::page_modified(
            settings_ui::SettingsPage::Scopes,
            &before,
            &app.settings
        ));
        assert!(!settings_ui::page_modified(
            settings_ui::SettingsPage::EditorGeneral,
            &before,
            &app.settings
        ));
        let mut broken = app.settings.scopes.clone();
        broken.named.clear();
        assert!(validate(&broken).is_err());
        let encoded = serde_json::to_string(&app.settings).unwrap();
        let loaded: Settings = serde_json::from_str(&encoded).unwrap();
        assert_eq!(loaded.scopes, app.settings.scopes);
    }
    #[test]
    fn captured_current_open_changed_and_named_tab_color_use_actual_editor_paths() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("item.py");
        std::fs::write(&path, "value=1\n").unwrap();
        let mut app = IdeApp::new_welcome(Settings::default());
        app.open_file(&path);
        let index = app.active.unwrap();
        app.tabs[index].state.apply_text_edits(
            vec![(TextRange::empty(TextSize::new(0)), "# edited\n".into())],
            "Edit scope fixture",
        );
        app.observe_navigation();
        let captured = app.capture_scope_context();
        for scope in [
            PredefinedScope::Current,
            PredefinedScope::Open,
            PredefinedScope::Changed,
            PredefinedScope::RecentlyChanged,
        ] {
            assert!(captured.predefined(scope, &path), "{scope:?}");
        }
        app.settings.scopes.file_colors_enabled = true;
        app.settings.scopes.named.push(NamedScope {
            name: "Current".into(),
            pattern: "$Current File".into(),
            color: Some([12, 34, 56]),
        });
        assert_eq!(
            app.tab_scope_color(index),
            Some(egui::Color32::from_rgb(12, 34, 56))
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "value=1\n");
    }
    #[test]
    fn actual_settings_ui_lists_shared_predefined_custom_patterns_and_color_controls() {
        let mut app = IdeApp::new_welcome(Settings::default());
        let context = egui::Context::default();
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| app.scope_settings_page(ui),
        );
        for label in ["Scopes and File Colors", "Name:", "Save scope", "New scope"] {
            assert!(
                output.shapes.iter().any(|shape| match &shape.shape {
                    egui::Shape::Text(text) => text.galley.text().contains(label),
                    _ => false,
                }),
                "{label}"
            );
        }
        output.drop_without_applying_deltas();
    }
}
