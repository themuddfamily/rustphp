//! Cross-file PHPDoc propagation fixtures; no filesystem index or PHP runtime.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustphp_semantic::php::{MemorySource, PhpDb};

use super::super::{composer::ComposerFacts, inspect_with, registry::UNHANDLED_EXCEPTION, Options};

const CALLER: &str = include_str!("../../tests/fixtures/phpdoc-crossfile/caller.php");
const SOURCE: &str = include_str!("../../tests/fixtures/phpdoc-crossfile/source.php");
const DUPLICATE: &str = include_str!("../../tests/fixtures/phpdoc-crossfile/duplicate.php");
const GLOBAL: &str = include_str!("../../tests/fixtures/phpdoc-crossfile/global.php");
const VENDOR: &str = include_str!("../../tests/fixtures/phpdoc-crossfile/vendor.php");

fn project() -> (Arc<MemorySource>, PhpDb, PathBuf, Options) {
    let source = Arc::new(MemorySource::new());
    source.insert(
        "/runtime/stubs/Exceptions.php",
        "<?php class Exception {} class RuntimeException extends Exception {}",
    );
    source.insert("/project/src/source.php", SOURCE);
    let caller = PathBuf::from("/project/app/caller.php");
    source.insert(caller.clone(), CALLER);
    let db = PhpDb::new(source.clone());
    let options = Options {
        composer: ComposerFacts::parse(Path::new("/project"), "{}").map(Arc::new),
        ..Default::default()
    };
    (source, db, caller, options)
}

fn unhandled(db: &PhpDb, path: &Path, options: &Options) -> Vec<crate::inspections::Problem> {
    inspect_with(db, path, options)
        .into_iter()
        .filter(|problem| problem.diagnostic.code == UNHANDLED_EXCEPTION)
        .collect()
}

#[test]
fn indexed_project_function_propagates_only_documented_checked_exceptions() {
    let (source, db, caller, options) = project();
    let problems = unhandled(&db, &caller, &options);
    assert_eq!(problems.len(), 1, "{problems:?}");
    let call_offset = CALLER.find("leaf();").unwrap();
    assert_eq!(
        usize::from(problems[0].diagnostic.range.start()),
        call_offset
    );
    assert!(problems[0].diagnostic.message.contains("Checked"));
    let fixed = rustphp_refactor::php::apply_edits(CALLER, &problems[0].fixes[0].edits);
    assert!(fixed.contains("/**\n * Existing.\n * @throws Checked\n */"));
    source.insert(caller.clone(), &fixed);
    assert!(unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn crossfile_source_requires_an_explicit_project_root_and_unique_declaration() {
    let (source, db, caller, options) = project();
    assert!(unhandled(&db, &caller, &Options::default()).is_empty());
    let wrong_root = Options {
        composer: ComposerFacts::parse(Path::new("/other"), "{}").map(Arc::new),
        ..Default::default()
    };
    assert!(unhandled(&db, &caller, &wrong_root).is_empty());
    let psr_root = Options {
        root_prefixes: vec![(String::new(), PathBuf::from("/project"))],
        ..Default::default()
    };
    assert_eq!(unhandled(&db, &caller, &psr_root).len(), 1);

    source.insert("/project/src/duplicate.php", DUPLICATE);
    assert!(unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn ambiguous_global_fallback_and_vendor_and_unresolved_calls_are_skipped() {
    let (source, db, caller, options) = project();
    source.insert("/project/src/global.php", GLOBAL);
    assert!(unhandled(&db, &caller, &options).is_empty());

    let (source, db, caller, options) = project();
    source.insert("/project/vendor/vendor.php", VENDOR);
    let vendor = "<?php namespace App; function run(): void { \\Vendor\\dangerous(); }";
    source.insert(caller.clone(), vendor);
    assert!(unhandled(&db, &caller, &options).is_empty());
    let vendor_caller = PathBuf::from("/project/vendor/caller.php");
    source.insert(vendor_caller.clone(), CALLER);
    assert!(unhandled(&db, &vendor_caller, &options).is_empty());

    let dynamic = "<?php namespace App; function run(callable $fn): void { $fn(); unknown(); }";
    source.insert(caller.clone(), dynamic);
    assert!(unhandled(&db, &caller, &options).is_empty());
}
