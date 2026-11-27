//! Settings › PHP › CLI Interpreters and Settings › PHP › Language Level
//! (the reference IDE's PHP page): the named interpreter list (shared and project),
//! local discovery, adding local and remote (Docker, Docker Compose, WSL, SSH,
//! Vagrant) interpreters, probe results with "Open php.ini" and
//! "Show phpinfo", and the project language level with composer.json sync.
//! Changes are written at once, like the Python interpreter page.

#[path = "php_blade_settings_ui.rs"]
mod blade_settings;

use super::*;
use crate::a11y::AccessibleCombo;
use crate::i18n::tr_static;
use rustphp_project::php::composer_autoload::ComposerAutoload;
use rustphp_project::php::probe::{
    parse_phpinfo, phpinfo_text, probe_in_background, PhpInfo, PhpInfoSection,
};
use rustphp_project::php::project_settings::{CORE_EXTENSIONS, KNOWN_EXTENSIONS};
use rustphp_project::php::{
    discover_local, ComposeMode, ComposeTarget, DockerTarget, IniDirective, InterpreterScope,
    InterpreterState, PathMapping, PhpInterpreter, PhpInterpreters, PhpLanguageLevel,
    PhpProjectSettings, PhpTarget, SshAuth, SshTarget, VagrantTarget, WslTarget,
};
use std::collections::BTreeMap;

/// A form row: label and hint.
type FormField = Option<(&'static str, &'static str)>;

/// The "Add interpreter" form.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum AddKind {
    #[default]
    Local,
    Docker,
    Compose,
    Wsl,
    Ssh,
    Vagrant,
    ContainerExec,
}

impl AddKind {
    const ALL: [AddKind; 7] = [
        AddKind::Local,
        AddKind::Docker,
        AddKind::Compose,
        AddKind::Wsl,
        AddKind::Ssh,
        AddKind::Vagrant,
        AddKind::ContainerExec,
    ];
    fn label(self) -> &'static str {
        match self {
            AddKind::Local => "Local path",
            AddKind::Docker => "Docker image",
            AddKind::Compose => "Docker Compose service",
            AddKind::Wsl => "WSL",
            AddKind::Ssh => "SSH",
            AddKind::Vagrant => "Vagrant",
            AddKind::ContainerExec => "Running container",
        }
    }
}

#[derive(Default)]
struct AddForm {
    kind: AddKind,
    name: String,
    php: String,
    /// Image, service, distribution, host or Vagrantfile directory.
    target: String,
    /// Compose files (one per line) / Docker network / SSH or WSL user.
    extra: String,
    /// Docker run options / Compose env files / SSH port / Vagrant machine.
    options: String,
    /// Docker bind mounts (one `host:container[:ro]` entry per line).
    volumes: String,
    compose_run: bool,
    project_scope: bool,
    workspace_root: String,
}

impl AddForm {
    fn build(&self, root: &Path) -> Result<PhpInterpreter, String> {
        let lines = |text: &str| -> Vec<PathBuf> {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|l| root.join(l))
                .collect()
        };
        let some = |text: &str| (!text.trim().is_empty()).then(|| text.trim().to_string());
        let php = if self.php.trim().is_empty() {
            "php".to_string()
        } else {
            self.php.trim().to_string()
        };
        let target = match self.kind {
            AddKind::Local => PhpTarget::Local,
            AddKind::Docker => PhpTarget::Docker(DockerTarget {
                image: self.target.trim().into(),
                network: some(&self.extra),
                run_options: self.options.trim().into(),
                volumes: self
                    .volumes
                    .lines()
                    .map(str::trim)
                    .filter(|volume| !volume.is_empty())
                    .map(str::to_string)
                    .collect(),
                ..Default::default()
            }),
            AddKind::Compose => PhpTarget::Compose(ComposeTarget {
                service: self.target.trim().into(),
                compose_files: lines(&self.extra),
                env_files: lines(&self.options),
                mode: if self.compose_run {
                    ComposeMode::Run
                } else {
                    ComposeMode::Exec
                },
                ..Default::default()
            }),
            AddKind::Wsl => PhpTarget::Wsl(WslTarget {
                distribution: self.target.trim().into(),
                user: some(&self.extra),
            }),
            AddKind::Ssh => PhpTarget::Ssh(SshTarget {
                host: self.target.trim().into(),
                user: self.extra.trim().into(),
                port: if self.options.trim().is_empty() {
                    22
                } else {
                    self.options
                        .trim()
                        .parse()
                        .map_err(|_| "Enter a port number".to_string())?
                },
                ..Default::default()
            }),
            AddKind::ContainerExec => {
                PhpTarget::ContainerExec(rustphp_project::php::ContainerExecTarget {
                    container_id: self.target.trim().into(),
                    context: if self.extra.trim().is_empty() {
                        "default".into()
                    } else {
                        self.extra.trim().into()
                    },
                    daemon_host: self.options.trim().into(),
                    docker: None,
                    user: None,
                    workspace_root: self.workspace_root.trim().into(),
                    workspace_local: root.to_path_buf(),
                    control_php: php.clone(),
                    devcontainer_environment: None,
                })
            }
            AddKind::Vagrant => PhpTarget::Vagrant(VagrantTarget {
                vagrantfile_dir: if self.target.trim().is_empty() {
                    root.to_path_buf()
                } else {
                    root.join(self.target.trim())
                },
                machine: some(&self.options),
                provider: None,
            }),
        };
        let name = if self.name.trim().is_empty() {
            match &target {
                PhpTarget::Local => format!("PHP ({php})"),
                other => other.describe(),
            }
        } else {
            self.name.trim().to_string()
        };
        let mut interpreter = PhpInterpreter::remote(name, target, php);
        if self.project_scope {
            interpreter.scope = InterpreterScope::Project;
        }
        interpreter.validate()?;
        Ok(interpreter)
    }
}

struct PhpWebValidation {
    root: PathBuf,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rx: crossbeam_channel::Receiver<Result<Vec<rustphp_debug::php::zeroconf::Finding>, String>>,
}

impl Drop for PhpWebValidation {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Page state that is not stored in `Settings`.
#[derive(Default)]
pub(super) struct PhpSettingsPage {
    blade: blade_settings::State,
    pub(super) twig: super::php_twig_settings_ui::State,
    /// Project the lists were loaded for (`None`: no project open).
    loaded: Option<Option<PathBuf>>,
    pub(super) interpreters: PhpInterpreters,
    pub(super) project: PhpProjectSettings,
    selected: Option<usize>,
    states: BTreeMap<String, InterpreterState>,
    probe_identities: BTreeMap<String, PhpInterpreter>,
    probing: Option<(String, crossbeam_channel::Receiver<InterpreterState>)>,
    phpinfo: Option<(String, Result<Vec<PhpInfoSection>, String>)>,
    phpinfo_rx: Option<(String, crossbeam_channel::Receiver<Result<String, String>>)>,
    add: Option<AddForm>,
    new_option: (String, String),
    new_volume: String,
    new_mapping: (String, String),
    new_include: String,
    new_stub_dir: String,
    tab: PhpTab,
    message: Option<String>,
    /// Explicitly chosen target; validation never guesses a remote interpreter.
    validation_target: String,
    validation_root: String,
    validation_url: String,
    validation: Option<PhpWebValidation>,
    findings: Vec<rustphp_debug::php::zeroconf::Finding>,
}

impl PhpSettingsPage {
    pub(super) fn ensure_loaded(&mut self, root: Option<&Path>) {
        let key = root.map(Path::to_path_buf);
        if self.loaded.as_ref() == Some(&key) {
            return;
        }
        *self = Self {
            interpreters: PhpInterpreters::load(root),
            project: root.map(PhpProjectSettings::load).unwrap_or_default(),
            loaded: Some(key),
            ..Self::default()
        };
    }
    pub(super) fn selected_probe(&self, root: Option<&Path>) -> Option<(&str, &PhpInfo)> {
        if self.loaded.as_ref()?.as_deref() != root {
            return None;
        }
        let name = self.project.interpreter.as_deref()?;
        self.interpreters.find(name)?;
        match self.states.get(name)? {
            InterpreterState::Valid(info) => Some((name, info.as_ref())),
            InterpreterState::Invalid(_) => None,
        }
    }

