//! Which PHP interpreter a configuration runs, and how its lowered `php …`
//! command is wrapped for remote interpreters (Docker, Compose, SSH, WSL,
//! Vagrant) with path mappings for console links.
//!
//! Order: the configuration's interpreter (by name), else its explicit
//! executable, else the project interpreter (`.rustphp/php.xml`), else `php`
//! on `PATH`.
use std::path::{Path, PathBuf};

use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
use rustphp_project::php::{PhpInterpreter, PhpInterpreters, PhpProjectSettings};
use rustphp_project::{RunConfig, RunConfigKind};

use super::console_filters::PathMapper;

/// The seam to configured PHP interpreters (Settings › PHP › CLI Interpreter).
pub trait PhpInterpreterLookup {
    /// A configured interpreter by its name.
    fn interpreter(&self, name: &str) -> Option<PhpInterpreter>;
    /// The project's default CLI interpreter.
    fn project_interpreter(&self) -> Option<PhpInterpreter> {
        None
    }
}

/// No configured interpreters: `php` on `PATH` (or the explicit executable).
pub struct PathInterpreter;

impl PhpInterpreterLookup for PathInterpreter {
    fn interpreter(&self, _: &str) -> Option<PhpInterpreter> {
        None
    }
}

/// The real registry: shared and project interpreters plus the project's selection.
#[derive(Clone, Debug, Default)]
pub struct PhpInterpreterRegistry {
    pub interpreters: PhpInterpreters,
    /// Name of the project interpreter (`.rustphp/php.xml`).
    pub project: Option<String>,
}

impl PhpInterpreterRegistry {
    pub fn load(project_root: &Path) -> Self {
        Self {
            interpreters: PhpInterpreters::load(Some(project_root)),
            project: PhpProjectSettings::load(project_root).interpreter,
        }
    }

    /// Interpreter names for the configuration editor's combo.
    pub fn names(&self) -> Vec<String> {
        self.interpreters
            .interpreters
            .iter()
            .map(|interpreter| interpreter.name.clone())
            .collect()
    }
}

impl PhpInterpreterLookup for PhpInterpreterRegistry {
    fn interpreter(&self, name: &str) -> Option<PhpInterpreter> {
        self.interpreters.find(name).cloned()
    }
    fn project_interpreter(&self) -> Option<PhpInterpreter> {
        self.project
            .as_deref()
            .and_then(|name| self.interpreters.find(name))
            .cloned()
    }
}

/// What runs a PHP configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhpRuntime {
    Interpreter(Box<PhpInterpreter>),
    Executable(PathBuf),
}

pub fn select_runtime(
    spec: &ConfigurationSpec,
    lookup: &dyn PhpInterpreterLookup,
) -> Result<PhpRuntime, String> {
    let name = spec.php.interpreter_id.trim();
    if !name.is_empty() {
        return lookup
            .interpreter(name)
            .map(|interpreter| PhpRuntime::Interpreter(Box::new(interpreter)))
            .ok_or_else(|| format!("PHP interpreter '{name}' is not configured"));
    }
    if !spec.executable.as_os_str().is_empty() {
        return Ok(PhpRuntime::Executable(spec.executable.clone()));
    }
    Ok(match lookup.project_interpreter() {
        Some(interpreter) => PhpRuntime::Interpreter(Box::new(interpreter)),
        None => PhpRuntime::Executable(PathBuf::from("php")),
    })
}

/// The local `php` executable and `-c`/`-d` options of a runtime for local
/// helpers (the browser preview server); `None` for remote interpreters.
pub fn local_php(runtime: &PhpRuntime) -> Option<(PathBuf, Vec<String>)> {
    match runtime {
        PhpRuntime::Executable(path) => Some((path.clone(), Vec::new())),
        PhpRuntime::Interpreter(interpreter) if !interpreter.target.is_remote() => {
            let mut argv = interpreter.php_prefix(false).into_iter();
            let php = PathBuf::from(argv.next()?);
            Some((php, argv.collect()))
        }
        PhpRuntime::Interpreter(_) => None,
    }
}

