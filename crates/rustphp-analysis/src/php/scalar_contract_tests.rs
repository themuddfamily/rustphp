use crate::php::{inspect_with, registry::ARGUMENT_TYPE, Options};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn errors(code: &str) -> Vec<String> {
    let source = MemorySource::new();
    source.insert("/p/scalars.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(&db, Path::new("/p/scalars.php"), &Options::default())
        .into_iter()
        .filter(|problem| problem.diagnostic.code == ARGUMENT_TYPE)
        .map(|problem| code[std::ops::Range::<usize>::from(problem.diagnostic.range)].to_string())
        .collect()
}
#[test]
fn documented_positive_nonempty_nonfalsy_and_numeric_literal_inputs_are_live_contracts() {
    let code="<?php /** @param positive-int $number */ function positive(int $number){} /** @param non-empty-string $text */ function nonempty(string $text){} /** @param non-falsy-string $text */ function nonfalsy(string $text){} /** @param 2|4 $number */ function even(int $number){} positive(0); positive(-1); positive(2); nonempty(''); nonempty('0'); nonfalsy('0'); nonfalsy('00'); even(2); even(3);";
    assert_eq!(errors(code), ["0", "-1", "''", "'0'", "3"]);
}
#[test]
fn literal_string_contracts_and_incompatible_native_docs_are_handled_separately() {
    let code="<?php /** @param 'ready'|'done' $state */ function state(string $state){} /** @param positive-int $text */ function incompatible(string $text){} state('ready'); state('wrong'); incompatible('normal');";
    assert_eq!(errors(code), ["'wrong'"]);
}
#[test]
fn range_and_string_guards_supply_proven_refinements_without_rejecting_unknowns() {
    let code="<?php /** @param positive-int $number */ function positive(int $number){} /** @param non-empty-string $text */ function nonempty(string $text){} function guarded(int $number,string $text){ positive($number); if ($number>0) positive($number); if ($number<0) positive($number); if ($text!=='') nonempty($text); if ($text==='') nonempty($text); }";
    assert_eq!(errors(code), ["$number", "$text"]);
}
#[test]
fn php_weak_coercion_and_native_override_rules_survive_scalar_contracts() {
    let code="<?php function text(string $text){} function number(int $value){} text(42); number('42'); class Base { /** @param positive-int $value */ public function run(int $value){} } class Child extends Base { public function run(int $value){} }";
    assert!(errors(code).is_empty());
    let source = MemorySource::new();
    source.insert("/p/scalars.php", code);
    let db = PhpDb::new(Arc::new(source));
    assert!(
        inspect_with(&db, Path::new("/p/scalars.php"), &Options::default())
            .iter()
            .all(|problem| problem.diagnostic.code != crate::php::registry::SIGNATURE_MISMATCH)
    );
}

#[test]
fn scalar_refinements_inside_callable_input_contracts_reach_inspection() {
    let code="<?php /** @param callable():positive-int $factory */ function consume(callable $factory){} consume(fn()=>0); consume(fn()=>2);";
    assert_eq!(errors(code), ["fn()=>0"]);
}

#[test]
fn nullable_scalar_contracts_keep_their_non_null_bounds() {
    let code="<?php /** @param positive-int|null $number */ function nullable(?int $number){} nullable(null); nullable(2); nullable(0); nullable(-1);";
    assert_eq!(errors(code), ["0", "-1"]);
}
