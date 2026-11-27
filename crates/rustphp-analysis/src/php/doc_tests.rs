//! Cross-file PHPDoc propagation fixtures; no filesystem index or PHP runtime.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustphp_core::test_paths::abs;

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
        abs("/runtime/stubs/Exceptions.php"),
        "<?php class Exception {} class RuntimeException extends Exception {}",
    );
    source.insert(abs("/project/src/source.php"), SOURCE);
    let caller = abs("/project/app/caller.php");
    source.insert(caller.clone(), CALLER);
    let db = PhpDb::new(source.clone());
    let options = Options {
        composer: ComposerFacts::parse(&abs("/project"), "{}").map(Arc::new),
        ..Default::default()
    };
    (source, db, caller, options)
}

fn method_project() -> (Arc<MemorySource>, PhpDb, PathBuf, Options) {
    let (source, db, caller, options) = project();
    source.insert(abs("/project/src/Worker.php"), METHODS);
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
        composer: ComposerFacts::parse(&abs("/other"), "{}").map(Arc::new),
        ..Default::default()
    };
    assert!(unhandled(&db, &caller, &wrong_root).is_empty());
    let psr_root = Options {
        root_prefixes: vec![(String::new(), abs("/project"))],
        ..Default::default()
    };
    assert_eq!(unhandled(&db, &caller, &psr_root).len(), 1);

    source.insert(abs("/project/src/duplicate.php"), DUPLICATE);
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
    source.insert(abs("/project/src/SecondWorker.php"), METHODS);
    assert!(unhandled(&db, &caller, &options).is_empty());

    let (source, db, caller, options) = method_project();
    source.insert(
        abs("/project/vendor/Worker.php"),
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
    source.insert(abs("/project/src/global.php"), GLOBAL);
    assert!(unhandled(&db, &caller, &options).is_empty());

    let (source, db, caller, options) = project();
    source.insert(abs("/project/vendor/vendor.php"), VENDOR);
    let vendor = "<?php namespace App; function run(): void { \\Vendor\\dangerous(); }";
    source.insert(caller.clone(), vendor);
    assert!(unhandled(&db, &caller, &options).is_empty());
    let vendor_caller = abs("/project/vendor/caller.php");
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
    source.insert(abs("/runtime/Exceptions.php"), "<?php interface Throwable {} class Exception implements Throwable {} class Error implements Throwable {} class RuntimeException extends Exception {}");
    let path = abs("/project/src/policy.php");
    source.insert(path.clone(), text);
    let db = PhpDb::new(source);
    let mut options = Options {
        composer: ComposerFacts::parse(&abs("/project"), "{}").map(Arc::new),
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
    source.insert(abs("/project/src/unchecked.php"), "<?php namespace App; class Unchecked extends \\Exception {} class Child extends Unchecked {} /** @throws Child */ function customLeaf(): void {} ");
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

const GRAPH_CONTRACTS: &str = include_str!("../../tests/fixtures/phpdoc-graph/contracts.php");
const GRAPH_BRIDGE: &str = include_str!("../../tests/fixtures/phpdoc-graph/bridge.php");
const GRAPH_CALLER: &str = include_str!("../../tests/fixtures/phpdoc-graph/caller.php");

fn graph_project() -> (Arc<MemorySource>, PhpDb, PathBuf, Options) {
    let source = Arc::new(MemorySource::new());
    source.insert(abs("/runtime/stubs.php"), "<?php interface Throwable {} class Exception implements Throwable {} class Error implements Throwable {} class RuntimeException extends Exception {}");
    source.insert(abs("/project/src/contracts.php"), GRAPH_CONTRACTS);
    source.insert(abs("/project/lib/bridge.php"), GRAPH_BRIDGE);
    let caller = abs("/project/app/caller.php");
    source.insert(caller.clone(), GRAPH_CALLER);
    let db = PhpDb::new(source.clone());
    let options = Options {
        composer: ComposerFacts::parse(&abs("/project"), "{}").map(Arc::new),
        ..Default::default()
    };
    (source, db, caller, options)
}

#[test]
fn graph_resolves_inherited_static_lexical_trait_and_constructor_contracts() {
    let (_source, db, caller, options) = graph_project();
    let problems = unhandled(&db, &caller, &options);
    let calls: Vec<_> = problems
        .iter()
        .map(|problem| {
            let range = problem.diagnostic.range;
            &GRAPH_CALLER[usize::from(range.start())..usize::from(range.end())]
        })
        .collect();
    assert_eq!(
        calls,
        vec![
            "dispatch()",
            "\\Pipeline\\cycleA()",
            "$inherited->load()",
            "$fixed->stable()",
            "\\Domain\\Base::boot()",
            "\\Domain\\FinalChild::boot()",
            "\\Domain\\UsesTrait::shared()",
            "new \\Domain\\Constructed()",
            "parent::protectedLoad()",
            "self::boot()",
            "static::boot()",
        ],
        "{problems:?}"
    );
    assert!(problems
        .iter()
        .all(|problem| problem.diagnostic.message.contains("Checked")));
    let fixed = rustphp_refactor::php::apply_edits(GRAPH_CALLER, &problems[0].fixes[0].edits);
    assert!(fixed.contains("@throws \\Domain\\Checked"));
    assert!(rustphp_syntax::php::parse(&fixed).errors().is_empty());
}

#[test]
fn graph_crosses_many_files_and_old_depth_limit_with_path_scoped_cycles() {
    let (source, db, caller, options) = graph_project();
    for file in 0..4 {
        let mut text = "<?php namespace Deep;\n".to_string();
        for number in file * 4..file * 4 + 4 {
            if number == 0 {
                text.push_str("/** @throws \\Domain\\Checked */ function hop0(): void {}\n");
            } else {
                text.push_str(&format!(
                    "function hop{number}(): void {{ hop{}(); }}\n",
                    number - 1
                ));
            }
        }
        source.insert(abs(&format!("/project/deep/part{file}.php")), &text);
    }
    source.insert(
        caller.clone(),
        "<?php namespace Deep; function outer(): void { hop15(); }",
    );
    let problems = unhandled(&db, &caller, &options);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].diagnostic.message.contains("Checked"));
    // The SCC seed must reach either entry regardless of which call is expanded first.
    source.insert(caller.clone(), "<?php function firstEntry(): void { \\Pipeline\\cycleA(); } function secondEntry(): void { \\Pipeline\\cycleB(); }");
    assert_eq!(unhandled(&db, &caller, &options).len(), 2);
    source.insert(
        abs("/project/lib/bridge.php"),
        &GRAPH_BRIDGE.replace("cycleA(); second();", "cycleA();"),
    );
    assert!(unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn graph_respects_nested_catches_error_hierarchy_and_unchecked_policy() {
    let (source, db, caller, mut options) = graph_project();
    source.insert(caller.clone(), "<?php function caught(): void { \\Pipeline\\caught(); } function error(): void { \\Pipeline\\exceptionDoesNotCatchError(); } function throwable(): void { \\Pipeline\\throwableCatchesError(); }");
    assert!(unhandled(&db, &caller, &options).is_empty());
    options.unchecked_exceptions = Some(Vec::new());
    let problems = unhandled(&db, &caller, &options);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems
        .iter()
        .any(|problem| problem.diagnostic.message.contains("RuntimeException")));
    assert!(problems
        .iter()
        .any(|problem| problem.diagnostic.message.contains("Error")));
    options.unchecked_exceptions =
        Some(vec!["\\Domain\\Checked".into(), "RuntimeException".into()]);
    let problems = unhandled(&db, &caller, &options);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].diagnostic.message.contains("Error"));
}

