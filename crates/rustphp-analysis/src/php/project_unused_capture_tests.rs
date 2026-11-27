use super::*;
fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
fn tiny() -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(dir.path(),"src/main.php","<?php function main() {} function orphan() {} class Api { public function publicApi() {} }");
    dir
}
fn get(root: &Path) -> Capture {
    capture(
        &ProjectScope::new(root),
        BTreeMap::new(),
        &CancellationToken::new(),
    )
    .unwrap()
}
fn closed(root: &Path) {
    write(
        root,
        SETTINGS_FILE,
        r#"{"version":1,"closed_world":true,"entries":["main"],"externally_exposed":[],"external_exposure":{"reviewed":true,"files":{}}}"#,
    );
}
#[test]
fn tiny_default_is_authoritative_but_preserves_public_api() {
    let dir = tiny();
    let captured = get(dir.path());
    assert!(captured.snapshot.authority.complete_project_php);
    assert!(captured.snapshot.authority.complete_external_references);
    assert!(!captured.snapshot.policy.closed_world);
    assert_eq!(captured.snapshot.files.len(), 1);
    let result = super::super::project_unused::inspect_snapshot_detailed(
        &captured.snapshot,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(
        result.problems.is_empty(),
        "Default policy preserves authored public API"
    );
    captured
        .validate(
            &ProjectScope::new(dir.path()),
            &BTreeMap::new(),
            &CancellationToken::new(),
        )
        .unwrap();
}
#[test]
fn closed_world_requires_explicit_contract_and_graph_receives_entries() {
    let dir = tiny();
    write(dir.path(), SETTINGS_FILE, r#"{"closed_world":true}"#);
    let err = capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert_eq!(err.kind, CaptureErrorKind::Configuration);
    assert_eq!(
        err.path.as_deref(),
        Some(dir.path().join(SETTINGS_FILE).as_path())
    );
    closed(dir.path());
    let captured = get(dir.path());
    assert!(captured.snapshot.policy.closed_world);
    assert_eq!(captured.snapshot.policy.explicit_entries, vec!["main"]);
    let result = super::super::project_unused::inspect_snapshot_detailed(
        &captured.snapshot,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(result
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("orphan")));
}
#[test]
fn all_source_callers_are_inventoried_even_when_gitignore_would_hide_them() {
    let dir = tiny();
    write(dir.path(), ".gitignore", "generated/\n");
    write(dir.path(), "generated/caller.php", "<?php orphan();");
    let captured = get(dir.path());
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|f| f.path.ends_with("generated/caller.php")));
    let scope = ProjectScope::new(dir.path()).with_excluded([dir.path().join("generated")]);
    assert_eq!(
        capture(&scope, BTreeMap::new(), &CancellationToken::new())
            .unwrap_err()
            .kind,
        CaptureErrorKind::ExcludedSource
    );
}
#[test]
fn custom_vendor_directory_has_dependency_provenance_and_frozen_source() {
    let dir = tiny();
    write(
        dir.path(),
        "composer.json",
        r#"{"config":{"vendor-dir":"dependencies"},"autoload":{"psr-4":{"App\\":"src/"}}}"#,
    );
    write(
        dir.path(),
        "dependencies/acme/lib/src/C.php",
        "<?php namespace Acme; class C {}",
    );
    write(
        dir.path(),
        "dependencies/acme/lib/composer.json",
        r#"{"autoload":{"psr-4":{"Acme\\":"src/"}}}"#,
    );
    let captured = get(dir.path());
    let dependency = captured
        .snapshot
        .files
        .iter()
        .find(|f| f.path.ends_with("dependencies/acme/lib/src/C.php"))
        .unwrap();
    assert_eq!(dependency.origin, Origin::Dependency);
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|f| f.origin == Origin::Project));
}
#[test]
fn external_autoload_include_paths_and_custom_installations_withhold_authority() {
    let dir = tiny();
    write(
        dir.path(),
        "composer.json",
        r#"{"autoload":{"files":["../unknown.php"]}}"#,
    );
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::Incomplete
    );
    std::fs::remove_file(dir.path().join("composer.json")).unwrap();
    write(dir.path(),".rustphp/php.xml","<project><component name='PhpIncludePathManager'><include_path><path value='/external'/></include_path></component></project>");
    let err = capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert_eq!(err.kind, CaptureErrorKind::Incomplete);
    assert!(err.message.contains("include_path"));
    std::fs::remove_file(dir.path().join(".rustphp/php.xml")).unwrap();
    write(
        dir.path(),
        "vendor/composer/installed.json",
        r#"{"packages":[{"name":"acme/custom","install_path":"../../custom"}]}"#,
    );
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::Incomplete
    );
}
#[test]
fn directory_and_byte_baselines_detect_created_deleted_and_same_stamp_rewrites() {
    let dir = tiny();
    let captured = get(dir.path());
    write(dir.path(), "src/new.php", "<?php orphan();");
    assert_eq!(
        captured
            .validate(
                &ProjectScope::new(dir.path()),
                &BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
    std::fs::remove_file(dir.path().join("src/new.php")).unwrap();
    let captured = get(dir.path());
    std::fs::remove_file(dir.path().join("src/main.php")).unwrap();
    assert!(captured
        .validate(
            &ProjectScope::new(dir.path()),
            &BTreeMap::new(),
            &CancellationToken::new()
        )
        .is_err());
    write(dir.path(), "src/main.php", "<?php function first() {}");
    let captured = get(dir.path());
    let path = dir.path().join("src/main.php");
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, "<?php function other() {}").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(
        captured
            .validate(
                &ProjectScope::new(dir.path()),
                &BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}
#[test]
fn unsaved_existing_and_new_sources_are_frozen_and_overlay_changes_invalidate() {
    let dir = tiny();
    let path = dir.path().join("src/main.php");
    let new = dir.path().join("src/new.php");
    let mut overlays = BTreeMap::new();
    overlays.insert(
        path.clone(),
        Arc::<str>::from("<?php function changed() {}"),
    );
    overlays.insert(new.clone(), Arc::<str>::from("<?php function added() {}"));
    let scope = ProjectScope::new(dir.path());
    let captured = capture(&scope, overlays.clone(), &CancellationToken::new()).unwrap();
    assert!(captured.snapshot.files.iter().any(|f| f.path == new));
    assert_eq!(
        captured.texts[&path].as_ref(),
        "<?php function changed() {}"
    );
    captured
        .validate(&scope, &overlays, &CancellationToken::new())
        .unwrap();
    overlays.insert(path, Arc::from("<?php function later() {}"));
    assert_eq!(
        captured
            .validate(&scope, &overlays, &CancellationToken::new())
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}
#[test]
fn literal_external_names_are_decoded_and_dynamic_contract_needs_real_matches() {
    let dir = tiny();
    write(
        dir.path(),
        "services.json",
        r#"{"callback":"orphan","class":"\\Api"}"#,
    );
    let captured = get(dir.path());
    assert!(captured
        .snapshot
        .external_references
        .iter()
        .any(|name| name == "orphan"));
    write(
        dir.path(),
        "templates/page.twig",
        "{{ object.publicApi() }}",
    );
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::DynamicExternalReferences
    );
    write(
        dir.path(),
        SETTINGS_FILE,
        r#"{"external_exposure":{"reviewed":true,"files":{"templates/**":["Missing::*"]}}}"#,
    );
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::Configuration
    );
    write(
        dir.path(),
        SETTINGS_FILE,
        r#"{"external_exposure":{"reviewed":true,"files":{"templates/**":["Api::*"]}}}"#,
    );
    let captured = get(dir.path());
    assert!(captured
        .snapshot
        .policy
        .externally_exposed
        .contains(&"Api::*".into()));
    write(dir.path(), "templates/page.twig", "<?php eval($input); ?>");
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::DynamicExternalReferences
    );
}
#[test]
fn malformed_sources_archives_and_cancellation_never_certify_completeness() {
    let dir = tiny();
    write(dir.path(), "broken.php", "<?php function {");
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::InvalidSource
    );
    std::fs::remove_file(dir.path().join("broken.php")).unwrap();
    std::fs::write(
        dir.path().join("asset.png"),
        b"PK\x03\x04archive with potential PHP callers",
    )
    .unwrap();
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::InvalidSource
    );
    std::fs::remove_file(dir.path().join("asset.png")).unwrap();
    std::fs::write(dir.path().join("invalid.php"), b"<?php \xff").unwrap();
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::InvalidSource
    );
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(
        capture(&ProjectScope::new(dir.path()), BTreeMap::new(), &token)
            .unwrap_err()
            .kind,
        CaptureErrorKind::Cancelled
    );
}
#[cfg(unix)]
#[test]
fn proven_internal_links_are_stamped_but_external_links_and_unreadable_sources_fail() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tiny();
    symlink("src", dir.path().join("alias")).unwrap();
    let captured = get(dir.path());
    assert_eq!(captured.snapshot.files.len(), 1);
    assert!(captured.baselines.iter().any(|b| b.link_target.is_some()));
    symlink("..", dir.path().join("src/cycle")).unwrap();
    assert!(capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new()
    )
    .is_ok());
    let external = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    symlink(external.path(), dir.path().join("outside")).unwrap();
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::Symlink
    );
    std::fs::remove_file(dir.path().join("outside")).unwrap();
    let file = dir.path().join("src/main.php");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o0)).unwrap();
    let result = capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new(),
    );
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(result.unwrap_err().kind, CaptureErrorKind::Incomplete);
}
#[test]
fn reviewed_empty_exposure_is_explicit_none_not_missing_contract() {
    let dir = tiny();
    closed(dir.path());
    write(dir.path(), "page.blade.php", "{{ 1 + 2 }}");
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::DynamicExternalReferences
    );
    write(
        dir.path(),
        SETTINGS_FILE,
        r#"{"closed_world":true,"entries":["main"],"externally_exposed":[],"external_exposure":{"reviewed":true,"files":{"page.blade.php":[]}}}"#,
    );
    let captured = get(dir.path());
    let result = super::super::project_unused::inspect_snapshot_detailed(
        &captured.snapshot,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(result
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("orphan")));
    write(dir.path(), "page.blade.php", "@php eval($input); @endphp");
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::DynamicExternalReferences
    );
}

