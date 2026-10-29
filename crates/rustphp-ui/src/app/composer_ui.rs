//! Composer in the IDE: the Composer tool window ([`crate::composer_panel::ComposerPanel`]), the
//! "Initialize Composer" / "Install" / "Update" banners, Composer actions
//! run in the Run tool window, `composer.json` editing (completion from
//! Packagist and the schema, validation in [`super::super::editor`]'s data
//! diagnostics, ▶ gutter icons on `scripts` and update icons on direct
//! requirements, Ctrl+Click from a package name to `vendor/<pkg>`, "Show on
//! Packagist") and Composer through the project's PHP interpreter.

use std::sync::Arc;

use rustphp_packages::composer::{
    self, editing, manifest, ComposerAction, ComposerBanner, PhpLauncher,
};

use super::*;
use crate::composer_panel::ComposerEvent;
use crate::run_context::RunMode;

#[path = "composer_unused_ui.rs"]
mod unused;

/// Banner and completion state.
#[derive(Default)]
pub(super) struct ComposerUi {
    unused: unused::State,
    /// `(project, banner)` from the last check.
    banner: Option<(PathBuf, Option<ComposerBanner>)>,
    checked: Option<std::time::Instant>,
    /// Banners dismissed this session, per project.
    dismissed: Vec<PathBuf>,
    /// Project and full selected interpreter configuration the launcher uses.
    launcher_for: Option<(PathBuf, Option<rustphp_project::php::PhpInterpreter>)>,
    launcher: Option<Arc<dyn PhpLauncher>>,
    reruns: std::collections::HashMap<u64, (PathBuf, ComposerAction)>,
    /// `composer.json` modification time last synchronized into the IDE
    /// settings (PSR-4 roots).
    synced: Option<(PathBuf, Option<std::time::SystemTime>)>,
    schema_documents:
        std::collections::HashMap<egui::Id, (rustphp_text::DocumentId, u64, PathBuf, bool)>,
    schema_revision: u64,
    schema_checked: Option<std::time::Instant>,
    schema_completion: Option<(egui::Id, rustphp_text::DocumentId, u64)>,
    /// A Packagist lookup feeding the completion cache: tab, version.
    completion_fetch: Option<(crossbeam_channel::Receiver<()>, egui::Id, u64)>,
}

/// Runs Composer through a configured PHP interpreter (local or remote:
/// Docker, Compose, SSH, WSL, Vagrant) of `rustphp_project::php`.
#[derive(Debug)]
struct InterpreterLauncher {
    interpreter: rustphp_project::php::PhpInterpreter,
    root: PathBuf,
}

impl InterpreterLauncher {
    fn command_line(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<rustphp_project::php::remote::CommandLine, String> {
        if self.interpreter.target.is_remote()
            && self.interpreter.map_to_remote(&self.root, cwd).is_none()
        {
            return Err("Composer project directory has no PHP interpreter path mapping".into());
        }
        // `php <args>` maps straight to the interpreter; another program
        // (the environment's `composer`) is started by PHP itself, so every
        // transport the interpreter model supports works unchanged.
        let php_args: Vec<String> = if program == self.php() {
            args.to_vec()
        } else {
            let argv: Vec<String> = std::iter::once(program.to_string())
                .chain(args.iter().cloned())
                .map(|a| format!("'{}'", a.replace('\\', "\\\\").replace('\'', "\\'")))
                .collect();
            vec![
                "-r".into(),
                format!(
                    "$p = proc_open([{}], [STDIN, STDOUT, STDERR], $pipes); exit($p === false ? 127 : proc_close($p));",
                    argv.join(", ")
                ),
            ]
        };
        let line = self
            .interpreter
            .command_line(&self.root, &php_args, Some(cwd))?;
        Ok(line)
    }
}

impl PhpLauncher for InterpreterLauncher {
    fn label(&self) -> String {
        self.interpreter.name.clone()
    }

    fn php(&self) -> String {
        self.interpreter.php.clone()
    }

    fn command(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<std::process::Command, String> {
        let line = self.command_line(program, args, cwd)?;
        if line.password_key.is_some() {
            return Err("SSH password authentication requires an owned Composer command".into());
        }
        Ok(line.to_command())
    }

    fn prepare_command(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<composer::PreparedPhpCommand, String> {
        let line = self.command_line(program, args, cwd)?;
        let mut command = line.to_command();
        let credentials = line
            .prepare_credentials(&mut command)?
            .map(|bridge| Box::new(bridge) as Box<dyn Send>);
        Ok(composer::PreparedPhpCommand {
            command,
            credentials,
        })
    }

    fn map_path(&self, local: &Path) -> Result<String, String> {
        self.interpreter
            .map_to_remote(&self.root, local)
            .ok_or_else(|| {
                format!(
                    "Composer path {} has no interpreter mapping",
                    local.display()
                )
            })
    }
}

/// Whether `path` is a `composer.json`.
pub(super) fn is_composer_json(path: Option<&Path>) -> bool {
    path.and_then(|p| p.file_name())
        .is_some_and(|n| n == "composer.json")
}

fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
}

impl IdeApp {
    /// The project interpreter as a Composer launcher (rebuilt when the
    /// selected interpreter or its target settings change).
    pub(super) fn composer_launcher(&mut self, root: &Path) -> Option<Arc<dyn PhpLauncher>> {
        let selected =
            rustphp_project::php::project_settings::PhpProjectSettings::load(root).interpreter;
        let interpreter = selected.as_deref().and_then(|name| {
            rustphp_project::php::PhpInterpreters::load(Some(root))
                .find(name)
                .cloned()
        });
        let key = (root.to_path_buf(), interpreter.clone());
        if self.composer_ui.launcher_for.as_ref() != Some(&key) {
            self.composer_ui.launcher = interpreter.map(|interpreter| {
                Arc::new(InterpreterLauncher {
                    interpreter,
                    root: root.to_path_buf(),
                }) as Arc<dyn PhpLauncher>
            });
            self.composer_ui.launcher_for = Some(key);
        }
        self.composer_ui.launcher.clone()
    }