/// A lowered PHP launch bound to its interpreter.
#[derive(Clone, Debug)]
pub struct BoundLaunch {
    pub config: RunConfig,
    /// Remote → local mapping of console links (configuration + interpreter mappings).
    pub mapper: PathMapper,
    /// Authentication metadata only; preparation creates the owned responder.
    pub password_command: Option<rustphp_project::php::CommandLine>,
    /// An owned relay service, never an executable local fallback.
    pub managed_server: Option<super::configured_server::Plan>,
}

impl BoundLaunch {
    pub fn prepare_credentials(
        &mut self,
    ) -> Result<Option<rustphp_project::php::credentials::SshPasswordBridge>, String> {
        self.prepare_credentials_with_helper(None)
    }

    pub fn prepare_credentials_with_helper(
        &mut self,
        helper: Option<&Path>,
    ) -> Result<Option<rustphp_project::php::credentials::SshPasswordBridge>, String> {
        if self.managed_server.is_some() {
            return Err("This target requires the owned managed PHP server launcher".into());
        }
        let Some(line) = &self.password_command else {
            return Ok(None);
        };
        let mut command = line.to_command();
        let credentials = match helper {
            Some(helper) => line.prepare_credentials_with_helper(&mut command, helper),
            None => line.prepare_credentials(&mut command),
        }?;
        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                self.config
                    .env
                    .insert(key.to_string_lossy().into(), value.to_string_lossy().into());
            }
        }
        Ok(credentials)
    }
}

/// IDE-created debug launches carry a per-session key in their directives.
/// Ordinary Run configurations (including user-configured Xdebug directives)
/// must not acquire a debug trigger or override their environment.
pub fn debug_launch_key(spec: &ConfigurationSpec) -> Option<&str> {
    if !matches!(
        spec.kind,
        ConfigurationType::PhpScript | ConfigurationType::PhpBuiltInServer
    ) {
        return None;
    }
    if !spec.php.directives.iter().any(|d| {
        (d.name == "xdebug.mode" && d.value == "debug")
            || (d.name == "xdebug.remote_enable" && d.value == "1")
            || d.name == "zend_debugger.expose_remotely"
    }) {
        return None;
    }
    spec.php.directives.iter().find_map(|d| {
        (d.name == "xdebug.idekey" && d.value.starts_with("RUSTPHP-") && !d.value.is_empty())
            .then_some(d.value.as_str())
    })
}

fn spec_pairs(spec: &ConfigurationSpec) -> Vec<(String, String)> {
    spec.path_mappings
        .iter()
        .map(|(local, remote)| (local.clone(), remote.clone()))
        .collect()
}

/// Binds a lowered PHP Script / built-in server (`Program { php, args }`) to
/// its interpreter: a local interpreter's executable and `-c`/`-d` options,
/// or a remote target's wrapped command (`docker run …`, `ssh …`) with paths
/// translated. Other configurations pass through unchanged.
pub fn bind_launch(
    lowered: RunConfig,
    lookup: &dyn PhpInterpreterLookup,
    project_root: &Path,
) -> Result<BoundLaunch, String> {
    let bound = bind_launch_owned(lowered, lookup, project_root)?;
    if bound.managed_server.is_some() {
        return Err("This target requires the owned managed PHP server launcher".into());
    }
    if bound.password_command.is_some() {
        return Err("SSH password authentication requires the owned PHP Run launcher; this launcher does not retain credentials".into());
    }
    Ok(bound)
}

