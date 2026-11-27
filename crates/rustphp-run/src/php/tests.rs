use super::*;
use rustphp_project::configuration_types::ConfigurationType;
use rustphp_project::php::{
    ComposeMode, ComposeTarget, DockerTarget, IniDirective, PhpInterpreter, PhpTarget, WslTarget,
};
use rustphp_project::RunConfigKind;
use std::path::PathBuf;

fn registry(interpreters: Vec<PhpInterpreter>, project: Option<&str>) -> PhpInterpreterRegistry {
    let mut registry = PhpInterpreterRegistry::default();
    registry.interpreters.interpreters = interpreters;
    registry.project = project.map(str::to_string);
    registry
}

fn program(cfg: &RunConfig) -> (PathBuf, Vec<String>) {
    match &cfg.kind {
        RunConfigKind::Program { program, args } => (program.clone(), args.clone()),
        other => panic!("{other:?}"),
    }
}

fn lowered(cfg: &RunConfig) -> RunConfig {
    cfg.type_options.as_ref().unwrap().materialize(cfg).unwrap()
}

#[test]
fn interpreter_selection_order() {
    let mut local = PhpInterpreter::local("PHP 8.4", crate::test_paths::abs("/opt/php84/bin/php"));
    local.options.push(IniDirective::new("memory_limit", "2G"));
    let other = PhpInterpreter::local("PHP 8.3", crate::test_paths::abs("/opt/php83/bin/php"));
    let registry = registry(vec![local, other], Some("PHP 8.4"));
    let root: &Path = &crate::test_paths::abs("/p");
    let mut cfg = php_script_config(&crate::test_paths::abs("/p/index.php"));
    cfg.parameters = "x".into();
    // Project interpreter (.rustphp/php.xml) by default, with its -d options.
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    assert_eq!(
        program(&bound.config),
        (
            crate::test_paths::abs("/opt/php84/bin/php"),
            vec![
                "-d".into(),
                "memory_limit=2G".into(),
                crate::test_paths::abs_str("/p/index.php"),
                "x".into()
            ]
        )
    );
    assert!(bound.config.parameters.is_empty());
    // An explicit executable beats the project interpreter.
    cfg.type_options.as_mut().unwrap().executable = crate::test_paths::abs("/usr/bin/php8.4");
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    assert_eq!(
        program(&bound.config).0,
        crate::test_paths::abs("/usr/bin/php8.4")
    );
    // A configured interpreter beats both.
    cfg.type_options.as_mut().unwrap().php.interpreter_id = "PHP 8.3".into();
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    assert_eq!(
        program(&bound.config).0,
        crate::test_paths::abs("/opt/php83/bin/php")
    );
    cfg.type_options.as_mut().unwrap().php.interpreter_id = "missing".into();
    assert!(bind_launch(lowered(&cfg), &registry, root).is_err());
    // Nothing configured: php on PATH.
    let plain = php_script_config(&crate::test_paths::abs("/p/index.php"));
    let bound = bind_launch(lowered(&plain), &PathInterpreter, root).unwrap();
    assert_eq!(program(&bound.config).0, PathBuf::from("php"));
}