#[test]
fn graph_ownership_duplicate_ancestors_and_trait_conflicts_fail_closed() {
    let (source, db, caller, mut options) = graph_project();
    source.insert(
        caller.clone(),
        "<?php function caller(): void { \\Pipeline\\second(); }",
    );
    options.composer = ComposerFacts::parse(
        &abs("/project"),
        "{\"config\":{\"vendor-dir\":\"lib\"}}",
    )
    .map(Arc::new);
    assert!(unhandled(&db, &caller, &options).is_empty());
    options.composer = None;
    options.root_prefixes = vec![
        ("Client".into(), abs("/project/app")),
        ("Pipeline".into(), abs("/project/lib")),
        ("Domain".into(), abs("/project/src")),
    ];
    assert_eq!(unhandled(&db, &caller, &options).len(), 1);
    source.insert(abs("/project/src/duplicate.php"), "<?php namespace Domain; class Base { /** @throws Other */ public static function boot() {} }");
    source.insert(caller.clone(), "<?php function inherited(\\Domain\\FinalChild $worker): void { $worker->load(); \\Domain\\FinalChild::boot(); }");
    assert!(unhandled(&db, &caller, &options).is_empty());
    source.insert(abs("/project/src/conflict.php"), "<?php namespace Domain; trait One { /** @throws Checked */ public static function load() {} } trait Two { /** @throws Other */ public static function load() {} } final class Conflicted { use One, Two; }");
    source.insert(
        caller.clone(),
        "<?php function conflict(): void { \\Domain\\Conflicted::load(); }",
    );
    assert!(unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn graph_sees_overlay_edits_and_cancellation_without_cached_partial_contracts() {
    let (_source, db, caller, mut options) = graph_project();
    let token = rustphp_core::CancellationToken::new();
    token.cancel();
    options.cancellation = Some(token);
    assert!(unhandled(&db, &caller, &options).is_empty());
    options.cancellation = Some(rustphp_core::CancellationToken::new());
    assert!(!unhandled(&db, &caller, &options).is_empty());
    db.set_overlay(
        abs("/project/lib/bridge.php"),
        &GRAPH_BRIDGE.replace("importedLeaf();", ""),
    );
    let problems = unhandled(&db, &caller, &options);
    assert!(
        problems.iter().all(|problem| {
            let range = problem.diagnostic.range;
            let call = &GRAPH_CALLER[usize::from(range.start())..usize::from(range.end())];
            call != "dispatch()" && call != "\\Pipeline\\cycleA()"
        }),
        "{problems:?}"
    );
    db.remove_overlay(&abs("/project/lib/bridge.php"));
    assert!(unhandled(&db, &caller, &options).iter().any(|problem| {
        let range = problem.diagnostic.range;
        &GRAPH_CALLER[usize::from(range.start())..usize::from(range.end())] == "dispatch()"
    }));
}

#[test]
fn cancellation_during_cross_file_read_does_not_publish_partial_graph_findings() {
    use rustphp_semantic::php::db::PhpSource;
    struct CancellingSource {
        source: Arc<MemorySource>,
        token: rustphp_core::CancellationToken,
    }
    impl PhpSource for CancellingSource {
        fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
            self.source.class_files(fqn)
        }
        fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
            self.source.function_files(fqn)
        }
        fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
            self.source.constant_files(fqn)
        }
        fn read(&self, path: &Path) -> Option<Arc<str>> {
            if path == &abs("/project/lib/bridge.php") {
                self.token.cancel();
            }
            self.source.read(path)
        }
    }
    let (source, _db, caller, mut options) = graph_project();
    let token = rustphp_core::CancellationToken::new();
    options.cancellation = Some(token.clone());
    let db = PhpDb::new(Arc::new(CancellingSource {
        source: source.clone(),
        token: token.clone(),
    }));
    assert!(unhandled(&db, &caller, &options).is_empty());
    assert!(token.is_cancelled());
    // A new task on the same contents must still discover the complete graph.
    options.cancellation = Some(rustphp_core::CancellationToken::new());
    let db = PhpDb::new(source);
    assert!(!unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn declaration_graph_file_budget_fails_closed_without_a_depth_guess() {
    let (source, db, caller, mut options) = graph_project();
    options.throws_depth = Some(64);
    for number in 0..40 {
        let text = if number == 0 {
            "<?php namespace Bounded; /** @throws \\Domain\\Checked */ function edge0() {}".into()
        } else {
            format!(
                "<?php namespace Bounded; function edge{number}() {{ edge{}(); }}",
                number - 1
            )
        };
        source.insert(abs(&format!("/project/chain/edge{number}.php")), &text);
    }
    source.insert(
        caller.clone(),
        "<?php namespace Bounded; function caller() { edge39(); }",
    );
    // The source set exceeds the explicit file budget. Unvisited declarations
    // contribute no invented exceptions and the task still terminates.
    assert!(unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn configurable_depth_counts_call_edges_and_zero_retains_only_direct_throw_checks() {
    let (source, db, caller, mut options) = graph_project();
    let text = include_str!("../../tests/fixtures/phpdoc-depth/call_tree.php");
    source.insert(caller.clone(), text);
    for (depth, expected) in [
        (0, vec!["Checked"]),
        (1, vec!["leaf()", "Checked"]),
        (2, vec!["leaf()", "one()", "Checked"]),
        (3, vec!["leaf()", "one()", "two()", "Checked"]),
        (16, vec!["leaf()", "one()", "two()", "Checked"]),
    ] {
        options.throws_depth = Some(depth);
        let problems = unhandled(&db, &caller, &options);
        let calls: Vec<_> = problems
            .iter()
            .map(|problem| {
                let range = problem.diagnostic.range;
                &text[usize::from(range.start())..usize::from(range.end())]
            })
            .collect();
        assert_eq!(calls, expected, "depth={depth}, {problems:?}");
    }
    // This same-file order populates summaries at different remaining depths;
    // two's deeper summary must never leak into three's shallower call budget.
    options.throws_depth = Some(2);
    assert_eq!(unhandled(&db, &caller, &options).len(), 3);
    options.throws_depth = Some(u32::MAX);
    assert_eq!(options.exception_call_depth(), 64);
    assert_eq!(unhandled(&db, &caller, &options).len(), 4);
    options.throws_depth = None;
    assert_eq!(options.exception_call_depth(), 16);
}

#[test]
fn depth_budget_is_consistent_across_files_and_seeded_cycles() {
    let (source, db, caller, mut options) = graph_project();
    source.insert(
        caller.clone(),
        "<?php function outer(): void { \\Pipeline\\cycleA(); }",
    );
    for (depth, expected) in [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 1)] {
        options.throws_depth = Some(depth);
        assert_eq!(
            unhandled(&db, &caller, &options).len(),
            expected,
            "depth={depth}"
        );
    }
    // outer -> cycleA -> cycleB -> second -> first -> leaf is five edges.
    options.unchecked_exceptions = Some(vec!["Domain\\Checked".into(), "RuntimeException".into()]);
    assert!(unhandled(&db, &caller, &options).is_empty());
}

const RAW_CALLEES: &str = include_str!("../../tests/fixtures/phpdoc-direct-callee/raw.php");
const RAW_BRIDGE: &str = include_str!("../../tests/fixtures/phpdoc-direct-callee/bridge.php");

fn raw_project(caller_text: &str) -> (Arc<MemorySource>, PhpDb, PathBuf, Options) {
    let (source, db, caller, options) = graph_project();
    source.insert(abs("/project/src/raw.php"), RAW_CALLEES);
    source.insert(abs("/project/lib/raw_bridge.php"), RAW_BRIDGE);
    source.insert(caller.clone(), caller_text);
    (source, db, caller, options)
}

#[test]
fn undocumented_callee_throws_seed_at_depth_one_and_nested_calls_cost_another_edge() {
    let text =
        "<?php function immediate() { \\Raw\\raw(); } function nested() { \\Bridge\\middle(); }";
    let (_source, db, caller, mut options) = raw_project(text);
    options.throws_depth = Some(0);
    assert!(unhandled(&db, &caller, &options).is_empty());
    options.throws_depth = Some(1);
    let direct = unhandled(&db, &caller, &options);
    assert_eq!(direct.len(), 1, "{direct:?}");
    assert_eq!(
        usize::from(direct[0].diagnostic.range.start()),
        text.find("\\Raw\\raw()").unwrap()
    );
    options.throws_depth = Some(2);
    let nested = unhandled(&db, &caller, &options);
    assert_eq!(nested.len(), 2, "{nested:?}");
    assert!(nested
        .iter()
        .all(|problem| problem.diagnostic.message.contains("Checked")));
    let fixed = rustphp_refactor::php::apply_edits(text, &nested[1].fixes[0].edits);
    assert!(fixed.contains("@throws \\Raw\\Checked"));
    assert!(rustphp_syntax::php::parse(&fixed).errors().is_empty());
}

#[test]
fn body_catches_suppress_raw_seeds_but_not_documented_contracts_or_error_subtypes() {
    let text = "<?php function caughtRaw() { \\Raw\\caught(); } function caughtEdge() { \\Bridge\\caughtMiddle(); } function declaredContract() { \\Raw\\contractCaught(); } function unchecked() { \\Raw\\unchecked(); } function error() { \\Bridge\\errorNotCaughtByException(); }";
    let (_source, db, caller, mut options) = raw_project(text);
    let defaults = unhandled(&db, &caller, &options);
    assert_eq!(defaults.len(), 1, "{defaults:?}");
    assert_eq!(
        usize::from(defaults[0].diagnostic.range.start()),
        text.find("\\Raw\\contractCaught()").unwrap()
    );
    options.unchecked_exceptions = Some(Vec::new());
    let checked = unhandled(&db, &caller, &options);
    assert_eq!(checked.len(), 3, "{checked:?}");
    assert!(checked
        .iter()
        .any(|problem| problem.diagnostic.message.contains("RuntimeException")));
    assert!(checked
        .iter()
        .any(|problem| problem.diagnostic.message.contains("Error")));
    options.unchecked_exceptions = Some(vec![
        "Raw\\Checked".into(),
        "Error".into(),
        "RuntimeException".into(),
    ]);
    assert!(unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn raw_throw_seeds_flow_through_cycles_inherited_and_static_known_dispatch() {
    let text = "<?php function fromA() { \\Raw\\cycleA(); } function fromB() { \\Raw\\cycleB(); } function inherited(\\Raw\\Worker $worker) { $worker->inherited(); } function fixedStatic() { \\Raw\\Worker::load(); }";
    let (_source, db, caller, mut options) = raw_project(text);
    options.throws_depth = Some(1);
    assert_eq!(unhandled(&db, &caller, &options).len(), 3);
    options.throws_depth = Some(2);
    let problems = unhandled(&db, &caller, &options);
    assert_eq!(problems.len(), 4, "{problems:?}");
    assert!(problems
        .iter()
        .all(|problem| problem.diagnostic.message.contains("Checked")));
}

#[test]
fn nested_closures_unknown_dynamic_and_non_throwable_expressions_do_not_seed_callees() {
    let text = "<?php function caller() { \\Raw\\closures(); \\Raw\\unknown(); \\Raw\\dynamic('Missing'); \\Raw\\variable(new \\Raw\\Checked()); \\Raw\\invalid(); }";
    let (_source, db, caller, options) = raw_project(text);
    assert!(unhandled(&db, &caller, &options).is_empty());
    // Merely constructing closure/arrow values does not throw in their owner.
    let text = "<?php class Checked extends \\Exception {} function owner() { $a = function () { throw new Checked(); }; $b = fn () => throw new Checked(); }";
    db.set_overlay(caller.clone(), text);
    assert!(unhandled(&db, &caller, &options).is_empty());
}

#[test]
fn undocumented_seed_overlays_and_project_ownership_remain_snapshot_scoped() {
    let text = "<?php function caller() { \\Raw\\raw(); }";
    let (source, db, caller, mut options) = raw_project(text);
    assert_eq!(unhandled(&db, &caller, &options).len(), 1);
    db.set_overlay(
        abs("/project/src/raw.php"),
        &RAW_CALLEES.replace("throw (new Checked());", ""),
    );
    assert!(unhandled(&db, &caller, &options).is_empty());
    db.remove_overlay(&abs("/project/src/raw.php"));
    assert_eq!(unhandled(&db, &caller, &options).len(), 1);
    options.composer = None;
    assert!(unhandled(&db, &caller, &options).is_empty());
    source.insert(
        caller.clone(),
        "<?php function direct() { throw new \\Raw\\Checked(); }",
    );
    options.throws_depth = Some(0);
    assert_eq!(unhandled(&db, &caller, &options).len(), 1);
}
