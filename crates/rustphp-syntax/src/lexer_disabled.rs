//! PHP-only builds retain the token interface used by shared CST clients, but
//! do not compile or run the Python 3 tokenizer. A whole-source error token
//! preserves text offsets and gives callers an explicit unsupported diagnostic.

use rustphp_core::{Diagnostic, TextRange, TextSize};

use crate::syntax_kind::SyntaxKind::{self, ERROR_TOKEN};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: SyntaxKind,
    pub range: TextRange,
}

impl Token {
    pub fn len(&self) -> TextSize {
        self.range.len()
    }
}

pub fn tokenize(src: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let range = TextRange::new(TextSize::new(0), TextSize::of(src));
    (
        if src.is_empty() {
            Vec::new()
        } else {
            vec![Token {
                kind: ERROR_TOKEN,
                range,
            }]
        },
        vec![Diagnostic::error(
            range,
            "syntax",
            "Python tokenization requires the python feature",
        )],
    )
}

pub fn is_ident_start(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphabetic() || c == '_'
    } else {
        unicode_ident::is_xid_start(c)
    }
}

pub fn is_ident_continue(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else {
        unicode_ident::is_xid_continue(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_lexing_is_unavailable_without_losing_source_bytes() {
        let source = "name = '🐍'\n";
        let (tokens, errors) = tokenize(source);
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].kind, ERROR_TOKEN);
        assert_eq!(usize::from(tokens[0].len()), source.len());
        assert_eq!(errors.len(), 1);
        let parse = crate::parse(source);
        assert_eq!(parse.syntax_node().text().to_string(), source);
        assert!(!parse.errors().is_empty());
    }

    #[test]
    fn php_parser_keeps_its_native_tokens_and_cst() {
        let source = "<?php class Example { public function run(): int { return 1; } }";
        let parse = crate::php::parse(source);
        assert!(parse.errors().is_empty());
        assert_eq!(parse.syntax_node().text().to_string(), source);
    }
}
