use crate::php::registry::LANGUAGE_LEVEL;
use crate::php::{inspect_with, Options};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::PathBuf, sync::Arc};

fn gates(source: &str, level: (u8, u8)) -> Vec<String> {
    let path = PathBuf::from("/project/php85.php");
    let memory = MemorySource::new();
    memory.insert(path.clone(), source);
    let db = PhpDb::new(Arc::new(memory));
    inspect_with(
        &db,
        &path,
        &Options {
            level: Some(level),
            ..Default::default()
        },
    )
    .into_iter()
    .filter(|problem| problem.diagnostic.code == LANGUAGE_LEVEL)
    .map(|problem| {
        assert!(
            problem
                .fixes
                .iter()
                .any(|fix| fix.title == "Switch to PHP 8.5 language level" && fix.edits.is_empty()),
            "{}",
            problem.diagnostic.message
        );
        problem.diagnostic.message
    })
    .collect()
}

#[test]
fn new_syntax_has_exact_level_switch_fixes() {
    let cases = [
        ("<?php (void)work();", "'(void)' cast"),
        ("<?php const X = (int)0.3;", "Casts in constant expressions"),
        (
            "<?php const X = static function () { return 1; };",
            "Closures in constant expressions",
        ),
        (
            "<?php function f($value = static fn() => 1) {}",
            "Closures in constant expressions",
        ),
        (
            "<?php class C { public $value = strlen(...); }",
            "First-class callables in constant expressions",
        ),
        (
            "<?php #[Example] const X = 1;",
            "Attributes on non-class constants",
        ),
        (
            "<?php #[\\NoDiscard] function f() { return 1; }",
            "NoDiscard",
        ),
        (
            "<?php #[\\DelayedTargetValidation] class C {}",
            "DelayedTargetValidation",
        ),
        (
            "<?php class C { #[\\Override] public string $name; }",
            "attribute on properties",
        ),
        (
            "<?php class C { public private(set) static string $name; }",
            "Static asymmetric visibility",
        ),
        (
            "<?php class C { public function __construct(public final string $name) {} }",
            "Final promoted properties",
        ),
    ];
    for (source, feature) in cases {
        let older = gates(source, (8, 4));
        assert_eq!(older.len(), 1, "{source}: {older:?}");
        assert!(older[0].contains(feature), "{source}: {older:?}");
        assert!(gates(source, (8, 5)).is_empty(), "{source}");
    }
}

#[test]
fn constant_context_stops_at_runtime_closure_bodies() {
    let source = r#"<?php
const FACTORY = static function ($callback = null) {
    $callback = static fn() => (int)0.3;
    return strlen(...);
};
function runtime() {
    $callback = static fn() => (string)1;
    return strlen(...);
}
class C { public function method() { return (float)1; } }
"#;
    let messages = gates(source, (8, 4));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("Closures in constant expressions"));
}

#[test]
fn callable_and_cast_constant_contexts_include_attribute_and_parameter_defaults() {
    let source = r#"<?php
#[Example(callback: strlen(...), size: (int)0.3)]
class C { public $callback = static fn() => 1; }
function f($callback = strlen(...), $size = (int)0.3) {}
"#;
    let messages = gates(source, (8, 4));
    assert_eq!(messages.len(), 5, "{messages:?}");
    assert!(gates(source, (8, 5)).is_empty());
}

#[test]
fn existing_attributes_nonstatic_visibility_and_runtime_expressions_stay_compatible() {
    let source = r#"<?php
namespace App;
use App\NoDiscard as LocalNoDiscard;
#[LocalNoDiscard] function local() { return 1; }
#[NoDiscard] function also_local() { return 2; }
#[DelayedTargetValidation] class Example {}
class C {
    public private(set) string $name;
    #[\Override] public function method() {}
    #[Example] public const VALUE = 1;
}
$value = (int)0.3;
$callback = static fn() => strlen(...);
"#;
    assert!(gates(source, (8, 4)).is_empty());
}

#[test]
fn project_compatibility_attribute_with_core_name_is_not_a_new_runtime_feature() {
    let source = "<?php #[Attribute] class NoDiscard {} #[NoDiscard] function f() { return 1; }";
    assert!(gates(source, (8, 4)).is_empty());
}
