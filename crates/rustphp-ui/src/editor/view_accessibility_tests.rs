//! Actual source-editor AccessKit tree, using the real keyboard view route.
use super::super::Language;
use super::*;
fn context() -> egui::Context {
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    ctx.enable_accesskit();
    ctx
}
fn frame(
    ctx: &egui::Context,
    state: &mut EditorState,
    view: &mut EditorView,
    time: f64,
    modifiers: egui::Modifiers,
    mut events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let settings = EditorSettings::default();
    let scheme = ColorScheme::darcula();
    let theme = UiTheme::dark();
    let opts = EditOptions::from_settings(&settings);
    let keymap = Keymap::default_keymap();
    let cfg = ViewConfig {
        scheme: &scheme,
        theme: &theme,
        settings: &settings,
        opts: &opts,
        keymap: &keymap,
        font_size: 14.0,
        search_highlights: &[],
        request_focus: true,
        run_lines: &[],
        line_changes: &[],
        breakpoints: &[],
        exec_line: None,
        inline_values: &[],
        bookmarks: &[],
        gutter_markers: &[],
        gutter_quick_fixes: &[],
        code_vision: None,
        annotations: None,
        coverage: &[],
        keyboard: true,
    };
    events.insert(0, egui::Event::ModifiersChanged(modifiers));
    let output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 300.0))),
            ..Default::default()
        },
        |ui| {
            show(ui, state, view, &cfg);
        },
    );
    let update = output
        .platform_output
        .accesskit_update
        .clone()
        .expect("enabled AccessKit");
    output.drop_without_applying_deltas();
    update
}

#[test]
fn focused_unicode_editor_announces_real_keyboard_selection_without_editing() {
    let ctx = context();
    let mut state = EditorState::from_text("α😀x", Language::Python);
    let mut view = EditorView::new(egui::Id::new("accessible-editor"));
    frame(&ctx, &mut state, &mut view, 0.0, Default::default(), vec![]);
    let mods = egui::Modifiers {
        shift: true,
        ..Default::default()
    };
    let update = frame(
        &ctx,
        &mut state,
        &mut view,
        0.1,
        mods,
        vec![egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }],
    );
    let node = update
        .nodes
        .iter()
        .find(|(id, _)| *id == view.id.with("announcement").accesskit_id())
        .expect("live region");
    let editor = update
        .nodes
        .iter()
        .find(|(id, _)| *id == view.id.accesskit_id())
        .expect("actual editor owner");
    assert_eq!(editor.1.role(), egui::accesskit::Role::Group);
    assert!(editor.1.children().contains(&node.0));
    assert_eq!(node.1.role(), egui::accesskit::Role::Status);
    assert_eq!(node.1.live(), Some(egui::accesskit::Live::Polite));
    assert!(node.1.label().unwrap().contains("Line 1, column 2"));
    assert!(node
        .1
        .label()
        .unwrap()
        .contains("Selection from line 1, column 1"));
    assert_eq!(state.doc.text(), "α😀x");
    assert!(!state.doc.can_undo());
}
#[test]
fn huge_unicode_line_announcement_is_bounded() {
    let state = EditorState::from_text(&"😀".repeat(100_000), Language::Python);
    let text = super::super::accessibility::status(&state);
    assert!(text.len() < 1000);
    assert!(text.contains("😀"));
}

fn text_runs(
    update: &egui::accesskit::TreeUpdate,
    view: &EditorView,
) -> (egui::accesskit::Node, Vec<egui::accesskit::Node>) {
    let doc_id = view.id.with("a11y-text").accesskit_id();
    let doc = update
        .nodes
        .iter()
        .find(|(id, _)| *id == doc_id)
        .map(|(_, n)| n.clone())
        .expect("editor text document");
    let runs = doc
        .children()
        .iter()
        .map(|c| {
            update
                .nodes
                .iter()
                .find(|(id, _)| id == c)
                .map(|(_, n)| n.clone())
                .expect("text run node")
        })
        .collect();
    (doc, runs)
}

fn assert_single_parents(update: &egui::accesskit::TreeUpdate) {
    let mut seen = std::collections::HashSet::new();
    for (_, n) in &update.nodes {
        for c in n.children() {
            assert!(seen.insert(*c), "duplicate child {c:?}");
        }
    }
}

