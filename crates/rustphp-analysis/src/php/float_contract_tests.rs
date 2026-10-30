use crate::php::{inspect_with, registry::ARGUMENT_TYPE, Options};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn errors(code: &str) -> Vec<String> {
    let source = MemorySource::new();
    source.insert("/p/floats.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(&db, Path::new("/p/floats.php"), &Options::default())
        .into_iter()
        .filter(|p| p.diagnostic.code == ARGUMENT_TYPE)
        .map(|p| code[std::ops::Range::<usize>::from(p.diagnostic.range)].into())
        .collect()
}
#[test]
fn literal_float_contracts_check_real_argument_values_and_accept_native_int_widening() {
    let code="<?php /** @param 1.5 $value */ function fraction(float $value){} /** @param 2.0 $value */ function whole(float $value){} fraction(1.5); fraction(2.5); whole(2); whole(3);";
    assert_eq!(errors(code), ["2.5", "3"]);
}
#[test]
fn float_callable_contracts_and_signed_zero_use_php_value_compatibility() {
    let code="<?php /** @param callable():1.5 $factory */ function consume(callable $factory){} /** @param 0.0 $zero */ function zero(float $zero){} consume(fn()=>1.5); consume(fn()=>2.5); zero(-0.0);";
    assert_eq!(errors(code), ["fn()=>2.5"]);
}
