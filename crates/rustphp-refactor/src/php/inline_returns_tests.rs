//! Source fixtures only: no PHP engine is invoked by these refactoring tests.
use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::PathBuf, sync::Arc};

fn inline(
    source: &str,
    needle: &str,
    this_call_only: bool,
) -> Result<(String, PhpRefactoring), String> {
    let path = PathBuf::from("/inline.php");
    let memory = Arc::new(MemorySource::new());
    memory.insert(&path, source);
    let db = PhpDb::new(memory);
    let files = vec![path.clone()];
    let workspace = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let position = source.rfind(needle).ok_or("Missing fixture caret")? + 1;
    let result = inline_method(&workspace, &path, (position as u32).into(), this_call_only)?;
    let output = super::super::apply_edits(source, &result.edits_for(&path));
    let errors = parse(&output).errors().to_vec();
    assert!(errors.is_empty(), "{errors:?}\n{output}");
    Ok((output, result))
}

#[test]
fn branches_stage_named_arguments_once_in_source_order_and_preserve_typed_signature() {
    let source="<?php function choose(int $first, int $second=2): int { $first++; if ($first>3) {return $first+$second;} return $second; } $answer = choose(second: side_b(), first: side_a());";
    let (output, plan) = inline(source, "choose(second:", false).unwrap();
    assert!(!output.contains("function choose"), "{output}");
    assert!(
        output.contains("function(int $first, int $second=2): int"),
        "{output}"
    );
    assert_eq!(output.matches("(side_b())").count(), 1);
    assert_eq!(output.matches("(side_a())").count(), 1);
    assert!(output.find("(side_b())").unwrap() < output.find("(side_a())").unwrap());
    assert!(
        output
            .contains("second: $__rustphp_inline_argument_1, first: $__rustphp_inline_argument_2"),
        "{output}"
    );
    assert!(output.contains("$first++;"));
    assert!(output.matches("break 1;").count() >= 2);
    assert!(output.contains("$answer = $__rustphp_inline_result_"));
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
}

#[test]
fn local_names_and_generated_names_do_not_capture_the_caller_and_selection_keeps_declaration() {
    let source="<?php function choose($value) { $local=1; if ($value) return $local; return 0; } $__rustphp_inline_result_1=9; $local=99; $answer=choose(1); $other=choose(2);";
    let (output, _) = inline(source, "choose(2)", true).unwrap();
    assert!(output.contains("function choose"));
    assert!(output.contains("$answer=choose(1)"));
    assert!(
        output.contains("$__rustphp_inline_result_2 = null"),
        "{output}"
    );
    assert!(output.contains("$local=99;"));
    assert!(output.contains("function($value)"));
    assert!(output.contains("$local=1;"));
}

#[test]
fn loops_use_the_correct_structured_exit_depth_and_finally_side_effects_remain() {
    let source="<?php function choose($values) { foreach($values as $value) { switch($value) {case 1: return $value;default: break;} } return 0; } $answer=choose([1]);";
    let (output, _) = inline(source, "choose([1])", false).unwrap();
    assert!(output.contains("break 3;"), "{output}");
    let source = "<?php function choose($value) { try { if($value)return 1;return 0; } finally { log_done(); } } $answer=choose(1);";
    let (with_finally, _) = inline(source, "choose(1)", false).unwrap();
    assert!(with_finally.contains("log_done();"));
    assert!(with_finally.contains("return 1;return 0;"));
    assert!(with_finally.contains("finally"));
    assert!(!output.contains("function choose"));
}

#[test]
fn overriding_finally_returns_remain_native_scoped_returns() {
    let source="<?php function choose($value): int {try {if($value)return 1;return 2;}finally{return 3;}} $answer=choose(1);";
    let (output, _) = inline(source, "choose(1)", false).unwrap();
    assert!(output.contains("finally{return 3;}"), "{output}");
    assert!(output.contains("return 1;"));
    assert!(output.contains("return 2;"));
    assert!(!output.contains("break 1;"));
    assert!(!output.contains("function choose"));
}

#[test]
fn void_fallthrough_and_bare_return_bodies_are_supported() {
    for source in [
        "<?php function work(int $value=1): void {$value++;echo $value;} work();",
        "<?php function work($value): void {if($value)return;echo 1;} work(1);",
        "<?php function work(): void {return;} work();",
    ] {
        let needle = if source.ends_with("work(1);") {
            "work(1)"
        } else {
            "work()"
        };
        let (output, _) = inline(source, needle, false).unwrap();
        assert!(!output.contains("function work"), "{output}");
        assert!(output.contains("return;"), "{output}");
        assert!(
            !output.contains("return $__rustphp_inline_return_"),
            "{output}"
        );
    }
}

