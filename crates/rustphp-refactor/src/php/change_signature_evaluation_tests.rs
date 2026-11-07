use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::PathBuf, sync::Arc};

fn plan(source: &str, edit: impl FnOnce(&mut Vec<ParamSpec>)) -> (String, Vec<String>) {
    let path = Path::new("/project/evaluation.php");
    let memory = MemorySource::new();
    memory.insert(path, source);
    let db = PhpDb::new(Arc::new(memory));
    let files = [PathBuf::from(path)];
    let workspace = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let offset = TextSize::new(source.find("pair(").unwrap() as u32);
    let signature = signature_at(&workspace, path, offset).unwrap();
    let mut params = signature.params;
    edit(&mut params);
    let result = change_signature(&workspace, path, offset, "pair", &params, "").unwrap();
    let out = rustphp_syntax::printer::apply_text_edits(source, &result.edits_for(path)).unwrap();
    assert!(rustphp_syntax::php::parse(&out).ok(), "{out}");
    (out, result.warnings)
}

#[test]
fn reordered_argument_expressions_execute_once_in_original_order_without_caller_captures() {
    let source = "<?php function mark($tag): int { echo $tag; return 1; } function pair($a, $b) { return [$a, $b]; } pair(mark('first'), mark('second'));";
    let (out, warnings) = plan(source, |params| params.swap(0, 1));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        out.contains("return [$__rustphp_signature_arg1, $__rustphp_signature_arg0];"),
        "{out}"
    );
    assert!(out.contains("[mark('first'), mark('second')]"), "{out}");
    assert_eq!(out.matches("mark('first')").count(), 1);
    assert_eq!(out.matches("mark('second')").count(), 1);
    assert!(!out.contains("use ("));
    assert!(
        !out.contains("})("),
        "PHP5.6-compatible callback invocation is required"
    );
}

#[test]
fn removed_effects_are_evaluated_and_removed_object_values_live_through_the_target() {
    let source = "<?php class Payload {} function pair($gone, $kept) { echo 'target'; } pair(new Payload(), record());";
    let (out, warnings) = plan(source, |params| {
        params.remove(0);
    });
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        out.contains("return pair($__rustphp_signature_arg1);"),
        "{out}"
    );
    assert!(out.contains("[new Payload(), record()]"));
    assert!(
        !out.contains("pair(..."),
        "discarded object must be held until after target returns"
    );
    let source = "<?php function mark(): int { echo 'drop'; return 1; } function pair($gone, $kept) {} pair(mark(), 2);";
    let (out, warnings) = plan(source, |params| {
        params.remove(0);
    });
    assert!(warnings.is_empty());
    assert!(out.contains("pair(...\\call_user_func_array"));
    assert!(out.contains("[mark(), 2]"));
}

#[test]
fn receiver_and_full_nullsafe_chain_stay_native_and_are_not_duplicated() {
    let source = "<?php class Box { function pair($a, $b) {} function child(): ?Box { return $this; } } function make(): ?Box { return null; } make()?->child()?->pair(first(), second());";
    let (out, warnings) = plan(source, |params| params.swap(0, 1));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        out.contains("make()?->child()?->pair(...\\call_user_func_array"),
        "{out}"
    );
    assert_eq!(out.matches("make()?->child()").count(), 1);
    assert!(out.contains("[first(), second()]"));
}

#[test]
fn reference_arguments_and_reference_return_context_are_forwarded_as_real_references() {
    let source =
        "<?php function &pair(&$a, &$b) { return $a; } $x = 1; $y = 2; $alias =& pair($x, $y);";
    let (out, warnings) = plan(source, |params| params.swap(0, 1));
    assert!(warnings.is_empty(), "{warnings:?}");
    // Plain variables stay real references without a staging callback.
    assert!(out.contains("$alias =& pair($y, $x);"), "{out}");
    let source =
        "<?php function &pair(&$a, &$b) { return $a; } $r = [1, 2]; $alias =& pair($r[0], $r[1]);";
    let (out, warnings) = plan(source, |params| params.swap(0, 1));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        out.contains("$alias =& pair(...\\call_user_func_array"),
        "{out}"
    );
    assert!(out.contains("function(&$__rustphp_signature_arg0, &$__rustphp_signature_arg1)"));
    assert!(out.contains("return [&$__rustphp_signature_arg1, &$__rustphp_signature_arg0];"));
    assert!(out.contains("[&$r[0], &$r[1]]"));
    let source = "<?php function pair($a, $b) {} pair(1, 2);";
    let (out, warnings) = plan(source, |params| {
        params[0].by_ref = true;
    });
    assert!(warnings.iter().any(|warning| warning.contains("writable")));
    assert!(out.contains("pair(1, 2);"));
}

