use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::PathBuf, sync::Arc};

fn planned(source: &str) -> Result<(String, Vec<String>), String> {
    let path = Path::new("/project/unpack.php");
    let memory = MemorySource::new();
    memory.insert(path, source);
    let db = PhpDb::new(Arc::new(memory));
    let files = [PathBuf::from(path)];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let offset = TextSize::new(source.find("pair(").unwrap() as u32);
    let signature = signature_at(&ws, path, offset).unwrap();
    let mut params = signature.params.clone();
    params.swap(0, 1);
    params[0].name = "right".into();
    params[1].name = "left".into();
    let plan = change_signature(&ws, path, offset, "pair", &params, "")?;
    let out = rustphp_syntax::printer::apply_text_edits(source, &plan.edits_for(path)).unwrap();
    assert!(rustphp_syntax::php::parse(&out).ok(), "{out}");
    Ok((out, plan.warnings))
}

#[test]
fn literal_positional_and_named_packs_follow_their_original_parameters() {
    let source = "<?php function pair($a, $b) { return [$a, $b]; } pair(...[1, 'two']); pair(...['a' => 3, 'b' => 4]); $callable = pair(...);";
    let (out, warnings) = planned(source).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(out.contains("pair('two', 1)"), "{out}");
    assert!(out.contains("pair(right: 4, left: 3)"), "{out}");
    assert!(out.contains("$callable = pair(...);"), "{out}");
}

#[test]
fn unproven_spread_values_are_reported_and_keep_the_original_call() {
    for pack in ["$args", "[side_effect(), 2]", "[/* retained */1, 2]"] {
        let source = format!("<?php function pair($a, $b) {{}} pair(...{pack});");
        let (out, warnings) = planned(&source).unwrap();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("call was not updated")),
            "{out}: {warnings:?}"
        );
        assert!(out.contains(&format!("pair(...{pack})")), "{out}");
    }
}

#[test]
fn malformed_origin_and_variadic_positions_are_rejected_before_indexing() {
    let text = "<?php function pair($a, $b) {}";
    let path = Path::new("/project/validation.php");
    let source = MemorySource::new();
    source.insert(path, text);
    let db = PhpDb::new(Arc::new(source));
    let files = [PathBuf::from(path)];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let offset = TextSize::new(text.find("pair(").unwrap() as u32);
    for specs in [
        vec![ParamSpec {
            old_index: Some(99),
            name: "x".into(),
            ..Default::default()
        }],
        vec![
            ParamSpec {
                old_index: Some(0),
                name: "x".into(),
                variadic: true,
                ..Default::default()
            },
            ParamSpec {
                old_index: Some(1),
                name: "y".into(),
                ..Default::default()
            },
        ],
    ] {
        assert!(change_signature(&ws, path, offset, "pair", &specs, "").is_err());
    }
}

#[test]
fn literal_dictionary_overwrites_and_nested_spreads_keep_insertion_order() {
    for (pack, expected) in [
        ("[10 => 1, 20 => 2]", "pair(2, 1)"),
        ("[1 => 1, '1' => 3, 20 => 2]", "pair(2, 3)"),
        ("[...[1], ...[2]]", "pair(2, 1)"),
        (
            "['a' => 1, ...['b' => 2], 'a' => 3]",
            "pair(right: 2, left: 3)",
        ),
        ("[-3 => 1, 2]", "pair(2, 1)"),
    ] {
        let source = format!("<?php function pair($a, $b) {{}} pair(...{pack});");
        let (out, warnings) = planned(&source).unwrap();
        assert!(warnings.is_empty(), "{out}: {warnings:?}");
        assert!(out.contains(expected), "{out}");
    }
    let source = "<?php function pair($a, $b) {} pair(...[-3 => 1, 2, -2 => 3]);";
    let (_, warnings) = planned(source).unwrap();
    assert!(warnings
        .iter()
        .any(|warning| warning.contains("language level")));
}
