//! Headless tests for editor commands (roadmap §1.2).

use rustpy_core::{Position, TextSize};

use super::state::{Caret, EditOptions, EditorState, Language};

fn ed(text: &str) -> EditorState {
    EditorState::from_text(text, Language::Python)
}

fn ts(n: u32) -> TextSize {
    TextSize::new(n)
}

fn opts() -> EditOptions {
    EditOptions::default()
}

fn caret_at(e: &mut EditorState, line: u32, col: u32) {
    e.move_primary_to(Position::new(line, col));
}

#[test]
fn typing_and_auto_close() {
    let mut e = ed("");
    let o = opts();
    e.insert_text("f", &o);
    e.insert_text("(", &o);
    assert_eq!(e.doc.text(), "f()");
    assert_eq!(e.primary().head(), ts(2));
    e.insert_text("x", &o);
    e.insert_text(")", &o); // types over the auto-inserted paren
    assert_eq!(e.doc.text(), "f(x)");
    assert_eq!(e.primary().head(), ts(4));
    e.insert_text("\"", &o);
    assert_eq!(e.doc.text(), "f(x)\"\"");
    e.insert_text("s", &o);
    e.insert_text("\"", &o);
    assert_eq!(e.doc.text(), "f(x)\"s\"");
    // Undo merges consecutive typing into one step for plain chars.
    let mut e = ed("");
    e.insert_text("a", &o);
    e.insert_text("b", &o);
    e.insert_text("c", &o);
    assert!(e.undo());
    assert_eq!(e.doc.text(), "");
}

#[test]
fn surround_selection_with_quotes() {
    let mut e = ed("hello world");
    e.set_carets(vec![Caret::new(ts(0), ts(5))]);
    e.insert_text("'", &opts());
    assert_eq!(e.doc.text(), "'hello' world");
    assert_eq!(e.primary().range(), rustpy_core::TextRange::new(ts(1), ts(6)));
}

#[test]
fn newline_auto_indent_python() {
    let o = opts();
    let mut e = ed("def f():");
    e.move_doc_end(false);
    e.newline(&o);
    assert_eq!(e.doc.text(), "def f():\n    ");
    e.insert_text("return 1", &o);
    e.newline(&o);
    assert_eq!(e.doc.text(), "def f():\n    return 1\n", "dedent after return");
    // Between brackets.
    let mut e = ed("x = [");
    e.move_doc_end(false);
    e.insert_text("]", &o); // no auto-close partner existed, so just a `]`
    assert_eq!(e.doc.text(), "x = []");
    caret_at(&mut e, 0, 5);
    e.newline(&o);
    assert_eq!(e.doc.text(), "x = [\n    \n]");
    assert_eq!(e.primary_position(), Position::new(1, 4));
}

#[test]
fn backspace_smart_and_pairs() {
    let o = opts();
    let mut e = ed("        x");
    caret_at(&mut e, 0, 8);
    e.backspace(&o);
    assert_eq!(e.doc.text(), "    x");
    let mut e = ed("f()");
    caret_at(&mut e, 0, 2);
    e.backspace(&o);
    assert_eq!(e.doc.text(), "f");
    let mut e = ed("ab");
    e.set_carets(vec![Caret::new(ts(0), ts(2))]);
    e.backspace(&o);
    assert_eq!(e.doc.text(), "");
}

#[test]
fn tab_and_unindent() {
    let o = opts();
    let mut e = ed("a\nb\nc");
    e.set_carets(vec![Caret::new(ts(0), ts(4))]);
    e.tab(&o);
    assert_eq!(e.doc.text(), "    a\n    b\nc", "selection ending at column 0 excludes that line");
    e.set_carets(vec![Caret::new(ts(0), ts(13))]);
    e.tab(&o);
    assert_eq!(e.doc.text(), "        a\n        b\n    c");
    e.unindent_lines(&o);
    e.unindent_lines(&o);
    assert_eq!(e.doc.text(), "a\nb\nc");
    let mut e = ed("ab");
    caret_at(&mut e, 0, 1);
    e.tab(&o);
    assert_eq!(e.doc.text(), "a   b", "tab fills to next stop");
}

