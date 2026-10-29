//! Plan fixtures plus a finite PHP engine comparison gated for final acceptance.
use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;
const TITLE: &str = "Convert 'match' to 'switch'";

fn proposals(source: &str, level: (u8, u8)) -> (String, Vec<PhpIntention>) {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let files = MemorySource::new();
    let path = Path::new("/project/match.php");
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
fn convert(source: &str) -> String {
    let (text, actions) = proposals(source, (8, 0));
    let action = actions
        .iter()
        .find(|a| a.title == TITLE)
        .unwrap_or_else(|| panic!("missing action: {source}: {actions:?}"));
    let result = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
    assert!(rustphp_syntax::php::parse(&result).ok(), "{result}");
    result
}
fn absent(source: &str, level: (u8, u8)) {
    let (_, actions) = proposals(source, level);
    assert!(
        !actions.iter().any(|a| a.title == TITLE),
        "{source}: {actions:?}"
    );
}

#[test]
fn return_lowering_keeps_strict_identity_arm_order_and_once_only_subject() {
    let result = convert(
        "<?php function run() { return mat<|>ch (subject()) { '01' => first(), 1, true => second(), default => fallback() }; }",
    );
    assert_eq!(result.matches("subject()").count(), 1);
    assert!(result.contains("switch (true)"), "{result}");
    assert!(result.contains("case ($__rustphp_match_subject === ('01')):"));
    assert!(result.contains("case ($__rustphp_match_subject === (1)):"));
    assert!(result.contains("case ($__rustphp_match_subject === (true)):"));
    assert!(result.find("('01')").unwrap() < result.find("=== (1)").unwrap());
    assert_eq!(result.matches("second()").count(), 1);
    assert!(
        result.find("unset($__rustphp_match_subject)").unwrap()
            < result.find("return $__rustphp_match_result").unwrap()
    );
    assert!(!result.contains("function ("));
}

#[test]
fn assignment_and_discarded_statement_contexts_keep_arm_values_in_the_caller() {
    let result = convert(
        "<?php function run($x) { $result = (mat<|>ch ($x) { 1 => new class {}, default => value() }); after(); }",
    );
    assert!(result.contains("$result = $__rustphp_match_result;"));
    assert_eq!(result.matches("new class").count(), 1);
    assert_eq!(result.matches("value()").count(), 1);
    assert!(result.contains("after();"));
    let result =
        convert("<?php function run($x) { mat<|>ch ($x) { 1 => act(), default => other() }; }");
    assert!(!result.contains("return $__rustphp_match_result"));
    assert!(result.contains("unset($__rustphp_match_result)"));
}

#[test]
fn missing_default_uses_native_error_without_shadowable_exception_names() {
    let result = convert(
        "<?php namespace App; class UnhandledMatchError extends \\Exception {} function run($x) { return mat<|>ch ($x) { 1 => 'one' }; }",
    );
    assert!(result.contains("default:"));
    assert!(
        result.contains("match ($__rustphp_match_subject) {};"),
        "{result}"
    );
    assert!(!result.contains("throw new UnhandledMatchError"));
    assert!(!result.contains("throw new \\UnhandledMatchError"));
    let result = convert("<?php function run() { return mat<|>ch (subject()) {}; }");
    assert_eq!(result.matches("subject()").count(), 1);
    assert!(result.contains("match ($__rustphp_match_subject) {}"));
}

#[test]
fn homogeneous_defaulted_literal_matches_work_at_file_scope_without_temporaries() {
    let result = convert("<?php $result = mat<|>ch (2) { 1, 2 => 'yes', default => 'no' };");
    assert!(result.contains("switch (2)"));
    assert!(!result.contains("__rustphp"));
    assert!(result.contains("case 1:\n    case 2:"));
    assert!(result.contains("$result = 'yes';"));
    assert!(result.contains("break;"));
    absent(
        "<?php $result = mat<|>ch ('01') { '1' => 'yes', default => 'no' };",
        (8, 0),
    );
}

#[test]
fn comments_default_position_and_collision_free_temporaries_are_preserved() {
    let result = convert(
        "<?php function run($x) { $__rustphp_match_subject = 7; $__rustphp_match_result = 8; return mat<|>ch ($x) { /*keep*/ default => fallback(), caseValue() => selected() }; }",
    );
    assert_eq!(result.matches("/*keep*/").count(), 1);
    assert!(result.contains("$__rustphp_match_subject_ = $x"));
    assert!(result.contains("return $__rustphp_match_result_;"));
    assert_eq!(result.matches("caseValue()").count(), 1);
    assert_eq!(result.matches("fallback()").count(), 1);
}

#[test]
fn exception_arms_retain_source_name_binding_and_no_new_function_identity() {
    let result = convert(
        "<?php namespace App; class Problem extends \\Exception {} function run($x) { return mat<|>ch ($x) { 1 => throw new Problem('original'), default => new class {} }; }",
    );
    assert!(result.contains("throw new Problem('original')"));
    assert_eq!(result.matches("new class").count(), 1);
    assert_eq!(result.matches("function run").count(), 1);
    assert!(!result.contains("static function"));
}

#[test]
fn unsafe_expression_lvalues_scope_and_reference_contexts_are_explicitly_excluded() {
    for source in [
        "<?php function run($x) { consume(mat<|>ch ($x) { default => 1 }); }",
        "<?php function run($x) { $a[key()] = mat<|>ch ($x) { default => 1 }; }",
        "<?php function run($x) { receiver()->value = mat<|>ch ($x) { default => 1 }; }",
        "<?php function run($x) { $a += mat<|>ch ($x) { default => 1 }; }",
        "<?php function &run($x) { return mat<|>ch ($x) { default => $x }; }",
        "<?php function run($x) { return mat<|>ch ($x) { default => get_defined_vars() }; }",
        "<?php $result = mat<|>ch (subject()) { default => 1 };",
        "<?php function run($x) { return mat<|>ch ($x) { default => yield 1 }; }",
        "<?php function run() { return mat<|>ch ($undefined) { default => 1 }; }",
    ] {
        absent(source, (8, 0));
    }
    absent(
        "<?php function run($x) { return mat<|>ch ($x) { default => 1 }; }",
        (7, 4),
    );
}

#[test]
fn cv_subject_rebinding_and_reference_aliases_do_not_acquire_a_new_value_snapshot() {
    for source in [
        "<?php function run($x) { return mat<|>ch ($x) { ($x = 2) => 1, default => 0 }; }",
        "<?php function run($x) { return mat<|>ch ($x) { default => ($x = new stdClass) }; }",
        "<?php function run(&$x) { return mat<|>ch ($x) { default => 1 }; }",
        "<?php function run($x) { $alias =& $x; return mat<|>ch ($x) { default => 1 }; }",
    ] {
        absent(source, (8, 0));
    }
    // Reading the source variable as the returned value does not rebind it.
    let result = convert("<?php function run($x) { return mat<|>ch ($x) { default => $x }; }");
    assert!(result.contains("$__rustphp_match_result = $x"));
}

#[test]
fn optional_php_acceptance_preserves_trace_lifetimes_values_and_native_error_identity() {
    let Some(php) = std::env::var_os("RUSTPHP_PHP_REFACTOR_ACCEPTANCE") else {
        return;
    };
    let cases = [
        r#"<?php
$GLOBALS['trace'] = [];
class Probe { public function __construct() { $GLOBALS['trace'][] = 'create'; } public function __destruct() { $GLOBALS['trace'][] = 'destroy'; } }
function value() { $GLOBALS['trace'][] = 'value'; return 7; }
function target() { try { return match (new Probe) { default => value() }; } finally { $GLOBALS['trace'][] = 'outer finally'; } }
$result = target(); echo json_encode([$result, $GLOBALS['trace']]);
"#,
        r#"<?php
function record($value) { $GLOBALS['trace'][] = $value; return $value; }
function target($value) { return match ($value) { record('01') => 'leading', record(1), record(true) => 'other', default => 'default' }; }
$all = []; foreach (['01', '1', 1, true, false, null, []] as $input) { $GLOBALS['trace'] = []; $all[] = [target($input), $GLOBALS['trace']]; } echo json_encode($all);
"#,
        r#"<?php namespace LocalName;
class UnhandledMatchError extends \Exception {}
function target($value) { return match ($value) { 1 => 'one' }; }
$all = []; foreach (['1', false, null, []] as $input) { try { target($input); } catch (\Throwable $error) { $all[] = [get_class($error), $error->getMessage()]; } } echo json_encode($all);
"#,
        r#"<?php
$GLOBALS['trace'] = [];
class Probe { public function __construct() { $GLOBALS['trace'][] = 'create'; } public function __destruct() { $GLOBALS['trace'][] = 'destroy'; } }
function target() { match (new Probe) { default => new Probe }; $GLOBALS['trace'][] = 'after'; }
target(); echo json_encode($GLOBALS['trace']);
"#,
    ];
    let directory = tempfile::tempdir().unwrap();
    for (index, source) in cases.iter().enumerate() {
        let at = source.find("match").unwrap();
        let marked = format!("{}<|>{}", &source[..at], &source[at..]);
        let converted = convert(&marked);
        let mut outputs = Vec::new();
        for (name, code) in [("before", source.to_string()), ("after", converted)] {
            let path = directory.path().join(format!("{index}-{name}.php"));
            std::fs::write(&path, code).unwrap();
            let result = std::process::Command::new(&php)
                .arg("-d")
                .arg("display_errors=stderr")
                .arg(&path)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "fixture {index}/{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(
                result.stderr.is_empty(),
                "fixture {index}/{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            outputs.push(result.stdout);
        }
        assert_eq!(outputs[0], outputs[1], "fixture {index}");
    }
}
