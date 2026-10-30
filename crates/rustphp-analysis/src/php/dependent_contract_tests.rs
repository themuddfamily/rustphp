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
