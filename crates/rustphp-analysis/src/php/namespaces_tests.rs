use super::*;
use rustphp_semantic::php::{MemorySource, PhpSource};
use std::path::PathBuf;
fn missing(source: &str, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let files = Arc::new(MemorySource::new());
    files.insert("/p/main.php", source);
    for (path, text) in extra {
        files.insert(*path, text)
    }
    let db = PhpDb::new(files);
    inspect(&db, Path::new("/p/main.php"))
        .into_iter()
        .filter(|p| p.diagnostic.code == UNDEFINED_NAMESPACE)
        .map(|p| (source[p.diagnostic.range].to_string(), p.diagnostic.message))
        .collect()
}
#[test]
fn reports_reference_prefixes_not_namespace_declarations_or_missing_class_leaf() {
    let source="<?php namespace Newly\\Declared { new \\NoSuch\\Thing; new \\Existing\\MissingClass; new \\RootClass; }";
    let found = missing(source, &[("/p/empty.php", "<?php namespace Existing;")]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "NoSuch");
    assert!(found[0].1.contains("NoSuch"));
}
#[test]
fn aliases_group_imports_and_function_constant_prefixes_use_native_name_resolution() {
    let source="<?php namespace App; use Known as K; use Known\\{Thing, Missing\\Other}; use function AbsentFunctions\\helper; use const AbsentConstants\\VALUE; new K\\Missing\\Thing; K\\Missing\\run(); echo K\\Missing\\VALUE;";
    let found = missing(
        source,
        &[("/p/ns.php", "<?php namespace Known; class Thing {}")],
    );
    let highlighted: Vec<_> = found.iter().map(|(range, _)| range.as_str()).collect();
    assert_eq!(
        highlighted,
        [
            "Missing",
            "AbsentFunctions",
            "AbsentConstants",
            "K\\Missing",
            "K\\Missing",
            "K\\Missing"
        ]
    );
    assert!(found
        .iter()
        .skip(3)
        .all(|(_, m)| m.contains("Known\\Missing")));
}
#[test]
fn missing_group_prefix_is_reported_once_and_group_names_do_not_become_declarations() {
    let found = missing(
        "<?php use Unknown\\Group\\{Thing, Sub\\Other, function run, const VALUE};",
        &[],
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "Unknown\\Group");
}
#[test]
fn closures_relative_names_absolute_functions_and_empty_declared_namespaces_work() {
    let source="<?php namespace App { $f = function () { new namespace\\Missing\\Thing; \\UnknownCalls\\run(); echo \\UnknownConstants\\VALUE; new \\EmptySpace\\Thing; }; $g = fn() => new namespace\\Missing\\Other; }";
    let found = missing(source, &[("/p/empty.php", "<?php namespace EmptySpace;")]);
    let highlighted: Vec<_> = found.iter().map(|(r, _)| r.as_str()).collect();
    assert_eq!(
        highlighted,
        ["Missing", "UnknownCalls", "UnknownConstants", "Missing"]
    );
}
struct Partial {
    text: Arc<str>,
}
impl PhpSource for Partial {
    fn class_files(&self, _: &str) -> Vec<PathBuf> {
        vec![]
    }
    fn function_files(&self, _: &str) -> Vec<PathBuf> {
        vec![]
    }
    fn constant_files(&self, _: &str) -> Vec<PathBuf> {
        vec![]
    }
    fn read(&self, _: &Path) -> Option<Arc<str>> {
        Some(self.text.clone())
    }
}
#[test]
fn partial_custom_sources_do_not_report_guessed_absence() {
    let source = "<?php new \\Missing\\Thing;";
    let db = PhpDb::new(Arc::new(Partial {
        text: Arc::from(source),
    }));
    assert!(inspect(&db, Path::new("/partial.php"))
        .iter()
        .all(|p| p.diagnostic.code != UNDEFINED_NAMESPACE));
}
#[test]
fn overlays_add_remove_and_restore_namespace_only_evidence() {
    let files = Arc::new(MemorySource::new());
    files.insert("/p/main.php", "<?php new \\Target\\Thing;");
    files.insert("/p/ns.php", "<?php namespace Target;");
    let db = PhpDb::new(files);
    let count = |db: &PhpDb| {
        inspect(db, Path::new("/p/main.php"))
            .iter()
            .filter(|p| p.diagnostic.code == UNDEFINED_NAMESPACE)
            .count()
    };
    assert_eq!(count(&db), 0);
    db.set_overlay("/p/ns.php", "<?php namespace Moved;");
    assert_eq!(count(&db), 1);
    db.set_overlay("/p/added.php", "<?php namespace Target\\Only;");
    assert_eq!(count(&db), 0);
    db.remove_overlay(Path::new("/p/added.php"));
    assert_eq!(count(&db), 1);
    db.remove_overlay(Path::new("/p/ns.php"));
    assert_eq!(count(&db), 0);
}

#[test]
fn qualified_unicode_prefix_ranges_keep_original_host_bytes() {
    let source = "<?php /* π */ new \\Café\\Missing\\Thing;";
    let found = missing(source, &[("/p/empty.php", "<?php namespace Café;")]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "Café\\Missing");
}
