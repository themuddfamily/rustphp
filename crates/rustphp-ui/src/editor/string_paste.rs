//! Immutable choices for pasting literal clipboard text into ordinary Python
//! and PHP strings. The caller binds a prompt to document identity/version/selections,
//! then applies one chosen edit as one Paste unit, or cancels without mutation.
use super::{EditorState, Language};
use rustphp_core::{TextRange, TextSize};
#[cfg(feature = "python")]
use rustphp_syntax::{ast, ast::AstNode};
use rustphp_text::Edit;

#[derive(Clone, Debug)]
pub(crate) struct StringPasteChoice {
    pub edit: Edit,
    pub caret: TextSize,
}
#[derive(Clone, Debug)]
pub(crate) struct StringPastePlan {
    pub escaped: StringPasteChoice,
    pub raw: Option<StringPasteChoice>,
    /// Literal Unicode clipboard text inserted into the decoded existing value.
    pub value: String,
}

/// No live text, history, clipboard or selection mutation. None means the
/// ordinary paste path remains responsible; it never means discard the paste.
pub(crate) fn prepare(state: &EditorState, clipboard: &str) -> Option<StringPastePlan> {
    if !matches!(state.language, Language::Python | Language::Php)
        || state.doc.is_read_only()
        || state.is_large_file()
        || state.carets.len() != 1
        || state.column_mode
        || state.block.is_some()
        || (0..state.carets.len()).any(|i| {
            let virtual_caret = state.virtual_caret(i);
            virtual_caret.anchor != state.doc.offset_to_position(state.carets[i].sel.anchor)
                || virtual_caret.head != state.doc.offset_to_position(state.carets[i].head())
        })
        || clipboard.is_empty()
    {
        return None;
    }
    let source = state.doc.text();
    if source.len() > 1024 * 1024 || clipboard.len() > 1024 * 1024 {
        return None;
    }
    let selection = state.primary().range();
    if state.language == Language::Php {
        return prepare_php(&source, selection, clipboard);
    }
    #[cfg(feature = "python")]
    {
        prepare_python(&source, selection, clipboard)
    }
    #[cfg(not(feature = "python"))]
    {
        let _ = (source, selection, clipboard);
        None
    }
}

#[cfg(feature = "python")]
fn prepare_python(source: &str, selection: TextRange, clipboard: &str) -> Option<StringPastePlan> {
    let parsed = rustphp_syntax::parse(source);
    let literal = parsed
        .syntax_node()
        .descendants()
        .filter_map(ast::StringExpr::cast)
        .find(|s| s.content_range().contains_range(selection))?;
    let token = literal.raw_text();
    let prefix = literal.prefix();
    if !matches!(prefix.as_str(), "" | "u" | "r") {
        return None;
    }
    let body = &token[prefix.len()..];
    let quote = if body.starts_with("\"\"\"") {
        "\"\"\""
    } else if body.starts_with("'''") {
        "'''"
    } else if body.starts_with('"') {
        "\""
    } else {
        "'"
    };
    if body.len() < quote.len() * 2 || !body.ends_with(quote) {
        return None;
    }
    let content = literal.content_range();
    let inner = &token[prefix.len() + quote.len()..token.len() - quote.len()];
    let start = usize::from(selection.start() - content.start());
    let end = usize::from(selection.end() - content.start());
    let left = inner.get(..start)?;
    let right = inner.get(end..)?;
    if !literal.is_raw() && (!safe_segment(left) || !safe_segment(right) || !safe_segment(inner)) {
        return None;
    }
    let decode = |s: &str| ast::decode_string_literal(&format!("{prefix}{quote}{s}{quote}"));
    let left = decode(left);
    let right = decode(right);
    // Document accepts LF-normalized edits: explicitly normalize clipboard too.
    let clipboard = rustphp_text::LineEnding::normalize_to_lf(clipboard);
    let value = format!("{left}{clipboard}{right}");
    let escaped_prefix = if prefix == "u" { "u" } else { "" };
    let encoded_left = escape(&left, quote);
    let encoded_paste = escape(&clipboard, quote);
    let escaped_text = format!(
        "{escaped_prefix}{quote}{encoded_left}{encoded_paste}{}{quote}",
        escape(&right, quote)
    );
    let range = literal.text_range();
    let escaped = choice(
        range,
        escaped_text,
        escaped_prefix.len() + quote.len() + encoded_left.len() + encoded_paste.len(),
        &value,
    )?;
    let raw = if !value.contains(quote)
        && !value.contains('\r')
        && !value.contains('\0')
        && (quote.len() == 3 || !value.contains('\n'))
        && value
            .chars()
            .rev()
            .take_while(|c| *c == '\\')
            .count()
            .is_multiple_of(2)
    {
        choice(
            range,
            format!("r{quote}{value}{quote}"),
            1 + quote.len() + left.len() + clipboard.len(),
            &value,
        )
    } else {
        None
    };
    Some(StringPastePlan {
        escaped,
        raw,
        value,
    })
}

