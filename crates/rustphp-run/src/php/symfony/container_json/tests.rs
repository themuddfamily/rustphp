use super::*;
use crate::php::symfony;
const NORMAL: &str = include_str!("fixtures/services-v7.4.0.json");
const HIDDEN_JSON: &str = include_str!("fixtures/hidden-v7.4.0.json");
const PARAMS: &str = include_str!("fixtures/parameters-v7.4.0.json");
#[test]
fn pinned_descriptor_shapes_preserve_private_aliases_flags_literals_and_hidden_scope() {
    let mut snapshot = Snapshot::default();
    snapshot.merge_services(NORMAL, false).unwrap();
    snapshot.merge_services(HIDDEN_JSON, true).unwrap();
    snapshot.merge_parameters(PARAMS).unwrap();
    snapshot.inputs_stable = true;
    assert!(snapshot.authoritative());
    assert!(snapshot.definitions.contains_key("private.mailer"));
    assert!(snapshot.definitions.contains_key(".service_locator.demo"));
    assert_eq!(
        snapshot.definitions[".mailer_alias"].service.alias,
        "private.mailer"
    );
    assert!(!snapshot.definitions["App\\Mailer"].service.public);
    let mailer = &snapshot.definitions["mailer"];
    assert_eq!(mailer.service.class, "App\\RuntimeMailer");
    assert_eq!(mailer.service.tags, ["app.mailer"]);
    assert_eq!(
        mailer.arguments[0].1,
        ConfigValue::Reference {
            id: "private.mailer".into(),
            optional: false
        }
    );
    assert_eq!(
        mailer.arguments[1].1,
        ConfigValue::Literal("%literal%".into())
    );
    assert_eq!(
        snapshot.raw_definitions["private.mailer"]["shared"],
        Value::Bool(false)
    );
    assert_eq!(
        snapshot.parameters["feature.enabled"],
        ConfigValue::Literal("true".into())
    );
    assert!(!snapshot.parameters.contains_key("_deprecations"));
    let ConfigValue::Array(collection) = &snapshot.parameters["collection"] else {
        panic!()
    };
    assert!(matches!(collection[2].1, ConfigValue::Array(_)));
    assert_eq!(snapshot.raw_parameters["retries"], Value::from(3));
    assert!(parse_services(HIDDEN_JSON, false).is_err());
    assert!(parse_services(NORMAL, true).is_err());
    assert!(
        parse_services(include_str!("fixtures/services-v5.4.0.json"), false)
            .unwrap()
            .definitions["legacy.mailer"]
            .arguments
            .is_empty()
    );
}
#[test]
fn malformed_partial_and_oversized_payloads_do_not_erase_existing_views() {
    let mut snapshot = Snapshot::default();
    snapshot.merge_services(NORMAL, false).unwrap();
    snapshot.merge_services(HIDDEN_JSON, true).unwrap();
    snapshot.merge_parameters(PARAMS).unwrap();
    let baseline = snapshot.clone();
    for broken in [
        "{\"definitions\":",
        r#"{"definitions":{},"aliases":{}}"#,
        r#"{"definitions":{"mailer":{"class":"Changed","public":true}},"aliases":[],"services":[]}"#,
        r#"{"definitions":[],"aliases":{"App\\Mailer":{"public":false}},"services":[]}"#,
    ] {
        assert!(snapshot.merge_services(broken, false).is_err());
        assert_eq!(snapshot, baseline);
    }
    assert!(snapshot.merge_parameters(r#"{"id":1,"id":2}"#).is_err());
    assert!(snapshot.merge_parameters("[1,2]").is_err());
    assert_eq!(snapshot, baseline);
    assert!(parse_parameters(&" ".repeat(MAX_BYTES + 1)).is_err());
    let nested = format!("{}0{}", "[".repeat(65), "]".repeat(65));
    assert!(parse_parameters(&nested).is_err());
}
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("config")).unwrap();
    std::fs::create_dir_all(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/Mailer.php"),"<?php\nnamespace App;\nclass SourceMailer {}\nclass RuntimeMailer {}\nclass PrivateMailer {}\nclass KernelContainer {}\n").unwrap();
    std::fs::write(
        root.path().join("config/services.yaml"),
        "services:\n  mailer: {class: App\\SourceMailer, public: true}\n",
    )
    .unwrap();
    std::fs::write(root.path().join("compiled.xml"),r#"<container><parameters><parameter key="compiled.parameter">kept</parameter></parameters><services><service id="compiled_only" class="App\PrivateMailer" public="true"/><service id="compiled.alias" alias="compiled_only"/></services></container>"#).unwrap();
    root
}
fn settings() -> SymfonySettings {
    SymfonySettings {
        use_console: true,
        container_xml: "compiled.xml".into(),
        ..Default::default()
    }
}
fn response(args: &[&str]) -> Result<String, String> {
    Ok(if args == SERVICES {
        NORMAL
    } else if args == HIDDEN {
        HIDDEN_JSON
    } else if args == PARAMETERS {
        PARAMS
    } else if args.first() == Some(&"debug:router") {
        "{}"
    } else {
        "{\"commands\":[]}"
    }
    .into())
}
#[test]
fn explicit_refresh_has_one_shared_plan_and_runtime_saved_data_wins_without_erasing_compiled() {
    let root = fixture();
    let mut calls = Vec::new();
    let project = symfony::load_with_console(root.path(), &settings(), &[], |args| {
        calls.push(args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        response(args)
    });
    assert_eq!(
        calls,
        symfony::runtime::refresh_commands()
            .iter()
            .map(|args| args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );
    assert!(project.runtime_container.as_ref().unwrap().authoritative());
    assert_eq!(
        project.service("mailer").unwrap().class,
        "App\\RuntimeMailer"
    );
    assert_eq!(
        project
            .container
            .resolved_id("App\\Mailer")
            .unwrap()
            .service
            .class,
        "App\\RuntimeMailer"
    );
    assert!(project.container.definitions["mailer"].runtime);
    assert_eq!(project.parameters["compiled.parameter"], "kept");
    assert!(project.service("compiled.alias").is_some());
    assert!(project.service(".service_locator.demo").is_some());
    assert!(project
        .container
        .type_bindings()
        .contains(&("mailer".into(), "App\\RuntimeMailer".into())));
    let mut automatic = settings();
    automatic.use_console = false;
    let project = symfony::load_with_console(root.path(), &automatic, &[], |_| {
        panic!("automatic source refresh must not call any console")
    });
    assert!(project.runtime_container.is_none());
    assert_eq!(
        project.service("mailer").unwrap().class,
        "App\\SourceMailer"
    );
}
#[test]
fn pending_static_overlays_win_and_disk_runtime_does_not_prove_unsaved_types() {
    let root = fixture();
    let overlay = (
        root.path().join("config/services.yaml"),
        "services:\n  mailer: {class: App\\PrivateMailer}\n".into(),
    );
    let project = symfony::load_with_console(root.path(), &settings(), &[overlay], response);
    assert_eq!(
        project.service("mailer").unwrap().class,
        "App\\PrivateMailer"
    );
    assert!(project.runtime_container.as_ref().unwrap().pending_overlays);
    assert!(!project.runtime_container.as_ref().unwrap().authoritative());
    assert!(project.container.incomplete);
    assert!(project.container.type_bindings().is_empty());
    assert!(project.service("compiled_only").is_some());
}
#[test]
fn malformed_refresh_retains_previous_rows_with_conservative_typing_and_explicit_errors() {
    let root = fixture();
    let previous = symfony::load_with_console(root.path(), &settings(), &[], response)
        .runtime_container
        .unwrap();
    let project = symfony::load_with_console_and_container(
        root.path(),
        &settings(),
        &[],
        Some(previous),
        None,
        |args| {
            if args.first() == Some(&"debug:container") {
                Err("unsupported older option / malformed output".into())
            } else {
                response(args)
            }
        },
    );
    assert_eq!(
        project.service("mailer").unwrap().class,
        "App\\RuntimeMailer"
    );
    assert!(project.service("private.mailer").is_some());
    assert!(project.service("compiled_only").is_some());
    assert!(
        project
            .runtime_container
            .as_ref()
            .unwrap()
            .previous_inputs_match
    );
    assert!(!project.runtime_container.as_ref().unwrap().authoritative());
    assert!(project.container.type_bindings().is_empty());
    assert!(project
        .errors
        .iter()
        .any(|error| error.contains("unsupported older option")));
}
#[test]
fn source_changes_during_runtime_capture_invalidate_provenance_without_erasing_metadata() {
    let root = fixture();
    let path = root.path().join("config/services.yaml");
    let project = symfony::load_with_console(root.path(), &settings(), &[], |args| {
        if args == HIDDEN {
            std::fs::write(&path, "services:\n  mailer: {class: App\\PrivateMailer}\n").unwrap();
        }
        response(args)
    });
    assert!(!project.runtime_container.as_ref().unwrap().inputs_stable);
    assert_eq!(
        project.service("mailer").unwrap().class,
        "App\\PrivateMailer"
    );
    assert!(project.container.type_bindings().is_empty());
    assert!(project
        .errors
        .iter()
        .any(|error| error.contains("changed during runtime refresh")));
}
#[test]
fn encoded_editor_stamps_do_not_mistake_unchanged_crlf_for_pending_changes() {
    let root = fixture();
    let path = root.path().join("config/services.yaml");
    let disk = b"services:\r\n  mailer: {class: App\\SourceMailer, public: true}\r\n";
    std::fs::write(&path, disk).unwrap();
    let overlay = (
        path.clone(),
        String::from_utf8(disk.to_vec())
            .unwrap()
            .replace("\r\n", "\n"),
    );
    let mut editors = EditorInputs::default();
    editors.record(&path, disk, false);
    let project = symfony::load_with_console_and_container(
        root.path(),
        &settings(),
        &[overlay],
        None,
        Some(editors),
        response,
    );
    assert!(project.runtime_container.as_ref().unwrap().authoritative());
    assert_eq!(
        project.service("mailer").unwrap().class,
        "App\\RuntimeMailer"
    );
}
#[test]
fn runtime_does_not_silently_clear_static_dynamic_import_incompleteness() {
    let root = fixture();
    std::fs::write(root.path().join("config/services.yaml"),"imports:\n  - {resource: '%dynamic_missing_resource%'}\nservices:\n  mailer: {class: App\\SourceMailer}\n").unwrap();
    let project = symfony::load_with_console(root.path(), &settings(), &[], response);
    assert!(project.runtime_container.as_ref().unwrap().authoritative());
    assert!(project.container.incomplete);
    assert!(project.container.type_bindings().is_empty());
}
