//! Plans only: execution is deferred to coordinated verification.
use super::*;
use rustphp_core::test_paths::abs;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::sync::Arc;

/// A fixture path: host paths (temporary directories) as they are, POSIX test
/// paths through [`abs`] (`/p` is not absolute on Windows).
fn host(path: &str) -> PathBuf {
    if Path::new(path).is_absolute() {
        path.into()
    } else {
        abs(path)
    }
}

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        for (path, text) in files {
            source.insert(host(path), text);
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(p, _)| host(p)).collect(),
        }
    }
    fn plan(&self, needle: &str, ns: &str, target: &str) -> Result<MoveGlobalPlan, String> {
        let path = &self.files[0];
        let text = self.db.text(path).unwrap();
        let at = text.find(needle).unwrap();
        move_global_symbol_checked(
            &PhpWorkspace {
                db: &self.db,
                files: &self.files,
                roots: &[],
            },
            path,
            TextSize::from(at as u32),
            ns,
            &host(target),
        )
    }
    fn after(&self, plan: &MoveGlobalPlan, path: &str) -> String {
        if let Some(content) = plan.plan.ops.iter().find_map(|op| match op {
            FileOp::Create(p, s) if *p == host(path) => Some(s.clone()),
            _ => None,
        }) {
            return content;
        }
        apply_edits(
            &self.db.text(&host(path)).unwrap(),
            &plan.plan.edits_for(&host(path)),
        )
    }
}

#[test]
fn moves_function_with_recursion_and_preserves_unrelated_declarations() {
    let f = Fixture::new(&[
        (
            "/p/source.php",
            "<?php namespace A;\n/** Recursive helper. */\nfunction work(int $n): int { return $n ? work($n - 1) : 1; }\nfunction stay() {}\n",
        ),
        (
            "/p/caller.php",
            "<?php namespace A; work(2); $f = work(...);",
        ),
    ]);
    let p = f.plan("work(int", "B", "/p/target.php").unwrap();
    let moved = f.after(&p, "/p/target.php");
    assert!(moved.contains("namespace B;"));
    assert!(moved.contains("/** Recursive helper. */"));
    assert!(moved.contains("\\B\\work($n - 1)"), "{moved}");
    let old = f.after(&p, "/p/source.php");
    assert!(old.contains("function stay()"));
    assert!(!old.contains("Recursive helper"));
    let calls = f.after(&p, "/p/caller.php");
    assert!(calls.contains("\\B\\work(2)"));
    assert!(calls.contains("\\B\\work(...)"));
    assert_eq!(p.inputs.get(&abs("/p/target.php")), Some(&None));
    assert_eq!(
        p.inputs
            .get(&abs("/p/source.php"))
            .as_ref()
            .unwrap()
            .as_deref(),
        Some(f.db.text(&abs("/p/source.php")).unwrap().as_ref())
    );
}

#[test]
fn rebinds_imported_types_functions_constants_and_phpdoc() {
    let f = Fixture::new(&[
        (
            "/p/source.php",
            "<?php namespace A; use Model\\Thing as T; use function Helpers\\assist as help; use const Values\\LIMIT as L;\n/** @param T $x @return T */\nfunction work(T $x): T { help(); $n = L; return $x; }",
        ),
        ("/p/model.php", "<?php namespace Model; class Thing {}"),
        (
            "/p/help.php",
            "<?php namespace Helpers; function assist() {}",
        ),
        ("/p/values.php", "<?php namespace Values; const LIMIT = 2;"),
    ]);
    let p = f.plan("work(T", "B", "/p/target.php").unwrap();
    let moved = f.after(&p, "/p/target.php");
    assert!(
        moved.contains("@param \\Model\\Thing $x @return \\Model\\Thing"),
        "{moved}"
    );
    assert!(moved.contains("work(\\Model\\Thing $x): \\Model\\Thing"));
    assert!(moved.contains("\\Helpers\\assist()"));
    assert!(moved.contains("\\Values\\LIMIT"));
}

#[test]
fn splits_typed_and_mixed_group_imports_preserving_aliases_and_constant_case() {
    let f = Fixture::new(&[
        ("/p/source.php", "<?php namespace A; function work() {}"),
        (
            "/p/caller.php",
            "<?php namespace Client; use A\\{function work as go, function other, const FLAG}; go();",
        ),
    ]);
    let p = f.plan("work()", "B", "/p/target.php").unwrap();
    let calls = f.after(&p, "/p/caller.php");
    assert!(calls.contains("use function B\\work as go;"), "{calls}");
    assert!(calls.contains("use function A\\other as other;"));
    assert!(calls.contains("use const A\\FLAG as FLAG;"));
    assert!(calls.contains("\\B\\work()"));
    let f = Fixture::new(&[
        ("/p/source.php", "<?php namespace A; const Limit = 3;"),
        (
            "/p/caller.php",
            "<?php use const A\\{Limit as L, Other}; echo L; $x = \\A\\Limit;",
        ),
    ]);
    let p = f.plan("Limit =", "B", "/p/target.php").unwrap();
    let calls = f.after(&p, "/p/caller.php");
    assert!(calls.contains("use const B\\Limit as L;"), "{calls}");
    assert!(calls.contains("\\B\\Limit"));
}