#[test]
fn duplicate_delete_move_join() {
    let o = opts();
    let mut e = ed("one\ntwo\nthree");
    caret_at(&mut e, 1, 1);
    e.duplicate();
    assert_eq!(e.doc.text(), "one\ntwo\ntwo\nthree");
    assert_eq!(e.primary_position(), Position::new(2, 1));
    e.delete_lines();
    assert_eq!(e.doc.text(), "one\ntwo\nthree");
    e.move_lines(false);
    assert_eq!(e.doc.text(), "one\nthree\ntwo");
    assert_eq!(e.primary_position().line, 1, "caret follows the moved line");
    e.move_lines(false);
    assert_eq!(e.doc.text(), "three\none\ntwo");
    e.move_lines(false); // already at top: no-op
    assert_eq!(e.doc.text(), "three\none\ntwo");
    e.move_lines(true);
    assert_eq!(e.doc.text(), "one\nthree\ntwo");
    caret_at(&mut e, 0, 0);
    e.join_lines();
    assert_eq!(e.doc.text(), "one three\ntwo");
    let mut e = ed("# a\n# b");
    e.join_lines();
    assert_eq!(e.doc.text(), "# a b");
    let _ = o;
}

#[test]
fn comment_toggle() {
    let mut e = ed("    x = 1\n    y = 2\n");
    e.set_carets(vec![Caret::new(ts(0), ts(14))]);
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "    # x = 1\n    # y = 2\n");
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "    x = 1\n    y = 2\n");
    // Single line without selection moves the caret down.
    let mut e = ed("a\nb\n");
    e.toggle_line_comment();
    assert_eq!(e.doc.text(), "# a\nb\n");
    assert_eq!(e.primary_position().line, 1);
}

#[test]
fn multi_caret_typing_and_paste() {
    let o = opts();
    let mut e = ed("a\nb\nc");
    e.set_carets(vec![Caret::at(ts(1)), Caret::at(ts(3)), Caret::at(ts(5))]);
    e.insert_text("!", &o);
    assert_eq!(e.doc.text(), "a!\nb!\nc!");
    assert_eq!(e.carets.len(), 3);
    e.paste("1\n2\n3", &o);
    assert_eq!(e.doc.text(), "a!1\nb!2\nc!3");
    e.undo();
    assert_eq!(e.doc.text(), "a!\nb!\nc!");
    assert_eq!(e.carets.len(), 3);
}

#[test]
fn word_movement_and_selection() {
    let o = opts();
    let mut e = ed("foo_bar(baz, qux)");
    e.move_word_right(false, &o);
    assert_eq!(e.primary().head(), ts(7));
    e.move_word_right(false, &o);
    assert_eq!(e.primary().head(), ts(8));
    e.move_word_right(true, &o);
    assert_eq!(e.doc.slice(e.primary().range()), "baz");
    e.move_doc_end(false);
    e.move_word_left(false, &o);
    assert_eq!(e.primary().head(), ts(16));
    let mut e = ed("fooBarBaz x");
    let mut o2 = opts();
    o2.camel_humps = true;
    e.move_word_right(false, &o2);
    assert_eq!(e.primary().head(), ts(3));
}

#[test]
fn smart_home_and_vertical_goal_column() {
    let o = opts();
    let mut e = ed("    code here\nx\n    longer line");
    caret_at(&mut e, 0, 13);
    e.move_line_start(false, &o);
    assert_eq!(e.primary_position(), Position::new(0, 4));
    e.move_line_start(false, &o);
    assert_eq!(e.primary_position(), Position::new(0, 0));
    caret_at(&mut e, 0, 10);
    e.move_vertical(1, false);
    assert_eq!(e.primary_position(), Position::new(1, 1));
    e.move_vertical(1, false);
    assert_eq!(e.primary_position(), Position::new(2, 10), "goal column restored");
}

