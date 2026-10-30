//! Original PHP inspection golden: identity/severity/range/message, plus overlay retirement.
use rustphp_analysis::php::inspect;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
const FILE: &str = "/quality-golden/main.php";
#[test]
fn undefined_function_has_stable_identity_severity_range_and_message() {
    let source = MemorySource::new();
    source.insert(FILE, include_str!("goldens/unresolved.php"));
    let db = PhpDb::new(Arc::new(source));
    let mut rows: Vec<_> = inspect(&db, Path::new(FILE))
        .into_iter()
        .map(|p| p.diagnostic)
        .filter(|d| d.code == "PhpUndefinedFunctionInspection")
        .map(|d| {
            format!(
                "{}\t{:?}\t{}\t{}\t{}",
                d.code,
                d.severity,
                u32::from(d.range.start()),
                u32::from(d.range.end()),
                d.message
            )
        })
        .collect();
    rows.sort();
    assert_eq!(
        rows.join("\n") + "\n",
        include_str!("goldens/php_unresolved.tsv")
    );
    db.set_overlay(
        FILE,
        "<?php function missing_call():void{} missing_call();\n",
    );
    assert!(!inspect(&db, Path::new(FILE))
        .iter()
        .any(|p| p.diagnostic.code == "PhpUndefinedFunctionInspection"));
}
