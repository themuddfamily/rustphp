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
}

impl IdeShell {
    fn serve(&mut self, ctx: &egui::Context) {
        let Some(server) = &self.server else { return };
        let mut raise = false;
        while let Some(request) = server.try_recv() {
            log::info!(
                "single instance: open {:?} (wait: {})",
                request
                    .targets
                    .iter()
                    .map(|t| t.path.display().to_string())
                    .collect::<Vec<_>>(),
                request.wait
            );
            let opened = self.app.open_cli_targets(&request.targets, false);
            if let Some(handle) = request.accept(opened.clone()) {
                self.waits.push((opened, handle));
            }
            raise = true;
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
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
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
            let mut app = IdeApp::new(initial, project_dir.clone());
            if quiet_start {
                app.show_welcome();
                app.set_reopen_last_project(reopen);
            }
            if args.welcome {
                app.show_welcome();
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
            Ok(Box::new(IdeShell {
                app,
                server,
                waits: Vec::new(),
            }))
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
