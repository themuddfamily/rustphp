//! The front end of PHP projects (roadmap §9): package managers (npm /
//! Yarn / pnpm / Bun per project, `package.json` script ▶ icons, the npm
//! tool window, install/update banners, version completion from the npm
//! registry), Vite / Mix / `asset()` and Inertia page navigation and
//! completion, Alpine.js attributes and Tailwind CSS classes in templates,
//! and Settings › Languages & Frameworks › Template Data Languages.
use super::*;
use crate::a11y::AccessibleCombo;
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_packages::npm::{self, InstallState, PackageManager};
use rustphp_semantic::php::frontend::{self, AssetKind};
use serde::{Deserialize, Serialize};

/// Per-project Node settings (`.rustphp/node.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct NodeSettings {
    /// `npm`, `yarn`, `pnpm`, `bun`; blank: detected.
    pub package_manager: String,
    /// The npm registry for version completion (blank: registry.npmjs.org).
    pub registry: String,
}

/// Settings › Languages & Frameworks › Template Data Languages
/// (`.rustphp/template-data-languages.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TemplateDataLanguages {
    /// The project default (`HTML`).
    pub project: String,
    /// `(project-relative file or directory, language)`.
    pub mappings: Vec<(String, String)>,
}

impl Default for TemplateDataLanguages {
    fn default() -> Self {
        TemplateDataLanguages {
            project: "HTML".into(),
            mappings: Vec::new(),
        }
    }
}

/// The languages template data can be in: `(name, highlighter)`.
pub(crate) const DATA_LANGUAGES: &[(&str, &str)] = &[
    ("HTML", "html"),
    ("XML", "xml"),
    ("JavaScript", "javascript"),
    ("CSS", "css"),
    ("JSON", "json"),
    ("Markdown", "markdown"),
    ("SQL", "sql"),
    ("Plain text", "text"),
];

fn data_language_id(name: &str) -> &'static str {
    DATA_LANGUAGES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map_or("html", |(_, id)| id)
}

fn load_json<T: Default + for<'de> Deserialize<'de>>(root: &Path, file: &str) -> T {
    std::fs::read_to_string(root.join(".rustphp").join(file))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_json<T: Serialize>(root: &Path, file: &str, value: &T) -> std::io::Result<()> {
    let dir = root.join(".rustphp");
    std::fs::create_dir_all(&dir)?;
    let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(file), text + "\n")
}

type Versions = Result<Vec<String>, String>;
/// `package.json` files with their scripts.
type Packages = Vec<(PathBuf, Vec<npm::Script>)>;

#[derive(Default)]
pub(crate) struct Frontend {
    node: Option<(PathBuf, NodeSettings)>,
    data_languages: Option<(PathBuf, TemplateDataLanguages)>,
    versions: std::collections::HashMap<String, Versions>,
    versions_job: Option<(String, TaskHandle<Versions>)>,
    tailwind: Option<(PathBuf, Arc<Vec<String>>)>,
    /// The new mapping row of the Template Data Languages page.
    new_mapping: String,
    /// `(package.json, its scripts)` of the npm tool window.
    packages: Option<(PathBuf, Packages)>,
}

fn is_package_json(path: Option<&Path>) -> bool {
    path.and_then(|p| p.file_name())
        .is_some_and(|n| n == "package.json")
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count()
}

/// Languages whose markup gets Alpine / Tailwind completion.
fn is_markup(language: Language, path: Option<&Path>) -> bool {
    matches!(
        language,
        Language::Php
            | Language::Blade
            | Language::Twig
            | Language::Html
            | Language::Smarty
            | Language::Latte
    ) || path
        .and_then(|p| p.extension())
        .is_some_and(|e| matches!(e.to_str(), Some("vue" | "jsx" | "tsx" | "svelte")))
}

impl IdeApp {
    pub(super) fn node_settings(&mut self) -> NodeSettings {
        let root = self.project_root();
        if self.frontend.node.as_ref().is_none_or(|(r, _)| r != &root) {
            let settings: NodeSettings = load_json(&root, "node.json");
            self.frontend.node = Some((root, settings));
        }
        self.frontend
            .node
            .as_ref()
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    }

