//! Source/plan regressions: no PHP process is launched by these fixtures.
use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn proposals(source: &str, level: (u8, u8)) -> (String, Vec<PhpIntention>) {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let files = MemorySource::new();
    let path = Path::new("/project/conversions.php");
    files.insert(path, &text);
    let db = PhpDb::new(Arc::new(files));
    let options = Options {
        level: Some(level),
        ..Default::default()
    };
    let actions = intentions_at(&db, path, TextSize::from(at as u32), &options, &|_| {
        Vec::new()
    });
    (text, actions)
}
fn apply(source: &str, level: (u8, u8), title: &str) -> String {
    let (text, actions) = proposals(source, level);
    let action = actions
        .iter()
        .find(|a| a.title == title)
        .unwrap_or_else(|| panic!("missing {title}: {actions:?}"));
    let result = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
    assert!(rustphp_syntax::php::parse(&result).ok(), "{result}");
    result
}
fn absent(source: &str, level: (u8, u8), title: &str) {
    let (_, actions) = proposals(source, level);
    assert!(
        !actions.iter().any(|a| a.title == title),
        "{source}: {actions:?}"
    );
}
const SWITCH: &str = "Convert 'switch' to 'match'";
const NAMED: &str = "Use positional arguments";
const COALESCE: &str = "Replace with '??='";

#[test]
fn mixed_switch_values_keep_loose_tests_case_order_and_one_subject_evaluation() {
    let result = apply(
        "<?php function run() { swi<|>tch (subject()) { case '01': return first(); case 1: return second(); default: return fallback(); } }",
        (8, 0),
        SWITCH,
    );
    assert!(result.contains("match (true)"), "{result}");
    assert!(result.contains("$__rustphp_switch_subject == ('01')"));
    assert!(result.contains("$__rustphp_switch_subject == (1)"));
    assert!(result.find("('01')").unwrap() < result.find("== (1)").unwrap());
    assert_eq!(result.matches("subject()").count(), 1);
    assert_eq!(result.matches("first()").count(), 1);
    assert!(result.contains("finally"));
    assert!(result.contains("unset($__rustphp_switch_subject)"));
}

#[test]
fn switch_statement_no_match_is_inert_and_assignment_lvalues_stay_in_arms() {
    let result = apply(
        "<?php function run($value) { swi<|>tch ($value) { case 1: $a = first(); break; case 2: receiver()->value = second(); break; } after(); }",
        (8, 0),
        SWITCH,
    );
    assert!(result.contains("=> $a = first(),"), "{result}");
    assert!(result.contains("=> receiver()->value = second(),"));
    assert!(result.contains("default => null,"));
    assert!(!result.contains("$a = match"));
    assert!(result.contains("after();"));
}

#[test]
fn homogeneous_literal_switches_need_no_temporary_even_at_file_scope() {
    let result = apply(
        "<?php swi<|>tch (2) { case 1: echoValue(); break; default: other(); break; }",
        (8, 0),
        SWITCH,
    );
    assert!(result.contains("match (2)"));
    assert!(!result.contains("__rustphp"));
    let result = apply(
        "<?php swi<|>tch ('foo') { case 'bar': return 1; default: return 2; }",
        (8, 0),
        SWITCH,
    );
    assert!(result.contains("return match ('foo')"));
    absent(
        "<?php swi<|>tch ('01') { case '1': return 1; default: return 2; }",
        (8, 0),
        SWITCH,
    );
}

#[test]
fn switch_preserves_comments_and_allocates_collision_free_cleanup_temporaries() {
    let result = apply(
        "<?php function run($v) { $__rustphp_switch_subject = 9; swi<|>tch ($v) { /* keep */ case side(): return yes(); default: return no(); } }",
        (8, 0),
        SWITCH,
    );
    assert!(result.contains("/* keep */"));
    assert!(result.contains("$__rustphp_switch_subject_ = $v"));
    assert!(result.contains("unset($__rustphp_switch_subject_)"));
    assert_eq!(result.matches("side()").count(), 1);
}