#[test]
fn docker_interpreters_wrap_the_command_and_map_links_back() {
    let root: &Path = &crate::test_paths::abs("/home/me/app");
    let docker = PhpInterpreter::remote(
        "Docker php:8.4-cli",
        PhpTarget::Docker(DockerTarget {
            image: "php:8.4-cli".into(),
            docker: None,
            network: None,
            volumes: Vec::new(),
            run_options: String::new(),
        }),
        "php",
    );
    let registry = registry(vec![docker], Some("Docker php:8.4-cli"));
    let mut cfg = scratch_config(&root.join("bin/tool.php"), root);
    cfg.working_dir = Some(root.join("bin"));
    let spec = cfg.type_options.as_mut().unwrap();
    spec.php.directives.push(PhpDirective {
        name: "auto_prepend_file".into(),
        value: crate::test_paths::abs_str("/home/me/app/vendor/autoload.php"),
    });
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    let (docker, args) = program(&bound.config);
    assert_eq!(docker, PathBuf::from("docker"));
    let joined = args.join(" ");
    assert!(
        joined.starts_with(&format!("run --rm -i -v {}:/opt/project", root.display())),
        "{joined}"
    );
    assert!(joined.contains("-w /opt/project/bin"), "{joined}");
    assert!(
        joined.ends_with("php:8.4-cli php -dauto_prepend_file=/opt/project/vendor/autoload.php /opt/project/bin/tool.php"),
        "{joined}"
    );
    // Container paths in the output open the project files.
    let line = "PHP Warning:  x in /opt/project/bin/tool.php on line 3";
    let links = php_file_links(line);
    assert_eq!(
        bound.mapper.map(&links[0].1),
        crate::test_paths::abs("/home/me/app/bin/tool.php")
    );
}

#[test]
fn scratches_run_from_the_project_root_with_the_autoloader() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let scratch = root.join("scratch_1.php");
    let cfg = scratch_config(&scratch, root);
    assert_eq!(cfg.working_dir.as_deref(), Some(root));
    assert!(cfg.type_options.as_ref().unwrap().php.directives.is_empty());
    std::fs::create_dir(root.join("vendor")).unwrap();
    std::fs::write(root.join("vendor/autoload.php"), "<?php\n").unwrap();
    let cfg = scratch_config(&scratch, root);
    let (_, args) = program(&cfg);
    assert_eq!(
        args[0],
        format!(
            "-dauto_prepend_file={}",
            root.join("vendor").join("autoload.php").display()
        )
    );
    assert_eq!(
        cfg.type_options.as_ref().unwrap().kind,
        ConfigurationType::PhpScript
    );
}

#[test]
fn debug_launches_forward_xdebug_and_map_docker_hosts_without_executing() {
    let root: &Path = &crate::test_paths::abs("/home/me/app");
    let key = "RUSTPHP-321-7";
    let mut cfg = php_script_config(&root.join("main.php"));
    let spec = cfg.type_options.as_mut().unwrap();
    for (name, value) in [
        ("xdebug.mode", "debug"),
        ("xdebug.start_with_request", "yes"),
        ("xdebug.client_host", "host.docker.internal"),
        ("xdebug.client_port", "9017"),
        ("xdebug.idekey", key),
    ] {
        spec.php.directives.push(PhpDirective {
            name: name.into(),
            value: value.into(),
        });
    }
    let docker = PhpInterpreter::remote(
        "Docker",
        PhpTarget::Docker(DockerTarget {
            image: "php:8.4-cli".into(),
            ..DockerTarget::default()
        }),
        "php",
    );
    let bound = bind_launch(lowered(&cfg), &registry(vec![docker], Some("Docker")), root).unwrap();
    let (_, args) = program(&bound.config);
    assert!(args.contains(&"-dxdebug.client_port=9017".into()));
    assert!(args.contains(&format!("-dxdebug.idekey={key}")));
    assert!(args.contains(&"env".into()));
    assert!(args.contains(&"XDEBUG_MODE=debug".into()));
    if cfg!(target_os = "linux") {
        assert!(args.contains(&"--add-host=host.docker.internal:host-gateway".into()));
    }
    assert!(args.contains(&"/opt/project/main.php".into()));
    assert_eq!(bound.config.env["XDEBUG_TRIGGER"], key);
    assert!(bound.config.env["XDEBUG_CONFIG"].contains("client_host=host.docker.internal"));
    assert_eq!(
        bound.mapper.map(Path::new("/opt/project/main.php")),
        root.join("main.php")
    );

    // Compose resolves the gateway and sets debug variables in its child.
    let mut compose = PhpInterpreter::remote(
        "Compose",
        PhpTarget::Compose(ComposeTarget {
            service: "web".into(),
            ..ComposeTarget::default()
        }),
        "php",
    );
    compose.path_mappings = vec![rustphp_project::php::PathMapping::new(root, "/srv/app")];
    let (_, args) = program(
        &bind_launch(
            lowered(&cfg),
            &registry(vec![compose], Some("Compose")),
            root,
        )
        .unwrap()
        .config,
    );
    let separator = args.iter().position(|arg| arg == "--").unwrap();
    assert!(args[..separator]
        .windows(2)
        .any(|pair| pair == ["-w", "/srv/app"]));
    assert_eq!(&args[separator + 1..separator + 4], ["web", "sh", "-c"]);
    let child = &args[separator + 4];
    for required in [
        "exec env ",
        "XDEBUG_MODE=debug",
        "client_host=$rustphp_xdebug_host",
        "-dxdebug.client_port=9017",
        "idekey=RUSTPHP-321-7",
        "/srv/app/main.php",
    ] {
        assert!(child.contains(required), "missing {required}: {child}");
    }
}

