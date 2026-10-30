use crate::php::{
    db::{MemorySource, PhpDb},
    names::NameContext,
    phpdoc,
    query::type_at,
    PhpType,
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
const LIB: &str = r#"<?php
namespace Fixture;
class Base {}
class Leaf extends Base {}
class Other extends Base {}
class Unrelated {}
/**
 * @template T of Base = Leaf
 * @return T
 */
function create() { return unknown(); }
/**
 * @template T of Base
 * @return T
 */
function boundOnly() { return unknown(); }
/**
 * @template T = string
 * @param T $value
 * @return T
 */
function identity($value = null) { return $value; }
/**
 * @template T = string
 * @template U = int
 * @param T $first
 * @param U $second
 * @return array{first:T, second:U}
 */
function named($first=null,$second=null) { return unknown(); }
/**
 * @template T = string
 * @param T ...$values
 * @return T
 */
function variadic(...$values) { return unknown(); }
/**
 * @template T of Base = Leaf
 * @template U of T
 * @template V = array<int,U>
 * @return V
 */
function dependent() { return unknown(); }
/**
 * @template T of Base = Unrelated
 * @return T
 */
function invalidDefault() { return unknown(); }
/**
 * @template T = U
 * @template U = Leaf
 * @return T
 */
function forwardDefault() { return unknown(); }
/**
 * @template T = U
 * @template U = T
 * @return T
 */
function cyclicDefault() { return unknown(); }
/**
 * @template T of Missing = Leaf
 * @return T
 */
function unknownBound() { return unknown(); }
/**
 * @template T of Base = Leaf
 * @param T $value
 * @return T
 */
function constrainedIdentity($value=null) { return $value; }
/**
 * @template T = Leaf
 * @param array<int,T> $values
 * @return T
 */
function element($values) { return unknown(); }
/**
 * @template T of callable = \Closure
 * @param T $callback
 * @return T
 */
function callback($callback=null) { return $callback; }
/**
 * @template T of Base = Leaf
 * @param T $value
 */
function bodyBound($value) { $value; }
/**
 * @template T = Leaf
 * @param T $value
 */
function bodyDefault($value) { $value; }
/** @template T */
class Container {
    /**
     * @template U of T = T
     * @return U
     */
    public function create() { return unknown(); }
}
/** @extends Container<Leaf> */
class Child extends Container {}
/** @template T */
trait Factory {
    /**
     * @template U of T = T
     * @return U
     */
    public function create() { return unknown(); }
}
class TraitChild {
    /** @use Factory<Other> */
    use Factory { create as produce; }
}
/** @template T = int */
class Shadow {
    /**
     * @template T = Leaf
     * @param T $value
     * @return T
     */
    public function create($value=null) { return $value; }
}
class Invokable {
    /**
     * @template T = Leaf
     * @return T
     */
    public function __invoke() { return unknown(); }
}
"#;
fn database(code: &str) -> PhpDb {
    let files = MemorySource::new();
    files.insert("/p/lib.php", LIB);
    files.insert("/p/main.php", code);
    PhpDb::new(Arc::new(files))
}
fn inferred(db: &PhpDb, code: &str, needle: &str) -> PhpType {
    type_at(
        db,
        Path::new("/p/main.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
    .base_type()
}
#[test]
fn function_defaults_bounds_and_actual_arguments_are_distinct() {
    let code="<?php namespace Fixture; $default=create(); $default; $bound=boundOnly(); $bound; $actual=identity(42); $actual; $omitted=identity(); $omitted; $unknown=identity($missing); $unknown; $violation=constrainedIdentity(new Unrelated()); $violation;";
    let db = database(code);
    for (needle, expected) in [
        ("$default;", PhpType::named("Fixture\\Leaf")),
        ("$bound;", PhpType::named("Fixture\\Base")),
        ("$actual;", PhpType::Int),
        ("$omitted;", PhpType::String),
        ("$unknown;", PhpType::Mixed),
        ("$violation;", PhpType::named("Fixture\\Unrelated")),
    ] {
        assert_eq!(inferred(&db, code, needle), expected, "{needle}");
    }
}
#[test]
fn named_variadic_shape_and_callback_bindings_override_defaults() {
    let code="<?php namespace Fixture; $named=named(second:new Leaf()); $named; $variadic=variadic(42); $variadic; $none=variadic(); $none; $spread=variadic(...$missing); $spread; $shape=element([new Other()]); $shape; $closure=callback(function(){}); $closure; $callbackDefault=callback(); $callbackDefault;";
    let db = database(code);
    assert_eq!(
        inferred(&db, code, "$named;"),
        PhpType::Shape(vec![
            ("first".into(), PhpType::String, false),
            ("second".into(), PhpType::named("Fixture\\Leaf"), false)
        ])
    );
    assert_eq!(inferred(&db, code, "$variadic;"), PhpType::Int);
    assert_eq!(inferred(&db, code, "$none;"), PhpType::String);
    assert_eq!(inferred(&db, code, "$spread;"), PhpType::Mixed);
    assert_eq!(
        inferred(&db, code, "$shape;"),
        PhpType::named("Fixture\\Other")
    );
    assert!(inferred(&db, code, "$closure;")
        .callable_signature()
        .is_some_and(|signature| signature.is_closure));
    assert_eq!(
        inferred(&db, code, "$callbackDefault;"),
        PhpType::named("Closure")
    );
}
#[test]
fn dependent_fallbacks_refuse_invalid_forward_cyclic_and_unknown_bounds() {
    let code="<?php namespace Fixture; $dependent=dependent(); $dependent; $invalid=invalidDefault(); $invalid; $forward=forwardDefault(); $forward; $cycle=cyclicDefault(); $cycle; $unknown=unknownBound(); $unknown;";
    let db = database(code);
    assert_eq!(
        inferred(&db, code, "$dependent;"),
        PhpType::array(PhpType::Int, PhpType::named("Fixture\\Leaf"))
    );
    for needle in ["$invalid;", "$forward;", "$cycle;", "$unknown;"] {
        assert_eq!(inferred(&db, code, needle), PhpType::Mixed, "{needle}");
    }
}
#[test]
fn inherited_trait_alias_invokable_and_shadowed_templates_keep_bindings() {
    let code="<?php namespace Fixture; $child=new Child(); $inherited=$child->create(); $inherited; $trait=new TraitChild(); $alias=$trait->produce(); $alias; $shadow=new Shadow(); $local=$shadow->create(); $local; $actual=$shadow->create('text'); $actual; $call=new Invokable(); $invoked=$call(); $invoked;";
    let db = database(code);
    for (needle, class) in [
        ("$inherited;", "Fixture\\Leaf"),
        ("$alias;", "Fixture\\Other"),
        ("$local;", "Fixture\\Leaf"),
        ("$invoked;", "Fixture\\Leaf"),
    ] {
        assert_eq!(
            inferred(&db, code, needle),
            PhpType::named(class),
            "{needle}"
        );
    }
    assert_eq!(inferred(&db, code, "$actual;"), PhpType::String);
}
#[test]
fn bodies_use_upper_bounds_and_never_assume_defaults() {
    let db = database("<?php");
    for (name, expected) in [
        ("bodyBound", PhpType::named("Fixture\\Base")),
        ("bodyDefault", PhpType::Mixed),
    ] {
        let start = LIB.find(&format!("function {name}")).unwrap();
        let offset = start + LIB[start..].find("$value;").unwrap();
        assert_eq!(
            type_at(&db, Path::new("/p/lib.php"), TextSize::new(offset as u32)).unwrap(),
            expected,
            "{name}"
        );
    }
}
#[test]
fn metadata_retains_bound_default_and_prefixed_declaration_order() {
    let names = NameContext {
        templates: vec!["T".into(), "U".into()],
        ..Default::default()
    };
    let doc=phpdoc::parse("/**\n * @template T of object = \\Fixture\\Leaf\n * @template U = T\n * @phpstan-template T of \\Fixture\\Base = \\Fixture\\Other\n */",&names);
    assert_eq!(
        doc.template_declarations
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["T", "U"]
    );
    assert_eq!(
        doc.template_declarations[0].bound,
        Some(PhpType::named("Fixture\\Base"))
    );
    assert_eq!(
        doc.template_declarations[0].default,
        Some(PhpType::named("Fixture\\Other"))
    );
    assert_eq!(
        doc.templates[0].1,
        Some(PhpType::named("Fixture\\Other")),
        "legacy effective fallback remains available"
    );
}
#[test]
fn overlay_updates_invalidate_default_metadata() {
    let code = "<?php namespace Fixture; $result=create(); $result;";
    let db = database(code);
    assert_eq!(
        inferred(&db, code, "$result;"),
        PhpType::named("Fixture\\Leaf")
    );
    db.set_overlay(
        "/p/lib.php",
        &LIB.replacen("T of Base = Leaf", "T of Base = Other", 1),
    );
    assert_eq!(
        inferred(&db, code, "$result;"),
        PhpType::named("Fixture\\Other")
    );
}

#[test]
fn trait_use_bindings_require_physical_traits_and_preserve_class_level_bindings() {
    let source = MemorySource::new();
    source.insert(
        "/p/traits.php",
        r#"<?php namespace Fixture;
class Value {} class Existing {}
/** @template T */ trait Factory {/** @return T */ function create(){}}
/** @template U */ trait Phantom {}
class Local {/**
 * @use Factory<Value>
 * @use Phantom<Value>
 */ use Factory {create as alias;}}
/** @use Factory<Existing> */
class Declared {/** @use Factory<Value> */ use Factory;}
"#,
    );
    let db = PhpDb::new(Arc::new(source));
    let local = db.declared_class("Fixture\\Local").unwrap();
    assert_eq!(local.traits, ["Fixture\\Factory"]);
    assert_eq!(
        local.supertype_args,
        [(
            "Fixture\\Factory".into(),
            vec![PhpType::named("Fixture\\Value")]
        )]
    );
    let declared = db.declared_class("Fixture\\Declared").unwrap();
    assert_eq!(
        declared.supertype_args,
        [(
            "Fixture\\Factory".into(),
            vec![PhpType::named("Fixture\\Existing")]
        )]
    );
}
