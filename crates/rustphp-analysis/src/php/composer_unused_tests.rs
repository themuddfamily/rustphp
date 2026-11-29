use super::*;
use serde_json::json;

fn package(name: &str, namespace: &str) -> Value {
    json!({"name":name,"version":"1.0.0","autoload":{"psr-4":{(namespace):"src/"}}})
}
struct Fixture {
    directory: tempfile::TempDir,
    manifest: String,
}
impl Fixture {
    fn new(packages: Vec<Value>, required: &[&str]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join("vendor/composer")).unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        for package in &packages {
            std::fs::create_dir_all(root.join("vendor").join(package["name"].as_str().unwrap()))
                .unwrap();
        }
        let require: serde_json::Map<_, _> = required
            .iter()
            .map(|name| (name.to_string(), Value::String("*".into())))
            .collect();
        let manifest = json!({"require":require}).to_string();
        std::fs::write(root.join("composer.json"), &manifest).unwrap();
        std::fs::write(
            root.join("composer.lock"),
            json!({"packages":packages,"packages-dev":[]}).to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join("vendor/composer/installed.json"),
            json!({"packages":packages}).to_string(),
        )
        .unwrap();
        std::fs::write(root.join("src/main.php"), "<?php echo 'project';").unwrap();
        Self {
            directory,
            manifest,
        }
    }
    fn root(&self) -> &Path {
        self.directory.path()
    }
    fn findings(&self, overlays: &BTreeMap<PathBuf, String>) -> Option<Vec<Problem>> {
        let token = CancellationToken::new();
        let snapshot = snapshot(self.root(), overlays, &token)?;
        inspect(&snapshot, &token)
    }
}

#[test]
fn reports_only_direct_packages_without_namespace_import_string_or_config_evidence() {
    let fixture = Fixture::new(
        vec![
            package("acme/used", "Acme\\Used\\"),
            package("acme/unused", "Unused\\"),
            package("acme/config", "ConfigLib\\"),
            package("acme/string", "StringLib\\"),
        ],
        &["acme/used", "acme/unused", "acme/config", "acme/string"],
    );
    std::fs::write(fixture.root().join("src/main.php"), "<?php use Acme\\Used\\Thing as Alias; $thing = new Alias(); $class = 'StringLib\\\\Thing';").unwrap();
    std::fs::write(
        fixture.root().join("services.yaml"),
        "service: ConfigLib\\Service\n",
    )
    .unwrap();
    let findings = fixture.findings(&BTreeMap::new()).unwrap();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].diagnostic.message.contains("acme/unused"));
    assert!(
        findings[0]
            .diagnostic
            .message
            .contains("No statically found usages")
            && findings[0].diagnostic.message.contains("dynamic")
    );
    assert!(findings[0].fixes.is_empty());
    assert_eq!(
        &fixture.manifest[findings[0].diagnostic.range],
        "\"acme/unused\""
    );
}

#[test]
fn aliases_group_imports_and_unsaved_new_config_are_usage_evidence() {
    let fixture = Fixture::new(vec![package("acme/lib", "Acme\\Lib\\")], &["acme/lib"]);
    for text in [
        "<?php use Acme as A; new A\\Lib\\Thing();",
        "<?php use Acme\\{Lib\\Thing}; new Thing();",
    ] {
        let overlays = BTreeMap::from([(fixture.root().join("src/main.php"), text.into())]);
        assert!(fixture.findings(&overlays).unwrap().is_empty());
    }
    let overlays = BTreeMap::from([(
        fixture.root().join("services.yaml"),
        "service: Acme\\Lib\\Thing".into(),
    )]);
    assert!(fixture.findings(&overlays).unwrap().is_empty());
}

#[test]
fn runtime_dependencies_and_provide_replace_are_transitively_retained_with_cycles() {
    let mut used = package("acme/used", "Used\\");
    used["require"] = json!({"virtual/provider":"*"});
    let mut provider = package("acme/provider", "Provider\\");
    provider["provide"] = json!({"virtual/provider":"1.0"});
    provider["require"] = json!({"replaced/name":"*"});
    let mut replacement = package("acme/replacement", "Replacement\\");
    replacement["replace"] = json!({"replaced/name":"*"});
    replacement["require"] = json!({"acme/used":"*"});
    let fixture = Fixture::new(
        vec![used, provider, replacement],
        &["acme/used", "virtual/provider", "replaced/name"],
    );
    std::fs::write(
        fixture.root().join("src/main.php"),
        "<?php new \\Used\\Thing();",
    )
    .unwrap();
    assert!(fixture.findings(&BTreeMap::new()).unwrap().is_empty());
}

