//! Framework consoles besides Symfony's `bin/console` (roadmap "Composer
//! script & framework console run configs", P5 part): WP-CLI, Drush and the
//! Magento CLI — their command lists (`wp cli cmd-dump`, `drush list
//! --format=json`, `bin/magento list --format=json`) and PHP Console
//! Command configurations to run a command in the Run tool window.
use std::path::{Path, PathBuf};
use std::process::Command;

use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
use rustphp_project::php_run::console_runs_with_php;
use rustphp_project::RunConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    WpCli,
    Drush,
    Magento,
    Artisan,
}

impl Tool {
    /// The `console_tool` id of PHP Console Command configurations.
    pub fn id(self) -> &'static str {
        match self {
            Tool::WpCli => "wp-cli",
            Tool::Drush => "drush",
            Tool::Magento => "magento",
            Tool::Artisan => "artisan",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::WpCli => "WP-CLI",
            Tool::Drush => "Drush",
            Tool::Magento => "Magento CLI",
            Tool::Artisan => "Artisan",
        }
    }

    /// The command line prefix shown in the popup.
    pub fn prompt(self) -> &'static str {
        match self {
            Tool::WpCli => "wp",
            Tool::Drush => "drush",
            Tool::Magento => "bin/magento",
            Tool::Artisan => "php artisan",
        }
    }
}

/// Whether the IDE runs as root (WP-CLI then needs `--allow-root`).
fn running_as_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1).map(|u| u == "0"))
        })
        .unwrap_or(false)
}

/// The console script of `tool` for a project: `configured` (relative to
/// `root`), else the usual places, else the program name (from `PATH`).
pub fn script(tool: Tool, root: &Path, install: Option<&Path>, configured: &str) -> PathBuf {
    let configured = configured.trim();
    if !configured.is_empty() {
        let path = Path::new(configured);
        return if path.is_absolute() || configured.contains('/') {
            root.join(path)
        } else {
            path.to_path_buf()
        };
    }
    let candidates: Vec<PathBuf> = match tool {
        Tool::WpCli => {
            let mut c = vec![root.join("vendor/bin/wp"), root.join("wp-cli.phar")];
            if let Some(install) = install {
                c.push(install.join("wp-cli.phar"));
                c.push(install.join("vendor/bin/wp"));
            }
            c
        }
        Tool::Drush => {
            let mut c = vec![root.join("vendor/bin/drush")];
            if let Some(install) = install {
                if let Some(parent) = install.parent() {
                    c.push(parent.join("vendor/bin/drush"));
                }
            }
            c
        }
        Tool::Magento => vec![root.join("bin/magento")],
        Tool::Artisan => vec![root.join("artisan")],
    };
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| {
            PathBuf::from(match tool {
                Tool::WpCli => "wp",
                Tool::Drush => "drush",
                Tool::Magento => "bin/magento",
                Tool::Artisan => "artisan",
            })
        })
}

/// Extra arguments every invocation gets (WP-CLI's `--allow-root` as root).
pub fn implicit_arguments(tool: Tool) -> Vec<String> {
    if tool == Tool::WpCli && running_as_root() {
        vec!["--allow-root".into()]
    } else {
        Vec::new()
    }
}

/// The process for `script args…`: through `php` for PHP scripts and Phars.
fn command(script: &Path, php: &Path, args: &[&str]) -> Command {
    let mut cmd = if console_runs_with_php(script) {
        let mut c = Command::new(php);
        c.arg(script);
        c
    } else {
        Command::new(script)
    };
    cmd.args(args);
    cmd
}