#[test]
fn rewrites_confirmed_runtime_callbacks_but_keeps_text_and_alias_strings() {
    let f = Fixture::new(&[
        ("/p/source.php", "<?php namespace A; function work() {}"),
        (
            "/p/caller.php",
            r#"<?php namespace Client; use function A\work as go; call_user_func('A\\work'); call_user_func_array('A\\work', []); call_user_func('go'); $ordinary = 'A\\work';"#,
        ),
    ]);
    let p = f.plan("work()", "B", "/p/target.php").unwrap();
    let calls = f.after(&p, "/p/caller.php");
    assert!(calls.contains("call_user_func('B\\\\work')"), "{calls}");
    assert!(calls.contains("call_user_func_array('B\\\\work', [])"));
    assert!(calls.contains("call_user_func('go')"));
    assert!(calls.contains("$ordinary = 'A\\\\work'"));
}

#[test]
fn appends_to_braced_namespace_without_changing_target_imports_or_strictness() {
    let f = Fixture::new(&[
        (
            "/p/source.php",
            "<?php declare(strict_types=1); namespace A; function work(): int { return 1; }",
        ),
        (
            "/p/target.php",
            "<?php declare(strict_types=1); namespace B { use Other\\Item; function stay() {} } namespace C { function other() {} }",
        ),
    ]);
    let p = f.plan("work()", "B", "/p/target.php").unwrap();
    let after = f.after(&p, "/p/target.php");
    assert!(after.contains("use Other\\Item;"));
    assert!(after.find("function work").unwrap() < after.find("namespace C").unwrap());
    assert_eq!(
        p.inputs
            .get(&abs("/p/target.php"))
            .as_ref()
            .unwrap()
            .as_deref(),
        Some(f.db.text(&abs("/p/target.php")).unwrap().as_ref())
    );
}

#[test]
fn rejects_collisions_ambiguous_declarations_and_unproven_fallbacks() {
    let f = Fixture::new(&[
        ("/p/source.php", "<?php namespace A; function work() {}"),
        ("/p/existing.php", "<?php namespace B; function WORK() {}"),
    ]);
    assert!(f
        .plan("work()", "B", "/p/target.php")
        .unwrap_err()
        .contains("already declares"));
    let f = Fixture::new(&[
        ("/p/source.php", "<?php namespace A; function work() {}"),
        ("/p/duplicate.php", "<?php namespace A; function WORK() {}"),
    ]);
    assert!(f
        .plan("work()", "B", "/p/target.php")
        .unwrap_err()
        .contains("ambiguous"));
    let f = Fixture::new(&[(
        "/p/source.php",
        "<?php namespace A; function work() { return unknown(); }",
    )]);
    assert!(f
        .plan("work()", "B", "/p/target.php")
        .unwrap_err()
        .contains("Cannot prove"));
}

#[test]
fn rejects_lexical_runtime_changes_and_multi_constant_or_conditional_moves() {
    for code in [
        "<?php namespace A; function work() { return __FILE__; }",
        "<?php namespace A; if (true) { function work() {} }",
    ] {
        let f = Fixture::new(&[("/p/source.php", code)]);
        assert!(f.plan("work()", "B", "/p/target.php").is_err());
    }
    let f = Fixture::new(&[(
        "/p/source.php",
        "<?php namespace A; const VALUE = 1, OTHER = 2;",
    )]);
    assert!(f
        .plan("VALUE =", "B", "/p/target.php")
        .unwrap_err()
        .contains("multi-constant"));
    let f = Fixture::new(&[
        (
            "/p/source.php",
            "<?php declare(strict_types=1); namespace A; function work() {}",
        ),
        ("/p/target.php", "<?php namespace B;"),
    ]);
    assert!(f
        .plan("work()", "B", "/p/target.php")
        .unwrap_err()
        .contains("strict_types"));
    assert!(f.plan("work()", "B", "/p/../escape.php").is_err());
}