#[test]
fn implicit_plugins_metapackages_files_bins_and_classmaps_are_never_reported() {
    let mut packages = Vec::new();
    for (name, field, value) in [
        ("acme/plugin", "type", json!("composer-plugin")),
        ("acme/meta", "type", json!("metapackage")),
        ("acme/bin", "bin", json!(["bin/tool"])),
        (
            "acme/framework",
            "extra",
            json!({"laravel":{"providers":["Provider"]}}),
        ),
    ] {
        let mut p = package(name, "Implicit\\");
        p[field] = value;
        packages.push(p);
    }
    let mut files = package("acme/files", "Files\\");
    files["autoload"]["files"] = json!(["functions.php"]);
    packages.push(files);
    let mut classmap = package("acme/classmap", "Classmap\\");
    classmap["autoload"]["classmap"] = json!(["src/"]);
    packages.push(classmap);
    let fixture = Fixture::new(
        packages,
        &[
            "acme/plugin",
            "acme/meta",
            "acme/bin",
            "acme/framework",
            "acme/files",
            "acme/classmap",
        ],
    );
    assert!(fixture.findings(&BTreeMap::new()).unwrap().is_empty());
}

#[test]
fn missing_invalid_incomplete_canceled_and_oversized_inventory_is_not_negative_evidence() {
    let fixture = Fixture::new(vec![package("acme/lib", "Acme\\")], &["acme/lib"]);
    let canceled = CancellationToken::new();
    canceled.cancel();
    assert!(snapshot(fixture.root(), &BTreeMap::new(), &canceled).is_none());
    std::fs::write(fixture.root().join("src/main.php"), "<?php class {").unwrap();
    assert!(fixture.findings(&BTreeMap::new()).is_none());
    std::fs::write(fixture.root().join("src/main.php"), "<?php echo 'project';").unwrap();
    let overlays = BTreeMap::from([(
        fixture.root().join("services.yaml"),
        "x".repeat(MAX_FILE + 1),
    )]);
    assert!(fixture.findings(&overlays).is_none());
    std::fs::remove_file(fixture.root().join("vendor/composer/installed.json")).unwrap();
    assert!(fixture.findings(&BTreeMap::new()).is_none());
    let absent = Fixture::new(
        vec![package("acme/lib", "Acme\\")],
        &["acme/lib", "acme/missing"],
    );
    assert!(absent.findings(&BTreeMap::new()).is_none());
}

#[test]
fn opt_in_policy_controls_severity_and_disabled_or_scoped_rules() {
    use rustphp_settings::inspection_profiles::{Profiles, Rule};
    let fixture = Fixture::new(vec![package("acme/lib", "Acme\\")], &["acme/lib"]);
    let mut policy =
        Policy::from_settings(&Profiles::default(), Some(fixture.root()), true).unwrap();
    assert!(!enabled(Some(&policy), fixture.root()));
    policy.profile.inspections.insert(
        ID.into(),
        Rule {
            enabled: true,
            severity: Some("Error".into()),
            ..Default::default()
        },
    );
    let (_, problems) = project_problems(
        fixture.root(),
        &BTreeMap::new(),
        Some(&policy),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].diagnostic.severity, Severity::Error);
    policy.profile.inspections.get_mut(ID).unwrap().enabled = false;
    assert!(project_problems(
        fixture.root(),
        &BTreeMap::new(),
        Some(&policy),
        &CancellationToken::new()
    )
    .is_none());
}

#[test]
fn platform_variants_and_classmap_packages_do_not_disable_other_candidates() {
    let mut classmap = package("acme/classmap", "Classmap\\");
    classmap["autoload"]["classmap"] = json!(["src/"]);
    let fixture = Fixture::new(
        vec![package("acme/unused", "Unused\\"), classmap],
        &["acme/unused", "acme/classmap", "php-64bit", "ext-json"],
    );
    let findings = fixture.findings(&BTreeMap::new()).unwrap();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].diagnostic.message.contains("acme/unused"));
    let snapshot = snapshot(fixture.root(), &BTreeMap::new(), &CancellationToken::new()).unwrap();
    let canceled = CancellationToken::new();
    canceled.cancel();
    assert!(inspect(&snapshot, &canceled).is_none());
}

