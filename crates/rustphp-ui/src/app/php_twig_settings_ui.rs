//! Twig query settings. Runtime loader metadata and code style retain their
//! existing owners; this page selects the native loader's target environment.
use super::*;
use crate::i18n::tr_static;
use rustphp_project::php::twig::TwigSettings;
#[derive(Default)]
pub(super) struct State {
    root: Option<PathBuf>,
    environment: String,
    original: TwigSettings,
    baseline: Option<String>,
    readable: bool,
    error: Option<String>,
}
impl State {
    fn load(&mut self, root: &Path) {
        self.root = Some(root.into());
        match TwigSettings::read_with_baseline(root) {
            Ok((settings, baseline)) => {
                self.environment = settings.environment.clone().unwrap_or_default();
                self.original = settings;
                self.baseline = baseline;
                self.readable = true;
                self.error = None;
            }
            Err(error) => {
                self.environment.clear();
                self.baseline = None;
                self.readable = false;
                self.error = Some(error);
            }
        }
    }
    fn candidate(&self) -> TwigSettings {
        TwigSettings {
            environment: (!self.environment.trim().is_empty())
                .then(|| self.environment.trim().to_string()),
            ..Default::default()
        }
    }
}
fn sources(root: &Path, environment: Option<&str>) -> Vec<PathBuf> {
    let mut files: Vec<_> = [
        "config/packages/twig.yaml",
        "config/packages/twig.yml",
        ".env",
        ".env.local",
    ]
    .iter()
    .map(|p| root.join(p))
    .collect();
    if let Some(environment) = environment.filter(|e| TwigSettings::valid_environment(e)) {
        for file in ["twig.yaml", "twig.yml"] {
            files.push(root.join("config/packages").join(environment).join(file));
        }
    }
    files.retain(|path| path.is_file());
    files
}
fn open_document_conflicts(app: &IdeApp, path: &Path, baseline: Option<&str>) -> bool {
    app.tabs
        .iter()
        .filter(|t| t.state.path.as_deref() == Some(path))
        .any(|t| Some(t.state.doc.text().as_str()) != baseline)
}
impl IdeApp {
    pub(super) fn page_php_twig(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            ui.label(tr_static("Open a project to configure Twig."));
            return;
        };
        let path = TwigSettings::path(&root);
        if self.settings_ui.php.twig.root.as_ref() != Some(&root) {
            self.settings_ui.php.twig.load(&root)
        }
        ui.heading(tr_static("Twig native intelligence"));
        ui.label(tr_static("Template roots and namespaces come from Symfony configuration and statically resolved Twig loaders."));
        ui.label(tr_static("The environment override selects which source configuration is used for completion and navigation. It does not change or run the application."));
        let conflict =
            open_document_conflicts(self, &path, self.settings_ui.php.twig.baseline.as_deref());
        let state = &mut self.settings_ui.php.twig;
        let label = ui.label(tr_static("Environment override"));
        ui.add(
            egui::TextEdit::singleline(&mut state.environment)
                .hint_text(tr_static("Automatic from project configuration"))
                .desired_width(280.0),
        )
        .labelled_by(label.id);
        ui.label(tr_static("Leave empty to follow captured APP_ENV values. Conflicting environment configurations remain unresolved when no environment is known."));
        let candidate = state.candidate();
        let validation = candidate.validate().err();
        if let Some(error) = validation.as_ref().or(state.error.as_ref()) {
            ui.colored_label(self.theme.error, error);
        }
        if conflict {
            ui.colored_label(
                self.theme.warning,
                tr_static("Save the open Twig settings document before using this page."),
            );
        }
        let (mut save, mut reload) = (false, false);
        ui.horizontal(|ui| {
            save = ui
                .add_enabled(
                    state.readable
                        && !conflict
                        && validation.is_none()
                        && candidate != state.original,
                    egui::Button::new(tr_static("Save Twig settings")),
                )
                .clicked();
            reload = ui.button(tr_static("Reload Twig settings")).clicked();
        });
        let baseline = state.baseline.clone();
        let mut open = None;
        ui.separator();
        ui.heading(tr_static("Project configuration"));
        for file in sources(&root, candidate.environment.as_deref()) {
            let label = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .display()
                .to_string();
            if ui.link(label).clicked() {
                open = Some(file)
            }
        }
        if path.exists() {
            if ui.button(tr_static("Open Twig settings file")).clicked() {
                open = Some(path.clone());
            }
        }
        if ui.button(tr_static("Twig code style…")).clicked() {
            self.settings_ui.code_style.language = "Twig".into();
            self.settings_ui.page = super::settings_ui::SettingsPage::CodeStyle;
        }
        if reload {
            self.settings_ui.php.twig.load(&root);
        }
        if save {
            match candidate.save_checked(&root, baseline.as_deref()) {
                Ok(text) => {
                    let state = &mut self.settings_ui.php.twig;
                    state.environment = candidate.environment.clone().unwrap_or_default();
                    state.original = candidate;
                    state.baseline = Some(text);
                    state.error = None;
                    // A clean open JSON buffer must not keep overriding the
                    // settings just saved by this page. Modified buffers were
                    // rejected above; normal reload preserves editor positions.
                    let open_tabs: Vec<_> = self
                        .tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| t.state.path.as_deref() == Some(path.as_path()))
                        .map(|(i, _)| i)
                        .collect();
                    for i in open_tabs {
                        self.reload_tab_from_disk(i)
                    }
                    self.completion.visible = false;
                    self.set_status(tr_static("Twig settings saved."));
                }
                Err(error) => self.settings_ui.php.twig.error = Some(error),
            }
        }
        if let Some(path) = open {
            self.open_file(&path);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_projects_clears_override_and_invalid_documents_cannot_be_saved() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        TwigSettings {
            environment: Some("prod".into()),
            ..Default::default()
        }
        .save_checked(first.path(), None)
        .unwrap();
        let mut state = State::default();
        state.load(first.path());
        assert_eq!(state.environment, "prod");
        state.load(second.path());
        assert!(state.environment.is_empty());
        assert_eq!(state.candidate().environment, None);
        std::fs::create_dir(second.path().join(".rustphp")).unwrap();
        std::fs::write(TwigSettings::path(second.path()), "{").unwrap();
        state.load(second.path());
        assert!(!state.readable);
        assert!(state.error.is_some());
    }
    #[test]
    fn source_links_do_not_treat_environment_as_a_path() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config/packages/dev");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("twig.yaml"), "twig: {}\n").unwrap();
        assert!(sources(root.path(), Some("dev")).contains(&config.join("twig.yaml")));
        assert!(sources(root.path(), Some("../dev")).is_empty());
    }
    #[test]
    fn modified_open_settings_document_blocks_disk_page_overwrite() {
        let root = tempfile::tempdir().unwrap();
        let baseline = TwigSettings::default()
            .save_checked(root.path(), None)
            .unwrap();
        let path = TwigSettings::path(root.path());
        let mut app = IdeApp::new(Settings::default(), Some(root.path().into()));
        app.open_file(&path);
        assert!(!open_document_conflicts(&app, &path, Some(&baseline)));
        let i = app.active.unwrap();
        app.tabs[i].state.doc = rustphp_text::Document::new("{\"environment\":\"test\"}");
        assert!(open_document_conflicts(&app, &path, Some(&baseline)));
        assert_eq!(std::fs::read_to_string(path).unwrap(), baseline);
    }
}