    fn save_node_settings(&mut self, settings: NodeSettings) {
        let root = self.project_root();
        if let Err(error) = save_json(&root, "node.json", &settings) {
            self.set_status(format!("Cannot save the Node settings: {error}"));
        }
        self.frontend.node = Some((root, settings));
    }

    /// The package manager of the package in `dir`.
    pub(super) fn package_manager(&mut self, dir: &Path) -> PackageManager {
        let configured = self.node_settings().package_manager;
        npm::detect(dir, &configured)
    }

    /// Runs `args` with the package manager of `dir` (an npm configuration).
    fn run_package_manager(&mut self, dir: &Path, args: Vec<String>) {
        use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
        let pm = self.package_manager(dir);
        let mut cfg = RunConfig {
            name: format!("{} {}", pm.id(), args.join(" ")),
            working_dir: Some(dir.to_path_buf()),
            temporary: true,
            ..Default::default()
        };
        if args.first().map(String::as_str) == Some("run") && args.len() == 2 {
            let mut spec = ConfigurationSpec::new(ConfigurationType::Npm);
            spec.target = args[1].clone();
            spec.executable = pm.id().into();
            if let Ok(materialized) = spec.materialize(&cfg) {
                cfg.kind = materialized.kind;
            }
            cfg.type_options = Some(spec);
        } else {
            cfg.kind = RunConfigKind::Program {
                program: pm.id().into(),
                args,
            };
        }
        self.launch_config(cfg, crate::run_context::RunMode::Run);
    }

    // ----- package.json ▶ icons, banner, navigation ------------------------------------------

    /// ▶ lines of a `package.json`: scripts and dependencies.
    pub(super) fn npm_run_lines(&self, i: usize) -> Option<Vec<usize>> {
        let tab = &self.tabs[i];
        if !is_package_json(tab.state.path.as_deref()) || usize::from(tab.state.doc.len()) > 1 << 20
        {
            return None;
        }
        let text = tab.state.doc.text();
        let mut lines: Vec<usize> = npm::scripts(&text)
            .iter()
            .map(|s| line_of(&text, s.range.start))
            .chain(
                npm::dependencies(&text)
                    .iter()
                    .map(|d| line_of(&text, d.name_range.start)),
            )
            .collect();
        lines.sort_unstable();
        lines.dedup();
        Some(lines)
    }

    /// The ▶ of `line` in a `package.json`: run the script, or update the
    /// dependency. False for other files.
    pub(super) fn npm_gutter_run(&mut self, i: usize, line: usize) -> bool {
        let Some(path) = self.tabs[i]
            .state
            .path
            .clone()
            .filter(|p| is_package_json(Some(p)))
        else {
            return false;
        };
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let text = self.tabs[i].state.doc.text();
        if let Some(script) = npm::scripts(&text)
            .into_iter()
            .find(|s| line_of(&text, s.range.start) == line)
        {
            let pm = self.package_manager(&dir);
            self.run_package_manager(&dir, pm.run_args(&script.name));
            return true;
        }
        if let Some(dep) = npm::dependencies(&text)
            .into_iter()
            .find(|d| line_of(&text, d.name_range.start) == line)
        {
            let pm = self.package_manager(&dir);
            self.run_package_manager(&dir, pm.update_args(Some(&dep.name)));
        }
        true
    }

