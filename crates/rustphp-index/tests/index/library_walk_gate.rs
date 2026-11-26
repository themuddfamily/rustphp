use rustphp_index::{
    refresh, walk_library_roots, BuildOptions, IndexKind, IndexMeta, Progress, RootKind, RootSpec,
    SourceFile,
};

#[test]
fn python_library_walk_follows_feature_mode() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("pkg")).unwrap();
    std::fs::write(dir.path().join("pkg/__init__.py"), "").unwrap();
    std::fs::write(dir.path().join("pkg/model.py"), "class Model: pass\n").unwrap();
    let roots = [RootSpec {
        path: dir.path().to_path_buf(),
        kind: RootKind::Site,
    }];
    let files = walk_library_roots(&roots, &Progress::default());
    if cfg!(feature = "python") {
        assert!(files.iter().any(|file| file.path.ends_with("model.py")));
    } else {
        assert!(
            files.is_empty(),
            "PHP-only mode must not walk Python libraries"
        );
    }
}

#[test]
fn caller_supplied_project_source_list_remains_indexable() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("model.py");
    std::fs::write(&source, "class Model: pass\n").unwrap();
    let roots = [RootSpec {
        path: dir.path().to_path_buf(),
        kind: RootKind::Project,
    }];
    let progress = Progress::default();
    let (index, stats) = refresh(
        None,
        IndexMeta {
            kind: IndexKind::Project,
            ..Default::default()
        },
        &roots,
        vec![SourceFile {
            root: 0,
            path: source,
        }],
        &[],
        &BuildOptions {
            threads: 1,
            ..Default::default()
        },
        &progress,
    )
    .unwrap();
    assert_eq!(stats.files, 1);
    assert_eq!(index.unwrap().file_count(), 1);
}

#[test]
fn php_declarations_do_not_depend_on_python_library_walk() {
    let symbols = rustphp_index::php::extract::scan("<?php namespace App; class Model {}");
    assert!(symbols
        .symbols
        .iter()
        .any(|symbol| symbol.fqn == "App\\Model"));
}
