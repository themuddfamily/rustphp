//! Configured persistent-target PHP servers, owned by the normal Run lifecycle.
use super::{
    debug_connection,
    interpreter::{select_runtime, PhpInterpreterLookup, PhpRuntime},
    preview::{RemoteRelay, REMOTE_GUARD, REMOTE_SUPERVISOR},
};
use rustphp_project::{
    configuration_types::ConfigurationType,
    php::{CommandLine, ComposeMode, PhpTarget},
    RunConfig, RunConfigKind,
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Plan {
    pub command: CommandLine,
    pub port: u16,
    pub mapper: super::PathMapper,
}
/// None means the existing local/container-published launcher owns this target.
/// Planning performs no network, process, credential or file writes.
pub fn plan(
    cfg: &RunConfig,
    lookup: &dyn PhpInterpreterLookup,
    root: &Path,
) -> Result<Option<Plan>, String> {
    let Some(spec) = cfg
        .type_options
        .as_ref()
        .filter(|spec| spec.kind == ConfigurationType::PhpBuiltInServer)
    else {
        return Ok(None);
    };
    let PhpRuntime::Interpreter(interpreter) = select_runtime(spec, lookup)? else {
        return Ok(None);
    };
    if !interpreter.target.is_remote()
        || matches!(
            &interpreter.target,
            PhpTarget::Docker(_)
                | PhpTarget::Compose(rustphp_project::php::ComposeTarget {
                    mode: ComposeMode::Run,
                    ..
                })
        )
    {
        return Ok(None);
    }
    if !matches!(spec.host.trim(), "127.0.0.1" | "localhost") || spec.port == 0 {
        return Err("Remote configured PHP servers require a nonzero host-loopback port".into());
    }
    let debug_key = cfg
        .env
        .get("RUSTPHP_DEBUG_KEY")
        .map(String::as_str)
        .or_else(|| super::interpreter::debug_launch_key(spec));
    let lowered = spec.materialize_at(cfg, root)?;
    let RunConfigKind::Program { args, .. } = &lowered.kind else {
        return Err("Missing PHP server command".into());
    };
    let mappings = interpreter.mappings(root);
    let map = |path: &Path| -> Result<String, String> {
        let mut normalized = std::path::PathBuf::new();
        for component in path.components() {
            match component {
                std::path::Component::ParentDir => {
                    normalized.pop();
                }
                std::path::Component::CurDir => {}
                other => normalized.push(other.as_os_str()),
            }
        }
        interpreter
            .map_to_remote(root, &normalized)
            .filter(|path| path.starts_with('/'))
            .ok_or_else(|| format!("{} has no mapped Unix target path", path.display()))
    };
    let cwd = lowered.working_dir_in(root);
    let remote_root = map(root)?;
    let remote_cwd = map(&cwd)?;
    for configured in [&spec.php.document_root, &spec.php.router_script] {
        if !configured.trim().is_empty() {
            let path = Path::new(configured);
            map(&if path.is_absolute() {
                path.to_path_buf()
            } else {
                cwd.join(path)
            })?;
        }
    }
    let mut server_args = Vec::new();
    for arg in RunConfig::split_args(&cfg.interpreter_options) {
        if Path::new(&arg).is_absolute() {
            server_args.push(map(Path::new(&arg))?);
        } else if let Some((name, value)) = arg.split_once('=') {
            if Path::new(value).is_absolute() {
                server_args.push(format!("{name}={}", map(Path::new(value))?));
            } else {
                server_args.push(arg);
            }
        } else {
            server_args.push(arg);
        }
    }
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "-S" {
            args.next().ok_or("Missing server address")?;
            continue;
        }
        if let Some((name, value)) = arg.strip_prefix("-d").and_then(|arg| arg.split_once('=')) {
            if Path::new(value).is_absolute() {
                server_args.push(format!("-d{name}={}", map(Path::new(value))?));
                continue;
            }
        }
        if (!spec.php.document_root.is_empty() && arg == &spec.php.document_root)
            || (!spec.php.router_script.is_empty() && arg == &spec.php.router_script)
        {
            server_args.push(map(&cwd.join(arg))?);
            continue;
        }
        server_args.push(if Path::new(arg).is_absolute() {
            map(Path::new(arg))?
        } else {
            arg.clone()
        });
    }
    server_args.extend(RunConfig::split_args(&lowered.parameters));
    if debug_key.is_some() {
        for arg in &mut server_args {
            if arg == "-dxdebug.start_with_request=yes" {
                *arg = "-dxdebug.start_with_request=trigger".into();
            }
            if arg == "-dxdebug.remote_autostart=1" {
                *arg = "-dxdebug.remote_autostart=0".into();
            }
        }
    }
    let php = interpreter.php_prefix(debug_key.is_some() || spec.php.use_xdebug);
    // Interpreter paths/ini are already target-native by model contract.
    let control_php = interpreter.php_prefix(false);
    let environment: Vec<_> = lowered.load_env(root).0.into_iter().collect();
    if environment.iter().any(|(name, _)| {
        name.is_empty()
            || name.as_bytes()[0].is_ascii_digit()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    }) {
        return Err("Invalid configured server environment variable".into());
    }
    let mut config = serde_json::json!({"root":remote_root,"cwd":remote_cwd,"reload":false,"debug":debug_key.is_some(),"php":control_php,"guard":REMOTE_GUARD,"server_php":php,"server_args":server_args,"request_timeout":if debug_key.is_some() {3600} else {30},"environment":environment.iter().cloned().collect::<std::collections::BTreeMap<_,_>>()});
    // Guard/supervisor must never initiate their own debugger sessions.
    let control_php = config["php"].as_array_mut().unwrap();
    control_php.extend(
        [
            "-dxdebug.mode=off",
            "-dxdebug.start_with_request=no",
            "-dxdebug.remote_enable=0",
            "-dxdebug.remote_autostart=0",
        ]
        .map(|arg| serde_json::Value::String(arg.into())),
    );
    let command_args = vec![
        "-dxdebug.start_with_request=no".into(),
        "-dxdebug.remote_enable=0".into(),
        "-dxdebug.remote_autostart=0".into(),
        "-r".into(),
        REMOTE_SUPERVISOR.into(),
        "--".into(),
        config.to_string(),
    ];
    let command = if let Some(key) = debug_key {
        let port = cfg
            .env
            .get("RUSTPHP_DEBUG_PORT")
            .and_then(|port| port.parse().ok())
            .or_else(|| {
                spec.php
                    .directives
                    .iter()
                    .find(|d| {
                        matches!(d.name.as_str(), "xdebug.client_port" | "xdebug.remote_port")
                    })
                    .and_then(|d| d.value.parse().ok())
            })
            .unwrap_or(spec.php.xdebug_port);
        let kind = cfg
            .env
            .get("RUSTPHP_DEBUG_KIND")
            .and_then(|kind| serde_json::from_str(kind).ok())
            .unwrap_or_else(|| {
                debug_connection::DebuggerKind::select(interpreter.debugger_kind, None)
            });
        debug_connection::supervisor_command(
            &interpreter,
            root,
            &cwd,
            &command_args,
            &environment,
            port,
            key,
            kind,
        )
        .map_err(|e| e.to_string())?
    } else {
        interpreter.command_line(root, &command_args, Some(&cwd))?
    };
    Ok(Some(Plan {
        command,
        port: spec.port,
        mapper: super::PathMapper::new(
            mappings
                .iter()
                .map(|m| (m.local.to_str().unwrap_or_default(), m.remote.as_str())),
        ),
    }))
}

