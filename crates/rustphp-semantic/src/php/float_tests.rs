use crate::php::{
    names::NameContext,
    query::type_at,
    types::{self, FloatValue},
    MemorySource, PhpDb, PhpType as P,
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};

fn doc(text: &str) -> P {
    types::parse_doc_type_str(text, &NameContext::default()).unwrap()
}
fn inferred(code: &str, needle: &str) -> P {
    let source = MemorySource::new();
    source.insert("/p/floats.php", code);
    let db = PhpDb::new(Arc::new(source));
    type_at(
        &db,
        Path::new("/p/floats.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}
fn literal(value: f64) -> P {
    P::FloatLiteral(FloatValue::new(value).unwrap())
}

#[test]
fn phpdoc_float_syntax_keeps_values_and_roundtrips_scientific_forms() {
    for (text, value) in [
        ("1.5", 1.5),
        ("-.5", -0.5),
        ("1e+2", 100.0),
        ("2.5e-2", 0.025),
        ("1_000.5", 1000.5),
    ] {
        let ty = doc(text);
        assert_eq!(ty, literal(value), "{text}");
        assert_eq!(doc(&ty.to_string()), ty);
        assert_eq!(ty.base_type(), P::Float);
    }
    assert_eq!(P::union([doc("1.5"), P::Float]), P::Float);
    assert!(types::scalar_compatible(&doc("1.5"), &doc("2.5")) == Some(false));
    assert!(types::scalar_disjoint(&P::Float, &doc("1.5")) == Some(false));
}
#[test]
fn actual_literal_arithmetic_and_strict_comparison_reach_native_inference() {
    let code="<?php $result=.5*2.0+3; $observed=$result; $same=(1.5===1.5); $comparison=$same; $different=(1===1.0); $strict=$different;";
    assert_eq!(inferred(code, "$result;"), literal(4.0));
    assert_eq!(inferred(code, "$same;"), P::True);
    assert_eq!(inferred(code, "$different;"), P::False);
}

#[test]
fn unary_compound_and_increment_writes_update_values_with_correct_expression_results() {
    let code="<?php $value=-1.5; $negative=$value; $value+=4.0; $before=$value++; $observed=$before; $after=++$value; $prefix=$after; $value-=1.5; $final=$value;";
    assert_eq!(inferred(code, "$value;"), literal(-1.5));
    assert_eq!(inferred(code, "$before;"), literal(2.5));
    assert_eq!(inferred(code, "$after;"), literal(4.5));
    // The last occurrence is selected separately from the initial observation.
    let at = code.rfind("$value;").unwrap();
    let source = MemorySource::new();
    source.insert("/p/floats.php", code);
    let db = PhpDb::new(Arc::new(source));
    assert_eq!(
        type_at(&db, Path::new("/p/floats.php"), TextSize::new(at as u32)).unwrap(),
        literal(3.0)
    );
}
#[test]
fn signed_zero_facts_survive_arithmetic_but_compare_as_php_values() {
    let code = "<?php $zero=-0.0*2.0; $a=$zero; $equal=(-0.0===0.0); $b=$equal;";
    let P::FloatLiteral(zero) = inferred(code, "$zero;") else {
        panic!("zero must remain known")
    };
    assert!(zero.value().is_sign_negative());
    assert_eq!(inferred(code, "$equal;"), P::True);
    let zeros = P::Float.falsey();
    assert_eq!(zeros.members().len(), 2);
    assert!(zeros.refined_truthy() == P::Never);
    // A declaration permits either zero sign; it must not make arithmetic
    // facts about an unknown caller's sign bit.
    assert_eq!(doc("0.0"), zeros);
    assert_eq!(doc("-0.0"), zeros);
}
#[test]
fn strict_float_guards_narrow_broad_values_without_guessing_loose_coercions() {
    let code="<?php function read(float $value) { if($value===1.5) { $yes=$value; } else { $no=$value; } }";
    let yes = code.find("$yes=$value").unwrap() + 5;
    let source = MemorySource::new();
    source.insert("/p/floats.php", code);
    let db = PhpDb::new(Arc::new(source));
    assert_eq!(
        type_at(&db, Path::new("/p/floats.php"), TextSize::new(yes as u32)).unwrap(),
        literal(1.5)
    );
}
#[test]
fn conditional_returns_first_class_defaults_and_constant_arithmetic_keep_float_values() {
    let code="<?php class F { const A=1.5; const B=self::A+2.0; } /** @return F::B */ function value() {} /** @return ($x is 1.5 ? 'yes' : 'no') */ function choose($x=1.5) {} $constant=value(); $a=$constant; $callback=choose(...); $default=$callback(); $b=$default; $other=choose(2.5); $c=$other;";
    assert_eq!(inferred(code, "$constant;"), literal(3.5));
    assert_eq!(inferred(code, "$default;"), P::StringLiteral("yes".into()));
    assert_eq!(inferred(code, "$other;"), P::StringLiteral("no".into()));
}
#[test]
fn array_key_coercion_keeps_integer_keys_and_list_facts() {
    let code = "<?php $items=[-0.0=>'zero',1.9=>'one']; $read=$items;";
    let ty = inferred(code, "$items;");
    let facts = ty.collection_view().unwrap();
    assert_eq!(facts.list, types::ArrayListness::List);
    assert_eq!(ty.element(Some("1")), P::StringLiteral("one".into()));
}
