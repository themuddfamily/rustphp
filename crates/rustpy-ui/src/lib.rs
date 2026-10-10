//! RustPy IDE — egui/eframe front-end (roadmap §0.3, §1, §5).

pub mod a11y;
pub mod actions;
pub mod app;
pub mod console_panel;
pub mod console_view;
pub mod debug_console;
pub mod input_script;
pub mod launch;
pub mod merge_tool;
pub mod learn_panel;
pub mod macos_open;
pub mod endpoints_panel;
pub mod ai_panel;
pub mod notebook_view;
pub mod deploy_ui;
pub mod coverage_panel;
pub mod db_panel;
pub mod diagram_panel;
pub mod breakpoints;
pub mod debug_editor;
pub mod debug_panel;
pub mod http_panel;
pub mod profiler_panel;
pub mod diff_view;
pub mod hierarchy_panel;
pub mod markdown_view;
pub mod netsec;
pub mod notifications;
pub mod packages_panel;
pub mod parsed_field;
pub mod plugin_host;
pub mod services_panel;
pub mod test_panel;
pub mod editor;
pub mod freeze;
pub mod git_jobs;
pub mod external_tools;
pub mod fonts;
pub mod git_panel;
pub mod history_store;
pub mod i18n;
pub mod progress_ui;
pub mod project_tree;
pub mod refactor_preview;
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

/// Run as `GIT_ASKPASS`/`SSH_ASKPASS` by a git process of the IDE: forwards
/// the prompt to the running IDE and returns the exit code (`None`: a normal
/// start). The binary calls it before anything else.
pub fn askpass_helper_main() -> Option<i32> {
    rustpy_vcs::askpass::helper_main()
}

/// Entry point used by the `rustpy` binary for the IDE itself: `args` are the
/// arguments after the program name (paths, `--line`/`--column`/`--wait` and
/// the smoke-test flags; see `rustpy_cli::args`).
pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let cli = rustpy_cli::parse(args).map_err(|e| anyhow::anyhow!("{e}"))?;
    match cli.command {
        rustpy_cli::Command::Open(open) => launch::run_ide(open, &cli.global).map(|_| ()),
        rustpy_cli::Command::Diff(d) => merge_tool::run_diff(d).map(|_| ()),
        rustpy_cli::Command::Merge(m) => merge_tool::run_merge(m).map(|_| ()),
        _ => anyhow::bail!("not a command that opens a window"),
    }
}