pub type Readiness = Arc<AtomicBool>;
pub type DebugHost = Arc<std::sync::Mutex<Option<String>>>;

pub fn spawn(id: u64, cfg: &RunConfig, plan: Plan) -> (crate::RunSession, Readiness, DebugHost) {
    let readiness = Arc::new(AtomicBool::new(false));
    let ready = readiness.clone();
    let debug_host = Arc::new(std::sync::Mutex::new(None));
    let resolved_host = debug_host.clone();
    let session = crate::RunSession::spawn_managed_service(
        id,
        &cfg.name,
        "PHP server through owned remote HTTP relay",
        move |cancel, output| {
            if cancel.load(Ordering::Acquire) {
                return Ok(0);
            }
            let listener = std::net::TcpListener::bind(("127.0.0.1", plan.port))
                .map_err(|e| format!("Cannot bind configured PHP server loopback port: {e}"))?;
            let mut relay = RemoteRelay::start_owned(
                plan.command,
                listener,
                Some(cancel.clone()),
                Some(output.clone()),
                None,
            )?;
            *resolved_host
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = relay.debug_host.clone();
            ready.store(true, Ordering::Release);
            let _ = output.send(crate::OutputChunk {
                kind: crate::OutputKind::System,
                text: format!("PHP server ready at http://127.0.0.1:{}\n", plan.port),
            });
            while !cancel.load(Ordering::Acquire) && relay.running() {
                std::thread::sleep(Duration::from_millis(20));
            }
            ready.store(false, Ordering::Release);
            drop(relay);
            if cancel.load(Ordering::Acquire) {
                Ok(0)
            } else {
                Err("Remote PHP server or its owned transport stopped".into())
            }
        },
    );
    (session, readiness, debug_host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::{
        configuration_types::ConfigurationSpec,
        php::{ComposeTarget, PathMapping, PhpInterpreter, SshTarget, VagrantTarget, WslTarget},
    };
    fn planned(target: PhpTarget, debug: bool) -> Plan {
        let root = Path::new("/project");
        let mut interpreter = PhpInterpreter::remote("remote", target, "php");
        interpreter.path_mappings = vec![PathMapping::new(root, "/srv/app")];
        let mut registry = super::super::PhpInterpreterRegistry::default();
        registry.interpreters.interpreters.push(interpreter);
        registry.project = Some("remote".into());
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpBuiltInServer);
        spec.host = "localhost".into();
        spec.port = 8091;
        spec.php.document_root = "public".into();
        spec.php.router_script = "router.php".into();
        let mut cfg = RunConfig {
            type_options: Some(spec),
            ..Default::default()
        };
        cfg.env.insert("CUSTOM".into(), "quoted ' value".into());
        if debug {
            cfg.env.extend([
                ("RUSTPHP_DEBUG_KEY".into(), "RUSTPHP-test".into()),
                ("RUSTPHP_DEBUG_PORT".into(), "9011".into()),
                ("RUSTPHP_DEBUG_KIND".into(), "\"Xdebug2\"".into()),
            ]);
        }
        plan(&cfg, &registry, root).unwrap().unwrap()
    }
    #[test]
    fn persistent_transports_use_guarded_mapped_server_and_selected_debug_route() {
        let vagrant = tempfile::tempdir().unwrap();
        std::fs::write(
            vagrant.path().join("Vagrantfile"),
            "Vagrant.configure('2') {}\n",
        )
        .unwrap();
        for target in [
            PhpTarget::Ssh(SshTarget {
                host: "fixture.invalid".into(),
                ..Default::default()
            }),
            PhpTarget::Wsl(WslTarget::default()),
            PhpTarget::Vagrant(VagrantTarget {
                vagrantfile_dir: vagrant.path().into(),
                ..Default::default()
            }),
            PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                mode: ComposeMode::Exec,
                ..Default::default()
            }),
        ] {
            let configured = planned(target, true);
            assert_eq!(configured.port, 8091);
            let text = configured.command.args.join(" ");
            assert!(text.contains("/srv/app/public"));
            assert!(text.contains("/srv/app/router.php"));
            assert!(text.contains("RUSTPHP_SERVER_XDEBUG_CONFIG"));
            assert!(text.contains("remote_host="));
            assert!(text.contains("posix_setsid"));
            assert!(text.contains("server_args"));
            assert!(text.contains("CUSTOM"));
            assert!(text.contains("request_timeout"));
        }
    }
    #[test]
    fn unmapped_router_and_public_bind_are_refused_before_spawn() {
        let root = Path::new("/project");
        let mut interpreter = PhpInterpreter::remote(
            "ssh",
            PhpTarget::Ssh(SshTarget {
                host: "fixture.invalid".into(),
                ..Default::default()
            }),
            "php",
        );
        interpreter.path_mappings = vec![PathMapping::new(root, "/srv/app")];
        let mut registry = super::super::PhpInterpreterRegistry::default();
        registry.interpreters.interpreters.push(interpreter);
        registry.project = Some("ssh".into());
        let mut cfg = RunConfig::default();
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpBuiltInServer);
        spec.host = "127.0.0.1".into();
        spec.port = 8091;
        spec.php.router_script = "/unmapped/router.php".into();
        cfg.type_options = Some(spec);
        assert!(plan(&cfg, &registry, root).is_err());
        cfg.type_options.as_mut().unwrap().php.router_script.clear();
        cfg.type_options.as_mut().unwrap().host = "0.0.0.0".into();
        assert!(plan(&cfg, &registry, root).is_err());
    }
    #[test]
    fn browser_readiness_waits_for_target_and_uses_resolved_zend_host() {
        use super::super::web::{BuiltinServer, ServerPoll};
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpBuiltInServer);
        spec.host = "127.0.0.1".into();
        spec.port = 8091;
        let mut pending = BuiltinServer::from_spec(1, &spec, false).unwrap();
        pending.readiness = Some(Arc::new(AtomicBool::new(false)));
        assert_eq!(pending.poll(), ServerPoll::Waiting);
        pending.url = "http://127.0.0.1:8091/?start_debug=1&debug_host=127.0.0.1".into();
        pending.resolved_debug_host =
            Some(Arc::new(std::sync::Mutex::new(Some("172.20.0.1".into()))));
        assert!(pending.browser_url().contains("debug_host=172.20.0.1"));
    }
}