    pub(super) fn probe_for(&self, root: &Path, interpreter: &PhpInterpreter) -> Option<&PhpInfo> {
        if self.loaded.as_ref()?.as_deref() != Some(root)
            || self.interpreters.find(&interpreter.name)? != interpreter
            || self.probe_identities.get(&interpreter.name)? != interpreter
        {
            return None;
        }
        match self.states.get(&interpreter.name)? {
            InterpreterState::Valid(info) => Some(info),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn cache_probe_for_test(&mut self, root: &Path, name: &str, info: PhpInfo) {
        self.loaded = Some(Some(root.to_path_buf()));
        self.project.interpreter = Some(name.to_string());
        if self.interpreters.find(name).is_none() {
            self.interpreters
                .interpreters
                .push(PhpInterpreter::local(name, "/unused/php"));
        }
        self.probe_identities.insert(
            name.to_string(),
            self.interpreters.find(name).unwrap().clone(),
        );
        self.states
            .insert(name.to_string(), InterpreterState::Valid(Box::new(info)));
    }

    fn save_interpreters(&mut self, root: Option<&Path>) {
        self.message = self
            .interpreters
            .save(root)
            .err()
            .map(|e| format!("Cannot save PHP interpreters: {e}"));
    }
    fn save_project(&mut self, root: &Path) {
        self.message = self
            .project
            .save(root)
            .err()
            .map(|e| format!("Cannot save .rustphp/php.xml: {e}"));
    }
    fn poll(&mut self) {
        if let Some((name, rx)) = &self.probing {
            if let Ok(state) = rx.try_recv() {
                self.states.insert(name.clone(), state);
                self.probing = None;
            }
        }
        if let Some((name, rx)) = &self.phpinfo_rx {
            if let Ok(result) = rx.try_recv() {
                self.phpinfo = Some((name.clone(), result.map(|text| parse_phpinfo(&text))));
                self.phpinfo_rx = None;
            }
        }
    }
}

impl IdeApp {
    fn php_page_root(&self) -> Option<PathBuf> {
        self.project.as_ref().map(|p| p.root.clone())
    }

    pub(super) fn page_php_interpreters(&mut self, ui: &mut egui::Ui) {
        let root = self.php_page_root();
        let safe_mode = self.project_safe_mode();
        let dim = self.theme.text_dim;
        let error = self.theme.error;
        let page = &mut self.settings_ui.php;
        page.ensure_loaded(root.as_deref());
        page.poll();
        if page.probing.is_some() || page.phpinfo_rx.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        let probe_root = root
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        ui.heading(tr_static("CLI Interpreters"));
        ui.label(
            egui::RichText::new(tr_static(
                "Named PHP interpreters for running, testing and quality tools. Shared interpreters are visible in all projects; project interpreters are stored in .rustphp/php-interpreters.json.",
            ))
            .color(dim),
        );
        ui.add_space(6.0);
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.button(tr_static("Add…")).clicked() {
                page.add = Some(AddForm::default());
            }
            if ui
                .button(tr_static("Detect local interpreters"))
                .on_hover_text(tr_static(
                    "Looks in PATH, /usr/bin, /usr/local/bin, Homebrew, phpenv, phpbrew, asdf, mise, Herd, MAMP, XAMPP, WAMP, Laragon, Scoop and Chocolatey. Nothing is run.",
                ))
                .clicked()
            {
                let added = page.interpreters.add_discovered(&discover_local());
                page.message = Some(format!("{added} interpreter(s) added"));
                changed |= added > 0;
            }
            let selected = page.selected.filter(|i| *i < page.interpreters.interpreters.len());
            if ui
                .add_enabled(selected.is_some(), egui::Button::new(tr_static("Remove")))
                .clicked()
            {
                if let Some(index) = selected {
                    let removed = page.interpreters.interpreters.remove(index);
                    page.states.remove(&removed.name);
                    if page.project.interpreter.as_deref() == Some(removed.name.as_str()) {
                        page.project.interpreter = None;
                        if let Some(root) = &root {
                            page.save_project(root);
                        }
                    }
                    page.selected = None;
                    changed = true;
                }
            }
        });
        if let Some(form) = &mut page.add {
            let mut close = false;
            let mut submit = false;
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    let label = ui.label(tr_static("Type:"));
                    egui::ComboBox::from_id_salt("php_add_kind")
                        .selected_text(tr_static(form.kind.label()))
                        .show_ui(ui, |ui| {
                            for kind in AddKind::ALL {
                                ui.selectable_value(&mut form.kind, kind, tr_static(kind.label()));
                            }
                        })
                        .response
                        .combo_labelled(&label);
                });
                let field = |ui: &mut egui::Ui, label: &'static str, value: &mut String, hint: &str| {
                    ui.horizontal(|ui| {
                        let label = ui.label(tr_static(label));
                        ui.add(egui::TextEdit::singleline(value).hint_text(crate::i18n::tr(hint)).desired_width(320.0))
                            .labelled_by(label.id);
                    });
                };
                field(ui, "Name:", &mut form.name, "derived from the target");
                let (target, extra, options): (FormField, FormField, FormField) = match form.kind {
                    AddKind::Local => (None, None, None),
                    AddKind::Docker => (Some(("Image:", "php:8.3-cli")), Some(("Network:", "default")), Some(("Run options:", "--add-host db:10.0.0.2"))),
                    AddKind::Compose => (Some(("Service:", "app")), Some(("Compose files:", "docker-compose.yml"),), Some(("Env files:", ".env"))),
                    AddKind::Wsl => (Some(("Distribution:", crate::i18n::tr_static("default distribution"))), Some(("User:", crate::i18n::tr_static("default WSL user"))), None),
                    AddKind::Ssh => (Some(("Host:", "example.com")), Some(("User:", "deploy")), Some(("Port:", "22"))),
                    AddKind::Vagrant => (Some(("Vagrantfile directory:", "project root")), None, Some(("Machine:", "default"))),
                    AddKind::ContainerExec => (Some(("Container ID:", "full immutable 64-character ID")),Some(("Docker context:","default")),Some(("Docker daemon endpoint:","unix:///var/run/docker.sock"))),
                };
                field(
                    ui,
                    if form.kind == AddKind::Local { "PHP executable:" } else { "PHP executable on the target:" },
                    &mut form.php,
                    if form.kind == AddKind::Local { "/usr/bin/php" } else { "php" },
                );
                if let Some((label, hint)) = target {
                    field(ui, label, &mut form.target, hint);
                }
                if let Some((label, hint)) = extra {
                    field(ui, label, &mut form.extra, hint);
                }
                if let Some((label, hint)) = options {
                    field(ui, label, &mut form.options, hint);
                }
                if form.kind == AddKind::ContainerExec {field(ui,"Workspace folder in container:",&mut form.workspace_root,"/workspaces/project");}
                if form.kind == AddKind::Docker {
                    ui.horizontal(|ui| {
                        let label = ui.label(tr_static("Volumes:"));
                        ui.add(
                            egui::TextEdit::multiline(&mut form.volumes)
                                .hint_text("/home/me/app:/srv/app:ro\n/home/me/shared:/srv/shared")
                                .desired_rows(2)
                                .desired_width(320.0),
                        )
                        .labelled_by(label.id);
                    });
                    ui.label(egui::RichText::new(tr_static("One absolute local directory and container path per line; named volumes cannot map source files.")).color(dim));
                }
                if form.kind == AddKind::Compose {
                    ui.checkbox(&mut form.compose_run, tr_static("Always start a new container (docker compose run)"));
                }
                if form.kind == AddKind::Ssh {
                    ui.label(egui::RichText::new(tr_static("Uses ssh-agent and ~/.ssh/config; a password is taken from the password safe entry shared with SFTP deployment servers.")).color(dim));
                }
                ui.checkbox(&mut form.project_scope, tr_static("Visible only for this project"));
                ui.horizontal(|ui| {
                    submit = ui.button(tr_static("Add")).clicked();
                    close = ui.button(tr_static("Cancel")).clicked();
                });
            });
            if submit {
                if form.project_scope && root.is_none() {
                    page.message = Some("Open a project to add a project interpreter".into());
                } else {
                    match form.build(&probe_root) {
                        Ok(mut interpreter) => {
                            interpreter.name = page.interpreters.unique_name(&interpreter.name);
                            page.interpreters.interpreters.push(interpreter);
                            page.selected = Some(page.interpreters.interpreters.len() - 1);
                            page.message = None;
                            changed = true;
                            close = true;
                        }
                        Err(reason) => page.message = Some(reason),
                    }
                }
            }
            if close {
                page.add = None;
            }
        }
        ui.add_space(6.0);
        let project_choice = page.project.interpreter.clone();
        let mut choose: Option<Option<String>> = None;
        egui::Grid::new("php_interpreters")
            .num_columns(4)
            .striped(true)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                for (index, interpreter) in page.interpreters.interpreters.iter().enumerate() {
                    if ui
                        .selectable_label(page.selected == Some(index), &interpreter.name)
                        .clicked()
                    {
                        page.selected = Some(index);
                    }
                    ui.label(egui::RichText::new(interpreter.target.describe()).color(dim));
                    ui.label(
                        egui::RichText::new(match interpreter.scope {
                            InterpreterScope::Shared => tr_static("Shared"),
                            InterpreterScope::Project => tr_static("Project"),
                        })
                        .color(dim),
                    );
                    match page.states.get(&interpreter.name) {
                        Some(InterpreterState::Valid(info)) => {
                            ui.label(format!("PHP {}", info.version))
                        }
                        Some(InterpreterState::Invalid(_)) => ui.label(
                            egui::RichText::new(tr_static("Invalid interpreter")).color(error),
                        ),
                        None => ui.label(""),
                    };
                    ui.end_row();
                }
            });
        if page.interpreters.interpreters.is_empty() {
            ui.label(
                egui::RichText::new(tr_static(
                    "No interpreters. Add one or detect local interpreters.",
                ))
                .color(dim),
            );
        }
        if let Some(root) = &root {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = ui.label(tr_static("Project CLI interpreter:"));
                egui::ComboBox::from_id_salt("php_project_interpreter")
                    .selected_text(
                        project_choice
                            .clone()
                            .unwrap_or_else(|| tr_static("<No interpreter>").to_string()),
                    )
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                project_choice.is_none(),
                                tr_static("<No interpreter>"),
                            )
                            .clicked()
                        {
                            choose = Some(None);
                        }
                        for interpreter in &page.interpreters.interpreters {
                            if ui
                                .selectable_label(
                                    project_choice.as_deref() == Some(interpreter.name.as_str()),
                                    &interpreter.name,
                                )
                                .clicked()
                            {
                                choose = Some(Some(interpreter.name.clone()));
                            }
                        }
                    })
                    .response
                    .combo_labelled(&label);
            });
            if let Some(choice) = choose {
                page.project.interpreter = choice;
                page.save_project(root);
            }
        }
        let mut open_ini: Option<PathBuf> = None;
        if let Some(index) = page
            .selected
            .filter(|i| *i < page.interpreters.interpreters.len())
        {
            ui.add_space(8.0);
            ui.separator();
            let name = page.interpreters.interpreters[index].name.clone();
            ui.strong(&name);
            let probing = page.probing.is_some() || page.phpinfo_rx.is_some();
            // PHP trust rules: an untrusted project never runs its own
            // interpreters (project-local binaries, project-stored or remote
            // targets); shared system interpreters can still be probed.
            let allowed = rustphp_project::php::trust::may_run_interpreter(
                &page.interpreters.interpreters[index],
                &probe_root,
                !safe_mode,
            );
            ui.horizontal(|ui| {
                let can_probe = allowed.is_ok() && !probing;
                let reload = ui
                    .add_enabled(
                        can_probe,
                        egui::Button::new(tr_static("Reload PHP information")),
                    )
                    .on_disabled_hover_text(tr_static(
                        allowed
                            .err()
                            .unwrap_or("Trust the project to run its interpreters"),
                    ));
                if reload.clicked() {
                    let interpreter = page.interpreters.interpreters[index].clone();
                    page.probe_identities
                        .insert(name.clone(), interpreter.clone());
                    page.probing = Some((
                        name.clone(),
                        probe_in_background(interpreter, probe_root.clone()),
                    ));
                }
                if ui
                    .add_enabled(can_probe, egui::Button::new(tr_static("Show phpinfo")))
                    .clicked()
                {
                    let interpreter = page.interpreters.interpreters[index].clone();
                    let (tx, rx) = crossbeam_channel::bounded(1);
                    let dir = probe_root.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(phpinfo_text(&interpreter, &dir));
                    });
                    page.phpinfo_rx = Some((name.clone(), rx));
                }
                if probing {
                    ui.spinner();
                }
            });
            let interpreter = &mut page.interpreters.interpreters[index];
            let mut wsl_changed = false;
            let mut docker_changed = false;
            match page.states.get(&name) {
                Some(InterpreterState::Valid(info)) => {
                    egui::Grid::new("php_probe_info")
                        .num_columns(2)
                        .spacing([12.0, 2.0])
                        .show(ui, |ui| {
                            let row = |ui: &mut egui::Ui, key: &'static str, value: String| {
                                ui.label(egui::RichText::new(tr_static(key)).color(dim));
                                ui.label(value);
                                ui.end_row();
                            };
                            row(
                                ui,
                                "PHP version:",
                                format!(
                                    "{} ({}{})",
                                    info.version,
                                    info.sapi,
                                    if info.zts { ", ZTS" } else { "" }
                                ),
                            );
                            row(
                                ui,
                                "Configuration file:",
                                info.ini_loaded
                                    .clone()
                                    .unwrap_or_else(|| tr_static("(none)").into()),
                            );
                            row(
                                ui,
                                "Additional .ini files directory:",
                                info.ini_scan_dir
                                    .clone()
                                    .unwrap_or_else(|| tr_static("(none)").into()),
                            );
                            row(
                                ui,
                                "Additional .ini files:",
                                info.ini_scanned.len().to_string(),
                            );
                            row(ui, "Debugger:", info.debugger_label());
                            if let Some(settings) =
                                info.xdebug.as_ref().and_then(xdebug_settings_label)
                            {
                                row(ui, "Xdebug settings:", settings);
                            }
                            row(
                                ui,
                                "Coverage:",
                                match &info.pcov {
                                    Some(pcov) => format!(
                                        "PCOV {} (enabled: {})",
                                        pcov.version,
                                        pcov.enabled.as_deref().unwrap_or("?")
                                    ),
                                    None if info.xdebug.as_ref().is_some_and(|x| {
                                        x.mode.as_deref().is_some_and(|m| m.contains("coverage"))
                                    }) =>
                                    {
                                        "Xdebug".into()
                                    }
                                    None => tr_static("Not available").into(),
                                },
                            );
                        });
                    // Outside the grid: a grid cell never wraps, and a long
                    // extension list would widen the Settings window past the
                    // screen (and persist that size).
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(tr_static("Extensions:")).color(dim));
                        ui.label(info.extensions.join(", "));
                    });
                    if let Some(ini) = &info.ini_loaded {
                        let local = !interpreter.target.is_remote();
                        if ui
                            .add_enabled(local, egui::Button::new(tr_static("Open php.ini")))
                            .on_disabled_hover_text(tr_static(
                                "The configuration file is on the remote target",
                            ))
                            .clicked()
                        {
                            open_ini = Some(PathBuf::from(ini));
                        }
                    }
                }
                Some(InterpreterState::Invalid(reason)) => {
                    ui.label(
                        egui::RichText::new(format!(
                            "{}: {reason}",
                            tr_static("Invalid interpreter")
                        ))
                        .color(error),
                    );
                }
                None => {
                    ui.label(egui::RichText::new(tr_static("Not probed yet.")).color(dim));
                }
            }
            if let PhpTarget::Wsl(wsl) = &mut interpreter.target {
                ui.horizontal(|ui| {
                    let label = ui.label(tr_static("Distribution:"));
                    let response = ui
                        .add(
                            egui::TextEdit::singleline(&mut wsl.distribution)
                                .hint_text(crate::i18n::tr_static("default distribution"))
                                .desired_width(320.0),
                        )
                        .labelled_by(label.id);
                    if response.lost_focus() {
                        wsl.distribution = wsl.distribution.trim().to_string();
                        wsl_changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    let label = ui.label(tr_static("User:"));
                    let response = ui
                        .add(
                            egui::TextEdit::singleline(wsl.user.get_or_insert_with(String::new))
                                .hint_text(crate::i18n::tr_static("default WSL user"))
                                .desired_width(320.0),
                        )
                        .labelled_by(label.id);
                    if response.lost_focus() {
                        wsl.user = wsl
                            .user
                            .take()
                            .and_then(|user| (!user.trim().is_empty()).then(|| user.trim().into()));
                        wsl_changed = true;
                    } else if wsl.user.as_deref() == Some("") && !response.has_focus() {
                        wsl.user = None;
                    }
                });
                changed |= wsl_changed;
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = ui.label(tr_static("PHP executable:"));
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut interpreter.php).desired_width(320.0))
                    .labelled_by(label.id)
                    .lost_focus();
            });
            ui.horizontal(|ui| {
                let label = ui.label(tr_static("Configuration file (-c):"));
                let mut file = interpreter.config_file.clone().unwrap_or_default();
                if ui
                    .add(egui::TextEdit::singleline(&mut file).desired_width(320.0))
                    .labelled_by(label.id)
                    .lost_focus()
                {
                    interpreter.config_file =
                        (!file.trim().is_empty()).then(|| file.trim().to_string());
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                use rustphp_project::php::model::DebuggerKind as Kind;
                let debugger_label = ui.label(tr_static("Debugger engine:"));
                let before = interpreter.debugger_kind;
                egui::ComboBox::from_id_salt("php_debugger_engine")
                    .selected_text(match before {
                        None => tr_static("Auto (detected debugger)"),
                        Some(Kind::Xdebug2) => "Xdebug 2",
                        Some(Kind::Xdebug3) => "Xdebug 3",
                        Some(Kind::ZendDebugger) => "Zend Debugger",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut interpreter.debugger_kind,
                            None,
                            tr_static("Auto (detected debugger)"),
                        );
                        for (kind, label) in [
                            (Kind::Xdebug2, "Xdebug 2"),
                            (Kind::Xdebug3, "Xdebug 3"),
                            (Kind::ZendDebugger, "Zend Debugger"),
                        ] {
                            ui.selectable_value(
                                &mut interpreter.debugger_kind,
                                Some(kind),
                                tr_static(label),
                            );
                        }
                    })
                    .combo_labelled(&debugger_label);
                changed |= before != interpreter.debugger_kind;
            });
            ui.horizontal(|ui| {
                let label = ui.label(tr_static("Debugger extension:"));
                let mut ext = interpreter.debugger_extension.clone().unwrap_or_default();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut ext)
                            .hint_text("xdebug.so")
                            .desired_width(320.0),
                    )
                    .labelled_by(label.id)
                    .lost_focus()
                {
                    interpreter.debugger_extension =
                        (!ext.trim().is_empty()).then(|| ext.trim().to_string());
                    changed = true;
                }
            });
            ui.label(tr_static("Configuration options (-d):"));
            let mut remove = None;
            for (i, option) in interpreter.options.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.monospace(format!("{}={}", option.name, option.value));
                    if ui.small_button(tr_static("Remove")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                interpreter.options.remove(i);
                changed = true;
            }
            ui.horizontal(|ui| {
                let (name, value) = &mut page.new_option;
                ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("memory_limit")
                        .desired_width(160.0),
                );
                ui.add(
                    egui::TextEdit::singleline(value)
                        .hint_text("-1")
                        .desired_width(160.0),
                );
                if ui.button(tr_static("Add option")).clicked() && !name.trim().is_empty() {
                    interpreter
                        .options
                        .push(IniDirective::new(name.trim(), value.trim()));
                    *name = String::new();
                    *value = String::new();
                    changed = true;
                }
            });
            if let PhpTarget::ContainerExec(container) = &mut interpreter.target {
                container.control_php = interpreter.php.clone();
                ui.monospace(format!(
                    "{} · {}",
                    container.container_id, container.context
                ));
                ui.horizontal(|ui| {
                    ui.label(tr_static("Execution user (blank uses container default):"));
                    let mut user = container.declared_user().unwrap_or_default().to_string();
                    if ui.text_edit_singleline(&mut user).lost_focus() {
                        container.set_declared_user(&user);
                        changed = true;
                    }
                });
            }
            if let PhpTarget::Docker(docker) = &mut interpreter.target {
                ui.label(tr_static("Docker volumes (host → container):"));
                let mut remove = None;
                for (index, volume) in docker.volumes.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(volume);
                        if ui.small_button(tr_static("Remove")).clicked() {
                            remove = Some(index);
                        }
                    });
                }
                if let Some(index) = remove {
                    docker.volumes.remove(index);
                    changed = true;
                    docker_changed = true;
                }
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut page.new_volume)
                            .hint_text("/home/me/app:/srv/app:ro")
                            .desired_width(320.0),
                    );
                    if ui.button(tr_static("Add volume")).clicked() {
                        let volume = page.new_volume.trim();
                        let mut candidate = docker.clone();
                        candidate.volumes.push(volume.to_string());
                        match PhpTarget::Docker(candidate).validate() {
                            Ok(()) => {
                                docker.volumes.push(volume.to_string());
                                page.new_volume.clear();
                                changed = true;
                                docker_changed = true;
                            }
                            Err(reason) => page.message = Some(reason),
                        }
                    }
                });
            }
            if interpreter.target.is_remote() {
                ui.label(tr_static(
                    "Path mappings (local → remote; explicit mappings win for matching roots):",
                ));
                for (index, mapping) in interpreter
                    .target
                    .implicit_mappings(&probe_root)
                    .into_iter()
                    .enumerate()
                {
                    let origin = if index > 0 && matches!(interpreter.target, PhpTarget::Docker(_))
                    {
                        "Docker volume"
                    } else {
                        "automatic"
                    };
                    ui.label(
                        egui::RichText::new(format!(
                            "{} → {} ({})",
                            mapping.local.display(),
                            mapping.remote,
                            tr_static(origin)
                        ))
                        .color(dim),
                    );
                }
                let mut remove = None;
                for (i, mapping) in interpreter.path_mappings.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(format!("{} → {}", mapping.local.display(), mapping.remote));
                        if ui.small_button(tr_static("Remove")).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    interpreter.path_mappings.remove(i);
                    changed = true;
                }
                ui.horizontal(|ui| {
                    let (local, remote) = &mut page.new_mapping;
                    ui.add(
                        egui::TextEdit::singleline(local)
                            .hint_text(crate::i18n::tr_static("local directory"))
                            .desired_width(200.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(remote)
                            .hint_text("/var/www/html")
                            .desired_width(200.0),
                    );
                    if ui.button(tr_static("Add mapping")).clicked()
                        && !local.trim().is_empty()
                        && remote.trim().starts_with('/')
                    {
                        interpreter.path_mappings.push(PathMapping::new(
                            probe_root.join(local.trim()),
                            remote.trim(),
                        ));
                        *local = String::new();
                        *remote = String::new();
                        changed = true;
                    }
                });
                if let PhpTarget::Ssh(ssh) = &mut interpreter.target {
                    let mut password = matches!(ssh.auth, SshAuth::Password);
                    if ui
                        .checkbox(
                            &mut password,
                            tr_static("Password authentication (password safe)"),
                        )
                        .changed()
                    {
                        ssh.auth = if password {
                            SshAuth::Password
                        } else {
                            SshAuth::Agent
                        };
                        changed = true;
                    }
                }
            }
            if let Some((info_name, result)) = &page.phpinfo {
                if *info_name == name {
                    ui.add_space(6.0);
                    ui.strong(tr_static("phpinfo()"));
                    match result {
                        Ok(sections) => {
                            egui::ScrollArea::vertical()
                                .id_salt("phpinfo")
                                .max_height(320.0)
                                .show(ui, |ui| {
                                    for section in sections {
                                        egui::CollapsingHeader::new(&section.title)
                                            .id_salt(("phpinfo", &section.title))
                                            .show(ui, |ui| {
                                                for row in &section.rows {
                                                    ui.monospace(row.join("  │  "));
                                                }
                                            });
                                    }
                                });
                        }
                        Err(reason) => {
                            ui.label(egui::RichText::new(reason).color(error));
                        }
                    }
                }
            }
            if wsl_changed || docker_changed {
                page.states.remove(&name);
                if page
                    .probing
                    .as_ref()
                    .is_some_and(|(pending, _)| pending == &name)
                {
                    page.probing = None;
                }
                if page
                    .phpinfo_rx
                    .as_ref()
                    .is_some_and(|(pending, _)| pending == &name)
                {
                    page.phpinfo_rx = None;
                }
                if page
                    .phpinfo
                    .as_ref()
                    .is_some_and(|(pending, _)| pending == &name)
                {
                    page.phpinfo = None;
                }
            }
        }
        if changed {
            page.save_interpreters(root.as_deref());
        }
        if let Some(message) = &page.message {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(message).color(dim));
        }
        if let Some(ini) = open_ini {
            self.open_file(&ini);
        }
    }

    /// Languages & Frameworks › PHP: language level, CLI interpreter,
    /// include path, PHP runtime and the PSR-4 roots from composer.json.
    pub(super) fn page_php(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        let Some(root) = self.php_page_root() else {
            ui.label(tr_static("Open a project to configure its PHP settings."));
            return;
        };
        let page = &mut self.settings_ui.php;
        page.ensure_loaded(Some(&root));
        ui.heading(tr_static("PHP"));
        ui.label(
            egui::RichText::new(tr_static(
                "Stored in .rustphp/php.xml and shared through version control.",
            ))
            .color(dim),
        );
        ui.add_space(6.0);
        let detected = rustphp_project::php::project_settings::detect_composer_level(&root);
        let mut changed = false;
        let syncing = page.project.synchronize_with_composer && detected.is_some();
        ui.add_enabled_ui(!syncing, |ui| {
            ui.horizontal(|ui| {
                let label = ui.label(tr_static("PHP language level:"));
                let current = page.project.effective_level(&root);
                egui::ComboBox::from_id_salt("php_language_level")
                    .selected_text(current.label())
                    .show_ui(ui, |ui| {
                        for level in PhpLanguageLevel::ALL.iter().rev() {
                            if ui
                                .selectable_label(current == *level, level.label())
                                .clicked()
                            {
                                page.project.language_level = *level;
                                changed = true;
                            }
                        }
                    })
                    .response
                    .combo_labelled(&label);
            });
        });
        let sync = ui.checkbox(
            &mut page.project.synchronize_with_composer,
            tr_static("Synchronize with composer.json"),
        );
        if sync.changed() {
            page.project.synchronize(&root);
            changed = true;
        }
        match detected {
            Some(level) => ui.label(
                egui::RichText::new(format!(
                    "{} {level}",
                    tr_static("composer.json require.php allows PHP")
                ))
                .color(dim),
            ),
            None => ui.label(
                egui::RichText::new(tr_static(
                    "composer.json declares no require.php constraint.",
                ))
                .color(dim),
            ),
        };
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let label = ui.label(tr_static("External documentation URL:"));
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.php_external_doc_url)
                    .hint_text(super::php_docs::DEFAULT_FUNCTION_DOC_URL)
                    .desired_width(380.0),
            )
            .labelled_by(label.id)
            .on_hover_text(tr_static(
                "Shift+F1 and the Quick Documentation link open this page for PHP core functions; %s is the function name.",
            ));
        });
        let mut open_interpreters = false;
        ui.horizontal(|ui| {
            let label = ui.label(tr_static("CLI interpreter:"));
            let choice = page.project.interpreter.clone();
            egui::ComboBox::from_id_salt("php_page_interpreter")
                .selected_text(
                    choice
                        .clone()
                        .unwrap_or_else(|| tr_static("<No interpreter>").to_string()),
                )
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(choice.is_none(), tr_static("<No interpreter>"))
                        .clicked()
                    {
                        page.project.interpreter = None;
                        changed = true;
                    }
                    for interpreter in &page.interpreters.interpreters {
                        if ui
                            .selectable_label(
                                choice.as_deref() == Some(interpreter.name.as_str()),
                                &interpreter.name,
                            )
                            .clicked()
                        {
                            page.project.interpreter = Some(interpreter.name.clone());
                            changed = true;
                        }
                    }
                })
                .response
                .combo_labelled(&label);
            open_interpreters = ui
                .button("…")
                .on_hover_text(tr_static("CLI Interpreters"))
                .clicked();
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            for (tab, name) in [
                (PhpTab::IncludePath, "Include Path"),
                (PhpTab::Runtime, "PHP Runtime"),
                (PhpTab::Roots, "PSR-4 Roots"),
            ] {
                ui.selectable_value(&mut page.tab, tab, tr_static(name));
            }
        });
        ui.separator();
        let mut sync_roots = false;
        match page.tab {
            PhpTab::IncludePath => {
                ui.label(egui::RichText::new(tr_static("Directories outside the source roots whose classes and functions code insight knows (PEAR, shared libraries).")).color(dim));
                let mut remove = None;
                for (i, entry) in page.project.include_path.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(entry);
                        if ui.small_button(tr_static("Remove")).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    page.project.include_path.remove(i);
                    changed = true;
                }
                ui.horizontal(|ui| {
                    let label = ui.label(tr_static("Directory:"));
                    ui.add(egui::TextEdit::singleline(&mut page.new_include).hint_text("/usr/share/php").desired_width(280.0)).labelled_by(label.id);
                    if ui.button(tr_static("Add")).clicked() && !page.new_include.trim().is_empty() {
                        let dir = root.join(page.new_include.trim());
                        changed |= page.project.add_include_path(&root, &dir);
                        page.new_include.clear();
                    }
                    if ui.button(tr_static("Add from composer")).on_hover_text(tr_static("Adds composer.json include-path entries and the installed vendor packages")).clicked() {
                        let added = page.project.add_include_path_from_composer(&root);
                        page.message = Some(format!("{added} include path entries added"));
                        changed |= added > 0;
                    }
                });
            }
            PhpTab::Runtime => {
                let selected = page.project.interpreter.clone();
                let mut detected: Vec<String> = selected
                    .and_then(|name| match page.states.get(&name) {
                        Some(InterpreterState::Valid(info)) => Some(info.extensions.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                if let Some(autoload) = ComposerAutoload::load(&root) {
                    detected.extend(autoload.required_extensions);
                }
                ui.label(egui::RichText::new(tr_static("Extensions code insight knows. Every bundled stub extension is enabled by default; untick one to hide its classes and functions. Extensions detected from the project interpreter or composer.json ext-* requirements are listed too.")).color(dim));
                let bundled = crate::php_index::stub_extensions();
                let effective = page.project.effective_extensions(bundled, &detected);
                // Every extension with bundled PHP stubs, plus detected ones.
                let mut names: Vec<String> =
                    KNOWN_EXTENSIONS.iter().map(|e| e.to_string()).collect();
                names.extend(crate::php_index::stub_extensions().iter().cloned());
                names.extend(detected.iter().cloned());
                names.sort_by_key(|n| n.to_ascii_lowercase());
                names.dedup();
                egui::ScrollArea::vertical()
                    .id_salt("php_runtime")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for name in names {
                                let core = CORE_EXTENSIONS.contains(&name.as_str());
                                let mut on = core || effective.contains(&name);
                                let resp =
                                    ui.add_enabled(!core, egui::Checkbox::new(&mut on, &name));
                                if resp.changed() {
                                    let default = bundled.iter().any(|d| d == &name)
                                        || detected.iter().any(|d| d == &name);
                                    if on == default {
                                        page.project.extensions.remove(&name);
                                    } else {
                                        page.project.extensions.insert(name.clone(), on);
                                    }
                                    changed = true;
                                }
                            }
                        });
                    });
                ui.separator();
                ui.label(egui::RichText::new(tr_static("Custom stub directories: indexed like the bundled PHP stubs and always enabled.")).color(dim));
                let mut remove = None;
                for (i, entry) in page.project.stub_dirs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(entry);
                        if ui.small_button(tr_static("Remove")).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    page.project.stub_dirs.remove(i);
                    changed = true;
                }
                ui.horizontal(|ui| {
                    let label = ui.label(tr_static("Stub directory:"));
                    ui.add(
                        egui::TextEdit::singleline(&mut page.new_stub_dir)
                            .hint_text("stubs")
                            .desired_width(280.0),
                    )
                    .labelled_by(label.id);
                    if ui.button(tr_static("Add")).clicked() && !page.new_stub_dir.trim().is_empty()
                    {
                        let dir = root.join(page.new_stub_dir.trim());
                        let entry = match dir.strip_prefix(&root) {
                            Ok(rest) => format!(
                                "{}/{}",
                                rustphp_project::php::project_settings::PROJECT_DIR_MACRO,
                                rest.to_string_lossy().replace('\\', "/")
                            ),
                            Err(_) => dir.to_string_lossy().into_owned(),
                        };
                        if !page.project.stub_dirs.contains(&entry) {
                            page.project.stub_dirs.push(entry);
                            changed = true;
                        }
                        page.new_stub_dir.clear();
                    }
                });
                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        tr_static("Bundled stubs: PHP core and extension stubs (Apache-2.0)"),
                        &rustphp_index::php::stubs::STUBS_COMMIT[..12]
                    ))
                    .color(dim),
                );
            }
            PhpTab::Roots => {
                ui.label(egui::RichText::new(tr_static("Sources and Test Sources roots carry a namespace prefix (Project view › Edit Properties…). composer.json autoload / autoload-dev PSR-4 entries set them; vendor is library code.")).color(dim));
                let model = self
                    .project
                    .as_ref()
                    .map(|p| p.tree.model())
                    .unwrap_or_default();
                egui::Grid::new("php_psr4_roots")
                    .num_columns(3)
                    .striped(true)
                    .show(ui, |ui| {
                        for (kind, roots) in [
                            (tr_static("Sources"), &model.source_roots),
                            (tr_static("Tests"), &model.test_roots),
                        ] {
                            for dir in roots {
                                ui.label(
                                    dir.strip_prefix(&root).unwrap_or(dir).display().to_string(),
                                );
                                ui.label(egui::RichText::new(kind).color(dim));
                                ui.monospace(
                                    model
                                        .package_prefix(dir)
                                        .map(|p| format!("{p}\\"))
                                        .unwrap_or_default(),
                                );
                                ui.end_row();
                            }
                        }
                        for dir in &model.library_roots {
                            ui.label(dir.strip_prefix(&root).unwrap_or(dir).display().to_string());
                            ui.label(egui::RichText::new(tr_static("Library")).color(dim));
                            ui.label("");
                            ui.end_row();
                        }
                    });
                sync_roots = ui.button(tr_static("Set up from composer.json")).clicked();
            }
        }
        let page = &mut self.settings_ui.php;
        if changed {
            page.save_project(&root);
        }
        if let Some(message) = &page.message {
            ui.label(egui::RichText::new(message).color(dim));
        }
        if open_interpreters {
            self.settings_ui.page = super::settings_ui::SettingsPage::PhpInterpreters;
        }
        if sync_roots {
            let message = self.sync_php_composer_roots(true);
            self.settings_ui.php.message = Some(message);
        }
    }

    /// A Languages & Frameworks › PHP sub-page.
    pub(super) fn page_php_section(&mut self, ui: &mut egui::Ui, section: PhpSection) {
        match section {
            PhpSection::Debug => return self.page_php_debug(ui),
            PhpSection::Servers => return self.page_php_servers(ui),
            PhpSection::QualityTools => return self.page_php_quality_tools(ui),
            PhpSection::Phing => return self.page_php_phing(ui),
            PhpSection::Frameworks => {
                // Laravel first, then Symfony, WordPress, Drupal, Joomla and Magento.
                self.page_php_frameworks(ui);
                self.page_php_dev_environments(ui);
                ui.separator();
                return self.page_php_frameworks_all(ui);
            }
            PhpSection::Blade => return self.page_php_blade(ui),
            PhpSection::Twig => return self.page_php_twig(ui),
            PhpSection::Smarty => return self.page_php_smarty(ui),
            PhpSection::TemplateDataLanguages => return self.page_template_data_languages(ui),
            _ => {}
        }
        let dim = self.theme.text_dim;
        let title = section.title();
        ui.heading(tr_static(title.rsplit(" › ").next().unwrap_or(title)));
        ui.label(egui::RichText::new(tr_static(section.summary())).color(dim));
        if section == PhpSection::TestFrameworks {
            self.page_php_test_frameworks(ui);
        }
        if section == PhpSection::Composer {
            let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
                ui.label(
                    egui::RichText::new(tr_static("Open a project to configure Composer."))
                        .color(dim),
                );
                return;
            };
            self.composer_sync();
            let theme = self.theme.clone();
            ui.add_space(6.0);
            self.composer_panel.settings_ui(ui, &theme, &root);
        }
    }

    /// Applies composer.json PSR-4 autoload to the project structure (roots,
    /// namespace prefixes, vendor as library). `explicit`: a user action, so
    /// the outcome is reported even when nothing changed.
    pub(super) fn sync_php_composer_roots(&mut self, explicit: bool) -> String {
        let Some(project) = &self.project else {
            return String::new();
        };
        let root = project.root.clone();
        let Some(autoload) = ComposerAutoload::load(&root) else {
            return tr_static("No readable composer.json").into();
        };
        let mut model = project.tree.model();
        if !model.sync_composer_autoload(&autoload) {
            return if explicit {
                tr_static("PSR-4 roots are up to date").into()
            } else {
                String::new()
            };
        }
        if self.apply_project_model(model) {
            tr_static("PSR-4 roots set up from composer.json").into()
        } else {
            tr_static("The project structure could not be changed").into()
        }
    }
}

