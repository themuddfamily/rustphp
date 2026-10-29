use super::*;
use std::path::Path;

fn selection(text: &str, fragment: &str) -> TextRange {
    let start = text.find(fragment).unwrap();
    range(start, start + fragment.len())
}
fn options() -> ExtractMethodOptions {
    ExtractMethodOptions {
        outputs: OutputStrategy::ByReference,
        ..Default::default()
    }
}
fn transform(
    text: &str,
    fragment: &str,
    options: ExtractMethodOptions,
) -> (String, PhpRefactoring) {
    let path = Path::new("/project/example.php");
    let plan =
        extract_method_with_options(path, text, selection(text, fragment), "compute", options)
            .unwrap();
    let mut changed = text.to_string();
    for (range, replacement) in plan.edits_for(path).iter().rev() {
        changed.replace_range(
            usize::from(range.start())..usize::from(range.end()),
            replacement,
        );
    }
    assert!(parse(&changed).errors().is_empty(), "{changed}");
    (changed, plan)
}

#[test]
fn references_preserve_alias_reads_and_immediate_output_writes() {
    let original = "<?php function run($a) { $alias =& $a; $a = 2; echo $alias; return $a; }";
    let (changed, _) = transform(original, "$a = 2; echo $alias;", options());
    assert!(changed.contains("compute($a, $alias);"), "{changed}");
    assert!(
        changed.contains("function compute(&$a, &$alias)"),
        "{changed}"
    );
    assert!(!changed.contains("return [$a"));
    let original = "<?php function run() { $a = 0; $alias =& $a; try { $a = 1; fail(); } catch (Throwable $e) { echo $alias; } }";
    let (changed, _) = transform(original, "$a = 1; fail();", options());
    assert!(changed.contains("try { compute($a); }"), "{changed}");
    assert!(changed.contains("function compute(&$a)"));
}

#[test]
fn new_reference_outputs_require_non_throwing_initialization_before_escape() {
    let source = "<?php function run($input) { $output = $input; $other = 1; $output += $other; return [$output, $other]; }";
    let (changed, _) = transform(
        source,
        "$output = $input; $other = 1; $output += $other;",
        options(),
    );
    assert!(
        changed.contains("compute($output, $input, $other);"),
        "{changed}"
    );
    assert!(changed.contains("function compute(&$output, &$input, &$other)"));
    for (source, fragment) in [
        (
            "<?php function f($a) { $out = may_throw($a); echo $out; }",
            "$out = may_throw($a);",
        ),
        (
            "<?php function f($a) { if ($a) { $out = 1; } echo $out; }",
            "if ($a) { $out = 1; }",
        ),
        ("<?php function f() { echo $missing; }", "echo $missing;"),
        (
            "<?php function f($a) { $out = 1; unset($a); echo $out; }",
            "$out = 1;",
        ),
        (
            "<?php function f($a, $b) { $a =& $b; echo $a; }",
            "$a =& $b;",
        ),
        (
            "<?php function f($a) { $x = get_defined_vars(); echo $a; }",
            "echo $a;",
        ),
        (
            "<?php function f($a) { while ($a) { while ($a) { break 2; } } }",
            "while ($a) { break 2; }",
        ),
    ] {
        assert!(
            extract_method_with_options(
                Path::new("/a.php"),
                source,
                selection(source, fragment),
                "compute",
                options()
            )
            .is_err(),
            "{fragment}"
        );
    }
}