/// The commands of `tool`: `(name, description)`.
pub fn list_commands(
    tool: Tool,
    script: &Path,
    working_dir: &Path,
    php: &Path,
) -> Result<Vec<(String, String)>, String> {
    let mut args: Vec<&str> = match tool {
        Tool::WpCli => vec!["cli", "cmd-dump"],
        Tool::Drush | Tool::Magento | Tool::Artisan => vec!["list", "--format=json"],
    };
    let implicit = implicit_arguments(tool);
    args.extend(implicit.iter().map(String::as_str));
    let output = command(script, php, &args)
        .current_dir(working_dir)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Cannot run {}: {e}", script.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json_start = stdout.find('{').unwrap_or(0);
    let json = &stdout[json_start..];
    let commands = match tool {
        Tool::WpCli => rustphp_semantic_free::wp_cmd_dump(json),
        _ => super::symfony::commands_from_list_json(json)
            .into_iter()
            .map(|c| (c.name, c.description))
            .collect(),
    };
    if commands.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{} listed no commands: {}",
            tool.name(),
            stderr
                .lines()
                .chain(stdout.lines())
                .next()
                .unwrap_or("no output")
        ));
    }
    Ok(commands)
}

/// WP-CLI's `cmd-dump` (kept here so that rustphp-run does not depend on
/// the semantic crate).
mod rustphp_semantic_free {
    pub fn wp_cmd_dump(json: &str) -> Vec<(String, String)> {
        fn walk(value: &serde_json::Value, prefix: &str, out: &mut Vec<(String, String)>) {
            for sub in value["subcommands"].as_array().into_iter().flatten() {
                let name = sub["name"].as_str().unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                let full = if prefix.is_empty() {
                    name.to_string()
                } else {
                    format!("{prefix} {name}")
                };
                if sub["subcommands"].as_array().is_none_or(|s| s.is_empty()) {
                    out.push((
                        full.clone(),
                        sub["description"].as_str().unwrap_or_default().to_string(),
                    ));
                }
                walk(sub, &full, out);
            }
        }
        let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let mut out = Vec::new();
        walk(&value, "", &mut out);
        out
    }
}

/// A temporary PHP Console Command configuration running `command
/// arguments` with `script` in `working_dir`.
pub fn run_config(
    tool: Tool,
    script: &Path,
    working_dir: &Path,
    command: &str,
    arguments: &str,
) -> RunConfig {
    let mut spec = ConfigurationSpec::new(ConfigurationType::PhpConsole);
    spec.php.console_tool = tool.id().into();
    spec.php.console_script = script.to_string_lossy().into_owned();
    spec.target = command.trim().to_string();
    spec.arguments = RunConfig::split_args(arguments);
    spec.arguments.extend(implicit_arguments(tool));
    let mut cfg = RunConfig {
        name: format!("{} {}", tool.prompt(), command.trim()),
        working_dir: Some(working_dir.to_path_buf()),
        temporary: true,
        type_options: Some(spec.clone()),
        ..Default::default()
    };
    if let Ok(materialized) = spec.materialize(&cfg) {
        cfg.kind = materialized.kind;
        cfg.add_content_roots = false;
        cfg.add_source_roots = false;
        cfg.run_with_console = false;
    }
    cfg
}

/// A temporary Artisan configuration running `command arguments` with the
/// `artisan` script in `working_dir`; `sail` runs it through
/// `vendor/bin/sail artisan …` (only honoured when that script exists).
pub fn artisan_run_config(
    artisan: &Path,
    working_dir: &Path,
    command: &str,
    arguments: &str,
    sail: bool,
) -> RunConfig {
    let mut spec = ConfigurationSpec::new(ConfigurationType::Artisan);
    spec.php.console_script = artisan.to_string_lossy().into_owned();
    spec.php.sail = sail && sail_script(working_dir).is_some();
    spec.target = command.trim().to_string();
    spec.arguments = RunConfig::split_args(arguments);
    let mut cfg = RunConfig {
        name: format!("artisan {}", command.trim()),
        working_dir: Some(working_dir.to_path_buf()),
        temporary: true,
        type_options: Some(spec.clone()),
        ..Default::default()
    };
    if let Ok(materialized) = spec.materialize(&cfg) {
        cfg.kind = materialized.kind;
        cfg.add_content_roots = false;
        cfg.add_source_roots = false;
        cfg.run_with_console = false;
    }
    cfg
}

