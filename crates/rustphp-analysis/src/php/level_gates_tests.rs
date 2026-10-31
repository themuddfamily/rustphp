use crate::php::registry::{
    DEPRECATED_SYNTAX, LANGUAGE_LEVEL, OPTIONAL_BEFORE_REQUIRED, REMOVED_SYNTAX,
};
use crate::php::{inspect_with, Options, Problem};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::PathBuf, sync::Arc};

fn problems(source: &str, level: (u8, u8)) -> Vec<Problem> {
    let path = PathBuf::from("/project/gates.php");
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
}

/// Language-level messages at `level`, each carrying the switch fix to
/// `since`.
fn gates(source: &str, level: (u8, u8), since: &str) -> Vec<String> {
    problems(source, level)
        .into_iter()
        .filter(|problem| problem.diagnostic.code == LANGUAGE_LEVEL)
        .map(|problem| {
            assert!(
                problem.fixes.iter().any(|fix| {
                    fix.title == format!("Switch to PHP {since} language level")
                        && fix.edits.is_empty()
                }),
                "{} ({:?})",
                problem.diagnostic.message,
                problem.fixes.iter().map(|f| &f.title).collect::<Vec<_>>()
            );
            problem.diagnostic.message
        })
        .collect()
}

fn below(since: &str) -> (u8, u8) {
    let (major, minor) = since.split_once('.').unwrap();
    let (major, minor): (u8, u8) = (major.parse().unwrap(), minor.parse().unwrap());
    if minor == 0 {
        (major - 1, if major == 8 { 4 } else { 6 })
    } else {
        (major, minor - 1)
    }
}

fn at(since: &str) -> (u8, u8) {
    let (major, minor) = since.split_once('.').unwrap();
    (major.parse().unwrap(), minor.parse().unwrap())
}

#[test]
fn syntax_is_gated_at_the_level_below_and_accepted_at_its_level() {
    let cases = [
        (
            "<?php function f($a, $b,) {}",
            "Trailing commas in parameter lists",
            "8.0",
        ),
        (
            "<?php $f = function () use ($a, $b,) {};",
            "Trailing commas in closure 'use' lists",
            "8.0",
        ),
        ("<?php strlen($a,);", "Trailing commas in calls", "7.3"),
        ("<?php $n = $object::class;", "'::class' on objects", "8.0"),
        (
            "<?php $n = Foo::{$name};",
            "Dynamic class constant fetch",
            "8.3",
        ),
        (
            "<?php $o = new ($class);",
            "'new' with an arbitrary expression",
            "8.0",
        ),
        (
            "<?php function f($a = new Foo()) {}",
            "'new' in an initializer",
            "8.1",
        ),
        (
            "<?php const A = new Foo();",
            "'new' in an initializer",
            "8.1",
        ),
        (
            "<?php #[Attr(new Foo())] class C {}",
            "'new' in an initializer",
            "8.1",
        ),
        (
            "<?php function f() { static $x = foo(); }",
            "Arbitrary static variable initializers",
            "8.3",
        ),
        (
            "<?php class C { final const X = 1; }",
            "Final class constants",
            "8.1",
        ),
        (
            "<?php trait T { const X = 1; }",
            "Constants in traits",
            "8.2",
        ),
        ("<?php function f((A&B)|null $x) {}", "DNF types", "8.2"),
        (
            "<?php class C { #[\\Override] public function m() {} }",
            "'#[\\Override]' attribute",
            "8.3",
        ),
        (
            "<?php #[\\Deprecated] function f() {}",
            "'#[\\Deprecated]' attribute",
            "8.4",
        ),
        (
            "<?php function f(#[\\SensitiveParameter] $p) {}",
            "'#[\\SensitiveParameter]' attribute",
            "8.2",
        ),
        (
            "<?php #[\\AllowDynamicProperties] class C {}",
            "'#[\\AllowDynamicProperties]' attribute",
            "8.2",
        ),
        (
            "<?php class C { #[\\ReturnTypeWillChange] public function m() {} }",
            "'#[\\ReturnTypeWillChange]' attribute",
            "8.1",
        ),
        (
            "<?php function f(): array {}",
            "Return type declarations",
            "7.0",
        ),
        (
            "<?php function f(int $x) {}",
            "Scalar type declarations",
            "7.0",
        ),
        ("<?php $a = $b ?? 1;", "null coalescing operator", "7.0"),
        ("<?php $a = $b <=> 1;", "spaceship operator", "7.0"),
        ("<?php $a = new class {};", "Anonymous classes", "7.0"),
        (
            "<?php function g() { yield from f(); }",
            "'yield from'",
            "7.0",
        ),
        ("<?php use A\\{B, C};", "Group 'use' declarations", "7.0"),
        (
            "<?php declare(strict_types=1);",
            "'declare(strict_types=1)'",
            "7.0",
        ),
        ("<?php [$a, $b] = $pair;", "Short list syntax '[]'", "7.1"),
        (
            "<?php foreach ($rows as $k => [$a, $b]) {}",
            "Short list syntax '[]'",
            "7.1",
        ),
        (
            "<?php list('a' => $a) = $pair;",
            "Keyed list destructuring",
            "7.1",
        ),
        (
            "<?php list(&$a) = $pair;",
            "Reference assignments in list destructuring",
            "7.3",
        ),
    ];
    for (source, feature, since) in cases {
        let older = gates(source, below(since), since);
        assert_eq!(older.len(), 1, "{source}: {older:?}");
        assert!(older[0].contains(feature), "{source}: {older:?}");
        assert!(
            older[0].contains(&format!("available since PHP {since}")),
            "{older:?}"
        );
        assert!(gates(source, at(since), since).is_empty(), "{source}");
    }
}

