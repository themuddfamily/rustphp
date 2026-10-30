//! Source-only connected PHP injection fixtures; no PHP/tool/API execution.
use super::*;
use crate::editor::language_injections::{Fragment, Language as Injected};
use rustphp_analysis::php::injections::ParameterLanguages;
use rustphp_core::TextSize;
use std::sync::Arc;

fn editor(source: &str, needle: &str) -> EditorState {
    let mut state = EditorState::from_text(source, Language::Php);
    state.path = Some("/project/host.php".into());
    state.set_carets(vec![crate::editor::Caret::at(TextSize::new(
        (source.find(needle).unwrap() + 1) as u32,
    ))]);
    state
}
#[test]
fn temporary_php_picker_languages_and_intentions_are_native_without_document_edits() {
    assert_eq!(
        picker_languages(Language::Php),
        &[
            Injected::Sql,
            Injected::Regex,
            Injected::Html,
            Injected::JavaScript,
            Injected::Css,
            Injected::Json,
            Injected::Xml,
            Injected::XPath
        ]
    );
    assert!(!picker_languages(Language::Php).contains(&Injected::Python));
    assert!(picker_languages(Language::Blade).is_empty());
    assert!(picker_languages(Language::Twig).is_empty());
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("host.php");
    let source = "<?php $payload = 'plain payload';";
    std::fs::write(&path, source).unwrap();
    let mut app = IdeApp::new(Settings::default(), Some(root.path().to_path_buf()));
    app.open_file(&path);
    let i = app.active.unwrap();
    app.tabs[i]
        .state
        .set_carets(vec![crate::editor::Caret::at(TextSize::new(
            (source.find("payload';").unwrap() + 1) as u32,
        ))]);
    let version = app.tabs[i].state.doc.version();
    assert!(app
        .injected_intentions()
        .iter()
        .any(|fix| fix.title == "Inject language or reference"));
    assert!(app.injected_intention_action("Inject language or reference"));
    assert!(matches!(app.injection_ui, InjectionUi::Picker { .. }));
    assert_eq!(app.tabs[i].state.doc.version(), version);
    assert_eq!(app.tabs[i].state.doc.text(), source);
    assert!(!app.tabs[i].state.doc.can_undo());
    app.tabs[i].state.inject_language(Injected::Sql).unwrap();
    assert_eq!(
        app.tabs[i].state.current_injection().unwrap().language,
        Injected::Sql
    );
    assert!(app
        .injected_intentions()
        .iter()
        .any(|fix| fix.title == "Edit injected fragment"));
    assert!(app.injected_intention_action("Edit injected fragment"));
    assert!(matches!(app.injection_ui, InjectionUi::Fragment { .. }));
    assert!(app.injected_intention_action("Remove temporary language injection"));
    assert!(app.tabs[i].state.current_injection().is_none());
}
#[test]
fn temporary_php_fragment_round_trips_quotes_as_one_undo_and_source_edit_clears_it() {
    let source = "<?php $payload = 'SELECT 1';";
    let mut state = editor(source, "SELECT");
    let version = state.doc.version();
    assert!(state.current_injection().is_none());
    state.inject_language(Injected::Sql).unwrap();
    assert_eq!(state.doc.version(), version);
    assert!(!state.doc.can_undo());
    let injection = state.current_injection().unwrap();
    let mut fragment = Fragment::open(&state, injection).unwrap();
    fragment.text = "SELECT 'π'".into();
    assert!(fragment.apply(&mut state).unwrap());
    assert_eq!(state.doc.text(), "<?php $payload = 'SELECT \\'π\\'';");
    assert!(state.php_injections().is_empty());
    assert!(fragment.apply(&mut state).is_err());
    assert!(state.undo());
    assert_eq!(state.doc.text(), source);
    assert!(
        state.php_injections().is_empty(),
        "Undo must not resurrect a stale temporary injection"
    );
}
#[test]
fn temporary_override_is_scoped_to_one_literal_and_rename_clears_cached_override() {
    let source = "<?php $pdo->query('SELECT 1'); json_decode('{}');";
    let mut state = editor(source, "SELECT");
    assert_eq!(state.current_injection().unwrap().language, Injected::Sql);
    state.inject_language(Injected::Css).unwrap();
    let injections = state.php_injections();
    assert_eq!(
        injections.iter().map(|i| i.language).collect::<Vec<_>>(),
        [Injected::Css, Injected::Json]
    );
    let old_fragment = Fragment::open(&state, injections[0].clone()).unwrap();
    state.path = Some("/project/renamed.php".into());
    assert_eq!(state.current_injection().unwrap().language, Injected::Sql);
    assert!(Fragment::open(&state, old_fragment.injection().clone()).is_err());
    assert!(old_fragment.refactoring_edit(&state).is_err());
}
#[test]
fn frozen_parameter_facts_drive_fragment_validation_and_cache_invalidation() {
    let source = "<?php remote('ordinary payload');";
    let mut state = editor(source, "ordinary");
    let literal = rustphp_analysis::php::injections::target(source, state.primary().head(), "json")
        .unwrap()
        .literal;
    let facts = Arc::new(ParameterLanguages {
        host_source: Arc::from(source),
        languages: [(literal, "json".into())].into_iter().collect(),
    });
    state.set_php_parameter_languages(facts.clone());
    let injection = state.current_injection().unwrap();
    assert_eq!(injection.language, Injected::Json);
    let fragment = Fragment::open(&state, injection).unwrap();
    state.set_php_parameter_languages(facts);
    assert!(Fragment::open(&state, fragment.injection().clone()).is_ok());
    state.set_php_parameter_languages(Arc::new(ParameterLanguages {
        host_source: Arc::from(source),
        languages: [(literal, "xml".into())].into_iter().collect(),
    }));
    assert_eq!(state.current_injection().unwrap().language, Injected::Xml);
    assert!(Fragment::open(&state, fragment.injection().clone()).is_err());
    state.set_php_parameter_languages(Arc::new(ParameterLanguages {
        host_source: Arc::from("<?php stale();"),
        languages: [(literal, "json".into())].into_iter().collect(),
    }));
    assert!(state.current_injection().is_none());
}
#[test]
fn php_temporary_heredoc_and_unsupported_targets_preserve_source_ownership() {
    let source = "<?php $payload = <<<'TEXT'\n    SELECT 1\n    TEXT;\n";
    let mut state = editor(source, "SELECT");
    state.inject_language(Injected::Sql).unwrap();
    let fragment = Fragment::open(&state, state.php_contextual_injections().remove(0)).unwrap();
    assert_eq!(fragment.text, "SELECT 1");
    assert!(state.inject_language(Injected::Python).is_err());
    let malformed = "<?php $payload = 'unfinished";
    assert!(editor(malformed, "unfinished")
        .inject_language(Injected::Json)
        .is_err());
    let mut changed = state;
    changed.set_language(Language::PlainText);
    assert!(Fragment::open(&changed, fragment.injection().clone()).is_err());
}
