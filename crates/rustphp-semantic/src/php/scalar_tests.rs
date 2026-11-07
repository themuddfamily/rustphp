use crate::php::{
    completion,
    db::{MemorySource, PhpDb},
    names::NameContext,
    query::type_at,
    signature,
    types::{self, PhpType},
};
use rustphp_core::TextSize;
use std::{collections::BTreeSet, path::Path, sync::Arc};
fn parse(text: &str) -> PhpType {
    types::parse_doc_type_str(text, &NameContext::default()).unwrap()
}
fn database(code: &str) -> PhpDb {
    let source = MemorySource::new();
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
#[test]
fn parsed_literals_ranges_aliases_and_limits_keep_their_values() {
    assert_eq!(parse("42"), PhpType::IntLiteral(42));
    assert_eq!(parse("-9223372036854775808"), PhpType::IntLiteral(i64::MIN));
    assert_eq!(parse("0x2a"), PhpType::IntLiteral(42));
    assert_eq!(parse("int<min,max>"), PhpType::Int);
    assert_eq!(
        parse("int<-2,4>"),
        PhpType::integer_range(Some(-2), Some(4))
    );
    for (name, min, max) in [
        ("positive-int", Some(1), None),
        ("negative-int", None, Some(-1)),
        ("non-positive-int", None, Some(0)),
        ("non-negative-int", Some(0), None),
    ] {
        assert_eq!(parse(name), PhpType::integer_range(min, max));
    }
    assert_eq!(
        parse("non-zero-int"),
        PhpType::union([parse("negative-int"), parse("positive-int")])
    );
    assert!(types::parse_doc_type_str("int<9,2>", &NameContext::default()).is_none());
    assert_eq!(parse("non-empty-string"), PhpType::NonEmptyString);
    assert_eq!(parse("non-falsy-string"), PhpType::NonFalsyString);
    assert_eq!(parse("'a b'"), PhpType::StringLiteral("a b".into()));
    assert_eq!(
        parse(r#""\x41\n\u{1f600}""#),
        PhpType::StringLiteral("A\n😀".into())
    );
    assert_eq!(
        parse(r#""\xff""#),
        PhpType::String,
        "binary non-UTF8 literals widen safely"
    );
}
#[test]
fn live_literal_inference_and_overlays_retain_real_values() {
    let code = r#"<?php $number=42; $number; $negative=-0x2a; $negative; $binary=0b1010; $binary; $octal=077; $octal; $sum=20+22; $sum; $text="a\n\u{1f600}"; $text; $joined='a'.'b'; $joined; $float=1.25; $float;"#;
    let db = database(code);
    for (needle, number) in [
        ("$number;", 42),
        ("$negative;", -42),
        ("$binary;", 10),
        ("$octal;", 63),
        ("$sum;", 42),
    ] {
        assert_eq!(
            inferred(&db, code, needle),
            PhpType::IntLiteral(number),
            "{needle}"
        );
    }
    assert_eq!(
        inferred(&db, code, "$text;"),
        PhpType::StringLiteral("a\n😀".into())
    );
    assert_eq!(
        inferred(&db, code, "$joined;"),
        PhpType::StringLiteral("ab".into())
    );
    assert_eq!(
        inferred(&db, code, "$float;"),
        PhpType::FloatLiteral(types::FloatValue::new(1.25).unwrap())
    );
    let changed = code.replacen("number=42", "number=43", 1);
    db.set_overlay("/p/main.php", changed.as_str());
    assert_eq!(inferred(&db, &changed, "$number;"), PhpType::IntLiteral(43));
}
#[test]
fn relational_equality_and_truthiness_guards_refine_live_parameters() {
    let code="<?php function guards(int $number,string $text) { if ($number>0) { $positive=$number; $positive; } else { $nonpositive=$number; $nonpositive; } if (10 >= $number && $number>=2) { $bounded=$number; $bounded; } if ($number!==0) { $nonzero=$number; $nonzero; } if ($text!=='') { $nonempty=$text; $nonempty; } if ($text) { $truthy=$text; $truthy; } else { $falsey=$text; $falsey; } if ($text==='0') { $zero=$text; $zero; } }";
    let db = database(code);
    for (needle, expected) in [
        ("$positive;", parse("positive-int")),
        ("$nonpositive;", parse("non-positive-int")),
        ("$bounded;", parse("int<2,10>")),
        ("$nonzero;", parse("non-zero-int")),
        ("$nonempty;", PhpType::NonEmptyString),
        ("$truthy;", PhpType::NonFalsyString),
        ("$falsey;", parse("''|'0'")),
        ("$zero;", PhpType::StringLiteral("0".into())),
    ] {
        let actual = inferred(&db, code, needle);
        // Union insertion order is not part of truthiness. Compare exact
        // alternatives without widening literal strings or integer intervals.
        assert_eq!(
            actual.members().into_iter().collect::<BTreeSet<_>>(),
            expected.members().into_iter().collect::<BTreeSet<_>>(),
            "{needle}"
        );
    }
}
#[test]
fn unions_subset_disjointness_and_budget_are_distinct() {
    assert_eq!(
        PhpType::union([parse("int<0,10>"), parse("int<5,20>")]),
        parse("int<0,20>")
    );
    assert_eq!(
        PhpType::union([PhpType::Int, PhpType::IntLiteral(42)]),
        PhpType::Int
    );
    assert_eq!(
        PhpType::union([
            PhpType::NonEmptyString,
            PhpType::StringLiteral("abc".into())
        ]),
        PhpType::NonEmptyString
    );
    assert_eq!(
        types::scalar_compatible(&PhpType::IntLiteral(1), &parse("positive-int")),
        Some(true)
    );
    assert_eq!(
        types::scalar_disjoint(&PhpType::IntLiteral(0), &parse("positive-int")),
        Some(true)
    );
    assert_eq!(
        types::scalar_compatible(&PhpType::Int, &parse("positive-int")),
        Some(false)
    );
    assert_eq!(
        types::scalar_disjoint(&PhpType::Int, &parse("positive-int")),
        Some(false)
    );
    assert_eq!(
        PhpType::union((0..100).map(PhpType::IntLiteral)),
        PhpType::Int
    );
    assert_eq!(
        PhpType::string_literal("x".repeat(4097)),
        PhpType::NonFalsyString
    );
}
#[test]
fn scalar_constraints_reach_shape_callable_and_generic_compatibility() {
    let db = database("<?php");
    assert!(completion::assignable(
        &db,
        &parse("array{count:3}"),
        &parse("array{count:positive-int}")
    ));
    assert!(!completion::assignable(
        &db,
        &parse("array{count:0}"),
        &parse("array{count:positive-int}")
    ));
    assert!(completion::assignable(
        &db,
        &parse("callable():3"),
        &parse("callable():positive-int")
    ));
    assert!(!completion::assignable(
        &db,
        &parse("callable():0"),
        &parse("callable():positive-int")
    ));
    let code="<?php /**\n * @template T\n * @param T $value\n * @return T\n */ function identity($value){return $value;} $literal=identity(42); $literal; $shape=identity(['count'=>3]); $shape;";
    let db = database(code);
    assert_eq!(inferred(&db, code, "$literal;"), PhpType::IntLiteral(42));
    assert_eq!(
        inferred(&db, code, "$shape;"),
        PhpType::Collection(Box::new(types::ArrayFacts {
            array: Box::new(PhpType::Shape(vec![(
                "count".into(),
                PhpType::IntLiteral(3),
                false,
            )])),
            tail: None,
            min_len: 1,
            max_len: Some(1),
            list: types::ArrayListness::NotList,
            next_index: types::ArrayNextIndex::Exact(0),
        }))
    );
}
#[test]
fn native_projection_and_doc_rendering_never_reinterpret_literal_contents() {
    let ty = parse("array{count:positive-int, name:non-empty-string}");
    assert_eq!(ty.base_type(), parse("array{count:int,name:string}"));
    let callback = parse("callable(positive-int):'ready'").base_type();
    assert_eq!(
        callback.callable_signature().unwrap().params[0].ty,
        PhpType::Int
    );
    assert_eq!(
        *callback.callable_signature().unwrap().return_type,
        PhpType::String
    );
    let dangerous = PhpType::StringLiteral("*/\n$literal\\Name".into());
    let rendered = dangerous.to_string();
    assert!(!rendered.contains("*/"));
    assert!(!rendered.contains('\n'));
    assert_eq!(parse(&rendered), dangerous);
    assert_eq!(
        signature::short_type(&dangerous, &NameContext::default()),
        rendered
    );
}

#[test]
fn legacy_constructor_native_headers_use_base_projection() {
    use crate::php::{generate, model::ParamInfo};
    let code = "<?php\nclass Child extends ParentClass\n{\n}\n";
    let facts = generate::class_at(
        code,
        TextSize::new(code.find("Child").unwrap() as u32),
        "    ",
    )
    .unwrap();
    let parent = [ParamInfo {
        name: "name".into(),
        ty: PhpType::NonEmptyString,
        has_default: false,
        default: None,
        variadic: false,
        by_ref: false,
        promoted: false,
    }];
    let edits = generate::constructor(
        &facts,
        &[],
        Some(&parent),
        &generate::GenerateOptions {
            parent_call: true,
            ..Default::default()
        },
    );
    let generated = &edits.last().unwrap().1;
    assert!(
        generated.contains("__construct(string $name)"),
        "{generated}"
    );
    assert!(!generated.contains("non-empty-string"));
}

#[test]
fn interval_arithmetic_preserves_bounds_and_accounts_for_integer_overflow() {
    let code="<?php function arithmetic(){ /** @var int<0,10> $number */ $number; $shifted=$number+1; $shifted; $negated=-$number; $negated; $overflow=9223372036854775807+1; $overflow; }";
    let db = database(code);
    assert_eq!(inferred(&db, code, "$shifted;"), parse("int<1,11>"));
    assert_eq!(inferred(&db, code, "$negated;"), parse("int<-10,0>"));
    assert_eq!(inferred(&db, code, "$overflow;"), PhpType::Float);
}

#[test]
fn arithmetic_on_unbounded_int_stays_int() {
    let code = "<?php final class W { private int $value; function f(int $n) { $doubled = $this->value * 2; $doubled; $sum = $n + 1; $sum; /** @var int<0,max> $count */ $count; $next = $count + 1; $next; $product = $n * $n; $product; } }";
    let db = database(code);
    assert_eq!(inferred(&db, code, "$doubled;"), PhpType::Int);
    assert_eq!(inferred(&db, code, "$sum;"), PhpType::Int);
    assert_eq!(inferred(&db, code, "$next;"), parse("int<1,max>"));
    assert_eq!(inferred(&db, code, "$product;"), PhpType::Int);
}

#[test]
fn large_scalar_union_widening_preserves_nonliteral_members_and_post_widen_normalization() {
    let retained = PhpType::array(PhpType::String, PhpType::IntLiteral(7));
    let input = (0..65)
        .flat_map(|index| {
            [
                PhpType::IntLiteral(index * 10),
                PhpType::integer_range(Some(index * 10 + 2), Some(index * 10 + 3)),
                PhpType::StringLiteral(format!("value{index}")),
                parse(&format!("{index}.5")),
            ]
        })
        .chain([
            PhpType::Null,
            PhpType::True,
            PhpType::False,
            PhpType::named("Preserved"),
            retained.clone(),
        ]);
    let widened = PhpType::union(input);
    assert_eq!(
        widened,
        PhpType::union([
            PhpType::Int,
            PhpType::String,
            PhpType::Float,
            PhpType::Null,
            PhpType::named("Preserved"),
            retained,
            PhpType::Bool,
        ])
    );
    // A large nominal union has no scalar refinement to widen or erase.
    let nominal = PhpType::union((0..70).map(|index| PhpType::named(format!("Class{index}"))));
    assert_eq!(nominal.members().len(), 70);
    assert!(nominal
        .members()
        .iter()
        .all(|member| matches!(member, PhpType::Named { .. })));
}
