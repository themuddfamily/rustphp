use super::*;
fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
#[test]
fn yaml_precedence_and_absent_candidate_invalidation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "behat.yml.dist",
        "default:\n  suites:\n    distribution: ~\n",
    );
    let before = discover(root, "", &Overlays::new());
    assert_eq!(before.suites(""), vec!["distribution"]);
    write(root, "behat.yaml", "default:\n  suites:\n    local: ~\n");
    assert!(!before.is_current(root, "", &Overlays::new()));
    assert!(!before.disk_is_current());
    assert_eq!(
        discover(root, "", &Overlays::new()).suites(""),
        vec!["local"]
    );
}
#[test]
fn imports_default_and_specific_profile_follow_behat_loader_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "behat.yml", "imports: [config/base.yml]\ndefault:\n  suites:\n    common:\n      paths: ['%paths.base%/features']\nci:\n  suites:\n    common:\n      contexts: [FinalContext]\n    disabled: false\n");
    write(root, "config/base.yml", "default:\n  suites:\n    common:\n      contexts: [ImportedContext]\nci:\n  suites:\n    api: ~\n    disabled: ~\n");
    let result = discover(root, "", &Overlays::new());
    assert_eq!(result.suites("ci"), vec!["api", "common"]);
    let profile = &result.profiles["ci"].configuration;
    assert_eq!(profile["suites"]["common"]["contexts"][0], "FinalContext");
    // `%paths.base%` is substituted textually, as Behat does (`C:\x/features` on Windows).
    assert_eq!(
        profile["suites"]["common"]["paths"][0],
        format!("{}/features", root.display())
    );
}
#[test]
fn overlays_new_imports_and_project_identity_do_not_publish_stale_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "behat.yml", "default:\n  suites:\n    old: ~\n");
    let mut overlays = Overlays::new();
    overlays.insert(
        root.join("behat.yml"),
        "imports: [unsaved.yaml]\npreview: {}\n".into(),
    );
    overlays.insert(
        root.join("unsaved.yaml"),
        "default:\n  suites:\n    overlay: ~\n".into(),
    );
    let result = discover(root, "", &overlays);
    assert_eq!(result.suites("preview"), vec!["overlay"]);
    assert!(result.is_current(root, "", &overlays));
    assert!(!result.is_current(&root.join("other-project"), "", &overlays));
    assert!(!result.is_current(root, "different.yaml", &overlays));
    overlays.insert(root.join("unsaved.yaml"), "default: {}".into());
    assert!(!result.is_current(root, "", &overlays));
}
#[test]
fn cwd_import_resolution_and_preferred_profile_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "config/behat.yml",
        "imports: [base.yml]\npreferredProfileName: ci\nci: {}\n",
    );
    write(root, "base.yml", "default:\n  suites:\n    cwd: ~\n");
    write(
        root,
        "config/base.yml",
        "default:\n  suites:\n    relative: ~\n",
    );
    let result = discover(root, "config/behat.yml", &Overlays::new());
    assert_eq!(result.suites(""), vec!["cwd"]);
    assert_eq!(result.preferred_profile, "ci");
}
#[test]
fn dynamic_php_and_unproven_yaml_are_unknown_without_execution() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "behat.php",
        "<?php file_put_contents(__DIR__.'/EXECUTED', 'bad'); return [];\n",
    );
    let result = discover(root, "", &Overlays::new());
    assert!(result
        .unknown
        .iter()
        .any(|s| s.contains("does not execute")));
    assert!(!root.join("EXECUTED").exists());
    write(
        root,
        "behat.yaml",
        "imports: ['%env(CONFIG)%']\ndefault: {}\n",
    );
    assert!(discover(root, "", &Overlays::new())
        .unknown
        .iter()
        .any(|s| s.contains("Dynamic Behat imports")));
    write(root, "behat.yaml", "default: &base {}\nci: *base\n");
    assert!(discover(root, "", &Overlays::new())
        .unknown
        .iter()
        .any(|s| s.contains("anchors")));
}
#[test]
fn missing_default_suite_and_disabled_suites_use_native_behat_rules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "behat.yml",
        "default: {}\nci:\n  suites:\n    enabled: ~\n    off: {enabled: false}\n",
    );
    let result = discover(root, "", &Overlays::new());
    assert_eq!(result.suites("default"), vec!["default"]);
    assert_eq!(result.suites("ci"), vec!["enabled"]);
}
#[test]
fn structured_selection_persists_and_uses_actual_report_planner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "vendor/bin/behat",
        "<?php // fixture; never executed\n",
    );
    write(
        root,
        "features/login.feature",
        "Feature: Login\n  Scenario: Opens dashboard\n    Given a user\n",
    );
    let options = super::super::PhpTestOptions {
        configuration: Some("config/behat.yml".into()),
        behat_profile: "ci".into(),
        test_suite: "web".into(),
        ..Default::default()
    };
    let options: super::super::PhpTestOptions =
        serde_json::from_str(&serde_json::to_string(&options).unwrap()).unwrap();
    let (_, args, _, _) = super::super::report_command(
        crate::Framework::Behat,
        Path::new("php"),
        root,
        &["features/login.feature::Login::Opens dashboard".into()],
        &[],
        &options,
        false,
        root,
    )
    .unwrap();
    for pair in [
        ["--config", "config/behat.yml"],
        ["--profile", "ci"],
        ["--suite", "web"],
    ] {
        assert!(args.windows(2).any(|w| w == pair));
    }
    assert!(args.iter().any(|s| s == "features/login.feature:2"));
    assert!(selection_arguments(&super::super::PhpTestOptions::default()).is_empty());
    let persisted = rustphp_project::php_run::PhpOptions {
        behat_profile: "ci".into(),
        test_suite: "web".into(),
        ..Default::default()
    };
    let loaded: rustphp_project::php_run::PhpOptions =
        serde_json::from_str(&serde_json::to_string(&persisted).unwrap()).unwrap();
    assert_eq!(loaded.behat_profile, "ci");
    assert_eq!(loaded.test_suite, "web");
}

#[test]
fn nested_inline_aliases_are_rejected_before_yaml_expansion_but_quoted_data_is_safe() {
    assert!(has_indirection("default: {a: [&a [x]], b: *a}"));
    assert!(!has_indirection(
        "default: {description: \"quotes & stars * are strings!\"} # &comment"
    ));
}
