use super::*;
use rustphp_core::CancellationToken;
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("vendor/bin")).unwrap();
    std::fs::write(
        dir.path().join("vendor/bin/phing"),
        "<?php // fixture: never executed",
    )
    .unwrap();
    dir
}
/// The project root as the model reports paths: canonical, in the ordinary spelling
/// (the temporary directory is an 8.3 short name on Windows CI).
fn canonical_root(dir: &tempfile::TempDir) -> PathBuf {
    rustphp_core::vfs::normalize_path(dir.path())
}
fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
fn model(root: &Path) -> BuildModel {
    load(
        root,
        &Settings::default(),
        &Overlays::new(),
        &CancellationToken::new(),
    )
    .unwrap()
}
#[test]
fn root_overrides_delayed_imports_qualified_targets_and_static_properties() {
    let dir = project();
    let root = &canonical_root(&dir);
    write(
        root,
        "build.xml",
        r#"<project name="Main" default="build"><import file="${library}"/><property name="library" value="lib.xml"/><property name="flavor" value="root"/><property name="first" value="one"/><property name="first" value="ignored"/><property name="forced" value="before"/><property name="forced" value="after" override="true"/><target name="build" depends="prepare" description="Main build"/><target name="prepare"/><target name="secret" hidden="true"/></project>"#,
    );
    write(
        root,
        "lib.xml",
        r#"<project name="Shared-Library"><property name="flavor" value="imported"/><target name="build" depends="prepare" description="Imported build"/><target name="package" depends="build"/></project>"#,
    );
    let m = model(root);
    assert!(m.enabled);
    assert_eq!(m.default_target.as_deref(), Some("build"));
    assert_eq!(m.properties["flavor"].value.as_deref(), Some("root"));
    assert_eq!(m.properties["first"].value.as_deref(), Some("one"));
    assert_eq!(m.properties["forced"].value.as_deref(), Some("after"));
    assert_eq!(m.targets["build"].location.path, root.join("build.xml"));
    assert_eq!(
        m.targets["shared_library.build"].location.path,
        root.join("lib.xml")
    );
    assert_eq!(m.targets["shared_library.package"].depends, vec!["build"]);
    assert!(m.targets["secret"].hidden);
    assert_eq!(
        m.properties["phing.file.shared_library"].value.as_deref(),
        Some(root.join("lib.xml").to_str().unwrap())
    );
    let args = arguments(&m, &[], &Properties::new()).unwrap();
    assert_eq!(
        args,
        vec![
            "-f",
            "build.xml",
            "-inputhandler",
            r"Phing\Input\NoInteractionInputHandler",
            "build"
        ]
    );
    let cfg = plan(&m, &["package".into()], &Properties::new()).unwrap();
    assert_eq!(cfg.working_dir.as_deref(), Some(root.as_path()));
    assert_eq!(
        cfg.type_options.unwrap().arguments.last().unwrap(),
        "package"
    );
}
#[test]
fn target_property_import_contexts_and_entity_host_ranges_are_exact() {
    let dir = project();
    let root = &canonical_root(&dir);
    let source="<project name='π' default='a&amp;b'>\r\n<property name='path' value='lib.xml'/><import file='${path}'/><target name='a&amp;b' depends='prepare, other'/><target name='prepare'/><target name='other'/><target name='show'><echo message='${path}'/></target></project>";
    write(root, "build.xml", source);
    write(
        root,
        "lib.xml",
        "<project name='lib'><target name='lib-task'/></project>",
    );
    let m = model(root);
    let path = root.join("build.xml");
    let at = source.find("a&amp;b").unwrap() + "a&amp;b".len();
    let reference = m.reference(&path, source, at).unwrap();
    assert_eq!(reference.kind, ReferenceKind::Target);
    assert_eq!(&source[reference.range.clone()], "a&amp;b");
    assert_eq!(reference.prefix, "a&b");
    assert!(m
        .candidates(&reference)
        .iter()
        .any(|c| c.insert == "a&amp;b"));
    let location = m.declaration(&reference).unwrap();
    assert_eq!(&source[location.range], "a&amp;b");
    let at = source.find("prepare, other").unwrap() + "prepare, ot".len();
    let reference = m.reference(&path, source, at).unwrap();
    assert_eq!(reference.prefix, "ot");
    assert_eq!(&source[reference.range.clone()], "ot");
    assert!(m.candidates(&reference).iter().any(|c| c.label == "other"));
    let at = source.rfind("${path}").unwrap() + "${pa".len();
    let reference = m.reference(&path, source, at).unwrap();
    assert_eq!(reference.kind, ReferenceKind::Property);
    assert_eq!(reference.prefix, "pa");
    assert_eq!(&source[reference.range.clone()], "pa");
    assert!(m.declaration(&reference).is_some());
    let source = source.replace("file='${path}'", "file='lib.xml'");
    let mut overlays = Overlays::new();
    overlays.insert(path.clone(), source.clone());
    let m = load(
        root,
        &Settings::default(),
        &overlays,
        &CancellationToken::new(),
    )
    .unwrap();
    let at = source.find("file='lib.xml").unwrap() + "file='lib".len();
    let reference = m.reference(&path, &source, at).unwrap();
    assert_eq!(reference.kind, ReferenceKind::File);
    assert!(m
        .candidates(&reference)
        .iter()
        .any(|c| c.label == "lib.xml"));
    assert_eq!(
        m.declaration(&reference).unwrap().path,
        root.join("lib.xml")
    );
    assert!(m.reference(&path, "<unrelated/>", 3).is_none());
}
#[test]
fn properties_files_unknown_task_properties_and_import_cycles_remain_bounded() {
    let dir = project();
    let root = &canonical_root(&dir);
    write(
        root,
        "build.xml",
        r#"<project default="build"><property file="build.properties" prefix="cfg"/><import file="${cfg.child}"/><target name="build"><property name="runtime" value="from-task"/><echo>${runtime}</echo></target></project>"#,
    );
    write(
        root,
        "build.properties",
        "# literal source\nchild=child.xml\n",
    );
    write(
        root,
        "child.xml",
        "<project name='child'><import file='build.xml'/><target name='child-task'/></project>",
    );
    let m = model(root);
    assert!(m.warnings.iter().any(|w| w.contains("cycle")));
    assert_eq!(
        m.properties["cfg.child"].value.as_deref(),
        Some("child.xml")
    );
    assert!(m.properties["runtime"].value.is_none());
    assert_eq!(
        m.properties["cfg.child"].location.as_ref().unwrap().path,
        root.join("build.properties")
    );
}
#[test]
fn overrides_capture_graph_selection_exact_argv_and_unsafe_targets_fail() {
    let dir = project();
    let root = &canonical_root(&dir);
    write(
        root,
        "build.xml",
        r#"<project default="build"><property name="choice" value="one.xml"/><import file="${choice}"/><target name="build"/></project>"#,
    );
    write(
        root,
        "one.xml",
        "<project name='one'><target name='one'/></project>",
    );
    write(
        root,
        "two.xml",
        "<project name='two'><target name='two'/></project>",
    );
    let old = model(root);
    let overrides = parse_properties("choice=two.xml\nmessage=spaces ; $(not-a-shell)\n").unwrap();
    assert!(arguments(&old, &[], &overrides).is_err());
    let m = load_with_properties(
        root,
        &Settings::default(),
        &Overlays::new(),
        &overrides,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(m.targets.contains_key("two"));
    assert!(!m.targets.contains_key("one"));
    let args = arguments(&m, &["two".into()], &overrides).unwrap();
    assert!(args.contains(&"-Dmessage=spaces ; $(not-a-shell)".to_string()));
    assert_eq!(args.last().unwrap(), "two");
    assert!(arguments(&m, &["--help".into()], &overrides).is_err());
    assert!(parse_properties("same=1\nsame=2").is_err());
}
#[test]
fn composer_bin_configuration_settings_and_unrelated_ant_detection() {
    let dir = project();
    let root = &canonical_root(&dir);
    write(
        root,
        "build.xml",
        "<project default='build'><target name='build'/></project>",
    );
    write(root, "tools/phing", "<?php // never executed");
    write(root, "composer.json", r#"{"config":{"bin-dir":"tools"}}"#);
    let m = model(root);
    assert_eq!(m.script, root.join("tools/phing"));
    let settings = Settings {
        build_file: "build.xml".into(),
        script: "tool.phar".into(),
    };
    settings.save(root).unwrap();
    assert_eq!(Settings::read(root).unwrap(), settings);
    let other = tempfile::tempdir().unwrap();
    write(
        other.path(),
        "build.xml",
        "<project default='build'><target name='build'/></project>",
    );
    assert!(!model(other.path()).enabled);
}
#[test]
fn overlays_staleness_optional_creation_cancellation_dtd_and_budget_guards() {
    let dir = project();
    // Un-canonicalized (8.3 short on Windows CI): editor-keyed overlays still apply.
    let root = dir.path();
    write(root,"build.xml","<project default='build'><import file='optional.xml' optional='true'/><target name='build'/></project>");
    let m = model(root);
    assert!(m.validate().is_ok());
    write(
        root,
        "optional.xml",
        "<project name='optional'><target name='extra'/></project>",
    );
    assert!(m.validate().unwrap_err().contains("stale"));
    let mut overlays = Overlays::new();
    overlays.insert(
        root.join("build.xml"),
        "<project default='changed'><target name='changed'/></project>".into(),
    );
    let m = load(
        root,
        &Settings::default(),
        &overlays,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(m.unsaved);
    assert!(m.targets.contains_key("changed"));
    assert!(plan(&m, &[], &Properties::new()).is_err());
    let token = CancellationToken::new();
    token.cancel();
    assert!(load(root, &Settings::default(), &Overlays::new(), &token).is_err());
    write(root,"build.xml","<!DOCTYPE project [<!ENTITY ext SYSTEM 'http://example.invalid/private'>]><project default='build'><target name='build'/></project>");
    assert!(load(
        root,
        &Settings::default(),
        &Overlays::new(),
        &CancellationToken::new()
    )
    .is_err());
    write(
        root,
        "build.xml",
        "<project default='build'><include file='optional.xml'/><target name='build'/></project>",
    );
    let m = model(root);
    assert!(!m.targets.contains_key("extra"));
    assert!(m.warnings.iter().any(|w| w.contains("include")));
    write(root, "build.xml", &" ".repeat(512 * 1024 + 1));
    assert!(load(
        root,
        &Settings::default(),
        &Overlays::new(),
        &CancellationToken::new()
    )
    .is_err());
}
