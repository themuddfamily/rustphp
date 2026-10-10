//! RustPy IDE — egui/eframe front-end (roadmap §0.3, §1, §5).

pub mod actions;
pub mod app;
pub mod console_panel;
pub mod console_view;
pub mod debug_console;
pub mod input_script;
pub mod learn_panel;
pub mod macos_open;
pub mod endpoints_panel;
pub mod ai_panel;
pub mod notebook_view;
pub mod deploy_ui;
pub mod coverage_panel;
pub mod db_panel;
pub mod diagram_panel;
pub mod debug_panel;
pub mod http_panel;
pub mod profiler_panel;
pub mod diff_view;
pub mod hierarchy_panel;
pub mod markdown_view;
pub mod netsec;
pub mod packages_panel;
pub mod parsed_field;
pub mod plugin_host;
pub mod services_panel;
pub mod test_panel;
pub mod editor;
pub mod git_panel;
pub mod history_store;
pub mod i18n;
pub mod project_tree;
pub mod run_panel;
pub mod run_context;
pub mod run_anything;
pub mod run_config_dialog;
pub mod scratches;
pub mod search_ui;
pub mod nav_history;
pub mod switcher;
pub mod symbol_index;
pub mod terminal_panel;
pub mod text_selection;
pub mod theme;

use std::path::PathBuf;

/// Entry point used by the `rustpy` binary.
pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let mut open_path: Option<PathBuf> = None;
    let mut screenshot: Option<PathBuf> = None;
    let mut open_file: Option<PathBuf> = None;
    let mut run_on_start = false;
    let mut welcome = false;
    let mut terminal_cmd: Option<String> = None;
    let mut tool: Option<String> = None;
    let mut goto: Option<(usize, usize)> = None;
    let mut actions: Vec<String> = Vec::new();
    let mut input_script: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--screenshot" => screenshot = it.next().map(PathBuf::from),
            "--open-file" => open_file = it.next().map(PathBuf::from),
            "--run" => run_on_start = true,
            "--welcome" => welcome = true,
            "--terminal" => terminal_cmd = it.next().cloned(),
            "--tool" => tool = it.next().cloned(),
            "--input-script" => input_script = it.next().map(PathBuf::from),
            "--goto" => {
                if let Some(v) = it.next() {
                    let mut parts = v.split(':');
                    let line = parts.next().and_then(|l| l.parse().ok()).unwrap_or(1);
                    let col = parts.next().and_then(|c| c.parse().ok()).unwrap_or(1);
                    goto = Some((line, col));
                }
            }
            "--action" => {
                if let Some(a) = it.next() {
                    actions.push(a.clone());
                }
            }
            _ if !a.starts_with('-') => open_path = Some(PathBuf::from(a)),
            _ => {}
        }
    }
    let mut settings = rustpy_settings::Settings::load();
    // Proxy, trusted certificates and the password safe, before anything connects.
    netsec::configure(&mut settings, &rustpy_settings::Settings::config_dir());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("RustPy").with_inner_size([1400.0, 900.0]).with_min_inner_size([640.0, 400.0]).with_app_id("rustpy"),
        // Window/panel layout lives next to the settings (per RUSTPY_CONFIG_DIR),
        // so headless runs with their own config start from a known layout.
        persistence_path: Some(rustpy_settings::Settings::config_dir().join("ui_state")),
        ..Default::default()
    };
    // Finder's "open documents" events (Open With RustPy); does nothing outside macOS.
    macos_open::install();
    eframe::run_native(
        "RustPy",
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            i18n::init(&cc.egui_ctx, &settings.appearance.language);
            // Ctrl+Minus / Ctrl+Equals are folding shortcuts; the IDE zooms
            // through its own Increase/Decrease Font Size actions instead.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            netsec::install_certificate_prompts(&cc.egui_ctx);
            let project_dir = open_path.clone();
            let mut app = app::IdeApp::new(settings, open_path);
            if welcome {
                app.show_welcome();
            }
            if let Some(f) = open_file {
                // Relative paths are resolved against the opened project first.
                let f = match &project_dir {
                    Some(dir) if f.is_relative() && !f.exists() => dir.join(&f),
                    _ => f,
                };
                app.open_file(&f);
            }
            app.screenshot_path = screenshot;
            app.run_on_start = run_on_start;
            app.terminal_on_start = terminal_cmd;
            app.tool_on_start = tool;
            app.goto_on_start = goto;
            app.actions_on_start = actions;
            if let Some(path) = &input_script {
                match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|src| input_script::parse(&src)) {
                    Ok(steps) => app.input_player = Some(input_script::InputPlayer::new(steps)),
                    Err(e) => log::error!("input script {}: {e}", path.display()),
                }
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
