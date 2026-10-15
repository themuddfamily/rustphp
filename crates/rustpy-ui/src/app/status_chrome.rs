//! Status controls share the ordinary action and per-file preference authorities.
use super::*;

impl IdeApp {
    pub(super) fn status_widgets_menu(&mut self, ui: &mut egui::Ui) {
        ui.label("Status Bar Widgets");
        for &(id, label) in rustpy_settings::chrome::STATUS_WIDGETS {
            let mut visible = self.settings.chrome.status_visible(id);
            if ui.checkbox(&mut visible, label).changed() {
                if visible {
                    self.settings.chrome.hidden_status_widgets.remove(id);
                } else {
                    self.settings.chrome.hidden_status_widgets.insert(id.into());
                }
            }
        }
        ui.separator();
        ui.checkbox(
            &mut self.settings.appearance.show_memory_indicator,
            "Enable memory indicator",
        );
        if ui.button("Restore widget defaults").clicked() {
            self.settings.chrome.hidden_status_widgets.clear();
        }
    }

    fn extra_status_widgets(&mut self, ui: &mut egui::Ui, pending: &mut Vec<Action>) {
        if self.settings.chrome.status_visible("zoom") {
            ui.menu_button(
                format!("{:.0}%", self.settings.chrome.effective_scale() * 100.0),
                |ui| {
                    for action in [Action::ZoomIdeIn, Action::ZoomIdeOut, Action::ZoomIdeReset] {
                        if ui.button(action.text()).clicked() {
                            pending.push(action);
                            ui.close();
                        }
                    }
                },
            )
            .response
            .on_hover_text("IDE zoom");
        }
        let reader = self
            .active
            .and_then(|index| self.tabs.get(index))
            .is_some_and(|tab| crate::editor::doc_render::reader_mode(&tab.state));
        let column = self
            .active
            .and_then(|index| self.tabs.get(index))
            .is_some_and(|tab| tab.state.column_mode);
        for (id, label, selected, action) in [
            (
                "power-save",
                "Power Save",
                self.settings.power_save_mode,
                Action::TogglePowerSaveMode,
            ),
            (
                "collaboration",
                "Code With Me",
                self.collaboration_running(),
                Action::CodeWithMe,
            ),
            ("reader", "Reader", reader, Action::ToggleReaderMode),
            (
                "column",
                "Column",
                column,
                Action::ToggleColumnSelectionMode,
            ),
            (
                "updates",
                "Updates",
                self.pending_update_restart(),
                Action::CheckForUpdates,
            ),
            ("intentions", "💡", false, Action::ShowIntentionActions),
        ] {
            if self.settings.chrome.status_visible(id)
                && ui
                    .selectable_label(selected, label)
                    .icon_hint(action.text())
                    .clicked()
            {
                pending.push(action);
            }
        }
        if self.settings.chrome.status_visible("highlighting") {
            if let Some(path) = self
                .active
                .and_then(|index| self.tabs.get(index))
                .and_then(|tab| tab.state.path.clone())
            {
                use rustpy_settings::inspection_profiles::HighlightingLevel;
                let before = self.settings.inspections.profiles.level(&path);
                let mut level = before;
                ui.menu_button(format!("Highlight: {level:?}"), |ui| {
                    for value in [
                        HighlightingLevel::None,
                        HighlightingLevel::Syntax,
                        HighlightingLevel::All,
                    ] {
                        if ui
                            .selectable_value(&mut level, value, format!("{value:?}"))
                            .clicked()
                        {
                            ui.close();
                        }
                    }
                });
                if before != level {
                    self.settings
                        .inspections
                        .profiles
                        .file_levels
                        .insert(path.to_string_lossy().into_owned(), level);
                    if let Some(root) = self.project.as_ref().map(|project| project.root.clone()) {
                        if let Err(error) = self.settings.inspections.profiles.save_project(&root) {
                            self.set_status(format!(
                                "Cannot save highlighting preference: {error}"
                            ));
                        }
                    }
                    self.sync_open_tabs_now();
                }
            }
        }
    }
    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let hidden = self.settings.chrome.hidden_status_widgets.clone();
        let show = |id: &str| !hidden.contains(id);
        let mut pending = Vec::new();
        let response = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            if show("status") { if let Some((msg, _)) = &self.status {
                ui.label(egui::RichText::new(msg).color(theme.text));
            } else if let Some(p) = &self.project {
                ui.label(egui::RichText::new(p.root.display().to_string()).color(theme.text_dim));
            }
            }
            let task = self.tasks.as_ref().and_then(|s| s.active_task()).filter(|t| t.id != rustpy_settings::tasks::DEFAULT_TASK_ID).map(|t| format!("Task: {} · {}", t.summary, rustpy_settings::tasks::format_duration(t.time_spent)));
            if let Some(task) = task.filter(|_| show("task")) {
                if ui.add(egui::Label::new(egui::RichText::new(task).color(theme.accent)).sense(Sense::click())).on_hover_text("Switch Task (Alt+Shift+T)").clicked() {
                    self.open_switch_task_popup();
                }
                self.task_status_controls(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.status_bar_widgets(ui);
                self.extra_status_widgets(ui, &mut pending);
                if show("changes") && !self.git_panel.entries.is_empty() {
                    if ui.link(format!("Changes to commit: {} / {}", self.git_panel.checked.len(), self.git_panel.entries.len())).clicked() {
                        self.git_panel.tab = crate::git_panel::GitTab::LocalChanges;
                        self.bottom = Some(BottomTool::Git);
                    }
                }
                let tab_info = self.active.and_then(|i| self.tabs.get(i)).map(|tab| {
                    let pos = tab.state.virtual_caret(0).head;
                    let sel = crate::status_text::selected_codepoints(&tab.state.doc, tab.state.carets.iter().map(|k| k.range()));
                    let mut pos_text = pos.to_string();
                    if tab.state.sticky_selection { pos_text.push_str(" · Sticky selection"); }
                    if sel > 0 {
                        pos_text.push_str(&format!(" ({sel} chars)"));
                    }
                    if tab.state.carets.len() > 1 {
                        pos_text.push_str(&format!(" [{} carets]", tab.state.carets.len()));
                    }
                    (pos_text, tab.state.doc.line_ending(), tab.state.doc.encoding().label(), tab.state.doc.is_read_only(), tab.state.language_label(), tab.state.overwrite_mode)
                });
                if let Some((pos_text, _le, _enc_label, read_only, lang_name, overwrite)) = tab_info {
                    if show("position") && ui.add(egui::Label::new(egui::RichText::new(pos_text).color(theme.text)).sense(Sense::click())).on_hover_text("Go to Line:Column (Ctrl+G)").clicked() {
                        self.dialog = Dialog::GoToLine(String::new());
                    }
                    if show("line-endings") { self.line_separator_widget(ui); }
                    if show("encoding") { self.encoding_widget(ui); }
                    if show("indent") { self.indent_status_widget(ui); }
                    if show("read-only") { let lock = ui.add(egui::Label::new(egui::RichText::new(if read_only { "🔒 read-only" } else { "🔓 writable" }).color(if read_only { theme.warning } else { theme.text_dim })).sense(Sense::click())).on_hover_text("Toggle the disk read-only attribute. Making a file writable asks for confirmation; protected viewers remain read-only.");
                    if lock.clicked() {
                        if let Some(index) = self.active { self.toggle_file_read_only(index); }
                    }
                    }
                    if show("language") { ui.label(egui::RichText::new(lang_name).color(theme.text_dim));
                    if overwrite {
                        ui.label(egui::RichText::new("OVR").color(theme.warning));
                    }
                }
                    }
                if let Some(branch) = self.project.as_ref().filter(|_| show("git") && self.settings.vcs.preferences.show_status_branch).and_then(|p| p.git_branch.clone()) {
                    let counts=self.project.as_ref().and_then(|project|project.git.as_ref()).and_then(GitRepo::ahead_behind).map(|(outgoing,incoming)|format!(" ↓{incoming} ↑{outgoing}")).unwrap_or_default();
                    let resp = ui.add(egui::Label::new(egui::RichText::new(format!("Git: {branch}{counts}")).color(theme.text)).sense(Sense::click())).on_hover_text(format!("Git branch — click for branch operations (Alt+`)\n{counts} incoming/outgoing relative to upstream (last fetched state)"));
                    if resp.clicked() {
                        self.dialog = Dialog::Branches;
                    }
                }
                if show("interpreter") { let label = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.label()).unwrap_or_else(|| "No interpreter".to_string());
                if ui.add(egui::Label::new(egui::RichText::new(label).color(theme.text)).sense(Sense::click())).on_hover_text("Python interpreter — click to change").clicked() {
                    self.dialog = Dialog::InterpreterPicker;
                }
                self.interpreter_configuration_banner(ui); }
                if show("indexing") { self.index_status_widget(ui); }
                if show("progress") { self.status_bar_tasks(ui); }
            });
        }).response;
        response.context_menu(|ui| self.status_widgets_menu(ui));
        let ctx = ui.ctx().clone();
        for action in pending {
            self.handle_action(action, &ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_widgets_do_not_render_or_sample_and_can_be_restored_individually() {
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.settings.appearance.show_memory_indicator = true;
        app.settings.chrome.hidden_status_widgets = rustpy_settings::chrome::STATUS_WIDGETS
            .iter()
            .map(|(id, _)| id.to_string())
            .collect();
        let ctx = egui::Context::default();
        let hidden = ctx.run_ui(egui::RawInput::default(), |ui| app.status_bar(ui));
        assert!(!hidden
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape, egui::Shape::Text(_))));
        assert!(
            app.layout.memory.is_none(),
            "hiding the memory widget also suppresses sampling"
        );
        hidden.drop_without_applying_deltas();
        app.settings
            .chrome
            .hidden_status_widgets
            .remove("interpreter");
        let visible = ctx.run_ui(egui::RawInput::default(), |ui| app.status_bar(ui));
        assert!(visible.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text()=="No interpreter")));
        assert!(app.layout.memory.is_none());
        visible.drop_without_applying_deltas();
    }

    #[test]
    fn ide_zoom_dispatch_preserves_editor_font_and_unsaved_document() {
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.push_tab(EditorState::from_text("value = 'λ'\n", Language::Python));
        let index = app.active.unwrap();
        let before = app.tabs[index].state.doc.text();
        let font_size = app.settings.editor.font_size;
        let ctx = egui::Context::default();
        app.handle_action(Action::ZoomIdeIn, &ctx);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.chrome_frame_start(ui.ctx())
        });
        assert!((ctx.zoom_factor() - 1.1).abs() < 0.001);
        assert_eq!(app.settings.editor.font_size, font_size);
        assert_eq!(app.tabs[index].state.doc.text(), before);
        output.drop_without_applying_deltas();
        app.handle_action(Action::ZoomIdeReset, &ctx);
        assert_eq!(app.settings.chrome.scale, 1.0);
    }
}
