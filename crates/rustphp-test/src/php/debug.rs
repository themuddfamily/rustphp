//! Native PHPUnit/Pest debugger transport: keep the ordinary runner and selected
//! interpreter while forwarding connection settings to PHP and its workers.
use super::{CoverageDriver, PhpTestOptions};
use crate::TestRunOptions;
use anyhow::{Context, Result};
use rustphp_project::php::{remote::CommandLine, PhpInterpreter};
use std::path::Path;

pub(super) fn remote_command(
    interpreter: &PhpInterpreter,
    root: &Path,
    cwd: &Path,
    args: &[String],
    environment: &[(String, String)],
    options: &TestRunOptions,
) -> Result<CommandLine> {
    let php = options
        .php
        .as_ref()
        .context("PHP debug options are missing")?;
    let (port, key) = php
        .debug
        .as_ref()
        .context("PHP debug listener is missing")?;
    let mut args = args.to_vec();
    if php.parallel
        || args
            .iter()
            .any(|arg| arg == "--parallel" || arg.starts_with("--parallel="))
    {
        let flags: Vec<_> = args
            .iter()
            .filter(|arg| {
                arg.starts_with("-dxdebug.")
                    || arg.starts_with("-dzend_debugger.")
                    || arg.starts_with("-dzend_extension=")
            })
            .cloned()
            .collect();
        super::profile::worker_arguments(&mut args, &flags, false);
    }
    rustphp_run::php::debug_connection::command_with_kind(
        interpreter,
        root,
        cwd,
        &args,
        environment,
        &options.env,
        options.inherit_environment,
        *port,
        key,
        php.coverage == Some(CoverageDriver::Xdebug),
        interpreter
            .debugger_kind
            .or(php.debugger_kind)
            .unwrap_or(rustphp_run::php::debug_connection::DebuggerKind::Xdebug3),
        true,
    )
}

pub(super) fn local_environment(php: &PhpTestOptions) -> Result<Vec<(String, String)>> {
    let Some((port, key)) = &php.debug else {
        return Ok(Vec::new());
    };
    rustphp_run::php::debug_connection::environment_with_kind(
        php.debugger_kind
            .unwrap_or(rustphp_run::php::debug_connection::DebuggerKind::Xdebug3),
        "127.0.0.1",
        *port,
        key,
        php.coverage == Some(CoverageDriver::Xdebug),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::php::remote::{DockerTarget, PathMapping, PhpTarget};
    #[test]
    fn local_and_parallel_legacy_zend_options_preserve_selected_engine() {
        use rustphp_run::php::debug_connection::DebuggerKind;
        for kind in [DebuggerKind::Xdebug2, DebuggerKind::ZendDebugger] {
            let options = PhpTestOptions {
                runner: Some("phpunit.phar".into()),
                debug: Some((9011, "RUSTPHP-TEST-1".into())),
                debugger_kind: Some(kind),
                ..Default::default()
            };
            let (_, args, env) = super::super::command_args(
                crate::Framework::PhpUnit,
                Path::new("php"),
                Path::new("/project"),
                &[],
                &[],
                &options,
                true,
                false,
            )
            .unwrap();
            assert!(!args.iter().any(|arg| arg == "-dxdebug.mode=debug"));
            if kind == DebuggerKind::Xdebug2 {
                assert!(args.contains(&"-dxdebug.remote_autostart=1".into()));
                assert!(env
                    .iter()
                    .any(|(name, value)| name == "XDEBUG_CONFIG"
                        && value.contains("remote_port=9011")));
            } else {
                assert!(args.iter().any(|arg| arg.starts_with("-dzend_debugger.")));
                assert!(env.iter().any(|(name, _)| name == "QUERY_STRING"));
            }
            let json = serde_json::to_string(&options).unwrap();
            let restored: PhpTestOptions = serde_json::from_str(&json).unwrap();
            assert_eq!(restored.debugger_kind, Some(kind));
        }
    }
    #[test]
    fn remote_parallel_test_debug_preserves_worker_options_and_authoritative_environment() {
        // Arguments are mapped only when they are absolute host paths (`C:\project` on Windows).
        let root = Path::new(if cfg!(windows) {
            r"C:\project"
        } else {
            "/project"
        });
        let runner = root.join("vendor").join("bin").join("pest");
        let mut interpreter = PhpInterpreter::remote(
            "docker",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.4-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        interpreter.path_mappings = vec![PathMapping::new(root, "/srv/app")];
        let php = PhpTestOptions {
            debug: Some((9011, "RUSTPHP-TEST-1".into())),
            parallel: true,
            ..Default::default()
        };
        let options = TestRunOptions {
            php: Some(php),
            env: vec![("XDEBUG_MODE".into(), "off".into())],
            ..Default::default()
        };
        let command = remote_command(
            &interpreter,
            root,
            root,
            &[
                "-dxdebug.mode=debug".into(),
                "-dxdebug.start_with_request=yes".into(),
                runner.to_string_lossy().into_owned(),
                "--teamcity".into(),
                "--parallel".into(),
                "--passthru-php=-dmemory_limit=1G".into(),
            ],
            &[],
            &options,
        )
        .unwrap();
        assert!(command
            .args
            .iter()
            .any(|arg| arg.starts_with("--passthru-php=")
                && arg.contains("memory_limit=1G")
                && arg.contains("xdebug.start_with_request=yes")));
        assert!(command.args.contains(&"XDEBUG_MODE=debug".into()));
        assert!(command.args.contains(&"XDEBUG_CONFIG=client_host=host.docker.internal client_port=9011 idekey=RUSTPHP-TEST-1".into()));
        assert!(command.args.contains(&"--parallel".into()));
        assert!(command.args.contains(&"--teamcity".into()));
        assert!(command.args.contains(&"/srv/app/vendor/bin/pest".into()));
    }
}
