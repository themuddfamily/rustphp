//! Project-wide graph integration fixtures; deliberately not executed during
//! source implementation. This module is compiled in both CLI feature modes.
use super::*;
use rustphp_analysis::php::project_unused::ID;
use rustphp_core::CancellationToken;
use rustphp_project::{ProjectModel, WorkspaceSnapshot};
use rustphp_settings::{inspection_profiles::Rule, Settings};
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::create_dir_all(dir.path().join(".rustphp")).unwrap();
    std::fs::write(dir.path().join(".rustphp/unused-code.json"),r#"{"version":1,"closed_world":true,"entries":[],"externally_exposed":[],"external_exposure":{"reviewed":true}}"#).unwrap();
    std::fs::write(
        dir.path().join("src/definitions.php"),
        "<?php\nfunction live(){}\nfunction dead(){}\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("caller.php"), "<?php live();").unwrap();
    dir
}
fn settings() -> Settings {
    let mut s = Settings::default();
    s.inspections.spelling = false;
    s.inspections.grammar = false;
    s.inspections.profiles.ide[0]
        .inspections
        .insert(ID.into(), Rule::default());
    s
}
fn policy(root: &Path, s: &Settings) -> Policy {
    Policy::from_settings(&s.inspections.profiles, Some(root), true).unwrap()
}
#[test]
fn one_complete_capture_keeps_callers_outside_selected_directory() {
    let dir = project();
    let workspace = WorkspaceSnapshot::try_load(vec![dir.path().into()]).unwrap();
    let policy = policy(dir.path(), &settings());
    let token = CancellationToken::new();
    let batch = ProjectUnusedBatch::prepare(&workspace, Some(&policy), &token)
        .unwrap()
        .unwrap();
    let selected = vec![dir.path().join("src/definitions.php")];
    batch.validate_selected(&selected).unwrap();
    let diagnostics = batch.diagnostics(&selected, Some(&policy));
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(diagnostics[0].1.message.contains("'dead'"));
    assert!(batch.texts().contains_key(&dir.path().join("caller.php")));
    assert!(batch
        .diagnostics(&[dir.path().join("caller.php")], Some(&policy))
        .is_empty());
    batch.validate(&token).unwrap();
}
#[test]
fn policy_output_filters_do_not_remove_sources_from_reachability() {
    let dir = project();
    let workspace = WorkspaceSnapshot::try_load(vec![dir.path().into()]).unwrap();
    let mut s = settings();
    s.inspections.profiles.ide[0]
        .inspections
        .get_mut(ID)
        .unwrap()
        .exclude = vec!["caller.php".into()];
    let policy = policy(dir.path(), &s);
    let batch = ProjectUnusedBatch::prepare(&workspace, Some(&policy), &CancellationToken::new())
        .unwrap()
        .unwrap();
    let found = batch.diagnostics(&[dir.path().join("src/definitions.php")], Some(&policy));
    assert_eq!(found.len(), 1);
    assert!(found[0].1.message.contains("'dead'"));
    s.inspections.profiles.ide[0]
        .inspections
        .get_mut(ID)
        .unwrap()
        .exclude = vec!["src/**".into()];
    assert!(batch
        .diagnostics(
            &[dir.path().join("src/definitions.php")],
            Some(&self::policy(dir.path(), &s))
        )
        .is_empty());
}
#[test]
fn attached_roots_are_included_before_selection() {
    let dir = project();
    let attached = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    std::fs::write(dir.path().join("caller.php"), "<?php").unwrap();
    std::fs::write(attached.path().join("caller.php"), "<?php live();").unwrap();
    ProjectModel {
        content_roots: vec![attached.path().into()],
        ..Default::default()
    }
    .save(dir.path())
    .unwrap();
    let workspace = WorkspaceSnapshot::try_load(vec![dir.path().into()]).unwrap();
    let policy = policy(dir.path(), &settings());
    let batch = ProjectUnusedBatch::prepare(&workspace, Some(&policy), &CancellationToken::new())
        .unwrap()
        .unwrap();
    let found = batch.diagnostics(&[dir.path().join("src/definitions.php")], Some(&policy));
    assert_eq!(found.len(), 1);
    assert!(found[0].1.message.contains("'dead'"));
    assert!(batch
        .texts()
        .contains_key(&attached.path().join("caller.php")));
}
#[test]
fn body_only_change_outside_selection_recomputes_graph_and_invalidates_old_batch() {
    let dir = project();
    let workspace = WorkspaceSnapshot::try_load(vec![dir.path().into()]).unwrap();
    let policy = policy(dir.path(), &settings());
    let token = CancellationToken::new();
    let first = ProjectUnusedBatch::prepare(&workspace, Some(&policy), &token)
        .unwrap()
        .unwrap();
    std::fs::write(dir.path().join("caller.php"), "<?php dead();").unwrap();
    assert!(first.validate(&token).is_err());
    assert!(first.texts()[&dir.path().join("caller.php")].contains("live"));
    let second = ProjectUnusedBatch::prepare(&workspace, Some(&policy), &token)
        .unwrap()
        .unwrap();
    let found = second.diagnostics(&[dir.path().join("src/definitions.php")], Some(&policy));
    assert_eq!(found.len(), 1);
    assert!(found[0].1.message.contains("'live'"));
}
#[test]
fn default_profile_is_not_an_implicit_graph_opt_in_and_cancelled_capture_is_an_error() {
    let dir = project();
    let workspace = WorkspaceSnapshot::try_load(vec![dir.path().into()]).unwrap();
    let ordinary = policy(dir.path(), &Settings::default());
    assert!(
        ProjectUnusedBatch::prepare(&workspace, Some(&ordinary), &CancellationToken::new())
            .unwrap()
            .is_none()
    );
    let token = CancellationToken::new();
    token.cancel();
    let enabled = policy(dir.path(), &settings());
    let result = ProjectUnusedBatch::prepare(&workspace, Some(&enabled), &token);
    assert!(matches!(result,Err(e)if e.contains("cancel")));
}
#[test]
fn parse_errors_and_incomplete_workspace_are_unavailable_not_empty_success() {
    let dir = project();
    std::fs::write(dir.path().join("broken.php"), "<?php function (").unwrap();
    let mut workspace = WorkspaceSnapshot::try_load(vec![dir.path().into()]).unwrap();
    let policy = policy(dir.path(), &settings());
    assert!(
        matches!(ProjectUnusedBatch::prepare(&workspace,Some(&policy),&CancellationToken::new()),Err(e)if e.contains("parse")||e.contains("Parse"))
    );
    workspace
        .warnings
        .push("Attached source root is inaccessible".into());
    assert!(
        matches!(ProjectUnusedBatch::prepare(&workspace,Some(&policy),&CancellationToken::new()),Err(e)if e.contains("inaccessible"))
    );
}
#[test]
fn graph_findings_never_enter_or_escape_per_file_cache() {
    let dir = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    let cache = ResultCache {
        dir: dir.path().into(),
        context: "test".into(),
    };
    let graph = Diagnostic::new(
        TextRange::empty(TextSize::new(0)),
        Severity::Warning,
        ID,
        "unused",
    );
    let local = Diagnostic::new(
        TextRange::empty(TextSize::new(0)),
        Severity::Warning,
        "PhpSyntaxError",
        "syntax",
    );
    cache.put("<?php", &[graph.clone(), local]);
    let stored = std::fs::read_to_string(cache.key("<?php")).unwrap();
    assert!(!stored.contains(ID));
    let found = cache.get("<?php").unwrap();
    assert_eq!(found.len(), 1);
    std::fs::write(
        cache.key("old"),
        serde_json::to_vec(&vec![CachedDiagnostic {
            start: 0,
            end: 0,
            severity: "warning".into(),
            code: ID.into(),
            message: graph.message,
        }])
        .unwrap(),
    )
    .unwrap();
    assert!(cache.get("old").unwrap().is_empty());
}

fn run_cli(args: &crate::args::InspectArgs, settings: &Settings) -> (i32, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    #[cfg(feature = "python")]
    let code = crate::inspect::run_with(args, settings, Some(None), &mut out, &mut err);
    #[cfg(not(feature = "python"))]
    let code = crate::inspect::run(args, settings, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}
fn args(root: &Path, output: &Path) -> crate::args::InspectArgs {
    crate::args::InspectArgs {
        project: root.into(),
        profile: crate::profile::PROJECT_DEFAULT.into(),
        output: output.into(),
        dir: Some(root.join("src")),
        changes: false,
        format: crate::args::ReportFormat::Json,
        verbosity: 0,
    }
}
#[test]
fn both_headless_modes_export_only_selected_graph_findings_at_frozen_positions() {
    let dir = project();
    let output = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    let mut settings = settings();
    settings.inspections.profiles.ide[0]
        .inspections
        .get_mut(ID)
        .unwrap()
        .severity = Some("ERROR".into());
    let (code, _, error) = run_cli(&args(dir.path(), output.path()), &settings);
    assert_eq!(code, 1, "{error}");
    assert!(error.is_empty(), "{error}");
    let report: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(output.path().join(format!("{ID}.json"))).unwrap(),
    )
    .unwrap();
    let items = report["problems"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["path"], "src/definitions.php");
    assert_eq!(items[0]["line"], 3);
    assert_eq!(items[0]["highlighted_element"], "dead");
    assert_eq!(items[0]["problem_class"]["severity"], "ERROR");
}
#[test]
fn changes_selection_does_not_remove_unchanged_callers_from_the_graph() {
    let dir = project();
    let root = dir.path();
    let repo = rustphp_vcs::GitRepo::init(root).unwrap();
    for (key, value) in [
        ("user.name", "CLI Fixture"),
        ("user.email", "cli-fixture@example.invalid"),
    ] {
        assert!(std::process::Command::new("git")
            .args(["config", key, value])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
    }
    repo.commit(
        &[
            root.join("caller.php"),
            root.join("src/definitions.php"),
            root.join(".rustphp/unused-code.json"),
        ],
        "fixture",
        false,
    )
    .unwrap();
    std::fs::write(
        root.join("src/definitions.php"),
        "<?php\nfunction live(){}\nfunction dead(){}\n// changed body inventory\n",
    )
    .unwrap();
    let output = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    let mut args = args(root, output.path());
    args.changes = true;
    let (code, _, error) = run_cli(&args, &settings());
    assert_ne!(code, 2, "{error}");
    let report: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(output.path().join(format!("{ID}.json"))).unwrap(),
    )
    .unwrap();
    let items = report["problems"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["highlighted_element"], "dead");
}
#[test]
fn unavailable_full_graph_returns_error_before_any_success_report() {
    let dir = project();
    std::fs::write(dir.path().join("src/broken.php"), "<?php function (").unwrap();
    let output = tempfile::tempdir_in(rustphp_core::test_paths::canonical_temp_dir()).unwrap();
    let (code, _, error) = run_cli(&args(dir.path(), output.path()), &settings());
    assert_eq!(code, 2);
    assert!(error.contains("unavailable"), "{error}");
    assert!(!output.path().join(format!("{ID}.json")).exists());
    assert!(!output.path().join(".descriptions.json").exists());
}
