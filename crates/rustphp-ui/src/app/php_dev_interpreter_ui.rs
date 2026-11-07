//! Trusted, explicitly requested import of proven running dev containers.
use super::*;
use crate::a11y::AccessibleCombo;
use rustphp_project::php::dev_environment_runtime::{self as runtime, Candidate, DockerInspector};
use std::sync::atomic::{AtomicBool, Ordering};
#[derive(Default)]
pub(super) struct State {
    pending: Option<Pending>,
    candidates: Vec<Candidate>,
    context: String,
    message: Option<String>,
    user: String,
    selected: usize,
    published: Option<(PathBuf, String)>,
}
struct Pending {
    root: PathBuf,
    file_session: u64,
    snapshot: String,
    cancel: Arc<AtomicBool>,
    rx: crossbeam_channel::Receiver<Result<Vec<Candidate>, String>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
fn snapshot(root: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(root.to_string_lossy().as_bytes());
    for env in dev_environments::detect(root) {
        hash.update(env.config.to_string_lossy().as_bytes());
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(&env.config)
            .map_err(|_| "Cannot read development-environment configuration")?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read development-environment configuration")?;
        if bytes.len() > 1024 * 1024 {
            return Err("Development-environment configuration exceeds 1 MiB".into());
        }
        hash.update(bytes);
    }
    Ok(format!("{:x}", hash.finalize()))
}
impl IdeApp {
    pub(in crate::app) fn poll_php_dev_environment_imports(&mut self) {
        if self
            .orm_ui
            .dev_import
            .published
            .as_ref()
            .is_some_and(|(root, _)| *root != self.project_root())
        {
            self.orm_ui.dev_import.candidates.clear();
            self.orm_ui.dev_import.published = None;
        }

        let valid = self
            .orm_ui
            .dev_import
            .pending
            .as_ref()
            .is_some_and(|pending| {
                !self.project_safe_mode()
                    && pending.root == self.project_root()
                    && pending.file_session == self.file_session
            });
        if self.orm_ui.dev_import.pending.is_some() && !valid {
            self.orm_ui.dev_import.pending = None;
            self.orm_ui.dev_import.candidates.clear();
            return;
        }
        let result = self.orm_ui.dev_import.pending.as_ref().and_then(|pending| {
            match pending.rx.try_recv() {
                Ok(result) => Some(result),
                Err(crossbeam_channel::TryRecvError::Empty) => None,
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    Some(Err("Running-container discovery worker stopped".into()))
                }
            }
        });
        if let Some(result) = result {
            let pending = self.orm_ui.dev_import.pending.take().unwrap();
            if snapshot(&pending.root).as_ref() != Ok(&pending.snapshot) {
                self.orm_ui.dev_import.message = Some(
                    "Development-environment configuration changed; refresh running containers"
                        .into(),
                );
                return;
            }
            match result {
                Ok(candidates) => {
                    self.orm_ui.dev_import.published =
                        Some((pending.root.clone(), pending.snapshot.clone()));
                    self.orm_ui.dev_import.candidates = candidates;
                    self.orm_ui.dev_import.selected = 0;
                    self.orm_ui.dev_import.user = self
                        .orm_ui
                        .dev_import
                        .candidates
                        .first()
                        .and_then(|c| match &c.interpreter.target {
                            rustphp_project::php::PhpTarget::ContainerExec(target) => {
                                target.declared_user().map(str::to_string)
                            }
                            _ => None,
                        })
                        .unwrap_or_default();
                    self.orm_ui.dev_import.message = None;
                }
                Err(error) => self.orm_ui.dev_import.message = Some(error),
            }
        }
    }
    /// "Refresh running environments": inspects the running containers of the
    /// project's DDEV, Lando and Dev Container environments off the UI thread
    /// (published by [`Self::poll_php_dev_environment_imports`]).
    pub(in crate::app) fn refresh_running_dev_environments(&mut self) {
        if self.orm_ui.dev_import.context.is_empty() {
            self.orm_ui.dev_import.context = "default".into();
        }
        let root = self.project_root();
        let context = self.orm_ui.dev_import.context.trim().to_string();
        let environments = self.dev_environments();
        let work = (|| -> Result<Pending, String> {
            let snapshot = snapshot(&root)?;
            let docker = which::which("docker").map_err(|_| {
                "Docker was not found; configure the CLI before importing a running environment"
            })?;
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let (tx, rx) = crossbeam_channel::bounded(1);
            let worker_root = root.clone();
            std::thread::Builder::new()
                .name("php-dev-environments".into())
                .spawn(move || {
                    let inspector = DockerInspector {
                        docker: docker.clone(),
                    };
                    let result = runtime::discover(
                        &worker_root,
                        &environments,
                        &context,
                        &inspector,
                        &docker,
                        &worker_cancel,
                    );
                    let _ = tx.send(result);
                })
                .map_err(|_| "Cannot start running-environment discovery")?;
            Ok(Pending {
                root,
                file_session: self.file_session,
                snapshot,
                cancel,
                rx,
            })
        })();
        match work {
            Ok(work) => {
                self.orm_ui.dev_import.pending = Some(work);
                self.orm_ui.dev_import.candidates.clear();
                self.orm_ui.dev_import.message = None;
            }
            Err(error) => self.orm_ui.dev_import.message = Some(error),
        }
    }
    /// The running environments found by the last refresh.
    #[cfg(test)]
    pub(in crate::app) fn dev_environment_candidates(&self) -> &[Candidate] {
        &self.orm_ui.dev_import.candidates
    }
    /// Whether a refresh is still inspecting containers.
    #[cfg(test)]
    pub(in crate::app) fn dev_environment_refresh_pending(&self) -> bool {
        self.orm_ui.dev_import.pending.is_some()
    }
    /// The last refresh or import error shown on the page.
    #[cfg(test)]
    pub(in crate::app) fn dev_environment_message(&self) -> Option<&str> {
        self.orm_ui.dev_import.message.as_deref()
    }
    pub(super) fn php_dev_interpreter_controls(&mut self, ui: &mut egui::Ui) {
        self.poll_php_dev_environment_imports();
        if !self
            .dev_environments()
            .iter()
            .any(|env| env.kind != DevEnvironmentKind::Sail)
        {
            return;
        }
        if self.orm_ui.dev_import.context.is_empty() {
            self.orm_ui.dev_import.context = "default".into();
        }
        ui.horizontal(|ui| {
            ui.label(tr_static("Docker context:"));
            if ui
                .text_edit_singleline(&mut self.orm_ui.dev_import.context)
                .changed()
            {
                self.orm_ui.dev_import.candidates.clear();
                self.orm_ui.dev_import.published = None;
            }
        });
        ui.label(egui::RichText::new(tr_static("Imports running containers only. Start or rebuild the environment yourself before refreshing.")).color(self.theme.text_dim));
        let trusted = !self.project_safe_mode();
        if ui
            .add_enabled(
                trusted && self.orm_ui.dev_import.pending.is_none(),
                egui::Button::new(tr_static("Refresh running environments")),
            )
            .clicked()
        {
            self.refresh_running_dev_environments();
        }
        if self.orm_ui.dev_import.pending.is_some() {
            ui.label(tr_static("Inspecting running containers…"));
            if ui.button(tr_static("Cancel")).clicked() {
                self.orm_ui.dev_import.pending = None;
            }
        }
        if self.orm_ui.dev_import.pending.is_none() && self.orm_ui.dev_import.candidates.is_empty()
        {
            ui.label(tr_static(
                "No running PHP services with proven workspace mappings found.",
            ));
        }
        let mut changed = false;
        egui::ComboBox::from_id_salt("php_dev_runtime")
            .selected_text(
                self.orm_ui
                    .dev_import
                    .candidates
                    .get(self.orm_ui.dev_import.selected)
                    .map(|candidate| candidate.interpreter.name.as_str())
                    .unwrap_or(tr_static("Choose a running PHP service")),
            )
            .show_ui(ui, |ui| {
                for (index, candidate) in self.orm_ui.dev_import.candidates.iter().enumerate() {
                    changed |= ui
                        .selectable_value(
                            &mut self.orm_ui.dev_import.selected,
                            index,
                            &candidate.interpreter.name,
                        )
                        .changed();
                }
            })
            .combo_named(tr_static("Choose a running PHP service"));
        if changed {
            self.orm_ui.dev_import.user = self
                .orm_ui
                .dev_import
                .candidates
                .get(self.orm_ui.dev_import.selected)
                .and_then(|c| match &c.interpreter.target {
                    rustphp_project::php::PhpTarget::ContainerExec(target) => {
                        target.declared_user().map(str::to_string)
                    }
                    _ => None,
                })
                .unwrap_or_default();
        }
        if let Some(candidate) = self
            .orm_ui
            .dev_import
            .candidates
            .get(self.orm_ui.dev_import.selected)
        {
            for mapping in &candidate.interpreter.path_mappings {
                ui.monospace(format!("{} → {}", mapping.local.display(), mapping.remote));
            }
            ui.horizontal(|ui| {
                ui.label(tr_static("Execution user (blank uses container default):"));
                ui.text_edit_singleline(&mut self.orm_ui.dev_import.user);
            });
            if ui
                .add_enabled(
                    trusted,
                    egui::Button::new(tr_static("Use selected environment interpreter")),
                )
                .clicked()
            {
                let candidate = candidate.clone();
                let user = self.orm_ui.dev_import.user.clone();
                match self.install_dev_interpreter(candidate, user) {
                    Ok(message) => {
                        self.set_status(message);
                        self.settings_ui.php.ensure_loaded(None);
                        let root = self.project_root();
                        self.settings_ui.php.ensure_loaded(Some(&root));
                        self.reset_php_framework_extensions();
                    }
                    Err(error) => self.orm_ui.dev_import.message = Some(error),
                }
            }
        }
        if let Some(message) = &self.orm_ui.dev_import.message {
            ui.label(message);
        }
    }
    pub(in crate::app) fn install_dev_interpreter(
        &mut self,
        mut candidate: Candidate,
        user: String,
    ) -> Result<String, String> {
        if self.project_safe_mode() {
            return Err("Trust the project before selecting its execution environment".into());
        }
        let root = self.project_root();
        if !self
            .orm_ui
            .dev_import
            .published
            .as_ref()
            .is_some_and(|(project, key)| *project == root && snapshot(&root).as_ref() == Ok(key))
        {
            return Err(
                "Development-environment configuration changed; refresh running containers".into(),
            );
        }
        // Selecting a stale row cannot silently import settings from another project.
        let environments = self.dev_environments();
        if !environments
            .iter()
            .any(|env| env.kind == candidate.environment)
        {
            return Err("Development environment changed; refresh running containers".into());
        }
        let rustphp_project::php::PhpTarget::ContainerExec(target) =
            &mut candidate.interpreter.target
        else {
            return Err("Not a running-container interpreter".into());
        };
        target.set_declared_user(&user);
        candidate.interpreter.validate()?;
        let mut registry = rustphp_project::php::PhpInterpreters::load(Some(&root));
        let base = candidate.interpreter.name.clone();
        let mut number = 2;
        while registry.interpreters.iter().any(|entry| {
            entry.name == candidate.interpreter.name && entry.target != candidate.interpreter.target
        }) {
            candidate.interpreter.name = format!("{base} ({number})");
            number += 1;
        }
        registry
            .interpreters
            .retain(|entry| entry.name != candidate.interpreter.name);
        let name = candidate.interpreter.name.clone();
        registry.interpreters.push(candidate.interpreter);
        rustphp_project::php::model::PhpInterpreterList {
            interpreters: registry
                .interpreters
                .into_iter()
                .filter(|entry| entry.scope == rustphp_project::php::InterpreterScope::Project)
                .collect(),
        }
        .save(&rustphp_project::php::model::project_store_path(&root))
        .map_err(|_| "Cannot save project container interpreter")?;
        let mut settings = rustphp_project::php::PhpProjectSettings::load(&root);
        settings.interpreter = Some(name.clone());
        settings
            .save(&root)
            .map_err(|_| "Cannot select project container interpreter")?;
        Ok(format!("CLI interpreter set to {name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidate(root: &Path) -> Candidate {
        let target = rustphp_project::php::ContainerExecTarget {
            container_id: "a".repeat(64),
            context: "default".into(),
            daemon_host: "unix:///socket".into(),
            docker: None,
            user: None,
            workspace_root: "/app".into(),
            workspace_local: root.into(),
            control_php: "php".into(),
            devcontainer_environment: None,
        };
        let mut interpreter = rustphp_project::php::PhpInterpreter::remote(
            "DDEV PHP (web)",
            rustphp_project::php::PhpTarget::ContainerExec(target),
            "php",
        );
        interpreter.scope = rustphp_project::php::InterpreterScope::Project;
        interpreter.path_mappings = vec![rustphp_project::php::PathMapping::new(root, "/app")];
        Candidate {
            environment: DevEnvironmentKind::Ddev,
            service: "web".into(),
            interpreter,
        }
    }
    #[test]
    fn selecting_proven_identity_persists_project_target_and_refuses_stale_or_untrusted_selection()
    {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".ddev")).unwrap();
        std::fs::write(
            dir.path().join(".ddev/config.yaml"),
            "name: fixture\nphp_version: '8.4'\n",
        )
        .unwrap();
        let mut app = crate::app::php_run_ui::tests::app_with_project(dir.path());
        app.orm_ui.dev_import.published = Some((dir.path().into(), snapshot(dir.path()).unwrap()));
        app.install_dev_interpreter(candidate(dir.path()), "1000:1000".into())
            .unwrap();
        let selected = rustphp_project::php::PhpProjectSettings::load(dir.path())
            .interpreter
            .unwrap();
        let registry = rustphp_project::php::PhpInterpreters::load(Some(dir.path()));
        let interpreter = registry.find(&selected).unwrap();
        let rustphp_project::php::PhpTarget::ContainerExec(target) = &interpreter.target else {
            panic!("container target")
        };
        assert_eq!(target.container_id, "a".repeat(64));
        assert_eq!(target.user.as_deref(), Some("1000:1000"));
        std::fs::write(dir.path().join(".ddev/config.yaml"), "name: changed\n").unwrap();
        assert!(app
            .install_dev_interpreter(candidate(dir.path()), String::new())
            .is_err());
        app.safe_mode = true;
        assert!(app
            .install_dev_interpreter(candidate(dir.path()), String::new())
            .is_err());
    }
    #[test]
    fn trust_loss_and_project_switch_cancel_pending_metadata_owner() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::php_run_ui::tests::app_with_project(dir.path());
        let cancel = Arc::new(AtomicBool::new(false));
        let (_, rx) = crossbeam_channel::bounded(1);
        app.orm_ui.dev_import.pending = Some(Pending {
            root: dir.path().into(),
            file_session: app.file_session,
            snapshot: String::new(),
            cancel: cancel.clone(),
            rx,
        });
        app.safe_mode = true;
        app.poll_php_dev_environment_imports();
        assert!(cancel.load(Ordering::Acquire));
        assert!(app.orm_ui.dev_import.pending.is_none());
    }
}
