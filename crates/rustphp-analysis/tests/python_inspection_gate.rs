use rustphp_analysis::inspections::{inspect, InspectionOptions};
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
fn php_only_build_does_not_report_python_smells_as_valid_code() {
    let db = Analysis::for_project(Path::new("/project"));
    let id = db.set_file_text(
        Path::new("/project/model.py"),
        "def service():\n    pass\ndef service():\n    pass\n",
    );
    let file = db.file(id).unwrap();
    let problems = inspect(&db, &file, &InspectionOptions::default());
    assert!(!problems
        .iter()
        .any(|p| p.diagnostic.code == "PyRedeclaration"));
    // This crate's Python dev dependency may unify the syntax feature in
    // `cargo test --no-default-features`; the production PHP-only graph does not.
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
