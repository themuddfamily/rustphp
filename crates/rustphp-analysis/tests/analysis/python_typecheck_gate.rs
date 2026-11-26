#[cfg(feature = "python")]
use rustphp_analysis::inspections::{inspect, InspectionOptions};
#[cfg(feature = "python")]
use rustphp_semantic::db::Analysis;
use std::path::Path;

#[cfg(feature = "python")]
fn python_call_diagnostics() -> Vec<String> {
    let db = Analysis::for_project(Path::new("/project"));
    let id = db.set_file_text(
        Path::new("/project/calls.py"),
        "def consume(required: int) -> None:\n    pass\nconsume()\n",
    );
    let file = db.file(id).unwrap();
    inspect(&db, &file, &InspectionOptions::default())
        .into_iter()
        .map(|p| p.diagnostic.code.to_string())
        .collect()
}

#[cfg(feature = "python")]
#[test]
fn opted_in_python_argument_inspection_runs() {
    assert!(python_call_diagnostics()
        .iter()
        .any(|code| code == "PyArgumentList"));
}

#[cfg(not(feature = "python"))]
#[test]
fn php_only_keeps_shared_problem_and_fix_contract() {
    let fix = rustphp_analysis::inspections::QuickFix {
        title: "Replace argument".into(),
        edits: vec![],
    };
    assert!(!fix.is_suppression());
}

#[test]
fn native_php_type_inspection_remains_available() {
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::sync::Arc;

    let path = Path::new("/project/calls.php");
    let source = MemorySource::new();
    source.insert(
        path,
        "<?php function describe(string $name): void {} function calls(): void { describe([]); }",
    );
    let db = PhpDb::new(Arc::new(source));
    let problems = rustphp_analysis::php::inspect(&db, path);
    assert!(problems
        .iter()
        .any(|p| { p.diagnostic.code == "PhpArgumentTypeMismatchInspection" }));
}
