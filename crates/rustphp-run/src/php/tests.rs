use super::*;
use rustphp_project::configuration_types::ConfigurationType;
use rustphp_project::php::{DockerTarget, IniDirective, PhpInterpreter, PhpTarget};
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
    let mut local = PhpInterpreter::local("PHP 8.4", "/opt/php84/bin/php");
    local.options.push(IniDirective::new("memory_limit", "2G"));
    let other = PhpInterpreter::local("PHP 8.3", "/opt/php83/bin/php");
    let registry = registry(vec![local, other], Some("PHP 8.4"));
    let root = Path::new("/p");
    let mut cfg = php_script_config(Path::new("/p/index.php"));
    cfg.parameters = "x".into();
    // Project interpreter (.rustphp/php.xml) by default, with its -d options.
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    assert_eq!(
        program(&bound.config),
        (
            PathBuf::from("/opt/php84/bin/php"),
            vec![
                "-d".into(),
                "memory_limit=2G".into(),
                "/p/index.php".into(),
                "x".into()
            ]
        )
    );
    assert!(bound.config.parameters.is_empty());
    // An explicit executable beats the project interpreter.
    cfg.type_options.as_mut().unwrap().executable = "/usr/bin/php8.4".into();
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    assert_eq!(program(&bound.config).0, PathBuf::from("/usr/bin/php8.4"));
    // A configured interpreter beats both.
    cfg.type_options.as_mut().unwrap().php.interpreter_id = "PHP 8.3".into();
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    assert_eq!(
        program(&bound.config).0,
        PathBuf::from("/opt/php83/bin/php")
    );
    cfg.type_options.as_mut().unwrap().php.interpreter_id = "missing".into();
    assert!(bind_launch(lowered(&cfg), &registry, root).is_err());
    // Nothing configured: php on PATH.
    let plain = php_script_config(Path::new("/p/index.php"));
    let bound = bind_launch(lowered(&plain), &PathInterpreter, root).unwrap();
    assert_eq!(program(&bound.config).0, PathBuf::from("php"));
}

#[test]
fn docker_interpreters_wrap_the_command_and_map_links_back() {
    let root = Path::new("/home/me/app");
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
        value: "/home/me/app/vendor/autoload.php".into(),
    });
    let bound = bind_launch(lowered(&cfg), &registry, root).unwrap();
    let (docker, args) = program(&bound.config);
    assert_eq!(docker, PathBuf::from("docker"));
    let joined = args.join(" ");
    assert!(
        joined.starts_with("run --rm -i -v /home/me/app:/opt/project"),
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
        PathBuf::from("/home/me/app/bin/tool.php")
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
            root.join("vendor/autoload.php").display()
        )
    );
    assert_eq!(
        cfg.type_options.as_ref().unwrap().kind,
        ConfigurationType::PhpScript
    );
}

#[test]
fn run_line_is_the_open_tag() {
    assert_eq!(run_line("#!/usr/bin/env php\n<?php\necho 1;\n"), 1);
    assert_eq!(run_line("<html>\n"), 0);
}
