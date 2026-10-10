//! New Project wizard, after its files are written: create the project's virtual
//! environment (venv or uv, optionally inheriting global site-packages), install
//! `requirements.txt` into it with the output in the Python Packages tool window,
//! create the Django project with that environment (`python -m django
//! startproject`), and finally select the environment as the project interpreter.

use std::collections::VecDeque;

use super::project_dialogs::ProjectKind;
use super::*;

/// Tool that creates the project environment.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum EnvTool {
    /// `python -m venv`.
    Venv,
    /// `uv venv --seed` (pip included, so requirements install the same way).
    Uv,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    CreateEnv { tool: EnvTool, inherit_site_packages: bool },
    InstallRequirements,
    /// `python -m django startproject <name> .` (a minimal skeleton when that fails).
    DjangoProject { name: String },
    SelectEnv,
}

enum Running {
    /// A background command: `Err` carries the message to show.
    Command(Step, crossbeam_channel::Receiver<Result<(), String>>),
    /// `pip install -r requirements.txt`, run by the Python Packages tool window.
    Pip,
}

pub(super) struct ProjectSetup {
    pub root: PathBuf,
    /// Interpreter the environment is created from (or the project interpreter without one).
    base: PathBuf,
    steps: VecDeque<Step>,
    running: Option<Running>,
    env_ok: bool,
    /// Editors to open once everything is in place.
    open_when_done: Vec<PathBuf>,
    problems: Vec<String>,
    /// Steps that failed (they pick the links of the notification).
    failed: Vec<Step>,
}

impl ProjectSetup {
    pub fn new(root: PathBuf, base: PathBuf, steps: Vec<Step>, open_when_done: Vec<PathBuf>) -> Self {
        Self { root, base, steps: steps.into(), running: None, env_ok: false, open_when_done, problems: Vec::new(), failed: Vec::new() }
    }

    /// The setup waits for its `pip install -r requirements.txt` (it reports a
    /// failure of that task itself).
    pub fn waits_for_pip(&self) -> bool {
        matches!(self.running, Some(Running::Pip))
    }
}

/// Links of the notification about a setup that had problems.
fn setup_problem_actions(root: &Path, env_ok: bool, failed: &[Step]) -> Vec<(String, crate::notifications::NotificationAction)> {
    use crate::notifications::NotificationAction;
    let mut actions = Vec::new();
    if failed.iter().any(|s| matches!(s, Step::CreateEnv { .. })) {
        actions.push(("Configure Python Interpreter…".to_string(), NotificationAction::OpenSettings("interpreter")));
    }
    if env_ok && failed.contains(&Step::InstallRequirements) {
        actions.push(("Install Requirements".to_string(), NotificationAction::InstallRequirements(root.join("requirements.txt"))));
        actions.push(("Show Python Packages".to_string(), NotificationAction::ShowToolWindow("Python Packages")));
    }
    actions
}

/// The setup steps for a new project.
pub(super) fn plan(kind: ProjectKind, create_env: bool, tool: EnvTool, inherit_site_packages: bool, has_requirements: bool, django_name: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    if create_env {
        steps.push(Step::CreateEnv { tool, inherit_site_packages });
        if has_requirements {
            steps.push(Step::InstallRequirements);
        }
    }
    if kind == ProjectKind::Django {
        steps.push(Step::DjangoProject { name: django_name.to_string() });
    }
    if create_env {
        steps.push(Step::SelectEnv);
    }
    steps
}

/// `<root>/.venv`'s interpreter.
pub(super) fn venv_python(root: &Path) -> PathBuf {
    root.join(".venv").join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" })
}

/// Program and arguments that create `target` from `base`.
pub(super) fn env_command(tool: EnvTool, base: &Path, target: &Path, inherit_site_packages: bool, uv: Option<&Path>) -> (PathBuf, Vec<String>) {
    let mut args: Vec<String> = Vec::new();
    let program = match (tool, uv) {
        (EnvTool::Uv, Some(uv)) => {
            args.extend(["venv".to_string(), "--seed".into(), "--python".into(), base.display().to_string()]);
            uv.to_path_buf()
        }
        _ => {
            args.extend(["-m".to_string(), "venv".into()]);
            base.to_path_buf()
        }
    };
    if inherit_site_packages {
        args.push("--system-site-packages".into());
    }
    args.push(target.display().to_string());
    (program, args)
}