#[test]
fn dnf_types_report_once_and_plain_unions_keep_their_level() {
    let dnf = gates("<?php function f((A&B)|null $x) {}", (7, 4), "8.2");
    assert_eq!(dnf.len(), 1, "{dnf:?}");
    let union = gates("<?php function f(A|B $x) {}", (7, 4), "8.0");
    assert_eq!(union.len(), 1, "{union:?}");
    assert!(union[0].contains("Union types"));
    let pure = gates("<?php function f(A&B $x) {}", (8, 0), "8.1");
    assert_eq!(pure.len(), 1, "{pure:?}");
    assert!(pure[0].contains("Intersection types"));
}

#[test]
fn polyfilled_core_attributes_and_runtime_bodies_are_not_gated() {
    let source = r#"<?php
#[Attribute] class Override {}
class C { #[Override] public function m() {} }
function f() { $x = new Foo(); static $y = 1; return fn() => new Foo(); }
class D { public $p = 1; const E = 2; }
"#;
    assert!(gates(source, (8, 0), "8.3").is_empty());
}

#[test]
fn indented_heredoc_closing_marker_requires_php_73() {
    let source = "<?php\n$s = <<<EOT\n    text\n    EOT;\n";
    let older = gates(source, (7, 2), "7.3");
    assert_eq!(older.len(), 1, "{older:?}");
    assert!(older[0].contains("heredoc"));
    assert!(gates(source, (7, 3), "7.3").is_empty());
    assert!(gates("<?php\n$s = <<<EOT\ntext\nEOT;\n", (7, 2), "7.3").is_empty());
}

fn deprecations(source: &str, level: (u8, u8), code: &str) -> Vec<(String, Vec<String>)> {
    problems(source, level)
        .into_iter()
        .filter(|problem| problem.diagnostic.code == code)
        .map(|problem| {
            let applied: Vec<String> = problem
                .fixes
                .iter()
                .map(|fix| {
                    let mut text = source.to_string();
                    let mut edits = fix.edits.clone();
                    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start()));
                    for (range, replacement) in edits {
                        text.replace_range(std::ops::Range::<usize>::from(range), &replacement);
                    }
                    format!("{}: {text}", fix.title)
                })
                .collect();
            (problem.diagnostic.message, applied)
        })
        .collect()
}

#[test]
fn casts_deprecated_and_removed_by_level() {
    let integer = deprecations("<?php $x = (integer) $y;", (8, 5), DEPRECATED_SYNTAX);
    assert_eq!(integer.len(), 1, "{integer:?}");
    assert!(integer[0].0.contains("deprecated since PHP 8.5"));
    assert_eq!(integer[0].1, ["Replace with '(int)': <?php $x = (int) $y;"]);
    assert!(deprecations("<?php $x = (integer) $y;", (8, 4), DEPRECATED_SYNTAX).is_empty());
    assert!(deprecations(
        "<?php $x = (int) $y; $z = (bool) $y;",
        (8, 5),
        DEPRECATED_SYNTAX
    )
    .is_empty());

    let real = deprecations("<?php $x = (real) $y;", (7, 4), DEPRECATED_SYNTAX);
    assert_eq!(real.len(), 1, "{real:?}");
    assert_eq!(
        real[0].1,
        ["Replace with '(float)': <?php $x = (float) $y;"]
    );
    assert!(deprecations("<?php $x = (real) $y;", (7, 3), DEPRECATED_SYNTAX).is_empty());
    let removed = deprecations("<?php $x = (real) $y;", (8, 0), REMOVED_SYNTAX);
    assert_eq!(removed.len(), 1, "{removed:?}");
    assert!(removed[0].0.contains("removed in PHP 8.0"));
    assert!(deprecations("<?php $x = (real) $y;", (8, 0), DEPRECATED_SYNTAX).is_empty());

    let unset = deprecations("<?php $x = (unset) $y;", (7, 2), DEPRECATED_SYNTAX);
    assert_eq!(unset.len(), 1, "{unset:?}");
    assert_eq!(unset[0].1, ["Replace with 'null': <?php $x = null;"]);
    assert_eq!(
        deprecations("<?php $x = (unset) $y;", (8, 0), REMOVED_SYNTAX).len(),
        1
    );
}

#[test]
fn backtick_operator_is_deprecated_in_85_with_shell_exec_fix() {
    let source = "<?php $out = `ls -la $dir`;";
    let found = deprecations(source, (8, 5), DEPRECATED_SYNTAX);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].1,
        ["Replace with 'shell_exec()': <?php $out = shell_exec(\"ls -la $dir\");"]
    );
    assert!(deprecations(source, (8, 4), DEPRECATED_SYNTAX).is_empty());
}

