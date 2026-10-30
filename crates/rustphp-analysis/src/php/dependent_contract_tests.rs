use crate::php::{inspect_with, registry::ARGUMENT_TYPE, Options};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn errors(code: &str) -> Vec<String> {
    let source = MemorySource::new();
    source.insert("/p/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(&db, Path::new("/p/main.php"), &Options::default())
        .into_iter()
        .filter(|p| p.diagnostic.code == ARGUMENT_TYPE)
        .map(|p| code[std::ops::Range::<usize>::from(p.diagnostic.range)].to_string())
        .collect()
}
#[test]
fn known_key_and_value_constraints_reach_live_argument_inspection() {
    let code="<?php class Catalog { public const MAP=['id'=>1,'name'=>2]; } /** @param key-of<Catalog::MAP> $key */ function acceptKey(string $key){} /** @param value-of<Catalog::MAP> $value */ function acceptValue(int $value){} acceptKey('id'); acceptKey('missing'); acceptValue(1); acceptValue(3);";
    assert_eq!(errors(code), ["'missing'", "3"]);
}
#[test]
fn parameter_conditioned_input_contracts_use_actual_sibling_arguments() {
    let code="<?php /** @param ($flag is true ? positive-int : negative-int) $number */ function accept(bool $flag,int $number){} accept(true,2); accept(false,-2); accept(true,0); accept(false,2); accept(flag:true,number:-1);";
    assert_eq!(errors(code), ["0", "2", "-1"]);
}
#[test]
fn private_self_maps_work_inside_declaring_methods_without_leaking_external_private_types() {
    let code="<?php class Catalog { private const MAP=['id'=>1]; /** @param key-of<self::MAP> $key */ public function get(string $key){} } /** @param key-of<Catalog::MAP> $key */ function external(string $key){} $catalog=new Catalog(); $catalog->get('id'); $catalog->get('missing'); external('unproven');";
    assert_eq!(errors(code), ["'missing'"]);
}

#[test]
fn parameter_conditioned_contract_observes_native_float_coercion_without_changing_actual_value() {
    let code="<?php declare(strict_types=1); /** @param ($x is 1.0 ? positive-int : negative-int) $number */ function accept(float $x,int $number){} accept(1,2); accept(1,-2); accept(number:-3,x:1); /** @param ($x is 1.0 ? positive-int : negative-int) $number */ function unioned(int|float $x,int $number){} unioned(1,-2); unioned(1,2);";
    assert_eq!(errors(code), ["-2", "-3", "2"]);
}

#[test]
fn float_argument_refinements_compare_converted_weak_values_but_diagnose_invalid_or_strict_inputs()
{
    let code="<?php /** @param 1.0 $x */ function one(float $x){} one('1'); one(true); one(false); one('not numeric'); one(1.0); one(2.0);";
    assert_eq!(errors(code), ["false", "'not numeric'", "2.0"]);
    let strict="<?php declare(strict_types=1); /** @param 1.0 $x */ function one(float $x){} one(1); one('1'); one(true); one(1.0);";
    assert_eq!(errors(strict), ["'1'", "true"]);
}

#[test]
fn constructor_dependent_argument_contract_uses_native_input_conversion() {
    let code="<?php declare(strict_types=1);class C{/** @param ($x is 1.0 ? positive-int : negative-int) $n */public function __construct(float $x,int $n){}}new C(1,2);new C(n:-2,x:1);";
    assert_eq!(errors(code), ["-2"]);
}

#[test]
fn native_numeric_inputs_reject_non_numeric_strings_without_losing_weak_conversions() {
    let code = "<?php function numeric(float $value){} numeric(''); numeric('+'); numeric('no'); numeric('1_0'); numeric('1'); numeric(' 1.5 '); numeric('+2'); numeric('1e2');";
    assert_eq!(errors(code), ["''", "'+'", "'no'", "'1_0'"]);
}

#[test]
fn native_scalar_inputs_reject_empty_and_nonempty_array_refinements() {
    let code = "<?php function text(string $value){} function numeric(float $value){} text([]); text(['key'=>1]); numeric([]); text('valid');";
    assert_eq!(errors(code), ["[]", "['key'=>1]", "[]"]);
}