#[test]
fn debug_server_uses_request_trigger_and_rejects_unpublished_wsl() {
    let root: &Path = &crate::test_paths::abs("/home/me/app");
    let mut cfg = RunConfig {
        type_options: Some(
            rustphp_project::configuration_types::ConfigurationSpec::new(
                ConfigurationType::PhpBuiltInServer,
            ),
        ),
        ..RunConfig::default()
    };
    let spec = cfg.type_options.as_mut().unwrap();
    spec.php.directives.extend([
        PhpDirective {
            name: "xdebug.mode".into(),
            value: "debug".into(),
        },
        PhpDirective {
            name: "xdebug.start_with_request".into(),
            value: "yes".into(),
        },
        PhpDirective {
            name: "xdebug.idekey".into(),
            value: "RUSTPHP-321-8".into(),
        },
    ]);
    assert_eq!(debug_launch_key(spec), Some("RUSTPHP-321-8"));
    let local = bind_launch(lowered(&cfg), &PathInterpreter, root).unwrap();
    let (_, args) = program(&local.config);
    assert!(args.contains(&"-dxdebug.start_with_request=trigger".into()));
    assert!(!local.config.env.contains_key("XDEBUG_TRIGGER"));
    assert_eq!(local.config.env["XDEBUG_MODE"], "debug");

    let mut wsl = PhpInterpreter::remote("WSL", PhpTarget::Wsl(WslTarget::default()), "php");
    wsl.path_mappings = vec![rustphp_project::php::PathMapping::new(root, "/srv/app")];
    assert!(
        bind_launch(lowered(&cfg), &registry(vec![wsl], Some("WSL")), root)
            .unwrap_err()
            .contains("owned managed PHP server launcher")
    );

    // A normal Run, even one with user-configured Xdebug, is not a debug launch.
    cfg.type_options
        .as_mut()
        .unwrap()
        .php
        .directives
        .retain(|d| d.name != "xdebug.idekey");
    let normal = bind_launch(lowered(&cfg), &PathInterpreter, root).unwrap();
    assert!(!normal.config.env.contains_key("XDEBUG_MODE"));
}

