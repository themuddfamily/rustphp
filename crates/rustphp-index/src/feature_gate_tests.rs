use super::*;
use crate::{
    build,
    extract::{DunderAll, FileSymbols, Symbol},
    format,
};
fn symbol(name: &str, kind: SymbolKind, detail: &str, origin: &str) -> Symbol {
    Symbol {
        name: name.into(),
        kind,
        flags: 0,
        line: 0,
        parent: None,
        detail: detail.into(),
        origin: origin.into(),
        bases: Vec::new(),
    }
}
fn recorded_index() -> SymbolIndex {
    let mut builder = IndexBuilder::new(vec![Root {
        path: PathBuf::from("/project"),
        kind: RootKind::Project,
    }]);
    let rows = [
        (
            "pkg/_core.py",
            "pkg._core",
            FileSymbols {
                symbols: vec![symbol("Widget", SymbolKind::Class, "", "")],
                dunder_all: None,
            },
        ),
        (
            "pkg/__init__.py",
            "pkg",
            FileSymbols {
                symbols: vec![symbol("Widget", SymbolKind::Import, "._core", "Widget")],
                dunder_all: Some(DunderAll {
                    names: vec!["Widget".into()],
                    exact: true,
                }),
            },
        ),
        (
            "legacy.php",
            "",
            FileSymbols {
                symbols: vec![symbol("__legacy__", SymbolKind::Function, "", "")],
                dunder_all: None,
            },
        ),
    ];
    for (rel, module, symbols) in rows {
        let stamp = FileStamp {
            root: 0,
            rel,
            module,
            size: 16,
            mtime_ns: 1,
            hash: ContentHash::of(rel.as_bytes()),
        };
        builder.add_file(&stamp, Some(&symbols), false);
    }
    builder.finish(IndexMeta::default())
}
#[test]
fn shared_tables_roundtrip_in_each_feature_mode() {
    let index = recorded_index();
    let bytes = format::encode(&index);
    let restored = format::decode(&bytes).unwrap();
    assert!(index.same_content(&restored));
    assert_eq!(restored.file_count(), 3);
    assert_eq!(restored.symbol_count(), 3);
    assert!(restored.files().any(|(_, module, _)| module == "pkg"));
    assert!(restored
        .declarations()
        .iter()
        .any(|hit| hit.name == "Widget" && hit.kind == SymbolKind::Class));
}
#[cfg(not(feature = "python"))]
#[test]
fn disabled_module_and_import_apis_do_not_run_matching_or_export_resolution() {
    let index = recorded_index();
    assert_eq!(build::module_name("pkg/__init__.py"), "");
    assert_eq!(build::module_name("foo-stubs/mod.pyi"), "");
    assert_eq!(
        build::module_name("_native.cpython-313-x86_64-linux-gnu.so"),
        ""
    );
    assert_eq!(index.module_count(), 0);
    assert!(index.module_path("pkg").is_none());
    let forbidden = |_: &str| -> bool { panic!("disabled import lookup must not invoke matching") };
    assert!(index.import_candidates("wid", &forbidden, 10).is_empty());
    assert!(index
        .class_import_candidates("wid", &forbidden, 10)
        .is_empty());
    assert!(index.exact_import_candidates("Widget", 10).is_empty());
    assert!(index.symbols.iter().all(|symbol| symbol.flags & 0x80 == 0));
    assert_eq!(
        RootKind::classify(Path::new("/project/site-packages")),
        RootKind::Other
    );
    let score = |name: &str, query: &str| name.to_ascii_lowercase().contains(query).then_some(10);
    assert!(index
        .search("legacy", &SearchOptions::default(), &score)
        .iter()
        .any(|hit| hit.name == "__legacy__"));
}
#[cfg(not(feature = "python"))]
#[test]
fn metadata_refresh_ignores_python_source_cookies_and_binary_extension_semantics() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("unsupported.py");
    std::fs::write(&path, b"# coding: latin-1\nname='caf\xe9'\n").unwrap();
    let binary = directory.path().join("_native.cpython-313.so");
    std::fs::write(&binary, b"not a Python extension").unwrap();
    let roots = [build::RootSpec {
        path: directory.path().into(),
        kind: RootKind::Project,
    }];
    let files = vec![
        build::SourceFile {
            root: 0,
            path: path.clone(),
        },
        build::SourceFile {
            root: 0,
            path: binary.clone(),
        },
    ];
    let (first, stats) = build::refresh(
        None,
        IndexMeta::default(),
        &roots,
        files.clone(),
        &[],
        &build::BuildOptions::default(),
        &build::Progress::default(),
    )
    .unwrap();
    let first = first.unwrap();
    assert_eq!(stats.parsed, 0);
    assert_eq!(stats.extensions, 0);
    assert_eq!(stats.large, 0);
    assert!(stats.encoding_errors.is_empty());
    assert_eq!(
        (
            first.file_count(),
            first.symbol_count(),
            first.module_count()
        ),
        (2, 0, 0)
    );
    assert!(first.files.iter().all(|file| !file.hash.is_none()));
    let (second, stats) = build::refresh(
        Some(&first),
        IndexMeta::default(),
        &roots,
        files,
        &[],
        &build::BuildOptions::default(),
        &build::Progress::default(),
    )
    .unwrap();
    assert!(second.is_none());
    assert_eq!(stats.unchanged, 2);
}
#[cfg(feature = "python")]
#[test]
fn opt_in_restores_module_names_and_reexport_resolution_after_persistence() {
    assert_eq!(build::module_name("pkg/__init__.py"), "pkg");
    assert_eq!(build::module_name("foo-stubs/mod.pyi"), "foo.mod");
    assert_eq!(
        build::module_name("_native.cpython-313-x86_64-linux-gnu.so"),
        "_native"
    );
    let index = recorded_index();
    let index = format::decode(&format::encode(&index)).unwrap();
    assert_eq!(index.module_count(), 2);
    assert!(index.module_path("pkg").is_some());
    let candidates = index.class_import_candidates("wid", &|_| true, 10);
    assert_eq!(candidates.len(), 1);
    assert_eq!(
        (
            &*candidates[0].module,
            &*candidates[0].name,
            candidates[0].kind
        ),
        ("pkg", "Widget", SymbolKind::Class)
    );
    assert_eq!(index.exact_import_candidates("Widget", 10), candidates);
}