    /// Keeps the Composer panel bound to the project, picks up Composer file
    /// changes and recomputes the banner (at most every two seconds).
    pub(super) fn composer_sync(&mut self) {
        let root = self.project.as_ref().map(|p| p.root.clone());
        let due = self
            .composer_ui
            .checked
            .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(2));
        let changed_project = self.composer_ui.banner.as_ref().map(|(p, _)| p) != root.as_ref();
        if !due && !changed_project {
            return;
        }
        self.composer_ui.checked = Some(std::time::Instant::now());
        let Some(root) = root else {
            self.composer_ui.banner = None;
            self.composer_panel.set_project(None, None);
            return;
        };
        let launcher = self.composer_launcher(&root);
        let trusted = !self.project_safe_mode();
        self.composer_panel.set_project(Some(&root), launcher);
        self.composer_panel.set_trusted(trusted);
        self.composer_panel.refresh_if_changed();
        let has_php = self.tabs.iter().any(|t| {
            t.state
                .path
                .as_deref()
                .and_then(|p| p.extension())
                .is_some_and(|e| e.eq_ignore_ascii_case("php"))
        });
        let banner = composer::banner(&root, has_php);
        // "Synchronize IDE settings with composer.json": PSR-4 roots follow
        // the file (the PHP settings' roots synchronization).
        let modified = root
            .join("composer.json")
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok());
        let key = (root.clone(), modified);
        if self.composer_panel.settings.synchronize_ide_settings
            && modified.is_some()
            && self.composer_ui.synced.as_ref() != Some(&key)
            && !self.project_safe_mode()
        {
            if self
                .composer_ui
                .synced
                .as_ref()
                .is_some_and(|(r, _)| *r == root)
            {
                let message = self.sync_php_composer_roots(false);
                log::info!("composer.json changed: {message}");
            }
            self.composer_ui.synced = Some(key);
        }
        self.composer_ui.banner = Some((root, banner));
    }

    /// Runs a Composer action in the Run tool window.
    pub(super) fn composer_run(&mut self, action: ComposerAction) {
        self.composer_run_at(self.project_root(), action);
    }

    fn composer_run_at(&mut self, root: PathBuf, action: ComposerAction) {
        self.composer_run_at_replacing(root, action, None);
    }

    pub(super) fn rerun_composer_session(&mut self, id: u64) -> bool {
        let Some((root, action)) = self.composer_ui.reruns.get(&id).cloned() else {
            return false;
        };
        if self.project.as_ref().map(|project| &project.root) != Some(&root) {
            self.set_status("Return to the Composer project before rerunning its command");
            return true;
        }
        self.composer_run_at_replacing(root, action, Some(id));
        true
    }

