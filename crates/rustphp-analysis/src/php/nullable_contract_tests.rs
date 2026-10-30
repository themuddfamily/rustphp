//! Live source-pipeline regressions; intentionally not executed during feature work.
use crate::php::{
    inspect_with,
    registry::{ARGUMENT_TYPE, PROPERTY_TYPE, RETURN_TYPE},
    Options,
};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn errors(code: &str, inspection: &'static str) -> Vec<String> {
    let source = MemorySource::new();
    source.insert("/p/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(&db, Path::new("/p/main.php"), &Options::default())
        .into_iter()
        .filter(|p| p.diagnostic.code == inspection)
        .map(|p| code[std::ops::Range::<usize>::from(p.diagnostic.range)].to_string())
        .collect()
}
#[test]
fn nullable_and_nonnullable_union_arguments_require_every_member_to_fit() {
    let code = "<?php declare(strict_types=1); function accept(int $v){} function maybe():?int{} function several():int|array{} accept(maybe()); accept(several()); function caller(?int $v,int|array $other){accept($v);accept($other);}";
    assert_eq!(
        errors(code, ARGUMENT_TYPE),
        ["maybe()", "several()", "$v", "$other"]
    );
}
#[test]
fn named_variadic_constructor_and_method_arguments_keep_nullable_members() {
    let code = "<?php declare(strict_types=1); function accept(int $v){} function many(int ...$v){} class C {function __construct(int $v){} function run(int $v){}} function caller(?int $v,C $c){accept(v:$v);many($v,$v);many(extra:$v);new C(v:$v);$c->run(v:$v);}";
    assert_eq!(
        errors(code, ARGUMENT_TYPE),
        ["$v", "$v", "$v", "$v", "$v", "$v"]
    );
}
#[test]
fn proven_literal_unpacks_preserve_positional_named_nested_and_duplicate_key_binding() {
    let code = "<?php declare(strict_types=1); function accept(int $v){} function two(string $label,int $v){} function caller(?int $v){accept(...[$v]);accept(...['v'=>$v]);two(...['ok',...[$v]]);accept(...[0=>1,0=>$v]);accept(...['v'=>1,'v'=>$v]);accept(...['0'=>$v]);accept(...['v'=>$v],...[]);}";
    assert_eq!(
        errors(code, ARGUMENT_TYPE),
        ["$v", "$v", "$v", "$v", "$v", "$v", "$v"]
    );
}
#[test]
fn unknown_packs_mixed_and_unknown_calls_stay_suppressed() {
    let code = "<?php declare(strict_types=1); function accept(int $v){} function caller(mixed $v,array $pack){accept($v);accept(unknown());accept(...$pack);accept(...[$v]);accept(...[unknownKey()=>$v]);}";
    assert!(errors(code, ARGUMENT_TYPE).is_empty());
}
#[test]
fn user_reference_inputs_are_checked_including_proven_reference_parameter_reads() {
    let code = "<?php declare(strict_types=1); function accept(int $v){} function reference(int &$v){} function a(?int $v){reference($v);}function b(?int $v){reference(v:$v);}function c(?int &$alias){accept($alias);}function d(?int $v){reference(...[&$v]);}";
    assert_eq!(errors(code, ARGUMENT_TYPE), ["$v", "$v", "$alias", "$v"]);
}
#[test]
fn nullable_defaults_union_targets_and_flow_narrowing_legitimately_accept_null() {
    let code = "<?php declare(strict_types=1); function nullable(?int $v){} function unionTarget(int|string|null $v){} function legacy(int $v=null){} function accept(int $v){} function maybe():?int{} function caller(?int $v){nullable($v);unionTarget($v);legacy($v);nullable(null);unionTarget(null);legacy(null);if($v!==null){accept($v);}if(is_int($v)){accept($v);}}";
    assert!(errors(code, ARGUMENT_TYPE).is_empty());
}
#[test]
fn weak_scalar_coercion_still_accepts_nonnull_scalar_alternatives_but_never_null() {
    let code = "<?php function accept(int $v){} function text():string{} function maybe():?string{} accept(text());accept(maybe());";
    assert_eq!(errors(code, ARGUMENT_TYPE), ["maybe()"]);
}
#[test]
fn shared_subset_relation_applies_to_return_and_property_contracts() {
    let code = "<?php declare(strict_types=1); function maybe():?int{} function required():int{return maybe();} class C {public int $v;function set(){ $this->v=maybe(); }}";
    assert_eq!(errors(code, RETURN_TYPE), ["maybe()"]);
    assert_eq!(errors(code, PROPERTY_TYPE), ["maybe()"]);
}

#[test]
fn nullable_property_guards_use_current_read_facts_without_erasing_unguarded_null() {
    let code = "<?php declare(strict_types=1);function accept(int $v){}class C{public ?int $v;function run(){accept($this->v);if($this->v!==null){accept($this->v);}}}";
    assert_eq!(errors(code, ARGUMENT_TYPE), ["$this->v"]);
}

#[test]
fn dynamic_later_pack_keeps_proven_leading_argument_diagnostics() {
    let code = "<?php declare(strict_types=1);function accept(int $v,...$rest){}function caller(array $pack){accept('wrong',...$pack);}";
    assert_eq!(errors(code, ARGUMENT_TYPE), ["'wrong'"]);
}