/// A valid Django project (package) name derived from the project name.
pub(super) fn django_project_name(name: &str) -> String {
    let n: String = name.trim().chars().map(|c| if c == '-' || c == ' ' || c == '.' { '_' } else { c }).filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if n.is_empty() || n.starts_with(|c: char| c.is_ascii_digit()) || matches!(n.as_str(), "django" | "test" | "site") {
        "mysite".into()
    } else {
        n
    }
}

/// An executable on `PATH` (absolute entries only, so nothing project-relative).
pub(super) fn find_on_path(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).filter(|d| d.is_absolute()).map(|d| d.join(&exe)).find(|p| p.is_file())
}

fn run_command(program: &Path, args: &[String], cwd: &Path) -> Result<(), String> {
    match std::process::Command::new(program).args(args).current_dir(cwd).stdin(std::process::Stdio::null()).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Err(if err.is_empty() { format!("{} exited with {}", program.display(), o.status) } else { err })
        }
        Err(e) => Err(format!("cannot run {}: {e}", program.display())),
    }
}

/// A runnable Django project without Django's own `startproject` (no Django yet).
pub(super) fn write_django_skeleton(root: &Path, name: &str) -> std::io::Result<()> {
    let pkg = root.join(name);
    std::fs::create_dir_all(&pkg)?;
    std::fs::create_dir_all(root.join("templates"))?;
    let files: [(PathBuf, &str); 6] = [
        (root.join("manage.py"), DJANGO_MANAGE),
        (pkg.join("__init__.py"), ""),
        (pkg.join("settings.py"), DJANGO_SETTINGS),
        (pkg.join("urls.py"), DJANGO_URLS),
        (pkg.join("wsgi.py"), DJANGO_WSGI),
        (pkg.join("asgi.py"), DJANGO_ASGI),
    ];
    for (path, text) in files {
        if !path.exists() {
            std::fs::write(path, text.replace("{name}", name))?;
        }
    }
    Ok(())
}

const DJANGO_MANAGE: &str = r#"#!/usr/bin/env python
"""Django's command-line utility for administrative tasks."""
import os
import sys


def main():
    os.environ.setdefault("DJANGO_SETTINGS_MODULE", "{name}.settings")
    from django.core.management import execute_from_command_line

    execute_from_command_line(sys.argv)


if __name__ == "__main__":
    main()
"#;

const DJANGO_SETTINGS: &str = r#"from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent

SECRET_KEY = "django-insecure-change-me"
DEBUG = True
ALLOWED_HOSTS: list[str] = []

INSTALLED_APPS = [
    "django.contrib.admin",
    "django.contrib.auth",
    "django.contrib.contenttypes",
    "django.contrib.sessions",
    "django.contrib.messages",
    "django.contrib.staticfiles",
]

MIDDLEWARE = [
    "django.middleware.security.SecurityMiddleware",
    "django.contrib.sessions.middleware.SessionMiddleware",
    "django.middleware.common.CommonMiddleware",
    "django.middleware.csrf.CsrfViewMiddleware",
    "django.contrib.auth.middleware.AuthenticationMiddleware",
    "django.contrib.messages.middleware.MessageMiddleware",
    "django.middleware.clickjacking.XFrameOptionsMiddleware",
]

ROOT_URLCONF = "{name}.urls"

TEMPLATES = [
    {
        "BACKEND": "django.template.backends.django.DjangoTemplates",
        "DIRS": [BASE_DIR / "templates"],
        "APP_DIRS": True,
        "OPTIONS": {
            "context_processors": [
                "django.template.context_processors.request",
                "django.contrib.auth.context_processors.auth",
                "django.contrib.messages.context_processors.messages",
            ],
        },
    },
]

WSGI_APPLICATION = "{name}.wsgi.application"

