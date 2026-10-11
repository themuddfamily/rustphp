//! UI adapter for project-owned setup planning and progression. Package output,
//! notifications, editor opening and selecting the current project remain here.

use super::*;
pub(super) use rustpy_project::setup::{django_project_name, find_on_path, plan, EnvTool, Step};
use rustpy_project::setup::{CommandTask, Setup, SetupAction, SetupError, SetupEvent};

enum Running {
    Command(CommandTask),
    Pip,
}

pub(super) struct ProjectSetup {
    service: Setup,
    running: Option<Running>,
    open_when_done: Vec<PathBuf>,
}

impl ProjectSetup {
    pub fn new(
        root: PathBuf,
        base: PathBuf,
        steps: Vec<Step>,
        open_when_done: Vec<PathBuf>,
    ) -> Self {
        Self {
            service: Setup::new(root, base, steps),
            running: None,
            open_when_done,
        }
    }
    pub fn waits_for_pip(&self) -> bool {
        self.service.waits_for_pip()
    }
}

/// Notification presentation stays in the UI; failure policy belongs to Setup.
fn setup_problem_actions(
    root: &Path,
    env_ok: bool,
    failed: &[Step],
) -> Vec<(String, crate::notifications::NotificationAction)> {
    use crate::notifications::NotificationAction;
    let mut actions = Vec::new();
    if failed.iter().any(|s| matches!(s, Step::CreateEnv { .. })) {
        actions.push((
            "Configure Python Interpreter…".to_string(),
            NotificationAction::OpenSettings("interpreter"),
        ));
    }
    if env_ok && failed.contains(&Step::InstallRequirements) {
        actions.push((
            "Install Requirements".to_string(),
            NotificationAction::InstallRequirements(root.join("requirements.txt")),
        ));
        actions.push((
            "Show Python Packages".to_string(),
            NotificationAction::ShowToolWindow("Python Packages"),
        ));
    }
    actions
}