#[test]
fn docker_and_compose_run_servers_publish_only_host_loopback_and_preserve_paths() {
    let root: &Path = &crate::test_paths::abs("/home/me/app");
    let mut cfg = RunConfig {
        type_options: Some(
            rustphp_project::configuration_types::ConfigurationSpec::new(
                ConfigurationType::PhpBuiltInServer,
            ),
        ),
        ..RunConfig::default()
    };
    let spec = cfg.type_options.as_mut().unwrap();
    spec.host = "localhost".into();
    spec.port = 8391;
    spec.php.document_root = root.join("public").display().to_string();
    spec.php.router_script = root.join("router.php").display().to_string();

    let docker = PhpInterpreter::remote(
        "Docker",
        PhpTarget::Docker(DockerTarget {
            image: "php:8.4-cli".into(),
            ..Default::default()
        }),
        "php",
    );
    let bound = bind_launch(lowered(&cfg), &registry(vec![docker], Some("Docker")), root).unwrap();
    let (docker_program, args) = program(&bound.config);
    assert_eq!(docker_program, PathBuf::from("docker"));
    let boundary = args.iter().position(|arg| arg == "--entrypoint=").unwrap();
    assert!(args[..boundary]
        .windows(2)
        .any(|pair| pair[0] == "-p" && pair[1] == "127.0.0.1:8391:8391"));
    assert!(args.contains(&"0.0.0.0:8391".into()));
    assert!(args.contains(&"/opt/project/public".into()));
    assert!(args.contains(&"/opt/project/router.php".into()));
    assert_eq!(
        bound.mapper.map(Path::new("/opt/project/index.php")),
        root.join("index.php")
    );

    let mut compose = PhpInterpreter::remote(
        "Compose",
        PhpTarget::Compose(ComposeTarget {
            service: "web".into(),
            mode: ComposeMode::Run,
            ..Default::default()
        }),
        "php",
    );
    compose
        .path_mappings
        .push(rustphp_project::php::PathMapping::new(root, "/srv/app"));
    let bound = bind_launch(
        lowered(&cfg),
        &registry(vec![compose], Some("Compose")),
        root,
    )
    .unwrap();
    let (_, args) = program(&bound.config);
    let boundary = args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(args.first().map(String::as_str), Some("compose"));
    assert!(args[..boundary]
        .windows(2)
        .any(|pair| pair[0] == "-p" && pair[1] == "127.0.0.1:8391:8391"));
    assert_eq!(args[boundary + 1], "web");
    assert!(args.contains(&"/srv/app/public".into()));
    assert_eq!(
        bound.mapper.map(Path::new("/srv/app/index.php")),
        root.join("index.php")
    );
}

#[test]
fn remote_servers_refuse_unpublishable_targets_and_external_hosts() {
    let root: &Path = &crate::test_paths::abs("/home/me/app");
    let mut cfg = RunConfig {
        type_options: Some(
            rustphp_project::configuration_types::ConfigurationSpec::new(
                ConfigurationType::PhpBuiltInServer,
            ),
        ),
        ..RunConfig::default()
    };
    let mut compose = PhpInterpreter::remote(
        "Compose",
        PhpTarget::Compose(ComposeTarget {
            service: "web".into(),
            mode: ComposeMode::Exec,
            ..Default::default()
        }),
        "php",
    );
    let unmapped = super::interpreter::bind_launch_owned(
        lowered(&cfg),
        &registry(vec![compose.clone()], Some("Compose")),
        root,
    )
    .unwrap_err();
    assert_eq!(
        unmapped,
        format!("{} has no mapped Unix target path", root.display())
    );
    compose.path_mappings = vec![rustphp_project::php::PathMapping::new(root, "/srv/app")];
    let mapped = registry(vec![compose], Some("Compose"));
    assert!(
        super::interpreter::bind_launch_owned(lowered(&cfg), &mapped, root)
            .unwrap()
            .managed_server
            .is_some()
    );
    assert!(bind_launch(lowered(&cfg), &mapped, root)
        .unwrap_err()
        .contains("owned managed PHP server launcher"));
    let docker = PhpInterpreter::remote(
        "Docker",
        PhpTarget::Docker(DockerTarget {
            image: "php:8.4-cli".into(),
            network: Some("host".into()),
            ..Default::default()
        }),
        "php",
    );
    assert!(bind_launch(
        lowered(&cfg),
        &registry(vec![docker.clone()], Some("Docker")),
        root
    )
    .is_err());
    cfg.type_options.as_mut().unwrap().host = "0.0.0.0".into();
    assert!(super::interpreter::bind_launch_owned(
        lowered(&cfg),
        &registry(vec![docker], Some("Docker")),
        root
    )
    .unwrap_err()
    .contains("loopback host"));
}