#[cfg(test)]
mod existing_container_server_tests {
    use super::*;
    #[test]
    fn configured_server_uses_guarded_exec_without_container_creation_or_publish() {
        let root: &Path = &crate::test_paths::abs("/project");
        let target = rustphp_project::php::ContainerExecTarget {
            container_id: "b".repeat(64),
            context: "default".into(),
            daemon_host: "unix:///socket".into(),
            docker: None,
            user: None,
            workspace_root: "/app".into(),
            workspace_local: root.into(),
            control_php: "php".into(),
            devcontainer_environment: None,
        };
        let interpreter = rustphp_project::php::PhpInterpreter::remote(
            "existing",
            PhpTarget::ContainerExec(target),
            "php",
        );
        let mut registry = super::super::PhpInterpreterRegistry::default();
        registry.interpreters.interpreters.push(interpreter);
        registry.project = Some("existing".into());
        let mut spec = rustphp_project::configuration_types::ConfigurationSpec::new(
            ConfigurationType::PhpBuiltInServer,
        );
        spec.host = "127.0.0.1".into();
        spec.port = 8091;
        spec.php.document_root = "public".into();
        let cfg = RunConfig {
            type_options: Some(spec),
            ..Default::default()
        };
        let plan = plan(&cfg, &registry, root).unwrap().unwrap();
        assert_eq!(
            plan.command.args,
            [rustphp_project::php::container_exec::HELPER_FLAG]
        );
        let payload = &plan.command.env[0].1;
        assert!(payload.contains("server_args"));
        assert!(payload.contains("/app/public"));
        assert!(!plan
            .command
            .args
            .iter()
            .any(|arg| matches!(arg.as_str(), "run" | "stop" | "rm")));
    }
}
