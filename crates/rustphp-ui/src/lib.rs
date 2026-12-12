//! RustPHP IDE — egui/eframe front-end (roadmap §0.3, §1, §5).

// Test helpers shared by the Python-only tests are unused when the `python` feature is off.
#![cfg_attr(all(test, not(feature = "python")), allow(dead_code, unused_imports))]

/// Whether this build carries the Python subsystems inherited from RustPy
/// (the `python` cargo feature): Python tool windows, settings pages, actions,
/// file templates, interpreter widgets, Jupyter notebooks and SciView. The
/// default `rustphp` binary is PHP-only and leaves them out.
pub const PYTHON: bool = cfg!(feature = "python");

pub mod a11y;
mod accessibility_announcements;
mod accessibility_palette;
mod accessibility_policy;
pub mod actions;
pub mod ai_panel;
pub mod app;
mod appearance_assets;
pub mod archive_path;
mod branding;
pub mod breakpoints;
mod collaboration;
pub mod composer_panel;
mod concurrency_panel;
pub mod console_panel;
pub mod console_view;
mod console_workspace;
pub mod coverage_panel;
pub mod custom_menus;
pub mod db_panel;
pub mod debug_backend_workspace;
pub mod debug_console;
pub mod debug_editor;
pub mod debug_panel;
pub mod debug_protocol_workspace;
pub mod deferred_drop;
pub mod deploy_ui;
mod diagnostic_tools;
pub mod diagram_panel;
pub mod diff_view;
mod documentation_assets;
mod documentation_view;
pub mod dumb_mode;
pub mod editor;
pub mod endpoints_panel;
mod external_tool_settings;
mod external_tool_workspace;
pub mod external_tools;
pub mod fonts;
pub mod freeze;
pub mod git_jobs;
pub mod git_panel;
mod github_panel;
pub mod hierarchy_panel;
pub mod history_store;
pub mod http_panel;
pub mod i18n;
pub mod input_script;
pub mod launch;
pub mod learn_panel;
pub mod macos_open;
pub mod markdown_view;
mod markdown_workspace;
mod menu_keyboard;
pub mod merge_tool;
pub mod nav_history;
pub mod netsec;
#[cfg(feature = "python")]
pub mod notebook_view;
#[cfg(not(feature = "python"))]
#[path = "notebook_view_disabled.rs"]
pub mod notebook_view;
pub mod notifications;
pub mod other_vcs_panel;
#[cfg(feature = "python")]
pub mod packages_panel;
pub mod parsed_field;
mod performance_trace;
pub mod php_console_panel;
pub mod php_index;
mod plain_path;
pub mod plugin_host;
pub mod profiler_panel;
pub mod progress_ui;
pub mod project_tree;
pub mod refactor_preview;
mod remote_gateway;
pub mod run_anything;
pub mod run_config_dialog;
pub mod run_context;
pub mod run_panel;
pub mod scratches;
pub mod search_ui;
pub mod services_panel;
mod settings_archive;
mod status_text;
pub mod switcher;
pub mod symbol_index;
mod system_clipboard;
mod system_notifications;
pub mod terminal_panel;
#[cfg(test)]
mod test_isolation;
pub mod test_panel;
pub mod text_selection;
pub mod theme;
mod todo_patterns;
mod tool_tabs;
#[cfg(test)]
mod ui_snapshot;
// Public for the Windows acceptance helper (examples/windows_browser_acceptance.rs).
#[doc(hidden)]
pub mod web_browser_workspace;
// Public for the macOS acceptance helper (examples/macos_browser_acceptance.rs).
#[doc(hidden)]
pub mod web_preview_host;
#[doc(hidden)]
pub mod web_preview_server;

/// Run as `GIT_ASKPASS`/`SSH_ASKPASS` by a git process of the IDE: forwards
/// the prompt to the running IDE and returns the exit code (`None`: a normal
/// start). The binary calls it before anything else.
/// Hidden owned-container execution mode; dispatch before GUI/CLI logging.
pub fn container_exec_helper_main() -> Option<i32> {
    rustphp_project::php::container_exec::helper_main()
}

pub fn askpass_helper_main() -> Option<i32> {
    rustphp_vcs::askpass::helper_main()
}

/// Entry point used by the `rustphp` binary for the IDE itself: `args` are the
/// arguments after the program name (paths, `--line`/`--column`/`--wait` and
/// the smoke-test flags; see `rustphp_cli::args`).
pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    let cli = rustphp_cli::parse(args).map_err(|e| anyhow::anyhow!("{e}"))?;
    match cli.command {
        rustphp_cli::Command::Open(open) => launch::run_ide(open, &cli.global).map(|_| ()),
        rustphp_cli::Command::Diff(d) => merge_tool::run_diff(d).map(|_| ()),
        rustphp_cli::Command::Merge(m) => merge_tool::run_merge(m).map(|_| ()),
        _ => anyhow::bail!("not a command that opens a window"),
    }
}

pub mod stack_trace;

// Early headless process entrypoints used by the desktop launcher.
pub use rustphp_run::redirect_input::{
    helper_main as redirected_input_helper_main, register_host as register_run_host,
};
mod task_trackers;

#[cfg(feature = "python")]
mod scientific_export;
#[cfg(feature = "python")]
mod scientific_panel;

mod data_archive;
mod shared_index_download;

mod web_language_protocol;

/// Sources that source-inspection tests read, embedded once for the whole test binary
/// (each `include_str!` would add another copy).
#[cfg(test)]
pub(crate) static APP_RS_SOURCE: &str = include_str!("app.rs");
#[cfg(test)]
pub(crate) static EDITOR_VIEW_RS_SOURCE: &str = include_str!("editor/view.rs");

/// Test fixtures: a directory symlink (`symlink_dir` on Windows, which needs Developer
/// Mode or the privilege; the fixture tests that use it skip without their tools).
#[cfg(test)]
pub(crate) fn symlink_dir_for_tests(
    original: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(original, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(original, link);
}