#[test]
fn switches_refuse_unsupported_control_flow_and_observable_temporary_scope() {
    for code in [
        "<?php function run($x) { swi<|>tch ($x) { case 1: return 2; } after(); }",
        "<?php function run($x) { swi<|>tch ($x) { case 1: first(); case 2: second(); break; } }",
        "<?php function run($x) { swi<|>tch ($x) { default: case 1: return new class {}; } }",
        "<?php function run($x) { swi<|>tch ($x) { case 1: return get_defined_vars(); default: return []; } }",
        "<?php function &run($x) { swi<|>tch ($x) { case 1: return $x; default: return $x; } }",
        "<?php swi<|>tch (getValue()) { case 1: return 1; default: return 2; }",
        "<?php function run($x) { while (true) { swi<|>tch ($x) { case 1: action(); break 2; } } }",
    ] {
        absent(code, (8, 0), SWITCH);
    }
    absent(
        "<?php function run($x) { swi<|>tch ($x) { default: return 1; } }",
        (7, 4),
        SWITCH,
    );
}

#[test]
fn effectful_named_arguments_are_permuted_after_evaluation_in_source_order() {
    let result = apply(
        "<?php function target($a, $b) {} target(b: second(), a<|>: first());",
        (8, 0),
        NAMED,
    );
    assert!(
        result
            .contains("target(...(static function ($__rustphp_argument_0, $__rustphp_argument_1)"),
        "{result}"
    );
    assert!(result.contains("return [$__rustphp_argument_1, $__rustphp_argument_0]"));
    assert!(result.contains(")(second(), first())"));
    assert_eq!(result.matches("second()").count(), 1);
    assert!(!result.contains("use ("));
}

#[test]
fn named_staging_preserves_reference_aliases_and_stays_in_the_original_caller_scope() {
    let result = apply(
        "<?php function target(&$a, $b) {} function run(&$value) { target(b: inspectCaller(), a<|>: $value); }",
        (8, 0),
        NAMED,
    );
    assert!(
        result.contains("static function ($__rustphp_argument_0, &$__rustphp_argument_1)"),
        "{result}"
    );
    assert!(result.contains("return [&$__rustphp_argument_1, $__rustphp_argument_0]"));
    assert!(result.contains(")(inspectCaller(), $value)"));
}

#[test]
fn literals_reorder_directly_and_ordered_or_mixed_calls_only_drop_labels() {
    let result = apply(
        "<?php function target($a, $b) {} target(b: 2, a<|>: 1);",
        (8, 0),
        NAMED,
    );
    assert!(result.contains("target(1, 2)"));
    assert!(!result.contains("static function"));
    let result = apply(
        "<?php function target($a, $b) {} target(first(), b<|>: second());",
        (8, 0),
        NAMED,
    );
    assert!(result.contains("target(first(), second())"));
    let result = apply(
        "<?php function target($a, $b) {} target(a: first(), b<|>: second());",
        (8, 0),
        NAMED,
    );
    assert!(result.contains("target(first(), second())"));
}

#[test]
fn named_arguments_refuse_holes_unknown_names_variadic_keys_dynamic_dispatch_and_newer_syntax() {
    for code in [
        "<?php function target($a = 1, $b = 2) {} target(b<|>: second());",
        "<?php function target($a) {} target(unknown<|>: 1);",
        "<?php function target(...$args) {} target(key<|>: 1);",
        "<?php class Service { public function target($a, $b) {} } function run(Service $s) { $s->target(b: second(), a<|>: first()); }",
        "<?php function target(&$a, $b) {} target(b: second(), a<|>: new stdClass);",
    ] {
        absent(code, (8, 0), NAMED);
    }
    absent(
        "<?php function target($a, $b) {} target(b: 2, a<|>: 1);",
        (7, 4),
        NAMED,
    );
}