impl IdeApp {
    pub(super) fn cancel_php_web_validation(&mut self) {
        if let Some(job) = &self.settings_ui.php.validation {
            job.cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        self.settings_ui.php.findings.clear();
    }

    /// Called every ordinary frame, including when Settings is closed. A stale
    /// worker may finish cleanup but can never publish into another project.
    pub(super) fn poll_php_web_validation(&mut self) {
        let Some(job) = &self.settings_ui.php.validation else {
            return;
        };
        let stale = self
            .project
            .as_ref()
            .is_none_or(|project| project.root != job.root)
            || self.project_safe_mode();
        if stale {
            self.cancel_php_web_validation();
        }
        let page = &mut self.settings_ui.php;
        let Some(job) = &page.validation else {
            return;
        };
        match job.rx.try_recv() {
            Ok(result) => {
                if !stale && !job.cancel.load(std::sync::atomic::Ordering::Acquire) {
                    page.findings = match result {
                        Ok(findings) => findings,
                        Err(message) => {
                            vec![rustphp_debug::php::zeroconf::Finding { ok: false, message }]
                        }
                    };
                }
                page.validation = None;
            }
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                page.validation = None;
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {}
        }
    }

    /// Settings › PHP › Debug.
    fn page_php_debug(&mut self, ui: &mut egui::Ui) {
        let root = self.php_page_root();
        let trusted = !self.project_safe_mode();
        let dim = self.theme.text_dim;
        let page = &mut self.settings_ui.php;
        page.ensure_loaded(root.as_deref());
        ui.heading(tr_static("Debug"));
        let Some(root) = root else {
            ui.label(
                egui::RichText::new(tr_static("Open a project to configure PHP debugging."))
                    .color(dim),
            );
            return;
        };
        let before = page.project.debug.clone();
        let d = &mut page.project.debug;
        ui.label(egui::RichText::new("Xdebug").strong());
        ui.horizontal(|ui| {
            ui.label(tr_static("Debug ports"));
            let mut ports = d
                .xdebug_ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(",");
            if ui
                .add(egui::TextEdit::singleline(&mut ports).desired_width(120.0))
                .on_hover_text(tr_static(
                    "Comma-separated: 9003 (Xdebug 3), 9000 (Xdebug 2)",
                ))
                .changed()
            {
                let parsed: Vec<u16> = ports
                    .split(',')
                    .filter_map(|p| p.trim().parse().ok())
                    .filter(|p| *p != 0)
                    .collect();
                if !parsed.is_empty() {
                    d.xdebug_ports = parsed;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr_static("Max. simultaneous connections"));
            ui.add(egui::DragValue::new(&mut d.max_connections).range(1..=100));
        });
        ui.horizontal(|ui| {
            ui.label(tr_static("Trigger value (xdebug.trigger_value)"));
            ui.add(egui::TextEdit::singleline(&mut d.trigger_value).desired_width(160.0))
                .on_hover_text(tr_static(
                    "Sent as the XDEBUG_TRIGGER cookie by HTTP Client \"Run with PHP debugger / profiler\" when the server restricts trigger values; leave empty when it accepts any",
                ));
        });
        ui.checkbox(
            &mut d.accept_external,
            tr_static("Can accept external connections"),
        );
        ui.checkbox(
            &mut d.break_at_first_line,
            tr_static("Break at first line in PHP scripts"),
        );
        ui.checkbox(
            &mut d.force_break_no_mapping,
            tr_static("Force break at first line when no path mapping specified"),
        );
        ui.checkbox(
            &mut d.force_break_outside_project,
            tr_static("Force break at first line when a script is outside the project"),
        );
        ui.label(egui::RichText::new(tr_static("External connections")).strong());
        ui.checkbox(
            &mut d.ignore_unregistered,
            tr_static("Ignore external connections through unregistered server configurations"),
        );
        ui.checkbox(
            &mut d.notify_not_paused,
            tr_static("Notify if debug session was finished without being paused"),
        );
        ui.checkbox(
            &mut d.resolve_breakpoints,
            tr_static("Resolve breakpoints if unavailable on current line"),
        );
        egui::CollapsingHeader::new(tr_static("Pre-configuration: zero-configuration debugging"))
            .id_salt("php-zero-config")
            .show(ui, |ui| {
                ui.label(egui::RichText::new(tr_static(
                    "1. Install Xdebug on the web server. 2. Validate the configuration below. 3. Start listening (toolbar). 4. Start a debug session in the browser with a bookmarklet or a browser extension (Xdebug helper for Chrome/Firefox, Xdebug Helper for Safari) using the IDE key.",
                )).color(dim).small());
                let key = rustphp_project::php_run::DEFAULT_IDE_KEY;
                for (label, script) in rustphp_debug::php::zeroconf::bookmarklets(key) {
                    ui.horizontal(|ui| {
                        ui.label(tr_static(label));
                        if ui.small_button(tr_static("Copy bookmarklet")).clicked() {
                            ui.ctx().copy_text(script.clone());
                        }
                    });
                }
                ui.separator();
                ui.label(egui::RichText::new(tr_static("Web Server Debug Validation")).strong());
                egui::ComboBox::from_id_salt("php_validation_target")
                    .selected_text(if page.validation_target.is_empty() {
                        tr_static("Select an interpreter").to_string()
                    } else { page.validation_target.clone() })
                    .show_ui(ui, |ui| {
                        ui.label(tr_static("Validation interpreter"));
                        for interpreter in &page.interpreters.interpreters {
                            ui.selectable_value(&mut page.validation_target, interpreter.name.clone(), &interpreter.name);
                        }
                    }).combo_named(tr_static("Validation interpreter"));
                let interpreter = page.interpreters.find(&page.validation_target).cloned();
                if let Some(PhpInterpreter { target: PhpTarget::Ssh(ssh), .. }) = &interpreter {
                    if let Some(server) = ssh.deployment_server.as_deref().and_then(|name| {
                        rustphp_deploy::config::DeploymentConfig::load_or_default(&root).server(name).cloned()
                    }) {
                        if ui.small_button(tr_static("Use linked deployment web root")).clicked() {
                            page.validation_root = server.root_path;
                            page.validation_url = server.web_url.unwrap_or_default();
                        }
                    }
                }
                egui::Grid::new("php-validation").num_columns(2).show(ui, |ui| {
                    ui.label(tr_static("Web root on the interpreter target"));
                    ui.text_edit_singleline(&mut page.validation_root);
                    ui.end_row();
                    ui.label(tr_static("URL of the web root"));
                    ui.text_edit_singleline(&mut page.validation_url);
                    ui.end_row();
                });
                if let Some(job) = &page.validation {
                    ui.spinner();
                    if ui.small_button(tr_static("Cancel validation")).clicked() {
                        job.cancel.store(true, std::sync::atomic::Ordering::Release);
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                if !trusted {
                    ui.label(tr_static("Trust the project before validating a web server"));
                }
                let ready = trusted && page.validation.is_none() && interpreter.is_some()
                    && !page.validation_root.trim().is_empty()
                    && !page.validation_url.trim().is_empty();
                if ui.add_enabled(ready, egui::Button::new(tr_static("Validate"))).clicked() {
                    if let Some(interpreter) = interpreter {
                        let web_root = page.validation_root.trim().to_string();
                        let url = page.validation_url.trim().to_string();
                        let port = d.xdebug_ports.first().copied().unwrap_or(9003);
                        let (tx, rx) = crossbeam_channel::bounded(1);
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let worker_cancel = cancel.clone();
                        let worker_root = root.clone();
                        std::thread::spawn(move || {
                            let result = rustphp_debug::php::zeroconf::remote::validate_remote(
                                &interpreter, &worker_root, &web_root, &url, port, key, &worker_cancel,
                            ).map_err(|error| error.to_string());
                            let _ = tx.send(result);
                        });
                        page.findings.clear();
                        page.validation = Some(PhpWebValidation { root: root.clone(), cancel, rx });
                    }
                }
                for finding in &page.findings {
                    ui.label(format!(
                        "{} {}",
                        if finding.ok { "✔" } else { "✖" },
                        finding.message
                    ));
                }
            });
        ui.label(egui::RichText::new("Zend Debugger").strong());
        ui.horizontal(|ui| {
            ui.label(tr_static("Debug port (0: off)"));
            ui.add(egui::DragValue::new(&mut d.zend_port).range(0..=65535));
        });
        ui.label(egui::RichText::new(tr_static("Step filters")).strong());
        ui.checkbox(
            &mut d.step_filters,
            tr_static("Do not step into skipped paths and methods"),
        );
        ui.add_enabled_ui(d.step_filters, |ui| {
            let mut paths = d.skipped_paths.join("\n");
            ui.label(tr_static(
                "Skipped paths ($PROJECT_DIR$/vendor, one per line)",
            ));
            if ui
                .add(egui::TextEdit::multiline(&mut paths).desired_rows(2))
                .changed()
            {
                d.skipped_paths = paths
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            let mut functions = d.skipped_functions.join("\n");
            ui.label(tr_static(
                "Skipped methods (Class::method or function, one per line)",
            ));
            if ui
                .add(egui::TextEdit::multiline(&mut functions).desired_rows(2))
                .changed()
            {
                d.skipped_functions = functions
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect();
            }
        });
        ui.label(egui::RichText::new(tr_static("DBGp proxy")).strong());
        ui.label(
            egui::RichText::new(tr_static(
                "Register this IDE's listening port under your IDE key with a team debug proxy (also in Tools › Xdebug).",
            ))
            .color(dim),
        );
        let mut register = None;
        egui::Grid::new("php-dbgp-proxy")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr_static("IDE key"));
                ui.text_edit_singleline(&mut d.proxy_idekey);
                ui.end_row();
                ui.label(tr_static("Proxy host:port"));
                ui.text_edit_singleline(&mut d.proxy_address);
                ui.end_row();
            });
        let proxy_filled = !d.proxy_idekey.trim().is_empty() || !d.proxy_address.trim().is_empty();
        let validation =
            super::php_proxy_ui::PhpProxyUi::validate(&d.proxy_address, &d.proxy_idekey);
        if let (true, Err(hint)) = (proxy_filled, &validation) {
            ui.colored_label(ui.visuals().warn_fg_color, hint);
        }
        let proxy_busy = self.php_proxy.busy();
        ui.horizontal(|ui| {
            let ready = validation.is_ok() && !proxy_busy;
            if ui
                .add_enabled(ready, egui::Button::new(tr_static("Register IDE")))
                .clicked()
            {
                register = Some(true);
            }
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new(tr_static("Cancel IDE registration")),
                )
                .clicked()
            {
                register = Some(false);
            }
            if proxy_busy {
                ui.spinner();
            }
        });
        let changed = page.project.debug != before;
        if changed {
            page.save_project(&root);
        }
        if let Some(register) = register {
            let proxy = page.project.debug.proxy_address.clone();
            let key = page.project.debug.proxy_idekey.clone();
            // The proxyinit / proxystop exchange runs off the UI thread; the
            // outcome is a notification and the status line below.
            self.php_proxy_request(register, &proxy, &key);
            return;
        }
        if let Some(status) = self.php_proxy.status_line() {
            let color = match &self.php_proxy.last_result {
                Some(Err(_)) => ui.visuals().error_fg_color,
                _ => dim,
            };
            ui.label(egui::RichText::new(status).color(color));
        }
        let page = &mut self.settings_ui.php;
        if let Some(message) = &page.message {
            ui.label(egui::RichText::new(message).color(dim));
        }
        if changed && self.php_debug.is_listening() {
            ui.label(
                egui::RichText::new(tr_static("Restart listening to apply port changes."))
                    .color(dim),
            );
        }
    }

    /// Settings › PHP › Servers.
    fn page_php_servers(&mut self, ui: &mut egui::Ui) {
        let root = self.php_page_root();
        let dim = self.theme.text_dim;
        let page = &mut self.settings_ui.php;
        page.ensure_loaded(root.as_deref());
        ui.heading(tr_static("Servers"));
        let Some(root) = root else {
            ui.label(
                egui::RichText::new(tr_static("Open a project to configure PHP servers."))
                    .color(dim),
            );
            return;
        };
        ui.label(
            egui::RichText::new(tr_static(
                "The server name is matched against the serverName of the PHP_IDE_CONFIG environment variable (PHP_IDE_CONFIG=\"serverName=name\"), else against the request's host and port. Path mappings translate the paths the server runs to project files; $PROJECT_DIR$ is the project root.",
            ))
            .color(dim),
        );
        let before = page.project.servers.clone();
        let servers = &mut page.project.servers;
        if ui.button(tr_static("Add server")).clicked() {
            servers.push(rustphp_project::php::PhpServer {
                name: format!("server{}", servers.len() + 1),
                host: "localhost".into(),
                port: 80,
                ..Default::default()
            });
        }
        let mut remove = None;
        for (i, server) in servers.iter_mut().enumerate() {
            ui.separator();
            egui::Grid::new(("php-server", i))
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label(tr_static("Name"));
                    ui.text_edit_singleline(&mut server.name);
                    ui.end_row();
                    ui.label(tr_static("Host"));
                    ui.text_edit_singleline(&mut server.host);
                    ui.end_row();
                    ui.label(tr_static("Port"));
                    ui.add(egui::DragValue::new(&mut server.port).range(0..=65535));
                    ui.end_row();
                    ui.label(tr_static("Debugger"));
                    ui.horizontal(|ui| {
                        use rustphp_project::php::PhpServerDebugger as D;
                        ui.radio_value(&mut server.debugger, D::Xdebug, "Xdebug");
                        ui.radio_value(&mut server.debugger, D::ZendDebugger, "Zend Debugger");
                    });
                    ui.end_row();
                });
            ui.checkbox(
                &mut server.use_path_mappings,
                tr_static("Use path mappings"),
            );
            if server.use_path_mappings {
                let mut drop_mapping = None;
                egui::Grid::new(("php-server-mappings", i))
                    .num_columns(3)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(tr_static("File/Directory")).strong());
                        ui.label(
                            egui::RichText::new(tr_static("Absolute path on the server")).strong(),
                        );
                        ui.end_row();
                        for (m, (local, remote)) in server.mappings.iter_mut().enumerate() {
                            ui.text_edit_singleline(local);
                            ui.text_edit_singleline(remote);
                            if ui.small_button("✕").clicked() {
                                drop_mapping = Some(m);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(m) = drop_mapping {
                    server.mappings.remove(m);
                }
                if ui.small_button(tr_static("Add mapping")).clicked() {
                    server.mappings.push((
                        rustphp_project::php::project_settings::PROJECT_DIR_MACRO.into(),
                        "/var/www/html".into(),
                    ));
                }
            }
            if ui.button(tr_static("Remove server")).clicked() {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            servers.remove(i);
        }
        self.page_php_deployment_servers(ui, &root);
        let page = &mut self.settings_ui.php;
        if page.project.servers != before {
            page.save_project(&root);
        }
        if let Some(message) = &page.message {
            ui.label(egui::RichText::new(message).color(dim));
        }
    }

    /// Deployment servers with a web URL (Settings › Deployment) are PHP
    /// servers too: listed read-only with their reused path mappings, with
    /// "Add as PHP Server" to turn one into an editable, persisted entry.
    fn page_php_deployment_servers(&mut self, ui: &mut egui::Ui, root: &std::path::Path) {
        let dim = self.theme.text_dim;
        let config = rustphp_deploy::config::DeploymentConfig::load_or_default(root);
        let derived = rustphp_deploy::php_servers::php_servers(&config, root);
        if derived.is_empty() {
            return;
        }
        ui.separator();
        ui.label(egui::RichText::new(tr_static("Deployment servers")).strong());
        ui.label(
            egui::RichText::new(tr_static(
                "Deployment servers with a web URL are available as PHP servers under their deployment name; their deployment path mappings are used for Xdebug sessions. Add one as a PHP server to edit it.",
            ))
            .color(dim),
        );
        let page = &mut self.settings_ui.php;
        for server in derived {
            let configured = page
                .project
                .servers
                .iter()
                .any(|existing| existing.name == server.name);
            ui.horizontal(|ui| {
                ui.label(format!("{} — {}:{}", server.name, server.host, server.port));
                if configured {
                    ui.label(
                        egui::RichText::new(tr_static("(overridden by the PHP server above)"))
                            .color(dim),
                    );
                } else if ui.button(tr_static("Add as PHP Server")).clicked() {
                    page.project.servers.push(server.clone());
                }
            });
            for (local, remote) in &server.mappings {
                ui.label(egui::RichText::new(format!("    {local} → {remote}")).color(dim));
            }
        }
    }
}

/// Tabs of the PHP page.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum PhpTab {
    #[default]
    IncludePath,
    Runtime,
    Roots,
}

