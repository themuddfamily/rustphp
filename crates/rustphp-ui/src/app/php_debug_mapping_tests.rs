use super::*;
use rustphp_project::php::{
    project_store_path, DockerTarget, PhpInterpreter, PhpInterpreterList, PhpInterpreters,
    PhpTarget,
};

fn remote(name: &str) -> PhpInterpreter {
    PhpInterpreter::remote(
        name,
        PhpTarget::Docker(DockerTarget {
            image: "php:8.3-cli".into(),
            ..Default::default()
        }),
        "php",
    )
}

fn settings(selected: Option<&str>) -> PhpProjectSettings {
    let mut settings = PhpProjectSettings::default();
    settings.interpreter = selected.map(str::to_owned);
    settings
}

#[test]
fn selected_remote_maps_existing_project_file_without_running_interpreter() {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("index.php"), "<?php").unwrap();
    let interpreters = PhpInterpreters {
        interpreters: vec![remote("selected"), remote("unrelated")],
    };
    let (_, mappings) = selected_interpreter_mappings(
        project.path(),
        "/opt/project/index.php",
        &settings(Some("selected")),
        &interpreters,
    )
    .unwrap();
    assert_eq!(
        PathMapper::new(mappings).to_local("file:///opt/project/index.php"),
        Some(project.path().join("index.php"))
    );
    assert!(selected_interpreter_mappings(
        project.path(),
        "/opt/project/missing.php",
        &settings(Some("selected")),
        &interpreters,
    )
    .is_none());
}

#[test]
fn unselected_missing_local_or_ambiguous_interpreters_leave_connection_unmatched() {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("index.php"), "<?php").unwrap();
    let mut interpreters = PhpInterpreters {
        interpreters: vec![remote("remote"), remote("other")],
    };
    for selected in [None, Some("missing")] {
        assert!(selected_interpreter_mappings(
            project.path(),
            "/opt/project/index.php",
            &settings(selected),
            &interpreters,
        )
        .is_none());
    }
    interpreters.interpreters.push(remote("remote"));
    assert!(selected_interpreter_mappings(
        project.path(),
        "/opt/project/index.php",
        &settings(Some("remote")),
        &interpreters,
    )
    .is_none());
    interpreters.interpreters = vec![PhpInterpreter::local("local", "php")];
    assert!(selected_interpreter_mappings(
        project.path(),
        "/opt/project/index.php",
        &settings(Some("local")),
        &interpreters,
    )
    .is_none());
}

#[test]
fn explicit_server_mapping_wins_and_project_switch_reloads_interpreters() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    for root in [first.path(), second.path()] {
        std::fs::write(root.join("index.php"), "<?php").unwrap();
    }
    let name = format!("incoming-mapping-{}", first.path().display());
    PhpInterpreterList {
        interpreters: vec![remote(&name)],
    }
    .save(&project_store_path(first.path()))
    .unwrap();
    let selected = settings(Some(&name));
    let explicit = PhpServer {
        use_path_mappings: true,
        mappings: vec![("$PROJECT_DIR$/explicit".into(), "/opt/project".into())],
        ..Default::default()
    };
    assert_eq!(
        incoming_server_mappings(first.path(), "/opt/project/index.php", &selected, &explicit),
        vec![PathMapping::new(
            first.path().join("explicit"),
            "/opt/project"
        )]
    );
    let implicit = PhpServer::default();
    let mappings =
        incoming_server_mappings(first.path(), "/opt/project/index.php", &selected, &implicit);
    assert_eq!(
        PathMapper::new(mappings).to_local("file:///opt/project/index.php"),
        Some(first.path().join("index.php"))
    );
    assert!(incoming_server_mappings(
        second.path(),
        "/opt/project/index.php",
        &selected,
        &implicit
    )
    .is_empty());
    assert!(!incoming_server_mappings(
        first.path(),
        "/opt/project/index.php",
        &selected,
        &implicit
    )
    .is_empty());
}