    /// The banner and toolbar above `package.json` editors.
    pub(super) fn npm_editor_banner(&mut self, ui: &mut egui::Ui, i: usize) {
        let Some(path) = self.tabs[i]
            .state
            .path
            .clone()
            .filter(|p| is_package_json(Some(p)))
        else {
            return;
        };
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let text = self.tabs[i].state.doc.text();
        let pm = self.package_manager(&dir);
        let state = npm::install_state(&dir, &text);
        let mut run: Option<Vec<String>> = None;
        let mut choose: Option<String> = None;
        ui.horizontal(|ui| {
            if state != InstallState::UpToDate {
                ui.colored_label(
                    self.theme.warning,
                    if state == InstallState::NotInstalled {
                        "The dependencies of package.json are not installed."
                    } else {
                        "package.json changed since the last install."
                    },
                );
                if ui.button(format!("{} install", pm.id())).clicked() {
                    run = Some(pm.install_args());
                }
            }
            ui.label("Package manager:");
            egui::ComboBox::from_id_salt("package_manager")
                .selected_text(pm.id())
                .show_ui(ui, |ui| {
                    for candidate in PackageManager::ALL {
                        if ui
                            .selectable_label(candidate == pm, candidate.id())
                            .clicked()
                        {
                            choose = Some(candidate.id().into());
                        }
                    }
                })
                .combo_named("Package manager");
            if ui.button(format!("{} update", pm.id())).clicked() {
                run = Some(pm.update_args(None));
            }
        });
        if let Some(id) = choose {
            let mut settings = self.node_settings();
            settings.package_manager = id;
            self.save_node_settings(settings);
        }
        if let Some(args) = run {
            self.run_package_manager(&dir, args);
        }
    }

    // ----- the npm tool window ----------------------------------------------------------------

