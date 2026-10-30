use crate::php::{query::type_at, types::FloatValue, MemorySource, PhpDb, PhpType as P};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
fn inferred(code: &str, needle: &str) -> P {
    let source = MemorySource::new();
    source.insert("/p/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    type_at(
        &db,
        Path::new("/p/main.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}
fn float(value: f64) -> P {
    P::FloatLiteral(FloatValue::new(value).unwrap())
}
const DECL: &str = r#"
/** @return ($x is 1.0 ? 'yes' : 'no') */ function f(float $x=1){return $x===1.0?'yes':'no';}
/** @return ($x is 1.0 ? 'yes' : 'no') */ function unioned(int|float $x=1){return $x===1.0?'yes':'no';}
/** @return ($x is null ? 'null' : ($x is 1.0 ? 'yes' : 'no')) */ function nullable(?float $x=null){return $x===null?'null':($x===1.0?'yes':'no');}
/** @return ($x is null ? 'null' : ($x is 1.0 ? 'yes' : 'no')) */ function implicit(float $x=null){return $x===null?'null':($x===1.0?'yes':'no');}
/** @return ($x is null ? 'null' : ($x is 1.0 ? 'yes' : 'no')) */ function nullableUnion(float|null $x=null){return $x===null?'null':($x===1.0?'yes':'no');}
class C {
 /** @return ($x is 1.0 ? 'yes' : 'no') */ public function method(float $x=1){return $x===1.0?'yes':'no';}
 /** @return ($x is 1.0 ? 'yes' : 'no') */ public static function statik(float $x=1){return $x===1.0?'yes':'no';}
}
"#;
fn source(body: &str, strict: bool) -> String {
    format!(
        "<?php {} {DECL} {body}",
        if strict {
            "declare(strict_types=1);"
        } else {
            ""
        }
    )
}
#[test]
fn direct_named_defaults_methods_and_native_unions_bind_callee_values() {
    let code=source("$raw=1;$a=f($raw);$a; $b=f(x:1);$b; $c=f();$c; $d=(new C)->method(1);$d; $e=C::statik(x:1);$e; $u=unioned(1);$u; $ud=unioned();$ud; $outside=($raw===1.0);$outside;",true);
    for marker in ["$a;", "$b;", "$c;", "$d;", "$e;"] {
        assert_eq!(
            inferred(&code, marker),
            P::StringLiteral("yes".into()),
            "{marker}"
        );
    }
    for marker in ["$u;", "$ud;"] {
        assert_eq!(inferred(&code, marker), P::StringLiteral("no".into()));
    }
    assert_eq!(inferred(&code, "$outside;"), P::False);
}
#[test]
fn nullable_forms_and_implicit_nullable_defaults_preserve_null() {
    let code=source("$a=nullable();$a; $b=nullable(null);$b; $c=implicit();$c; $d=nullableUnion();$d; $e=nullable(1);$e; $f=implicit(1);$f;",true);
    for marker in ["$a;", "$b;", "$c;", "$d;"] {
        assert_eq!(inferred(&code, marker), P::StringLiteral("null".into()));
    }
    for marker in ["$e;", "$f;"] {
        assert_eq!(inferred(&code, marker), P::StringLiteral("yes".into()));
    }
}
#[test]
fn first_class_functions_methods_closures_and_defaults_keep_native_metadata() {
    let code=source("$f=f(...);$f;$a=$f(1);$a; $b=$f();$b; $method=(new C)->method(...);$c=$method(x:1);$c; $static=C::statik(...);$d=$static();$d; $union=unioned(...);$e=$union(1);$e; $closure=/** @return ($x is 1.0 ? 'yes' : 'no') */ function(float $x=1){return $x===1.0?'yes':'no';};$g=$closure();$g; $pointer=$closure(...);$h=$pointer(1);$h;",true);
    for marker in ["$a;", "$b;", "$c;", "$d;", "$g;", "$h;"] {
        assert_eq!(
            inferred(&code, marker),
            P::StringLiteral("yes".into()),
            "{marker}"
        );
    }
    assert_eq!(inferred(&code, "$e;"), P::StringLiteral("no".into()));
    assert_eq!(
        inferred(&code, "$f;")
            .callable_signature()
            .unwrap()
            .native_params,
        [Some(P::Float)]
    );
}
#[test]
fn untyped_native_declarations_do_not_become_typed_from_phpdoc() {
    let code="<?php /**\n * @param float $x\n * @return ($x is 1.0 ? 'yes' : 'no')\n */ function untyped($x=1){return $x===1.0?'yes':'no';}$a=untyped(1);$a;$f=untyped(...);$b=$f(1);$b;$c=$f();$c;";
    for marker in ["$a;", "$b;", "$c;"] {
        assert_eq!(inferred(code, marker), P::StringLiteral("no".into()));
    }
    let ambiguous="<?php /** @param callable(float $x):($x is 1.0 ? 'yes' : 'no') $f */ function useIt($f){$result=$f(1);$result;}";
    let actual = inferred(ambiguous, "$result;");
    let members = actual.members();
    assert_eq!(members.len(), 2, "{actual:?}");
    assert!(
        members.contains(&&P::StringLiteral("yes".into())),
        "{actual:?}"
    );
    assert!(
        members.contains(&&P::StringLiteral("no".into())),
        "{actual:?}"
    );
}
#[test]
fn variadics_and_template_bindings_receive_converted_elements() {
    let code = r#"<?php declare(strict_types=1);
/** @return ($x[0] is 1.0 ? 'yes' : 'no') */ function many(float ...$x){return $x[0]===1.0?'yes':'no';}
/**
 * @template T
 * @param T $x
 * @return T
 */ function generic(float $x=1){return $x;}
/**
 * @template T
 * @param T ...$x
 * @return T
 */ function genericMany(float ...$x){return $x[0];}
/** @return ($x['first'] is 1.0 ? 'yes' : 'no') */ function namedMany(float ...$x){return $x['first']===1.0?'yes':'no';}
$named=namedMany(first:1);$named;
$a=many(1,2);$a;$pointer=many(...);$b=$pointer(1,2);$b;$c=generic(1);$c;$d=generic();$d;$e=genericMany(1,2);$e;
"#;
    for marker in ["$a;", "$b;", "$named;"] {
        assert_eq!(inferred(code, marker), P::StringLiteral("yes".into()));
    }
    for marker in ["$c;", "$d;"] {
        assert_eq!(inferred(code, marker), float(1.0));
    }
    assert_eq!(inferred(code, "$e;"), P::union([float(1.0), float(2.0)]));
}
#[test]
fn weak_scalar_inputs_follow_native_union_preferences_without_fabricating_invalid_numbers() {
    let code=source("$a=f('1');$a; $b=f(true);$b; $c=unioned('1');$c; $d=unioned('1.0');$d; $bad=f('not numeric');$bad;",false);
    assert_eq!(inferred(&code, "$a;"), P::StringLiteral("yes".into()));
    assert_eq!(inferred(&code, "$b;"), P::StringLiteral("yes".into()));
    assert_eq!(inferred(&code, "$c;"), P::StringLiteral("no".into()));
    assert_eq!(inferred(&code, "$d;"), P::StringLiteral("yes".into()));
    assert_eq!(
        inferred(&code, "$bad;"),
        P::union([
            P::StringLiteral("yes".into()),
            P::StringLiteral("no".into())
        ])
    );
    let strict = source("$bad=f('1');$bad;", true);
    assert_eq!(
        inferred(&strict, "$bad;"),
        P::union([
            P::StringLiteral("yes".into()),
            P::StringLiteral("no".into())
        ])
    );
}
#[test]
fn converted_default_retains_signed_float_and_scalar_union_branches() {
    let code="<?php /**\n * @template T\n * @param T $x\n * @return T\n */ function negative(float $x=-0.0){return $x;}$a=negative();$a; /** @return ($x is 1.0 ? 'float' : 'other') */ function strings(float|string $x){return $x===1.0?'float':'other';}$b=strings('1');$b;";
    assert_eq!(inferred(code, "$a;"), float(-0.0));
    assert_eq!(inferred(code, "$b;"), P::StringLiteral("other".into()));
}

#[test]
fn generic_callback_context_uses_converted_input_before_analyzing_closure() {
    let code = r#"<?php declare(strict_types=1);
/**
 * @template T
 * @param T $value
 * @param callable(T):T $mapper
 * @return T
 */
function apply(float $value,$mapper){return $mapper($value);}
$result=apply(1,fn($value)=>$value);$result;
"#;
    assert_eq!(inferred(code, "$result;"), float(1.0));
}

#[test]
fn known_reference_calls_invalidate_caller_facts_without_affecting_by_value_calls() {
    let code = r#"<?php declare(strict_types=1);
function rebind(float &$value){$value=2.0;}
function byValue(float $value){$value=2.0;}
class RefCalls{public function change(float &$value){$value=2.0;}}
$a=1;rebind(value:$a);$a;$after=($a===1);$after;
$b=1;(new RefCalls)->change(value:$b);$b;
$c=1;$pointer=rebind(...);$pointer($c);$c;
$d=1;byValue($d);$d;$unchanged=($d===1.0);$unchanged;
$items=[1];rebind($items[0]);$items;
"#;
    for marker in ["$a;", "$b;", "$c;"] {
        assert_eq!(inferred(code, marker), P::Mixed, "{marker}");
    }
    let items = inferred(code, "$items;").collection_view().unwrap();
    assert_eq!(
        items.array.as_ref(),
        &P::Shape(vec![("0".into(), P::Mixed, false)])
    );
    assert_eq!((items.min_len, items.max_len), (1, Some(1)));
    assert_eq!(items.list, crate::php::types::ArrayListness::List);
    assert_eq!(
        items.next_index,
        crate::php::types::ArrayNextIndex::Exact(1)
    );
    assert_eq!(inferred(code, "$after;"), P::Bool);
    assert_eq!(inferred(code, "$d;"), P::IntLiteral(1));
    assert_eq!(inferred(code, "$unchanged;"), P::False);
}