    pub(super) fn composer_run_at_replacing(
        &mut self,
        root: PathBuf,
        action: ComposerAction,
        replaces: Option<u64>,
    ) {
        // Install, update, require and scripts run the project's code (plugins,
        // scripts, a project-local composer.phar): never in safe mode.
        if self.project_safe_mode() {
            self.set_status(crate::composer_panel::UNTRUSTED);
            return;
        }
        if self.defer_run_replacement(
            replaces,
            super::run_configuration_workflows::ReplacementLaunch::Composer(
                root.clone(),
                action.clone(),
            ),
        ) {
            return;
        }
        let launcher = self.composer_launcher(&root);
        self.composer_panel.set_project(Some(&root), launcher);
        let Some(exe) = self.composer_panel.executable() else {
            self.set_status("Composer not found: download composer.phar or set the executable in the Composer tool window");
            self.bottom = Some(BottomTool::Composer);
            return;
        };
        let (prepared, _) = match exe.prepared_command(&root, &action.args()) {
            Ok(command) => command,
            Err(error) => {
                self.set_status(format!("Cannot run Composer: {error}"));
                return;
            }
        };
        let composer::PreparedPhpCommand {
            command: cmd,
            credentials,
        } = prepared;
        let spec = crate::run_anything::CommandSpec {
            program: PathBuf::from(cmd.get_program()),
            args: cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
            cwd: cmd
                .get_current_dir()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone()),
            env: cmd
                .get_envs()
                .filter_map(|(k, v)| {
                    Some((
                        k.to_string_lossy().into_owned(),
                        v?.to_string_lossy().into_owned(),
                    ))
                })
                .collect(),
        };
        if matches!(
            action,
            ComposerAction::Install
                | ComposerAction::Update { .. }
                | ComposerAction::Require { .. }
                | ComposerAction::Remove { .. }
        ) && self.composer_panel.settings.check_vulnerabilities
        {
            self.composer_panel.audit_pending = true;
        }
        // Rebuild the launcher for every rerun: a saved command line would
        // capture an expired askpass token and the previous interpreter choice.
        let id = self.next_session_id;
        self.next_session_id += 1;
        let env = spec.env.into_iter().collect();
        let session = RunSession::spawn_command(
            id,
            &action.label(),
            &spec.program,
            &spec.args,
            &spec.cwd,
            &env,
        );
        if let Some(credentials) = credentials {
            session.retain_until_retired(credentials);
        }
        if !matches!(session.status, rustphp_run::SessionStatus::Failed(_)) {
            if let Some(old) = replaces.filter(|id| self.run_panel.can_replace(*id)) {
                self.run_panel.sessions.retain(|session| session.id != old);
            }
        }
        self.composer_ui.reruns.retain(|id, _| {
            self.run_panel
                .sessions
                .iter()
                .any(|session| session.id == *id)
        });
        self.composer_ui.reruns.insert(id, (root, action));
        self.run_panel.add_session(session);
        self.bottom = Some(BottomTool::Run);
        // The banner and package list follow the files the command changes.
        self.composer_ui.checked = None;
    }

    /// The Composer tool window.
    pub(super) fn composer_tool_ui(&mut self, ui: &mut egui::Ui) {
        self.composer_sync();
        let theme = self.theme.clone();
        let events = self.composer_panel.ui(ui, &theme);
        self.composer_events(events);
    }

    fn composer_events(&mut self, events: Vec<ComposerEvent>) {
        for event in events {
            match event {
                ComposerEvent::Run(action) => self.composer_run(action),
                ComposerEvent::OpenUrl(url) => self.open_url(&url),
                ComposerEvent::OpenFile(path) => self.open_file(&path),
                ComposerEvent::Status(message) => self.set_status(message),
                ComposerEvent::OpenSettings => self.open_settings_page("php-composer"),
            }
        }
    }

    /// The banner above PHP and `composer.json` editors, and the Composer
    /// toolbar of `composer.json`.
    pub(super) fn composer_editor_banner(&mut self, ui: &mut egui::Ui, index: usize) {
        let path = self.tabs[index].state.path.clone();
        let composer_json = is_composer_json(path.as_deref());
        let php = path
            .as_deref()
            .and_then(|p| p.extension())
            .is_some_and(|e| e.eq_ignore_ascii_case("php"));
        if !composer_json && !php {
            return;
        }
        self.composer_sync();
        let banner = self
            .composer_ui
            .banner
            .as_ref()
            .filter(|(root, _)| !self.composer_ui.dismissed.contains(root))
            .and_then(|(_, b)| b.clone());
        let mut run: Option<ComposerAction> = None;
        let mut dismiss = false;
        let mut open_tool = false;
        let mut packagist: Option<String> = None;
        if let Some(banner) = &banner {
            ui.horizontal(|ui| {
                ui.colored_label(self.theme.warning, banner.message());
                if ui.button(banner.action()).clicked() {
                    run = Some(match banner {
                        ComposerBanner::Initialize => {
                            let name = self
                                .project_root()
                                .file_name()
                                .map(|n| {
                                    n.to_string_lossy()
                                        .to_lowercase()
                                        .chars()
                                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                                        .collect::<String>()
                                        .trim_matches('-')
                                        .to_string()
                                })
                                .filter(|n| !n.is_empty())
                                .unwrap_or_else(|| "project".into());
                            ComposerAction::Init {
                                name: format!("app/{name}"),
                                package_type: Some("project".into()),
                                description: None,
                            }
                        }
                        ComposerBanner::Install => ComposerAction::Install,
                        ComposerBanner::Update => ComposerAction::Update {
                            packages: Vec::new(),
                        },
                    });
                }
                if ui.small_button(crate::i18n::tr_static("Dismiss")).clicked() {
                    dismiss = true;
                }
            });
        }
        if composer_json {
            let tab = &self.tabs[index];
            let text = tab.state.doc.text();
            let caret = usize::from(tab.state.primary().head());
            let at_package = manifest::package_at(&text, caret)
                .filter(|p| !manifest::is_platform_package(&p.name))
                .map(|p| p.name);
            ui.horizontal(|ui| {
                for (label, action) in [
                    ("Install", ComposerAction::Install),
                    (
                        "Update",
                        ComposerAction::Update {
                            packages: Vec::new(),
                        },
                    ),
                    ("Validate", ComposerAction::Validate),
                    (
                        "Dump autoload",
                        ComposerAction::DumpAutoload { optimize: true },
                    ),
                ] {
                    if ui
                        .small_button(label)
                        .on_hover_text(action.label())
                        .clicked()
                    {
                        run = Some(action);
                    }
                }
                if ui
                    .small_button("Composer…")
                    .on_hover_text(crate::i18n::tr_static("Composer tool window"))
                    .clicked()
                {
                    open_tool = true;
                }
                if let Some(name) = &at_package {
                    if ui
                        .small_button(format!("Show {name} on Packagist"))
                        .clicked()
                    {
                        packagist = Some(manifest::packagist_url(name));
                    }
                    if ui.small_button(format!("Update {name}")).clicked() {
                        run = Some(ComposerAction::Update {
                            packages: vec![name.clone()],
                        });
                    }
                }
            });
        }
        if dismiss {
            if let Some((root, _)) = &self.composer_ui.banner {
                self.composer_ui.dismissed.push(root.clone());
            }
        }
        if open_tool {
            self.bottom = Some(BottomTool::Composer);
        }
        if let Some(url) = packagist {
            self.open_url(&url);
        }
        if let Some(action) = run {
            self.composer_run(action);
        }
    }

    /// ▶ lines of a `composer.json`: its scripts and direct requirements
    /// (`None` for other files).
    pub(super) fn composer_run_lines(&self, i: usize) -> Option<Vec<usize>> {
        let tab = &self.tabs[i];
        if !is_composer_json(tab.state.path.as_deref())
            || usize::from(tab.state.doc.len()) > 1024 * 1024
        {
            return None;
        }
        let text = tab.state.doc.text();
        let mut lines: Vec<usize> = manifest::script_keys(&text)
            .into_iter()
            .map(|(_, range)| line_of(&text, range.start))
            .chain(
                manifest::package_entries(&text)
                    .into_iter()
                    .filter(|e| !manifest::is_platform_package(&e.name))
                    .map(|e| line_of(&text, e.name_range.start)),
            )
            .collect();
        lines.sort_unstable();
        lines.dedup();
        Some(lines)
    }

    /// The ▶ of `line` in a `composer.json` was used: run the script there
    /// (as a Composer script run configuration) or update the package.
    /// Returns `false` for other files.
    pub(super) fn composer_gutter_run(&mut self, i: usize, line: usize, mode: RunMode) -> bool {
        if !is_composer_json(self.tabs[i].state.path.as_deref()) {
            return false;
        }
        let text = self.tabs[i].state.doc.text();
        if let Some((script, _)) = manifest::script_keys(&text)
            .into_iter()
            .find(|(_, r)| line_of(&text, r.start) == line)
        {
            if mode != RunMode::Run {
                self.set_status(format!(
                    "{} is not available for Composer scripts",
                    mode.label()
                ));
                return true;
            }
            let root = self.tabs[i]
                .state
                .path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.project_root());
            if matches!(
                composer::ComposerSettings::load(&root).executable,
                composer::ComposerChoice::Interpreter { .. }
            ) {
                self.composer_run_at(
                    root,
                    ComposerAction::RunScript {
                        name: script,
                        args: Vec::new(),
                    },
                );
                return true;
            }
            let composer = self.composer_panel.executable().and_then(|e| match e {
                composer::ComposerExecutable::Binary(p) => Some(p),
                composer::ComposerExecutable::Phar { phar, .. } => Some(phar),
                composer::ComposerExecutable::Interpreter { .. } => None,
            });
            let mut cfg = RunConfig::for_composer_script(&script, &root, composer.as_deref());
            cfg.interpreter = self.composer_panel.settings.php.clone();
            self.launch_config(cfg, RunMode::Run);
            return true;
        }
        if let Some(entry) = manifest::package_entries(&text)
            .into_iter()
            .find(|e| line_of(&text, e.name_range.start) == line)
        {
            self.composer_run(ComposerAction::Update {
                packages: vec![entry.name],
            });
        }
        true
    }

    /// Ctrl+Click on a package name in `composer.json`: its
    /// `vendor/<pkg>/composer.json`.
    pub(super) fn composer_navigation(&mut self, offset: TextSize) -> bool {
        let Some(i) = self.active else { return false };
        let Some(path) = self.tabs[i].state.path.clone() else {
            return false;
        };
        if !is_composer_json(Some(&path)) {
            return false;
        }
        let text = self.tabs[i].state.doc.text();
        let Some(entry) = manifest::package_at(&text, usize::from(offset)) else {
            return false;
        };
        if manifest::is_platform_package(&entry.name) {
            return false;
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        let vendor_dir = composer::ComposerJson::parse(&text)
            .map(|m| m.vendor_dir)
            .unwrap_or_else(|_| "vendor".into());
        let target = dir
            .join(vendor_dir)
            .join(entry.name.to_ascii_lowercase())
            .join("composer.json");
        if target.is_file() {
            self.open_file(&target);
        } else {
            self.set_status(format!(
                "{} is not installed (run composer install)",
                entry.name
            ));
        }
        true
    }

    /// Completion in `composer.json` (keys, values, packages and versions
    /// from the Packagist cache; a background lookup fills the cache and
    /// reopens the popup).
    pub(super) fn open_composer_completion(&mut self, explicit: bool) -> bool {
        let Some(index) = self.active else {
            return false;
        };
        let tab = &self.tabs[index];
        if !is_composer_json(tab.state.path.as_deref())
            || usize::from(tab.state.doc.len()) > 1024 * 1024
        {
            return false;
        }
        let text = tab.state.doc.text();
        let caret = usize::from(tab.state.primary().head());
        let project = tab
            .state
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let trusted = !self.project_safe_mode()
            && project.as_deref().is_some_and(|root| {
                self.project
                    .as_ref()
                    .is_some_and(|project| root.starts_with(&project.root))
            });
        if let Some(project) = project.as_deref() {
            editing::remote_schema::request_document(&text, project, trusted);
        }
        self.composer_ui.schema_completion = Some((
            tab.view.id,
            tab.state.doc.identity(),
            tab.state.doc.version(),
        ));
        let client = composer::Packagist::default();
        let items = editing::complete_with_local_schema(
            &text,
            caret,
            project.as_deref(),
            trusted,
            &editing::CachedPackages(&client),
        );
        // Ask Packagist in the background for what the cache lacks.
        if let Some(position) = manifest::json_position(&text, caret) {
            let lookup: Option<(bool, String)> = match &position {
                manifest::JsonPosition::Key { path, prefix, .. }
                    if path.len() == 1
                        && matches!(path[0].as_str(), "require" | "require-dev")
                        && prefix.len() >= 2
                        && !manifest::is_platform_package(prefix) =>
                {
                    Some((true, prefix.clone()))
                }
                manifest::JsonPosition::Value { path, .. }
                    if path.len() == 2
                        && matches!(path[0].as_str(), "require" | "require-dev")
                        && manifest::is_valid_package_name(&path[1])
                        && client.needs_metadata_refresh(&path[1]) =>
                {
                    Some((false, path[1].clone()))
                }
                _ => None,
            };
            if let Some((search, query)) = lookup {
                if self.composer_ui.completion_fetch.is_none() && !self.project_safe_mode() {
                    let (tx, rx) = crossbeam_channel::bounded(1);
                    std::thread::spawn(move || {
                        let client = composer::Packagist::default();
                        if search {
                            let _ = client.search(&query, 20);
                        } else {
                            let _ = client.package(&query);
                        }
                        let _ = tx.send(());
                    });
                    self.composer_ui.completion_fetch =
                        Some((rx, tab.view.id, tab.state.doc.version()));
                }
            }
        }
        if items.is_empty() {
            return explicit && self.composer_ui.completion_fetch.is_some();
        }
        let start = items
            .iter()
            .map(|i| i.range.start)
            .min()
            .unwrap_or(caret)
            .min(caret);
        let found: Vec<CompletionItem> = items
            .into_iter()
            .map(|i| CompletionItem {
                label: i.label.into(),
                insert: i.insert,
                detail: i.detail,
                kind: match i.kind {
                    editing::ItemKind::Property => CompletionKind::Keyword,
                    editing::ItemKind::Package => CompletionKind::Module,
                    _ => CompletionKind::Variable,
                },
                caret_offset: None,
                priority: 0,
            })
            .collect();
        let tab = &self.tabs[index];
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; found.len()],
            items: found,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: TextSize::new(start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.completion_ui.paths = true;
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    /// Schema jobs publish URL-bound cache entries, never editor edits. Reopen
    /// completion only for the exact document identity/version that requested it.
    fn poll_composer_schemas(&mut self, ctx: &egui::Context) {
        let trusted = !self.project_safe_mode();
        let project_root = self.project.as_ref().map(|project| project.root.as_path());
        let refresh = self
            .composer_ui
            .schema_checked
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(30));
        if refresh {
            self.composer_ui.schema_checked = Some(std::time::Instant::now());
        }
        let mut present = std::collections::HashSet::new();
        for tab in &self.tabs {
            if !is_composer_json(tab.state.path.as_deref())
                || usize::from(tab.state.doc.len()) > 1024 * 1024
            {
                continue;
            }
            let Some(root) = tab.state.path.as_deref().and_then(Path::parent) else {
                continue;
            };
            let id = tab.view.id;
            present.insert(id);
            let allowed = trusted && project_root.is_some_and(|project| root.starts_with(project));
            let current = (
                tab.state.doc.identity(),
                tab.state.doc.version(),
                root.to_path_buf(),
                allowed,
            );
            if refresh || self.composer_ui.schema_documents.get(&id) != Some(&current) {
                editing::remote_schema::request_document(&tab.state.doc.text(), root, allowed);
                self.composer_ui.schema_documents.insert(id, current);
            }
            if !allowed {
                editing::remote_schema::invalidate_project(root);
            }
        }
        self.composer_ui
            .schema_documents
            .retain(|id, (_, _, root, _)| {
                if present.contains(id) {
                    true
                } else {
                    editing::remote_schema::invalidate_project(root);
                    false
                }
            });
        let revision = editing::remote_schema::revision();
        if revision != self.composer_ui.schema_revision {
            self.composer_ui.schema_revision = revision;
            let current =
                self.composer_ui
                    .schema_completion
                    .is_some_and(|(id, document, version)| {
                        self.active.is_some_and(|index| {
                            self.tabs[index].view.id == id
                                && self.tabs[index].state.doc.identity() == document
                                && self.tabs[index].state.doc.version() == version
                        })
                    });
            if current {
                self.open_composer_completion(true);
            }
        }
        if editing::remote_schema::pending() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else if !self.composer_ui.schema_documents.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_secs(30));
        }
    }

    /// Reopens the `composer.json` completion when a Packagist lookup it
    /// started has filled the cache (and the document did not change).
    pub(super) fn poll_composer_completion(&mut self, ctx: &egui::Context) {
        unused::poll(self, ctx);
        self.poll_composer_schemas(ctx);
        let Some((rx, id, version)) = &self.composer_ui.completion_fetch else {
            return;
        };
        match rx.try_recv() {
            Ok(()) | Err(crossbeam_channel::TryRecvError::Disconnected) => {
                let (id, version) = (*id, *version);
                self.composer_ui.completion_fetch = None;
                let current = self.active.is_some_and(|i| {
                    self.tabs[i].view.id == id && self.tabs[i].state.doc.version() == version
                });
                if current {
                    self.open_composer_completion(true);
                }
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }
}

pub(crate) fn composer_unused_revision(path: Option<&Path>) -> u64 {
    unused::revision(path)
}

/// `composer.json` problems for the editor's data diagnostics (syntax
/// errors are reported by the JSON check already).
pub(crate) fn composer_json_diagnostics(
    source: &str,
    project: Option<&Path>,
    trusted: bool,
) -> Vec<rustphp_core::Diagnostic> {
    if let Some(project) = project {
        editing::remote_schema::request_document(source, project, trusted);
    }
    let lock_state: Vec<rustphp_core::Diagnostic> = project
        .map(|root| rustphp_analysis::php::composer::inspect_composer_json(root, source))
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.diagnostic)
        .collect();
    editing::validate_with_local_schema(source, project, trusted)
        .into_iter()
        .filter(|p| !p.message.starts_with("Invalid JSON"))
        .map(|p| {
            let range = rustphp_core::TextRange::new(
                TextSize::new(p.range.start as u32),
                TextSize::new(p.range.end as u32),
            );
            match p.severity {
                editing::Severity::Error => {
                    rustphp_core::Diagnostic::error(range, "composer-json", p.message)
                }
                editing::Severity::Warning => {
                    rustphp_core::Diagnostic::warning(range, "composer-json", p.message)
                }
            }
        })
        .chain(lock_state)
        .chain(
            project
                .map(|root| unused::diagnostics(root, source))
                .unwrap_or_default(),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_docker_and_compose_composer_phars_use_remote_project_paths() {
        use rustphp_project::php::{
            ComposeMode, ComposeTarget, DockerTarget, PathMapping, PhpInterpreter, PhpTarget,
        };

        let root = PathBuf::from("/project/app");
        let docker = composer::ComposerExecutable::Interpreter {
            launcher: Arc::new(InterpreterLauncher {
                interpreter: PhpInterpreter::remote(
                    "Docker PHP",
                    PhpTarget::Docker(DockerTarget {
                        image: "php:8.3-cli".into(),
                        ..Default::default()
                    }),
                    "php",
                ),
                root: root.clone(),
            }),
            phar: Some(root.join("composer.phar")),
        };
        let (command, _) = docker.command(&root, &["install".into()]).unwrap();
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(command.get_program().to_string_lossy(), "docker");
        assert!(args.iter().any(|arg| arg == "/opt/project/composer.phar"));
        assert!(args.iter().any(|arg| arg == "/opt/project"));

        let mut interpreter = PhpInterpreter::remote(
            "Compose PHP",
            PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                mode: ComposeMode::Run,
                ..Default::default()
            }),
            "php",
        );
        interpreter
            .path_mappings
            .push(PathMapping::new(&root, "/srv/app"));
        let compose = composer::ComposerExecutable::Interpreter {
            launcher: Arc::new(InterpreterLauncher {
                interpreter,
                root: root.clone(),
            }),
            phar: Some(root.join("composer.phar")),
        };
        let (command, _) = compose.command(&root, &["validate".into()]).unwrap();
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|arg| arg == "/srv/app/composer.phar"));
        assert!(args.windows(2).any(|part| part == ["--", "php"]));
    }

    #[test]
    fn composer_launcher_refreshes_after_saved_target_changes_under_same_name() {
        use rustphp_project::php::{
            project_store_path, ComposeMode, ComposeTarget, DockerTarget, InterpreterScope,
            PathMapping, PhpInterpreter, PhpInterpreterList, PhpProjectSettings, PhpTarget,
        };

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let name = "Composer test interpreter 901";
        let mut settings = PhpProjectSettings::default();
        settings.interpreter = Some(name.into());
        settings.save(&root).unwrap();
        let mut interpreter = PhpInterpreter::remote(
            name,
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        interpreter.scope = InterpreterScope::Project;
        let path = project_store_path(&root);
        PhpInterpreterList {
            interpreters: vec![interpreter.clone()],
        }
        .save(&path)
        .unwrap();
        let mut app = IdeApp::new(Settings::default(), Some(root.clone()));
        let first = app.composer_launcher(&root).unwrap();
        interpreter.target = PhpTarget::Compose(ComposeTarget {
            service: "php".into(),
            mode: ComposeMode::Run,
            ..Default::default()
        });
        interpreter
            .path_mappings
            .push(PathMapping::new(&root, "/srv/app"));
        PhpInterpreterList {
            interpreters: vec![interpreter],
        }
        .save(&path)
        .unwrap();
        let second = app.composer_launcher(&root).unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        let command = second.command("composer", &[], &root).unwrap();
        assert_eq!(
            command.get_args().next().unwrap().to_string_lossy(),
            "compose"
        );
    }

    #[test]
    fn remote_composer_never_falls_back_to_local_on_invalid_target_or_unmapped_phar() {
        use rustphp_project::php::{DockerTarget, PhpInterpreter, PhpTarget};

        let root = PathBuf::from("/project/app");
        let invalid = InterpreterLauncher {
            interpreter: PhpInterpreter::remote(
                "Docker PHP",
                PhpTarget::Docker(DockerTarget::default()),
                "php",
            ),
            root: root.clone(),
        };
        assert!(invalid.command("composer", &[], &root).is_err());
        let valid = InterpreterLauncher {
            interpreter: PhpInterpreter::remote(
                "Docker PHP",
                PhpTarget::Docker(DockerTarget {
                    image: "php:8.3-cli".into(),
                    ..Default::default()
                }),
                "php",
            ),
            root: root.clone(),
        };
        assert!(valid
            .command("composer", &[], Path::new("/other/project"))
            .is_err());
        let composer = composer::ComposerExecutable::Interpreter {
            launcher: Arc::new(valid),
            phar: Some("/other/composer.phar".into()),
        };
        assert!(composer.command(&root, &["install".into()]).is_err());
    }

    #[test]
    fn composer_script_gutter_respects_saved_remote_choice_without_local_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let manifest = root.join("composer.json");
        std::fs::write(&manifest, "{\"scripts\":{\"test\":\"phpunit\"}}").unwrap();
        composer::ComposerSettings {
            executable: composer::ComposerChoice::Interpreter { phar: None },
            ..Default::default()
        }
        .save(&root)
        .unwrap();
        let mut settings = Settings::default();
        settings.trust_project(&root);
        let mut app = IdeApp::new(settings, Some(root.clone()));
        app.open_file(&manifest);
        let index = app.active.unwrap();
        assert!(app.composer_gutter_run(index, 0, RunMode::Run));
        assert!(app.run_panel.sessions.is_empty());
        assert!(app
            .status
            .as_ref()
            .is_some_and(|(message, _)| { message.contains("Composer not found") }));
    }

    #[test]
    fn composer_script_gutter_never_runs_on_unsupported_modes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let manifest = root.join("composer.json");
        std::fs::write(&manifest, "{\"scripts\":{\"test\":\"phpunit\"}}").unwrap();
        let mut settings = Settings::default();
        settings.trust_project(&root);
        let mut app = IdeApp::new(settings, Some(root.clone()));
        app.open_file(&manifest);
        let index = app.active.unwrap();
        for executable in [
            composer::ComposerChoice::Interpreter { phar: None },
            composer::ComposerChoice::Executable {
                path: "/nonexistent/composer".into(),
            },
        ] {
            composer::ComposerSettings {
                executable,
                ..Default::default()
            }
            .save(&root)
            .unwrap();
            for mode in [
                RunMode::Debug,
                RunMode::Profile,
                RunMode::Coverage,
                RunMode::Concurrency,
            ] {
                assert!(app.composer_gutter_run(index, 0, mode));
                assert!(app.run_panel.sessions.is_empty());
                assert!(app.status.as_ref().is_some_and(|(message, _)| {
                    message.contains(mode.label()) && message.contains("not available")
                }));
            }
        }
    }

    /// PHP trust rules: an untrusted project never runs Composer, whether
    /// from the tool window, the composer.json gutter or a run configuration.
    #[cfg(unix)]
    #[test]
    fn untrusted_projects_never_run_composer_from_any_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let marker = root.join("ran");
        let manifest = root.join("composer.json");
        std::fs::write(
            &manifest,
            "{\n  \"require\": {\"psr/log\": \"^3\"},\n  \"scripts\": {\"test\": \"phpunit\"}\n}\n",
        )
        .unwrap();
        // A project-local "composer" that would leave a marker if it ran.
        let composer = root.join("composer");
        std::fs::write(
            &composer,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&composer, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut app = IdeApp::new(Settings::default(), Some(root.clone()));
        app.safe_mode = true;
        app.composer_sync();
        app.composer_panel.settings.executable = composer::ComposerChoice::Executable {
            path: composer.clone(),
        };
        // Tool window actions.
        for action in [
            ComposerAction::Install,
            ComposerAction::Update { packages: vec![] },
        ] {
            app.composer_run(action);
        }
        // composer.json gutter: a script line and a package line.
        app.open_file(&manifest);
        let i = app.active.unwrap();
        let text = app.tabs[i].state.doc.text();
        let script_line = line_of(&text, text.find("\"test\"").unwrap());
        let package_line = line_of(&text, text.find("\"psr/log\"").unwrap());
        assert!(app.composer_gutter_run(i, script_line, RunMode::Run));
        assert!(app.composer_gutter_run(i, package_line, RunMode::Run));
        // A Composer script run configuration.
        app.launch_config(
            RunConfig::for_composer_script("test", &root, Some(&composer)),
            RunMode::Run,
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(app.run_panel.sessions.is_empty());
        assert!(!marker.exists(), "Composer ran in an untrusted project");
        let status = app
            .status
            .as_ref()
            .map(|(text, _)| text.as_str())
            .unwrap_or("");
        assert!(status.contains("Safe mode"), "{status}");
    }

    #[test]
    fn composer_json_problems_become_diagnostics() {
        let d = composer_json_diagnostics(
            r#"{"name": "Bad/Name", "require": {"a/b": "^1.0"}}"#,
            None,
            false,
        );
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].code.as_str(), "composer-json");
        assert!(composer_json_diagnostics("{", None, false).is_empty());
        assert!(is_composer_json(Some(Path::new("/p/composer.json"))));
        assert!(!is_composer_json(Some(Path::new("/p/package.json"))));
        assert_eq!(line_of("a\nb\nc", 4), 2);
    }

    #[test]
    fn trusted_composer_editor_reloads_local_schema_and_safe_mode_falls_back() {
        let root = tempfile::tempdir().unwrap();
        let schema = root.path().join("local-schema.json");
        let before = r#"{"$schema":"http://json-schema.org/draft-04/schema#","type":"object","properties":{"$schema":{"type":"string"},"local-option":{"type":"string","description":"Before edit"}}}"#;
        std::fs::write(&schema, before).unwrap();
        let file = root.path().join("composer.json");
        let source = r#"{"$schema":"local-schema.json","loc"}"#;
        std::fs::write(&file, source).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root.path());
        app.open_file(&file);
        let i = app.active.unwrap();
        let offset = source.find("loc\"").unwrap() + 3;
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
        assert!(!app.project_safe_mode());
        assert!(app.open_composer_completion(true));
        assert!(app
            .completion
            .items
            .iter()
            .any(|item| { item.label.as_str() == "local-option" && item.detail == "Before edit" }));
        let document = r#"{"$schema":"local-schema.json","local-option":42}"#;
        let mut editor = crate::editor::EditorState::new(
            rustphp_text::Document::new(document),
            Some(file.clone()),
        );
        let mut inputs = rustphp_analysis::inspections::framework_tools::Inputs {
            root: Some(root.path().to_path_buf()),
            trusted: true,
            project_revision: 1,
            ..Default::default()
        };
        editor.framework_inputs = std::sync::Arc::new(inputs.clone());
        let before_errors = editor.diagnostics();
        assert!(before_errors
            .iter()
            .any(|issue| issue.message.contains("local-option")));

        let after = before.replace(
            r#""type":"string","description":"Before edit""#,
            r#""type":"integer","description":"After edit""#,
        );
        std::fs::write(&schema, after).unwrap();
        assert!(app.open_composer_completion(true));
        assert!(app
            .completion
            .items
            .iter()
            .any(|item| { item.label.as_str() == "local-option" && item.detail == "After edit" }));
        inputs.project_revision = 2;
        editor.framework_inputs = std::sync::Arc::new(inputs.clone());
        let after_errors = editor.diagnostics();
        assert!(!after_errors
            .iter()
            .any(|issue| issue.message.contains("local-option")));

        app.safe_mode = true;
        inputs.trusted = false;
        editor.framework_inputs = std::sync::Arc::new(inputs);
        assert!(editor
            .diagnostics()
            .iter()
            .any(|issue| issue.message.contains("Trust the project")));
        app.completion.items.clear();
        app.open_composer_completion(true);
        assert!(!app
            .completion
            .items
            .iter()
            .any(|item| item.label.as_str() == "local-option"));
        assert!(
            composer_json_diagnostics(document, Some(root.path()), false)
                .iter()
                .any(|issue| issue.message.contains("Trust the project"))
        );
    }

    #[test]
    fn docker_composer_phar_runs_inside_the_mapped_project() {
        if std::env::var_os("RUSTPHP_DOCKER_COMPOSER_ACCEPTANCE").is_none() {
            return;
        }
        use rustphp_project::php::{DockerTarget, PhpInterpreter, PhpTarget};

        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let phar = root.join("composer.phar");
        std::fs::write(&phar, "<?php echo getcwd(), '|', implode('|', $argv);").unwrap();
        let executable = composer::ComposerExecutable::Interpreter {
            launcher: Arc::new(InterpreterLauncher {
                interpreter: PhpInterpreter::remote(
                    "Docker PHP",
                    PhpTarget::Docker(DockerTarget {
                        image: "php:8.3-cli".into(),
                        run_options: "--cpuset-cpus=0-9".into(),
                        ..Default::default()
                    }),
                    "php",
                ),
                root: root.clone(),
            }),
            phar: Some(phar),
        };
        let (code, stdout, stderr) = executable.run(&root, &["validate".into()]).unwrap();
        assert_eq!(code, 0, "{stderr}");
        assert!(
            stdout.starts_with("/opt/project|/opt/project/composer.phar|"),
            "{stdout}"
        );
        assert!(stdout.contains("|validate"), "{stdout}");
    }

    #[test]
    fn interpreter_launcher_runs_programs_through_php() {
        let launcher = InterpreterLauncher {
            interpreter: rustphp_project::php::PhpInterpreter::local("PHP", "/usr/bin/php"),
            root: PathBuf::from("/p"),
        };
        let cmd = launcher
            .command(
                "/usr/bin/php",
                &["composer.phar".into(), "install".into()],
                Path::new("/p"),
            )
            .unwrap();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.ends_with(&["composer.phar".to_string(), "install".to_string()]),
            "{args:?}"
        );
        let cmd = launcher
            .command("composer", &["install".into()], Path::new("/p"))
            .unwrap();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let code = args
            .iter()
            .position(|a| a == "-r")
            .map(|i| &args[i + 1])
            .unwrap();
        assert!(code.contains("proc_open(['composer', 'install']"), "{code}");
        assert_eq!(
            launcher.map_path(Path::new("/p/composer.phar")).unwrap(),
            "/p/composer.phar"
        );
    }
}