#[test]
fn missing_install_directory_or_mismatched_lock_version_is_incomplete() {
    let fixture = Fixture::new(vec![package("acme/lib", "Acme\\")], &["acme/lib"]);
    std::fs::remove_dir(fixture.root().join("vendor/acme/lib")).unwrap();
    assert!(fixture.findings(&BTreeMap::new()).is_none());
    std::fs::create_dir(fixture.root().join("vendor/acme/lib")).unwrap();
    let mut changed = package("acme/lib", "Acme\\");
    changed["version"] = json!("2.0.0");
    std::fs::write(
        fixture.root().join("composer.lock"),
        json!({"packages":[changed],"packages-dev":[]}).to_string(),
    )
    .unwrap();
    assert!(fixture.findings(&BTreeMap::new()).is_none());
}

#[test]
fn manifest_scope_and_highlighting_levels_disable_async_eligibility() {
    use rustphp_settings::inspection_profiles::{HighlightingLevel, Profiles, Rule};
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let mut policy = Policy::from_settings(&Profiles::default(), Some(root), false).unwrap();
    policy.profile.inspections.insert(
        ID.into(),
        Rule {
            include: vec!["src/**".into()],
            ..Default::default()
        },
    );
    assert!(!enabled(Some(&policy), root));
    policy
        .profile
        .inspections
        .get_mut(ID)
        .unwrap()
        .include
        .clear();
    assert!(enabled(Some(&policy), root));
    policy.severities.file_levels.insert(
        root.join("composer.json").to_string_lossy().into_owned(),
        HighlightingLevel::Syntax,
    );
    assert!(!enabled(Some(&policy), root));
}

#[cfg(unix)]
#[test]
fn internal_storage_directory_links_and_cycles_do_not_suppress_unused_findings() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new(vec![package("acme/unused", "Unused\\")], &["acme/unused"]);
    std::fs::create_dir_all(fixture.root().join("storage/app/public")).unwrap();
    std::fs::create_dir(fixture.root().join("public")).unwrap();
    symlink(
        "../storage/app/public",
        fixture.root().join("public/storage"),
    )
    .unwrap();
    // A proven directory cycle is visited once, not followed recursively.
    symlink("../../..", fixture.root().join("storage/app/public/back")).unwrap();
    let findings = fixture.findings(&BTreeMap::new()).unwrap();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].diagnostic.message.contains("acme/unused"));
}

#[cfg(unix)]
#[test]
fn source_alias_extensions_and_alias_editor_overlays_are_canonicalized() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new(vec![package("acme/lib", "Acme\\")], &["acme/lib"]);
    let backing = fixture.root().join("backing.data");
    std::fs::write(&backing, "<?php new \\Acme\\Thing();").unwrap();
    let alias = fixture.root().join("source.php");
    symlink("backing.data", &alias).unwrap();
    assert!(fixture.findings(&BTreeMap::new()).unwrap().is_empty());
    let overlay = BTreeMap::from([(alias.clone(), "<?php echo 'no use';".into())]);
    assert_eq!(fixture.findings(&overlay).unwrap().len(), 1);
    let conflicting = BTreeMap::from([
        (alias.clone(), "<?php echo 'first';".into()),
        (backing.clone(), "<?php echo 'different';".into()),
    ]);
    assert!(fixture.findings(&conflicting).is_none());
    let invalid = BTreeMap::from([(alias, "<?php class {".into())]);
    assert!(fixture.findings(&invalid).is_none());
}

#[cfg(unix)]
#[test]
fn internal_resource_file_links_are_stamped_without_reading_resource_bytes() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new(vec![package("acme/unused", "Unused\\")], &["acme/unused"]);
    let resource = fixture.root().join("resource.bin");
    std::fs::write(&resource, vec![0xff; MAX_FILE + 1]).unwrap();
    symlink("resource.bin", fixture.root().join("logo.png")).unwrap();
    assert_eq!(fixture.findings(&BTreeMap::new()).unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn external_broken_and_retargeted_links_are_not_proven_complete_inventory() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new(vec![package("acme/unused", "Unused\\")], &["acme/unused"]);
    let external = tempfile::tempdir().unwrap();
    std::fs::write(
        external.path().join("source.php"),
        "<?php new \\Unused\\Thing();",
    )
    .unwrap();
    let alias = fixture.root().join("source.php");
    symlink(external.path().join("source.php"), &alias).unwrap();
    assert!(fixture.findings(&BTreeMap::new()).is_none());
    std::fs::remove_file(&alias).unwrap();
    symlink("missing.php", &alias).unwrap();
    assert!(fixture.findings(&BTreeMap::new()).is_none());
    std::fs::remove_file(&alias).unwrap();
    let one = fixture.root().join("one.php");
    let two = fixture.root().join("two.php");
    std::fs::write(&one, "<?php echo 1;").unwrap();
    std::fs::write(&two, "<?php echo 2;").unwrap();
    symlink("one.php", &alias).unwrap();
    // The scan stamps links against the canonical root (macOS temp dirs sit
    // below the `/var` -> `/private/var` symlink).
    let root = rustphp_core::vfs::canonicalize_plain(fixture.root()).unwrap();
    let before = link_stamp(&alias, &root).unwrap();
    std::fs::remove_file(&alias).unwrap();
    symlink("two.php", &alias).unwrap();
    assert_ne!(link_stamp(&alias, &root).as_ref(), Some(&before));
    // A target replacement also changes the retained identity, even when the
    // link itself has not moved or changed its payload.
    let before = link_stamp(&alias, &root).unwrap();
    std::fs::remove_file(&two).unwrap();
    std::fs::write(&two, "<?php echo 3;").unwrap();
    assert_ne!(link_stamp(&alias, &root).as_ref(), Some(&before));
}

