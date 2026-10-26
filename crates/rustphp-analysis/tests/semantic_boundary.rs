//! Compile-level contract for analysis with and without the Python frontend.
use rustphp_analysis::file_analysis::{self, DictionaryActionPolicy};
use rustphp_analysis::inspections::{Problem, QuickFix};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};

#[test]
fn shared_fixes_and_native_php_inspections_work_in_both_modes() {
    let fix = QuickFix {
        title: "Replace value".into(),
        edits: vec![],
    };
    assert!(!fix.is_suppression());
    let _: Vec<Problem> =
        file_analysis::spelling_problems(&[], DictionaryActionPolicy::ReplacementsOnly);

    let path = Path::new("/project/boundary.php");
    let source = MemorySource::new();
    source.insert(path, "<?php function f(): void { echo $missing; }\n");
    let db = PhpDb::new(Arc::new(source));
    assert!(rustphp_analysis::php::inspect(&db, path)
        .iter()
        .any(|problem| problem.diagnostic.code
            == rustphp_analysis::php::registry::UNDEFINED_VARIABLE));
}

#[cfg(feature = "python")]
#[test]
fn python_analysis_remains_available_when_opted_in() {
    use rustphp_analysis::inspections::{inspect, InspectionOptions};
    use rustphp_semantic::Analysis;

    let db = Analysis::for_project(Path::new("/project"));
    let id = db.set_file_text(
        Path::new("/project/boundary.py"),
        "def f():\n    missing = 1\n",
    );
    let file = db.file(id).expect("Python semantic file");
    assert!(inspect(&db, &file, &InspectionOptions::default())
        .iter()
        .any(|problem| problem.diagnostic.code == "PyUnusedLocal"));
}
