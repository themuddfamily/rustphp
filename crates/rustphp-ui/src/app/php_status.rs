//! PHP status-bar widgets (rustphp's language level and CLI interpreter
//! selectors) and the "Edit Properties" dialog of a Sources/Test Sources root
//! (its PSR-4 namespace prefix). The "Listening for PHP debug connections"
//! indicator is drawn from [`IdeApp::php_debug_listening`], which the phase 3
//! debugger sets while it accepts DBGp connections.

use super::*;
use crate::i18n::tr_static;
use rustphp_project::php::PhpLanguageLevel;

impl IdeApp {
    /// Language level selector: the effective level; changing it writes
    /// `.rustphp/php.xml`.
    pub(super) fn php_level_status_widget(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let page = &mut self.settings_ui.php;
        page.ensure_loaded(Some(&root));
        let current = page.project.effective_level(&root);
        let syncing = page.project.composer_level(&root).is_some();
        let mut open_settings = false;
        let mut changed = false;
        ui.menu_button(format!("PHP: {current}"), |ui| {
            if syncing {
                ui.label(
                    egui::RichText::new(tr_static("Synchronized with composer.json"))
                        .small()
                        .weak(),
                );
            }
            ui.add_enabled_ui(!syncing, |ui| {
                for level in PhpLanguageLevel::ALL.iter().rev() {
                    if ui
                        .selectable_label(current == *level, level.label())
                        .clicked()
                    {
                        page.project.language_level = *level;
                        changed = true;
                        ui.close();
                    }
                }
            });
            ui.separator();
            if ui
                .checkbox(
                    &mut page.project.synchronize_with_composer,
                    tr_static("Synchronize with composer.json"),
                )
                .changed()
            {
                page.project.synchronize(&root);
                changed = true;
            }
            if ui.button(tr_static("PHP Settings…")).clicked() {
                open_settings = true;
                ui.close();
            }
        })
        .response
        .on_hover_text(tr_static("PHP language level"));
        if changed {
            if let Err(error) = page.project.save(&root) {
                self.set_status(format!("Cannot save .rustphp/php.xml: {error}"));
            }
        }
        if open_settings {
            self.open_settings_page("php");
        }
    }

    /// CLI interpreter selector of the project.
    pub(super) fn php_interpreter_status_widget(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let page = &mut self.settings_ui.php;
        page.ensure_loaded(Some(&root));
        let current = page.project.interpreter.clone();
        let label = current
            .clone()
            .unwrap_or_else(|| tr_static("No PHP interpreter").to_string());
        let mut open_settings = false;
        let mut changed = false;
        ui.menu_button(label, |ui| {
            if ui
                .selectable_label(current.is_none(), tr_static("<No interpreter>"))
                .clicked()
            {
                page.project.interpreter = None;
                changed = true;
                ui.close();
            }
            for interpreter in &page.interpreters.interpreters {
                let text = format!("{} — {}", interpreter.name, interpreter.target.describe());
                if ui
                    .selectable_label(current.as_deref() == Some(interpreter.name.as_str()), text)
                    .clicked()
                {
                    page.project.interpreter = Some(interpreter.name.clone());
                    changed = true;
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(tr_static("CLI Interpreters…")).clicked() {
                open_settings = true;
                ui.close();
            }
        })
        .response
        .on_hover_text(tr_static("PHP CLI interpreter of the project"));
        if changed {
            if let Err(error) = page.project.save(&root) {
                self.set_status(format!("Cannot save .rustphp/php.xml: {error}"));
            }
        }
        if open_settings {
            self.open_settings_page("php-interpreters");
        }
    }

    /// "Listening for PHP debug connections" (phase 3 sets the port).
    pub(super) fn php_debug_status_widget(&mut self, ui: &mut egui::Ui) {
        if let Some(port) = self.php_debug_listening {
            ui.label("🐞").on_hover_text(format!(
                "{} ({port})",
                tr_static("Listening for PHP debug connections")
            ));
        }
    }

    /// Project view › Edit Properties… on a Sources/Test Sources root.
    pub(super) fn open_root_properties(&mut self, dir: &Path) {
        let Some(project) = &self.project else { return };
        let prefix = project
            .tree
            .model()
            .package_prefix(dir)
            .unwrap_or_default()
            .to_string();
        self.dialog = Dialog::RootProperties(dir.to_path_buf(), prefix);
    }

    pub(super) fn root_properties_dialog(
        &mut self,
        ctx: &egui::Context,
        dir: PathBuf,
        mut prefix: String,
    ) {
        let mut open = true;
        let mut ok = false;
        let mut cancel = false;
        egui::Window::new(tr_static("Edit Root Properties"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show_modal(ctx, |ui| {
                ui.label(dir.display().to_string());
                ui.horizontal(|ui| {
                    let label = ui.label(tr_static("Package prefix:"));
                    let edit = ui
                        .add(
                            egui::TextEdit::singleline(&mut prefix)
                                .hint_text("App\\Http")
                                .desired_width(260.0),
                        )
                        .labelled_by(label.id);
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        ok = true;
                    }
                });
                ui.label(
                    egui::RichText::new(tr_static(
                        "The namespace of classes directly in this root (PSR-4).",
                    ))
                    .weak(),
                );
                ui.horizontal(|ui| {
                    ok |= ui.button(tr_static("OK")).clicked();
                    cancel = ui.button(tr_static("Cancel")).clicked();
                });
            });
        if ok {
            let Some(project) = &self.project else { return };
            let mut model = project.tree.model();
            if model.set_package_prefix(&dir, &prefix) {
                if self.apply_project_model(model) {
                    self.set_status(match prefix.trim().trim_matches('\\') {
                        "" => "Package prefix removed".to_string(),
                        p => format!("Package prefix set to {p}\\"),
                    });
                }
            } else {
                self.set_status("Only Sources and Test Sources roots have a package prefix");
            }
        } else if open && !cancel {
            self.dialog = Dialog::RootProperties(dir, prefix);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_php_project(composer: &str) -> (IdeApp, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("composer.json"), composer).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.open_project(dir.path());
        (app, dir)
    }

    #[test]
    fn status_bar_shows_php_level_and_interpreter_widgets() {
        let (mut app, dir) = app_with_php_project(r#"{"require":{"php":"^8.2"}}"#);
        assert!(app.project.is_some());
        let ctx = egui::Context::default();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 30.0),
                )),
                ..Default::default()
            },
            |ui| app.status_bar(ui),
        );
        let texts: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        assert!(texts.iter().any(|t| t == "PHP: 8.2"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "No PHP interpreter"), "{texts:?}");
        drop(dir);
    }

    #[test]
    fn root_properties_set_the_package_prefix() {
        let (mut app, dir) = app_with_php_project(r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#);
        let src = dir.path().join("src");
        // Opening the project already applied composer autoload.
        assert_eq!(
            app.sync_php_composer_roots(true),
            "PSR-4 roots are up to date"
        );
        let model = app.project.as_ref().unwrap().tree.model();
        assert_eq!(model.package_prefix(&src), Some("App"));
        app.open_root_properties(&src);
        assert!(matches!(&app.dialog, Dialog::RootProperties(d, p) if *d == src && p == "App"));
        let mut model = app.project.as_ref().unwrap().tree.model();
        assert!(model.set_package_prefix(&src, "Acme\\Shop"));
        assert!(app.apply_project_model(model));
        let saved = rustphp_project::ProjectModel::load(dir.path());
        assert_eq!(saved.package_prefix(&src), Some("Acme\\Shop"));
    }
}
