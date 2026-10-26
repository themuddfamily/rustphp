#[cfg(feature = "python")]
use rustphp_analysis::inspections::{inspect, InspectionOptions};
#[cfg(feature = "python")]
use rustphp_semantic::db::Analysis;
use std::path::Path;

#[cfg(feature = "python")]
#[test]
fn opted_in_python_inspections_find_redeclaration() {
    let db = Analysis::for_project(Path::new("/project"));
    let id = db.set_file_text(
        Path::new("/project/model.py"),
        "def service():\n    pass\ndef service():\n    pass\n",
    );
    let file = db.file(id).unwrap();
    let problems = inspect(&db, &file, &InspectionOptions::default());
    assert!(problems
        .iter()
        .any(|p| p.diagnostic.code == "PyRedeclaration"));
}

#[cfg(not(feature = "python"))]
#[test]
fn php_only_keeps_shared_quick_fixes_without_python_analysis() {
    use rustphp_analysis::inspections::{Problem, QuickFix};
    use rustphp_core::{Diagnostic, Severity, TextRange, TextSize};

    let range = TextRange::empty(TextSize::new(0));
    let problem = Problem {
        diagnostic: Diagnostic::new(range, Severity::Warning, "PhpFixture", "PHP warning"),
        fixes: vec![QuickFix {
            title: "Replace expression".into(),
            edits: vec![(range, "replacement".into())],
        }],
    };
    assert_eq!(problem.primary_fix().unwrap().edits[0].1, "replacement");
}

#[test]
fn native_php_inspections_remain_available() {
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::sync::Arc;

    let path = Path::new("/project/model.php");
    let source = MemorySource::new();
    source.insert(path, "<?php function service(): void { echo $missing; }\n");
    let db = PhpDb::new(Arc::new(source));
    let problems = rustphp_analysis::php::inspect(&db, path);
    assert!(problems
        .iter()
        .any(|p| { p.diagnostic.code == rustphp_analysis::php::registry::UNDEFINED_VARIABLE }));
}
