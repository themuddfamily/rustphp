//! Explicit Symfony console refreshes use the same owned PHP runtimes as Run.
use super::SymfonySettings;
use crate::php::interpreter::{self, BoundLaunch, PhpInterpreterRegistry};
use crate::{OutputKind, RunSession, SessionStatus};
use rustphp_core::CancellationToken;
use rustphp_project::RunConfig;
use std::{
    path::Path,
    time::{Duration, Instant},
};
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(30);

/// One ordered plan shared by the explicit UI refresh and parser seam.
pub fn refresh_commands() -> [&'static [&'static str]; 5] {
    [
        &["debug:router", "--format=json"],
        &["list", "--format=json"],
        super::container_json::SERVICES,
        super::container_json::HIDDEN,
        super::container_json::PARAMETERS,
    ]
}

pub fn configuration(
    root: &Path,
    settings: &SymfonySettings,
    args: &[&str],
) -> Result<RunConfig, String> {
    let script = settings.console_path(root);
    let mut config = rustphp_project::configuration_types::php_script_config(&script);
    config.name = "Symfony runtime refresh".into();
    config.working_dir = Some(root.to_path_buf());
    // Use the same selected environment as the static route import graph.
    config.env.insert(
        "APP_ENV".into(),
        settings.effective_route_environment().into(),
    );
    let mut spec = config
        .type_options
        .clone()
        .ok_or("Missing Symfony PHP configuration")?;
    spec.arguments = args
        .iter()
        .map(|arg| (*arg).to_owned())
        .chain(std::iter::once("--no-interaction".into()))
        .collect();
    config = spec.materialize_at(&config, root)?;
    config.type_options = Some(spec);
    Ok(config)
}

pub fn prepare(
    root: &Path,
    settings: &SymfonySettings,
    args: &[&str],
    registry: &PhpInterpreterRegistry,
) -> Result<BoundLaunch, String> {
    if let Some(name) = &registry.project {
        if registry.interpreters.find(name).is_none() {
            return Err(format!("PHP interpreter '{name}' is not configured"));
        }
    }
    let mut config = configuration(root, settings, args)?;
    if let Some(name) = &registry.project {
        // Capture the actual selection in the launch. Never reinterpret a
        // selected-but-missing interpreter as the implicit PATH runtime.
        if let Some(spec) = &mut config.type_options {
            spec.php.interpreter_id = name.clone();
        }
    }
    interpreter::bind_launch_owned(config, registry, root)
}

