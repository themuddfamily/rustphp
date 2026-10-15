//! Actual App action dispatch and declaration-versus-usages behavior.
use super::*;
fn project(source: &str) -> (tempfile::TempDir, IdeApp, egui::Context) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("main.py");
    std::fs::write(&path, source).unwrap();
    let mut app = IdeApp::new_welcome(Settings::default());
    app.open_project(directory.path());
    app.open_file(&path);
    (directory, app, egui::Context::default())
}
#[test]
fn actual_declaration_action_opens_target_then_shows_usages_at_definition() {
    let source = "def target(): pass\ntarget()\ntarget()\n";
    let (_directory, mut app, context) = project(source);
    let index = app.active.unwrap();
    let offset = TextSize::new(source.rfind("target").unwrap() as u32 + 2);
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(offset)]);
    app.handle_action(Action::GoToDeclaration, &context);
    let index = app.active.unwrap();
    assert_eq!(
        app.tabs[index].state.primary().range(),
        TextRange::new(TextSize::new(4), TextSize::new(10))
    );
    app.handle_action(Action::GoToDeclaration, &context);
    let popup = app.choice.as_ref().expect("Show Usages popup");
    assert!(matches!(popup.kind, ChoiceKind::Nav));
    assert!(popup.title.starts_with("Usages of 'target'"));
    assert_eq!(popup.items.len(), 3);
    assert_eq!(app.tabs[index].state.doc.text(), source);
    assert!(!app.tabs[index].state.doc.can_undo());
}
#[test]
fn actual_source_stub_action_and_preference_navigate_matching_physical_files() {
    let (_directory, mut app, context) = project("from api import run\nrun(1)\n");
    let root = app.project.as_ref().unwrap().root.clone();
    let stub = root.join("api.pyi");
    let source = root.join("api.py");
    std::fs::write(&stub, "def run(value:int)->int: ...\n").unwrap();
    std::fs::write(&source, "def run(value):\n    return value\n").unwrap();
    let index = app.active.unwrap();
    let text = app.tabs[index].state.doc.text();
    let offset = TextSize::new(text.rfind("run").unwrap() as u32 + 1);
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(offset)]);
    app.settings.editor.prefer_source_navigation = false;
    app.handle_action(Action::GoToDeclaration, &context);
    assert_eq!(
        app.tabs[app.active.unwrap()].state.path.as_deref(),
        Some(stub.as_path())
    );
    app.handle_action(Action::GoToSourceOrStub, &context);
    assert_eq!(
        app.tabs[app.active.unwrap()].state.path.as_deref(),
        Some(source.as_path())
    );
    app.handle_action(Action::GoToSourceOrStub, &context);
    assert_eq!(
        app.tabs[app.active.unwrap()].state.path.as_deref(),
        Some(stub.as_path())
    );
}
