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

const METHODS: &str = r"<?php
namespace App;
final class Worker {
    /** @throws Checked */
    public function load(): void { throw new Checked(); }
}
class OpenWorker {
    /** @throws Checked */
    public function load(): void { throw new Checked(); }
    /** @throws Checked */
    final public function fixed(): void { throw new Checked(); }
}
";
const METHOD_CALLER: &str = r"<?php
namespace App;
/** Existing. */
function run(Worker $worker): void { $worker->load(); }
/** @throws Checked */
function documented(Worker $worker): void { $worker->load(); }
function caught(Worker $worker): void {
    try { $worker->load(); } catch (Checked) {}
}
function virtual(OpenWorker $worker): void { $worker->load(); }
function finalMethod(OpenWorker $worker): void { $worker->fixed(); }
function dynamic($worker): void { $worker->load(); }
";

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

fn method_project() -> (Arc<MemorySource>, PhpDb, PathBuf, Options) {
    let (source, db, caller, options) = project();
    source.insert("/project/src/Worker.php", METHODS);
    source.insert(caller.clone(), METHOD_CALLER);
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
fn known_final_receiver_and_final_method_propagate_only_checked_docs() {
    let (source, db, caller, options) = method_project();
    let problems = unhandled(&db, &caller, &options);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(
        usize::from(problems[0].diagnostic.range.start()),
        METHOD_CALLER.find("$worker->load();").unwrap()
    );
    assert!(problems
        .iter()
        .all(|problem| problem.diagnostic.message.contains("Checked")));
    let fixed = rustphp_refactor::php::apply_edits(METHOD_CALLER, &problems[0].fixes[0].edits);
    assert!(fixed.contains("/**\n * Existing.\n * @throws Checked\n */"));
    source.insert(caller.clone(), &fixed);
    assert_eq!(unhandled(&db, &caller, &options).len(), 1);
}

#[test]
fn crossfile_methods_require_project_origin_and_unique_nonvirtual_dispatch() {
    let (source, db, caller, options) = method_project();
    assert!(unhandled(&db, &caller, &Options::default()).is_empty());
    source.insert("/project/src/SecondWorker.php", METHODS);
    assert!(unhandled(&db, &caller, &options).is_empty());

    let (source, db, caller, options) = method_project();
    source.insert(
        "/project/vendor/Worker.php",
        "<?php namespace Vendor; final class Worker { /** @throws \\App\\Checked */ public function load(): void { throw new \\App\\Checked(); } }",
    );
    source.insert(
        caller.clone(),
        "<?php namespace App; function vendor(\\Vendor\\Worker $worker): void { $worker->load(); }",
    );
    assert_eq!(db.source().class_files("Vendor\\Worker").len(), 1);
    assert!(unhandled(&db, &caller, &options).is_empty());
    source.insert(
        caller.clone(),
        "<?php namespace App; function uncertain(Worker|OpenWorker $worker): void { $worker->load(); } function unknown($worker): void { $worker->load(); }",
    );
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

#[test]
fn unchecked_configuration_covers_hierarchy_direct_and_propagated_throws_and_fixes() {
    let text = include_str!("../../tests/fixtures/phpdoc-unchecked/policy.php");
    let source = Arc::new(MemorySource::new());
    source.insert("/runtime/Exceptions.php", "<?php interface Throwable {} class Exception implements Throwable {} class Error implements Throwable {} class RuntimeException extends Exception {}");
    let path = PathBuf::from("/project/src/policy.php");
    source.insert(path.clone(), text);
    let db = PhpDb::new(source);
    let mut options = Options {
        composer: ComposerFacts::parse(Path::new("/project"), "{}").map(Arc::new),
        ..Default::default()
    };
    let defaults = unhandled(&db, &path, &options);
    assert_eq!(defaults.len(), 3, "{defaults:?}");
    assert!(defaults
        .iter()
        .any(|p| p.diagnostic.message.contains("Child")));
    options.unchecked_exceptions = Some(vec![
        "Error".into(),
        "LogicException".into(),
        "RuntimeException".into(),
        "\\aPP\\uNCHECKED".into(),
    ]);
    let configured = unhandled(&db, &path, &options);
    assert_eq!(configured.len(), 1, "{configured:?}");
    assert!(configured[0].diagnostic.message.contains("Checked"));
    let fixed = rustphp_refactor::php::apply_edits(text, &configured[0].fixes[0].edits);
    assert!(fixed.contains("@throws Checked"), "{fixed}");
    assert!(!fixed.contains("@throws Unchecked"));
    assert!(rustphp_syntax::php::parse(&fixed).errors().is_empty());
    options.unchecked_exceptions = Some(Vec::new());
    let checked = unhandled(&db, &path, &options);
    assert_eq!(checked.len(), 5, "{checked:?}");
    assert!(checked
        .iter()
        .any(|p| p.diagnostic.message.contains("RuntimeException")));
    let error_call = text.find("errorLeaf();").unwrap();
    assert!(
        checked
            .iter()
            .any(|p| usize::from(p.diagnostic.range.start()) == error_call
                && p.diagnostic.message.contains("Error")),
        "{checked:?}"
    );
    let caught_start = text.find("function caught()").unwrap();
    let caught_end = text.find("function checked()").unwrap();
    assert!(checked.iter().all(|p| {
        let at = usize::from(p.diagnostic.range.start());
        at < caught_start || at >= caught_end
    }));
}

#[test]
fn configured_unchecked_hierarchy_filters_documented_cross_file_calls() {
    let (source, db, caller, mut options) = project();
    source.insert("/project/src/unchecked.php", "<?php namespace App; class Unchecked extends \\Exception {} class Child extends Unchecked {} /** @throws Child */ function customLeaf(): void {} ");
    source.insert(
        caller.clone(),
        "<?php namespace App; function customCaller(): void { customLeaf(); }",
    );
    assert_eq!(unhandled(&db, &caller, &options).len(), 1);
    options.unchecked_exceptions = Some(vec!["\\App\\Unchecked".into()]);
    assert!(unhandled(&db, &caller, &options).is_empty());
    options.unchecked_exceptions = Some(Vec::new());
    assert_eq!(unhandled(&db, &caller, &options).len(), 1);
}
