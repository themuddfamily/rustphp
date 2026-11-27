//! Phing browser/editor references and explicit selected-interpreter builds.
use super::*;
use crate::a11y::DialogWindow;
use crate::i18n::tr_static;
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::phing::{self, BuildModel, Overlays, Properties, Settings as PhingSettings};
pub(super) struct State {
    open: bool,
    owner: Option<PathBuf>,
    key: Option<u64>,
    checked: std::time::Instant,
    job: Option<TaskHandle<BuildModel>>,
    model: Option<BuildModel>,
    error: Option<String>,
    filter: String,
    targets: Vec<String>,
    properties: String,
    show_hidden: bool,
    draft_owner: Option<PathBuf>,
    draft: PhingSettings,
}
impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            owner: None,
            key: None,
            checked: std::time::Instant::now(),
            job: None,
            model: None,
            error: None,
            filter: String::new(),
            targets: Vec::new(),
            properties: String::new(),
            show_hidden: false,
            draft_owner: None,
            draft: PhingSettings::default(),
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
}
type Snapshot = (PathBuf, PhingSettings, Overlays, Properties, u64);
impl IdeApp {
    fn phing_inputs(&self) -> Result<(PathBuf, PhingSettings, Properties, u64), String> {
        use std::hash::{Hash, Hasher};
        let root = self
            .project
            .as_ref()
            .ok_or("Open a project to use Phing")?
            .root
            .canonicalize_plain()
            .map_err(|e| e.to_string())?;
        let settings = PhingSettings::read(&root)?;
        let properties = phing::parse_properties(&self.phing.properties)?;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        root.hash(&mut hash);
        settings.build_file.hash(&mut hash);
        settings.script.hash(&mut hash);
        properties.hash(&mut hash);
        for tab in &self.tabs {
            if tab.state.doc.is_modified() {
                if let Some(path) = &tab.state.path {
                    let path = path.canonicalize_plain().unwrap_or_else(|_| path.clone());
                    if path.starts_with(&root) {
                        path.hash(&mut hash);
                        tab.state.doc.identity().hash(&mut hash);
                        tab.state.doc.version().hash(&mut hash);
                    }
                }
            }
        }
        Ok((root, settings, properties, hash.finish()))
    }
    fn phing_snapshot(&self) -> Result<Snapshot, String> {
        let (root, settings, properties, key) = self.phing_inputs()?;
        let mut overlays = Overlays::new();
        let mut bytes = 0;
        for tab in &self.tabs {
            if !tab.state.doc.is_modified() {
                continue;
            }
            let Some(path) = &tab.state.path else {
                continue;
            };
            let path = path.canonicalize_plain().unwrap_or_else(|_| path.clone());
            if !path.starts_with(&root) {
                continue;
            }
            bytes += usize::from(tab.state.doc.len());
            if bytes > 8 * 1024 * 1024 || overlays.len() >= 128 {
                return Err("Phing overlays exceed source budget".into());
            }
            overlays.insert(path, tab.state.doc.text());
        }
        Ok((root, settings, overlays, properties, key))
    }
    fn refresh_phing(&mut self) {
        let (root, settings, overlays, properties, key) = match self.phing_snapshot() {
            Ok(v) => v,
            Err(e) => {
                if let Some(job) = self.phing.job.take() {
                    job.cancel();
                }
                self.phing.model = None;
                self.phing.key = None;
                self.phing.error = Some(e);
                return;
            }
        };
        if let Some(job) = self.phing.job.take() {
            job.cancel();
        }
        self.phing.owner = Some(root.clone());
        self.phing.key = Some(key);
        self.phing.checked = std::time::Instant::now();
        self.phing.model = None;
        self.phing.error = None;
        self.phing.job = Some(
            TaskManager::global()
                .task(tr_static("Loading Phing build files"))
                .spawn(move |progress| {
                    let result = phing::load_with_properties(
                        &root,
                        &settings,
                        &overlays,
                        &properties,
                        progress.token(),
                    );
                    if progress.token().is_cancelled() {
                        return Err(TaskError::Cancelled);
                    }
                    result.map_err(TaskError::Failed)
                }),
        );
    }
    fn ensure_phing(&mut self) {
        match self.phing_inputs() {
            Ok((root, _, _, key)) => {
                if self.phing.owner.as_ref() != Some(&root) {
                    if self.phing.owner.is_some() {
                        let opened = self.phing.open;
                        self.phing = State::default();
                        self.phing.open = opened;
                    }
                    self.refresh_phing();
                } else if self.phing.key != Some(key) {
                    self.refresh_phing();
                } else if self.phing.checked.elapsed() >= std::time::Duration::from_secs(1) {
                    self.phing.checked = std::time::Instant::now();
                    if self.phing.model.as_ref().is_some_and(BuildModel::is_stale)
                        || self.phing.error.is_some()
                    {
                        self.refresh_phing();
                    }
                }
            }
            Err(e) => {
                if let Some(job) = self.phing.job.take() {
                    job.cancel();
                }
                self.phing.model = None;
                self.phing.key = None;
                self.phing.error = Some(e);
            }
        }
    }
    pub(super) fn open_phing(&mut self) {
        self.phing.open = true;
        self.refresh_phing();
    }
    /// Root calls each frame even when the browser is closed: editor-triggered
    /// discovery jobs must still publish only their current project snapshot.
    pub(super) fn phing_ui(&mut self, ctx: &egui::Context) {
        if self.phing.open || self.phing.job.is_some() {
            self.ensure_phing();
        }
        if let Some(job) = self.phing.job.as_mut() {
            if let Some(result) = job.try_result() {
                self.phing.job = None;
                match result {
                    Ok(model) => {
                        if self.phing_inputs().is_ok_and(|(root, _, _, key)| {
                            self.phing.owner.as_ref() == Some(&root) && self.phing.key == Some(key)
                        }) {
                            self.phing.model = Some(model);
                        }
                    }
                    Err(TaskError::Failed(e)) => self.phing.error = Some(e),
                    Err(TaskError::Cancelled) => {}
                }
            }
        }
        if !self.phing.open {
            return;
        }
        let mut state = std::mem::take(&mut self.phing);
        let mut opened = state.open;
        let mut refresh = false;
        let mut navigation = None;
        let mut launch = None;
        egui::Window::new(tr_static("Phing Build"))
            .open(&mut opened)
            .default_width(740.0)
            .show_modeless(ctx, |ui| {
                ui.label(tr_static(
                    "Static build model; tasks run only after an explicit Run action.",
                ));
                ui.label(tr_static(
                    "Configure the build file and PHP script in Settings › PHP › Phing.",
                ));
                if ui.button(tr_static("Refresh")).clicked() {
                    refresh = true;
                }
                if state.job.is_some() {
                    ui.spinner();
                }
                if let Some(e) = &state.error {
                    ui.colored_label(self.theme.error, e);
                }
                ui.label(tr_static("Property overrides (one name=value per line)"));
                ui.add(
                    egui::TextEdit::multiline(&mut state.properties)
                        .desired_rows(3)
                        .code_editor(),
                );
                let Some(model) = state.model.as_ref() else {
                    return;
                };
                for warning in &model.warnings {
                    ui.label(warning);
                }
                ui.horizontal(|ui| {
                    ui.label(tr_static("Filter targets"));
                    ui.text_edit_singleline(&mut state.filter);
                    ui.checkbox(&mut state.show_hidden, tr_static("Show hidden targets"));
                });
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for target in model.targets.values().filter(|t| {
                            (state.show_hidden || !t.hidden) && t.name.contains(&state.filter)
                        }) {
                            let selected = state.targets.contains(&target.name);
                            let response = ui.selectable_label(
                                selected,
                                format!("{}  {}", target.name, target.description),
                            );
                            if response.clicked() {
                                if selected {
                                    state.targets.retain(|t| t != &target.name);
                                } else {
                                    state.targets.push(target.name.clone());
                                }
                            }
                            if response.double_clicked() {
                                navigation = Some(target.location.clone());
                            }
                        }
                    });
                if state.targets.is_empty() {
                    ui.label(format!(
                        "{}: {}",
                        tr_static("Project default target"),
                        model.default_target.as_deref().unwrap_or("?")
                    ));
                }
                if ui.button(tr_static("Clear target selection")).clicked() {
                    state.targets.clear();
                }
                ui.collapsing(tr_static("Properties and imports"), |ui| {
                    for property in model.properties.values() {
                        ui.horizontal(|ui| {
                            if ui.link(&property.name).clicked() {
                                navigation = property.location.clone();
                            }
                            ui.label(if property.value.is_some() {
                                tr_static("Static value known")
                            } else {
                                tr_static("Runtime value unknown")
                            });
                        });
                    }
                    for import in &model.imports {
                        if ui
                            .add_enabled(
                                model.contains(&import.path),
                                egui::Link::new(import.path.display().to_string()),
                            )
                            .clicked()
                        {
                            navigation = Some(import.clone());
                        }
                    }
                });
                let prepared = phing::parse_properties(&state.properties)
                    .and_then(|properties| phing::arguments(model, &state.targets, &properties));
                match &prepared {
                    Ok(args) => {
                        ui.label(tr_static("PHP script and argv (selected interpreter)"));
                        ui.monospace(format!(
                            "{} {}",
                            model.script.display(),
                            args.iter()
                                .map(|a| format!("{a:?}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        ));
                    }
                    Err(e) => {
                        ui.label(e);
                    }
                }
                if ui
                    .add_enabled(
                        prepared.is_ok() && !model.unsaved && !self.project_safe_mode(),
                        egui::Button::new(tr_static("Run Phing targets")),
                    )
                    .clicked()
                {
                    launch = Some(
                        phing::parse_properties(&state.properties)
                            .and_then(|properties| phing::plan(model, &state.targets, &properties)),
                    );
                }
            });
        state.open = opened;
        self.phing = state;
        if let Some(location) = navigation {
            self.navigate_to(
                &location.path,
                TextRange::new(
                    TextSize::new(location.range.start as u32),
                    TextSize::new(location.range.end as u32),
                ),
            );
        }
        if refresh {
            self.refresh_phing();
        }
        if let Some(result) = launch {
            match result {
                Ok(cfg) => {
                    if !self.project_safe_mode()
                        && self.phing_inputs().is_ok_and(|(root, _, _, key)| {
                            self.phing.owner.as_ref() == Some(&root) && self.phing.key == Some(key)
                        })
                    {
                        self.launch_context(cfg, crate::run_context::RunMode::Run);
                    } else {
                        self.set_status(tr_static("Phing inputs changed; refresh before running"));
                    }
                }
                Err(e) => self.set_status(e),
            }
        }
    }
    pub(super) fn page_php_phing(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            ui.label(tr_static("Open a project to configure Phing."));
            return;
        };
        if self.phing.draft_owner.as_ref() != Some(&root) {
            match PhingSettings::read(&root) {
                Ok(settings) => {
                    self.phing.draft = settings;
                    self.phing.draft_owner = Some(root.clone());
                }
                Err(e) => {
                    ui.colored_label(self.theme.error, e);
                    return;
                }
            }
        }
        ui.heading(tr_static("Phing"));
        ui.label(tr_static("Build file (relative to project)"));
        ui.text_edit_singleline(&mut self.phing.draft.build_file);
        ui.label(tr_static(
            "Phing PHP script / PHAR (blank: Composer bin-dir)",
        ));
        ui.text_edit_singleline(&mut self.phing.draft.script);
        if ui.button(tr_static("Save Phing settings")).clicked() {
            match self.phing.draft.save(&root) {
                Ok(()) => self.refresh_phing(),
                Err(e) => self.set_status(e),
            }
        }
    }
    pub(super) fn open_phing_completion(&mut self, explicit: bool) -> bool {
        let Some(i) = self.active.filter(|i| *i < self.tabs.len()) else {
            return false;
        };
        let Some(path) = self.tabs[i]
            .state
            .path
            .clone()
            .filter(|p| p.extension().is_some_and(|e| e == "xml"))
        else {
            return false;
        };
        self.ensure_phing();
        let text = self.tabs[i].state.doc.text();
        let caret = usize::from(self.tabs[i].state.primary().head());
        let Some(model) = self.phing.model.as_ref().filter(|m| m.enabled) else {
            return false;
        };
        let Some(reference) = model.reference(&path, &text, caret) else {
            return false;
        };
        let items: Vec<_> = model
            .candidates(&reference)
            .into_iter()
            .map(|c| CompletionItem {
                label: c.label.into(),
                insert: c.insert,
                detail: match c.detail.as_str() {
                    "Phing property" => tr_static("Phing property").into(),
                    "Runtime property (value unknown)" => {
                        tr_static("Runtime property (value unknown)").into()
                    }
                    "Phing import file" => tr_static("Phing import file").into(),
                    _ => c.detail,
                },
                kind: CompletionKind::Variable,
                caret_offset: None,
                priority: 0,
            })
            .collect();
        if items.is_empty() {
            self.completion.visible = false;
            return true;
        }
        let tab = &self.tabs[i];
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; items.len()],
            items,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: TextSize::new(reference.range.start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.completion_ui.paths = false;
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }
    pub(super) fn phing_navigation(&mut self, offset: TextSize) -> bool {
        let Some(i) = self.active.filter(|i| *i < self.tabs.len()) else {
            return false;
        };
        let Some(path) = self.tabs[i]
            .state
            .path
            .clone()
            .filter(|p| p.extension().is_some_and(|e| e == "xml"))
        else {
            return false;
        };
        self.ensure_phing();
        let text = self.tabs[i].state.doc.text();
        let Some(reference) = self
            .phing
            .model
            .as_ref()
            .filter(|m| m.enabled)
            .and_then(|m| m.reference(&path, &text, usize::from(offset)))
        else {
            return false;
        };
        let location = self
            .phing
            .model
            .as_ref()
            .and_then(|m| m.declaration(&reference));
        if let Some(location) = location {
            self.navigate_to(
                &location.path,
                TextRange::new(
                    TextSize::new(location.range.start as u32),
                    TextSize::new(location.range.end as u32),
                ),
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captures_unsaved_nonstandard_inputs_and_keeps_first_project_property_values() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("build.cfg"), "name=before").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(dir.path());
        app.open_file(&dir.path().join("build.cfg"));
        let i = app.active.unwrap();
        app.tabs[i].state.apply_text_edits(
            vec![(TextRange::empty(TextSize::new(0)), "# unsaved\n".into())],
            "Typing",
        );
        app.phing.properties = "chosen=value with spaces".into();
        let (_, _, overlays, properties, key) = app.phing_snapshot().unwrap();
        assert_eq!(properties["chosen"], "value with spaces");
        assert!(overlays.contains_key(&dir.path().join("build.cfg")));
        app.ensure_phing();
        assert_eq!(app.phing.properties, "chosen=value with spaces");
        assert_eq!(app.phing.key, Some(key));
    }
    #[test]
    fn removing_project_cancels_pending_discovery_and_discards_live_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(dir.path());
        let job = TaskManager::global()
            .task("synthetic Phing discovery")
            .spawn(|_| Err::<BuildModel, _>(TaskError::Cancelled));
        let token = job.token().clone();
        app.phing.job = Some(job);
        app.project = None;
        app.ensure_phing();
        assert!(token.is_cancelled());
        assert!(app.phing.job.is_none());
        assert!(app.phing.model.is_none());
        assert!(app.phing.key.is_none());
    }
}
