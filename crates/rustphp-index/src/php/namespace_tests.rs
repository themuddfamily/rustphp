use super::*;
use crate::php::{parse_scan, ParserScanner};
#[test]
fn declaration_only_prefixes_casefold_and_replacement_survive_index_serialization() {
    let mut index = PhpIndex::default();
    index.insert(
        "/p/empty.php".into(),
        PhpOrigin::Project,
        parse_scan("<?php namespace Acme\\Empty;"),
    );
    let file = index.file(Path::new("/p/empty.php")).unwrap();
    assert!(file.symbols.is_empty());
    assert_eq!(file.namespaces, ["Acme\\Empty"]);
    let filter = PhpIndexFilter::default();
    assert_eq!(index.namespace_files("acme", &filter).len(), 1);
    assert_eq!(index.namespace_files("ACME\\EMPTY", &filter).len(), 1);
    assert!(index.namespace_files("Missing", &filter).is_empty());
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("index.gz");
    index.save(&cache).unwrap();
    let mut restored = PhpIndex::load(&cache).unwrap();
    assert_eq!(restored.namespace_files("Acme\\Empty", &filter).len(), 1);
    restored.insert(
        "/p/empty.php".into(),
        PhpOrigin::Project,
        parse_scan("<?php namespace NewOnly;"),
    );
    assert!(restored.namespace_files("Acme", &filter).is_empty());
    assert_eq!(restored.namespace_files("NewOnly", &filter).len(), 1);
}
#[test]
fn namespace_only_stub_files_follow_extension_policy_without_a_symbol_to_admit() {
    let mut index = PhpIndex::default();
    index.insert(
        "/stubs/json/namespace.php".into(),
        PhpOrigin::Stub("json".into()),
        parse_scan("<?php namespace JsonExtensionOnly;"),
    );
    let disabled = PhpIndexFilter {
        extensions: Some(BTreeSet::new()),
        language_level: Some((5, 6)),
    };
    assert!(index
        .namespace_files("JsonExtensionOnly", &disabled)
        .is_empty());
    let enabled = PhpIndexFilter {
        extensions: Some(BTreeSet::from(["JSON".into()])),
        ..disabled
    };
    assert_eq!(
        index.namespace_files("JsonExtensionOnly", &enabled).len(),
        1
    );
}
#[test]
fn shared_namespace_only_files_round_trip_and_are_reused_without_rescanning() {
    use crate::php::shared::{PhpSharedIndex, PhpSharedSet};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("package");
    std::fs::create_dir(&dir).unwrap();
    let source = "<?php namespace Vendor\\NamespaceOnly;";
    std::fs::write(dir.join("empty.php"), source).unwrap();
    let bundle = PhpSharedIndex::export("vendor/package", "1.0", None, &dir, &ParserScanner);
    assert!(bundle.entries[0].symbols.is_empty());
    assert_eq!(bundle.entries[0].namespaces, ["Vendor\\NamespaceOnly"]);
    let saved = bundle.save(&temp.path().join("shared")).unwrap();
    let set = PhpSharedSet::new(vec![PhpSharedIndex::load(&saved).unwrap()], None);
    assert_eq!(
        set.declarations(source.as_bytes()).unwrap().namespaces,
        ["Vendor\\NamespaceOnly"]
    );
    let input = PhpIndexInput {
        roots: vec![PhpRoot {
            path: dir,
            origin: PhpOrigin::Vendor("vendor/package".into()),
        }],
        shared: Some(std::sync::Arc::new(set)),
        ..Default::default()
    };
    let (index, stats) = PhpIndex::build(&input, &ParserScanner, None);
    assert_eq!(stats.from_shared, 1);
    assert_eq!(stats.scanned, 0);
    assert_eq!(
        index
            .namespace_files("Vendor", &PhpIndexFilter::default())
            .len(),
        1
    );
}