/// Bounded capture with cancellation and process-tree/remote ownership. The
/// RunSession owns credentials until retirement even after this function exits.
pub fn capture(
    mut bound: BoundLaunch,
    root: &Path,
    token: &CancellationToken,
) -> Result<String, String> {
    if token.is_cancelled() {
        return Err("Symfony refresh cancelled".into());
    }
    let credentials = bound.prepare_credentials()?;
    if token.is_cancelled() {
        return Err("Symfony refresh cancelled".into());
    }
    let mut session = RunSession::spawn(0, &bound.config, None, root);
    if let Some(credentials) = credentials {
        session.retain_until_retired(Box::new(credentials));
    }
    // One poll drains at most 128 reader chunks, each from an 8192-byte read
    // (at most 3x when decoding). This ring comfortably holds an entire drain.
    // Revision checks below also detect eviction rather than parsing a suffix.
    session.set_capture_limit(8 * 1024 * 1024);
    let started = Instant::now();
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut total = 0usize;
    let mut previous = session.captured_chunk_counts();
    session.clear_output();
    loop {
        if token.is_cancelled() || started.elapsed() >= TIME_LIMIT {
            session.stop();
            return Err(if token.is_cancelled() {
                "Symfony refresh cancelled"
            } else {
                "Symfony console exceeded 30 seconds"
            }
            .into());
        }
        session.poll();
        let current = session.captured_chunk_counts();
        let mut counts = (0u64, 0u64);
        for chunk in &session.output {
            match chunk.kind {
                OutputKind::Stdout => counts.0 += 1,
                OutputKind::Stderr => counts.1 += 1,
                OutputKind::System => continue,
            }
            total = total.saturating_add(chunk.text.len());
        }
        if counts
            != (
                current.0.wrapping_sub(previous.0),
                current.1.wrapping_sub(previous.1),
            )
            || total > OUTPUT_LIMIT
        {
            session.stop();
            return Err("Symfony console output exceeded the complete capture limit".into());
        }
        for chunk in &session.output {
            match chunk.kind {
                OutputKind::Stdout => stdout.push_str(&chunk.text),
                OutputKind::Stderr => stderr.push_str(&chunk.text),
                OutputKind::System => {}
            }
        }
        previous = current;
        session.clear_output();
        if !session.is_running() {
            return match &session.status {
                SessionStatus::Exited(0) => Ok(stdout),
                SessionStatus::Failed(error) => Err(error.clone()),
                _ => Err(format!(
                    "Symfony console failed: {}",
                    stderr
                        .trim()
                        .lines()
                        .last()
                        .unwrap_or("no diagnostic output")
                )),
            };
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::{
        php::{PhpInterpreter, PhpInterpreters},
        RunConfigKind,
    };

    #[test]
    fn configured_runtime_captures_interpreter_script_environment_and_native_args() {
        let root: &Path = &crate::test_paths::abs("/project");
        let settings = SymfonySettings {
            console: "tools/custom console".into(),
            route_environment: "stage".into(),
            ..Default::default()
        };
        let registry = PhpInterpreterRegistry {
            project: Some("project PHP".into()),
            interpreters: PhpInterpreters {
                interpreters: vec![PhpInterpreter::local(
                    "project PHP",
                    crate::test_paths::abs_str("/opt/php84/bin/php"),
                )],
            },
        };
        let launch = prepare(
            root,
            &settings,
            &["debug:router", "--format=json"],
            &registry,
        )
        .unwrap();
        assert_eq!(
            launch
                .config
                .type_options
                .as_ref()
                .unwrap()
                .php
                .interpreter_id,
            "project PHP"
        );
        assert_eq!(launch.config.env["APP_ENV"], "stage");
        assert_eq!(launch.config.working_dir.as_deref(), Some(root));
        let RunConfigKind::Program { program, args } = &launch.config.kind else {
            panic!("native PHP launch expected")
        };
        assert_eq!(program, &crate::test_paths::abs("/opt/php84/bin/php"));
        assert!(args.ends_with(&[
            root.join("tools/custom console")
                .to_string_lossy()
                .into_owned(),
            "debug:router".into(),
            "--format=json".into(),
            "--no-interaction".into()
        ]));
        let mut empty_env = settings.clone();
        empty_env.route_environment.clear();
        assert_eq!(
            configuration(root, &empty_env, &["list"]).unwrap().env["APP_ENV"],
            "dev"
        );
    }
    #[test]
    fn missing_selection_never_falls_back_and_cancel_does_not_launch() {
        let root: &Path = &crate::test_paths::abs("/project");
        let registry = PhpInterpreterRegistry {
            project: Some("removed PHP".into()),
            ..Default::default()
        };
        assert!(
            prepare(root, &SymfonySettings::default(), &["list"], &registry)
                .err()
                .unwrap()
                .contains("removed PHP")
        );
        let registry = PhpInterpreterRegistry {
            project: Some("never execute".into()),
            interpreters: PhpInterpreters {
                interpreters: vec![PhpInterpreter::local(
                    "never execute",
                    crate::test_paths::abs_str("/nonexistent/php"),
                )],
            },
        };
        let launch = prepare(root, &SymfonySettings::default(), &["list"], &registry).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(
            capture(launch, root, &token).unwrap_err(),
            "Symfony refresh cancelled"
        );
    }
}