/// Owned variant for callers that prepare and retain credentials through
/// RunSession::retain_until_retired. Pure command binding does not read secrets.
pub fn bind_launch_owned(
    lowered: RunConfig,
    lookup: &dyn PhpInterpreterLookup,
    project_root: &Path,
) -> Result<BoundLaunch, String> {
    // Sail runs `vendor/bin/sail artisan …`, which executes PHP inside the
    // application container: the program is the Sail script, never a PHP
    // interpreter to substitute.
    let Some(spec) = lowered
        .type_options
        .clone()
        .filter(|spec| spec.kind.is_php())
        .filter(|spec| !(spec.kind == ConfigurationType::Artisan && spec.php.sail))
    else {
        return Ok(BoundLaunch {
            config: lowered,
            mapper: PathMapper::default(),
            password_command: None,
            managed_server: None,
        });
    };
    let mut pairs = spec_pairs(&spec);
    let RunConfigKind::Program { args, .. } = &lowered.kind else {
        return Ok(BoundLaunch {
            mapper: PathMapper::new(pairs.iter().map(|(l, r)| (l.as_str(), r.as_str()))),
            config: lowered,
            password_command: None,
            managed_server: None,
        });
    };
    let mut config = lowered.clone();
    let mut password_command = None;
    let debug_key = debug_launch_key(&spec).map(str::to_owned);
    let mut php_args = args.clone();
    if let Some(key) = &debug_key {
        let directive = |name: &str| {
            spec.php
                .directives
                .iter()
                .rev()
                .find(|d| d.name == name)
                .map(|d| d.value.as_str())
        };
        let host = directive("xdebug.client_host").unwrap_or("127.0.0.1");
        let port = directive("xdebug.client_port").unwrap_or("9003");
        let kind = if spec
            .php
            .directives
            .iter()
            .any(|d| d.name == "xdebug.remote_enable")
        {
            super::debug_connection::DebuggerKind::Xdebug2
        } else if spec
            .php
            .directives
            .iter()
            .any(|d| d.name == "zend_debugger.expose_remotely")
        {
            super::debug_connection::DebuggerKind::ZendDebugger
        } else {
            super::debug_connection::DebuggerKind::Xdebug3
        };
        let host = if kind == super::debug_connection::DebuggerKind::Xdebug2 {
            directive("xdebug.remote_host").unwrap_or(host)
        } else {
            host
        };
        let port = config
            .env
            .get("RUSTPHP_DEBUG_PORT")
            .map(String::as_str)
            .or_else(|| directive("xdebug.remote_port"))
            .unwrap_or(port)
            .parse()
            .map_err(|_| "Invalid debug port")?;
        config.env.extend(
            super::debug_connection::environment_with_kind(kind, host, port, key, false)
                .map_err(|e| e.to_string())?,
        );
        if spec.kind == ConfigurationType::PhpScript {
            config.env.insert("XDEBUG_TRIGGER".into(), key.clone());
            config.env.insert("XDEBUG_SESSION".into(), key.clone());
        } else {
            // Do not debug the server itself or every request; the browser
            // supplies the trigger for the request being debugged.
            for name in ["XDEBUG_TRIGGER", "XDEBUG_SESSION", "QUERY_STRING"] {
                config.env.remove(name);
            }
            if let Some(config) = config.env.get_mut("XDEBUG_CONFIG") {
                *config = config.replace("remote_autostart=1", "remote_autostart=0");
            }
            for arg in &mut php_args {
                if arg == "-dxdebug.remote_autostart=1" {
                    *arg = "-dxdebug.remote_autostart=0".into();
                }
                if arg == "-dxdebug.start_with_request=yes" {
                    *arg = "-dxdebug.start_with_request=trigger".into();
                }
            }
        }
    }
    match select_runtime(&spec, lookup)? {
        PhpRuntime::Executable(php) => {
            config.kind = RunConfigKind::Program {
                program: php,
                args: php_args,
            };
        }
        PhpRuntime::Interpreter(interpreter) => {
            // The parameters go inside the (possibly wrapped) PHP command.
            php_args.extend(RunConfig::split_args(&lowered.parameters));
            if interpreter.target.is_remote() {
                // `-dname=/local/path` (e.g. the scratch autoloader) names a target path.
                for arg in &mut php_args {
                    let Some((name, value)) = arg
                        .strip_prefix("-d")
                        .and_then(|directive| directive.split_once('='))
                    else {
                        continue;
                    };
                    if Path::new(value).is_absolute() {
                        if let Some(remote) =
                            interpreter.map_to_remote(project_root, Path::new(value))
                        {
                            *arg = format!("-d{name}={remote}");
                        }
                    }
                }
            }
            let remote_server =
                spec.kind == ConfigurationType::PhpBuiltInServer && interpreter.target.is_remote();
            if remote_server {
                if let Some(plan) = super::configured_server::plan(&lowered, lookup, project_root)?
                {
                    return Ok(BoundLaunch {
                        config: lowered.clone(),
                        mapper: plan.mapper.clone(),
                        password_command: None,
                        managed_server: Some(plan),
                    });
                }
                match &interpreter.target {
                    rustphp_project::php::PhpTarget::Docker(_)
                    | rustphp_project::php::PhpTarget::Compose(
                        rustphp_project::php::ComposeTarget {
                            mode: rustphp_project::php::ComposeMode::Run,
                            ..
                        },
                    ) => {}
                    rustphp_project::php::PhpTarget::Compose(_) => {
                        return Err(
                            "Docker Compose Exec cannot publish a built-in server port".into()
                        );
                    }
                    _ => {
                        return Err("Remote built-in PHP servers require Docker or Compose Run; SSH and WSL need port forwarding".into());
                    }
                }
                if !matches!(spec.host.trim(), "localhost" | "127.0.0.1") {
                    return Err("Remote built-in PHP servers require a loopback host".into());
                }
                let address = php_args
                    .iter()
                    .rposition(|arg| arg == "-S")
                    .and_then(|index| php_args.get_mut(index + 1))
                    .ok_or("Missing built-in PHP server address")?;
                *address = format!("0.0.0.0:{}", spec.port);
            }
            let cwd = lowered.working_dir_in(project_root);
            if interpreter.target.is_remote()
                && interpreter.map_to_remote(project_root, &cwd).is_none()
            {
                return Err("The PHP Run working directory has no interpreter path mapping".into());
            }
            let mut command = if let Some(key) = debug_key.as_ref().filter(|_| {
                spec.kind == ConfigurationType::PhpScript && interpreter.target.is_remote()
            }) {
                let kind = interpreter.debugger_kind.unwrap_or_else(|| {
                    if spec
                        .php
                        .directives
                        .iter()
                        .any(|d| d.name == "xdebug.remote_enable")
                    {
                        super::debug_connection::DebuggerKind::Xdebug2
                    } else if spec
                        .php
                        .directives
                        .iter()
                        .any(|d| d.name == "zend_debugger.expose_remotely")
                    {
                        super::debug_connection::DebuggerKind::ZendDebugger
                    } else {
                        super::debug_connection::DebuggerKind::Xdebug3
                    }
                });
                let port = config
                    .env
                    .get("RUSTPHP_DEBUG_PORT")
                    .and_then(|port| port.parse().ok())
                    .or_else(|| {
                        spec.php
                            .directives
                            .iter()
                            .find(|d| {
                                d.name == "xdebug.client_port" || d.name == "xdebug.remote_port"
                            })
                            .and_then(|d| d.value.parse().ok())
                    })
                    .unwrap_or(9003);
                let environment: Vec<_> = config.load_env(project_root).0.into_iter().collect();
                super::debug_connection::command_with_kind(
                    &interpreter,
                    project_root,
                    &cwd,
                    &php_args,
                    &environment,
                    &[],
                    true,
                    port,
                    key,
                    false,
                    kind,
                    true,
                )
                .map_err(|error| error.to_string())?
            } else {
                interpreter.command_line_with(
                    project_root,
                    &php_args,
                    Some(&cwd),
                    debug_key.is_some(),
                )?
            };
            if remote_server {
                super::preview::publish_port(&mut command, &interpreter.target, spec.port)?;
            }
            if debug_key.is_some()
                && remote_server
                && spec
                    .php
                    .directives
                    .iter()
                    .any(|d| d.name == "xdebug.mode" && d.value == "debug")
            {
                // The host process environment is not automatically forwarded by
                // Docker/Compose. Supply Xdebug's override in the container too.
                let env_option = match &interpreter.target {
                    rustphp_project::php::PhpTarget::Docker(_) => {
                        command.args.iter().position(|arg| arg == "--entrypoint=")
                    }
                    rustphp_project::php::PhpTarget::Compose(_) => {
                        command.args.iter().position(|arg| arg == "--")
                    }
                    _ => None,
                };
                if let Some(index) = env_option {
                    command
                        .args
                        .splice(index..index, ["-e".into(), "XDEBUG_MODE=debug".into()]);
                }
            }
            if command.password_key.is_some() {
                password_command = Some(command.clone());
            }
            config.kind = RunConfigKind::Program {
                program: command.program,
                args: command.args,
            };
            config.parameters.clear();
            if let Some(cwd) = command.cwd {
                config.working_dir = Some(cwd);
            }
            for (name, value) in command.env {
                config.env.insert(name, value);
            }
            if interpreter.target.is_remote() {
                pairs.extend(
                    interpreter
                        .mappings(project_root)
                        .into_iter()
                        .map(|mapping| {
                            (mapping.local.to_string_lossy().into_owned(), mapping.remote)
                        }),
                );
            }
        }
    }
    Ok(BoundLaunch {
        mapper: PathMapper::new(pairs.iter().map(|(l, r)| (l.as_str(), r.as_str()))),
        config,
        password_command,
        managed_server: None,
    })
}

