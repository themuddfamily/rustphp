use rustpy_semantic::{db::Analysis, module::ModuleResolver};
#[test]
fn frozen_completion_catalogue_omits_primed_failed_and_excluded_imports() {
    let root = tempdir::TempDir::new("snapshot-catalogue").unwrap();
    let pkg = root.path().join("pkg");
    std::fs::create_dir(&pkg).unwrap();
    let visible = root.path().join("visible.py");
    let hidden = root.path().join("hidden.py");
    let init = pkg.join("__init__.py");
    let child = pkg.join("visible.py");
    let hidden_child = pkg.join("hidden.py");
    for path in [&visible, &hidden, &init, &child, &hidden_child] {
        std::fs::write(path, "value = 1\n").unwrap();
    }
    let db = Analysis::new(
        ModuleResolver::new(vec![root.path().to_path_buf()], vec![], (3, 12))
            .with_excluded([hidden, hidden_child]),
    );
    assert!(db.resolver.resolve("hidden").is_none());
    assert!(db.resolver.resolve("missing").is_none());
    assert!(db.resolver.resolve("pkg.hidden").is_none());
    assert!(db.resolver.resolve("pkg.missing").is_none());
    assert!(db.resolver.resolve("visible").is_some());
    assert!(db.resolver.resolve("pkg.visible").is_some());
    let snapshot = db
        .snapshot(
            &[visible, init, child],
            &rustpy_core::CancellationToken::new(),
        )
        .unwrap();
    let resolver = &snapshot.analysis().resolver;
    let top = resolver.top_level_modules();
    let children = resolver.submodules("pkg");
    assert!(top.contains(&"visible".into()));
    assert!(children.contains(&"visible".into()));
    assert!(
        !top.contains(&"hidden".into()),
        "cached excluded result is not an importable module"
    );
    assert!(
        !top.contains(&"missing".into()),
        "cached failed result is not an importable module"
    );
    assert!(
        !children.contains(&"hidden".into()),
        "cached excluded child is not an importable module"
    );
    assert!(
        !children.contains(&"missing".into()),
        "cached failed child is not an importable module"
    );
}
