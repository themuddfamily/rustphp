use super::*;
#[test]
fn empty_declarations_prefixes_replacements_and_overlay_removal_are_authoritative() {
    let source = Arc::new(MemorySource::new());
    source.insert("/p/empty.php", "<?php namespace Acme\\Only;");
    source.insert("/p/global.php", "<?php namespace { }");
    let db = PhpDb::new(source.clone());
    assert_eq!(db.namespace_exists("\\ACME\\only"), Some(true));
    assert_eq!(db.namespace_exists("Acme"), Some(true));
    assert_eq!(db.namespace_exists(""), Some(true));
    assert_eq!(db.namespace_exists("Missing"), Some(false));
    db.set_overlay("/p/empty.php", "<?php namespace Renamed\\Empty;");
    assert_eq!(db.namespace_exists("Acme"), Some(false));
    assert_eq!(db.namespace_exists("Renamed"), Some(true));
    db.set_overlay("/p/new.php", "<?php namespace Acme\\Extra;");
    assert_eq!(db.namespace_exists("Acme"), Some(true));
    db.remove_overlay(Path::new("/p/new.php"));
    assert_eq!(db.namespace_exists("Acme"), Some(false));
    db.remove_overlay(Path::new("/p/empty.php"));
    assert_eq!(db.namespace_exists("Acme"), Some(true));
    assert_eq!(db.namespace_exists("Renamed"), Some(false));
    source.insert("/p/empty.php", "<?php namespace Updated;");
    assert_eq!(db.namespace_exists("Acme"), Some(false));
    assert_eq!(db.namespace_exists("Updated"), Some(true));
}
struct Partial;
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
        None
    }
}
#[test]
fn custom_sources_default_unknown_and_untrusted_wrapper_delegates_known_inventory() {
    let db = PhpDb::new(Arc::new(Partial));
    assert_eq!(db.namespace_exists("Missing"), None);
    db.set_overlay("/p/new.php", "<?php namespace Proven\\Child;");
    assert_eq!(db.namespace_exists("Proven"), Some(true));
    assert_eq!(db.namespace_exists("Missing"), None);
    let source = Arc::new(MemorySource::new());
    source.insert("/p/ns.php", "<?php namespace Empty;");
    let wrapped = PhpDb::new(Arc::new(WithoutMeta(source)));
    assert_eq!(wrapped.namespace_exists("Empty"), Some(true));
    assert_eq!(wrapped.namespace_exists("Missing"), Some(false));
}
#[test]
fn incomplete_editor_or_memory_files_cannot_prove_negative_namespaces() {
    let source = Arc::new(MemorySource::new());
    source.insert("/p/ns.php", "<?php namespace Old;");
    let db = PhpDb::new(source.clone());
    db.set_overlay("/p/ns.php", "<?php namespace New\\");
    assert_eq!(db.namespace_exists("DefinitelyMissing"), None);
    db.remove_overlay(Path::new("/p/ns.php"));
    assert_eq!(db.namespace_exists("DefinitelyMissing"), Some(false));
    source.insert("/p/broken.php", "<?php function (");
    assert_eq!(db.namespace_exists("Old"), Some(true));
    assert_eq!(db.namespace_exists("DefinitelyMissing"), None);
    db.set_overlay("/p/ns.php", "<?php namespace Moved;");
    assert_eq!(db.namespace_exists("Old"), None);
}
#[test]
fn index_source_answers_namespace_only_files_without_reading_their_disk_paths() {
    let mut index = rustphp_index::php::PhpIndex::default();
    index.insert(
        "/not/on/disk.php".into(),
        rustphp_index::php::PhpOrigin::Project,
        rustphp_index::php::parse_scan("<?php namespace Declared\\Empty;"),
    );
    let db = PhpDb::new(Arc::new(IndexSource {
        index: Arc::new(index),
        filter: Default::default(),
    }));
    assert_eq!(db.namespace_exists("Declared\\Empty"), Some(true));
    assert_eq!(db.namespace_exists("Declared"), Some(true));
    assert_eq!(db.namespace_exists("Other"), Some(false));
    db.set_overlay("/not/on/disk.php", "<?php namespace Moved;");
    assert_eq!(db.namespace_exists("Declared"), Some(false));
    assert_eq!(db.namespace_exists("Moved"), Some(true));
}

/// Returning to a recent overlay text (typing then deleting, undo) reuses
/// its parse and model; the overlay's facts and classes follow the text.
#[test]
fn a_recent_overlay_text_reuses_its_parse_and_model() {
    let source = Arc::new(MemorySource::new());
    let db = PhpDb::new(source);
    let path = Path::new("/p/script.php");
    let text = "<?php\nnamespace App;\nclass First {}\n$a = 1;\n";
    db.set_overlay(path, text);
    let model = db.file_model(path).unwrap();
    let parse = db.parse(path).unwrap();
    db.set_overlay(path, &format!("{text}class Second {{}}\n"));
    assert!(db.class("App\\Second").is_some());
    assert!(!Arc::ptr_eq(&model, &db.file_model(path).unwrap()));
    db.set_overlay(path, text);
    assert!(
        Arc::ptr_eq(&model, &db.file_model(path).unwrap()),
        "model rebuilt"
    );
    assert_eq!(db.parse(path).unwrap().green(), parse.green());
    assert!(db.class("App\\First").is_some());
    assert!(db.class("App\\Second").is_none());
    assert_eq!(db.namespace_exists("App"), Some(true));
    // Another file's identical text is not reused for this one.
    db.set_overlay(Path::new("/p/other.php"), text);
    assert!(!Arc::ptr_eq(
        &model,
        &db.file_model(Path::new("/p/other.php")).unwrap()
    ));
}

/// Listing index symbols stops once `limit` project entries are found; the
/// result is the full listing's first `limit` entries by scope.
#[test]
fn index_symbols_stop_early_with_the_full_listings_prefix() {
    use rustphp_index::php::{parse_scan, PhpIndex, PhpOrigin};
    let mut index = PhpIndex::default();
    // Stubs and libraries interleaved with project files, duplicates too.
    for i in 0..40 {
        let origin = match i % 4 {
            0 => PhpOrigin::Stub("standard".into()),
            1 => PhpOrigin::Vendor("acme/lib".into()),
            _ => PhpOrigin::Project,
        };
        index.insert(
            format!("/p/f{i}.php").into(),
            origin,
            parse_scan(&format!(
                "<?php class C{i} {{}} function f{i}() {{}} class Shared {{}} const K{} = 1;",
                i % 7
            )),
        );
    }
    let source = IndexSource {
        index: Arc::new(index),
        filter: Default::default(),
    };
    for first in ["", "c", "f", "K", "x"] {
        let all = source.symbols(first, usize::MAX);
        for limit in [0, 1, 5, 17, 30, 60, 1000] {
            let mut expected = all.clone();
            expected.truncate(limit);
            assert_eq!(source.symbols(first, limit), expected, "{first:?} {limit}");
        }
    }
}