#[cfg(all(test, unix))]
#[path = "ssh_fixture.rs"]
pub(crate) mod ssh_fixture;

#[cfg(all(test, unix))]
mod credential_tests {
    use super::ssh_fixture as fixture;
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn owned_native_run_authenticates_and_retires_bridge_on_stop() {
        let Some(php) = which::which("php").ok() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (ssh, helper) = fixture::scripts(dir.path());
        let script = dir.path().join("script.php");
        std::fs::write(&script, "<?php echo 'native PHP';\n").unwrap();
        let interpreter = fixture::interpreter(dir.path(), &php);
        let mut registry = PhpInterpreterRegistry {
            project: Some(interpreter.name.clone()),
            ..Default::default()
        };
        registry.interpreters.interpreters.push(interpreter);
        let cfg = rustphp_project::configuration_types::php_script_config(&script);
        let lowered = cfg
            .type_options
            .as_ref()
            .unwrap()
            .materialize_at(&cfg, dir.path())
            .unwrap();
        assert!(bind_launch(lowered.clone(), &registry, dir.path())
            .unwrap_err()
            .contains("owned PHP Run"));
        let mut bound = bind_launch_owned(lowered, &registry, dir.path()).unwrap();
        let line = bound.password_command.as_mut().unwrap();
        line.program = ssh.clone();
        line.env.extend(fixture::env(dir.path()));
        if let RunConfigKind::Program { program, .. } = &mut bound.config.kind {
            *program = ssh;
        }
        bound.config.env.extend(fixture::env(dir.path()));
        bound
            .config
            .env
            .insert("RUSTPHP_RUN_FIXTURE_HANG".into(), "1".into());
        let bridge = bound
            .prepare_credentials_with_helper(Some(&helper))
            .unwrap()
            .unwrap();
        let address = bound.config.env["RUSTPHP_ASKPASS_ADDR"].clone();
        assert!(!format!("{:?}", bound.config).contains(fixture::SECRET));
        let mut session = crate::RunSession::spawn(701, &bound.config, None, dir.path());
        session.retain_until_retired(Box::new(bridge));
        fixture::wait_for(&dir.path().join("started"));
        session.stop();
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.owns_process() {
            assert!(Instant::now() < deadline);
            session.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        fixture::retired(&address);
        bound.config.env.remove("RUSTPHP_RUN_FIXTURE_HANG");
        let bridge = bound
            .prepare_credentials_with_helper(Some(&helper))
            .unwrap()
            .unwrap();
        let address = bound.config.env["RUSTPHP_ASKPASS_ADDR"].clone();
        let mut session = crate::RunSession::spawn(702, &bound.config, None, dir.path());
        session.retain_until_retired(Box::new(bridge));
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.owns_process() {
            assert!(Instant::now() < deadline);
            session.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(session.status, crate::SessionStatus::Exited(0));
        assert!(session
            .output
            .iter()
            .any(|chunk| chunk.text.contains("native PHP")));
        fixture::retired(&address);
    }
}