DATABASES = {
    "default": {
        "ENGINE": "django.db.backends.sqlite3",
        "NAME": BASE_DIR / "db.sqlite3",
    }
}

LANGUAGE_CODE = "en-us"
TIME_ZONE = "UTC"
USE_I18N = True
USE_TZ = True

STATIC_URL = "static/"
DEFAULT_AUTO_FIELD = "django.db.models.BigAutoField"
"#;

const DJANGO_URLS: &str = r#"from django.contrib import admin
from django.http import HttpResponse
from django.urls import path


def index(request):
    return HttpResponse("Hello from Django!")


urlpatterns = [
    path("admin/", admin.site.urls),
    path("", index),
]
"#;

const DJANGO_WSGI: &str = r#"import os

from django.core.wsgi import get_wsgi_application

os.environ.setdefault("DJANGO_SETTINGS_MODULE", "{name}.settings")

application = get_wsgi_application()
"#;

const DJANGO_ASGI: &str = r#"import os

from django.core.asgi import get_asgi_application

os.environ.setdefault("DJANGO_SETTINGS_MODULE", "{name}.settings")

application = get_asgi_application()
"#;

impl IdeApp {
    /// Advances the New Project setup; called every frame.
    pub(super) fn poll_pending_venv(&mut self, ctx: &egui::Context) {
        let Some(mut setup) = self.pending_venv.take() else { return };
        loop {
            match setup.running.take() {
                Some(Running::Command(step, rx)) => match rx.try_recv() {
                    Ok(res) => self.finish_setup_step(&mut setup, &step, res),
                    Err(crossbeam_channel::TryRecvError::Empty) => {
                        setup.running = Some(Running::Command(step, rx));
                        break;
                    }
                    Err(crossbeam_channel::TryRecvError::Disconnected) => self.finish_setup_step(&mut setup, &step, Err("the setup step stopped unexpectedly".into())),
                },
                Some(Running::Pip) => match self.packages_panel.take_finished() {
                    Some(code) => {
                        // The pip output's last lines go into the setup's notification.
                        let detail = self.packages_panel.take_failure().map(|(_, d)| d).filter(|d| !d.trim().is_empty());
                        let res = match (code, detail) {
                            (Some(0), _) => Ok(()),
                            (_, Some(d)) => Err(format!("Installing the requirements failed:\n{d}")),
                            (_, None) => Err("Installing the requirements failed (see the Python Packages tool window)".to_string()),
                        };
                        self.finish_setup_step(&mut setup, &Step::InstallRequirements, res);
                    }
                    None => {
                        setup.running = Some(Running::Pip);
                        break;
                    }
                },
                None => {
                    let Some(step) = setup.steps.pop_front() else {
                        self.finish_setup(&setup);
                        return;
                    };
                    if step == Step::InstallRequirements && self.packages_panel.is_running() {
                        // The Python Packages tool window runs one pip at a time.
                        setup.steps.push_front(step);
                        break;
                    }
                    self.start_setup_step(&mut setup, step);
                }
            }
        }
        self.pending_venv = Some(setup);
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    fn start_setup_step(&mut self, setup: &mut ProjectSetup, step: Step) {
        let root = setup.root.clone();
        match &step {
            Step::CreateEnv { tool, inherit_site_packages } => {
                let uv = if *tool == EnvTool::Uv { find_on_path("uv") } else { None };
                let (program, args) = env_command(*tool, &setup.base, &root.join(".venv"), *inherit_site_packages, uv.as_deref());
                self.set_status(format!("Creating virtual environment ({})…", if uv.is_some() { "uv" } else { "venv" }));
                setup.running = Some(Running::Command(step.clone(), spawn_step(move || run_command(&program, &args, &root))));
            }
            Step::InstallRequirements => {
                if !setup.env_ok {
                    return;
                }
                match rustpy_packages::install_requirements_with(&venv_python(&root), &root.join("requirements.txt"), &[]) {
                    Ok(task) => {
                        self.packages_panel.adopt_task(task);
                        self.bottom = Some(BottomTool::Packages);
                        self.set_status("Installing requirements into .venv…");
                        setup.running = Some(Running::Pip);
                    }
                    Err(e) => {
                        setup.problems.push(format!("Cannot install requirements: {e}"));
                        setup.failed.push(Step::InstallRequirements);
                    }
                }
            }
            Step::DjangoProject { name } => {
                let python = if setup.env_ok { venv_python(&root) } else { setup.base.clone() };
                let name = name.clone();
                self.set_status("Creating the Django project…");
                setup.running = Some(Running::Command(
                    step.clone(),
                    spawn_step(move || {
                        let args = vec!["-m".to_string(), "django".into(), "startproject".into(), name.clone(), ".".into()];
                        match run_command(&python, &args, &root) {
                            Ok(()) => Ok(()),
                            Err(e) => {
                                log::info!("django startproject failed ({e}); writing a skeleton");
                                write_django_skeleton(&root, &name).map_err(|e| format!("Cannot create the Django project: {e}"))?;
                                Err(format!("Django is not installed in {}: created a project skeleton (install Django, then run manage.py)", python.display()))
                            }
                        }
                    }),
                ));
            }
            Step::SelectEnv => {
                if setup.env_ok {
                    let mut ws = Workspace::load(&root);
                    ws.interpreter = Some(venv_python(&root));
                    let _ = ws.save(&root);
                    if self.project.as_ref().is_some_and(|p| p.root == root) {
                        self.rediscover_interpreters();
                    }
                }
            }
        }
    }

    fn finish_setup_step(&mut self, setup: &mut ProjectSetup, step: &Step, res: Result<(), String>) {
        match (step, res) {
            (Step::CreateEnv { .. }, Ok(())) => {
                setup.env_ok = true;
                self.set_status(format!("Virtual environment created in {}", setup.root.join(".venv").display()));
            }
            (Step::CreateEnv { .. }, Err(e)) => {
                setup.problems.push(format!("Creating the virtual environment failed: {e}"));
                setup.failed.push(step.clone());
                setup.steps.retain(|s| matches!(s, Step::DjangoProject { .. }));
            }
            (_, Ok(())) => {}
            (_, Err(e)) => {
                setup.problems.push(e);
                setup.failed.push(step.clone());
            }
        }
    }

    fn finish_setup(&mut self, setup: &ProjectSetup) {
        let here = self.project.as_ref().is_some_and(|p| p.root == setup.root);
        if here {
            if let Some(p) = &mut self.project {
                p.tree.invalidate_all();
            }
            for f in &setup.open_when_done {
                if f.is_file() {
                    self.open_file(f);
                }
            }
        }
        if setup.problems.is_empty() {
            self.set_status(format!("Project {} is ready", setup.root.display()));
        } else {
            // A failed environment or requirements install is an error; a Django
            // skeleton written instead of `startproject` only a warning.
            let serious = setup.failed.iter().any(|s| matches!(s, Step::CreateEnv { .. } | Step::InstallRequirements));
            let kind = if serious { crate::notifications::NotificationKind::Error } else { crate::notifications::NotificationKind::Warning };
            let name = setup.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| setup.root.display().to_string());
            let actions = setup_problem_actions(&setup.root, setup.env_ok, &setup.failed);
            self.notify(kind, "Project Setup", format!("Project {name} was set up with problems"), setup.problems.join("\n"), actions);
        }
    }
}