fn php_include_settings(root: &Path, entries: &[String]) {
    let mut settings = rustphp_project::php::project_settings::PhpProjectSettings::default();
    settings.include_path = entries.to_vec();
    write(root, ".rustphp/php.xml", &settings.to_xml());
}
#[test]
fn include_paths_inside_project_preserve_candidate_ownership_and_declared_order() {
    let dir = tiny();
    write(
        dir.path(),
        "lib/library.php",
        "<?php function local_library() {} ",
    );
    php_include_settings(
        dir.path(),
        &[
            "$PROJECT_DIR$/lib".into(),
            "$PROJECT_DIR$".into(),
            "$PROJECT_DIR$/lib".into(),
        ],
    );
    let captured = get(dir.path());
    assert_eq!(
        captured.snapshot.include_paths,
        vec![dir.path().join("lib"), dir.path().to_path_buf()]
    );
    assert!(captured
        .snapshot
        .files
        .iter()
        .all(|source| source.origin == Origin::Project));
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|source| source.path.ends_with("lib/library.php")));
}
#[test]
fn explicitly_configured_external_include_roots_are_read_only_dependencies() {
    let dir = tiny();
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(
        library.path(),
        "library.php",
        "<?php function external_library() {} ",
    );
    php_include_settings(dir.path(), &[library.path().to_string_lossy().into_owned()]);
    let captured = get(dir.path());
    let source = captured
        .snapshot
        .files
        .iter()
        .find(|s| s.path == library.path().join("library.php"))
        .unwrap();
    assert_eq!(source.origin, Origin::Dependency);
    assert_eq!(captured.snapshot.include_paths[0], library.path());
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|s| s.origin == Origin::Project));
    captured
        .validate(
            &ProjectScope::new(dir.path()),
            &BTreeMap::new(),
            &CancellationToken::new(),
        )
        .unwrap();
    write(
        library.path(),
        "new.php",
        "<?php function added_library_caller() {} ",
    );
    assert_eq!(
        captured
            .validate(
                &ProjectScope::new(dir.path()),
                &BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}
#[test]
fn configured_libraries_can_be_read_without_reporting_excluded_project_candidates() {
    let dir = tiny();
    write(
        dir.path(),
        "readonly/caller.php",
        "<?php function readonly_callback() { main(); }",
    );
    php_include_settings(dir.path(), &["$PROJECT_DIR$/readonly".into()]);
    let scope = ProjectScope::new(dir.path()).with_excluded([dir.path().join("readonly")]);
    let captured = capture(&scope, BTreeMap::new(), &CancellationToken::new()).unwrap();
    let source = captured
        .snapshot
        .files
        .iter()
        .find(|s| s.path.ends_with("readonly/caller.php"))
        .unwrap();
    assert_eq!(source.origin, Origin::Dependency);
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|s| s.origin == Origin::Project));
}
#[test]
fn project_include_config_and_library_overlays_are_frozen_and_invalidated() {
    let dir = tiny();
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(
        library.path(),
        "library.php",
        "<?php function before_overlay() {}",
    );
    let mut settings = rustphp_project::php::project_settings::PhpProjectSettings::default();
    settings.include_path = vec![library.path().to_string_lossy().into_owned()];
    let path = dir.path().join(".rustphp/php.xml");
    let source = library.path().join("library.php");
    let mut overlays = BTreeMap::new();
    overlays.insert(path.clone(), Arc::<str>::from(settings.to_xml()));
    overlays.insert(
        source.clone(),
        Arc::<str>::from("<?php function unsaved_library() {}"),
    );
    let scope = ProjectScope::new(dir.path());
    let captured = capture(&scope, overlays.clone(), &CancellationToken::new()).unwrap();
    assert!(captured.snapshot.files.iter().any(|s| s.path == source
        && s.text.contains("unsaved_library")
        && s.origin == Origin::Dependency));
    captured
        .validate(&scope, &overlays, &CancellationToken::new())
        .unwrap();
    overlays.remove(&path);
    assert_eq!(
        captured
            .validate(&scope, &overlays, &CancellationToken::new())
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
    php_include_settings(dir.path(), &[library.path().to_string_lossy().into_owned()]);
    let captured = get(dir.path());
    php_include_settings(dir.path(), &[]);
    assert_eq!(
        captured
            .validate(&scope, &BTreeMap::new(), &CancellationToken::new())
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}
#[test]
fn composer_root_and_installed_package_include_paths_are_proven_and_ordered() {
    let dir = tiny();
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(
        library.path(),
        "external.php",
        "<?php function package_library() {} ",
    );
    write(
        dir.path(),
        "root-lib/root.php",
        "<?php function root_library() {} ",
    );
    write(
        dir.path(),
        "composer.json",
        r#"{"config":{"vendor-dir":"deps"},"include-path":["root-lib"]}"#,
    );
    write(
        dir.path(),
        "deps/acme/pkg/pkg-lib/pkg.php",
        "<?php function installed_library() {} ",
    );
    let installed = serde_json::json!({"packages":[{"name":"acme/pkg","install_path":"../acme/pkg","include-path":["pkg-lib",library.path().to_string_lossy()]}]});
    write(
        dir.path(),
        "deps/composer/installed.json",
        &installed.to_string(),
    );
    let captured = get(dir.path());
    assert_eq!(
        captured.snapshot.include_paths,
        vec![
            dir.path().join("root-lib"),
            dir.path().join("deps/acme/pkg/pkg-lib"),
            library.path().to_path_buf(),
            dir.path().to_path_buf()
        ]
    );
    assert_eq!(
        captured
            .snapshot
            .files
            .iter()
            .find(|s| s.path == library.path().join("external.php"))
            .unwrap()
            .origin,
        Origin::Dependency
    );
}
#[test]
fn missing_dynamic_file_and_archive_include_entries_do_not_certify_authority() {
    let dir = tiny();
    php_include_settings(dir.path(), &["$PROJECT_DIR$/missing".into()]);
    let err = capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert_eq!(err.kind, CaptureErrorKind::Incomplete);
    assert_eq!(
        err.path.as_deref(),
        Some(dir.path().join("missing").as_path())
    );
    php_include_settings(dir.path(), &["${ENV_INCLUDE_PATH}".into()]);
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::Incomplete
    );
    write(
        dir.path(),
        "library.phar",
        "<?php // not an extracted directory",
    );
    php_include_settings(
        dir.path(),
        &[dir
            .path()
            .join("library.phar")
            .to_string_lossy()
            .into_owned()],
    );
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::Incomplete
    );
    php_include_settings(dir.path(), &["phar://library.phar/src".into()]);
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::Incomplete
    );
}
#[test]
fn graph_retains_project_code_reached_only_through_a_configured_library_include() {
    let dir = tiny();
    closed(dir.path());
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(dir.path(),"src/main.php","<?php function main() { include 'bridge.php'; } function used_from_library() {} function unused_project() {} main();");
    write(library.path(), "bridge.php", "<?php used_from_library();");
    php_include_settings(dir.path(), &[library.path().to_string_lossy().into_owned()]);
    let captured = get(dir.path());
    let result = super::super::project_unused::inspect_snapshot_detailed(
        &captured.snapshot,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(!result
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("used_from_library")));
    assert!(result
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("unused_project")));
    assert!(result
        .problems
        .iter()
        .all(|(path, _)| path.starts_with(dir.path())));
}
#[cfg(unix)]
#[test]
fn configured_library_symlink_aliases_map_to_captured_keys_and_pin_link_identity() {
    let dir = tiny();
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(
        library.path(),
        "bridge.php",
        "<?php function aliased_library() {}",
    );
    std::os::unix::fs::symlink(library.path(), dir.path().join("library-link")).unwrap();
    php_include_settings(dir.path(), &["$PROJECT_DIR$/library-link".into()]);
    let captured = get(dir.path());
    assert!(captured.snapshot.path_aliases.contains(&(
        dir.path().join("library-link"),
        library.path().to_path_buf()
    )));
    assert_eq!(captured.snapshot.include_paths[0], library.path());
    assert!(captured.snapshot.files.iter().any(|s| s.path
        == captured.snapshot.include_paths[0].join("bridge.php")
        && s.origin == Origin::Dependency));
    let other = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    std::fs::remove_file(dir.path().join("library-link")).unwrap();
    std::os::unix::fs::symlink(other.path(), dir.path().join("library-link")).unwrap();
    assert_eq!(
        captured
            .validate(
                &ProjectScope::new(dir.path()),
                &BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}

#[test]
fn local_ini_parser_preserves_quotes_comments_and_override_semantics() {
    let path = Path::new("php.ini");
    let root = if cfg!(windows) {
        "C:/library"
    } else {
        "/library"
    };
    let source = format!("; include_path = $UNKNOWN\r\n[PHP]\r\ninclude_path = \"${{UNKNOWN}}\"\r\n[Other]\r\ninclude_path = \"{root}\" ; ignored tail\r\n");
    assert_eq!(
        ini::paths(&source, path).unwrap(),
        vec![PathBuf::from(root)]
    );
    assert_eq!(
        ini::paths("include_path = \".:\"\ninclude_path = \"\"\n", path).unwrap(),
        Vec::<PathBuf>::new()
    );
    assert_eq!(
        ini::paths("include_path = . ; comment\n", path).unwrap(),
        Vec::<PathBuf>::new()
    );
    // `~` is literal inside quotes (Windows 8.3 names) but an operator outside them.
    let short = if cfg!(windows) {
        "C:/PROGRA~1/php"
    } else {
        "/opt/PROGRA~1/php"
    };
    assert_eq!(
        ini::paths(&format!("include_path = \"{short}\"\n"), path).unwrap(),
        vec![PathBuf::from(short)]
    );
    assert!(ini::paths(&format!("include_path = {short}\n"), path).is_err());
    for value in [
        "\"${LIB}\"",
        "LIBRARY_PATH",
        "\"/lib\" PATH_SEPARATOR \"/other\"",
        "../library",
        "\"phar://library.phar/src\"",
        "\"/unterminated",
        "\"/lib\\\"quoted\"",
    ] {
        assert!(
            ini::paths(&format!("include_path = {value}"), path).is_err(),
            "{value}"
        );
    }
}
#[test]
fn ini_conditional_contexts_union_without_asserting_activation_or_priority() {
    let first = if cfg!(windows) { "C:/first" } else { "/first" };
    let second = if cfg!(windows) {
        "C:/second"
    } else {
        "/second"
    };
    let source = format!("include_path = \"{first}\"\n[PATH=/var/www]\ninclude_path = \"${{OLD}}\"\ninclude_path = \"{second}\"\n[HOST=example.test]\ninclude_path = .\n");
    let paths = ini::paths(&source, Path::new(".user.ini")).unwrap();
    assert_eq!(paths, vec![PathBuf::from(first), PathBuf::from(second)]);
}
#[test]
fn local_ini_libraries_preserve_project_ownership_and_capture_external_sources() {
    let dir = tiny();
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(
        library.path(),
        "bridge.php",
        "<?php function external_ini_library() {}",
    );
    write(
        dir.path(),
        "lib/local.php",
        "<?php function project_ini_library() {}",
    );
    let separator = if cfg!(windows) { ';' } else { ':' };
    write(
        dir.path(),
        "php.ini",
        &format!(
            "[PHP]\ninclude_path = \"{}{}{}\" ; local source facts\n",
            library.path().display(),
            separator,
            dir.path().join("lib").display()
        ),
    );
    let captured = get(dir.path());
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path == library.path().join("bridge.php") && s.origin == Origin::Dependency));
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path == dir.path().join("lib/local.php") && s.origin == Origin::Project));
    assert!(captured
        .snapshot
        .include_paths
        .contains(&library.path().to_path_buf()));
    write(
        library.path(),
        "new.php",
        "<?php function new_ini_caller() {}",
    );
    assert_eq!(
        captured
            .validate(
                &ProjectScope::new(dir.path()),
                &BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}
#[test]
fn nested_user_ini_and_unsaved_root_ini_discover_libraries_and_pin_config() {
    let dir = tiny();
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    let other = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(
        library.path(),
        "bridge.php",
        "<?php function nested_ini_library() {}",
    );
    write(
        other.path(),
        "other.php",
        "<?php function overlay_ini_library() {}",
    );
    write(
        dir.path(),
        "src/.user.ini",
        &format!("include_path = \"{}\"", library.path().display()),
    );
    let path = dir.path().join("php.ini");
    let mut overlays = BTreeMap::new();
    overlays.insert(
        path.clone(),
        Arc::<str>::from(format!("include_path = \"{}\"", other.path().display())),
    );
    let scope = ProjectScope::new(dir.path());
    let captured = capture(&scope, overlays.clone(), &CancellationToken::new()).unwrap();
    assert!(captured
        .snapshot
        .include_paths
        .contains(&library.path().to_path_buf()));
    assert!(captured
        .snapshot
        .include_paths
        .contains(&other.path().to_path_buf()));
    captured
        .validate(&scope, &overlays, &CancellationToken::new())
        .unwrap();
    write(dir.path(), "php.ini", "include_path = .");
    assert_eq!(
        captured
            .validate(&scope, &overlays, &CancellationToken::new())
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
    let mut changed = overlays.clone();
    changed.insert(path, Arc::<str>::from("include_path = ."));
    assert_eq!(
        captured
            .validate(&scope, &changed, &CancellationToken::new())
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}
#[test]
fn unproven_ini_paths_refuse_authority_but_static_override_is_usable() {
    let dir = tiny();
    for value in [
        "${LIB}",
        "../library",
        "/definitely-not-a-real-rustphp-include-directory",
    ] {
        write(
            dir.path(),
            "php.ini",
            &format!("include_path = \"{value}\""),
        );
        assert_eq!(
            capture(
                &ProjectScope::new(dir.path()),
                BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
            CaptureErrorKind::Incomplete
        );
    }
    write(
        dir.path(),
        "php.ini",
        "include_path = \"${LIB}\"\ninclude_path = .",
    );
    assert!(get(dir.path()).snapshot.authority.complete_project_php);
}
#[test]
fn missing_root_ini_creation_invalidates_capture_even_without_library_changes() {
    let dir = tiny();
    let captured = get(dir.path());
    write(dir.path(), ".user.ini", "include_path = .");
    assert_eq!(
        captured
            .validate(
                &ProjectScope::new(dir.path()),
                &BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}

#[test]
fn local_ini_library_include_retains_its_project_callees() {
    let dir = tiny();
    closed(dir.path());
    let library = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    write(dir.path(), "src/main.php", "<?php function main() { include 'bridge.php'; } function kept_by_ini_library() {} function dead_with_ini() {} main();");
    write(library.path(), "bridge.php", "<?php kept_by_ini_library();");
    write(
        dir.path(),
        "php.ini",
        &format!("include_path = \"{}\"", library.path().display()),
    );
    let captured = get(dir.path());
    let analysis = super::super::project_unused::inspect_snapshot_detailed(
        &captured.snapshot,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(analysis
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("dead_with_ini")));
    assert!(!analysis
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("kept_by_ini_library")));
}

fn phar_file(root: &Path, name: &str, bytes: &[u8]) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}
#[test]
fn frozen_native_phar_uses_one_loader_and_canonical_dependency_members() {
    let dir = tiny();
    let bytes = rustphp_index::php::phar::tests_support::build_phar(&[
        (
            "src/Library.php",
            "<?php namespace ArchiveLib; class Library {}",
            true,
        ),
        ("callers.txt", "outside text <?php main();", false),
        (
            "config/services.json",
            r#"{"class":"ArchiveLib\\Library"}"#,
            false,
        ),
        (
            "composer.json",
            r#"{"autoload":{"psr-4":{"ArchiveLib\\":"src/"}}}"#,
            false,
        ),
    ]);
    phar_file(dir.path(), "tools/library.phar", &bytes);
    let captured = get(dir.path());
    let archive = dir.path().join("tools").join("library.phar");
    assert!(captured
        .snapshot
        .archive_aliases
        .contains(&("test.phar".into(), archive.clone())));
    assert!(captured
        .snapshot
        .archive_aliases
        .contains(&(archive.to_string_lossy().into_owned(), archive.clone())));
    let loaders: Vec<_> = captured
        .snapshot
        .files
        .iter()
        .filter(|s| s.path == archive)
        .collect();
    assert_eq!(loaders.len(), 1);
    assert!(loaders[0].text.contains("__HALT_COMPILER"));
    assert_eq!(loaders[0].origin, Origin::Dependency);
    let library_url = rustphp_index::php::phar::phar_url(&archive, "src/Library.php");
    let callers_url = rustphp_index::php::phar::phar_url(&archive, "callers.txt");
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path == Path::new(&library_url) && s.origin == Origin::Dependency));
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path == Path::new(&callers_url) && s.text.contains("main()")));
    assert!(!captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path.to_string_lossy().ends_with("/.phar/stub.php")));
    assert!(captured
        .snapshot
        .external_references
        .iter()
        .any(|name| name.contains("ArchiveLib")));
    captured
        .validate(
            &ProjectScope::new(dir.path()),
            &BTreeMap::new(),
            &CancellationToken::new(),
        )
        .unwrap();
    let changed = rustphp_index::php::phar::tests_support::build_phar(&[(
        "src/New.php",
        "<?php function changed_archive() {}",
        false,
    )]);
    phar_file(dir.path(), "tools/library.phar", &changed);
    assert_eq!(
        captured
            .validate(
                &ProjectScope::new(dir.path()),
                &BTreeMap::new(),
                &CancellationToken::new()
            )
            .unwrap_err()
            .kind,
        CaptureErrorKind::Stale
    );
}
#[test]
fn frozen_tar_phar_control_stub_is_not_a_duplicate_php_file() {
    let dir = tiny();
    let bytes = rustphp_index::php::phar::tests_support::build_tar_phar(&[(
        "src/Library.php",
        "<?php function tar_library() {}",
    )]);
    phar_file(dir.path(), "library.phar.tar", &bytes);
    let captured = get(dir.path());
    assert_eq!(
        captured
            .snapshot
            .files
            .iter()
            .filter(|s| s.path.to_string_lossy().contains("library.phar.tar"))
            .count(),
        2
    );
    assert!(captured.snapshot.files.iter().any(
        |s| s.path == dir.path().join("library.phar.tar") && s.text.contains("__HALT_COMPILER")
    ));
    assert!(!captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path.to_string_lossy().contains("signature.bin")));
}
#[test]
fn corrupted_unsupported_and_nested_archives_cannot_certify_complete_capture() {
    let dir = tiny();
    phar_file(
        dir.path(),
        "invalid.phar",
        b"<?php __HALT_COMPILER();broken",
    );
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::InvalidSource
    );
    std::fs::remove_file(dir.path().join("invalid.phar")).unwrap();
    phar_file(dir.path(), "not-executable.zip", b"PK\x03\x04broken");
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::InvalidSource
    );
    std::fs::remove_file(dir.path().join("not-executable.zip")).unwrap();
    let nested = rustphp_index::php::phar::tests_support::build_phar(&[(
        "nested.phar",
        "<?php __HALT_COMPILER();",
        false,
    )]);
    phar_file(dir.path(), "outer.phar", &nested);
    assert_eq!(
        capture(
            &ProjectScope::new(dir.path()),
            BTreeMap::new(),
            &CancellationToken::new()
        )
        .unwrap_err()
        .kind,
        CaptureErrorKind::InvalidSource
    );
}
#[test]
fn conflicting_declared_archive_aliases_are_explicitly_unavailable() {
    let dir = tiny();
    let bytes = rustphp_index::php::phar::tests_support::build_phar(&[(
        "lib.php",
        "<?php function archived() {}",
        false,
    )]);
    phar_file(dir.path(), "first.phar", &bytes);
    phar_file(dir.path(), "second.phar", &bytes);
    assert!(capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new()
    )
    .unwrap_err()
    .message
    .contains("alias"));
}
#[test]
fn compressed_archive_member_budget_is_checked_before_source_publication() {
    let dir = tiny();
    let large = "x".repeat(Limits::default().max_file_bytes + 1);
    let bytes = rustphp_index::php::phar::tests_support::build_phar(&[("large.txt", &large, true)]);
    assert!(bytes.len() < Limits::default().max_file_bytes);
    phar_file(dir.path(), "large.phar", &bytes);
    assert!(capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new()
    )
    .is_err());
}
#[test]
fn frozen_archive_callers_keep_project_declarations_without_reporting_library_members() {
    let dir = tiny();
    closed(dir.path());
    write(dir.path(),"src/main.php","<?php function main() {} function kept_by_archive() {} function dead_next_to_archive() {} main();");
    let bytes = rustphp_index::php::phar::tests_support::build_phar(&[(
        "call.php",
        "<?php function library_entry() { kept_by_archive(); }",
        true,
    )]);
    phar_file(dir.path(), "library.phar", &bytes);
    let captured = get(dir.path());
    let result = super::super::project_unused::inspect_snapshot_detailed(
        &captured.snapshot,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(result
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("dead_next_to_archive")));
    assert!(!result
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("kept_by_archive")));
    assert!(result
        .problems
        .iter()
        .all(|(path, _)| !path.to_string_lossy().starts_with("phar://")));
}

