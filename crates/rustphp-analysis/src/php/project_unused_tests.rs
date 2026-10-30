use super::*;
fn path(value: &str) -> PathBuf {
    if cfg!(windows) && value.starts_with('/') {
        PathBuf::from(format!("C:{value}"))
    } else {
        PathBuf::from(value)
    }
}
fn file(path: &str, text: &str, origin: Origin) -> SourceFile {
    SourceFile {
        path: self::path(path),
        text: Arc::from(text),
        origin,
    }
}
fn snapshot(code: &str) -> Snapshot {
    Snapshot {
        revision: 7,
        files: vec![file("/project/app.php", code, Origin::Project)],
        authority: Authority {
            complete_project_php: true,
            complete_external_references: true,
        },
        policy: EntryPolicy {
            closed_world: true,
            ..Default::default()
        },
        external_references: Vec::new(),
        include_paths: Vec::new(),
        path_aliases: Vec::new(),
        archive_aliases: Vec::new(),
        limits: Limits::default(),
    }
}
fn unused(snapshot: &Snapshot) -> Vec<String> {
    inspect_snapshot_detailed(snapshot, &CancellationToken::new())
        .unwrap()
        .problems
        .into_iter()
        .map(|(_, p)| p.diagnostic.message)
        .collect()
}
fn names(snapshot: &Snapshot, expected: &[&str]) {
    let messages = unused(snapshot);
    assert_eq!(messages.len(), expected.len(), "{messages:?}");
    for expected in expected {
        assert!(
            messages
                .iter()
                .any(|m| m.contains(&format!("'{expected}'"))),
            "{messages:?}"
        );
    }
}
#[test]
fn unreachable_global_cycles_are_reported_and_live_transitive_calls_are_retained() {
    let input=snapshot("<?php function left(){right();} function right(){left();} function live(){leaf();} function leaf(){} live(); class Forgotten{} ");
    names(&input, &["left", "right", "Forgotten"]);
}
#[test]
fn known_members_and_closure_captures_follow_their_own_reachability_not_file_usage_counts() {
    let input=snapshot("<?php class Live{public function run(){used();}private function first(){$this->second();}private function second(){$this->first();}}function used(){}function dead(){ $capture=fn()=>helper(); }function helper(){} (new Live())->run();");
    names(&input, &["Live::first", "Live::second", "dead", "helper"]);
}
#[test]
fn entry_point_families_api_explicit_and_configuration_exposures_retain_their_members() {
    let mut input=snapshot("<?php class HealthController{private function action(){}}class QueueCommand{public function handle(){}}class FeatureTest{public function scenario(){}}/** @api */function exported(){}class Configured{private function hook(){}}function explicit(){}function dead(){}");
    input.policy.explicit_entries.push("explicit".into());
    input
        .external_references
        .push("App config uses Configured".into());
    names(&input, &["dead"]);
    input.policy.externally_exposed.push("*".into());
    names(&input, &[]);
}
#[test]
fn native_framework_inheritance_and_doc_api_survive_without_filename_conventions() {
    let mut input=snapshot("<?php class Arbitrary extends \\PHPUnit\\Framework\\TestCase{private function lifecycle(){}}/** @api */class Service{private function internal(){}}function dead(){}");
    input.files.push(file(
        "/vendor/phpunit.php",
        "<?php namespace PHPUnit\\Framework; class TestCase{}",
        Origin::Dependency,
    ));
    names(&input, &["dead"]);
}
#[test]
fn imports_overlays_and_dependency_provenance_use_the_frozen_sources() {
    let mut input =
        snapshot("<?php namespace App;use function Package\\entry as run;run();function dead(){}");
    input.files.push(file(
        "/project/lib.php",
        "<?php namespace Package;function entry(){leaf();}function leaf(){}",
        Origin::Project,
    ));
    input.files.push(file(
        "/vendor/library.php",
        "<?php function vendorUnused(){}",
        Origin::Dependency,
    ));
    names(&input, &["App\\dead"]);
    let before = inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap();
    input.files[0].text = Arc::from(
        "<?php namespace App;use function Package\\entry as run;run();function dead(){} dead();",
    );
    input.revision = 8;
    names(&input, &[]);
    assert_eq!(before.revision, 7);
}
#[test]
fn dynamic_dependency_receivers_preserve_their_bounded_hierarchy_without_hiding_dead_global_cycles()
{
    let mut input=snapshot("<?php function left(){right();}function right(){left();} (new \\Vendor\\Dispatcher())->dispatch('known');");
    input.files.push(file("/vendor/dispatcher.php","<?php namespace Vendor;class Dispatcher{public function dispatch($name){$this->$name();}public function known(){}}",Origin::Dependency));
    names(&input, &["left", "right"]);
}
#[test]
fn unknown_dependency_callbacks_retain_exportable_callables_but_not_disjoint_private_cycles() {
    let mut input=snapshot("<?php class Live{public function run(){}private function first(){$this->second();}private function second(){$this->first();}}function possiblyExported(){}(new Live())->run();");
    input.files.push(file(
        "/vendor/callbacks.php",
        "<?php class Dispatcher{public function invoke($callback){$callback();}}",
        Origin::Dependency,
    ));
    names(&input, &["Live::first", "Live::second"]);
}
#[test]
fn reflection_and_callable_literals_preserve_private_members_and_transitive_targets() {
    let input=snapshot("<?php class Reflected{private function hidden(){helper();}}function helper(){}function dead(){}$reflection=new ReflectionClass(Reflected::class);$reflection->getMethods();");
    names(&input, &["dead"]);
}
#[test]
fn incomplete_cancelled_invalid_or_bounded_out_inputs_never_produce_partial_findings() {
    let mut input = snapshot("<?php function dead(){}");
    input.authority.complete_project_php = false;
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::IncompleteAuthority
    );
    input.authority.complete_project_php = true;
    input.authority.complete_external_references = false;
    assert!(inspect_snapshot(&input, &CancellationToken::new()).is_none());
    input.authority.complete_external_references = true;
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(
        inspect_snapshot_detailed(&input, &token).unwrap_err(),
        UnavailableReason::Cancelled
    );
    input.limits.max_steps = 0;
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::Budget
    );
    input.limits = Limits::default();
    input.files.push(input.files[0].clone());
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::InvalidSnapshot
    );
}
#[test]
fn reachable_eval_unknown_include_and_parse_errors_explain_unavailability() {
    for code in [
        "<?php eval($source);function dead(){}",
        "<?php require $target;function dead(){}",
    ] {
        assert_eq!(
            inspect_snapshot_detailed(&snapshot(code), &CancellationToken::new()).unwrap_err(),
            UnavailableReason::DynamicExposure
        );
    }
    assert_eq!(
        inspect_snapshot_detailed(
            &snapshot("<?php function broken( {"),
            &CancellationToken::new()
        )
        .unwrap_err(),
        UnavailableReason::ParseErrors
    );
    let mut input = snapshot("<?php require __DIR__.'/lib.php';function dead(){}");
    input.files.push(file(
        "/project/lib.php",
        "<?php function libraryDead(){}",
        Origin::Project,
    ));
    names(&input, &["dead", "libraryDead"]);
}
#[test]
fn public_api_is_preserved_by_default_and_namespace_exposure_patterns_are_explicit() {
    let mut input=snapshot("<?php namespace App;function exposed(){}class Service{public function run(){}private function hidden(){}}namespace Internal;function dead(){}");
    input.policy.closed_world = false;
    names(&input, &["App\\Service::hidden"]);
    input.policy.closed_world = true;
    input.policy.externally_exposed.push("App\\*".into());
    names(&input, &["Internal\\dead"]);
}