#[test]
fn instance_receiver_and_nullsafe_arguments_are_evaluated_in_their_original_order() {
    let source="<?php class A { private int $base=1; public function choose($value) {if($value)return $this->base;return 0;} } function object_factory(): A {return new A();} $answer=object_factory()->choose(side_effect());";
    let (output, _) = inline(source, "choose(side_effect())", true).unwrap();
    assert!(output.contains("\\Closure::bind("), "{output}");
    assert!(output.contains(", 'A')"));
    assert_eq!(output.matches("(object_factory())").count(), 1);
    assert!(output.find("(object_factory())").unwrap() < output.find("(side_effect())").unwrap());
    assert!(output.contains("$this->base"));
    let nullable="<?php class A {public function choose($x){if($x)return 1;return 2;}} function object_factory(): ?A {return null;} $answer=object_factory()?->choose(side_effect());";
    let (output, _) = inline(nullable, "choose(side_effect())", true).unwrap();
    assert!(
        output.find(" !== null)").unwrap() < output.find("(side_effect())").unwrap(),
        "{output}"
    );
}

#[test]
fn caller_return_and_nested_closure_return_scopes_are_preserved() {
    let source="<?php function choose($value) { $callback=function($x){return $x+1;}; if($value)return $callback($value); return 0;} function caller(){return choose(2);}";
    let (output, _) = inline(source, "choose(2)", false).unwrap();
    assert!(output.contains("function($x){return $x+1;}"), "{output}");
    assert!(output.contains("return $__rustphp_inline_result_"));
    assert!(output.contains("finally"));
}

#[test]
fn unsupported_value_context_keeps_the_declaration_and_supported_calls_are_still_expanded() {
    let source =
        "<?php function choose($x){if($x)return 1;return 2;} $answer=choose(1); echo choose(2)+1;";
    let (output, plan) = inline(source, "choose(1)", false).unwrap();
    assert!(output.contains("function choose"));
    assert!(output.contains("echo choose(2)+1"));
    assert!(!output.contains("$answer=choose(1)"));
    assert!(!plan.warnings.is_empty());
    assert!(inline(source, "choose(2)", true).is_err());
}

#[test]
fn recursion_retains_the_original_and_unsafe_lifetimes_or_lexical_contexts_are_refused() {
    let recursive =
        "<?php function choose($x){if($x)return choose($x-1);return 0;} $answer=choose(2);";
    let (output, plan) = inline(recursive, "choose(2)", false).unwrap();
    assert!(output.contains("function choose"));
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("recursive")));
    for source in ["<?php function choose($x){static $n=0;if($x)return ++$n;return $n;} $answer=choose(2);", "<?php function choose(&$x){if($x)return 1;return 0;} $answer=choose(2);", "<?php function choose($x){if($x)return __FUNCTION__;return '';} $answer=choose(2);", "<?php namespace A {function choose($x){if($x)return 1;return 2;}}namespace B {$answer=\\A\\choose(2);}"] {
        assert!(inline(source,"choose(2)",true).is_err(),"{source}");
    }
}

#[test]
fn return_type_failures_stay_inside_the_original_catch_region() {
    let source="<?php function choose($value): int {try {if($value)return 'invalid';return 1;}catch(\\TypeError $error){return 2;}} $answer=choose(1);";
    let (output, _) = inline(source, "choose(1)", false).unwrap();
    assert!(
        output.contains("if($value)return 'invalid';return 1;"),
        "{output}"
    );
    assert!(output.contains("catch(\\TypeError $error){return 2;}"));
    assert!(!output.contains("break 1;"));
}

#[test]
fn different_file_strict_types_modes_are_an_explicit_refusal() {
    let declaration = PathBuf::from("/decl.php");
    let caller = PathBuf::from("/caller.php");
    let text = "<?php $answer=choose(2);";
    let memory = Arc::new(MemorySource::new());
    memory.insert(&declaration,"<?php declare(strict_types=1); function choose(int $value): int {if($value)return 1;return 2;}");
    memory.insert(&caller, text);
    let db = PhpDb::new(memory);
    let files = vec![declaration, caller.clone()];
    let workspace = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let error = inline_method(
        &workspace,
        &caller,
        (text.find("choose").unwrap() as u32 + 1).into(),
        true,
    )
    .unwrap_err();
    assert!(error.contains("strict_types"), "{error}");
}

