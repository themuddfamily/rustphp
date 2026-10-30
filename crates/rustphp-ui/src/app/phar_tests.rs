//! Phar archives in the Project view: a read-only directory of entries that
//! open as read-only `phar://` documents, with Phar Info and Run.
use super::*;

#[test]
fn phar_entries_open_read_only_and_reveal_in_the_project_view() {
    let dir = tempfile::tempdir().unwrap();
    let phar = dir.path().join("tool.phar");
    std::fs::write(
        &phar,
        rustphp_index::php::phar::tests_support::build_phar(&[
            (
                "src/Tool.php",
                "<?php\nnamespace Tool;\nclass Runner {}\n",
                true,
            ),
            (
                "bin/tool",
                "#!/usr/bin/env php\n<?php require 'src/Tool.php';\n",
                false,
            ),
        ]),
    )
    .unwrap();
    let mut app = IdeApp::new(Settings::default(), Some(dir.path().into()));
    let url = PathBuf::from(rustphp_index::php::phar_url(&phar, "src/Tool.php"));
    app.open_file(&url);
    let index = app.active.expect("entry tab");
    let state = &app.tabs[index].state;
    assert_eq!(state.path.as_deref(), Some(url.as_path()));
    assert!(state.doc.is_read_only(), "archive entries are read-only");
    assert_eq!(
        state.doc.text(),
        "<?php\nnamespace Tool;\nclass Runner {}\n"
    );
    assert_eq!(state.language, Language::Php);
    // The tab revealed the entry: archive, its directory and the file are rows.
    let rows = app.project.as_mut().unwrap().tree.visible_rows();
    let row = |name: &str| rows.iter().find(|row| row.name == name).cloned();
    assert!(row("tool.phar").is_some_and(|row| row.is_dir));
    assert!(row("src").is_some_and(|row| row.is_dir && row.depth == 2));
    assert!(row("Tool.php").is_some_and(|row| !row.is_dir && row.path == url));
    // Opening it again reuses the tab; the entry is not a recent disk file.
    let tabs = app.tabs.len();
    app.open_file(&url);
    assert_eq!(app.tabs.len(), tabs);
    assert!(!app.recent_files.contains(&url));
    app.show_phar_info(&phar);
    let (_, summary, stub) = app.phar_info.as_ref().unwrap();
    assert!(summary.contains("Entries: 2") && summary.contains("SHA-256 (verified)"));
    assert!(stub.contains("__HALT_COMPILER();"));
    // A missing entry reports instead of opening an empty tab.
    let tabs = app.tabs.len();
    app.open_file(Path::new(&rustphp_index::php::phar_url(&phar, "nope.php")));
    assert_eq!(app.tabs.len(), tabs);
}

#[test]
fn run_phar_uses_the_php_script_configuration() {
    let cfg =
        rustphp_project::configuration_types::php_script_config(Path::new("/p/tools/box.phar"));
    let spec = cfg.type_options.as_ref().unwrap();
    assert_eq!(
        spec.kind,
        rustphp_project::configuration_types::ConfigurationType::PhpScript
    );
    assert_eq!(spec.target, "/p/tools/box.phar");
    assert_eq!(cfg.name, "box.phar");
}

#[test]
fn tar_phar_entries_reveal_and_open_as_read_only_php_documents() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("tool.phar.tar");
    let source = "<?php namespace Tool; class Runner {}";
    std::fs::write(
        &archive,
        rustphp_index::php::phar::tests_support::build_tar_phar(&[("src/Runner.php", source)]),
    )
    .unwrap();
    let mut app = IdeApp::new(Settings::default(), Some(dir.path().into()));
    let url = PathBuf::from(rustphp_index::php::phar_url(&archive, "src/Runner.php"));
    app.open_file(&url);
    let index = app.active.expect("tar phar entry tab");
    assert_eq!(app.tabs[index].state.language, Language::Php);
    assert!(app.tabs[index].state.doc.is_read_only());
    assert_eq!(app.tabs[index].state.doc.text(), source);
    let rows = app.project.as_mut().unwrap().tree.visible_rows();
    assert!(rows
        .iter()
        .any(|row| row.name == "tool.phar.tar" && row.is_dir));
    assert!(rows.iter().any(|row| row.path == url && !row.is_dir));
    let tabs = app.tabs.len();
    app.open_file(&url);
    assert_eq!(app.tabs.len(), tabs);
    app.show_phar_info(&archive);
    let (_, summary, stub) = app.phar_info.as_ref().unwrap();
    assert!(summary.contains("SHA-256 (verified)"));
    assert!(stub.contains("__HALT_COMPILER"));
}
