//! Pinned PHPStan/Psalm source excerpts. All manifest assertions are mandatory.
//! This runs native Rust queries only: no downloaded PHP, PHPUnit or analyzer.
use rustphp_core::TextSize;
use rustphp_semantic::php::{
    names::NameContext,
    type_at,
    types::{decode_string, parse_doc_type_str},
    MemorySource, PhpDb, PhpType,
};
use rustphp_syntax::php::{
    ast::{ArgList, PhpAstNode},
    PhpNodeKind as N,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};
const ROOT: &str = "../php-corpus/conformance/";
struct Fixture {
    name: &'static str,
    project: &'static str,
    source: &'static str,
    assertions: Option<&'static str>,
}
const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "phpstan/typehints-scalars.php",
        project: "phpstan",
        source: include_str!("../php-corpus/conformance/phpstan/typehints-scalars.php"),
        assertions: None,
    },
    Fixture {
        name: "phpstan/array-shapes.php",
        project: "phpstan",
        source: include_str!("../php-corpus/conformance/phpstan/array-shapes.php"),
        assertions: None,
    },
    Fixture {
        name: "psalm/nestedAssignment.php",
        project: "psalm",
        source: include_str!("../php-corpus/conformance/psalm/nestedAssignment.php"),
        assertions: Some(include_str!(
            "../php-corpus/conformance/psalm/nestedAssignment.assertions"
        )),
    },
    Fixture {
        name: "psalm/functionTemplateUnionType.php",
        project: "psalm",
        source: include_str!("../php-corpus/conformance/psalm/functionTemplateUnionType.php"),
        assertions: Some(include_str!(
            "../php-corpus/conformance/psalm/functionTemplateUnionType.assertions"
        )),
    },
];
#[derive(Debug)]
struct Case<'a> {
    id: &'a str,
    project: &'a str,
    fixture: &'a str,
    query: &'a str,
    expected: &'a str,
    comparison: &'a str,
}
fn manifest() -> Vec<Case<'static>> {
    let text = include_str!("../php-corpus/conformance/manifest.tsv");
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some("id\tproject\tfixture\tquery\tupstream_expected\tcomparison")
    );
    lines
        .map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 6, "malformed manifest row {line}");
            Case {
                id: fields[0],
                project: fields[1],
                fixture: fields[2],
                query: fields[3],
                expected: fields[4],
                comparison: fields[5],
            }
        })
        .collect()
}
/// Only representation normalization: native append/cardinality facts are not
/// part of these upstream declared-shape expectations. No subtype fallback.
fn representation(ty: &PhpType) -> PhpType {
    match ty {
        PhpType::Collection(facts) => representation(&facts.array),
        PhpType::Union(items) => PhpType::union(items.iter().map(representation)),
        PhpType::Shape(fields) => PhpType::Shape(
            fields
                .iter()
                .map(|(name, ty, optional)| (name.clone(), representation(ty), *optional))
                .collect(),
        ),
        _ => ty.clone(),
    }
}
/// Selected Psalm keys lack ===. Its pinned test trait calls getId(false),
/// which exposes broad scalar IDs for literal scalar values. Restrict this
/// adapter to that exact selected scalar contract; never erase arbitrary facts.
fn scalar_id(ty: &PhpType) -> PhpType {
    match ty {
        PhpType::IntLiteral(_) => PhpType::Int,
        PhpType::StringLiteral(_) => PhpType::String,
        PhpType::FloatLiteral(_) => PhpType::Float,
        PhpType::True | PhpType::False => PhpType::Bool,
        _ => representation(ty),
    }
}
#[test]
fn complete_pinned_manifest_matches_native_type_queries() {
    let cases = manifest();
    assert_eq!(
        cases.len(),
        14,
        "subset additions/removals require explicit review"
    );
    let mut ids = BTreeSet::new();
    for case in &cases {
        assert!(ids.insert(case.id), "duplicate case ID");
        assert!(
            FIXTURES
                .iter()
                .any(|f| f.name == case.fixture && f.project == case.project),
            "unbound manifest row: {case:?}"
        );
    }
    let mut checked = 0;
    let mut failures = Vec::new();
    for fixture in FIXTURES {
        let selected: Vec<_> = cases.iter().filter(|c| c.fixture == fixture.name).collect();
        assert!(!selected.is_empty(), "unlisted fixture {}", fixture.name);
        let mut source = fixture.source.to_owned();
        let mut offsets = BTreeMap::new();
        let mut upstream = Vec::new();
        if let Some(assertions) = fixture.assertions {
            for line in assertions
                .lines()
                .filter(|line| line.contains("=>") && !line.contains("assertions"))
            {
                let (query, expected) = line
                    .trim()
                    .split_once("=>")
                    .expect("upstream assertion pair");
                let query = query.trim().trim_matches('\'');
                let expected = expected
                    .trim()
                    .trim_end_matches(',')
                    .trim()
                    .trim_matches('\'');
                assert!(
                    query.starts_with('$') && !query.contains("==="),
                    "selected Psalm contract changed"
                );
                upstream.push((query.to_owned(), expected.to_owned()));
                source.push_str("\n/* native QA read-only probe */ ");
                let offset = source.len();
                source.push_str(query);
                source.push_str(";\n");
                assert!(offsets.insert(query.to_owned(), offset).is_none());
            }
        } else {
            let parsed = rustphp_syntax::php::parse(&source);
            if !parsed.errors().is_empty() {
                failures.push(format!(
                    "{}: invalid upstream excerpt: {:?}",
                    fixture.name,
                    parsed.errors()
                ));
            }
            for call in parsed
                .syntax_node()
                .descendants()
                .filter(|n| n.kind() == N::FuncCall)
            {
                if !call
                    .first_child()
                    .is_some_and(|n| n.text().to_string() == "assertType")
                {
                    continue;
                }
                let args: Vec<_> = call
                    .children()
                    .find_map(ArgList::cast)
                    .expect("assertType arguments")
                    .args()
                    .collect();
                assert_eq!(args.len(), 2);
                let expected = decode_string(&args[0].value().unwrap().syntax().text().to_string())
                    .expect("literal expected type");
                let expr = args[1].value().unwrap();
                let query = expr.syntax().text().to_string();
                upstream.push((query.clone(), expected));
                assert!(offsets
                    .insert(query, usize::from(expr.syntax().text_range().start()))
                    .is_none());
            }
        }
        let mut declared: Vec<_> = selected
            .iter()
            .map(|c| (c.query.to_owned(), c.expected.to_owned()))
            .collect();
        declared.sort();
        upstream.sort();
        if declared != upstream {
            failures.push(format!(
                "{}: every retained upstream assertion must appear exactly once; declared {declared:?}, retained {upstream:?}",
                fixture.name
            ));
        }
        let path = format!("/quality-upstream/{}", fixture.name);
        let memory = MemorySource::new();
        memory.insert(Path::new(&path), &source);
        // Analysis-only signature for the upstream assertion function, not executed.
        memory.insert("/quality-upstream/assertType.php","<?php namespace PHPStan\\Testing; function assertType(string $expected,mixed $value):void {}");
        let db = PhpDb::new(Arc::new(memory));
        let parse_errors = match db.parse(Path::new(&path)) {
            Some(parsed) if parsed.errors().is_empty() => None,
            Some(parsed) => Some(format!("invalid probe source: {:?}", parsed.errors())),
            None => Some("probe source unavailable".to_owned()),
        };
        for case in selected {
            checked += 1;
            if let Some(error) = &parse_errors {
                failures.push(format!("{} ({ROOT}{}): {error}", case.id, fixture.name));
                continue;
            }
            let Some(offset) = offsets.get(case.query) else {
                failures.push(format!("{}: manifest probe missing", case.id));
                continue;
            };
            let actual = type_at(&db, Path::new(&path), TextSize::new(*offset as u32));
            let expected = parse_doc_type_str(case.expected, &NameContext::default());
            let (actual, expected) = match (actual, expected) {
                (Some(actual), Some(expected)) => (actual, expected),
                (actual, expected) => {
                    if actual.is_none() {
                        failures.push(format!("{}: native query returned no type", case.id));
                    }
                    if expected.is_none() {
                        failures.push(format!(
                            "{}: unsupported expected-type syntax {}",
                            case.id, case.expected
                        ));
                    }
                    continue;
                }
            };
            let actual = match case.comparison {
                "exact" => representation(&actual),
                "scalar-widen" if case.project == "psalm" => scalar_id(&actual),
                other => panic!("unapproved comparison mode {other}"),
            };
            let expected = representation(&expected);
            if actual != expected {
                failures.push(format!(
                    "{} ({ROOT}{}) upstream expected {}: expected {expected:?}, actual {actual:?}",
                    case.id, fixture.name, case.expected
                ));
            }
        }
    }
    assert_eq!(
        checked,
        cases.len(),
        "no ignored/unavailable/failed selected cases may disappear"
    );
    assert!(
        failures.is_empty(),
        "{} conformance failure(s) after attempting all {checked} mandatory cases:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