#[test]
fn caller_context_and_new_value_order_are_outside_the_staging_callback() {
    let source = "<?php declare(strict_types=1); function pair($a, $b) {} function run($counter) { pair(first(), second()); }";
    let (out, warnings) = plan(source, |params| {
        params.swap(0, 1);
        params.insert(
            0,
            ParamSpec {
                name: "newValue".into(),
                call_value: "$counter++ + strlen(__FUNCTION__)".into(),
                ..Default::default()
            },
        );
    });
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        out.contains("[first(), second(), $counter++ + strlen(__FUNCTION__)]"),
        "{out}"
    );
    assert!(out.contains("declare(strict_types=1)"));
    assert!(!out.contains("use ("));
    let source = "<?php\nfunction pair($a, $b) {}\npair(__LINE__, first());";
    let (out, warnings) = plan(source, |params| params.swap(0, 1));
    assert!(warnings.is_empty());
    assert!(out.contains("[3, first()]"), "{out}");
}

#[test]
fn nested_rewrites_compose_instead_of_overlapping_and_first_class_placeholders_remain() {
    let source = "<?php function pair($a, $b) { return $a; } pair(pair(first(), second()), third()); $closure = pair(...);";
    let (out, warnings) = plan(source, |params| params.swap(0, 1));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(out.matches("first()").count(), 1);
    assert_eq!(out.matches("second()").count(), 1);
    assert_eq!(out.matches("third()").count(), 1);
    assert_eq!(out.matches("...\\call_user_func_array").count(), 2, "{out}");
    assert!(out.contains("$closure = pair(...);"));
}

#[test]
fn genuinely_unproven_packs_and_removed_receiver_object_lifetimes_are_warned() {
    let source = "<?php function pair($a, $b) {} pair(...$dynamic);";
    let (out, warnings) = plan(source, |params| params.swap(0, 1));
    assert!(out.contains("pair(...$dynamic);"));
    assert!(warnings
        .iter()
        .any(|warning| warning.contains("call was not updated")));
    let source = "<?php class Box { function pair($gone, $kept) {} } $box = new Box; $box->pair(new Box, 1);";
    let (out, warnings) = plan(source, |params| {
        params.remove(0);
    });
    assert!(out.contains("$box->pair(new Box, 1);"));
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("lifetime envelope")),
        "{warnings:?}"
    );
}

/// Deferred local behavior oracle. Never executed during implementation.
#[test]
fn php_behavior_oracle_retains_trace_strictness_and_reference_identity() {
    if std::env::var_os("RUSTPHP_PHP_ORACLE_TESTS").is_none() {
        return;
    }
    let php = std::env::var_os("RUSTPHP_PHP_BIN").unwrap_or_else(|| "php".into());
    let cases = [
        "<?php function mark($s): int { echo $s; return 1; } function pair($a, $b) { echo 'call'; } pair(mark('a'), mark('b'));",
        "<?php declare(strict_types=1); function side(): int { echo 'side'; return 1; } function pair(int $a, int $b) {} try { pair('bad', side()); } catch (TypeError $e) { echo 'type'; }",
        "<?php function &pair(&$a, &$b) { $a++; return $a; } $x = 1; $y = 10; $alias =& pair($x, $y); $alias = 7; echo $x . ':' . $y;",
    ];
    let run = |code: &str| {
        std::process::Command::new(&php)
            .args([
                "-d",
                "display_errors=stderr",
                "-r",
                code.strip_prefix("<?php").unwrap(),
            ])
            .output()
            .unwrap()
    };
    for source in cases {
        let (out, warnings) = plan(source, |params| params.swap(0, 1));
        assert!(warnings.is_empty(), "{warnings:?}");
        let before = run(source);
        let after = run(&out);
        assert!(before.status.success() && after.status.success());
        assert_eq!(before.stdout, after.stdout);
        assert_eq!(before.stderr, after.stderr);
    }
    let source = "<?php class Payload { function __destruct() { echo 'drop'; } } function pair($gone, $kept) { echo 'call'; } pair(new Payload, 1); echo 'after';";
    let (out, warnings) = plan(source, |params| {
        params.remove(0);
    });
    assert!(warnings.is_empty());
    let before = run(source);
    let after = run(&out);
    assert!(before.status.success() && after.status.success());
    assert_eq!(before.stdout, after.stdout);
    assert_eq!(before.stderr, after.stderr);
}