#[test]
fn renamed_duplicates_preserve_bijective_roles_and_leave_unsafe_matches_unchanged() {
    let source = "<?php function run($a, $b) { $x = 0; $y = 0; $z = 0; $x = $a + 1; echo $x; $y = $b + 1; echo $y; $z = $missing + 1; echo $z; return [$x, $y]; }";
    let (changed, plan) = transform(
        source,
        "$x = $a + 1; echo $x;",
        ExtractMethodOptions {
            duplicates: DuplicateStrategy::Renamed,
            ..options()
        },
    );
    assert!(changed.contains("compute($x, $a);"), "{changed}");
    assert!(changed.contains("compute($y, $b);"), "{changed}");
    assert!(changed.contains("$z = $missing + 1; echo $z;"), "{changed}");
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("Skipped")));
    let source = "<?php function run($a) { $x = 0; $x = $a + 1; echo $x; $x = $a + 1; echo $x; }";
    let (changed, _) = transform(
        source,
        "$x = $a + 1; echo $x;",
        ExtractMethodOptions {
            duplicates: DuplicateStrategy::Exact,
            ..options()
        },
    );
    assert_eq!(changed.matches("compute($x, $a);").count(), 2, "{changed}");
    let source = "<?php function run($a, $b) { $x = 0; $y = 0; $x = $a + $a; echo $x; $y = $a + $b; echo $y; }";
    let (changed, _) = transform(
        source,
        "$x = $a + $a; echo $x;",
        ExtractMethodOptions {
            duplicates: DuplicateStrategy::Renamed,
            ..options()
        },
    );
    assert!(changed.contains("$y = $a + $b; echo $y;"));
}

#[test]
fn explicit_static_instance_choices_and_collision_guards_produce_safe_edits() {
    let source = "<?php class A { function run($a) { $out = 0; $out = $a + 1; return $out; } }";
    let (instance, _) = transform(
        source,
        "$out = $a + 1;",
        ExtractMethodOptions {
            method_kind: MethodKind::Instance,
            ..options()
        },
    );
    assert!(instance.contains("$this->compute($out, $a);"));
    assert!(instance.contains("private function compute(&$out, &$a)"));
    let (static_helper, _) = transform(
        source,
        "$out = $a + 1;",
        ExtractMethodOptions {
            method_kind: MethodKind::Static,
            ..options()
        },
    );
    assert!(static_helper.contains("self::compute($out, $a);"));
    assert!(static_helper.contains("private static function compute(&$out, &$a)"));
    let source =
        "<?php class A { function run($a) { $out = 0; $out = $this->field + $a; return $out; } }";
    assert!(extract_method_with_options(
        Path::new("/a.php"),
        source,
        selection(source, "$out = $this->field + $a;"),
        "compute",
        ExtractMethodOptions {
            method_kind: MethodKind::Static,
            ..options()
        }
    )
    .is_err());
    let source = "<?php function compute() {} function run($a) { echo $a; }";
    assert!(extract_method_with_options(
        Path::new("/a.php"),
        source,
        selection(source, "echo $a;"),
        "compute",
        options()
    )
    .is_err());
}

/// Optional behavior oracle: finite local PHP scripts only. Final verification
/// can set RUSTPHP_PHP_ORACLE_TESTS; feature implementation never runs this.
#[test]
fn php_oracle_preserves_aliases_and_partial_writes_before_caught_exceptions() {
    if std::env::var_os("RUSTPHP_PHP_ORACLE_TESTS").is_none() {
        return;
    }
    let executable = std::env::var_os("RUSTPHP_PHP_BIN").unwrap_or_else(|| "php".into());
    for (source, fragment) in [
        ("<?php function run($a) { $alias =& $a; $a = 2; echo $alias; } run(1);", "$a = 2; echo $alias;"),
        ("<?php function fail() { throw new Exception('stop'); } function run() { $a = 0; $alias =& $a; try { $a = 1; fail(); } catch (Throwable $e) { echo $alias; } } run();", "$a = 1; fail();"),
    ] {
        let (changed, _) = transform(source, fragment, options());
        let run = |code: &str| std::process::Command::new(&executable).args(["-d", "display_errors=stderr", "-r", code.strip_prefix("<?php").unwrap()]).output().unwrap();
        let before = run(source); let after = run(&changed);
        assert!(before.status.success() && after.status.success());
        assert_eq!(before.stdout, after.stdout);
        assert_eq!(before.stderr, after.stderr);
    }
}