/// PHP settings pages that later phases fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PhpSection {
    Composer,
    Debug,
    Servers,
    TestFrameworks,
    QualityTools,
    Frameworks,
    Blade,
    Twig,
    Smarty,
    Phing,
    TemplateDataLanguages,
}

impl PhpSection {
    pub(super) fn title(self) -> &'static str {
        match self {
            PhpSection::Composer => "Languages & Frameworks › PHP › Composer",
            PhpSection::Debug => "Languages & Frameworks › PHP › Debug",
            PhpSection::Servers => "Languages & Frameworks › PHP › Servers",
            PhpSection::TestFrameworks => "Languages & Frameworks › PHP › Test Frameworks",
            PhpSection::QualityTools => "Languages & Frameworks › PHP › Quality Tools",
            PhpSection::Frameworks => "Languages & Frameworks › PHP › Frameworks",
            PhpSection::Blade => "Languages & Frameworks › PHP › Blade",
            PhpSection::Twig => "Languages & Frameworks › PHP › Twig",
            PhpSection::Smarty => "Languages & Frameworks › PHP › Smarty",
            PhpSection::Phing => "Languages & Frameworks › PHP › Phing",
            PhpSection::TemplateDataLanguages => "Languages & Frameworks › Template Data Languages",
        }
    }
    fn summary(self) -> &'static str {
        match self {
            PhpSection::Composer => "Composer executable, \"Synchronize IDE settings with composer.json\" and package libraries.",
            PhpSection::Debug => "Xdebug ports and debugging options.",
            PhpSection::Servers => "Web servers with host, port, debugger and path mappings for web debugging.",
            PhpSection::TestFrameworks => "PHPUnit, Pest, Codeception, Behat, PHPSpec and Infection executables and default configuration files, per interpreter.",
            PhpSection::QualityTools => "PHP_CodeSniffer, PHP CS Fixer, PHPStan, Psalm, PHP Mess Detector and Laravel Pint.",
            PhpSection::Frameworks => "Laravel, Symfony, WordPress, Drupal and Joomla support.",
            PhpSection::Blade => "Blade template directives and delimiters (phase 5).",
            PhpSection::Twig => "Twig template delimiters and namespaces (phase 5).",
            PhpSection::Smarty => "Smarty template delimiters and plugin directories (phase 5).",
            PhpSection::Phing => "Phing build files and executable (optional).",
            PhpSection::TemplateDataLanguages => "The language of the template text in PHP files, per directory.",
        }
    }
}