fn spawn_step(f: impl FnOnce() -> Result<(), String> + Send + 'static) -> crossbeam_channel::Receiver<Result<(), String>> {
    let (tx, rx) = crossbeam_channel::unbounded();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_install_and_django_with_the_new_environment() {
        let flask = plan(ProjectKind::Flask, true, EnvTool::Venv, false, true, "x");
        assert_eq!(flask, vec![Step::CreateEnv { tool: EnvTool::Venv, inherit_site_packages: false }, Step::InstallRequirements, Step::SelectEnv]);
        let django = plan(ProjectKind::Django, true, EnvTool::Uv, true, true, "site1");
        assert_eq!(django, vec![Step::CreateEnv { tool: EnvTool::Uv, inherit_site_packages: true }, Step::InstallRequirements, Step::DjangoProject { name: "site1".into() }, Step::SelectEnv]);
        // Custom interpreter: nothing is installed into it, Django uses it as is.
        assert_eq!(plan(ProjectKind::Django, false, EnvTool::Venv, false, true, "s"), vec![Step::DjangoProject { name: "s".into() }]);
        assert_eq!(plan(ProjectKind::Pure, true, EnvTool::Venv, false, false, "p"), vec![Step::CreateEnv { tool: EnvTool::Venv, inherit_site_packages: false }, Step::SelectEnv]);
        assert!(plan(ProjectKind::Pure, false, EnvTool::Venv, false, false, "p").is_empty());
    }

    #[test]
    fn environment_commands() {
        let base = Path::new("/usr/bin/python3");
        let target = Path::new("/p/.venv");
        let (prog, args) = env_command(EnvTool::Venv, base, target, false, None);
        assert_eq!(prog, base);
        assert_eq!(args, vec!["-m", "venv", "/p/.venv"]);
        let (_, args) = env_command(EnvTool::Venv, base, target, true, None);
        assert_eq!(args, vec!["-m", "venv", "--system-site-packages", "/p/.venv"]);
        let (prog, args) = env_command(EnvTool::Uv, base, target, true, Some(Path::new("/bin/uv")));
        assert_eq!(prog, Path::new("/bin/uv"));
        assert_eq!(args, vec!["venv", "--seed", "--python", "/usr/bin/python3", "--system-site-packages", "/p/.venv"]);
        // uv requested but not found: plain venv.
        assert_eq!(env_command(EnvTool::Uv, base, target, false, None).0, base);
    }

    #[test]
    fn setup_problems_offer_the_fitting_links() {
        use crate::notifications::NotificationAction;
        let root = Path::new("/p");
        let env = Step::CreateEnv { tool: EnvTool::Venv, inherit_site_packages: false };
        let labels = |actions: Vec<(String, NotificationAction)>| actions.into_iter().map(|(l, _)| l).collect::<Vec<_>>();
        assert_eq!(labels(setup_problem_actions(root, false, std::slice::from_ref(&env))), vec!["Configure Python Interpreter…"]);
        let pip = setup_problem_actions(root, true, &[Step::InstallRequirements]);
        assert_eq!(pip[0].1, NotificationAction::InstallRequirements(root.join("requirements.txt")), "retry installing into the new environment");
        assert_eq!(labels(pip), vec!["Install Requirements", "Show Python Packages"]);
        assert!(setup_problem_actions(root, true, &[Step::DjangoProject { name: "s".into() }]).is_empty());
        let mut setup = ProjectSetup::new(root.to_path_buf(), PathBuf::from("python3"), vec![Step::InstallRequirements], Vec::new());
        assert!(!setup.waits_for_pip());
        setup.running = Some(Running::Pip);
        assert!(setup.waits_for_pip(), "a failing pip is reported by the setup, not twice");
    }

    #[test]
    fn django_names() {
        assert_eq!(django_project_name("my-site"), "my_site");
        assert_eq!(django_project_name("pythonProject"), "pythonProject");
        assert_eq!(django_project_name("1st"), "mysite");
        assert_eq!(django_project_name("django"), "mysite");
        assert_eq!(django_project_name("  "), "mysite");
    }

    #[test]
    fn django_skeleton_is_complete() {
        let root = std::env::temp_dir().join(format!("rustpy-django-skel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        write_django_skeleton(&root, "site1").unwrap();
        for f in ["manage.py", "site1/__init__.py", "site1/settings.py", "site1/urls.py", "site1/wsgi.py", "site1/asgi.py"] {
            assert!(root.join(f).is_file(), "{f}");
        }
        assert!(root.join("templates").is_dir());
        let settings = std::fs::read_to_string(root.join("site1/settings.py")).unwrap();
        assert!(settings.contains("ROOT_URLCONF = \"site1.urls\"") && settings.contains("MIDDLEWARE") && settings.contains("WSGI_APPLICATION = \"site1.wsgi.application\""));
        std::fs::remove_dir_all(root).ok();
    }
}
