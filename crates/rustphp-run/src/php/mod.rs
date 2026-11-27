//! PHP launchers (roadmap §3.1/§3.2): PHP Script and Built-in Web Server
//! processes, PHP Web Page / legacy HTTP Request URLs, and console filters.
//!
//! The configuration options and their `php …` command lines live with the
//! other configuration types in [`rustphp_project::configuration_types`] (so
//! persistence, the Run/Debug dialog preview and every launcher lower them the
//! same way); this module adds what happens around the process: choosing the
//! interpreter, built-in server readiness and URLs, and output hyperlinks.
pub mod composer_launcher;
pub mod configured_server;
pub mod console_filters;
pub mod debug_connection;
pub mod doctrine_migrations;
pub mod framework_console;
pub mod imports;
pub mod interpreter;
pub mod phing;
pub mod preview;
pub mod quality;
pub mod snapshots;
pub mod spx;
pub mod symfony;
pub mod web;
pub mod xdebug_profile;
pub mod xhprof;
pub mod xhprof_serialized;

use std::path::Path;

pub use composer_launcher::InterpreterLauncher;
pub use console_filters::{php_file_links, PathMapper};
pub use interpreter::{
    bind_launch, debug_launch_key, local_php, select_runtime, BoundLaunch, PathInterpreter,
    PhpInterpreterLookup, PhpInterpreterRegistry, PhpRuntime,
};
pub use preview::PreviewServer;
pub use rustphp_project::configuration_types::php_script_config;
pub use rustphp_project::php_run::{
    is_php_script, join_url, server_url, PhpDirective, PhpOptions, XdebugStart,
};
pub use web::{
    http_request_text, is_listening, wait_until_listening, web_page_url, BuiltinServer, ServerPoll,
};

use rustphp_project::configuration_types::ConfigurationType;
use rustphp_project::RunConfig;

/// Is `cfg` a PHP configuration of `kind`?
pub fn is_kind(cfg: &RunConfig, kind: ConfigurationType) -> bool {
    cfg.type_options
        .as_ref()
        .is_some_and(|spec| spec.kind == kind)
}

/// The remote → local mapper for a configuration's console links.
pub fn console_mapper(cfg: &RunConfig) -> PathMapper {
    cfg.type_options
        .as_ref()
        .map(|spec| {
            PathMapper::new(
                spec.path_mappings
                    .iter()
                    .map(|(local, remote)| (local.as_str(), remote.as_str())),
            )
        })
        .unwrap_or_default()
}

/// The ▶ line of a PHP file: the line of its first `<?php` tag (else the first line).
pub fn run_line(text: &str) -> usize {
    text.lines()
        .position(|line| line.contains("<?php") || line.trim_start().starts_with("<?="))
        .unwrap_or(0)
}

/// What the gutter and "Run 'file.php'" run for `path`.
pub fn script_config(path: &Path) -> RunConfig {
    php_script_config(path)
}

/// The project's Composer autoloader, when installed.
pub fn composer_autoloader(project_root: &Path) -> Option<std::path::PathBuf> {
    let autoload = project_root.join("vendor").join("autoload.php");
    autoload.is_file().then_some(autoload)
}

/// A PHP scratch file: it runs from the project root with the project
/// interpreter, and the project's Composer autoloader is prepended
/// (`-d auto_prepend_file=…/vendor/autoload.php`) so project classes resolve.
pub fn scratch_config(path: &Path, project_root: &Path) -> RunConfig {
    let mut cfg = php_script_config(path);
    cfg.working_dir = Some(project_root.to_path_buf());
    if let Some(autoload) = composer_autoloader(project_root) {
        if let Some(spec) = cfg.type_options.as_mut() {
            spec.php.directives.push(PhpDirective {
                name: "auto_prepend_file".into(),
                value: autoload.to_string_lossy().into_owned(),
            });
        }
        if let Some(Ok(lowered)) = cfg.type_options.as_ref().map(|spec| spec.materialize(&cfg)) {
            cfg.kind = lowered.kind;
        }
    }
    cfg
}

#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod wsl_acceptance_tests;