    /// The `package.json` files of the project (root and one level of
    /// sub-packages) with their scripts.
    fn npm_packages(&mut self) -> Vec<(PathBuf, Vec<npm::Script>)> {
        let root = self.project_root();
        if let Some((owner, packages)) = &self.frontend.packages {
            if owner == &root {
                return packages.clone();
            }
        }
        let mut files = vec![root.join("package.json")];
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if entry.path().is_dir()
                && !name.to_string_lossy().starts_with('.')
                && name != "node_modules"
                && name != "vendor"
            {
                files.push(entry.path().join("package.json"));
            }
        }
        let packages: Vec<(PathBuf, Vec<npm::Script>)> = files
            .into_iter()
            .filter_map(|f| {
                let text = std::fs::read_to_string(&f).ok()?;
                Some((f, npm::scripts(&text)))
            })
            .collect();
        self.frontend.packages = Some((root, packages.clone()));
        packages
    }

    /// The npm tool window: scripts per `package.json` with ▶ buttons.
    pub(super) fn npm_tool_ui(&mut self, ui: &mut egui::Ui) {
        let packages = self.npm_packages();
        let root = self.project_root();
        let mut run: Option<(PathBuf, Vec<String>)> = None;
        let mut open: Option<PathBuf> = None;
        let mut refresh = false;
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                refresh = true;
            }
            if let Some((file, _)) = packages.first() {
                let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
                let pm = self.package_manager(&dir);
                if ui.button(format!("{} install", pm.id())).clicked() {
                    run = Some((dir, pm.install_args()));
                }
            }
        });
        if packages.is_empty() {
            ui.label(
                egui::RichText::new("No package.json in the project.").color(self.theme.text_dim),
            );
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (file, scripts) in &packages {
                let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
                let pm = self.package_manager(&dir);
                let title = file
                    .strip_prefix(&root)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| file.display().to_string());
                egui::CollapsingHeader::new(format!("{title} ({})", pm.id()))
                    .default_open(true)
                    .show(ui, |ui| {
                        if scripts.is_empty() {
                            ui.label("No scripts");
                        }
                        for script in scripts {
                            ui.horizontal(|ui| {
                                if ui
                                    .button("▶")
                                    .on_hover_text(format!("{} run {}", pm.id(), script.name))
                                    .clicked()
                                {
                                    run = Some((dir.clone(), pm.run_args(&script.name)));
                                }
                                if ui.link(&script.name).clicked() {
                                    open = Some(file.clone());
                                }
                                ui.label(
                                    egui::RichText::new(&script.command)
                                        .color(self.theme.text_dim)
                                        .small(),
                                );
                            });
                        }
                    });
            }
        });
        if refresh {
            self.frontend.packages = None;
        }
        if let Some(file) = open {
            self.open_file(&file);
        }
        if let Some((dir, args)) = run {
            self.run_package_manager(&dir, args);
        }
    }

    // ----- completion ------------------------------------------------------------------------

    fn show_frontend_items(
        &mut self,
        i: usize,
        items: Vec<CompletionItem>,
        prefix_start: usize,
        explicit: bool,
    ) -> bool {
        if items.is_empty() {
            return explicit;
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
            prefix_start: TextSize::new(prefix_start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    fn tailwind_classes(&mut self) -> Option<Arc<Vec<String>>> {
        let root = self.project_root();
        if self
            .frontend
            .tailwind
            .as_ref()
            .is_none_or(|(r, _)| r != &root)
        {
            let classes = if frontend::uses_tailwind(&root) {
                frontend::tailwind_classes(&root)
            } else {
                Vec::new()
            };
            self.frontend.tailwind = Some((root, Arc::new(classes)));
        }
        self.frontend
            .tailwind
            .as_ref()
            .map(|(_, c)| c.clone())
            .filter(|c| !c.is_empty())
    }

    /// Completion of `package.json` versions, asset paths, Inertia pages,
    /// Alpine attributes and Tailwind classes. False elsewhere.
    pub(super) fn open_frontend_completion(&mut self, explicit: bool) -> bool {
        let Some(i) = self.active else { return false };
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let text = self.tabs[i].state.doc.text();
        let caret = usize::from(self.tabs[i].state.primary().head()).min(text.len());
        let language = self.tabs[i].state.language;
        let mk = |label: String, detail: &str, kind: CompletionKind| CompletionItem {
            insert: label.clone(),
            label: label.into(),
            detail: detail.into(),
            kind,
            caret_offset: None,
            priority: 0,
        };
        if is_package_json(Some(&path)) {
            let Some((package, range, prefix)) = npm::version_at(&text, caret) else {
                return false;
            };
            // A project can choose its npm registry URL. Never let untrusted
            // package.json text trigger a request to that project-supplied host.
            if self.project.is_none() || self.project_safe_mode() {
                self.set_status("Trust the project before fetching npm package versions");
                return explicit;
            }
            match self.frontend.versions.get(&package).cloned() {
                Some(Ok(versions)) => {
                    let items = npm::version_proposals(&versions, &prefix)
                        .into_iter()
                        .map(|v| mk(v, &package, CompletionKind::Variable))
                        .collect();
                    return self.show_frontend_items(i, items, range.start, explicit);
                }
                Some(Err(error)) => {
                    self.set_status(format!("npm registry: {error}"));
                    return explicit;
                }
                None => {
                    if self.frontend.versions_job.is_none() {
                        let registry = self.node_settings().registry;
                        let name = package.clone();
                        let handle = TaskManager::global()
                            .task(format!("Fetching versions of {package}"))
                            .spawn(move |progress| {
                                if progress.is_cancelled() {
                                    return Ok(Err("cancelled".into()));
                                }
                                Ok(npm::registry_versions(&registry, &name)
                                    .map_err(|e| e.to_string()))
                            });
                        self.frontend.versions_job = Some((package.clone(), handle));
                    }
                    self.set_status(format!("Fetching the versions of {package}…"));
                    return true;
                }
            }
        }
        let root = self.project_root();
        if matches!(language, Language::Php | Language::Blade | Language::Twig) {
            if let Some(asset) = frontend::asset_at(&text, caret) {
                let prefix = &text[asset.range.start..caret.max(asset.range.start)];
                let detail = match asset.kind {
                    AssetKind::Vite => "Vite",
                    AssetKind::Mix => "Mix",
                    AssetKind::Public => "public/",
                    AssetKind::InertiaPage => "Inertia page",
                };
                let items = frontend::candidates(&root, asset.kind)
                    .into_iter()
                    .filter(|c| c.contains(prefix))
                    .take(1000)
                    .map(|c| mk(c, detail, CompletionKind::Variable))
                    .collect();
                return self.show_frontend_items(i, items, asset.range.start, explicit);
            }
        }
        if !is_markup(language, Some(&path)) {
            return false;
        }
        if let Some(range) = frontend::class_at(&text, caret) {
            let Some(classes) = self.tailwind_classes() else {
                return false;
            };
            let typed = &text[range.clone()];
            let mut items: Vec<CompletionItem> = classes
                .iter()
                .filter(|c| c.starts_with(typed))
                .take(500)
                .map(|c| mk(c.clone(), "Tailwind CSS", CompletionKind::Keyword))
                .collect();
            items.extend(
                frontend::TAILWIND_VARIANTS
                    .iter()
                    .filter(|v| !typed.is_empty() && v.starts_with(typed))
                    .map(|v| mk(v.to_string(), "variant", CompletionKind::Keyword)),
            );
            return self.show_frontend_items(i, items, range.start, explicit);
        }
        if let Some(range) = frontend::alpine_attribute_at(&text, caret) {
            let typed = &text[range.clone()];
            let items: Vec<CompletionItem> = frontend::ALPINE_DIRECTIVES
                .iter()
                .filter(|(d, _)| d.starts_with(typed))
                .map(|(d, detail)| {
                    let mut item = mk(d.to_string(), detail, CompletionKind::Keyword);
                    if !d.ends_with(':') {
                        item.insert = format!("{d}=\"\"");
                        item.caret_offset = Some(d.len() + 2);
                    }
                    item
                })
                .collect();
            if items.is_empty() {
                return false;
            }
            return self.show_frontend_items(i, items, range.start, explicit);
        }
        false
    }

    /// Per frame: fetched versions reopen the completion popup.
    pub(super) fn poll_frontend(&mut self) {
        if self.project.is_some() {
            self.sync_template_data_languages();
        }
        if self.project.is_none() || self.project_safe_mode() {
            if let Some((_, handle)) = self.frontend.versions_job.take() {
                handle.cancel();
            }
            return;
        }
        let Some((package, handle)) = &mut self.frontend.versions_job else {
            return;
        };
        let Some(result) = handle.try_result() else {
            return;
        };
        let package = package.clone();
        self.frontend.versions_job = None;
        let versions = match result {
            Ok(v) => v,
            Err(TaskError::Failed(error)) => Err(error),
            Err(TaskError::Cancelled) => return,
        };
        self.frontend.versions.insert(package.clone(), versions);
        // Still in that dependency's version: show the proposals.
        let still_there = self.active.is_some_and(|i| {
            let tab = &self.tabs[i];
            let text = tab.state.doc.text();
            let caret = usize::from(tab.state.primary().head());
            npm::version_at(&text, caret).is_some_and(|(p, _, _)| p == package)
        });
        if still_there {
            self.open_frontend_completion(true);
        }
    }

    // ----- navigation ------------------------------------------------------------------------

    /// Go to Declaration on asset paths, Inertia pages and `package.json`
    /// dependencies. False elsewhere.
    pub(super) fn frontend_navigation(&mut self, offset: TextSize) -> bool {
        let Some(i) = self.active else { return false };
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        let text = self.tabs[i].state.doc.text();
        let offset = usize::from(offset).min(text.len());
        if is_package_json(Some(&path)) {
            let Some(dep) = npm::dependencies(&text)
                .into_iter()
                .find(|d| d.name_range.start <= offset && offset <= d.name_range.end)
            else {
                return false;
            };
            let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
            let target = dir
                .join("node_modules")
                .join(&dep.name)
                .join("package.json");
            if target.is_file() {
                self.open_file(&target);
            } else {
                self.set_status(format!("{} is not installed", dep.name));
            }
            return true;
        }
        if !matches!(
            self.tabs[i].state.language,
            Language::Php | Language::Blade | Language::Twig
        ) {
            return false;
        }
        let Some(asset) = frontend::asset_at(&text, offset) else {
            return false;
        };
        let root = self.project_root();
        let targets: Vec<features::Location> = frontend::resolve(&root, &asset)
            .into_iter()
            .map(|p| features::Location {
                path: p,
                range: TextRange::empty(TextSize::new(0)),
                is_stub: false,
            })
            .collect();
        self.navigate_locations(targets, &format!("'{}' not found", asset.name));
        true
    }

    // ----- Template Data Languages ------------------------------------------------------------

    fn template_data_languages(&mut self) -> TemplateDataLanguages {
        let root = self.project_root();
        if self
            .frontend
            .data_languages
            .as_ref()
            .is_none_or(|(r, _)| r != &root)
        {
            let settings: TemplateDataLanguages = load_json(&root, "template-data-languages.json");
            self.apply_template_data_languages(&root, &settings);
            self.frontend.data_languages = Some((root, settings));
        }
        self.frontend
            .data_languages
            .as_ref()
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    }

    fn apply_template_data_languages(&mut self, root: &Path, settings: &TemplateDataLanguages) {
        let mut map: Vec<(PathBuf, String)> = settings
            .mappings
            .iter()
            .map(|(p, l)| (root.join(p), data_language_id(l).to_string()))
            .collect();
        map.push((
            PathBuf::new(),
            data_language_id(&settings.project).to_string(),
        ));
        crate::editor::state::set_template_data_languages(map);
        for tab in &mut self.tabs {
            if tab.state.language == Language::Php {
                tab.state.invalidate_highlight();
            }
        }
    }

    /// Loads the project's mappings (on project open).
    pub(super) fn sync_template_data_languages(&mut self) {
        self.template_data_languages();
    }

    /// Settings › Languages & Frameworks › Template Data Languages.
    pub(super) fn page_template_data_languages(&mut self, ui: &mut egui::Ui) {
        let mut settings = self.template_data_languages();
        let before = settings.clone();
        ui.label(
            egui::RichText::new(
                "The language of the text outside <?php … ?> in PHP files, per directory or file.",
            )
            .color(self.theme.text_dim),
        );
        let combo = |ui: &mut egui::Ui, id: String, value: &mut String| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(value.clone())
                .show_ui(ui, |ui| {
                    for (name, _) in DATA_LANGUAGES {
                        ui.selectable_value(value, name.to_string(), *name);
                    }
                })
                .combo_named("Template data language");
        };
        ui.horizontal(|ui| {
            ui.label("Project language");
            combo(ui, "tdl_project".into(), &mut settings.project);
        });
        let mut remove = None;
        egui::Grid::new("template_data_languages")
            .num_columns(3)
            .show(ui, |ui| {
                for (n, (path, language)) in settings.mappings.iter_mut().enumerate() {
                    ui.label(path.as_str());
                    combo(ui, format!("tdl_{n}"), language);
                    if ui.button("Remove").clicked() {
                        remove = Some(n);
                    }
                    ui.end_row();
                }
            });
        if let Some(n) = remove {
            settings.mappings.remove(n);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.frontend.new_mapping)
                    .hint_text("directory or file, relative to the project")
                    .desired_width(320.0),
            );
            if ui.button("Add").clicked() && !self.frontend.new_mapping.trim().is_empty() {
                settings.mappings.push((
                    self.frontend
                        .new_mapping
                        .trim()
                        .trim_matches('/')
                        .to_string(),
                    "HTML".into(),
                ));
                self.frontend.new_mapping.clear();
            }
        });
        if settings != before {
            let root = self.project_root();
            if let Err(error) = save_json(&root, "template-data-languages.json", &settings) {
                self.set_status(format!("Cannot save the template data languages: {error}"));
            }
            self.apply_template_data_languages(&root, &settings);
            self.frontend.data_languages = Some((root, settings));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(root: &Path, file: &str, text: &str) -> IdeApp {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.open_file(&path);
        app
    }

    fn caret(app: &mut IdeApp, at: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(at as u32))]);
    }

    fn labels(app: &IdeApp) -> Vec<String> {
        app.completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect()
    }

    #[test]
    fn package_json_scripts_banner_and_versions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let package = "{\n  \"scripts\": {\n    \"dev\": \"vite\"\n  },\n  \"devDependencies\": {\n    \"vite\": \"^\"\n  }\n}\n";
        std::fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
        let mut app = app(root, "package.json", package);
        let i = app.active.unwrap();
        assert_eq!(app.npm_run_lines(i), Some(vec![2, 5]));
        assert_eq!(app.package_manager(root), PackageManager::Pnpm);
        // Versions come from the cache (the registry is not contacted).
        app.frontend.versions.insert(
            "vite".into(),
            Ok(vec!["6.1.0".into(), "6.0.0".into(), "5.4.2".into()]),
        );
        caret(&mut app, package.find("\"^\"").unwrap() + 2);
        assert!(app.open_frontend_completion(true));
        assert_eq!(labels(&app), ["^6.1.0"]);
        // The project setting wins over detection.
        let mut settings = app.node_settings();
        settings.package_manager = "bun".into();
        app.save_node_settings(settings);
        assert_eq!(app.package_manager(root), PackageManager::Bun);
        assert_eq!(app.npm_packages()[0].1[0].name, "dev");
    }

    #[test]
    fn untrusted_project_never_fetches_its_configured_npm_registry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let package = r#"{"dependencies":{"vite":"^"}}"#;
        let mut app = app(root, "package.json", package);
        let mut settings = app.node_settings();
        settings.registry = "http://127.0.0.1:9".into();
        app.save_node_settings(settings);
        caret(&mut app, package.find("\"^\"").unwrap() + 2);
        app.safe_mode = true;
        assert!(app.project_safe_mode());
        assert!(app.open_frontend_completion(true));
        assert!(app.frontend.versions_job.is_none());
        assert!(!app.frontend.versions.contains_key("vite"));

        // Revoking trust also discards a request queued while trusted.
        app.safe_mode = false;
        app.frontend.versions_job = Some((
            "vite".into(),
            TaskManager::global()
                .task("Cached version fixture")
                .spawn(|_| Ok(Ok(vec!["1.2.3".into()]))),
        ));
        app.safe_mode = true;
        app.poll_frontend();
        assert!(app.frontend.versions_job.is_none());
        assert!(!app.frontend.versions.contains_key("vite"));
    }

    #[test]
    fn assets_inertia_alpine_and_tailwind() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (file, text) in [
            ("resources/js/app.js", ""),
            ("resources/css/app.css", ""),
            ("resources/js/Pages/Users/Index.vue", "<template/>"),
            (
                "tailwind.config.js",
                "export default { theme: { extend: { colors: { brand: '#f00' } } } };\n",
            ),
        ] {
            let p = root.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let blade = "@vite(['resources/css/app.css', 'resources/js/'])\n<div x-sh class=\"p-4 bg-bra\"></div>\n";
        let mut app = app(root, "resources/views/home.blade.php", blade);
        caret(
            &mut app,
            blade.find("resources/js/").unwrap() + "resources/js/".len(),
        );
        assert!(app.open_frontend_completion(true));
        assert!(
            labels(&app).contains(&"resources/js/app.js".to_string()),
            "{:?}",
            labels(&app)
        );
        let at = blade.find("resources/css").unwrap() + 3;
        assert!(app.frontend_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert!(active
            .path
            .as_ref()
            .unwrap()
            .ends_with("resources/css/app.css"));
        app.open_file(&root.join("resources/views/home.blade.php"));
        caret(&mut app, blade.find("x-sh").unwrap() + 4);
        assert!(app.open_frontend_completion(true));
        assert_eq!(labels(&app), ["x-show"]);
        assert_eq!(app.completion.items[0].insert, "x-show=\"\"");
        caret(&mut app, blade.find("bg-bra").unwrap() + 6);
        assert!(app.open_frontend_completion(true));
        assert_eq!(labels(&app), ["bg-brand"]);
        // Inertia pages.
        let php = "<?php\nreturn Inertia::render('Users/In');\n";
        let mut app2 = app_open(
            &mut app,
            root,
            "app/Http/Controllers/UserController.php",
            php,
        );
        caret(&mut app2, php.find("Users/In").unwrap() + 8);
        assert!(app2.open_frontend_completion(true));
        assert_eq!(labels(&app2), ["Users/Index"]);
    }

    fn app_open(_: &mut IdeApp, root: &Path, file: &str, text: &str) -> IdeApp {
        app(root, file, text)
    }

    #[test]
    fn template_data_languages_drive_php_highlighting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = app(
            root,
            "feeds/rss.php",
            "<?php $x = 1; ?>\n<rss><item/></rss>\n",
        );
        let settings = TemplateDataLanguages {
            project: "HTML".into(),
            mappings: vec![("feeds".into(), "XML".into())],
        };
        app.apply_template_data_languages(root, &settings);
        assert_eq!(
            crate::editor::state::template_data_language(Some(&root.join("feeds/rss.php"))),
            "xml"
        );
        assert_eq!(
            crate::editor::state::template_data_language(Some(&root.join("index.php"))),
            "html"
        );
        assert_eq!(data_language_id("Plain text"), "text");
        let _ = &mut app;
    }
}