#[test]
fn frozen_zip_phar_uses_the_same_loader_and_member_contract() {
    let dir = tiny();
    let bytes = rustphp_index::php::phar::tests_support::build_zip_phar(&[(
        "src/Zip.php",
        "<?php function zip_library() {}",
    )]);
    phar_file(dir.path(), "zip.phar.zip", &bytes);
    let captured = get(dir.path());
    assert_eq!(
        captured
            .snapshot
            .files
            .iter()
            .filter(|s| s.path.to_string_lossy().contains("zip.phar.zip"))
            .count(),
        2
    );
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path == dir.path().join("zip.phar.zip") && s.origin == Origin::Dependency));
}
#[test]
fn tar_archive_and_entry_metadata_retain_names_without_becoming_php_sources() {
    let dir = tiny();
    let bytes = rustphp_index::php::phar::tests_support::build_tar_phar(&[
        ("src/Lib.php", "<?php function metadata_library() {}"),
        (".phar/.metadata.bin", r#"O:14:"ExternalApiRef":0:{}"#),
        (
            ".phar/.metadata/src/Lib.php/.metadata.bin",
            r#"s:15:"entry_api_usage";"#,
        ),
    ]);
    phar_file(dir.path(), "metadata.phar.tar", &bytes);
    let captured = get(dir.path());
    assert!(captured
        .snapshot
        .external_references
        .iter()
        .any(|r| r == "ExternalApiRef"));
    assert!(captured
        .snapshot
        .external_references
        .iter()
        .any(|r| r == "entry_api_usage"));
    assert!(!captured
        .snapshot
        .files
        .iter()
        .any(|s| s.path.to_string_lossy().contains(".metadata")));
}
#[test]
fn archive_raw_byte_baseline_supports_artifacts_larger_than_one_php_source() {
    let dir = tiny();
    let payload = "filler data\n".repeat(210_000);
    let bytes = rustphp_index::php::phar::tests_support::build_phar(&[
        ("one.txt", &payload, false),
        ("two.txt", &payload, false),
    ]);
    assert!(bytes.len() > Limits::default().max_file_bytes);
    phar_file(dir.path(), "large-tool.phar", &bytes);
    let captured = get(dir.path());
    captured
        .validate(
            &ProjectScope::new(dir.path()),
            &BTreeMap::new(),
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(captured
        .baselines
        .iter()
        .any(|b| b.path == dir.path().join("large-tool.phar")));
}
#[test]
fn explicit_phar_alias_include_is_resolved_only_from_frozen_inventory() {
    let dir = tiny();
    closed(dir.path());
    write(dir.path(),"src/main.php","<?php function main() { include 'phar://test.phar/call.php'; } function used_by_alias() {} function unused_with_alias() {} main();");
    let bytes = rustphp_index::php::phar::tests_support::build_phar(&[(
        "call.php",
        "<?php used_by_alias();",
        true,
    )]);
    phar_file(dir.path(), "tool.phar", &bytes);
    let captured = get(dir.path());
    let analysis = super::super::project_unused::inspect_snapshot_detailed(
        &captured.snapshot,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(!analysis
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("used_by_alias")));
    assert!(analysis
        .problems
        .iter()
        .any(|(_, p)| p.diagnostic.message.contains("unused_with_alias")));
}

#[test]
fn unchecked_archive_authentication_does_not_hide_crc_checked_frozen_sources() {
    let dir = tiny();
    let path = dir.path().join("tools/legacy.phar");
    let mut bytes = rustphp_index::php::phar::tests_support::build_phar(&[(
        "src/Legacy.php",
        "<?php function legacy_archive_source() {}",
        false,
    )]);
    // Deliberately unchecked MD5-shaped signature: this test asserts source
    // inventory, never successful execution or signature authentication.
    bytes.truncate(bytes.len() - 40);
    bytes.extend_from_slice(&[0u8; 16]);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(b"GBMB");
    let archive = rustphp_index::php::phar::PharArchive::parse(&path, bytes.clone()).unwrap();
    assert!(matches!(
        archive.signature(),
        rustphp_index::php::phar::PharSignature::Unchecked(_)
    ));
    phar_file(dir.path(), "tools/legacy.phar", &bytes);
    let captured = get(dir.path());
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|file| file.text.contains("legacy_archive_source")));
    captured
        .validate(
            &ProjectScope::new(dir.path()),
            &BTreeMap::new(),
            &CancellationToken::new(),
        )
        .unwrap();
    let last_source = bytes.len() - 25;
    bytes[last_source] ^= 1;
    phar_file(dir.path(), "tools/legacy.phar", &bytes);
    let error = capture(
        &ProjectScope::new(dir.path()),
        BTreeMap::new(),
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert_eq!(error.kind, CaptureErrorKind::InvalidSource);
}

#[test]
fn archived_xml_and_documentation_are_not_executed_as_php_sources() {
    let dir = tiny();
    let bytes = rustphp_index::php::phar::tests_support::build_phar(&[
        ("phpunit.xml", "<?xml version=\"1.0\"?><phpunit/>", false),
        (
            "README.md",
            "# Example\n```php\n<?php this deliberately is not valid PHP\n```",
            false,
        ),
        (
            "bin/runner",
            "inline output <?php function archived_runner() {}",
            false,
        ),
    ]);
    phar_file(dir.path(), "tools/documented.phar", &bytes);
    let captured = get(dir.path());
    assert!(captured
        .texts
        .keys()
        .any(|path| path.to_string_lossy().ends_with("/phpunit.xml")));
    assert!(captured
        .texts
        .keys()
        .any(|path| path.to_string_lossy().ends_with("/README.md")));
    assert!(!captured.snapshot.files.iter().any(|file| file
        .path
        .to_string_lossy()
        .ends_with("/phpunit.xml")
        || file.path.to_string_lossy().ends_with("/README.md")));
    assert!(captured
        .snapshot
        .files
        .iter()
        .any(|file| file.path.to_string_lossy().ends_with("/bin/runner")));
    write(
        dir.path(),
        "src/include-doc.php",
        "<?php include 'phar://test.phar/README.md';",
    );
    // A reachable attempt to execute a data member is unresolved, never proof
    // that the documentation contains no additional PHP declarations.
    let captured = get(dir.path());
    assert_eq!(
        super::super::project_unused::inspect_snapshot_detailed(
            &captured.snapshot,
            &CancellationToken::new()
        )
        .unwrap_err(),
        super::super::project_unused::UnavailableReason::DynamicExposure
    );
}
