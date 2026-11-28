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
use rustphp_project::php::remote::{
    ComposeMode, ComposeTarget, DockerTarget, PathMapping, PhpTarget, SshAuth, SshTarget, WslTarget,
};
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
    /// Package-manager execution target; existing project settings stay local.
    pub target: NodeTarget,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum NodeTarget {
    #[default]
    Local,
    Wsl {
        distribution: String,
    },
    Docker {
        image: String,
    },
    Compose {
        service: String,
        /// Compose files relative to the project, or absolute paths.
        #[serde(default)]
        compose_files: Vec<PathBuf>,
        /// Project directory as mounted inside the selected service.
        project_path: String,
        #[serde(default)]
        mode: ComposeMode,
    },
    Ssh {
        target: SshTarget,
        /// Project directory on the SSH host.
        project_path: String,
    },
    /// `.rustphp/node.json` exists but cannot be read: never fall back to a
    /// local run of a project configured for a remote interpreter.
    #[serde(skip)]
    Invalid {
        error: String,
    },
}

fn valid_remote_project_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|part| matches!(part, "." | ".."))
}

/// Bind a materialized package-manager command to the project's Node target.
/// Keep the editable Npm configuration separate so reruns lower it only once.
pub(super) fn bind_node_package_launch(
    mut config: RunConfig,
    target: &NodeTarget,
    root: &Path,
) -> Result<RunConfig, String> {
    let (remote, mappings) = match target {
        NodeTarget::Local => return Ok(config),
        NodeTarget::Invalid { error } => {
            return Err(format!(
                "Fix .rustphp/node.json before running the package manager: {error}"
            ))
        }
        NodeTarget::Wsl { distribution } => (
            PhpTarget::Wsl(WslTarget {
                distribution: distribution.clone(),
                user: None,
            }),
            None,
        ),
        NodeTarget::Docker { image } => (
            PhpTarget::Docker(DockerTarget {
                image: image.clone(),
                ..Default::default()
            }),
            None,
        ),
        NodeTarget::Compose {
            service,
            compose_files,
            project_path,
            mode,
        } => {
            if !valid_remote_project_path(project_path) {
                return Err("Set an absolute project path in the Compose service".into());
            }
            let files = compose_files
                .iter()
                .map(|file| {
                    if file.is_absolute() {
                        file.clone()
                    } else {
                        root.join(file)
                    }
                })
                .collect();
            (
                PhpTarget::Compose(ComposeTarget {
                    service: service.clone(),
                    compose_files: files,
                    mode: *mode,
                    ..Default::default()
                }),
                Some(vec![PathMapping::new(root, project_path.clone())]),
            )
        }
        NodeTarget::Ssh {
            target: ssh,
            project_path,
        } => {
            if !valid_remote_project_path(project_path) {
                return Err("Set an absolute project path on the SSH host".into());
            }
            if ssh.port == 0 {
                return Err("Choose a valid SSH port".into());
            }
            match &ssh.auth {
                SshAuth::Password => {
                    return Err("SSH Node runs require ssh-agent or a key file; password authentication is unavailable".into());
                }
                SshAuth::KeyPair { key_file } if key_file.as_os_str().is_empty() => {
                    return Err("Choose an SSH key file".into());
                }
                _ => {}
            }
            (
                PhpTarget::Ssh(ssh.clone()),
                Some(vec![PathMapping::new(root, project_path.clone())]),
            )
        }
    };
    let RunConfigKind::Program { program, args } = &config.kind else {
        return Err("The Node package manager must be a program configuration".into());
    };
    let cwd = config.working_dir_in(root);
    // A rooted path is a local executable too: on Windows `\usr\bin\npm` and
    // `/usr/bin/npm` have no drive (so are not absolute) but name a local file.
    if program.is_absolute() || program.has_root() {
        return Err(format!(
            "Choose a package manager on the {} PATH, not a local executable",
            remote.kind_label()
        ));
    }
    let manager = program.to_string_lossy();
    let manager = manager
        .strip_suffix(".cmd")
        .filter(|id| PackageManager::from_id(id).is_some())
        .unwrap_or(&manager);
    let mut argv = vec![manager.to_string()];
    argv.extend(args.iter().cloned());
    argv.extend(RunConfig::split_args(&config.parameters));
    let command = match mappings {
        Some(mappings) => remote.command_line_with_mappings(root, argv, &cwd, &mappings),
        None => remote.command_line(root, argv, &cwd),
    }?;
    config.kind = RunConfigKind::Program {
        program: command.program,
        args: command.args,
    };
    config.working_dir = command.cwd;
    config.parameters.clear();
    Ok(config)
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
    /// The last inspected JS/TS/Vue document (unresolved alias imports):
    /// `(document, version, when)`; rechecked when edited or every 2 s so
    /// created / deleted files are noticed.
    js_inspected: Option<(rustphp_text::DocumentId, u64, std::time::Instant)>,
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
            let path = root.join(".rustphp/node.json");
            let settings = match std::fs::read_to_string(&path) {
                Err(_) => NodeSettings::default(),
                Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| NodeSettings {
                    target: NodeTarget::Invalid {
                        error: error.to_string(),
                    },
                    ..Default::default()
                }),
            };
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
            match bind_node_package_launch(cfg, &self.node_settings().target, &self.project_root())
            {
                Ok(bound) => cfg = bound,
                Err(error) => {
                    self.set_status(error);
                    return;
                }
            }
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
        let mut node = self.node_settings();
        let mut target = match &node.target {
            NodeTarget::Local => 0,
            NodeTarget::Wsl { .. } => 1,
            NodeTarget::Docker { .. } => 2,
            NodeTarget::Compose { .. } => 3,
            NodeTarget::Ssh { .. } => 4,
            NodeTarget::Invalid { .. } => 5,
        };
        let previous = target;
        ui.horizontal(|ui| {
            ui.label("Node interpreter:");
            egui::ComboBox::from_id_salt("npm_node_target")
                .selected_text(match target {
                    1 => "WSL",
                    2 => "Docker",
                    3 => "Docker Compose",
                    4 => "SSH",
                    5 => "Invalid node.json",
                    _ => "Local",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut target, 0, "Local");
                    ui.selectable_value(&mut target, 1, "WSL");
                    ui.selectable_value(&mut target, 2, "Docker");
                    ui.selectable_value(&mut target, 3, "Docker Compose");
                    ui.selectable_value(&mut target, 4, "SSH");
                })
                .combo_named("Node interpreter");
        });
        if target != previous {
            node.target = match target {
                1 => NodeTarget::Wsl {
                    distribution: String::new(),
                },
                2 => NodeTarget::Docker {
                    image: String::new(),
                },
                3 => NodeTarget::Compose {
                    service: String::new(),
                    compose_files: Vec::new(),
                    project_path: String::new(),
                    mode: ComposeMode::Exec,
                },
                4 => NodeTarget::Ssh {
                    target: SshTarget::default(),
                    project_path: String::new(),
                },
                _ => NodeTarget::Local,
            };
        }
        let mut changed = target != previous;
        match &mut node.target {
            NodeTarget::Wsl { distribution } => {
                ui.horizontal(|ui| {
                    ui.label("WSL distribution (blank: default):");
                    changed |= ui.text_edit_singleline(distribution).changed();
                });
            }
            NodeTarget::Docker { image } => {
                ui.horizontal(|ui| {
                    ui.label("Docker image with Node and the package manager:");
                    changed |= ui.text_edit_singleline(image).changed();
                });
            }
            NodeTarget::Compose {
                service,
                compose_files,
                project_path,
                mode,
            } => {
                ui.horizontal(|ui| {
                    ui.label("Compose service with Node and the package manager:");
                    changed |= ui.text_edit_singleline(service).changed();
                });
                ui.horizontal(|ui| {
                    ui.label("Project path inside the service:");
                    changed |= ui.text_edit_singleline(project_path).changed();
                });
                let mut files = compose_files
                    .iter()
                    .map(|file| file.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("; ");
                ui.horizontal(|ui| {
                    ui.label("Compose files (semicolon-separated; blank: default):");
                    if ui.text_edit_singleline(&mut files).changed() {
                        *compose_files = files
                            .split(';')
                            .map(str::trim)
                            .filter(|file| !file.is_empty())
                            .map(PathBuf::from)
                            .collect();
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Container:");
                    changed |= ui
                        .selectable_value(mode, ComposeMode::Exec, "Exec running service")
                        .changed();
                    changed |= ui
                        .selectable_value(mode, ComposeMode::Run, "Run new container")
                        .changed();
                });
            }
            NodeTarget::Ssh {
                target: ssh,
                project_path,
            } => {
                ui.horizontal(|ui| {
                    ui.label("SSH host:");
                    changed |= ui.text_edit_singleline(&mut ssh.host).changed();
                    ui.label("User:");
                    changed |= ui.text_edit_singleline(&mut ssh.user).changed();
                    ui.label("Port:");
                    changed |= ui
                        .add(egui::DragValue::new(&mut ssh.port).range(1..=65535))
                        .changed();
                });
                ui.horizontal(|ui| {
                    ui.label("Project path on SSH host:");
                    changed |= ui.text_edit_singleline(project_path).changed();
                });
                let mut key_file = match &ssh.auth {
                    SshAuth::KeyPair { key_file } => key_file.to_string_lossy().into_owned(),
                    _ => String::new(),
                };
                ui.horizontal(|ui| {
                    ui.label("SSH key file (blank: ssh-agent/config):");
                    if ui.text_edit_singleline(&mut key_file).changed() {
                        ssh.auth = if key_file.trim().is_empty() {
                            SshAuth::Agent
                        } else {
                            SshAuth::KeyPair {
                                key_file: key_file.into(),
                            }
                        };
                        changed = true;
                    }
                });
                let mut config_file = ssh
                    .ssh_config_file
                    .as_ref()
                    .map(|file| file.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.label("SSH config file (blank: OpenSSH default):");
                    if ui.text_edit_singleline(&mut config_file).changed() {
                        ssh.ssh_config_file =
                            (!config_file.trim().is_empty()).then(|| PathBuf::from(config_file));
                        changed = true;
                    }
                });
                if matches!(&ssh.auth, SshAuth::Password) {
                    ui.label("Password login is unavailable for Node runs; choose ssh-agent or a key file.");
                }
            }
            NodeTarget::Invalid { error } => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!(".rustphp/node.json cannot be read: {error}"),
                );
            }
            NodeTarget::Local => {}
        }
        if changed {
            self.save_node_settings(node);
        }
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

    /// Unsaved source/manifest bytes shared by completion, navigation and diagnostics.
    pub(super) fn frontend_source_overlays(&self) -> Vec<(PathBuf, String)> {
        let root = self.project_root();
        self.tabs
            .iter()
            .filter(|tab| {
                !tab.state.is_large_file() && usize::from(tab.state.doc.len()) <= 2 * 1024 * 1024
            })
            .filter_map(|tab| {
                let path = tab.state.path.as_ref()?;
                path.starts_with(&root)
                    .then(|| (path.clone(), tab.state.doc.text()))
            })
            .take(128)
            .collect()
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
            if let Some(query) = frontend::asset_query_at(&text, caret) {
                let asset = &query.reference;
                let prefix = &text[asset.range.start..caret.max(asset.range.start)];
                let detail = match asset.kind {
                    AssetKind::Vite => "Vite",
                    AssetKind::Mix => "Mix",
                    AssetKind::Public => "public/",
                    AssetKind::InertiaPage => "Inertia page",
                };
                let items =
                    frontend::candidates_for_query(&root, &query, &self.frontend_source_overlays())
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

    /// Unresolved aliased imports (`@/components/Missing.vue`) of the active
    /// JavaScript / TypeScript / Vue file, as framework diagnostics.
    fn frontend_js_inspections(&mut self) {
        let Some(i) = self.active else { return };
        let Some(tab) = self.tabs.get(i) else { return };
        let Some(path) = tab.state.path.clone() else {
            return;
        };
        let script = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext,
                    "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx" | "vue" | "svelte"
                )
            });
        if !script || usize::from(tab.state.doc.len()) > 2 * 1024 * 1024 {
            return;
        }
        let root = self.project_root();
        if !path.starts_with(&root) {
            return;
        }
        let key = (tab.state.doc.identity(), tab.state.doc.version());
        if self
            .frontend
            .js_inspected
            .is_some_and(|(document, version, when)| {
                (document, version) == key && when.elapsed() < std::time::Duration::from_secs(2)
            })
        {
            return;
        }
        self.frontend.js_inspected = Some((key.0, key.1, std::time::Instant::now()));
        let text = tab.state.doc.text();
        let diagnostics: Vec<rustphp_core::Diagnostic> =
            frontend::js_import_problems(&root, &path, &text)
                .into_iter()
                .map(|p| {
                    rustphp_core::Diagnostic::new(
                        p.range,
                        rustphp_core::Severity::Error,
                        "JSUnresolvedImport",
                        p.message,
                    )
                })
                .collect();
        let tab = &mut self.tabs[i];
        let previous = tab
            .state
            .framework_diagnostics
            .as_ref()
            .filter(|(version, _)| *version == tab.state.doc.version())
            .map(|(_, d)| d);
        if previous != Some(&diagnostics) {
            tab.state.framework_diagnostics = Some((tab.state.doc.version(), diagnostics));
        }
    }

    /// Per frame: fetched versions reopen the completion popup.
    pub(super) fn poll_frontend(&mut self) {
        if self.project.is_some() {
            self.sync_template_data_languages();
        }
        if self.project.is_some() && !self.project_safe_mode() {
            self.frontend_js_inspections();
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
        if let Some(target) = frontend::js_alias_target(&self.project_root(), &path, &text, offset)
        {
            self.navigate_locations(
                vec![features::Location {
                    path: target,
                    range: TextRange::empty(TextSize::new(0)),
                    is_stub: false,
                }],
                "JavaScript alias target not found",
            );
            return true;
        }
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
        let Some(query) = frontend::asset_query_at(&text, offset) else {
            return false;
        };
        let root = self.project_root();
        let asset = &query.reference;
        let targets: Vec<features::Location> =
            frontend::resolve_query(&root, &query, &self.frontend_source_overlays())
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

    /// Windows, `RUSTPHP_WSL_ACCEPTANCE=1` (see `rustphp_project::php::wsl_acceptance`):
    /// npm with the project's WSL Node target runs in the distribution for a Windows
    /// project — `npm install` writes `package-lock.json` into the Windows project and a
    /// package script runs on Linux in the mapped `/mnt/<drive>` directory.
    #[cfg(windows)]
    #[test]
    fn real_wsl_npm_runs_in_the_distribution_for_a_windows_project() {
        use rustphp_project::php::wsl_acceptance::WslAcceptance;
        let Some(wsl) = WslAcceptance::from_env() else {
            return;
        };
        let root = wsl.windows_project("npm");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"acme-app","version":"1.0.0","private":true,"scripts":{"where":"node -e \"console.log(process.platform + '|' + process.cwd())\""}}"#,
        )
        .unwrap();
        let target = NodeTarget::Wsl {
            distribution: wsl.distribution.clone(),
        };
        let run = |args: &[&str]| {
            let config = RunConfig {
                name: "npm".into(),
                kind: RunConfigKind::Program {
                    program: "npm".into(),
                    args: args.iter().map(|a| a.to_string()).collect(),
                },
                ..Default::default()
            };
            let bound = bind_node_package_launch(config, &target, &root).unwrap();
            let RunConfigKind::Program { program, args } = bound.kind else {
                panic!("package manager must remain a program");
            };
            assert_eq!(program, PathBuf::from("wsl.exe"));
            let output = std::process::Command::new(&program)
                .args(&args)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{args:?}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        run(&["install", "--no-audit", "--no-fund"]);
        assert!(
            root.join("package-lock.json").is_file(),
            "lock file in the Windows project"
        );
        let remote = rustphp_project::php::remote::wsl_path(&root.to_string_lossy()).unwrap();
        let out = run(&["run", "--silent", "where"]);
        assert!(out.contains(&format!("linux|{remote}")), "{out}");
    }

    #[test]
    fn wsl_package_manager_commands_map_project_and_preserve_arguments() {
        use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};

        let root = Path::new(r"C:\projects\shop");
        let target = NodeTarget::Wsl {
            distribution: "Ubuntu".into(),
        };
        for manager in PackageManager::ALL {
            let config = RunConfig {
                name: manager.id().into(),
                kind: RunConfigKind::Program {
                    program: manager.id().into(),
                    args: manager.update_args(Some("my-package")),
                },
                ..Default::default()
            };
            let bound = bind_node_package_launch(config, &target, root).unwrap();
            let RunConfigKind::Program { program, args } = bound.kind else {
                panic!("package manager must remain a program");
            };
            assert_eq!(program, PathBuf::from("wsl.exe"));
            let mut expected = vec![
                "--distribution".to_string(),
                "Ubuntu".to_string(),
                "--cd".to_string(),
                "/mnt/c/projects/shop".to_string(),
                "--exec".to_string(),
                manager.id().to_string(),
            ];
            expected.extend(manager.update_args(Some("my-package")));
            assert_eq!(args, expected);
        }
        let mut spec = ConfigurationSpec::new(ConfigurationType::Npm);
        spec.target = "dev".into();
        spec.executable = "pnpm".into();
        let config = RunConfig {
            name: "dev".into(),
            type_options: Some(spec.clone()),
            parameters: "-- --host 0.0.0.0".into(),
            ..Default::default()
        };
        let lowered = spec.materialize(&config).unwrap();
        let bound = bind_node_package_launch(lowered, &target, root).unwrap();
        let RunConfigKind::Program { args, .. } = bound.kind else {
            panic!("npm configuration must materialize to a program");
        };
        assert_eq!(args[5..], ["pnpm", "run", "dev", "--", "--host", "0.0.0.0"]);
        assert!(
            bound.parameters.is_empty(),
            "arguments belong inside the WSL command"
        );
        assert_eq!(NodeSettings::default().target, NodeTarget::Local);
        let windows_launcher = RunConfig {
            kind: RunConfigKind::Program {
                program: "npm.cmd".into(),
                args: vec!["install".into()],
            },
            ..Default::default()
        };
        let bound = bind_node_package_launch(windows_launcher, &target, root).unwrap();
        let RunConfigKind::Program { args, .. } = bound.kind else {
            panic!("npm must remain a program");
        };
        assert_eq!(args[5..], ["npm", "install"]);
        assert!(bind_node_package_launch(
            RunConfig {
                kind: RunConfigKind::Program {
                    program: "/usr/bin/npm".into(),
                    args: vec!["install".into()],
                },
                ..Default::default()
            },
            &target,
            root
        )
        .is_err());
        assert!(bind_node_package_launch(
            RunConfig {
                kind: RunConfigKind::Program {
                    program: "npm".into(),
                    args: vec!["install".into()],
                },
                ..Default::default()
            },
            &target,
            Path::new("/unmapped-linux-project")
        )
        .is_err());
    }

    #[test]
    fn docker_package_managers_mount_the_project_and_keep_working_directories() {
        use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};

        let root = Path::new("/projects/shop");
        let package_dir = root.join("apps/store");
        let target = NodeTarget::Docker {
            image: "node:22".into(),
        };
        let settings = NodeSettings {
            target: target.clone(),
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<NodeSettings>(&serde_json::to_string(&settings).unwrap())
                .unwrap(),
            settings
        );
        for manager in PackageManager::ALL {
            for command in [manager.install_args(), manager.update_args(Some("catalog"))] {
                let config = RunConfig {
                    kind: RunConfigKind::Program {
                        program: manager.id().into(),
                        args: command.clone(),
                    },
                    working_dir: Some(package_dir.clone()),
                    ..Default::default()
                };
                let bound = bind_node_package_launch(config, &target, root).unwrap();
                let RunConfigKind::Program { program, args } = bound.kind else {
                    panic!("package manager must remain a program");
                };
                assert_eq!(program, PathBuf::from("docker"));
                let mut expected = vec![
                    "run".to_string(),
                    "--rm".into(),
                    "-i".into(),
                    "-v".into(),
                    "/projects/shop:/opt/project".into(),
                    "-w".into(),
                    "/opt/project/apps/store".into(),
                    "--entrypoint=".into(),
                    "node:22".into(),
                    manager.id().into(),
                ];
                expected.extend(command);
                assert_eq!(args, expected);
                assert_eq!(bound.working_dir, Some(root.to_path_buf()));
            }
        }
        let mut spec = ConfigurationSpec::new(ConfigurationType::Npm);
        spec.target = "dev".into();
        spec.executable = "pnpm".into();
        let configuration = RunConfig {
            type_options: Some(spec.clone()),
            working_dir: Some(package_dir),
            parameters: "-- --host 0.0.0.0".into(),
            ..Default::default()
        };
        let bound =
            bind_node_package_launch(spec.materialize(&configuration).unwrap(), &target, root)
                .unwrap();
        let RunConfigKind::Program { args, .. } = bound.kind else {
            panic!("npm configuration must materialize to a program");
        };
        assert_eq!(
            &args[9..],
            ["pnpm", "run", "dev", "--", "--host", "0.0.0.0"]
        );
        assert!(bound.parameters.is_empty());
        let invalid = RunConfig {
            kind: RunConfigKind::Program {
                program: "npm".into(),
                args: vec!["install".into()],
            },
            ..Default::default()
        };
        assert!(bind_node_package_launch(
            invalid.clone(),
            &NodeTarget::Docker {
                image: String::new()
            },
            root
        )
        .is_err());
        assert!(bind_node_package_launch(
            invalid.clone(),
            &NodeTarget::Docker {
                image: "-bad".into()
            },
            root
        )
        .is_err());
        assert!(bind_node_package_launch(
            RunConfig {
                working_dir: Some("/outside".into()),
                ..invalid.clone()
            },
            &target,
            root
        )
        .is_err());
        assert!(bind_node_package_launch(
            RunConfig {
                kind: RunConfigKind::Program {
                    program: "/usr/bin/npm".into(),
                    args: vec![]
                },
                ..invalid
            },
            &target,
            root
        )
        .is_err());
    }

    #[test]
    fn compose_package_managers_use_service_mount_files_and_working_directory() {
        use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};

        use crate::plain_path::test_paths::{abs, abs_str};
        let root = &abs("/projects/shop");
        let package_dir = root.join("apps/store");
        let target = NodeTarget::Compose {
            service: "web".into(),
            compose_files: vec!["compose.yml".into(), abs("/shared/dev compose.yml")],
            project_path: "/srv/shop".into(),
            mode: ComposeMode::Exec,
        };
        let settings = NodeSettings {
            target: target.clone(),
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<NodeSettings>(&serde_json::to_string(&settings).unwrap())
                .unwrap(),
            settings
        );
        for manager in PackageManager::ALL {
            for command in [manager.install_args(), manager.update_args(Some("catalog"))] {
                let config = RunConfig {
                    kind: RunConfigKind::Program {
                        program: manager.id().into(),
                        args: command.clone(),
                    },
                    working_dir: Some(package_dir.clone()),
                    ..Default::default()
                };
                let bound = bind_node_package_launch(config, &target, root).unwrap();
                let RunConfigKind::Program { program, args } = bound.kind else {
                    panic!("package manager must remain a program");
                };
                assert_eq!(program, PathBuf::from("docker"));
                let mut expected = vec![
                    "compose".to_string(),
                    "-f".into(),
                    abs_str("/projects/shop/compose.yml"),
                    "-f".into(),
                    abs_str("/shared/dev compose.yml"),
                    "exec".into(),
                    "-T".into(),
                    "-w".into(),
                    "/srv/shop/apps/store".into(),
                    "--".into(),
                    "web".into(),
                    manager.id().into(),
                ];
                expected.extend(command);
                assert_eq!(args, expected);
                assert_eq!(bound.working_dir, Some(root.to_path_buf()));
            }
        }
        let mut spec = ConfigurationSpec::new(ConfigurationType::Npm);
        spec.target = "dev".into();
        spec.executable = "pnpm".into();
        let configuration = RunConfig {
            type_options: Some(spec.clone()),
            working_dir: Some(package_dir),
            parameters: "-- --host 0.0.0.0".into(),
            ..Default::default()
        };
        let bound =
            bind_node_package_launch(spec.materialize(&configuration).unwrap(), &target, root)
                .unwrap();
        let RunConfigKind::Program { args, .. } = bound.kind else {
            panic!("npm configuration must materialize to a program");
        };
        assert_eq!(
            &args[11..],
            ["pnpm", "run", "dev", "--", "--host", "0.0.0.0"]
        );
        assert!(bound.parameters.is_empty());
    }

    #[test]
    fn compose_run_mode_and_invalid_configuration_never_launch_a_local_manager() {
        let root = Path::new("/projects/shop");
        let config = RunConfig {
            kind: RunConfigKind::Program {
                program: "npm".into(),
                args: vec!["install".into()],
            },
            ..Default::default()
        };
        let target = NodeTarget::Compose {
            service: "web".into(),
            compose_files: Vec::new(),
            project_path: "/workspace".into(),
            mode: ComposeMode::Run,
        };
        let bound = bind_node_package_launch(config.clone(), &target, root).unwrap();
        assert_eq!(
            bound.kind,
            RunConfigKind::Program {
                program: "docker".into(),
                args: [
                    "compose",
                    "run",
                    "--rm",
                    "-T",
                    "--no-deps",
                    "-w",
                    "/workspace",
                    "--",
                    "web",
                    "npm",
                    "install",
                ]
                .map(str::to_string)
                .to_vec(),
            }
        );
        for (service, project_path) in [
            ("", "/workspace"),
            ("-bad", "/workspace"),
            ("web", ""),
            ("web", "workspace"),
            ("web", "/workspace/../escape"),
        ] {
            let target = NodeTarget::Compose {
                service: service.into(),
                compose_files: Vec::new(),
                project_path: project_path.into(),
                mode: ComposeMode::Run,
            };
            assert!(bind_node_package_launch(config.clone(), &target, root).is_err());
        }
        assert!(bind_node_package_launch(
            RunConfig {
                working_dir: Some("/outside".into()),
                ..config.clone()
            },
            &target,
            root
        )
        .is_err());
        assert!(bind_node_package_launch(
            RunConfig {
                kind: RunConfigKind::Program {
                    program: "/usr/bin/npm".into(),
                    args: vec![]
                },
                ..config
            },
            &target,
            root
        )
        .is_err());
    }

    fn ssh_node_target(auth: SshAuth) -> NodeTarget {
        NodeTarget::Ssh {
            target: SshTarget {
                host: "build.example.test".into(),
                port: 2222,
                user: "deploy".into(),
                auth,
                ..Default::default()
            },
            project_path: "/srv/shop".into(),
        }
    }

    #[test]
    fn ssh_package_managers_use_remote_project_mapping_and_quote_arguments() {
        use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};

        let root = Path::new("/projects/shop");
        let package_dir = root.join("apps/store");
        let target = ssh_node_target(SshAuth::Agent);
        let settings = NodeSettings {
            target: target.clone(),
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_str::<NodeSettings>(&serde_json::to_string(&settings).unwrap())
                .unwrap(),
            settings
        );
        for manager in PackageManager::ALL {
            for command in [manager.install_args(), manager.update_args(Some("catalog"))] {
                let config = RunConfig {
                    kind: RunConfigKind::Program {
                        program: manager.id().into(),
                        args: command.clone(),
                    },
                    working_dir: Some(package_dir.clone()),
                    ..Default::default()
                };
                let bound = bind_node_package_launch(config, &target, root).unwrap();
                let RunConfigKind::Program { program, args } = bound.kind else {
                    panic!("package manager must remain a program");
                };
                assert_eq!(program, PathBuf::from("ssh"));
                assert_eq!(
                    &args[..10],
                    [
                        "-p",
                        "2222",
                        "-o",
                        "BatchMode=yes",
                        "-o",
                        "ConnectTimeout=10",
                        "-o",
                        "StrictHostKeyChecking=yes",
                        "-T",
                        "--"
                    ]
                );
                assert_eq!(args[10], "deploy@build.example.test");
                let expected = std::iter::once(manager.id().to_string())
                    .chain(command)
                    .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
                    .collect::<Vec<_>>()
                    .join(" ");
                assert_eq!(
                    args[11],
                    format!("cd '/srv/shop/apps/store' && exec {expected}")
                );
                assert_eq!(bound.working_dir, Some(package_dir.clone()));
            }
        }

        let mut spec = ConfigurationSpec::new(ConfigurationType::Npm);
        spec.target = "dev".into();
        spec.executable = "pnpm".into();
        let config = RunConfig {
            type_options: Some(spec.clone()),
            working_dir: Some(package_dir),
            parameters: "-- --host '0.0.0.0; echo injected'".into(),
            ..Default::default()
        };
        let bound =
            bind_node_package_launch(spec.materialize(&config).unwrap(), &target, root).unwrap();
        let RunConfigKind::Program { args, .. } = bound.kind else {
            panic!("npm configuration must materialize to a program");
        };
        assert_eq!(
            args[11],
            "cd '/srv/shop/apps/store' && exec 'pnpm' 'run' 'dev' '--' '--host' '0.0.0.0; echo injected'"
        );
        assert!(bound.parameters.is_empty());
    }

    #[test]
    fn ssh_target_reuses_key_and_config_without_silent_password_fallback() {
        let root = Path::new("/projects/shop");
        let config = RunConfig {
            kind: RunConfigKind::Program {
                program: "npm".into(),
                args: vec!["install".into()],
            },
            ..Default::default()
        };
        let mut target = ssh_node_target(SshAuth::KeyPair {
            key_file: "/keys/node identity".into(),
        });
        if let NodeTarget::Ssh { target: ssh, .. } = &mut target {
            ssh.ssh_config_file = Some("/configs/team ssh".into());
        }
        let bound = bind_node_package_launch(config.clone(), &target, root).unwrap();
        let RunConfigKind::Program { args, .. } = bound.kind else {
            panic!("SSH target must remain a program");
        };
        assert!(args.windows(2).any(|a| a == ["-F", "/configs/team ssh"]));
        assert!(args.windows(2).any(|a| a == ["-i", "/keys/node identity"]));
        assert!(args.windows(2).any(|a| a == ["-o", "IdentitiesOnly=yes"]));

        for (host, port, remote_path) in [
            ("", 2222, "/srv/shop"),
            ("-bad", 2222, "/srv/shop"),
            ("build.example.test", 0, "/srv/shop"),
            ("build.example.test", 2222, ""),
            ("build.example.test", 2222, "relative/shop"),
            ("build.example.test", 2222, "/srv/../escape"),
        ] {
            let mut invalid = ssh_node_target(SshAuth::Agent);
            if let NodeTarget::Ssh {
                target: ssh,
                project_path,
            } = &mut invalid
            {
                ssh.host = host.into();
                ssh.port = port;
                *project_path = remote_path.into();
            }
            assert!(bind_node_package_launch(config.clone(), &invalid, root).is_err());
        }
        for auth in [
            SshAuth::Password,
            SshAuth::KeyPair {
                key_file: PathBuf::new(),
            },
        ] {
            assert!(
                bind_node_package_launch(config.clone(), &ssh_node_target(auth), root).is_err()
            );
        }
        assert!(bind_node_package_launch(
            RunConfig {
                working_dir: Some("/outside".into()),
                ..config.clone()
            },
            &target,
            root
        )
        .is_err());
        assert!(bind_node_package_launch(
            RunConfig {
                kind: RunConfigKind::Program {
                    program: "/usr/bin/npm".into(),
                    args: Vec::new(),
                },
                ..config
            },
            &target,
            root
        )
        .is_err());
    }

    #[test]
    fn safe_mode_refuses_ssh_package_manager_launches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = app(root, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        let mut settings = app.node_settings();
        settings.target = ssh_node_target(SshAuth::Agent);
        app.save_node_settings(settings);
        app.safe_mode = true;
        app.run_package_manager(root, PackageManager::Npm.install_args());
        app.run_package_manager(root, PackageManager::Npm.run_args("dev"));
        assert!(app.run_panel.sessions.is_empty());
        assert!(app
            .status
            .as_ref()
            .is_some_and(|(message, _)| message.contains("Safe mode")));
    }

    #[test]
    fn safe_mode_refuses_compose_package_manager_launches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = app(root, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        let mut settings = app.node_settings();
        settings.target = NodeTarget::Compose {
            service: "web".into(),
            compose_files: vec!["compose.yml".into()],
            project_path: "/workspace".into(),
            mode: ComposeMode::Exec,
        };
        app.save_node_settings(settings);
        app.safe_mode = true;
        app.run_package_manager(root, PackageManager::Npm.install_args());
        app.run_package_manager(root, PackageManager::Npm.run_args("dev"));
        assert!(app.run_panel.sessions.is_empty());
        assert!(app
            .status
            .as_ref()
            .is_some_and(|(message, _)| message.contains("Safe mode")));
    }

    /// Disposable Docker Compose project for the remote Node acceptance:
    /// removed (containers, volumes, built image) when dropped.
    struct ComposeProject {
        dir: tempfile::TempDir,
    }

    impl Drop for ComposeProject {
        fn drop(&mut self) {
            let _ = std::process::Command::new("docker")
                .args(["compose", "down", "-v", "--rmi", "local", "-t", "1"])
                .current_dir(self.dir.path())
                .output();
        }
    }

    fn run_bound(config: RunConfig) -> String {
        let RunConfigKind::Program { program, args } = config.kind else {
            panic!("bound package manager must be a program");
        };
        let mut command = std::process::Command::new(&program);
        command.args(&args).stdin(std::process::Stdio::null());
        if let Some(cwd) = &config.working_dir {
            command.current_dir(cwd);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "{} {args:?}\n{stdout}\n{}",
            program.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        stdout
    }

    fn npm_script(target: &NodeTarget, root: &Path, cwd: &Path, manager: &str) -> RunConfig {
        use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
        let mut spec = ConfigurationSpec::new(ConfigurationType::Npm);
        spec.target = "hello".into();
        spec.executable = manager.into();
        let config = RunConfig {
            type_options: Some(spec.clone()),
            working_dir: Some(cwd.to_path_buf()),
            parameters: "-- 'two words' --flag".into(),
            ..Default::default()
        };
        bind_node_package_launch(spec.materialize(&config).unwrap(), target, root).unwrap()
    }

    /// Real Docker Compose (exec and run) and SSH Node targets run a
    /// `package.json` script with mapped working directory and arguments.
    /// Containers live under `RUSTPHP_TOOLS_DIR` (default
    /// ~/.local/share/rustphp-tools) and are removed afterwards.
    #[test]
    #[ignore = "requires RUSTPHP_NODE_REMOTE_ACCEPTANCE=1, Docker with Compose v2, node:22-alpine, network for apk, ssh/ssh-keygen/ssh-keyscan"]
    fn real_compose_and_ssh_node_targets_run_package_json_scripts() {
        use std::process::Command;
        assert_eq!(
            std::env::var("RUSTPHP_NODE_REMOTE_ACCEPTANCE").as_deref(),
            Ok("1")
        );
        let tools = std::env::var_os("RUSTPHP_TOOLS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap()).join(".local/share/rustphp-tools")
            })
            .join("node-remote-acceptance");
        std::fs::create_dir_all(&tools).unwrap();
        let compose = ComposeProject {
            dir: tempfile::Builder::new()
                .prefix("rustphp-node-")
                .tempdir_in(&tools)
                .unwrap(),
        };
        let work = compose.dir.path();
        let root = work.join("app");
        let package = root.join("packages/site");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"site","private":true,"scripts":{"hello":"node -e \"console.log('RUSTPHP_NODE_REMOTE_OK', process.cwd(), JSON.stringify(process.argv.slice(1)))\""}}"#,
        )
        .unwrap();
        let keys = work.join("keys");
        std::fs::create_dir_all(keys.join("authorized")).unwrap();
        let key = keys.join("id_ed25519");
        assert!(Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .unwrap()
            .success());
        std::fs::copy(key.with_extension("pub"), keys.join("authorized/node")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::write(
            work.join("Dockerfile"),
            "FROM node:22-alpine\nRUN apk add --no-cache openssh-server && ssh-keygen -A && echo 'node:*' | chpasswd -e && ln -sf /usr/local/bin/node /usr/bin/node && ln -sf /usr/local/bin/npm /usr/bin/npm && sed -i 's#^AuthorizedKeysFile.*#AuthorizedKeysFile /etc/ssh/authorized/%u#' /etc/ssh/sshd_config && echo 'PasswordAuthentication no' >> /etc/ssh/sshd_config\nCMD [\"/usr/sbin/sshd\", \"-D\", \"-e\"]\n",
        )
        .unwrap();
        std::fs::write(
            work.join("compose.yml"),
            format!(
                "services:\n  node:\n    image: node:22-alpine\n    command: [\"sleep\", \"600\"]\n    init: true\n    volumes: [\"./app:/srv/app\"]\n  sshd:\n    build: .\n    ports: [\"127.0.0.1:{port}:22\"]\n    volumes: [\"./app:/srv/app\", \"./keys/authorized:/etc/ssh/authorized:ro\"]\n"
            ),
        )
        .unwrap();
        let up = Command::new("docker")
            .args(["compose", "up", "-d", "--build"])
            .current_dir(work)
            .output()
            .unwrap();
        assert!(
            up.status.success(),
            "{}",
            String::from_utf8_lossy(&up.stderr)
        );
        let expected_args = r#"["two words","--flag"]"#;

        // Docker Compose: exec in the running service, then a new container.
        for mode in [ComposeMode::Exec, ComposeMode::Run] {
            let target = NodeTarget::Compose {
                service: "node".into(),
                compose_files: vec![PathBuf::from("../compose.yml")],
                project_path: "/srv/app".into(),
                mode,
            };
            let stdout = run_bound(npm_script(&target, &root, &package, "npm"));
            let line = stdout
                .lines()
                .find(|line| line.starts_with("RUSTPHP_NODE_REMOTE_OK"))
                .unwrap_or_else(|| panic!("{mode:?}: {stdout}"));
            assert_eq!(
                line,
                format!("RUSTPHP_NODE_REMOTE_OK /srv/app/packages/site {expected_args}"),
                "{mode:?}"
            );
        }

        // SSH: key file, pinned host key (config file), mapped project path.
        let known_hosts = keys.join("known_hosts");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let scan = Command::new("ssh-keyscan")
                .args(["-p", &port.to_string(), "-t", "ed25519", "127.0.0.1"])
                .output()
                .unwrap();
            if !scan.stdout.is_empty() {
                std::fs::write(&known_hosts, &scan.stdout).unwrap();
                break;
            }
            assert!(std::time::Instant::now() < deadline, "sshd did not start");
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let config = keys.join("ssh_config");
        std::fs::write(
            &config,
            format!(
                "Host *\n  UserKnownHostsFile {}\n  IdentitiesOnly yes\n",
                known_hosts.display()
            ),
        )
        .unwrap();
        let target = NodeTarget::Ssh {
            target: SshTarget {
                host: "127.0.0.1".into(),
                port,
                user: "node".into(),
                auth: SshAuth::KeyPair { key_file: key },
                ssh_config_file: Some(config),
                ..Default::default()
            },
            project_path: "/srv/app".into(),
        };
        let stdout = run_bound(npm_script(&target, &root, &package, "npm"));
        assert!(
            stdout.lines().any(|line| line
                == format!("RUSTPHP_NODE_REMOTE_OK /srv/app/packages/site {expected_args}")),
            "{stdout}"
        );
    }

    #[test]
    fn unreadable_node_settings_never_fall_back_to_a_local_package_manager() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".rustphp")).unwrap();
        // A misspelled authentication kind must not silently mean "Local".
        std::fs::write(
            root.join(".rustphp/node.json"),
            r#"{"target":{"type":"ssh","target":{"host":"h","auth":{"KeyPair":{"key_file":"/k"}}},"project_path":"/srv"}}"#,
        )
        .unwrap();
        let mut app = app(root, "package.json", "{\"scripts\":{\"a\":\"b\"}}");
        let target = app.node_settings().target;
        assert!(matches!(target, NodeTarget::Invalid { .. }), "{target:?}");
        let config = RunConfig {
            kind: RunConfigKind::Program {
                program: "npm".into(),
                args: vec!["install".into()],
            },
            ..Default::default()
        };
        let error = bind_node_package_launch(config, &target, root).unwrap_err();
        assert!(error.contains("node.json"), "{error}");
    }

    #[test]
    fn safe_mode_refuses_docker_package_manager_launches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = app(root, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        let mut settings = app.node_settings();
        settings.target = NodeTarget::Docker {
            image: "node:22".into(),
        };
        app.save_node_settings(settings);
        app.safe_mode = true;
        app.run_package_manager(root, PackageManager::Npm.install_args());
        assert!(app.run_panel.sessions.is_empty());
        assert!(app
            .status
            .as_ref()
            .is_some_and(|(message, _)| message.contains("Safe mode")));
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

    /// Types `typed` into the empty version of `package` in the open
    /// `package.json`, asks for completion, waits for the background registry
    /// fetch and returns the proposals.
    fn registry_completion(app: &mut IdeApp, package: &str, typed: &str) -> Vec<String> {
        let i = app.active.unwrap();
        let text = app.tabs[i].state.doc.text();
        let key = format!("\"{package}\": \"");
        caret(app, text.find(&key).unwrap() + key.len());
        app.tabs[i]
            .state
            .insert_text(typed, &crate::editor::EditOptions::default());
        app.completion.visible = false;
        assert!(app.open_frontend_completion(true));
        assert!(app
            .frontend
            .versions_job
            .as_ref()
            .is_some_and(|(p, _)| p == package));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while app.frontend.versions_job.is_some() {
            assert!(std::time::Instant::now() < deadline, "fetch timed out");
            std::thread::sleep(std::time::Duration::from_millis(20));
            app.poll_frontend();
        }
        if let Some(Err(error)) = app.frontend.versions.get(package) {
            panic!("{package}: {error}");
        }
        assert!(app.completion.visible, "{package}: no popup");
        labels(app)
    }

    /// Accepts proposal `label` and returns the document text.
    fn accept_version(app: &mut IdeApp, label: &str) -> String {
        app.completion.selected = labels(app).iter().position(|l| l == label).unwrap();
        app.accept_completion(false);
        app.tabs[app.active.unwrap()].state.doc.text()
    }

    /// The whole path offline: a project-configured registry (a local HTTP
    /// server with a path prefix) serves a scoped package's document to the
    /// background fetch, and the proposals reopen and insert.
    #[test]
    fn package_json_version_completion_from_a_configured_registry() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let registry = format!("http://{}/repo/", listener.local_addr().unwrap());
        let (tx, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            while reader.read_line(&mut String::new()).unwrap() > 2 {}
            tx.send(line).unwrap();
            let body = r#"{"dist-tags":{"latest":"2.1.0"},"versions":{"1.9.0":{},"2.0.0":{},"2.1.0":{},"3.0.0-rc.10":{},"3.0.0-rc.2":{}}}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let package = "{\n  \"dependencies\": {\n    \"@acme/ui\": \"\"\n  }\n}\n";
        let mut app = app(dir.path(), "package.json", package);
        let mut settings = app.node_settings();
        settings.registry = registry;
        app.save_node_settings(settings);
        let proposals = registry_completion(&mut app, "@acme/ui", "^2");
        assert!(requests
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .starts_with("GET /repo/@acme%2fui "));
        assert_eq!(proposals, ["^2.1.0", "~2.1.0", "2.1.0", "2.0.0"]);
        let text = accept_version(&mut app, "~2.1.0");
        assert!(text.contains("\"@acme/ui\": \"~2.1.0\""), "{text}");
    }

    /// Real registry.npmjs.org through the IDE: typing in `package.json`
    /// dependencies fetches in the background and offers the versions.
    #[test]
    #[ignore = "requires RUSTPHP_NPM_REGISTRY_ACCEPTANCE=1 and network access to registry.npmjs.org"]
    fn real_npm_registry_version_completion_in_package_json() {
        assert_eq!(
            std::env::var("RUSTPHP_NPM_REGISTRY_ACCEPTANCE").as_deref(),
            Ok("1")
        );
        let dir = tempfile::tempdir().unwrap();
        let package = "{\n  \"name\": \"demo\",\n  \"dependencies\": {\n    \"left-pad\": \"\",\n    \"@vue/reactivity\": \"\",\n    \"rustphp-acceptance-no-such-package-7f3c9a\": \"\"\n  }\n}\n";
        let mut app = app(dir.path(), "package.json", package);
        assert!(app.node_settings().registry.is_empty());

        let proposals = registry_completion(&mut app, "left-pad", "^1");
        assert_eq!(&proposals[..3], ["^1.3.0", "~1.3.0", "1.3.0"]);
        assert!(proposals.iter().any(|p| p == "1.0.0"));
        let text = accept_version(&mut app, "^1.3.0");
        assert!(text.contains("\"left-pad\": \"^1.3.0\""), "{text}");

        let proposals = registry_completion(&mut app, "@vue/reactivity", "");
        let latest = proposals[0].trim_start_matches('^').to_string();
        assert!(latest.starts_with("3."), "{proposals:?}");
        assert_eq!(proposals[1], format!("~{latest}"));
        // The plain versions follow newest first (pre-releases included).
        let plain: Vec<&String> = proposals[2..]
            .iter()
            .take_while(|p| p.as_str() != "latest")
            .collect();
        assert!(plain.len() >= 30, "{plain:?}");
        for pair in plain.windows(2) {
            assert_eq!(
                npm::compare_versions(pair[0], pair[1]),
                std::cmp::Ordering::Greater,
                "{pair:?}"
            );
        }
        let text = accept_version(&mut app, &format!("^{latest}"));
        assert!(
            text.contains(&format!("\"@vue/reactivity\": \"^{latest}\"")),
            "{text}"
        );

        // 404: no versions, only the generic proposals.
        let proposals =
            registry_completion(&mut app, "rustphp-acceptance-no-such-package-7f3c9a", "");
        assert_eq!(proposals, ["latest", "*"]);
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

    #[test]
    fn javascript_alias_import_navigates_to_a_unique_vite_project_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let target = root.join("resources/js/components/Nav.vue");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "<template><nav /></template>").unwrap();
        let target = target.canonicalize_plain().unwrap();
        std::fs::write(
            root.join("vite.config.js"),
            "export default { resolve: { alias: { '@': '/resources/js' } } };",
        )
        .unwrap();
        let source = "import Nav from '@/components/Nav.vue';\n";
        let path = root.join("resources/js/app.js");
        let mut app = app(root, "resources/js/app.js", source);
        assert!(
            app.frontend_navigation(TextSize::new((source.find("Nav.vue").unwrap() + 2) as u32))
        );
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(target.as_path())
        );

        let vue = "<script setup lang='ts'>import Nav from '@/components/Nav.vue';</script>";
        let vue_path = root.join("resources/js/App.vue");
        std::fs::write(&vue_path, vue).unwrap();
        app.open_file(&vue_path);
        assert!(app.frontend_navigation(TextSize::new((vue.find("Nav.vue").unwrap() + 2) as u32)));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(target.as_path())
        );

        app.open_file(&path);
        std::fs::write(
            root.join("resources/js/components/Nav.tsx"),
            "export default 1;",
        )
        .unwrap();
        let extensionless = "import Nav from '@/components/Nav';\n";
        app.tabs[app.active.unwrap()].state.apply_text_edits(
            vec![(
                TextRange::new(0.into(), TextSize::new(source.len() as u32)),
                extensionless.into(),
            )],
            "Ambiguous alias fixture",
        );
        assert!(!app.frontend_navigation(TextSize::new(
            (extensionless.find("Nav';").unwrap() + 2) as u32
        )));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(path.as_path())
        );
    }

    #[test]
    fn javascript_alias_imports_follow_tsconfig_paths_and_report_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let target = root.join("resources/js/components/Foo.vue");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "<template><p /></template>").unwrap();
        let target = target.canonicalize_plain().unwrap();
        std::fs::write(
            root.join("vite.config.js"),
            "import laravel from 'laravel-vite-plugin';\nexport default { plugins: [laravel({ input: ['resources/js/app.js'] })], resolve: { alias: { '@components': path.resolve(__dirname, 'resources/js/components') } } };",
        )
        .unwrap();
        std::fs::write(
            root.join("jsconfig.json"),
            "{\n  // aliases\n  \"compilerOptions\": { \"paths\": { \"@/*\": [\"resources/js/*\"], } },\n}",
        )
        .unwrap();
        let source = "import Foo from '@/components/Foo.vue';\nimport Bar from '@components/Bar.vue';\nimport Foo2 from '@components/Foo.vue';\n";
        let mut app = app(root, "resources/js/app.js", source);
        app.poll_frontend();
        let i = app.active.unwrap();
        let unresolved: Vec<_> = app.tabs[i]
            .state
            .diagnostics()
            .into_iter()
            .filter(|d| d.code == "JSUnresolvedImport")
            .collect();
        assert_eq!(unresolved.len(), 1, "{unresolved:?}");
        let bar = source.find("@components/Bar").unwrap();
        assert_eq!(usize::from(unresolved[0].range.start()), bar);
        assert!(unresolved[0].message.contains("resources/js/components"));
        // Creating the file clears the problem on the next periodic check.
        std::fs::write(root.join("resources/js/components/Bar.vue"), "").unwrap();
        app.frontend.js_inspected = None;
        app.poll_frontend();
        assert!(!app.tabs[i]
            .state
            .diagnostics()
            .iter()
            .any(|d| d.code == "JSUnresolvedImport"));

        for needle in ["@/components/Foo", "@components/Foo"] {
            app.open_file(&root.join("resources/js/app.js"));
            assert!(
                app.frontend_navigation(TextSize::new((source.find(needle).unwrap() + 2) as u32))
            );
            assert_eq!(
                app.tabs[app.active.unwrap()].state.path.as_deref(),
                Some(target.as_path()),
                "{needle}"
            );
        }
    }

    #[test]
    fn inertia_page_navigation_and_alpine_shorthands_work_in_php_and_blade() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in [
            "resources/js/Pages/Users/Index.vue",
            "resources/js/Pages/Dashboard.tsx",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "export default {};").unwrap();
        }
        let controller = "app/Http/Controllers/HomeController.php";
        let php = "<?php\nreturn Inertia::render('Users/In');\nreturn inertia('Dashboard');\nRoute::inertia('/users', 'Users/Index');\n";
        let mut app = app(root, controller, php);
        caret(&mut app, php.find("Users/In").unwrap() + "Users/In".len());
        assert!(app.open_frontend_completion(true));
        assert_eq!(labels(&app), ["Users/Index"]);
        for (name, target) in [
            ("Dashboard", "resources/js/Pages/Dashboard.tsx"),
            ("Users/Index", "resources/js/Pages/Users/Index.vue"),
        ] {
            app.open_file(&root.join(controller));
            let offset = php.rfind(name).unwrap() + 2;
            assert!(app.frontend_navigation(TextSize::new(offset as u32)));
            assert_eq!(
                app.tabs[app.active.unwrap()].state.path.as_deref(),
                Some(root.join(target).as_path())
            );
        }

        for (file, markup) in [
            (
                "resources/views/home.blade.php",
                "<div x-data='{ open: true }' x-sh @cli :cla></div>",
            ),
            (
                "home.php",
                "<?php $open = true; ?><div x-data='{ open: true }' x-sh @cli :cla></div>",
            ),
        ] {
            let mut app = self::app(root, file, markup);
            for (prefix, expected) in [("x-sh", "x-show"), ("@cli", "@click"), (":cla", ":class")] {
                caret(&mut app, markup.rfind(prefix).unwrap() + prefix.len());
                assert!(app.open_frontend_completion(true), "{file}: {prefix}");
                let item = app
                    .completion
                    .items
                    .iter()
                    .find(|item| item.label.as_str() == expected)
                    .unwrap_or_else(|| panic!("{file}: {prefix}: {:?}", labels(&app)));
                assert_eq!(item.insert, format!("{expected}=\"\""));
                assert_eq!(item.caret_offset, Some(expected.len() + 2));
            }
        }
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