/// `vendor/bin/sail` of a project when Laravel Sail is installed.
pub fn sail_script(root: &Path) -> Option<PathBuf> {
    let sail = root.join("vendor/bin/sail");
    sail.is_file().then_some(sail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::RunConfigKind;

    #[test]
    fn artisan_configurations_run_php_artisan_or_sail() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("artisan"), "#!/usr/bin/env php\n<?php\n").unwrap();
        let artisan = script(Tool::Artisan, root, None, "");
        assert_eq!(artisan, root.join("artisan"));
        let cfg = artisan_run_config(&artisan, root, "route:list", "--json", false);
        assert_eq!(cfg.name, "artisan route:list");
        assert_eq!(cfg.kind_label(), "Artisan");
        match &cfg.kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, &PathBuf::from("php"));
                assert_eq!(args[0], artisan.to_string_lossy());
                assert_eq!(args[1..], ["route:list".to_string(), "--json".to_string()]);
            }
            other => panic!("{other:?}"),
        }
        // Sail is only used when vendor/bin/sail exists.
        let plain = artisan_run_config(&artisan, root, "migrate", "", true);
        assert!(!plain.type_options.as_ref().unwrap().php.sail);
        std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
        std::fs::write(root.join("vendor/bin/sail"), "#!/usr/bin/env bash\n").unwrap();
        assert_eq!(sail_script(root), Some(root.join("vendor/bin/sail")));
        let sail = artisan_run_config(&artisan, root, "migrate", "--seed", true);
        assert!(sail.type_options.as_ref().unwrap().php.sail);
        match &sail.kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, &root.join("vendor/bin/sail"));
                assert_eq!(
                    args,
                    &[
                        "artisan".to_string(),
                        "migrate".to_string(),
                        "--seed".to_string()
                    ]
                );
            }
            other => panic!("{other:?}"),
        }
        // Binding the launch keeps the Sail script as the program instead of
        // substituting the PHP interpreter (`php artisan …` on the host).
        let bound = crate::php::interpreter::bind_launch(
            sail.clone(),
            &crate::php::interpreter::PathInterpreter,
            root,
        )
        .unwrap();
        match &bound.config.kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, &root.join("vendor/bin/sail"));
                assert_eq!(args[0], "artisan");
            }
            other => panic!("{other:?}"),
        }
        // A saved configuration without the Sail flag keeps running php artisan.
        let mut spec = ConfigurationSpec::new(ConfigurationType::Artisan);
        spec.target = "tinker".into();
        let cfg = RunConfig {
            working_dir: Some(root.to_path_buf()),
            ..Default::default()
        };
        match spec.materialize(&cfg).unwrap().kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, PathBuf::from("php"));
                assert_eq!(args, ["artisan".to_string(), "tinker".to_string()]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn scripts_configurations_and_dumps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(script(Tool::Drush, root, None, ""), PathBuf::from("drush"));
        std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
        std::fs::write(root.join("vendor/bin/drush"), "#!/usr/bin/env php\n<?php\n").unwrap();
        let drush = script(Tool::Drush, root, None, "");
        assert_eq!(drush, root.join("vendor/bin/drush"));
        let cfg = run_config(Tool::Drush, &drush, root, "cr", "--yes");
        match &cfg.kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, &PathBuf::from("php"));
                assert_eq!(args[1..], ["cr".to_string(), "--yes".to_string()]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(cfg.name, "drush cr");
        let json = r#"{"name":"wp","subcommands":[{"name":"cache","subcommands":[{"name":"flush","description":"Flushes the cache."}]}]}"#;
        assert_eq!(
            rustphp_semantic_free::wp_cmd_dump(json),
            [("cache flush".to_string(), "Flushes the cache.".to_string())]
        );
    }
}