#[test]
fn run_line_is_the_open_tag() {
    assert_eq!(run_line("#!/usr/bin/env php\n<?php\necho 1;\n"), 1);
    assert_eq!(run_line("<html>\n"), 0);
}

#[test]
fn remote_script_binding_uses_owned_reverse_forwarding_for_legacy_debugger() {
    use super::debug_connection::DebuggerKind;
    use rustphp_project::php::{PathMapping, SshTarget};
    let root: &Path = &crate::test_paths::abs("/project");
    let mut interpreter = PhpInterpreter::remote(
        "remote",
        PhpTarget::Ssh(SshTarget {
            host: "fixture.invalid".into(),
            ..Default::default()
        }),
        "php",
    );
    interpreter.debugger_kind = Some(DebuggerKind::Xdebug2);
    interpreter.path_mappings = vec![PathMapping::new(root, "/srv/app")];
    let mut cfg = php_script_config(&root.join("app.php"));
    cfg.type_options.as_mut().unwrap().php.directives.extend([
        rustphp_project::php_run::PhpDirective {
            name: "xdebug.remote_enable".into(),
            value: "1".into(),
        },
        rustphp_project::php_run::PhpDirective {
            name: "xdebug.remote_port".into(),
            value: "9011".into(),
        },
        rustphp_project::php_run::PhpDirective {
            name: "xdebug.idekey".into(),
            value: "RUSTPHP-LEGACY".into(),
        },
    ]);
    let bound = super::interpreter::bind_launch_owned(
        lowered(&cfg),
        &registry(vec![interpreter], Some("remote")),
        root,
    )
    .unwrap();
    let (_, args) = program(&bound.config);
    assert!(args
        .iter()
        .any(|arg| arg == "127.0.0.1:9011:127.0.0.1:9011"));
    assert!(args.join(" ").contains("xdebug.remote_autostart=1"));
    assert!(args.join(" ").contains("/srv/app/app.php"));
    assert!(!args.join(" ").contains("xdebug.start_with_request=yes"));
}

#[test]
fn legacy_server_debugging_keeps_connections_but_requires_request_triggers() {
    for (marker, config_key) in [
        ("xdebug.remote_enable", "XDEBUG_CONFIG"),
        ("zend_debugger.expose_remotely", "QUERY_STRING"),
    ] {
        let mut cfg = RunConfig {
            type_options: Some(
                rustphp_project::configuration_types::ConfigurationSpec::new(
                    ConfigurationType::PhpBuiltInServer,
                ),
            ),
            ..Default::default()
        };
        cfg.type_options.as_mut().unwrap().php.directives.extend([
            PhpDirective {
                name: marker.into(),
                value: "1".into(),
            },
            PhpDirective {
                name: "xdebug.remote_autostart".into(),
                value: "1".into(),
            },
            PhpDirective {
                name: "xdebug.idekey".into(),
                value: "RUSTPHP-LEGACY".into(),
            },
        ]);
        let bound = bind_launch(
            lowered(&cfg),
            &PathInterpreter,
            &crate::test_paths::abs("/project"),
        )
        .unwrap();
        for name in ["XDEBUG_TRIGGER", "XDEBUG_SESSION", "QUERY_STRING"] {
            assert!(!bound.config.env.contains_key(name), "{marker}: {name}");
        }
        let (_, args) = program(&bound.config);
        assert!(!args.contains(&"-dxdebug.remote_autostart=1".into()));
        if config_key == "XDEBUG_CONFIG" {
            assert!(bound.config.env[config_key].contains("remote_autostart=0"));
            assert!(bound.config.env[config_key].contains("idekey=RUSTPHP-LEGACY"));
        }
    }
}