impl IdeApp {
    pub(super) fn poll_pending_venv(&mut self, ctx: &egui::Context) {
        let Some(mut setup) = self.pending_venv.take() else {
            return;
        };
        loop {
            match setup.running.take() {
                Some(Running::Command(task)) => match task.poll() {
                    Some(result) => setup.service.complete(result),
                    None => {
                        setup.running = Some(Running::Command(task));
                        break;
                    }
                },
                Some(Running::Pip) => match self.packages_panel.take_finished() {
                    Some(code) => {
                        let detail = self
                            .packages_panel
                            .take_failure()
                            .map(|(_, d)| d)
                            .filter(|d| !d.trim().is_empty());
                        let result = match (code, detail) {
                            (Some(0), _) => Ok(()),
                            (_, Some(d)) => Err(SetupError::Failed(format!("Installing the requirements failed:\n{d}"))),
                            (_, None) => Err(SetupError::Failed("Installing the requirements failed (see the Python Packages tool window)".into())),
                        };
                        setup.service.complete(result);
                    }
                    None => {
                        setup.running = Some(Running::Pip);
                        break;
                    }
                },
                None => {
                    let uv = find_on_path("uv");
                    let Some(action) = setup
                        .service
                        .next_action(self.packages_panel.is_running(), uv.as_deref())
                    else {
                        break;
                    };
                    match action {
                        SetupAction::Command { step, command } => {
                            match step {
                                Step::CreateEnv { tool, .. } => self.set_status(format!(
                                    "Creating virtual environment ({})…",
                                    if tool == EnvTool::Uv && uv.is_some() {
                                        "uv"
                                    } else {
                                        "venv"
                                    }
                                )),
                                Step::DjangoProject { .. } => {
                                    self.set_status("Creating the Django project…")
                                }
                                _ => {}
                            }
                            setup.running = Some(Running::Command(CommandTask::spawn(
                                command,
                                setup.service.command_token(),
                            )));
                        }
                        SetupAction::InstallRequirements {
                            interpreter,
                            requirements,
                        } => {
                            match rustpy_packages::install_requirements_with(
                                &interpreter,
                                &requirements,
                                &[],
                            ) {
                                Ok(task) => {
                                    self.packages_panel.adopt_task(task);
                                    self.bottom = Some(BottomTool::Packages);
                                    self.set_status("Installing requirements into .venv…");
                                    setup.running = Some(Running::Pip);
                                }
                                Err(error) => setup.service.complete(Err(SetupError::Failed(
                                    format!("Cannot install requirements: {error}"),
                                ))),
                            }
                        }
                        SetupAction::SelectEnvironment { interpreter } => {
                            let root = &setup.service.root;
                            let mut workspace = Workspace::load(root);
                            workspace.interpreter = Some(interpreter);
                            let _ = workspace.save(root);
                            if self.project.as_ref().is_some_and(|p| &p.root == root) {
                                self.rediscover_interpreters();
                            }
                            setup.service.complete(Ok(()));
                        }
                        SetupAction::Finished => {
                            self.finish_setup(&setup);
                            return;
                        }
                    }
                }
            }
            for event in setup.service.take_events() {
                if matches!(
                    event,
                    SetupEvent::StepFinished {
                        step: Step::CreateEnv { .. },
                        result: Ok(())
                    }
                ) {
                    self.set_status(format!(
                        "Virtual environment created in {}",
                        setup.service.root.join(".venv").display()
                    ));
                }
            }
        }
        self.pending_venv = Some(setup);
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    fn finish_setup(&mut self, setup: &ProjectSetup) {
        let service = &setup.service;
        if self
            .project
            .as_ref()
            .is_some_and(|p| p.root == service.root)
        {
            if let Some(p) = &mut self.project {
                p.tree.invalidate_all();
            }
            for file in &setup.open_when_done {
                if file.is_file() {
                    self.open_file(file);
                }
            }
        }
        if service.problems.is_empty() {
            self.set_status(format!("Project {} is ready", service.root.display()));
        } else {
            let serious = service
                .failed
                .iter()
                .any(|s| matches!(s, Step::CreateEnv { .. } | Step::InstallRequirements));
            let kind = if serious {
                crate::notifications::NotificationKind::Error
            } else {
                crate::notifications::NotificationKind::Warning
            };
            let name = service
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| service.root.display().to_string());
            self.notify(
                kind,
                "Project Setup",
                format!("Project {name} was set up with problems"),
                service.problems.join("\n"),
                setup_problem_actions(&service.root, service.env_ok, &service.failed),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_problems_offer_the_fitting_links() {
        use crate::notifications::NotificationAction;
        let root = Path::new("/p");
        let env = Step::CreateEnv {
            tool: EnvTool::Venv,
            inherit_site_packages: false,
        };
        let labels = |actions: Vec<(String, NotificationAction)>| {
            actions.into_iter().map(|(l, _)| l).collect::<Vec<_>>()
        };
        assert_eq!(
            labels(setup_problem_actions(
                root,
                false,
                std::slice::from_ref(&env)
            )),
            vec!["Configure Python Interpreter…"]
        );
        let pip = setup_problem_actions(root, true, &[Step::InstallRequirements]);
        assert_eq!(
            pip[0].1,
            NotificationAction::InstallRequirements(root.join("requirements.txt")),
            "retry installing into the new environment"
        );
        assert_eq!(
            labels(pip),
            vec!["Install Requirements", "Show Python Packages"]
        );
        assert!(
            setup_problem_actions(root, true, &[Step::DjangoProject { name: "s".into() }])
                .is_empty()
        );
        let mut setup = ProjectSetup::new(
            root.to_path_buf(),
            PathBuf::from("python3"),
            vec![Step::InstallRequirements],
            Vec::new(),
        );
        assert!(!setup.waits_for_pip());
        setup.service.env_ok = true;
        assert!(matches!(
            setup.service.next_action(false, None),
            Some(SetupAction::InstallRequirements { .. })
        ));
        assert!(
            setup.waits_for_pip(),
            "a failing pip is reported by the setup, not twice"
        );
    }
    #[cfg(unix)]
    #[test]
    fn settings_environment_completion_does_not_select_another_projects_interpreter() {
        let original = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut app = IdeApp::new(Settings::default(), None);
        let root = other.path().to_path_buf();
        app.project = Some(Project {
            root: root.clone(),
            tree: ProjectTree::new(root.clone()),
            analysis: Arc::new(Analysis::for_project(&root)),
            run_configs: RunConfigStore::default(),
            interpreters: Vec::new(),
            interpreter: None,
            interpreter_rx: None,
            git: None,
            git_refreshed: -100.0,
            git_branch: None,
        });
        let target = original.path().join(".venv");
        let mut service = Setup::new(
            original.path().into(),
            PathBuf::from("/bin/true"),
            plan(
                rustpy_project::setup::ProjectKind::Pure,
                true,
                EnvTool::Venv,
                false,
                false,
                "",
            ),
        );
        let Some(SetupAction::Command { command, .. }) = service.next_action(false, None) else {
            panic!("environment command");
        };
        let task = CommandTask::spawn(command, service.command_token());
        app.settings_ui.venv_rx = Some((target.clone(), service, task));
        let context = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.settings_ui.venv_rx.is_some() && std::time::Instant::now() < deadline {
            app.poll_interpreter_venv(&context);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.settings_ui.venv_rx.is_none());
        assert!(app.project.as_ref().unwrap().interpreter.is_none());
        assert!(app.project.as_ref().unwrap().interpreters.is_empty());
        assert_eq!(
            app.settings_ui.venv_status.as_deref(),
            Some("Virtual environment created")
        );
        assert!(app
            .status
            .as_ref()
            .unwrap()
            .0
            .contains(&target.display().to_string()));
    }
}