#[test]
fn configured_and_caller_include_candidates_use_only_frozen_sources() {
    for roots in [vec![path("/library")], Vec::new()] {
        let target = if roots.is_empty() {
            "/project/bootstrap.php"
        } else {
            "/library/bootstrap.php"
        };
        let mut input = snapshot("<?php include 'bootstrap.php'; function liveFromLibrary() {} function deadProject() {}");
        input.include_paths = roots;
        input
            .files
            .push(file(target, "<?php liveFromLibrary();", Origin::Dependency));
        names(&input, &["deadProject"]);
    }
    let input = snapshot("<?php include 'not-captured.php'; function deadProject() {}");
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::DynamicExposure
    );
}

#[test]
fn explicit_relative_includes_never_invent_a_current_working_directory() {
    for expression in ["'./bootstrap.php'", "'../bootstrap.php'"] {
        let mut input = snapshot(&format!(
            "<?php include {expression}; function deadProject() {{}}"
        ));
        input.include_paths = vec![path("/project"), path("/library")];
        input
            .files
            .push(file("/project/bootstrap.php", "<?php", Origin::Dependency));
        input
            .files
            .push(file("/library/bootstrap.php", "<?php", Origin::Dependency));
        assert_eq!(
            inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
            UnavailableReason::DynamicExposure
        );
    }
}

#[test]
fn frozen_prefix_aliases_resolve_magic_directory_includes_without_disk_access() {
    let mut input = snapshot("<?php include __DIR__ . '/lib/bootstrap.php'; function liveFromLibrary() {} function deadProject() {}");
    input.path_aliases = vec![
        (path("/project/lib"), path("/stage/lib")),
        (path("/stage/lib"), path("/external/lib")),
    ];
    input.files.push(file(
        "/external/lib/bootstrap.php",
        "<?php liveFromLibrary();",
        Origin::Dependency,
    ));
    names(&input, &["deadProject"]);
    // A path component boundary, rather than a string prefix, owns an alias.
    input.path_aliases[0].0 = path("/project/li");
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::DynamicExposure
    );
    input.path_aliases = vec![
        (path("/project/lib"), path("/stage/lib")),
        (path("/stage/lib"), path("/project/lib")),
    ];
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::DynamicExposure
    );
}

