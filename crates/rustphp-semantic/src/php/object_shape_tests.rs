//! Source fixtures derived from the official rustphp ObjectShape contract:
//! https://github.com/reference-vendor/reference-ide-attributes/blob/master/src/ObjectShape.php
use super::*;
use crate::php::{completion, members_of, resolve_at, type_at, MemberKind, MemorySource, PhpDb};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};

static DECLARATIONS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    rustphp_index::php::stubs::expand_stub_names(include_str!(
        "../../tests/fixtures/php-object-shape/attributes.php"
    ))
});
fn database(code: &str) -> PhpDb {
    let source = MemorySource::new();
    source.insert("/p/shapes.php", DECLARATIONS.as_str());
    source.insert("/p/use.php", code);
    PhpDb::new(Arc::new(source))
}
fn observed(db: &PhpDb, code: &str, needle: &str) -> PhpType {
    type_at(
        db,
        Path::new("/p/use.php"),
        TextSize::new((code.find(needle).unwrap() + 1) as u32),
    )
    .unwrap()
}

#[test]
fn resolved_attributes_refine_returns_parameters_properties_and_nested_fields() {
    let code = "<?php $value=\\Shapes\\fetch();$store=new \\Shapes\\Store();$row=$store->row;$static=\\Shapes\\Store::$staticRow;$method=$store->get();$age=$value?->age;$nested=$value?->nested->owner;$array=$value?->items['count'];$row; $static; $method; $age; $nested; $array;";
    let db = database(code);
    assert_eq!(
        observed(&db, code, "$row; ").to_string(),
        "object{title: string}"
    );
    assert_eq!(
        observed(&db, code, "$static; ").to_string(),
        "object{flag: bool}"
    );
    assert_eq!(
        observed(&db, code, "$method; ").to_string(),
        "object{methodKey: string}"
    );
    assert_eq!(
        observed(&db, code, "$age; "),
        PhpType::nullable(PhpType::Int)
    );
    assert!(observed(&db, code, "$nested; ")
        .class_names()
        .contains(&"Shapes\\User"));
    assert!(observed(&db, code, "$array;")
        .members()
        .contains(&&PhpType::Int));
    let at = DECLARATIONS.find("$argument->input").unwrap() + 1;
    let parameter = type_at(&db, Path::new("/p/shapes.php"), TextSize::new(at as u32)).unwrap();
    assert_eq!(parameter.to_string(), "object{input: \\Shapes\\User}");
}

#[test]
fn completion_and_queries_expose_structural_properties_without_fake_navigation() {
    let code = "<?php $value=\\Shapes\\fetch();$value?->a";
    let db = database(code);
    let result = completion::complete(
        &db,
        Path::new("/p/use.php"),
        code,
        code.len(),
        &completion::CompletionOptions::default(),
    );
    assert!(result
        .items
        .iter()
        .any(|item| item.label == "age" && item.detail == "int"));
    assert!(!result
        .items
        .iter()
        .any(|item| item.label == "items" && item.detail == "int"));
    let code = "<?php $value=\\Shapes\\fetch();$value->age;";
    let db = database(code);
    let resolved = resolve_at(
        &db,
        Path::new("/p/use.php"),
        TextSize::new(code.find("age;").unwrap() as u32),
    )
    .unwrap();
    assert!(resolved.location().is_none());
    let ty = observed(&db, code, "$value->age");
    let fields = members_of(&db, &ty);
    assert!(fields
        .iter()
        .all(|field| field.kind == MemberKind::Property && !field.is_static));
}

#[test]
fn union_fields_are_common_nullable_and_object_offsets_stay_distinct() {
    let first = PhpType::ObjectShape(vec![
        ("same".into(), PhpType::Int, false),
        ("only".into(), PhpType::Bool, false),
    ]);
    let second = PhpType::ObjectShape(vec![("same".into(), PhpType::String, true)]);
    let ty = PhpType::nullable(PhpType::union([first.clone(), second]));
    let db = database("<?php");
    let fields = db.members(&ty);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].name, "same");
    assert_eq!(
        fields[0].ty,
        PhpType::union([PhpType::Int, PhpType::String, PhpType::Null])
    );
    assert_eq!(first.element(Some("same")), PhpType::Mixed);
    assert!(PhpType::union([first, PhpType::Object])
        .object_fields()
        .is_empty());
}

#[test]
fn nominal_contracts_and_explicit_docs_survive_unknown_metadata_is_ignored() {
    let code="<?php $nominal=\\Shapes\\nominal();$doc=\\Shapes\\documented();$unknown=\\Shapes\\dynamic();$other=\\Shapes\\unrelated();$nominal; $doc; $unknown; $other;";
    let db = database(code);
    let nominal = observed(&db, code, "$nominal; ");
    let names: Vec<_> = db
        .members(&nominal)
        .into_iter()
        .map(|member| member.name)
        .collect();
    assert!(names.contains(&"run".into()) && names.contains(&"extra".into()));
    assert_eq!(
        observed(&db, code, "$doc; ").to_string(),
        "object{documented: int}"
    );
    assert_eq!(observed(&db, code, "$unknown; "), PhpType::Object);
    assert_eq!(observed(&db, code, "$other;"), PhpType::Object);
}

#[test]
fn structural_types_keep_nested_templates_during_substitution_and_erasure() {
    let shape = PhpType::ObjectShape(vec![(
        "nested".into(),
        PhpType::ObjectShape(vec![("value".into(), PhpType::Template("T".into()), false)]),
        false,
    )]);
    assert_eq!(
        shape
            .substitute(None, &[("T".into(), PhpType::Int)])
            .to_string(),
        "object{nested: object{value: int}}"
    );
    assert_eq!(
        shape.erase_templates().to_string(),
        "object{nested: object{value: mixed}}"
    );
}

#[test]
fn smart_compatibility_checks_fields_not_just_shape_discriminants() {
    let db = database("<?php");
    let required = PhpType::ObjectShape(vec![("id".into(), PhpType::Int, false)]);
    let wrong = PhpType::ObjectShape(vec![("id".into(), PhpType::String, false)]);
    let optional = PhpType::ObjectShape(vec![("id".into(), PhpType::Int, true)]);
    assert!(completion::assignable(&db, &required, &PhpType::Object));
    assert!(completion::assignable(&db, &required, &required));
    assert!(!completion::assignable(&db, &wrong, &required));
    assert!(!completion::assignable(&db, &optional, &required));
    assert!(!completion::assignable(&db, &PhpType::Object, &required));
}
