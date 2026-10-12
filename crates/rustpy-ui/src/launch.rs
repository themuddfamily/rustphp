//! Starting the IDE from the command line (roadmap §8 "Command-line
//! launcher"): `rustpy [--line N] [--column M] [--wait] [path …]` and the
//! headless smoke-test flags. When an IDE already runs for the configuration
//! directory the request is forwarded to it (`rustpy_cli::instance`);
//! otherwise this process runs the IDE and answers later requests: it opens
//! their files, comes to the front and tells `--wait` launchers when the
//! files' tabs are closed.

use std::path::{Path, PathBuf};

use rustpy_cli::args::{GlobalOptions, OpenArgs, OpenTarget};
use rustpy_cli::instance::{self, Launch};
use rustpy_cli::ipc::{Server, WaitHandle};

use crate::app::IdeApp;

/// Folders whose presence marks an IDE project root.
const IDE_PROJECT_MARKERS: &[&str] = &[".rustpy", ".idea"];

/// The project to open at startup for the command-line targets: the first
/// folder; for files, the closest folder above the first one that has a
/// `.rustpy` or `.idea` folder, otherwise the file itself (its folder becomes
/// the project). Files inside Git's own folder (`git commit` messages) open
/// without choosing a project for them.
pub fn startup_project(targets: &[OpenTarget]) -> Option<PathBuf> {
    if let Some(dir) = targets.iter().find(|t| t.path.is_dir()) {
        return Some(dir.path.clone());
    }
    let file = targets.iter().find(|t| t.path.is_file())?;
    let path = file
        .path
        .canonicalize()
        .unwrap_or_else(|_| file.path.clone());
    if path.components().any(|c| c.as_os_str() == ".git") {
        return None;
    }
    let mut dir = path.parent();
    while let Some(d) = dir {
        if IDE_PROJECT_MARKERS.iter().any(|m| d.join(m).is_dir()) {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    Some(path)
}

/// The IDE plus the single-instance server: forwarded requests are handled
/// before every frame (also while the window is minimized).
struct IdeShell {
    app: IdeApp,
    server: Option<Server>,
    /// `--wait` launchers and the paths they wait for.
    waits: Vec<(Vec<PathBuf>, WaitHandle)>,
    registered_project: Option<Option<PathBuf>>,
    registry_failure: Option<String>,
}

impl IdeShell {
    fn sync_project_registration(&mut self) {
        let Some(server) = &self.server else { return };
        let project = self
            .app
            .actual_current_project_root()
            .map(Path::to_path_buf);
        if self.registered_project.as_ref() == Some(&project) {
            return;
        }
        match server.set_project(project.as_deref()) {
            Ok(()) => {
                self.registered_project = Some(project);
                self.registry_failure = None;
            }
            Err(error) => {
                // set_project may have updated endpoint truth before publication failed.
                // Even a return to the last published project needs a fresh update.
                self.registered_project = None;
                let error = format!("Cannot register this window's project: {error}");
                if self.registry_failure.as_ref() != Some(&error) {
                    self.app.registry_error(error.clone());
                }
                self.registry_failure = Some(error);
            }
        }
    }

    fn accept_request(&mut self, request: rustpy_cli::ipc::Incoming) -> bool {
        if request
            .expected_project
            .as_deref()
            .is_some_and(|expected| self.app.actual_current_project_root() != Some(expected))
        {
            log::warn!("refusing a queued request for a project this window no longer owns");
            return false;
        }
        let opened = self.app.open_cli_targets(&request.targets, false);
        if let Some(handle) = request.accept(opened.clone()) {
            self.waits.push((opened, handle));
        }
        true
    }

    fn serve(&mut self, ctx: &egui::Context) {
        self.sync_project_registration();
        if self.server.is_none() {
            return;
        }
        let mut raise = false;
        while let Some(request) = self.server.as_ref().and_then(Server::try_recv) {
            log::info!(
                "single instance: open {:?} (wait: {})",
                request
                    .targets
                    .iter()
                    .map(|t| t.path.display().to_string())
                    .collect::<Vec<_>>(),
                request.wait
            );
            raise |= self.accept_request(request);
        }
        if raise {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
        let mut i = 0;
        while i < self.waits.len() {
            if self.waits[i]
                .0
                .iter()
                .any(|p| self.app.cli_target_is_open(p))
            {
                i += 1;
            } else {
                let (paths, handle) = self.waits.remove(i);
                log::info!(
                    "single instance: {} closed, releasing a --wait launcher",
                    paths
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                handle.finish();
            }
        }
    }
}

impl eframe::App for IdeShell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.serve(ctx);
        self.app.logic(ctx, frame);
        self.sync_project_registration();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
        self.sync_project_registration();
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.app.save(storage);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.app.on_exit(gl);
        for (_, handle) in self.waits.drain(..) {
            handle.finish();
        }
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        self.app.auto_save_interval()
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
    }

    fn persist_egui_memory(&self) -> bool {
        self.app.persist_egui_memory()
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.app.raw_input_hook(ctx, raw_input);
    }
}

/// Runs the IDE for `args` (forwarding to a running one when possible) and
/// returns the exit status.
pub fn run_ide(args: OpenArgs, global: &GlobalOptions) -> anyhow::Result<i32> {
    for w in &args.warnings {
        eprintln!("rustpy: {w}");
    }
    let config_dir = rustpy_settings::Settings::config_dir();
    let server = match instance::launch(&args, global, &config_dir) {
        Launch::Done(code) => return Ok(code),
        Launch::Start(server) => server,
    };
    let mut settings = rustpy_settings::Settings::load();
    // Proxy, trusted certificates and the password safe, before anything connects.
    crate::netsec::configure(&mut settings, &config_dir);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustPy")
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([640.0, 400.0])
            .with_app_id("rustpy"),
        // Window/panel layout lives next to the settings (per RUSTPY_CONFIG_DIR),
        // so headless runs with their own config start from a known layout.
        persistence_path: Some(config_dir.join("ui_state")),
        ..Default::default()
    };
    let project_dir = startup_project(&args.targets);
    // Finder's "open documents" events (Open With RustPy); does nothing outside macOS.
    crate::macos_open::install();
    eframe::run_native(
        "RustPy",
        options,
        Box::new(move |cc| {
            // Bundled fonts at once, then the installed ones (editor and UI families,
            // fallbacks); the i18n plugin adds CJK fonts for the UI language on top.
            crate::fonts::start(
                &cc.egui_ctx,
                &crate::fonts::FontChoice::from_settings(&settings),
            );
            crate::i18n::init(&cc.egui_ctx, &settings.appearance.language);
            // Ctrl+Minus / Ctrl+Equals are folding shortcuts; the IDE zooms
            // through its own Increase/Decrease Font Size actions instead.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            crate::netsec::install_certificate_prompts(&cc.egui_ctx);
            let reopen = settings.reopen_last_project;
            let quiet_start = args.dont_reopen_projects && project_dir.is_none();
            let mut initial = settings;
            if quiet_start {
                initial.reopen_last_project = false;
            }
            let mut app = if quiet_start || args.welcome {
                IdeApp::new_welcome(initial)
            } else {
                IdeApp::new(initial, project_dir.clone())
            };
            if quiet_start {
                app.set_reopen_last_project(reopen);
            }
            app.open_cli_targets(&args.targets, true);
            if let Some(f) = &args.open_file {
                // Relative paths are resolved against the opened project first.
                let f = match &project_dir {
                    Some(dir) if f.is_relative() && !f.exists() => dir.join(f),
                    _ => f.clone(),
                };
                app.open_file(&f);
            }
            app.screenshot_path = args.screenshot.clone();
            app.run_on_start = args.run;
            app.terminal_on_start = args.terminal.clone();
            app.tool_on_start = args.tool.clone();
            app.goto_on_start = args.goto;
            app.actions_on_start = args.actions.clone();
            if let Some(path) = &args.input_script {
                match std::fs::read_to_string(path)
                    .map_err(|e| e.to_string())
                    .and_then(|src| crate::input_script::parse(&src))
                {
                    Ok(steps) => {
                        app.input_player = Some(crate::input_script::InputPlayer::new(steps))
                    }
                    Err(e) => log::error!("input script {}: {e}", path.display()),
                }
            }
            if let Some(server) = &server {
                let ctx = cc.egui_ctx.clone();
                server.set_waker(move || ctx.request_repaint());
            }
            let mut shell = IdeShell {
                app,
                server,
                waits: Vec::new(),
                registered_project: None,
                registry_failure: None,
            };
            shell.sync_project_registration();
            Ok(Box::new(shell))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(0)
}

/// Whether `path` is a project root for the IDE.
pub fn is_ide_project(path: &Path) -> bool {
    IDE_PROJECT_MARKERS.iter().any(|m| path.join(m).is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_constructor_child() {
        let Some(recent) = std::env::var_os("RUSTPY_WELCOME_CONSTRUCTOR_RECENT") else {
            return;
        };
        let settings = rustpy_settings::Settings {
            reopen_last_project: true,
            recent_projects: vec![PathBuf::from(recent)],
            ..Default::default()
        };
        let app = IdeApp::new_welcome(settings);
        assert!(app.actual_current_project_root().is_none());
        assert!(app.tabs.is_empty());
        assert!(app.settings.reopen_last_project);
        assert!(!rustpy_settings::Settings::config_dir()
            .join("settings.json")
            .exists());
        assert!(!std::env::current_dir()
            .unwrap()
            .join(".rustpy/workspace.json")
            .exists());
        assert!(!app.settings.recent_projects[0]
            .join(".rustpy/workspace.json")
            .exists());
    }

    #[test]
    fn welcome_constructor_ignores_recent_project_and_project_like_cwd() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("cwd");
        let recent = root.path().join("recent");
        let config = root.path().join("config");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&recent).unwrap();
        std::fs::write(cwd.join("pyproject.toml"), "[project]\nname = 'cwd'\n").unwrap();
        std::fs::write(
            recent.join("pyproject.toml"),
            "[project]\nname = 'recent'\n",
        )
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "launch::tests::welcome_constructor_child",
                "--exact",
                "--nocapture",
            ])
            .current_dir(&cwd)
            .env("RUSTPY_WELCOME_CONSTRUCTOR_RECENT", &recent)
            .env("RUSTPY_CONFIG_DIR", &config)
            .env("RUSTPY_SYSTEM_DIR", root.path().join("system"))
            .env("RUSTPY_LOG_DIR", root.path().join("log"))
            .env("XDG_CONFIG_HOME", root.path().join("xdg-config"))
            .env("XDG_CACHE_HOME", root.path().join("xdg-cache"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(std::process::Stdio::piped())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(!config.join("settings.json").exists());
        assert!(!cwd.join(".rustpy/workspace.json").exists());
        assert!(!recent.join(".rustpy/workspace.json").exists());
    }

    fn registered_shell(config: &Path, project: &Path) -> IdeShell {
        let mut settings = rustpy_settings::Settings {
            reopen_last_project: false,
            ..Default::default()
        };
        settings.set_open_project_in(rustpy_settings::OpenProjectIn::Ask);
        let mut shell = IdeShell {
            app: IdeApp::new(settings, Some(project.to_path_buf())),
            server: Some(Server::start_secondary(config).unwrap()),
            waits: Vec::new(),
            registered_project: None,
            registry_failure: None,
        };
        shell.sync_project_registration();
        shell
    }

    #[test]
    fn registry_tracks_accepted_project_changes_and_ignores_pending_questions() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join(".rustpy")).unwrap();
        std::fs::create_dir_all(second.join(".rustpy")).unwrap();
        let mut shell = registered_shell(&config, &first);
        let original = rustpy_cli::window_registry::find_project(&config, &first)
            .unwrap()
            .unwrap();
        shell
            .app
            .open_cli_targets(&[OpenTarget::new(second.clone())], false);
        shell.sync_project_registration();
        assert_eq!(
            shell.app.actual_current_project_root(),
            Some(first.canonicalize().unwrap().as_path())
        );
        assert_eq!(
            rustpy_cli::window_registry::find_project(&config, &first)
                .unwrap()
                .unwrap()
                .id,
            original.id
        );
        assert!(rustpy_cli::window_registry::find_project(&config, &second)
            .unwrap()
            .is_none());
        shell.app.open_project(&second);
        shell.sync_project_registration();
        assert!(rustpy_cli::window_registry::find_project(&config, &first)
            .unwrap()
            .is_none());
        assert_eq!(
            rustpy_cli::window_registry::find_project(&config, &second)
                .unwrap()
                .unwrap()
                .id,
            original.id
        );
    }

    #[test]
    fn registration_publication_failure_retains_truth_and_retries() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join(".rustpy")).unwrap();
        std::fs::create_dir_all(second.join(".rustpy")).unwrap();
        let mut shell = registered_shell(&config, &first);
        let original = rustpy_cli::window_registry::find_project(&config, &first)
            .unwrap()
            .unwrap();
        let record = config
            .join("windows")
            .join(&original.id)
            .join("window.json");
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir(&record).unwrap();
        shell.app.open_project(&second);
        shell.sync_project_registration();
        assert!(
            shell.registry_failure.is_some(),
            "publication errors remain visible and pending"
        );
        assert_eq!(
            shell.app.actual_current_project_root(),
            Some(second.canonicalize().unwrap().as_path())
        );
        assert!(matches!(rustpy_cli::ipc::forward_window(&original, &[], false, None), Err(rustpy_cli::ipc::ForwardError::Rejected(_))), "endpoint proof must retain the accepted new project even when metadata publication fails");
        std::fs::remove_dir(&record).unwrap();
        shell.sync_project_registration();
        assert!(shell.registry_failure.is_none());
        assert_eq!(
            shell.registered_project,
            Some(Some(second.canonicalize().unwrap()))
        );
        assert_eq!(
            rustpy_cli::window_registry::find_project(&config, &second)
                .unwrap()
                .unwrap()
                .id,
            original.id
        );
    }

    #[test]
    fn returning_to_previous_project_after_failed_publication_retries_registration() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join(".rustpy")).unwrap();
        std::fs::create_dir_all(second.join(".rustpy")).unwrap();
        let mut shell = registered_shell(&config, &first);
        let original = rustpy_cli::window_registry::find_project(&config, &first)
            .unwrap()
            .unwrap();
        let record = config
            .join("windows")
            .join(&original.id)
            .join("window.json");
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir(&record).unwrap();
        shell.app.open_project(&second);
        shell.sync_project_registration();
        assert!(shell.registry_failure.is_some());
        std::fs::remove_dir(&record).unwrap();
        shell.app.open_project(&first);
        shell.sync_project_registration();
        assert!(
            shell.registry_failure.is_none(),
            "returning to the earlier project must retry the failed publication"
        );
        let restored = rustpy_cli::window_registry::find_project(&config, &first)
            .unwrap()
            .expect("the restored project must have a published, authenticated endpoint");
        assert_eq!(restored.id, original.id);
        assert!(rustpy_cli::window_registry::find_project(&config, &second)
            .unwrap()
            .is_none());
    }

    #[test]
    fn routed_request_acknowledges_and_releases_wait_on_project_close() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join(".rustpy")).unwrap();
        std::fs::create_dir_all(second.join(".rustpy")).unwrap();
        let file = first.join("wait.py");
        std::fs::write(&file, "answer = 42\n").unwrap();
        let mut shell = registered_shell(&config, &first);
        let destination = rustpy_cli::window_registry::find_project(&config, &file)
            .unwrap()
            .unwrap();
        let (accepted_tx, accepted_rx) = std::sync::mpsc::channel();
        let forward = std::thread::spawn(move || {
            let forwarded =
                rustpy_cli::ipc::forward_window(&destination, &[OpenTarget::new(file)], true, None)
                    .unwrap();
            accepted_tx.send(forwarded.opened.clone()).unwrap();
            forwarded.wait_closed()
        });
        let request = shell
            .server
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(shell.accept_request(request));
        assert_eq!(
            accepted_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
            vec![first.join("wait.py").canonicalize().unwrap()]
        );
        assert_eq!(shell.waits.len(), 1);
        shell.app.open_project(&second);
        shell.serve(&egui::Context::default());
        assert!(shell.waits.is_empty());
        forward.join().unwrap().unwrap();
    }

    #[test]
    fn queued_project_request_is_refused_after_an_accepted_switch() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join(".rustpy")).unwrap();
        std::fs::create_dir_all(second.join(".rustpy")).unwrap();
        let file = first.join("queued.py");
        std::fs::write(&file, "answer = 42\n").unwrap();
        let file = file.canonicalize().unwrap();
        let server = Server::start_secondary(&dir.path().join("config")).unwrap();
        server.set_project(Some(&first)).unwrap();
        let destination =
            rustpy_cli::window_registry::find_project(&dir.path().join("config"), &file)
                .unwrap()
                .unwrap();
        let forward = std::thread::spawn(move || {
            rustpy_cli::ipc::forward_window(&destination, &[OpenTarget::new(file)], true, None)
        });
        let request = server
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let settings = rustpy_settings::Settings {
            reopen_last_project: false,
            ..Default::default()
        };
        let mut shell = IdeShell {
            app: IdeApp::new(settings, Some(first.clone())),
            server: Some(server),
            waits: Vec::new(),
            registered_project: None,
            registry_failure: None,
        };
        // The network thread accepted this request before the user switched.
        shell.app.open_project(&second);
        assert!(shell
            .app
            .cli_target_is_open(&second.canonicalize().unwrap()));
        shell.accept_request(request);
        let opened = shell
            .app
            .cli_target_is_open(&first.join("queued.py").canonicalize().unwrap());
        let result = forward.join().unwrap();
        assert!(
            !opened,
            "a queued request must not open files in the replacement project"
        );
        assert!(
            result.is_err(),
            "a stale destination must be refused rather than ACKed"
        );
        assert!(
            shell.waits.is_empty(),
            "refused requests must not install wait handles"
        );
    }

    #[test]
    fn startup_project_for_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("proj/.rustpy")).unwrap();
        std::fs::create_dir_all(root.join("proj/src/pkg")).unwrap();
        std::fs::create_dir_all(root.join("loose")).unwrap();
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        for f in [
            "proj/src/pkg/m.py",
            "loose/a.py",
            "repo/.git/COMMIT_EDITMSG",
        ] {
            std::fs::write(root.join(f), "").unwrap();
        }
        assert_eq!(startup_project(&[]), None);
        assert_eq!(
            startup_project(&[
                OpenTarget::new(root.join("loose/a.py")),
                OpenTarget::new(root.join("proj"))
            ]),
            Some(root.join("proj")),
            "a folder wins"
        );
        assert_eq!(
            startup_project(&[OpenTarget::new(root.join("proj/src/pkg/m.py"))]),
            Some(root.join("proj")),
            "the file's IDE project"
        );
        if !is_ide_project(&root) && root.ancestors().all(|a| !is_ide_project(a)) {
            assert_eq!(
                startup_project(&[OpenTarget::new(root.join("loose/a.py"))]),
                Some(root.join("loose/a.py")),
                "its folder becomes the project"
            );
        }
        assert_eq!(
            startup_project(&[OpenTarget::new(root.join("repo/.git/COMMIT_EDITMSG"))]),
            None,
            "no project for Git's files"
        );
        assert_eq!(
            startup_project(&[OpenTarget::new(root.join("missing.py"))]),
            None
        );
    }
}