#[test]
fn occurrences_and_extend_selection() {
    let mut e = ed("x = x + x\nx");
    e.add_selection_for_next_occurrence();
    assert_eq!(e.doc.slice(e.primary().range()), "x");
    e.add_selection_for_next_occurrence();
    e.add_selection_for_next_occurrence();
    assert_eq!(e.carets.len(), 3);
    e.select_all_occurrences();
    assert_eq!(e.carets.len(), 4);
    e.collapse_to_primary();
    assert_eq!(e.carets.len(), 1);
    let mut e = EditorState::from_text("  hello world\n", Language::PlainText);
    caret_at(&mut e, 0, 3);
    e.extend_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "hello");
    e.extend_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "hello world");
    e.extend_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "  hello world");
    e.shrink_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "hello world");
}

#[test]
fn syntax_aware_extend_and_navigation() {
    let mut e = ed("def f(x):\n    return g(x + 1)\n\nclass C:\n    pass\n");
    caret_at(&mut e, 1, 13);
    e.extend_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "x");
    e.extend_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "x + 1");
    e.extend_selection();
    e.extend_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "g(x + 1)");
    e.extend_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "return g(x + 1)");
    e.shrink_selection();
    assert_eq!(e.doc.slice(e.primary().range()), "g(x + 1)");
    caret_at(&mut e, 0, 0);
    e.move_to_definition(true);
    assert_eq!(e.primary_position().line, 3);
    e.move_to_definition(false);
    assert_eq!(e.primary_position().line, 0);
    assert!(e.diagnostics().is_empty());
    let mut bad = ed("x = (1,\ny = 2\nif\n");
    assert!(!bad.diagnostics().is_empty());
    assert!(bad.move_to_error(true).is_some());
    assert_eq!(e.structure().len(), 2);
    caret_at(&mut e, 1, 12);
    assert_eq!(e.breadcrumbs().iter().map(|c| c.0.clone()).collect::<Vec<_>>(), vec!["f()"]);
    assert_eq!(e.fold_regions().len(), 2);
    e.toggle_fold_at_line(0);
    assert_eq!(e.hidden_line_ranges(), vec![(1, 1)]);
    e.reveal_offset(e.doc.position_to_offset(Position::new(1, 0)));
    assert!(e.hidden_line_ranges().is_empty());
}

#[test]
fn copy_cut_whole_line_and_toggle_case() {
    let mut e = ed("alpha\nbeta\n");
    caret_at(&mut e, 0, 2);
    assert_eq!(e.copy_text(), "alpha\n");
    let cut = e.cut();
    assert_eq!(cut, "alpha\n");
    assert_eq!(e.doc.text(), "beta\n");
    e.toggle_case();
    assert_eq!(e.doc.text(), "BETA\n");
    e.toggle_case();
    assert_eq!(e.doc.text(), "beta\n");
}

#[test]
fn find_and_replace() {
    let mut e = ed("ab AB ab");
    assert!(e.find_next("ab", false, false));
    assert_eq!(e.primary().range(), rustpy_core::TextRange::new(ts(0), ts(2)));
    assert!(e.find_next("ab", false, false));
    assert_eq!(e.primary().range(), rustpy_core::TextRange::new(ts(3), ts(5)));
    assert_eq!(e.find_all("ab", true).len(), 2);
    assert_eq!(e.replace_all("ab", "x", false), 3);
    assert_eq!(e.doc.text(), "x x x");
    assert!(!e.find_next("zzz", false, false));
}

#[test]
fn go_to_line_and_clone_caret() {
    let mut e = ed("l1\nl2\nl3");
    e.go_to_line(3, Some(2));
    assert_eq!(e.primary_position(), Position::new(2, 1));
    e.clone_caret(false);
    assert_eq!(e.carets.len(), 2);
    e.clone_caret(false);
    assert_eq!(e.carets.len(), 3);
    e.clone_caret(false); // top reached
    assert_eq!(e.carets.len(), 3);
}