#[test]
fn editor_exposes_php_text_runs_with_caret_selection_under_the_editor() {
    let ctx = context();
    let src = "<?php\nfunction greet(string $name): string\n{\n    return 'Hello ' . $name;\n}\n";
    let mut state = EditorState::from_text(src, Language::Php);
    let mut view = EditorView::new(egui::Id::new("accessible-php-editor"));
    frame(&ctx, &mut state, &mut view, 0.0, Default::default(), vec![]);
    let down = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    let update = frame(
        &ctx,
        &mut state,
        &mut view,
        0.1,
        Default::default(),
        vec![down(egui::Key::ArrowDown), down(egui::Key::End)],
    );
    assert_single_parents(&update);
    let editor = update
        .nodes
        .iter()
        .find(|(id, _)| *id == view.id.accesskit_id())
        .expect("editor");
    let doc_id = view.id.with("a11y-text").accesskit_id();
    assert!(editor.1.children().contains(&doc_id));
    let (doc, runs) = text_runs(&update, &view);
    assert_eq!(doc.role(), egui::accesskit::Role::Document);
    assert!(doc.is_read_only());
    assert!(doc.label().unwrap().contains("lines 1 to 6 of 6"));
    let text: String = runs.iter().map(|r| r.value().unwrap()).collect();
    assert_eq!(text, src);
    for r in &runs {
        assert_eq!(r.role(), egui::accesskit::Role::TextRun);
        // AccessKit only computes character boxes (AT-SPI extents, Orca flat
        // review) for runs with a direction, bounds, positions and widths.
        assert_eq!(
            r.text_direction(),
            Some(egui::accesskit::TextDirection::LeftToRight)
        );
        let value = r.value().unwrap();
        assert_eq!(r.character_lengths().len(), value.chars().count());
        assert_eq!(
            r.character_lengths()
                .iter()
                .map(|l| *l as usize)
                .sum::<usize>(),
            value.len()
        );
    }
    // Words of line 2: function, greet, (, string, $name, ), :, string.
    let line2 = &runs[1];
    assert_eq!(line2.word_starts(), &[0, 9, 14, 15, 22, 27, 28, 30]);
    // Caret at the end of line 2 (after ArrowDown, End): collapsed selection.
    let sel = doc.text_selection().expect("text selection");
    assert_eq!(sel.anchor, sel.focus);
    assert_eq!(sel.focus.node, doc.children()[1]);
    assert_eq!(
        sel.focus.character_index,
        "function greet(string $name): string".chars().count()
    );
    // The editor keeps focus; the document is not focusable.
    assert!(!doc.is_hidden());
    assert_eq!(update.focus, view.id.accesskit_id());
}

#[test]
fn selection_and_long_unicode_lines_map_to_bounded_linked_runs() {
    let ctx = context();
    let line = "é".repeat(450);
    let mut state = EditorState::from_text(&format!("<?php\n{line}\n"), Language::Php);
    let mut view = EditorView::new(egui::Id::new("accessible-long-line"));
    frame(&ctx, &mut state, &mut view, 0.0, Default::default(), vec![]);
    let off = state
        .doc
        .position_to_offset(rustphp_text::Position::new(1, 3));
    let end = state
        .doc
        .position_to_offset(rustphp_text::Position::new(1, 410));
    state.set_carets(vec![Caret {
        sel: rustphp_text::Selection {
            anchor: off,
            head: end,
        },
        goal_column: None,
    }]);
    let update = frame(&ctx, &mut state, &mut view, 0.1, Default::default(), vec![]);
    assert_single_parents(&update);
    let (doc, runs) = text_runs(&update, &view);
    // "<?php\n", three runs of 200, 200, 50 (+ newline), and the empty last line.
    assert_eq!(runs.len(), 5);
    assert_eq!(runs[4].value(), Some(""));
    let ids = doc.children().to_vec();
    assert_eq!(
        runs[1].character_lengths().len(),
        super::super::accessibility::RUN_CHARS
    );
    assert_eq!(runs[1].next_on_line(), Some(ids[2]));
    assert_eq!(runs[2].previous_on_line(), Some(ids[1]));
    assert_eq!(runs[3].next_on_line(), None);
    assert!(runs[3].value().unwrap().ends_with('\n'));
    assert!(runs[1].character_lengths().iter().all(|l| *l == 2));
    let sel = doc.text_selection().unwrap();
    assert_eq!((sel.anchor.node, sel.anchor.character_index), (ids[1], 3));
    assert_eq!((sel.focus.node, sel.focus.character_index), (ids[3], 10));
}

#[test]
fn huge_documents_expose_a_bounded_window_around_the_caret() {
    let ctx = context();
    let src: String = (0..20_000).map(|i| format!("$v{i} = {i};\n")).collect();
    let mut state = EditorState::from_text(&format!("<?php\n{src}"), Language::Php);
    let caret = state
        .doc
        .position_to_offset(rustphp_text::Position::new(15_000, 2));
    state.set_carets(vec![Caret {
        sel: rustphp_text::Selection::caret(caret),
        goal_column: None,
    }]);
    let mut view = EditorView::new(egui::Id::new("accessible-huge"));
    frame(&ctx, &mut state, &mut view, 0.0, Default::default(), vec![]);
    let update = frame(&ctx, &mut state, &mut view, 0.1, Default::default(), vec![]);
    assert_single_parents(&update);
    let (doc, runs) = text_runs(&update, &view);
    assert!(runs.len() <= super::super::accessibility::TEXT_MAX_LINES);
    let text: String = runs.iter().map(|r| r.value().unwrap()).collect();
    assert!(text.contains("$v14999 = 14999;\n"));
    assert!(!text.contains("$v1 = 1;\n"));
    let sel = doc.text_selection().unwrap();
    let focus_run = runs
        .iter()
        .zip(doc.children())
        .find(|(_, id)| **id == sel.focus.node)
        .map(|(r, _)| r.value().unwrap().to_string())
        .unwrap();
    assert_eq!(focus_run, "$v14999 = 14999;\n");
    assert_eq!(sel.focus.character_index, 2);
    // Unchanged document and window: the cached runs are reused.
    let again = frame(&ctx, &mut state, &mut view, 0.2, Default::default(), vec![]);
    let (_, runs_again) = text_runs(&again, &view);
    assert_eq!(runs_again.len(), runs.len());
}

