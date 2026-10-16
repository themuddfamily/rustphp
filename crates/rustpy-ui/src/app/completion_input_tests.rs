//! Actual shortcut-before-editor frames: language ownership and coalesced input.
use super::*;

fn frame(app: &mut IdeApp, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
    ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            focused: true,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0))),
            ..Default::default()
        },
        |ui| {
            app.global_shortcuts(ui);
            egui::CentralPanel::default().show(ui, |ui| app.editor_area(ui));
        },
    )
    .drop_without_applying_deltas();
}

fn document(name: &str, source: &str) -> (tempfile::TempDir, IdeApp, egui::Context) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(name);
    std::fs::write(&path, source).unwrap();
    let mut settings = Settings::default();
    // Leave completion enabled, including context-character insertion and
    // native document suggestions. No external language tool is admitted here.
    settings.completion.auto_popup_delay_ms = 0;
    settings.web_development.enabled = false; // native fallback, no installed provider admission
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().into()));
    app.open_file(&path);
    let index = app.active.unwrap();
    let end = app.tabs[index].state.doc.len();
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(end)]);
    app.focus_editor = true;
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    frame(&mut app, &ctx, 0.0, vec![]);
    frame(&mut app, &ctx, 0.02, vec![]);
    assert!(ctx.memory(|memory| memory.has_focus(app.tabs[index].view.id)));
    assert!(app.settings.completion.show_as_you_type);
    assert!(app.settings.completion.insert_by_context_characters);
    (root, app, ctx)
}

#[test]
fn non_python_prefixes_never_fall_through_to_python_semantic_completion() {
    for (name, source) in [
        ("index.html", "<!doctype"),
        ("index.html", "<title>actual embedded"),
        ("style.css", "unknown_css_prefix"),
        ("app.js", "unknownJsPrefix"),
    ] {
        let (_root, mut app, ctx) = document(name, source);
        let original = app.tabs[app.active.unwrap()].state.doc.text();
        app.open_completion(true);
        assert!(
            !app.completion.visible,
            "{name}: a missing language candidate must not admit Python symbols: {:?}",
            app.completion.items
        );
        app.open_smart_completion();
        assert!(
            !app.completion.visible,
            "{name}: smart completion must retain language ownership"
        );
        frame(&mut app, &ctx, 0.04, vec![egui::Event::Text(" ".into())]);
        assert_eq!(
            app.tabs[app.active.unwrap()].state.doc.text(),
            format!("{original} ")
        );
    }
}

#[test]
fn batched_web_prefix_and_space_preserve_exact_typed_text_with_native_completion() {
    for (name, before, typed, item, expected) in [
        ("index.html", "<met", "a", "meta", "<meta "),
        ("index.html", "<scrip", "t", "script", "<script "),
        ("style.css", "backgroun", "d", "background", "background "),
        ("app.js", "cons", "t", "const", "const "),
    ] {
        let (_root, mut app, ctx) = document(name, before);
        app.open_completion(false);
        assert!(
            app.completion.visible,
            "native completion remains enabled for {name}"
        );
        app.completion.selected = app
            .completion
            .items
            .iter()
            .position(|candidate| candidate.label == item)
            .expect("real native language candidate");
        // Exercise the production order: global completion shortcuts see BOTH
        // text events before editor_area inserts either one.
        frame(
            &mut app,
            &ctx,
            0.04,
            vec![
                egui::Event::Text(typed.into()),
                egui::Event::Text(" ".into()),
            ],
        );
        assert_eq!(
            app.tabs[app.active.unwrap()].state.doc.text(),
            expected,
            "{name}: no stale-prefix completion may duplicate the final typed character"
        );
    }
}

#[test]
fn single_python_context_character_still_commits_but_earlier_text_does_not() {
    for (events, expected) in [
        (vec![egui::Event::Text(" ".into())], "value = 1\nvalue "),
        (
            vec![egui::Event::Text("u".into()), egui::Event::Text(" ".into())],
            "value = 1\nvalu ",
        ),
    ] {
        let (_root, mut app, ctx) = document("owned.py", "value = 1\nval");
        app.open_completion(false);
        app.completion.selected = app
            .completion
            .items
            .iter()
            .position(|candidate| candidate.label == "value")
            .expect("real Python local candidate");
        frame(&mut app, &ctx, 0.04, events);
        assert_eq!(app.tabs[app.active.unwrap()].state.doc.text(), expected);
    }
}