#[test]
fn single_return_keeps_parameter_and_return_checks_in_statement_and_value_contexts() {
    for source in [
        "<?php function identity(int $value): int {return $value;} $answer=identity('1');",
        "<?php function identity(int $value): int {return $value;} echo 10+identity('1');",
    ] {
        let (output, _) = inline(source, "identity('1')", false).unwrap();
        assert!(!output.contains("function identity"));
        assert!(output.contains("function(int $value): int"), "{output}");
        assert!(
            output.contains("return $value;") || output.contains("return_1 = ($value)"),
            "{output}"
        );
        assert_eq!(output.matches("'1'").count(), 1, "{output}");
        assert!(!output.contains("$answer='1'"));
    }
}

#[test]
fn repeated_and_unused_parameters_never_duplicate_or_drop_argument_effects() {
    for source in [
        "<?php function twice($value){return $value+$value;} twice(side_effect());",
        "<?php function twice($value){return $value+$value;} echo 1+twice(side_effect());",
        "<?php function ignore($value){return 42;} ignore(side_effect());",
        "<?php function ignore($value){return 42;} echo 1+ignore(side_effect());",
    ] {
        let needle = if source.contains("function twice") {
            "twice(side_effect())"
        } else {
            "ignore(side_effect())"
        };
        let (output, _) = inline(source, needle, false).unwrap();
        assert_eq!(output.matches("side_effect()").count(), 1, "{output}");
        assert!(output.contains("function($value)"), "{output}");
    }
}

#[test]
fn compound_expressions_keep_raw_argument_order_and_caller_variable_scope() {
    let source="<?php function pair($first,$second){return $first+$second;} $counter=0; echo before()+pair(second: $counter++, first: next_value($counter))+after();";
    let (output, _) = inline(source, "pair(second:", false).unwrap();
    assert!(
        output.contains("(second: $counter++, first: next_value($counter))"),
        "{output}"
    );
    assert_eq!(output.matches("$counter++").count(), 1);
    assert_eq!(output.matches("next_value($counter)").count(), 1);
    assert!(output.find("before()").unwrap() < output.find("second: $counter++").unwrap());
    assert!(output.find("first: next_value($counter)").unwrap() < output.find("after()").unwrap());
    assert!(
        !output.contains("use ("),
        "Caller variables must stay outside the generated callable: {output}"
    );
}

#[test]
fn single_return_method_values_keep_receiver_evaluation_private_scope_and_nullsafe_skipping() {
    let source="<?php class A {private int $value=1;public function read($ignored){return $this->value;}} function factory(): ?A {return null;} echo 1+factory()?->read(side_effect());";
    let (output, _) = inline(source, "read(side_effect())", true).unwrap();
    assert_eq!(
        output.matches("factory()").count(),
        2,
        "Declaration and receiver call: {output}"
    );
    assert_eq!(output.matches("side_effect()").count(), 1);
    assert!(output.contains("\\Closure::bind("), "{output}");
    assert!(output.contains("?->__invoke(side_effect())"), "{output}");
    assert!(output.contains(" === null) { return null; }"), "{output}");
    assert!(output.contains("return $this->value;"));
    assert!(output.contains(", 'A')"));
}

#[test]
fn single_return_bodies_share_lexical_visibility_and_late_static_safety_checks() {
    for source in ["<?php function identity($x){return __FUNCTION__;} echo 1+identity(2);", "<?php namespace A {function identity($x){return $x;}} namespace B {echo 1+\\A\\identity(2);}", "<?php class A {private function identity($x){return $x;}} function factory():A{return new A;} echo factory()->identity(2);", "<?php class A {public static function identity($x){return static::class;}} echo A::identity(2);"] {
        assert!(inline(source,"identity(2)",true).is_err(),"{source}");
    }
}

#[test]
fn single_return_static_signature_and_ordinary_outer_nullsafe_chain_are_not_silently_changed() {
    let late="<?php class A {public function identity(): static {return new self();} public function use_it(){return $this->identity();}}";
    assert!(inline(late, "identity()", true).is_err());
    let chain="<?php class A {public function forward():A{return $this;}public function identity($value){return $value;}}function factory():?A{return null;}echo factory()?->forward()->identity(side_effect());";
    assert!(inline(chain, "identity(side_effect())", true).is_err());
}

#[test]
fn single_return_parameter_default_magic_constants_keep_their_declaration_context() {
    let source = "<?php function identity($value=__FUNCTION__){return $value;} echo identity();";
    assert!(inline(source, "identity()", true).is_err());
}