fn prepare_php(source: &str, selection: TextRange, clipboard: &str) -> Option<StringPastePlan> {
    use rustphp_syntax::php::PhpTokenKind as K;

    let token = rustphp_syntax::php::tokenize(source)
        .0
        .into_iter()
        .find(|token| {
            token.kind == K::ConstantEncapsedString
                && token.range.len() >= TextSize::new(2)
                && TextRange::new(
                    token.range.start() + TextSize::new(1),
                    token.range.end() - TextSize::new(1),
                )
                .contains_range(selection)
        })?;
    let text = token.text(source);
    let quote = *text.as_bytes().first()?;
    if !matches!(quote, b'\'' | b'"') || text.as_bytes().last() != Some(&quote) {
        return None;
    }
    let clipboard = rustphp_text::LineEnding::normalize_to_lf(clipboard);
    if !clipboard.bytes().any(|byte| {
        byte == b'\\'
            || byte == quote
            || (quote == b'"' && (byte == b'$' || byte.is_ascii_control()))
    }) {
        return None;
    }
    let content_start = usize::from(token.range.start()) + 1;
    let content_end = usize::from(token.range.end()) - 1;
    let content = source.get(content_start..content_end)?;
    let start = usize::from(selection.start()).checked_sub(content_start)?;
    let end = usize::from(selection.end()).checked_sub(content_start)?;
    if !content.is_char_boundary(start)
        || !content.is_char_boundary(end)
        || !php_escape_boundary(content, start, quote)
        || !php_escape_boundary(content, end, quote)
    {
        return None;
    }
    let encoded = escape_php(&clipboard, quote);
    Some(StringPastePlan {
        escaped: StringPasteChoice {
            edit: Edit::replace(selection, encoded.clone()),
            caret: selection.start() + TextSize::new(encoded.len() as u32),
        },
        raw: None,
        value: clipboard.into_owned(),
    })
}

fn php_escape_boundary(content: &str, boundary: usize, quote: u8) -> bool {
    let bytes = content.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        let mut end = (at + 2).min(bytes.len());
        if quote == b'"' && end <= bytes.len() {
            match bytes.get(at + 1) {
                Some(b'x') => {
                    while end < bytes.len() && end < at + 4 && bytes[end].is_ascii_hexdigit() {
                        end += 1;
                    }
                }
                Some(b'0'..=b'7') => {
                    while end < bytes.len() && end < at + 4 && matches!(bytes[end], b'0'..=b'7') {
                        end += 1;
                    }
                }
                Some(b'u') if bytes.get(at + 2) == Some(&b'{') => {
                    if let Some(close) = bytes[at + 3..].iter().position(|byte| *byte == b'}') {
                        end = at + 4 + close;
                    }
                }
                _ => {}
            }
        }
        if at < boundary && boundary < end {
            return false;
        }
        at = end;
    }
    true
}

fn escape_php(value: &str, quote: u8) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\'' if quote == b'\'' => escaped.push_str("\\'"),
            '"' if quote == b'"' => escaped.push_str("\\\""),
            '$' if quote == b'"' => escaped.push_str("\\$"),
            '\n' if quote == b'"' => escaped.push_str("\\n"),
            '\r' if quote == b'"' => escaped.push_str("\\r"),
            '\t' if quote == b'"' => escaped.push_str("\\t"),
            '\0' if quote == b'"' => escaped.push_str("\\0"),
            ch if quote == b'"' && ch.is_control() => {
                escaped.push_str(&format!("\\x{:02X}", ch as u32));
            }
            ch => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(feature = "python")]
