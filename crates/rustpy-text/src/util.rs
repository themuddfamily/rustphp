//! Small text helpers shared by the editor and language services.

use unicode_width::UnicodeWidthChar;

/// Visual width of `c` in columns, treating tabs as `tab_size` and
/// control characters as width 1 (rendered as placeholders).
pub fn char_width(c: char, tab_size: usize, column: usize) -> usize {
    match c {
        '\t' => tab_size - (column % tab_size),
        c if c.is_control() => 1,
        c => c.width().unwrap_or(1).max(1),
    }
}

/// Returns the leading whitespace of a line.
pub fn leading_whitespace(line: &str) -> &str {
    let end = line.find(|c: char| c != ' ' && c != '\t').unwrap_or(line.len());
    &line[..end]
}

/// Visual indentation width (in columns) of a line.
pub fn indent_width(line: &str, tab_size: usize) -> usize {
    let mut col = 0;
    for c in leading_whitespace(line).chars() {
        col += char_width(c, tab_size, col);
    }
    col
}

/// Builds an indentation string of `columns` columns.
pub fn make_indent(columns: usize, use_tabs: bool, tab_size: usize) -> String {
    if use_tabs && tab_size > 0 {
        let mut s = "\t".repeat(columns / tab_size);
        s.push_str(&" ".repeat(columns % tab_size));
        s
    } else {
        " ".repeat(columns)
    }
}

/// True if the whole line is whitespace.
pub fn is_blank(line: &str) -> bool {
    line.chars().all(char::is_whitespace)
}

/// Classifies a character for word-boundary movement (Ctrl+Left/Right).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum CharClass {
    Whitespace,
    Word,
    Punctuation,
}

pub fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if rustpy_core::is_ident_continue(c) {
        CharClass::Word
    } else {
        CharClass::Punctuation
    }
}

/// Whether `prev` → `next` is a camel-hump boundary (`fooBar`, `HTTPServer`).
pub fn is_camel_hump(prev: char, next: char, after_next: Option<char>) -> bool {
    (prev.is_lowercase() && next.is_uppercase())
        || (prev.is_uppercase() && next.is_uppercase() && after_next.is_some_and(|c| c.is_lowercase()))
        || (prev.is_alphabetic() && next.is_numeric())
        || (prev.is_numeric() && next.is_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_and_width() {
        assert_eq!(indent_width("    x", 4), 4);
        assert_eq!(indent_width("\t x", 4), 5);
        assert_eq!(make_indent(6, true, 4), "\t  ");
        assert_eq!(char_width('\t', 4, 2), 2);
    }

    #[test]
    fn camel_humps() {
        assert!(is_camel_hump('o', 'B', Some('a')));
        assert!(is_camel_hump('P', 'S', Some('e')));
        assert!(!is_camel_hump('T', 'T', Some('P')));
    }
}