#[cfg(all(test, unix))]
mod prepared_composer_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    #[test]
    fn composer_rerun_rebuilds_current_launcher_instead_of_reusing_credential_environment() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        std::fs::write(root.join("composer.json"), "{}").unwrap();
        let first = root.join("first-composer");
        let second = root.join("second-composer");
        for (file, marker) in [(&first, "FIRST"), (&second, "SECOND")] {
            std::fs::write(file, format!("#!/bin/sh\nprintf '{marker}\\n'\n")).unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.settings.trust_project(&root);
        app.safe_mode = false;
        app.composer_sync();
        app.composer_panel.settings.executable =
            composer::ComposerChoice::Executable { path: first };
        app.composer_run(ComposerAction::Install);
        let old = app.run_panel.active.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app
            .run_panel
            .sessions
            .iter()
            .any(|session| session.id == old && session.owns_process())
        {
            assert!(Instant::now() < deadline);
            app.run_panel.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.run_panel.launcher.commands.is_empty());
        app.composer_panel.settings.executable =
            composer::ComposerChoice::Executable { path: second };
        app.rerun_session(old);
        let new = app.run_panel.active.unwrap();
        assert_ne!(old, new);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app
            .run_panel
            .sessions
            .iter()
            .any(|session| session.id == new && session.owns_process())
        {
            assert!(Instant::now() < deadline);
            app.run_panel.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        let output = app
            .run_panel
            .sessions
            .iter()
            .find(|session| session.id == new)
            .unwrap()
            .text();
        assert!(output.contains("SECOND"), "{output}");
    }
    #[test]
    fn remote_schema_refresh_never_reopens_completion_for_replaced_document() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("composer.json");
        std::fs::write(&path, "{}").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root.path());
        app.open_file(&path);
        let index = app.active.unwrap();
        let state = &app.tabs[index].state;
        app.composer_ui.schema_completion = Some((
            app.tabs[index].view.id,
            state.doc.identity(),
            state.doc.version(),
        ));
        app.composer_ui.schema_revision = 0;
        // A different document can start at the same version in the same view.
        app.tabs[index].state.doc = rustphp_text::Document::new(r#"{"nam"}"#);
        app.tabs[index]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(5))]);
        app.completion.items.clear();
        app.poll_composer_schemas(&egui::Context::default());
        assert!(app.completion.items.is_empty());
        app.safe_mode = true;
        app.poll_composer_schemas(&egui::Context::default());
        assert!(app
            .composer_ui
            .schema_documents
            .values()
            .all(|(_, _, _, trusted)| !trusted));
    }
}
