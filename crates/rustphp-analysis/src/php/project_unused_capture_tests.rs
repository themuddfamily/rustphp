use super::*;
fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
fn tiny() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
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
    let external = tempfile::tempdir().unwrap();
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
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0)).unwrap();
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
