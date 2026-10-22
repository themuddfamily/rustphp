//! PHP launchers (roadmap §3.1/§3.2): PHP Script and Built-in Web Server
//! processes, PHP Web Page / legacy HTTP Request URLs, and console filters.
//!
//! The configuration options and their `php …` command lines live with the
//! other configuration types in [`rustphp_project::configuration_types`] (so
//! persistence, the Run/Debug dialog preview and every launcher lower them the
//! same way); this module adds what happens around the process: choosing the
//! interpreter, built-in server readiness and URLs, and output hyperlinks.
pub mod console_filters;
pub mod web;

use std::path::{Path, PathBuf};

pub use console_filters::{php_file_links, PathMapper};
pub use rustphp_project::configuration_types::php_script_config;
pub use rustphp_project::php_run::{
    is_php_script, join_url, server_url, PhpDirective, PhpOptions, XdebugStart,
};
pub use web::{
    http_request_text, is_listening, wait_until_listening, web_page_url, BuiltinServer, ServerPoll,
};

use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
use rustphp_project::RunConfig;

/// The narrow seam to configured PHP interpreters (Settings › PHP › CLI
/// Interpreter): resolves an interpreter id to its local executable.
pub trait PhpInterpreterLookup {
    fn php_executable(&self, interpreter_id: &str) -> Option<PathBuf>;
}

/// No configured interpreters: blank ids and unknown ids use the
/// configuration's executable, else `php` on `PATH`.
pub struct PathInterpreter;

impl PhpInterpreterLookup for PathInterpreter {
    fn php_executable(&self, _: &str) -> Option<PathBuf> {
        None
    }
}

/// The interpreter a PHP configuration runs: its configured interpreter id,
/// else its explicit executable, else `php` on `PATH`.
pub fn php_executable(spec: &ConfigurationSpec, lookup: &dyn PhpInterpreterLookup) -> PathBuf {
    let id = spec.php.interpreter_id.trim();
    if !id.is_empty() {
        if let Some(path) = lookup.php_executable(id) {
            return path;
        }
    }
    if spec.executable.as_os_str().is_empty() {
        PathBuf::from("php")
    } else {
        spec.executable.clone()
    }
}

/// Binds the configured interpreter into `cfg` before it is lowered, so the
/// ordinary process launcher starts the right `php`.
pub fn bind_interpreter(cfg: &mut RunConfig, lookup: &dyn PhpInterpreterLookup) {
    if let Some(spec) = cfg.type_options.as_mut().filter(|spec| spec.kind.is_php()) {
        let executable = php_executable(spec, lookup);
        spec.executable = executable;
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl PhpInterpreterLookup for Fixed {
        fn php_executable(&self, id: &str) -> Option<PathBuf> {
            (id == "php84").then(|| PathBuf::from("/opt/php84/bin/php"))
        }
    }

    #[test]
    fn interpreter_selection_order() {
        let mut cfg = php_script_config(Path::new("/p/index.php"));
        let spec = cfg.type_options.as_mut().unwrap();
        assert_eq!(php_executable(spec, &PathInterpreter), PathBuf::from("php"));
        spec.executable = "/usr/bin/php8.4".into();
        assert_eq!(
            php_executable(spec, &PathInterpreter),
            PathBuf::from("/usr/bin/php8.4")
        );
        spec.php.interpreter_id = "php84".into();
        bind_interpreter(&mut cfg, &Fixed);
        let lowered = cfg
            .type_options
            .as_ref()
            .unwrap()
            .materialize(&cfg)
            .unwrap();
        assert!(matches!(
            lowered.kind,
            rustphp_project::RunConfigKind::Program { ref program, .. }
                if program == Path::new("/opt/php84/bin/php")
        ));
    }

    #[test]
    fn run_line_is_the_open_tag() {
        assert_eq!(run_line("#!/usr/bin/env php\n<?php\necho 1;\n"), 1);
        assert_eq!(run_line("<html>\n"), 0);
    }
}
