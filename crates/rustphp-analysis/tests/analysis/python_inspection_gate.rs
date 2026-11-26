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

/// Codes registered only by Python inspection passes.
const PYTHON_REGISTRY_IDS: &[&str] = &[
    "PyUnusedImports",
    "PyTypeChecker",
    "PyPep8",
    "PEP8:E501",
    "PyPep8Naming",
    "PySecurityEval",
    "PyDjangoOrmLookup",
    "PytestUnknownFixture",
    "PyPackageRequirements",
    "PyRegex",
    "PySyntaxError",
    "DjangoTemplate",
    "JinjaTemplate",
    "NamespacePackage",
    "TemplateSyntax",
];

/// Language-neutral document and proofreading metadata kept in both modes.
const SHARED_REGISTRY_IDS: &[&str] = &[
    "syntax",
    "SpellCheckingInspection",
    "Grammar",
    "StructuralSearchInspection",
    "JsonSchema",
    "JsonSchemaNonFinite",
    "YamlSchema",
    "TomlSchema",
    "Dockerfile",
    "EditorConfig",
    "HttpClient",
    "TodoComment",
];

#[test]
fn python_registry_metadata_follows_feature_flag() {
    use rustphp_analysis::inspections::infrastructure;

    for id in PYTHON_REGISTRY_IDS {
        assert_eq!(
            infrastructure::inspection(id).is_some(),
            cfg!(feature = "python"),
            "{id}"
        );
    }
    for id in SHARED_REGISTRY_IDS {
        assert!(infrastructure::inspection(id).is_some(), "{id}");
    }
    assert!(
        infrastructure::inspection(rustphp_analysis::php::registry::UNDEFINED_VARIABLE).is_some()
    );
    let registry: Vec<_> = infrastructure::REGISTRY.iter().collect();
    assert_eq!(
        registry
            .iter()
            .map(|entry| entry.id)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        registry.len(),
        "registry ids must stay unique"
    );
}

#[cfg(not(feature = "python"))]
#[test]
fn php_only_registry_has_no_python_groups_or_codes() {
    use rustphp_analysis::inspections::infrastructure;

    let python: Vec<_> = infrastructure::all()
        .filter(|entry| {
            matches!(entry.group, "Python" | "Python Security" | "Type checking")
                || entry.id.starts_with("Py")
                || entry.id.starts_with("PEP8:")
        })
        .map(|entry| entry.id)
        .collect();
    assert!(python.is_empty(), "{python:?}");
    assert!(infrastructure::inspection("PEP8:E999").is_none());
    assert_eq!(infrastructure::REGISTRY.len(), 23);
}

#[test]
fn syntax_and_pep8_code_equivalence_exists_only_with_python() {
    use rustphp_analysis::inspections::infrastructure::{canonical_id, matches_inspection};
    let python = cfg!(feature = "python");
    assert_eq!(canonical_id("syntax") == "PySyntaxError", python);
    assert_eq!(canonical_id("PEP8:E501") == "PyPep8", python);
    assert_eq!(matches_inspection("PyPep8", "PEP8:E501"), python);
    assert_eq!(matches_inspection("PySyntaxError", "syntax"), python);
    assert!(matches_inspection("syntax", "syntax"));
    assert!(matches_inspection("*", "PhpUndefinedVariable"));
    assert!(!matches_inspection("PEP8:E225", "PEP8:E501"));
    assert_eq!(canonical_id("PhpUndefinedVariable"), "PhpUndefinedVariable");
}
