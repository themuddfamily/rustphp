use super::*;
use crate::editor::{state::EditOptions, Language};

fn editor(text: &str) -> EditorState {
    let mut state = EditorState::from_text(text, Language::PlainText);
    state.set_virtual_space_enabled(true);
    state
}
fn position(line: u32, column: u32) -> VirtualCaret {
    let head = Position::new(line, column);
    VirtualCaret { anchor: head, head }
}

#[test]
fn general_navigation_keeps_unicode_columns_without_editing_or_crossing_eol() {
    let mut state = editor("π😀\nx\nlong");
    state.set_virtual_carets(vec![position(0, 2)]);
    state.move_right(false);
    state.move_right(false);
    assert_eq!(state.virtual_caret(0), position(0, 4));
    assert_eq!(state.primary().head(), TextSize::new(6));
    state.move_vertical(1, false);
    assert_eq!(state.virtual_caret(0), position(1, 4));
    state.move_left(false);
    assert_eq!(state.virtual_caret(0), position(1, 3));
    state.move_vertical(1, false);
    assert_eq!(state.virtual_caret(0), position(2, 3));
    assert_eq!(state.doc.text(), "π😀\nx\nlong");
    assert!(!state.doc.can_undo());
}

#[test]
fn typing_materializes_shared_line_padding_once_and_undo_restores_virtual_carets() {
    let mut state = editor("π😀\nx");
    state.set_virtual_carets(vec![position(0, 5), position(0, 3), position(1, 2)]);
    assert_eq!(state.carets.len(), 3);
    let before: Vec<_> = (0..3).map(|i| state.virtual_caret(i)).collect();
    state.insert_text("Ω", &EditOptions::default());
    assert_eq!(state.doc.text(), "π😀 Ω  Ω\nx Ω");
    assert!(state.undo());
    assert_eq!(state.doc.text(), "π😀\nx");
    assert_eq!(
        (0..3).map(|i| state.virtual_caret(i)).collect::<Vec<_>>(),
        before
    );
    assert!(!state.doc.can_undo());
    assert!(state.redo());
    assert_eq!(state.doc.text(), "π😀 Ω  Ω\nx Ω");
}

#[test]
fn virtual_selection_copy_and_replace_are_real_command_routes() {
    let mut state = editor("π😀");
    state.set_virtual_carets(vec![VirtualCaret {
        anchor: Position::new(0, 3),
        head: Position::new(0, 6),
    }]);
    assert!(state.has_selection());
    assert_eq!(state.copy_text(), "   ");
    assert_eq!(state.copy_payload().pieces, Some(vec!["   ".into()]));
    state.insert_text("Ω", &EditOptions::default());
    assert_eq!(state.doc.text(), "π😀 Ω");
    assert!(state.undo());
    assert_eq!(state.doc.text(), "π😀");
    assert_eq!(state.virtual_caret(0).head.column, 6);
}

#[test]
fn mixed_real_and_virtual_backspace_and_delete_preserve_neighboring_lines() {
    let mut state = editor("π😀\nxy");
    state.set_virtual_carets(vec![position(0, 5), position(1, 2)]);
    state.backspace(&EditOptions::default());
    assert_eq!(state.doc.text(), "π😀\nx");
    assert_eq!(state.virtual_caret(0).head.column, 4);
    state.delete_forward();
    assert_eq!(state.doc.text(), "π😀\nx");
    state.set_virtual_carets(vec![position(0, 4)]);
    state.backspace(&EditOptions::default());
    assert_eq!(state.virtual_caret(0), position(0, 3));
    assert_eq!(state.doc.text(), "π😀\nx");
}

#[test]
fn readonly_virtual_edit_refuses_before_padding_and_disabled_mode_clips() {
    let mut state = editor("π😀");
    state.set_virtual_carets(vec![position(0, 7)]);
    state.doc.set_read_only(true);
    state.insert_text("Ω", &EditOptions::default());
    assert_eq!(state.doc.text(), "π😀");
    assert_eq!(state.virtual_caret(0), position(0, 7));
    assert!(state.take_read_only_refusal());
    assert!(!state.doc.can_undo());
    state.set_virtual_space_enabled(false);
    state.move_right(false);
    assert_eq!(state.primary().head(), state.doc.len());
    assert_eq!(state.virtual_caret(0), position(0, 2));
}

#[test]
fn sticky_selection_extends_all_navigation_without_shift_and_escape_ends_it() {
    let mut state = editor("one two\nπ😀");
    state.set_virtual_carets(vec![position(0, 3)]);
    state.toggle_sticky_selection();
    state.move_word_right(false, &EditOptions::default());
    assert_eq!(state.primary().sel.anchor, TextSize::new(3));
    assert!(state.has_selection());
    state.move_vertical(1, false);
    assert_eq!(state.virtual_caret(0).anchor, Position::new(0, 3));
    assert!(state.cancel_sticky_selection());
    assert!(!state.sticky_selection);
    assert!(!state.has_selection());
    assert!(!state.cancel_sticky_selection());
    state.move_left(false);
    assert!(!state.has_selection());
    assert_eq!(state.doc.text(), "one two\nπ😀");
}

#[test]
fn payload_paste_and_enter_materialize_virtual_space_in_one_undo_step() {
    let mut state = editor("π\nx");
    state.set_virtual_carets(vec![position(0, 3), position(1, 2)]);
    let payload = crate::editor::commands::clipboard_payload::ClipboardPayload {
        text: "A\n😀".into(),
        pieces: Some(vec!["A".into(), "😀".into()]),
    };
    state.paste_payload(&payload.text, Some(&payload), &EditOptions::default());
    assert_eq!(state.doc.text(), "π  A\nx 😀");
    assert!(state.undo());
    assert_eq!(state.doc.text(), "π\nx");
    state.set_virtual_carets(vec![position(0, 3)]);
    state.newline(&EditOptions::default());
    assert_eq!(state.doc.text(), "π  \n\nx");
    assert!(state.undo());
    assert_eq!(state.doc.text(), "π\nx");
}
