use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::PathBuf, sync::Arc};

fn convert(source: &str, marker: &str, name: &str) -> Result<(PhpRefactoring, String), String> {
    let path = PathBuf::from("/project/C.php");
    let memory = MemorySource::new();
    memory.insert(path.clone(), source);
    let db = PhpDb::new(Arc::new(memory));
    let files = [path.clone()];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let plan = closure_to_method(
        &ws,
        &path,
        TextSize::new(source.find(marker).unwrap() as u32),
        name,
    )?;
    let output = super::super::super::apply_edits(source, &plan.edits_for(&path));
    Ok((plan, output))
}

#[test]
fn capture_modes_and_typed_forwarding_wrapper_survive() {
    let source = "<?php class C { function make($value, &$shared) { return function (int &$arg, string $suffix = 'x') use ($value, &$shared): string { $shared++; $arg += $value; return $suffix; }; } }";
    let (plan, output) = convert(source, "$shared++", "process").unwrap();
    assert!(output.contains("function (int &$arg, string $suffix = 'x') use ($value, &$shared): string { return $this->process($shared, $value, $arg, $suffix); }"));
    assert!(output.contains(
        "private function process(&$shared, &$value, int &$arg, string $suffix = 'x'): string"
    ));
    assert!(output.contains("$shared++; $arg += $value; return $suffix;"));
    assert_eq!(plan.ops.len(), 1);
    assert!(!plan.warnings.is_empty());
}

#[test]
fn arrow_retains_automatic_capture_and_instance_binding() {
    let source = "<?php class C { private $n = 1; function make($captured) { return fn(int $x = 2): int => $this->n + $x + $captured; } }";
    let (_, output) = convert(source, "$this->n", "calculate").unwrap();
    assert!(output.contains("fn(int $x = 2): int => $this->calculate($captured, $x)"));
    assert!(output.contains("private function calculate(&$captured, int $x = 2): int"));
    assert!(output.contains("return $this->n + $x + $captured;"));
}

#[test]
fn capture_free_static_variadic_and_void_wrappers_are_preserved() {
    let source = "<?php class C { function make() { return static function (string ...$names): void { consume($names); }; } }";
    let (_, output) = convert(source, "consume", "dispatch").unwrap();
    assert!(
        output.contains("static function (string ...$names): void { self::dispatch(...$names); }")
    );
    assert!(output.contains("private static function dispatch(string ...$names): void"));
}

#[test]
fn unsafe_scopes_and_semantic_changes_are_explicit_refusals() {
    for (source, marker) in [
        ("<?php class C { function f() { return fn() => func_num_args(); } }", "func_num_args"),
        ("<?php class C { function f() { return function () { yield 1; }; } }", "yield"),
        ("<?php class C { function f() { return function () { static $n = 0; return ++$n; }; } }", "++$n"),
        ("<?php class C { function f() { return fn() => __METHOD__; } }", "__METHOD__"),
        ("<?php class C { function f() { return fn() => false ? $undefined : 1; } }", "fn"),
        ("<?php class C extends Base { function f() { return fn() => 1; } }", "fn"),
        ("<?php class C { use Helpers; function f() { return fn() => 1; } }", "fn"),
        ("<?php class C { function f($x) { return function (...$args) use ($x) { return $x; }; } }", "return $x"),
        ("<?php class C { function f() { return function &() { return $this->x; }; } }", "$this->x"),
    ] {
        assert!(convert(source, marker, "converted").is_err(), "{source}");
    }
    assert!(convert(
        "<?php class C { function taken() {} function f() { return fn() => 1; } }",
        "fn",
        "TAKEN"
    )
    .is_err());
    assert!(convert(
        "<?php class C { function f() { return fn() => 1; } }",
        "fn",
        "__invoke"
    )
    .is_err());
}

#[test]
fn resolved_parent_and_trait_members_are_checked_without_blanket_refusal() {
    let source = "<?php class Base { protected function baseValue() { return 1; } } trait Helpers { private function help() {} } class C extends Base { use Helpers; function make() { return function (int $x): int { return parent::baseValue() + $x; }; } }";
    let (_, output) = convert(source, "return parent::", "calculate").unwrap();
    assert!(output.contains("$this->calculate($x)"));
    assert!(output.contains("return parent::baseValue() + $x;"));
    assert!(convert(source, "return parent::", "baseValue").is_err());
    assert!(convert(source, "return parent::", "help").is_err());
    let aliases = "<?php trait Helpers { function help() {} } class C { use Helpers { help as aliased; } function make() { return fn() => 1; } }";
    assert!(convert(aliases, "fn", "aliased").is_err());
    assert!(convert(aliases, "fn", "calculate").is_ok());
}

