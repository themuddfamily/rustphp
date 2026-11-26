//! Feature-boundary contract: Python passes opt in; PHP and shared APIs do not.
use rustphp_analysis::inspections::{self, framework_tools};
#[cfg(feature = "python")]
use rustphp_analysis::inspections::{inspect, InspectionOptions};
#[cfg(feature = "python")]
use rustphp_semantic::db::Analysis;
use std::path::Path;

#[cfg(feature = "python")]
const PYTHON_ONLY: &[&str] = &[
    "PyUnboundLocalVariable",
    "PyPep8Naming",
    "PySecurityHardcodedSecret",
    "PEP8:W291",
];

#[cfg(feature = "python")]
#[test]
fn core_python_passes_follow_feature_flag() {
    let db = Analysis::for_project(Path::new("/project"));
    let id = db.set_file_text(
        Path::new("/project/model.py"),
        "api_key = 'real-password-value'\ndef BadName():\n    print(value)\n    value = 1  \n",
    );
    let file = db.file(id).unwrap();
    let problems = inspect(&db, &file, &InspectionOptions::default());
    for code in PYTHON_ONLY {
        assert_eq!(
            problems.iter().any(|p| p.diagnostic.code == *code),
            cfg!(feature = "python"),
            "{code}: {problems:?}"
        );
    }
}

#[test]
fn python_package_document_checks_follow_feature_flag() {
    for (source, path, code) in [
        (
            "example==1\nexample==2\n",
            "/project/requirements.txt",
            "PyRequirementConflict",
        ),
        (
            "[project]\nversion = '1.0'\n",
            "/project/pyproject.toml",
            "PyProjectSchema",
        ),
    ] {
        let problems = framework_tools::documents::inspect(source, Path::new(path));
        assert_eq!(
            problems.iter().any(|p| p.diagnostic.code == code),
            cfg!(feature = "python"),
            "{code}: {problems:?}"
        );
    }
}

#[test]
fn shared_framework_and_php_security_remain_available() {
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::sync::Arc;

    assert_eq!(inspections::RENAME_ELEMENT_FIX, "Rename element");
    let inputs = framework_tools::Inputs::default();
    let document = framework_tools::documents::inspect_with_inputs(
        "{}",
        Path::new("/project/config.json"),
        &inputs,
    );
    assert!(document.iter().all(|p| !p.diagnostic.code.is_empty()));

    let path = Path::new("/project/model.php");
    let source = MemorySource::new();
    source.insert(
        path,
        "<?php $api_key = 'real-password-value'; $password_field = 'Password';\n",
    );
    let db = PhpDb::new(Arc::new(source));
    let problems = rustphp_analysis::php::inspect(&db, path);
    assert!(
        problems
            .iter()
            .any(|p| p.diagnostic.code == rustphp_analysis::php::registry::SECURITY_SECRET),
        "{problems:?}"
    );
    assert!(!problems
        .iter()
        .any(|p| p.diagnostic.message.contains("password_field")));
}
