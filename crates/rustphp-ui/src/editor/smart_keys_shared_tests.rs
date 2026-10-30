//! PHP/neutral fixtures stay active when Python smart-key code is excluded.
use super::state::{EditOptions, EditorState, Language};
use rustphp_core::Position;
fn ed(text: &str) -> EditorState {
    EditorState::from_text(text, Language::Python)
}
#[test]
fn php_opening_tag_closes_with_one_undo_step() {
    let options = EditOptions::default();
    let mut editor = EditorState::from_text("<", Language::Php);
    editor.move_doc_end(false);
    editor.insert_text("?", &options);
    assert_eq!(editor.doc.text(), "<??>");
    assert_eq!(editor.primary_position(), Position::new(0, 2));
    assert!(editor.undo());
    assert_eq!(editor.doc.text(), "<");
    assert!(editor.redo());
    assert_eq!(editor.doc.text(), "<??>");
}

#[test]
fn line_comment_generation_preferences_round_trip_original_indentation() {
    let source = "    first()\n    second()\n";
    let mut editor = ed(source);
    editor.select_all();
    editor.toggle_line_comment_with_style(true, false);
    assert_eq!(editor.doc.text(), "#    first()\n#    second()\n");
    editor.select_all();
    editor.toggle_line_comment_with_style(true, false);
    assert_eq!(editor.doc.text(), source);
    editor.select_all();
    editor.toggle_line_comment_with_style(false, true);
    assert_eq!(editor.doc.text(), "    # first()\n    # second()\n");
}

#[cfg(not(feature = "python"))]
#[test]
fn python_only_docstring_actions_report_unavailable_without_mutating_editor() {
    let mut editor = ed("def example():\n    \"\"\"\n    ");
    editor.move_doc_end(false);
    let before = editor.doc.text();
    let caret = editor.primary().head();
    let version = editor.doc.version();
    assert!(!editor.prepare_docstring_stub());
    editor.caret_to_docstring_summary();
    assert_eq!(editor.doc.text(), before);
    assert_eq!(editor.doc.version(), version);
    assert_eq!(editor.primary().head(), caret);
}

#[cfg(not(feature = "python"))]
#[test]
fn disabled_python_engine_does_not_indent_suites_insert_self_or_reindent_paste() {
    let options = EditOptions::default();
    let mut editor = ed("if condition:");
    editor.move_doc_end(false);
    editor.newline(&options);
    assert_eq!(editor.doc.text(), "if condition:\n");
    let mut editor = ed("class Example:\n    def method");
    editor.move_doc_end(false);
    editor.insert_text("(", &options);
    assert_eq!(editor.doc.text(), "class Example:\n    def method()");
    let mut editor = ed("    ");
    editor.move_doc_end(false);
    let piece = "  α()\n    beta()";
    let options = EditOptions {
        paste_indent_block: true,
        ..options
    };
    editor.paste(piece, &options);
    assert_eq!(editor.doc.text(), format!("    {piece}"));
}

#[cfg(not(feature = "python"))]
#[test]
fn shared_plain_text_shift_needs_no_python_classifier() {
    let options = EditOptions::default();
    let (shifted, replace_prefix) =
        super::paste_indent::shift_block("  α()\n    beta()", true, 4, &options);
    assert!(replace_prefix);
    assert_eq!(shifted, "    α()\n      beta()");
}