#[test]
fn continue_targeting_switch_offers_break_and_continue_two() {
    let source = "<?php foreach ($a as $b) { switch ($b) { case 1: continue; default: break; } }";
    let found = deprecations(source, (7, 3), DEPRECATED_SYNTAX);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0.contains("equivalent to 'break'"));
    assert!(found[0].1[0].contains("case 1: break; default"));
    assert!(found[0].1[1].contains("case 1: continue 2; default"));
    assert!(deprecations(source, (7, 2), DEPRECATED_SYNTAX).is_empty());
    let fine = "<?php foreach ($a as $b) { switch ($b) { case 1: continue 2; } while (true) { continue; } }";
    assert!(deprecations(fine, (8, 5), DEPRECATED_SYNTAX).is_empty());
}

#[test]
fn void_by_reference_static_trait_access_and_serializable_are_81_deprecations() {
    let by_ref = deprecations("<?php function &f(): void {}", (8, 1), DEPRECATED_SYNTAX);
    assert_eq!(by_ref.len(), 1, "{by_ref:?}");
    assert_eq!(by_ref[0].1, ["Remove '&': <?php function f(): void {}"]);
    assert!(deprecations("<?php function &f(): void {}", (8, 0), DEPRECATED_SYNTAX).is_empty());
    assert!(deprecations("<?php function &f(): array {}", (8, 5), DEPRECATED_SYNTAX).is_empty());

    let traits = "<?php trait T { public static $x = 1; public static function m() {} } class C { use T; } T::m(); T::$x; C::m(); self::m();";
    let found = deprecations(traits, (8, 1), DEPRECATED_SYNTAX);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].0.contains("trait 'T'"));
    assert!(deprecations(traits, (8, 0), DEPRECATED_SYNTAX).is_empty());

    let serializable = "<?php class A implements \\Serializable { public function serialize() {} public function unserialize($d) {} }
class B implements \\Serializable { public function serialize() {} public function unserialize($d) {} public function __serialize(): array {} public function __unserialize(array $d): void {} }
class D extends B implements \\Serializable {}";
    let found = deprecations(serializable, (8, 1), DEPRECATED_SYNTAX);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0.contains("'Serializable'"));
    assert!(deprecations(serializable, (8, 0), DEPRECATED_SYNTAX).is_empty());
}

#[test]
fn partial_callables_get_class_and_underscore_class_name() {
    let partial = "<?php class C { function f() { return array_map('self::g', []); } function g() {} } $cb = 'parent::x'; $plain = 'A::b';";
    let found = deprecations(partial, (8, 2), DEPRECATED_SYNTAX);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].1[0].contains("array_map(self::g(...), [])"));
    assert!(found[1].1.is_empty());
    assert!(deprecations(partial, (8, 1), DEPRECATED_SYNTAX).is_empty());

    let get_class = "<?php class C { function f() { return get_class(); } } $n = get_class($x); $p = get_parent_class();";
    let found = deprecations(get_class, (8, 3), DEPRECATED_SYNTAX);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(
        found[0].1,
        ["Pass '$this': <?php class C { function f() { return get_class($this); } } $n = get_class($x); $p = get_parent_class();"]
    );
    assert!(found[1].1.is_empty());
    assert!(deprecations(get_class, (8, 2), DEPRECATED_SYNTAX).is_empty());

    let underscore = "<?php class _ {} class _Ok {}";
    assert_eq!(deprecations(underscore, (8, 4), DEPRECATED_SYNTAX).len(), 1);
    assert!(deprecations(underscore, (8, 3), DEPRECATED_SYNTAX).is_empty());
}

#[test]
fn optional_before_required_parameters() {
    let source = "<?php function f($a = 1, $b, Foo $c = null, $d, ?Foo $e = null, $f, $g = null, $h, $i = 2) {}";
    let at80 = deprecations(source, (8, 0), OPTIONAL_BEFORE_REQUIRED);
    assert_eq!(at80.len(), 2, "{at80:?}");
    assert!(at80[0]
        .0
        .contains("'$a' declared before required parameter '$h'"));
    assert!(at80[0].0.contains("deprecated since PHP 8.0"));
    assert_eq!(
        at80[0].1,
        ["Remove the default value: <?php function f($a, $b, Foo $c = null, $d, ?Foo $e = null, $f, $g = null, $h, $i = 2) {}"]
    );
    assert!(at80[1].0.contains("'$g'"));
    let at83 = deprecations(source, (8, 3), OPTIONAL_BEFORE_REQUIRED);
    assert_eq!(at83.len(), 3, "{at83:?}");
    assert!(at83[1].0.contains("'$e'") && at83[1].0.contains("since PHP 8.3"));
    assert!(deprecations(source, (7, 4), OPTIONAL_BEFORE_REQUIRED).is_empty());
    assert!(deprecations(
        "<?php function f($a, $b = 1, ...$rest) {}",
        (8, 5),
        OPTIONAL_BEFORE_REQUIRED
    )
    .is_empty());
}