#[test]
fn reachable_search_mutations_withhold_relative_include_absence_proofs() {
    for mutation in [
        "chdir('/outside');",
        "set_include_path('/outside');",
        "restore_include_path();",
        "ini_set('include_path', '/outside');",
        "ini_set($key, '/outside');",
        "use function chdir as move_dir; move_dir('/outside');",
        "$callback();",
    ] {
        let mut input = snapshot(&format!(
            "<?php {mutation} include 'bootstrap.php'; function deadProject() {{}}"
        ));
        input.include_paths.push(path("/library"));
        input
            .files
            .push(file("/library/bootstrap.php", "<?php", Origin::Dependency));
        assert_eq!(
            inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
            UnavailableReason::DynamicExposure,
            "{mutation}"
        );
    }
    let mut input = snapshot("<?php ini_set('memory_limit', '128M'); include 'bootstrap.php'; function deadMutation() { chdir('/outside'); }");
    input.include_paths.push(path("/library"));
    input
        .files
        .push(file("/library/bootstrap.php", "<?php", Origin::Dependency));
    names(&input, &["deadMutation"]);
}

#[test]
fn include_metadata_is_bounded_and_must_be_absolute() {
    let mut input = snapshot("<?php function deadProject() {}");
    input.include_paths = vec!["relative-library".into()];
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::InvalidSnapshot
    );
    input.include_paths.clear();
    input.path_aliases = vec![(path("/project/lib"), "relative-target".into())];
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::InvalidSnapshot
    );
    input.path_aliases.clear();
    input.include_paths = vec![path("/library"); 257];
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::Budget
    );
}

fn with_archive() -> Snapshot {
    let mut input = snapshot("<?php include 'phar://tool/src/bootstrap.php'; function liveInApp() {} function deadOutside() {}");
    let archive = path("/project/tool.phar");
    input.archive_aliases = vec![
        (archive.to_string_lossy().into_owned(), archive.clone()),
        ("tool".into(), archive.clone()),
    ];
    input.files.push(SourceFile {
        path: archive.clone(),
        text: Arc::from("<?php Phar::mapPhar('tool'); __HALT_COMPILER();"),
        origin: Origin::Dependency,
    });
    input.files.push(SourceFile {
        path: rustphp_index::php::phar::phar_url(&archive, "src/bootstrap.php").into(),
        text: Arc::from("<?php require __DIR__ . '/../keep.php';"),
        origin: Origin::Dependency,
    });
    input.files.push(SourceFile {
        path: rustphp_index::php::phar::phar_url(&archive, "keep.php").into(),
        text: Arc::from("<?php liveInApp();"),
        origin: Origin::Dependency,
    });
    input
}
#[test]
fn frozen_phar_aliases_and_member_magic_directories_keep_real_callers() {
    names(&with_archive(), &["deadOutside"]);
    let mut input = with_archive();
    input.files[0].text = Arc::from("<?php include 'phar://tool/.phar/stub.php'; function liveInApp() {} function deadOutside() {}");
    names(&input, &["deadOutside"]);
}
#[test]
fn frozen_physical_aliases_rewrite_the_archive_component_without_live_files() {
    let mut input = with_archive();
    let logical = path("/project/logical.phar");
    input
        .path_aliases
        .push((logical.clone(), path("/project/tool.phar")));
    let uri = rustphp_index::php::phar::phar_url(&logical, "src/bootstrap.php")
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    input.files[0].text = Arc::from(format!(
        "<?php include '{uri}'; function liveInApp() {{}} function deadOutside() {{}}"
    ));
    names(&input, &["deadOutside"]);
}
#[test]
fn unknown_or_escaping_phar_inputs_never_establish_absence_proofs() {
    for target in [
        "phar://unregistered/src/bootstrap.php",
        "phar://tool/../../outside.php",
    ] {
        let mut input = with_archive();
        input.files[0].text = Arc::from(format!(
            "<?php include '{target}'; function liveInApp() {{}} function deadOutside() {{}}"
        ));
        assert_eq!(
            inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
            UnavailableReason::DynamicExposure
        );
    }
    let mut input = with_archive();
    input.archive_aliases.clear();
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::InvalidSnapshot
    );
    let mut input = with_archive();
    let other = path("/project/other.phar");
    input
        .archive_aliases
        .push((other.to_string_lossy().into_owned(), other.clone()));
    input.archive_aliases.push(("tool".into(), other));
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::InvalidSnapshot
    );
}
#[test]
fn a_phar_loader_is_a_single_physical_source_not_a_duplicate_virtual_member() {
    let mut input = with_archive();
    input.files.push(SourceFile {
        path: rustphp_index::php::phar::phar_url(&path("/project/tool.phar"), ".phar/stub.php")
            .into(),
        text: Arc::from("<?php"),
        origin: Origin::Dependency,
    });
    assert_eq!(
        inspect_snapshot_detailed(&input, &CancellationToken::new()).unwrap_err(),
        UnavailableReason::InvalidSnapshot
    );
}
