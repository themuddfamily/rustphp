use crate::php::{
    completion,
    names::NameContext,
    query::type_at,
    signature::signature_help,
    types::{self, DependentContext},
    MemorySource, PhpDb, PhpType,
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
const LIB: &str = r#"<?php
namespace Fixture;
class Catalog {
    public const MAP = ['id'=>1,'name'=>'first'];
    private const PRIVATE_MAP = ['secret'=>'hidden'];
    public const CODE_OK = 200;
    public const CODE_FAIL = 500;
    public const CYCLE_A = self::CYCLE_B;
    public const CYCLE_B = self::CYCLE_A;
    /** @return key-of<self::PRIVATE_MAP> */
    public function own() { return array_key_first(self::PRIVATE_MAP); }
    /** @return key-of<static::MAP> */
    public function late() { return array_key_first(static::MAP); }
    /**
     * @template T
     * @param T $value
     * @return (T is null ? never : T)
     */
    public function present($value) { if ($value===null) throw new \Exception(); return $value; }
}
class Child extends Catalog { private const PRIVATE_MAP = ['child'=>'different']; }
final class FinalCatalog extends Catalog { public const MAP = ['final'=>3]; }
enum State:string { case Open='open'; case Closed='closed'; }
/** @return key-of<Catalog::MAP> */
function mapKeys() { return array_key_first(Catalog::MAP); }
/** @return value-of<Catalog::MAP> */
function mapValues() { return current(Catalog::MAP); }
/** @return value-of<State> */
function states() { return $_GET['state']; }
/** @return Catalog::CODE_* */
function codes() { return Catalog::CODE_OK; }
/** @return value-of<Catalog::CYCLE_A> */
function cycle() { return $_GET['unknown']; }
/** @return key-of<Catalog::PRIVATE_MAP> */
function forbidden() { return $_GET['unknown']; }
/**
 * @template T of array
 * @param T $values
 * @return key-of<T>
 */
function keys($values) { return array_key_first($values); }
/**
 * @template T of array
 * @template K of key-of<T>
 * @param T $values
 * @param K $key
 * @return T[K]
 */
function read($values,$key) { return $values[$key]; }
/** @return ($flag is true ? int : string) */
function choose(bool $flag=false) { return $flag ? 1 : 'no'; }
/** @return ($mode is 'a  b' ? int : string) */
function spaced(string $mode='a  b') { return $mode==='a  b' ? 1 : 'no'; }
/**
 * @template T
 * @param T $value
 * @return (T is null ? never : T)
 */
function present($value) { if ($value===null) throw new \Exception(); return $value; }
/**
 * @template T
 * @param T $value
 * @return (T is int ? array<T> : string)
 */
function wrap($value) { return is_int($value) ? [$value] : 'no'; }
/**
 * @template T
 * @param T $value
 * @return (T is non-empty-array ? int : string)
 */
function cardinality($value) { return $value ? 1 : 'no'; }
/**
 * @template T
 * @param T $value
 * @return (T is numeric-string ? int : string)
 */
function opaque($value) { return $value ? 1 : 'no'; }
/** @template T */
class Generic {}
"#;
fn database(code: &str) -> PhpDb {
    let source = MemorySource::new();
    source.insert("/p/lib.php", LIB);
    source.insert("/p/main.php", code);
    PhpDb::new(Arc::new(source))
}
fn inferred(db: &PhpDb, code: &str, needle: &str) -> PhpType {
    type_at(
        db,
        Path::new("/p/main.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}
fn parse(text: &str, names: &NameContext) -> PhpType {
    types::parse_doc_type_str(text, names).unwrap()
}
#[test]
fn model_retains_operands_before_actual_instantiation() {
    let names = NameContext {
        templates: vec!["T".into(), "K".into()],
        ..Default::default()
    };
    for text in [
        "key-of<T>",
        "value-of<T>",
        "T[K]",
        "(T is int ? array<T> : string)",
        "($flag is not true ? string : int)",
    ] {
        let ty = parse(text, &names);
        assert!(matches!(ty, PhpType::Dependent(_)), "{text}: {ty}");
        assert_eq!(parse(&ty.to_string(), &names), ty);
    }
    let db = database("<?php");
    let function = db.function("Fixture\\read").unwrap();
    assert!(matches!(function.return_type, PhpType::Dependent(_)));
    assert_eq!(function.return_type.to_string(), "(T)[K]");
    let raw = parse("key-of<T>", &names);
    assert_eq!(
        db.evaluate_dependent_type(
            &raw,
            &DependentContext {
                preserve_unbound: true,
                ..Default::default()
            }
        ),
        raw
    );
}
#[test]
fn direct_shapes_optional_offsets_open_tails_and_invalid_offsets_are_bounded() {
    let db = database("<?php");
    let names = NameContext::default();
    let evaluate =
        |text: &str| db.evaluate_dependent_type(&parse(text, &names), &DependentContext::default());
    assert_eq!(
        evaluate("key-of<array{id:int, 2:string}>"),
        PhpType::union([PhpType::string_literal("id".into()), PhpType::IntLiteral(2)])
    );
    assert_eq!(
        evaluate("value-of<array{id:int,name:string}>"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
    assert_eq!(
        evaluate("array{id:int,name?:string}['name']"),
        PhpType::nullable(PhpType::String)
    );
    assert_eq!(evaluate("array{id:int}['missing']"), PhpType::Mixed);
    assert_eq!(
        evaluate("key-of<array{id:int,...}>"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
    assert_eq!(evaluate("key-of<array{}>"), PhpType::Never);
    assert_eq!(
        evaluate("key-of<array{id:int,...<string,bool>}>"),
        PhpType::String
    );
    assert_eq!(evaluate("value-of<array{id:int,...}>"), PhpType::Mixed);
    assert!(types::parse_doc_type_str("T[", &names).is_none());
    assert!(types::parse_doc_type_str("($flag is int ? int)", &names).is_none());
    let oversized = format!("T{}", "['x']".repeat(65));
    assert!(types::parse_doc_type_str(&oversized, &names).is_none());
}
#[test]
fn indexed_constants_enum_values_privacy_cycles_and_overlay_changes_are_live() {
    let code="<?php namespace Fixture; $keys=mapKeys(); $keys; $values=mapValues(); $values; $state=states(); $state; $codes=codes(); $codes; $cycle=cycle(); $cycle; $forbidden=forbidden(); $forbidden; $child=new Child(); $own=$child->own(); $own; $final=new FinalCatalog(); $late=$final->late(); $late;";
    let db = database(code);
    assert_eq!(
        inferred(&db, code, "$keys;"),
        PhpType::union([
            PhpType::string_literal("id".into()),
            PhpType::string_literal("name".into())
        ])
    );
    assert_eq!(
        inferred(&db, code, "$values;"),
        PhpType::union([
            PhpType::IntLiteral(1),
            PhpType::string_literal("first".into())
        ])
    );
    assert_eq!(
        inferred(&db, code, "$state;"),
        PhpType::union([
            PhpType::string_literal("open".into()),
            PhpType::string_literal("closed".into())
        ])
    );
    assert_eq!(
        inferred(&db, code, "$codes;"),
        PhpType::union([PhpType::IntLiteral(200), PhpType::IntLiteral(500)])
    );
    assert_eq!(inferred(&db, code, "$cycle;"), PhpType::Mixed);
    assert_eq!(inferred(&db, code, "$forbidden;"), PhpType::Mixed);
    assert_eq!(
        inferred(&db, code, "$own;"),
        PhpType::string_literal("secret".into())
    );
    assert_eq!(
        inferred(&db, code, "$late;"),
        PhpType::string_literal("final".into())
    );
    db.set_overlay("/p/lib.php", &LIB.replacen("'id'=>1", "'code'=>9", 1));
    assert_eq!(
        inferred(&db, code, "$keys;"),
        PhpType::union([
            PhpType::string_literal("code".into()),
            PhpType::string_literal("name".into())
        ])
    );
}
#[test]
fn actual_generic_arguments_bind_offsets_and_correlated_conditional_branches() {
    let code="<?php namespace Fixture; $keys=keys(Catalog::MAP); $keys; $value=read(['id'=>42,'name'=>'text'],'id'); $value; $union=$condition ? null : 7; $present=present($union); $present; $wrapped=wrap($condition ? 7 : false); $wrapped; $child=new Child(); $method=$child->present($union); $method;";
    let db = database(code);
    assert_eq!(inferred(&db, code, "$value;"), PhpType::IntLiteral(42));
    assert_eq!(inferred(&db, code, "$present;"), PhpType::IntLiteral(7));
    assert_eq!(inferred(&db, code, "$method;"), PhpType::IntLiteral(7));
    assert_eq!(
        inferred(&db, code, "$wrapped;"),
        PhpType::union([
            PhpType::array(PhpType::Mixed, PhpType::IntLiteral(7)),
            PhpType::String
        ])
    );
    assert_eq!(
        inferred(&db, code, "$keys;"),
        PhpType::union([
            PhpType::string_literal("id".into()),
            PhpType::string_literal("name".into())
        ])
    );
}
#[test]
fn parameter_conditionals_cover_named_defaults_unknowns_and_first_class_calls() {
    let code="<?php namespace Fixture; $yes=choose(true); $yes; $no=choose(); $no; $named=choose(flag:false); $named; $unknown=choose($missing); $unknown; $spaces=spaced(); $spaces; $pointer=choose(...); $default=$pointer(); $default; $provided=$pointer(flag:true); $provided;";
    let db = database(code);
    for (needle, expected) in [
        ("$yes;", PhpType::Int),
        ("$no;", PhpType::String),
        ("$named;", PhpType::String),
        ("$unknown;", PhpType::union([PhpType::Int, PhpType::String])),
        ("$spaces;", PhpType::Int),
        ("$default;", PhpType::String),
        ("$provided;", PhpType::Int),
    ] {
        assert_eq!(inferred(&db, code, needle), expected, "{needle}");
    }
    let help = signature_help(
        &db,
        Path::new("/p/main.php"),
        TextSize::new((code.find("choose(true)").unwrap() + "choose(".len()) as u32),
    )
    .unwrap();
    assert!(help.label.ends_with(": int"), "{}", help.label);
}
#[test]
fn unsupported_conditions_and_ambiguous_subtypes_keep_both_branches() {
    let db = database("<?php");
    let names = NameContext {
        namespace: "Fixture".into(),
        ..Default::default()
    };
    let evaluate =
        |text: &str| db.evaluate_dependent_type(&parse(text, &names), &DependentContext::default());
    assert_eq!(
        evaluate("(bool is true ? int : string)"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
    assert_eq!(evaluate("(int is float ? int : string)"), PhpType::String);
    assert_eq!(
        evaluate("(Catalog is Child ? int : string)"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
    assert_eq!(
        evaluate("(array<int,string> is array<int,int> ? int : string)"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
    assert_eq!(
        evaluate("(Generic<int> is Generic<string> ? int : string)"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
    // Cardinality is supported; opaque string refinements must still retain
    // both branches rather than borrowing the widened target's relation.
    let code = "<?php namespace Fixture; $empty=cardinality([]); $empty; $full=cardinality([1]); $full; $opaque=opaque([]); $opaque;";
    let db = database(code);
    assert_eq!(inferred(&db, code, "$empty;"), PhpType::String);
    assert_eq!(inferred(&db, code, "$full;"), PhpType::Int);
    assert_eq!(
        inferred(&db, code, "$opaque;"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
}
#[test]
fn expression_reads_and_compatibility_evaluate_retained_variable_annotations() {
    let code="<?php namespace Fixture; /** @var key-of<Catalog::MAP> $key */ $key; $copied=$key; $copied;";
    let db = database(code);
    assert_eq!(
        inferred(&db, code, "$copied;"),
        PhpType::union([
            PhpType::string_literal("id".into()),
            PhpType::string_literal("name".into())
        ])
    );
    let names = NameContext {
        namespace: "Fixture".into(),
        ..Default::default()
    };
    let expected = parse("key-of<Catalog::MAP>", &names);
    assert!(completion::assignable(
        &db,
        &PhpType::string_literal("id".into()),
        &expected
    ));
    assert!(!completion::assignable(
        &db,
        &PhpType::string_literal("missing".into()),
        &expected
    ));
}

#[test]
fn constant_integer_arithmetic_reuses_bounded_scalar_folding() {
    for (expression, expected) in [
        ("1+1", PhpType::IntLiteral(2)),
        ("(7-3)*2", PhpType::IntLiteral(8)),
        ("-3+2", PhpType::IntLiteral(-1)),
        ("9223372036854775807+1", PhpType::Float),
        ("UNKNOWN_INPUT+1", PhpType::Mixed),
    ] {
        let code =
            format!("<?php namespace Fixture; class Arithmetic{{const VALUE={expression};}}");
        let db = database(&code);
        let class = db.class("Fixture\\Arithmetic").unwrap();
        let constant = class.constants.iter().find(|c| c.name == "VALUE").unwrap();
        assert_eq!(
            db.evaluate_constant_value(&constant.location, Some(&class.fqn)),
            expected,
            "{expression}"
        );
    }
}
