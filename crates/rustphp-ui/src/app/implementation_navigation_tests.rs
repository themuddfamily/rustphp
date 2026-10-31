use super::*;

#[cfg(feature = "python")]
#[test]
fn implementation_super_and_type_actions_use_actual_navigation_chooser() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("main.py");
    let source = "class Base:\n    def run(self): pass\nclass Middle(Base):\n    def run(self): pass\nclass Child(Middle):\n    def run(self): pass\ndef use(value:Base, child:Child, either:Base|Child):\n    value.run()\n    child.run()\n    either\n";
    std::fs::write(&path, source).unwrap();
    let mut app = IdeApp::new_welcome(Settings::default());
    app.open_project(directory.path());
    app.open_file(&path);
    let context = egui::Context::default();
    for (needle, inside, action, count) in [
        ("value.run", 7, Action::GotoImplementation, 2),
        ("child.run", 7, Action::GotoSuperMethod, 2),
        ("    either\n", 6, Action::GoToTypeDeclaration, 2),
    ] {
        let index = app.active.unwrap();
        let offset = TextSize::new((source.find(needle).unwrap() + inside) as u32);
        app.tabs[index]
            .state
            .set_carets(vec![crate::editor::Caret::at(offset)]);
        app.handle_action(action, &context);
        assert_eq!(app.location_choices.len(), count, "{action:?}");
        assert!(
            app.choice.is_some(),
            "multiple actual targets must have a chooser"
        );
        assert_eq!(app.tabs[index].state.doc.text(), source);
        app.choice = None;
    }
}

#[test]
fn php_implementation_chooser_and_super_type_actions_use_native_navigation() {
    let directory = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let path = directory.path().join("main.php");
    let source = "<?php\nnamespace Fixture;\ninterface Contract {}\nclass First implements Contract {}\nclass Second implements Contract {}\nclass ParentModel { public function run(): void {} }\nclass ChildModel extends ParentModel { public function run(): void {} }\nfunction take(Contract $ref): void { $ref; }\n";
    std::fs::write(&path, source).unwrap();
    let mut settings = Settings::default();
    settings.trust_project(directory.path());
    let mut app = IdeApp::new(settings, Some(directory.path().to_path_buf()));
    app.open_file(&path);
    app.php_index
        .sync(Some(directory.path()), std::iter::empty());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while app.php_index.current().is_none() {
        app.php_index.maintain(cache.path());
        assert!(
            std::time::Instant::now() < deadline,
            "PHP index did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let context = egui::Context::default();
    let index = app.active.unwrap();
    let implementation = source.find("interface Contract").unwrap() + "interface ".len() + 2;
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(TextSize::new(
            implementation as u32,
        ))]);
    app.handle_action(Action::GotoImplementation, &context);
    assert_eq!(app.location_choices.len(), 2);
    assert!(
        app.choice.is_some(),
        "multiple PHP implementations need a chooser"
    );
    app.choice = None;

    let child = source.rfind("function run").unwrap() + "function ".len() + 2;
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(TextSize::new(child as u32))]);
    app.handle_action(Action::GotoSuperMethod, &context);
    assert_eq!(
        app.tabs[app.active.unwrap()].state.path.as_deref(),
        Some(path.as_path())
    );
    assert!(usize::from(app.tabs[index].state.primary().head()) < child);

    let variable = source.rfind("$ref").unwrap() + 2;
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(TextSize::new(
            variable as u32,
        ))]);
    app.handle_action(Action::GoToTypeDeclaration, &context);
    assert_eq!(
        app.tabs[app.active.unwrap()].state.path.as_deref(),
        Some(path.as_path())
    );
    assert!(
        usize::from(app.tabs[index].state.primary().head()) < source.find("class First").unwrap()
    );
    assert_eq!(app.tabs[index].state.doc.text(), source);
}

#[test]
fn php_go_to_implementation_on_a_call_follows_the_resolved_method_under_the_native_engine() {
    let directory = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let path = directory.path().join("main.php");
    let source = "<?php\nnamespace Fixture;\nclass ParentModel { public function run(): void {} }\nclass ChildModel extends ParentModel { public function run(): void {} }\nclass Other { public function run(): void {} }\nfunction call(ParentModel $m): void { $m->run(); }\n";
    std::fs::write(&path, source).unwrap();
    let mut settings = Settings::default();
    settings.trust_project(directory.path());
    settings.php_language_server.automatic = false;
    settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
    let mut app = IdeApp::new(settings, Some(directory.path().to_path_buf()));
    app.open_file(&path);
    app.php_index
        .sync(Some(directory.path()), std::iter::empty());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while app.php_index.current().is_none() {
        app.php_index.maintain(cache.path());
        assert!(
            std::time::Instant::now() < deadline,
            "PHP index did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let context = egui::Context::default();
    let index = app.active.unwrap();
    let call = source.find("$m->run()").unwrap() + "$m->r".len();
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(TextSize::new(call as u32))]);
    app.handle_action(Action::GotoImplementation, &context);
    let child = source.find("class ChildModel").unwrap();
    let child_run = child + source[child..].find("function run").unwrap() + "function ".len();
    assert!(app.choice.is_none(), "one override navigates directly");
    assert_eq!(
        usize::from(
            app.tabs[app.active.unwrap()]
                .state
                .primary()
                .range()
                .start()
        ),
        child_run,
        "Ctrl+Alt+B on `$m->run()` goes to ChildModel::run, not Other::run"
    );
    assert_eq!(app.tabs[index].state.doc.text(), source);
}