#[test]
fn composer_registration_preserves_groups_fields_and_captured_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("source.php");
    let target = dir.path().join("moved.php");
    let manifest = dir.path().join("composer.json");
    let original = r#"{"name":"example/project","autoload":{"files":["source.php"],"psr-4":{"App\\":"src/"}},"autoload-dev":{"files":["tests/bootstrap.php"]},"extra":{"keep":true}}"#;
    std::fs::write(&manifest, original).unwrap();
    let path = source_path.to_str().unwrap();
    let f = Fixture::new(&[(path, "<?php namespace A; function work() {}")]);
    let p = f.plan("work()", "B", target.to_str().unwrap()).unwrap();
    assert!(!target.exists(), "planning must not create the target");
    assert_eq!(std::fs::read_to_string(&manifest).unwrap(), original);
    assert_eq!(p.inputs.get(&manifest), Some(&Some(original.into())));
    let replacement = p.plan.edits_for(&manifest);
    let updated: serde_json::Value =
        serde_json::from_str(&apply_edits(original, &replacement)).unwrap();
    assert_eq!(
        updated["autoload"]["files"],
        serde_json::json!(["source.php", "moved.php"])
    );
    assert_eq!(
        updated["autoload-dev"]["files"],
        serde_json::json!(["tests/bootstrap.php"])
    );
    assert_eq!(updated["extra"]["keep"], true);
    assert_eq!(updated["autoload"]["psr-4"]["App\\"], "src/");
}

#[test]
fn follows_namespace_relative_references_alias_calls_and_see_docs() {
    let f = Fixture::new(&[
        ("/p/source.php", "<?php namespace A; function work() {}"),
        (
            "/p/calls.php",
            "<?php namespace A; namespace\\work(); use function A\\work as alias; alias(); /** @see \\A\\work() */ function caller() {}",
        ),
    ]);
    let p = f.plan("work()", "B", "/p/moved.php").unwrap();
    let after = f.after(&p, "/p/calls.php");
    assert!(!after.contains("namespace\\work()"));
    assert!(after.contains("use function B\\work as alias;"));
    assert!(after.contains("@see \\B\\work()"), "{after}");
    assert_eq!(after.matches("\\B\\work()").count(), 3, "{after}");
}

#[test]
fn preserves_same_namespace_dependencies_and_refuses_target_alias_collisions() {
    let f = Fixture::new(&[
        (
            "/p/source.php",
            "<?php namespace A; const LIMIT = 4; function help() {} function work(): int { help(); return LIMIT; }",
        ),
        (
            "/p/target.php",
            "<?php namespace B; use function Other\\other as work;",
        ),
    ]);
    let p = f.plan("work()", "C", "/p/moved.php").unwrap();
    let moved = f.after(&p, "/p/moved.php");
    assert!(moved.contains("\\A\\help()"));
    assert!(moved.contains("\\A\\LIMIT"));
    assert!(f.after(&p, "/p/source.php").contains("const LIMIT = 4"));
    assert!(f
        .plan("work()", "B", "/p/target.php")
        .unwrap_err()
        .contains("import already binds"));
    let f = Fixture::new(&[(
        "/p/source.php",
        "<?php namespace A; const VALUE = 1; const OTHER = VALUE + 1;",
    )]);
    assert!(f
        .plan("VALUE =", "B", "/p/moved.php")
        .unwrap_err()
        .contains("initializer depends"));
}

#[test]
fn no_metadata_warns_about_manual_bootstrap_and_complex_docs_are_not_silently_rebound() {
    let f = Fixture::new(&[("/p/source.php", "<?php namespace A; function work() {}")]);
    let p = f.plan("work()", "A", "/p/moved.php").unwrap();
    assert!(p.plan.warnings.iter().any(|w| w.contains("bootstrap")));
    let f = Fixture::new(&[(
        "/p/source.php",
        "<?php namespace A; /** @template T of Item @param T $x */ function work($x) {}",
    )]);
    assert!(f
        .plan("work(", "B", "/p/moved.php")
        .unwrap_err()
        .contains("@template"));
    let f = Fixture::new(&[(
        "/p/source.php",
        "<?php namespace A; function work() { include 'relative.php'; }",
    )]);
    assert!(f
        .plan("work()", "B", "/p/moved.php")
        .unwrap_err()
        .contains("include/eval"));
}

#[test]
fn constants_keep_case_sensitive_short_names_and_case_insensitive_namespace_bindings() {
    let f = Fixture::new(&[
        ("/p/source.php", "<?php namespace App; const Limit = 2;"),
        (
            "/p/calls.php",
            "<?php use const app\\Limit as L; echo L; echo \\APP\\Limit; echo \\App\\LIMIT;",
        ),
    ]);
    let p = f.plan("Limit =", "Moved", "/p/moved.php").unwrap();
    let after = f.after(&p, "/p/calls.php");
    assert!(after.contains("use const Moved\\Limit as L;"), "{after}");
    assert!(after.contains("\\Moved\\Limit"));
    assert!(after.contains("\\App\\LIMIT"));
}