#[test]
fn arrow_capture_initialization_and_optional_this_are_guarded() {
    for source in [
        "<?php class C { function make() { return fn() => false ? $missing : 1; } }",
        "<?php class C { function make($x) { unset($x); return fn() => false ? $x : 1; } }",
        "<?php class C { static function make() { return fn() => false ? $this->value : 1; } }",
        "<?php class C { function make() { return static fn() => false ? $this->value : 1; } }",
    ] {
        assert!(convert(source, "fn", "calculate").is_err());
    }
}

#[test]
fn creation_and_invocation_expressions_are_not_eagerly_evaluated_or_duplicated() {
    let source = "<?php class C { function make($x) { $closure = function (object $arg = new Token()) use (&$x): object { if ($x) { $x = mutate($arg); } return $arg; }; return consume($closure, sideEffect()); } }";
    let (_, output) = convert(source, "mutate", "invokeExtracted").unwrap();
    assert_eq!(output.matches("mutate($arg)").count(), 1);
    assert_eq!(output.matches("sideEffect()").count(), 1);
    assert!(output.contains("return consume($closure, sideEffect());"));
    assert!(output.contains("use (&$x): object { return $this->invokeExtracted($x, $arg); }"));
    // Defaults stay on the actual Closure; the helper receives the already bound argument.
    assert!(output.contains("function (object $arg = new Token()) use (&$x)"));
    assert!(
        output.contains("private function invokeExtracted(&$x, object $arg = new Token()): object")
    );
}

#[test]
fn dominating_straight_line_local_initializers_support_arrow_captures() {
    for source in [
        "<?php class C { function make() { $items = load(); return fn(): int => count($items); } }",
        "<?php class C { function make($ok) { if ($ok) { $items = load(); return fn(): int => count($items); } } }",
        "<?php class C { function make() { $items = []; { return fn(): int => count($items); } } }",
    ] {
        let (_, output) = convert(source, "fn", "countItems").unwrap();
        assert!(output.contains("fn(): int => $this->countItems($items)"));
        assert!(output.contains("private function countItems(&$items): int"));
        assert_eq!(output.matches("load()").count(), source.matches("load()").count());
    }
}

#[test]
fn foreach_and_catch_bindings_dominate_only_their_bodies() {
    for source in [
        "<?php class C { function make($items) { foreach ($items as $item) { $f = fn() => $item; } } }",
        "<?php class C { function make($items) { foreach ($items as $key => &$item) { $f = fn() => [$key, $item]; } } }",
        "<?php class C { function make($items) { foreach ($items as $item) $f = fn() => $item; } }",
        "<?php class C { function make() { try { fail(); } catch (RuntimeException $error) { return fn() => $error->getMessage(); } } }",
    ] {
        assert!(convert(source, "fn", "handle").is_ok(), "{source}");
    }
    for source in [
        "<?php class C { function make($items) { foreach ($items as $item) {} return fn() => false ? $item : null; } }",
        "<?php class C { function make() { try { fail(); } catch (RuntimeException $error) {} return fn() => false ? $error : null; } }",
        "<?php class C { function make($items) { foreach ([fn() => false ? $item : null] as $item) {} } }",
    ] {
        assert!(convert(source, "fn", "handle").is_err(), "{source}");
    }
}

#[test]
fn ambiguous_or_non_dominating_initializers_keep_lazy_undefined_reads_guarded() {
    for source in [
        "<?php class C { function make($ok) { if ($ok) { $items = []; } return fn() => false ? $items : null; } }",
        "<?php class C { function make($ok) { $ok && ($items = []); return fn() => false ? $items : null; } }",
        "<?php class C { function make() { $f = fn() => false ? $items : null; $items = []; return $f; } }",
        "<?php class C { function make() { $items = [fn() => false ? $items : null]; } }",
        "<?php class C { function make() { goto later; $items = []; later: return fn() => false ? $items : null; } }",
        "<?php class C { function make() { $items = []; unset($items); return fn() => false ? $items : null; } }",
        "<?php class C { function make() { $items = []; eval($code); return fn() => false ? $items : null; } }",
        "<?php class C { function make() { $items = []; extract($data); return fn() => false ? $items : null; } }",
        "<?php class C { function make() { $items = []; $$name = 1; return fn() => false ? $items : null; } }",
        "<?php class C { function make() { $items = []; include 'mutate.php'; return fn() => false ? $items : null; } }",
    ] {
        assert!(convert(source, "fn", "countItems").is_err(), "{source}");
    }
}