#[cfg(unix)]
#[test]
fn published_vendor_resource_links_retain_owner_without_hiding_unrelated_packages() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new(
        vec![
            package("acme/assets", "Assets\\"),
            package("acme/unused", "Unused\\"),
        ],
        &["acme/assets", "acme/unused"],
    );
    std::fs::write(
        fixture.root().join("vendor/acme/assets/logo.png"),
        [0xff, 0x00],
    )
    .unwrap();
    symlink(
        "vendor/acme/assets/logo.png",
        fixture.root().join("logo.png"),
    )
    .unwrap();
    let findings = fixture.findings(&BTreeMap::new()).unwrap();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].diagnostic.message.contains("acme/unused"));
}

#[test]
fn unused_ranges_resolve_only_root_sections_and_preserve_escaped_key_spelling() {
    let mut fixture = Fixture::new(vec![package("acme/lib", "Acme\\")], &["acme/lib"]);
    fixture.manifest =
        r#"{"extra":{"require":{"different/pkg":"*"}},"\u0072equire":{"\u0061cme\/lib":"*"}}"#
            .into();
    std::fs::write(fixture.root().join("composer.json"), &fixture.manifest).unwrap();
    let findings = fixture.findings(&BTreeMap::new()).unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        &fixture.manifest[findings[0].diagnostic.range],
        r#""\u0061cme\/lib""#
    );
    assert_eq!(
        serde_json::from_str::<String>(&fixture.manifest[findings[0].diagnostic.range]).unwrap(),
        "acme/lib"
    );
    assert!(
        usize::from(findings[0].diagnostic.range.start())
            > fixture.manifest.find(r#""\u0072equire""#).unwrap()
    );
    assert!(findings[0].fixes.is_empty());
}

#[test]
fn shared_manifest_checks_use_root_dependency_keys_not_nested_or_value_strings() {
    let fixture = Fixture::new(Vec::new(), &[]);
    let manifest = r#"{"extra":{"require":{"acme/lib":"nested"}},"\u0072equire":{"\u0061cme\/lib":"*"},"require-dev":{"other/pkg":"*"}}"#;
    let findings = super::super::inspect_composer_json(fixture.root(), manifest);
    assert_eq!(findings.len(), 2);
    let dependency = findings
        .iter()
        .find(|p| p.diagnostic.message.contains("acme/lib"))
        .unwrap();
    assert_eq!(
        &manifest[dependency.diagnostic.range],
        r#""\u0061cme\/lib""#
    );
    assert!(
        usize::from(dependency.diagnostic.range.start())
            > manifest.find(r#""\u0072equire""#).unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("composer.json")).unwrap(),
        fixture.manifest
    );
    let source = r#"{"extra":{"require":{"acme/lib":"*"}},"require":{"acme/lib":"*"}}"#;
    let ranges = super::super::dependency_ranges(source, "require").unwrap();
    assert_eq!(
        usize::from(ranges["acme/lib"].start()),
        source.rfind("\"acme/lib\"").unwrap()
    );
}

#[test]
fn root_span_mapping_handles_duplicate_decoded_keys_and_bounded_nesting() {
    let manifest =
        r#"{"require":{"old/pkg":"*"},"\u0072equire":{"a\/b":"value mentions \"a/b\""}}"#;
    let ranges = super::super::dependency_ranges(manifest, "require").unwrap();
    assert_eq!(ranges.len(), 1);
    assert_eq!(&manifest[ranges["a/b"]], r#""a\/b""#);
    assert!(!ranges.contains_key("old/pkg"));
    let nested = format!(
        "{{\"extra\":{}0{},\"require\":{{\"acme/lib\":\"*\"}}}}",
        "[".repeat(65),
        "]".repeat(65)
    );
    assert!(super::super::dependency_ranges(&nested, "require").is_none());
}