fn text_run<'a>(
    update: &'a egui::accesskit::TreeUpdate,
    view: &EditorView,
    line: usize,
) -> Option<&'a egui::accesskit::Node> {
    let id = view.id.with(("a11y-text-run", line, 0usize)).accesskit_id();
    update
        .nodes
        .iter()
        .find(|(n, _)| *n == id)
        .map(|(_, node)| node)
}

fn words(node: &egui::accesskit::Node) -> Vec<String> {
    let chars: Vec<char> = node.value().unwrap_or_default().chars().collect();
    let starts: Vec<usize> = node.word_starts().iter().map(|s| *s as usize).collect();
    starts
        .iter()
        .enumerate()
        .map(|(i, &start)| {
            let end = starts.get(i + 1).copied().unwrap_or(chars.len());
            chars[start..end]
                .iter()
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

#[test]
fn php_text_runs_split_words_at_operators_and_punctuation() {
    let ctx = context();
    let source = "<?php\nconst VALUE = 42;\n$total += foo($value, 'a')->bar();\n";
    let mut state = EditorState::from_text(source, Language::Php);
    let mut view = EditorView::new(egui::Id::new("accessible-words"));
    frame(&ctx, &mut state, &mut view, 0.0, Default::default(), vec![]);
    let update = frame(&ctx, &mut state, &mut view, 0.1, Default::default(), vec![]);
    let line = |n| words(text_run(&update, &view, n).expect("text run"));
    assert_eq!(line(0), vec!["<?", "php"]);
    assert_eq!(line(1), vec!["const", "VALUE", "=", "42", ";"]);
    assert_eq!(
        line(2),
        vec![
            "$total", "+=", "foo", "(", "$value", ",", "'", "a", "'", ")", "->", "bar", "(", ")",
            ";"
        ]
    );
}

#[test]
fn visible_text_runs_carry_screen_bounds_that_follow_scrolling() {
    let ctx = context();
    let source: String = (0..200).map(|i| format!("$v{i} = {i};\n")).collect();
    let mut state = EditorState::from_text(&source, Language::Php);
    let mut view = EditorView::new(egui::Id::new("accessible-bounds"));
    let wheel = |delta: f32| {
        vec![
            egui::Event::PointerMoved(Pos2::new(300.0, 150.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, delta),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(&ctx, &mut state, &mut view, 0.0, Default::default(), vec![]);
    let top = frame(&ctx, &mut state, &mut view, 0.1, Default::default(), vec![]);
    let first = text_run(&top, &view, 0)
        .and_then(|n| n.bounds())
        .expect("line 1 painted");
    frame(
        &ctx,
        &mut state,
        &mut view,
        0.2,
        Default::default(),
        wheel(-600.0),
    );
    let update = frame(&ctx, &mut state, &mut view, 0.3, Default::default(), vec![]);
    let (shown_first, shown_last) = view.visible_lines.expect("visible lines");
    assert!(shown_first > 5, "scrolled: {shown_first}");
    // Lines scrolled away keep their text but have no bounds.
    assert!(text_run(&update, &view, 0).is_some_and(|n| n.bounds().is_none()));
    let mut previous_y = f64::MIN;
    for line in shown_first..=shown_last.min(shown_first + 5) {
        let run = text_run(&update, &view, line).expect("visible run");
        let bounds = run.bounds().expect("visible line has bounds");
        assert!(bounds.y0 > previous_y, "line {line} below the previous one");
        assert!(bounds.y1 > bounds.y0 && bounds.x1 > bounds.x0);
        assert!(
            bounds.y0 >= -1.0 && bounds.y1 <= 301.0,
            "on screen: {bounds:?}"
        );
        previous_y = bounds.y0;
        // One position and width per character (the newline has zero width).
        let chars = run.value().unwrap().chars().count();
        assert_eq!(run.character_positions().map(<[f32]>::len), Some(chars));
        let widths = run.character_widths().unwrap();
        assert!(widths[0] > 0.0 && *widths.last().unwrap() == 0.0);
        assert!(run
            .character_positions()
            .unwrap()
            .windows(2)
            .all(|w| w[0] <= w[1]));
    }
    // The first visible line now sits where line 1 was before the scroll.
    let now = text_run(&update, &view, shown_first)
        .and_then(|n| n.bounds())
        .unwrap();
    assert!((now.x0 - first.x0).abs() < 0.5);
    assert!(now.y0 <= first.y0 + 25.0);
}