#[test]
fn named_comments_and_literal_new_receiver_are_preserved_without_duplicate_evaluation() {
    let result = apply(
        "<?php function target($a, $b) {} target(/* before */ b: second(), /* middle */ a<|>: first());",
        (8, 0),
        NAMED,
    );
    assert_eq!(result.matches("/* before */").count(), 1, "{result}");
    assert_eq!(result.matches("/* middle */").count(), 1);
    let result = apply(
        "<?php class Service { public function target($a, $b) {} } (new Service)->target(b: second(), a<|>: first());",
        (8, 0),
        NAMED,
    );
    assert_eq!(result.matches("new Service").count(), 1);
    assert!(result.contains("target(...(static function"));
}

#[test]
fn coalesce_assignment_supports_variables_and_proven_native_or_fresh_arrays() {
    let result = apply("<?php $value = $<|>value ?? fallback();", (7, 4), COALESCE);
    assert!(result.contains("$value ??= fallback()"));
    for code in [
        "<?php function run(array $data) { $data['key'] = $data<|>['key'] ?? fallback(); }",
        "<?php $data = []; $data['key'] = $data<|>['key'] ?? fallback();",
    ] {
        let result = apply(code, (7, 4), COALESCE);
        assert!(result.contains("$data['key'] ??= fallback()"), "{result}");
    }
}

#[test]
fn coalesce_assignment_refuses_observable_writes_effectful_keys_and_unproven_arrayaccess() {
    for code in [
        "<?php $obj->value = $obj<|>->value ?? fallback();",
        "<?php $data = []; $data[key()] = $data<|>[key()] ?? fallback();",
        "<?php $data = []; $data[$key] = $data<|>[$key] ?? fallback();",
        "<?php function run($data) { $data['key'] = $data<|>['key'] ?? fallback(); }",
        "<?php /** @param array $data */ function run($data) { $data['key'] = $data<|>['key'] ?? fallback(); }",
        "<?php function run(array $data) { pass($data); $data['key'] = $data<|>['key'] ?? fallback(); }",
        "<?php function run(array $data) { $alias =& $data; $data['key'] = $data<|>['key'] ?? fallback(); }",
        "<?php function run(array $data) { $mutate = function() use (&$data) {}; $data['key'] = $data<|>['key'] ?? fallback(); }",
    ] {
        absent(code, (8, 0), COALESCE);
    }
    absent("<?php $a = $<|>a ?? 1;", (7, 3), COALESCE);
}

#[test]
fn coalesce_comments_and_rhs_laziness_are_preserved() {
    let result = apply(
        "<?php $a = /* initialization */ $<|>a ?? fallback();",
        (7, 4),
        COALESCE,
    );
    assert_eq!(result.matches("/* initialization */").count(), 1);
    assert_eq!(result.matches("fallback()").count(), 1);
    assert!(result.contains("$a ??= fallback()"));
}

#[test]
fn coalesce_uses_evaluated_read_facts_without_weakening_native_array_proof() {
    for source in [
        "<?php function f(array $data) { $data[0] = $data<|>[0] ?? 1; }",
        "<?php $data = ['key' => null]; $data['key'] = $data<|>['key'] ?? nextValue();",
    ] {
        assert!(apply(source, (7, 4), COALESCE).contains("??="));
    }
    absent(
        "<?php $data = []; $data = new ArrayObject; $data[0] = $data<|>[0] ?? 1;",
        (7, 4),
        COALESCE,
    );
}

#[test]
fn named_arguments_accept_nested_parenthesized_fresh_receivers_once() {
    let result = apply(
        "<?php class Service { function target($a, $b) {} } ((new Service))->target(b: second(), a<|>: first());",
        (8, 0), NAMED,
    );
    assert_eq!(result.matches("new Service").count(), 1);
    assert_eq!(result.matches("second()").count(), 1);
    assert_eq!(result.matches("first()").count(), 1);
    assert!(result.contains("target(...(static function"));
}