fn choice(range: TextRange, text: String, caret: usize, value: &str) -> Option<StringPasteChoice> {
    let parsed = rustphp_syntax::parse(&format!("x = {text}\n"));
    if !parsed.errors().is_empty() {
        return None;
    }
    let literal = parsed
        .syntax_node()
        .descendants()
        .find_map(ast::StringExpr::cast)?;
    if literal.raw_text() != text || literal.value() != value {
        return None;
    }
    Some(StringPasteChoice {
        edit: Edit::replace(range, text),
        caret: range.start() + TextSize::new(caret as u32),
    })
}
#[cfg(feature = "python")]
fn escape(value: &str, quote: &str) -> String {
    let delimiter = quote.chars().next().unwrap();
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\x00"),
            c if c == delimiter => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
/// Reject unsupported named escapes, invalid hex/surrogates, or a selection
/// splitting an escape. Existing syntax decoder is used only for proven input.
#[cfg(feature = "python")]
fn safe_segment(s: &str) -> bool {
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            continue;
        }
        let Some(c) = chars.next() else {
            return false;
        };
        let count = match c {
            'N' | '0'..='7' => return false,
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ => 0,
        };
        if count > 0 {
            let mut value = 0u32;
            for _ in 0..count {
                let Some(d) = chars.next().and_then(|c| c.to_digit(16)) else {
                    return false;
                };
                let Some(next) = value.checked_mul(16).and_then(|v| v.checked_add(d)) else {
                    return false;
                };
                value = next;
            }
            if char::from_u32(value).is_none() {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Caret, EditOptions};
    #[cfg(feature = "python")]
    fn at(source: &str, needle: &str) -> EditorState {
        let mut state = EditorState::from_text(source, Language::Python);
        let offset = source.find(needle).unwrap();
        state.set_carets(vec![Caret::at(TextSize::new(offset as u32))]);
        state
    }
    #[cfg(feature = "python")]
    fn apply(state: &mut EditorState, choice: StringPasteChoice) {
        assert!(state.apply(
            vec![choice.edit],
            vec![Caret::at(choice.caret)],
            rustphp_text::EditGroup::Separate,
            Some("Paste")
        ));
    }
    #[test]
    fn php_escaped_choices_preserve_literal_value_and_one_undo() {
        for (source, clipboard, expected) in [
            (
                "<?php\n$text = \"πEND\";\n",
                "C:\\new\"$name\n🙂",
                "<?php\n$text = \"πC:\\\\new\\\"\\$name\\n🙂END\";\n",
            ),
            (
                "<?php\n$text = 'πEND';\n",
                "O'Brien\\tail",
                "<?php\n$text = 'πO\\'Brien\\\\tailEND';\n",
            ),
        ] {
            let mut state = EditorState::from_text(source, Language::Php);
            let offset = source.find("END").unwrap();
            state.set_carets(vec![Caret::at(TextSize::new(offset as u32))]);
            let plan = prepare(&state, clipboard).unwrap();
            assert_eq!(plan.value, clipboard);
            assert!(plan.raw.is_none());
            let caret = plan.escaped.caret;
            assert!(state.apply(
                vec![plan.escaped.edit],
                vec![Caret::at(caret)],
                rustphp_text::EditGroup::Separate,
                Some("Paste")
            ));
            assert_eq!(state.doc.text(), expected);
            assert_eq!(state.primary().head(), caret);
            assert!(state.undo());
            assert_eq!(state.doc.text(), source);
            assert!(state.redo());
            assert_eq!(state.doc.text(), expected);
        }
    }

    #[test]
    fn php_prompt_refuses_safe_text_dynamic_strings_and_split_escapes() {
        let mut state = EditorState::from_text("<?php\n$text = 'πEND';\n", Language::Php);
        state.set_carets(vec![Caret::at(TextSize::new(
            state.doc.text().find("END").unwrap() as u32,
        ))]);
        assert!(prepare(&state, "$price").is_none());
        assert!(prepare(&state, "safe text").is_none());
        assert!(prepare(&state, "O'Brien").is_some());
        state.doc.set_read_only(true);
        assert!(prepare(&state, "O'Brien").is_none());
        state.doc.set_read_only(false);
        state.set_carets(vec![
            Caret::at(TextSize::new(5)),
            Caret::at(TextSize::new(6)),
        ]);
        assert!(prepare(&state, "O'Brien").is_none());

        for source in [
            "<p>outside.if</p>",
            "<?php\n// 'comment'",
            "<?php\n$text = <<<'END'\nbody\nEND;",
            "<?php\n$text = \"{$name}END\";",
        ] {
            let mut state = EditorState::from_text(source, Language::Php);
            let offset = source.find("END").unwrap_or(source.len());
            state.set_carets(vec![Caret::at(TextSize::new(offset as u32))]);
            assert!(prepare(&state, "'\"$\\").is_none(), "{source}");
        }
        let source = "<?php\n$text = \"\\x41END\";";
        let mut state = EditorState::from_text(source, Language::Php);
        let offset = source.find("x41").unwrap() + 1;
        state.set_carets(vec![Caret::at(TextSize::new(offset as u32))]);
        assert!(prepare(&state, "\"").is_none());
    }

    #[test]
    fn php_safe_literal_paste_preserves_quotes_unicode_and_one_undo() {
        for (source, text, expected) in [
            (
                "<?php\n$a = 'πEND';\n",
                "$price",
                "<?php\n$a = 'π$priceEND';\n",
            ),
            (
                "<?php\n$b = \"πEND\";\n",
                "cool",
                "<?php\n$b = \"πcoolEND\";\n",
            ),
        ] {
            let mut state = EditorState::from_text(source, Language::Php);
            let offset = source.find("END").unwrap();
            state.set_carets(vec![Caret::at(TextSize::new(offset as u32))]);
            assert!(prepare(&state, text).is_none());
            state.paste(text, &EditOptions::default());
            assert_eq!(state.doc.text(), expected);
            assert!(state.undo());
            assert_eq!(state.doc.text(), source);
            assert!(state.redo());
            assert_eq!(state.doc.text(), expected);
        }
    }
    #[cfg(feature = "python")]
    #[test]
    fn escaped_clipboard_preserves_unicode_quotes_backslashes_and_one_undo() {
        let original = "x = 'π-end'\n";
        let mut state = at(original, "-end");
        let before = state.selections();
        let plan = prepare(&state, "C:\\new\"\n🙂'").unwrap();
        assert_eq!(plan.value, "πC:\\new\"\n🙂'-end");
        assert!(plan.raw.is_none());
        apply(&mut state, plan.escaped);
        let result = state.doc.text();
        assert!(result.contains("C:\\\\new\"\\n🙂\\'"));
        assert!(state.undo());
        assert_eq!(state.doc.text(), original);
        assert_eq!(state.selections(), before);
        assert!(state.redo());
        assert_eq!(state.doc.text(), result);
    }
    #[cfg(feature = "python")]
    #[test]
    fn raw_conversion_preserves_decoded_existing_escape_and_actual_payload() {
        let mut state = at("x = \"a\\tbEND\"", "END");
        let plan = prepare(&state, "C:\\temp").unwrap();
        assert_eq!(plan.value, "a\tbC:\\tempEND");
        apply(&mut state, plan.raw.unwrap());
        assert_eq!(state.doc.text(), "x = r\"a\tbC:\\tempEND\"");
    }
    #[cfg(feature = "python")]
    #[test]
    fn selection_and_triple_quotes_preserve_surrounding_decoded_value() {
        let mut state = at("x = u'''αreplaceω'''", "replace");
        let start = state.primary().head();
        state.set_carets(vec![Caret::new(start, start + TextSize::new(7))]);
        let plan = prepare(&state, "one\r\ntwo").unwrap();
        assert_eq!(plan.value, "αone\ntwoω");
        assert!(plan.escaped.edit.text.starts_with("u'''"));
        apply(&mut state, plan.raw.unwrap());
        assert_eq!(state.doc.text(), "x = r'''αone\ntwoω'''");
    }
    #[cfg(feature = "python")]
    #[test]
    fn raw_availability_rejects_delimiters_odd_slashes_and_single_line_newlines() {
        for text in ["'", "tail\\", "a\nb"] {
            let mut state = at("x = 'END'", "END");
            state.set_carets(vec![Caret::at(TextSize::new(8))]);
            let plan = prepare(&state, text).unwrap();
            assert!(plan.raw.is_none(), "{text:?}");
        }
        let mut state = at("x = 'END'", "END");
        state.set_carets(vec![Caret::at(TextSize::new(8))]);
        assert!(prepare(&state, "tail\\\\").unwrap().raw.is_some());
    }
    #[cfg(feature = "python")]
    #[test]
    fn ambiguous_escapes_unsupported_contexts_and_guarded_editors_keep_normal_paste() {
        for source in [
            "x = f'END'",
            "x = b'END'",
            "x = '\\N{SPACE}END'",
            "x = '\\123END'",
            "x = '\\ud800END'",
        ] {
            assert!(prepare(&at(source, "END"), "x").is_none(), "{source}");
        }
        let mut state = at("x = 'END'", "END");
        state.doc.set_read_only(true);
        assert!(prepare(&state, "x").is_none());
        state.doc.set_read_only(false);
        state.set_carets(vec![
            Caret::at(TextSize::new(5)),
            Caret::at(TextSize::new(6)),
        ]);
        assert!(prepare(&state, "x").is_none());
        let state = at("x = '\\x41END'", "x41");
        assert!(
            prepare(&state, "x").is_none(),
            "selection must not split escape"
        );
    }
}