/// The probed Xdebug settings beyond its mode: where it connects
/// (`client_host:client_port`, Xdebug 2 `remote_port`), when it starts and
/// the IDE key — `None` when the probe reported none of them.
fn xdebug_settings_label(x: &rustphp_project::php::probe::XdebugInfo) -> Option<String> {
    fn set(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }
    let mut parts = Vec::new();
    if x.major() >= 3 {
        match (set(&x.client_host), set(&x.client_port)) {
            (Some(host), Some(port)) => parts.push(format!("client {host}:{port}")),
            (Some(host), None) => parts.push(format!("client {host}")),
            (None, Some(port)) => parts.push(format!("client port {port}")),
            (None, None) => {}
        }
        if let Some(start) = set(&x.start_with_request) {
            parts.push(format!("start_with_request={start}"));
        }
    } else {
        if let Some(enable) = set(&x.remote_enable) {
            parts.push(format!("remote_enable={enable}"));
        }
        if let Some(port) = set(&x.remote_port) {
            parts.push(format!("remote_port={port}"));
        }
    }
    if let Some(key) = set(&x.idekey) {
        parts.push(format!("idekey={key}"));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdebug_settings_label_lists_the_probed_connection_settings() {
        use rustphp_project::php::probe::XdebugInfo;
        let x3 = XdebugInfo {
            version: "3.5.3".into(),
            mode: Some("develop".into()),
            client_host: Some("localhost".into()),
            client_port: Some("9003".into()),
            start_with_request: Some("default".into()),
            idekey: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(
            xdebug_settings_label(&x3).as_deref(),
            Some("client localhost:9003, start_with_request=default")
        );
        let x2 = XdebugInfo {
            version: "2.9.8".into(),
            remote_enable: Some("1".into()),
            remote_port: Some("9000".into()),
            idekey: Some("rustphp".into()),
            ..Default::default()
        };
        assert_eq!(
            xdebug_settings_label(&x2).as_deref(),
            Some("remote_enable=1, remote_port=9000, idekey=rustphp")
        );
        assert_eq!(
            xdebug_settings_label(&XdebugInfo {
                version: "3.0.0".into(),
                ..Default::default()
            }),
            None
        );
    }

    #[test]
    fn debugger_probe_access_rejects_changed_identity_and_project() {
        let root = Path::new("/project");
        let interpreter = PhpInterpreter::local("selected", "/php/old");
        let mut page = PhpSettingsPage {
            loaded: Some(Some(root.into())),
            ..Default::default()
        };
        page.interpreters.interpreters.push(interpreter.clone());
        page.probe_identities
            .insert(interpreter.name.clone(), interpreter.clone());
        page.states.insert(
            interpreter.name.clone(),
            InterpreterState::Valid(Box::default()),
        );
        assert!(page.probe_for(root, &interpreter).is_some());
        assert!(page.probe_for(Path::new("/other"), &interpreter).is_none());
        let mut changed = interpreter;
        changed.php = "/php/new".into();
        assert!(page.probe_for(root, &changed).is_none());
        page.interpreters.interpreters[0] = changed.clone();
        assert!(page.probe_for(root, &changed).is_none());
        changed.php = "/php/old".into();
        changed.target = PhpTarget::Wsl(WslTarget::default());
        assert!(page.probe_for(root, &changed).is_none());
    }

    #[test]
    fn cached_probe_is_scoped_to_selected_project_and_interpreter() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut page = PhpSettingsPage {
            loaded: Some(Some(root.path().to_path_buf())),
            ..Default::default()
        };
        page.interpreters
            .interpreters
            .push(PhpInterpreter::local("PHP 8.3", "/usr/bin/php"));
        page.project.interpreter = Some("PHP 8.3".into());
        page.states.insert(
            "PHP 8.3".into(),
            InterpreterState::Valid(Box::new(PhpInfo {
                version_id: 80300,
                ..Default::default()
            })),
        );
        assert_eq!(
            page.selected_probe(Some(root.path())).unwrap().1.version_id,
            80300
        );
        assert!(page.selected_probe(Some(other.path())).is_none());
        page.project.interpreter = Some("PHP 8.4".into());
        assert!(page.selected_probe(Some(root.path())).is_none());
    }

    #[test]
    fn add_form_builds_each_target() {
        use crate::plain_path::test_paths::{abs, abs_str};
        let root = &abs("/home/u/app");
        let local = AddForm {
            php: abs_str("/usr/bin/php8.4"),
            ..Default::default()
        };
        let built = local.build(root).unwrap();
        assert_eq!(built.target, PhpTarget::Local);
        assert_eq!(built.name, format!("PHP ({})", abs_str("/usr/bin/php8.4")));
        let compose = AddForm {
            kind: AddKind::Compose,
            target: "app".into(),
            extra: "docker-compose.yml\ndocker-compose.dev.yml".into(),
            options: ".env".into(),
            compose_run: true,
            project_scope: true,
            ..Default::default()
        };
        let built = compose.build(root).unwrap();
        assert_eq!(built.scope, InterpreterScope::Project);
        let PhpTarget::Compose(target) = &built.target else {
            panic!("{built:?}")
        };
        assert_eq!(target.mode, ComposeMode::Run);
        assert_eq!(
            target.compose_files,
            [
                root.join("docker-compose.yml"),
                root.join("docker-compose.dev.yml")
            ]
        );
        let wsl = AddForm {
            kind: AddKind::Wsl,
            target: " Ubuntu-24.04 ".into(),
            extra: " developer ".into(),
            php: "/usr/bin/php8.3".into(),
            ..Default::default()
        };
        let built = wsl.build(root).unwrap();
        assert_eq!(
            built.target,
            PhpTarget::Wsl(WslTarget {
                distribution: "Ubuntu-24.04".into(),
                user: Some("developer".into()),
            })
        );
        assert_eq!(built.php, "/usr/bin/php8.3");
        let default_user = AddForm {
            extra: " ".into(),
            ..wsl
        };
        assert_eq!(
            default_user.build(root).unwrap().target,
            PhpTarget::Wsl(WslTarget {
                distribution: "Ubuntu-24.04".into(),
                user: None,
            })
        );
        let ssh = AddForm {
            kind: AddKind::Ssh,
            target: "example.com".into(),
            extra: "deploy".into(),
            options: "2222".into(),
            ..Default::default()
        };
        assert_eq!(
            ssh.build(root).unwrap().name,
            "SSH: deploy@example.com:2222"
        );
        let bad_port = AddForm {
            options: "x".into(),
            ..ssh
        };
        assert!(bad_port.build(root).is_err());
        let docker = AddForm {
            kind: AddKind::Docker,
            ..Default::default()
        };
        assert!(docker.build(root).is_err(), "an image is required");
        let docker = AddForm {
            target: "php:8.3-cli".into(),
            volumes: format!(
                " {}:/srv/app:ro\n\n {}:/srv/shared ",
                abs_str("/home/u/app"),
                abs_str("/home/u/shared")
            ),
            ..docker
        };
        let built = docker.build(root).unwrap();
        assert_eq!(
            built
                .mappings(root)
                .iter()
                .map(|mapping| mapping.remote.as_str())
                .collect::<Vec<_>>(),
            ["/opt/project", "/srv/app", "/srv/shared"]
        );
        let PhpTarget::Docker(target) = built.target else {
            panic!("expected Docker target");
        };
        assert_eq!(
            target.volumes,
            [
                format!("{}:/srv/app:ro", abs_str("/home/u/app")),
                format!("{}:/srv/shared", abs_str("/home/u/shared"))
            ]
        );
        let invalid = AddForm {
            volumes: "./app:/srv/app".into(),
            ..docker
        };
        assert!(invalid.build(root).is_err());
    }
    #[test]
    fn web_validation_drop_and_project_change_cancel_without_publishing_findings() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(first.path());
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::bounded(1);
        app.settings_ui.php.validation = Some(PhpWebValidation {
            root: second.path().to_path_buf(),
            cancel: cancel.clone(),
            rx,
        });
        tx.send(Ok(vec![rustphp_debug::php::zeroconf::Finding {
            ok: true,
            message: "stale".into(),
        }]))
        .unwrap();
        app.poll_php_web_validation();
        assert!(cancel.load(Ordering::Acquire));
        assert!(app.settings_ui.php.validation.is_none());
        assert!(app.settings_ui.php.findings.is_empty());
        let (tx, rx) = crossbeam_channel::bounded(1);
        let cancel = Arc::new(AtomicBool::new(false));
        app.settings_ui.php.validation = Some(PhpWebValidation {
            root: first.path().to_path_buf(),
            cancel: cancel.clone(),
            rx,
        });
        app.safe_mode = true;
        app.poll_php_web_validation();
        assert!(cancel.load(Ordering::Acquire));
        drop(tx);
        app.poll_php_web_validation();
        assert!(app.settings_ui.php.validation.is_none());
    }
}
