//! RustPHP IDE syntax trees and independent bundled-language parsers.
//! Python and Python-template grammars require the `python` feature.
#![cfg_attr(
    not(feature = "python"),
    doc = r#"
Python-template parsers are absent from the PHP-only public engine surface:
```compile_fail
use rustphp_syntax::template::{parse, Dialect};
let _ = parse("{{ value }}", Dialect::Jinja);
```
```compile_fail
use rustphp_syntax::template_alternate::{parse, Engine};
let _ = parse("${value}", Engine::Mako);
```
"#
)]

#[cfg(feature = "python")]
pub mod ast;
pub mod blade;
#[cfg(feature = "python")]
pub mod doctest;
#[cfg(not(feature = "python"))]
#[path = "doctest_disabled.rs"]
pub mod doctest;
#[cfg(feature = "python")]
pub mod exports;
#[cfg(not(feature = "python"))]
#[path = "exports_disabled.rs"]
pub mod exports;
pub mod ini;
#[cfg(feature = "python")]
pub mod lexer;
#[cfg(not(feature = "python"))]
#[path = "lexer_disabled.rs"]
pub mod lexer;
pub mod literal_text;
#[cfg(feature = "python")]
pub mod parser;
#[cfg(not(feature = "python"))]
#[path = "parser_disabled.rs"]
pub mod parser;
pub mod php;
pub mod printer;
#[cfg(feature = "python")]
pub mod reparse;
#[cfg(not(feature = "python"))]
#[path = "reparse_disabled.rs"]
pub mod reparse;
mod reparse_diff;
pub mod rst;
pub mod smarty;
#[cfg(feature = "python")]
pub mod string_literal;
pub mod syntax_kind;
#[cfg(feature = "python")]
pub mod template;
#[cfg(feature = "python")]
pub mod template_builtin;
#[cfg(feature = "python")]
pub mod template_expression;
#[cfg(feature = "python")]
pub mod template_final_tags;
#[cfg(feature = "python")]
pub mod template_statement;
pub mod twig;
pub mod yaml;

pub use lexer::{tokenize, Token};
pub use parser::{parse, parse_expression, Parse};
pub use reparse::reparse;
pub use rowan;
pub use rustphp_core::{TextRange, TextSize};
pub use syntax_kind::{PythonLanguage, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};

pub mod rst_editing;

#[cfg(feature = "python")]
pub mod template_alternate;

/// [`SyntaxNode::token_at_offset`] in logarithmic time. Rowan's version
/// scans the children of every node on the way down, so a module with
/// thousands of top-level statements costs thousands of steps per lookup
/// (per diagnostic, in a per-problem loop); this one finds the tokens left
/// and right of `offset` by binary search ([`SyntaxNode::covering_element`]).
#[cfg(feature = "python")]
pub fn token_at_offset(node: &SyntaxNode, offset: TextSize) -> rowan::TokenAtOffset<SyntaxToken> {
    use rowan::{NodeOrToken, TokenAtOffset};
    let range = node.text_range();
    assert!(
        range.start() <= offset && offset <= range.end(),
        "Bad offset: range {range:?} offset {offset:?}"
    );
    let one = TextSize::from(1);
    // The token covering the byte before / at `offset`: tokens are
    // non-empty and char-aligned, so a one-byte range lies in exactly one.
    let covering = |start: TextSize| match node.covering_element(TextRange::at(start, one)) {
        NodeOrToken::Token(token) => Some(token),
        NodeOrToken::Node(inner) => inner.token_at_offset(start).right_biased(),
    };
    let left = (offset > range.start())
        .then(|| covering(offset - one))
        .flatten();
    let right = (offset < range.end()).then(|| covering(offset)).flatten();
    match (left, right) {
        (Some(left), Some(right)) if left == right => TokenAtOffset::Single(left),
        (Some(left), Some(right)) => TokenAtOffset::Between(left, right),
        (Some(token), None) | (None, Some(token)) => TokenAtOffset::Single(token),
        (None, None) => TokenAtOffset::None,
    }
}

#[cfg(all(test, not(feature = "python")))]
mod php_only_query_tests {
    use super::*;

    #[test]
    fn php_token_queries_do_not_depend_on_python_rowan_helpers() {
        let source = "<?php $name = 'π';";
        let parsed = php::parse(source);
        assert!(parsed.errors().is_empty());
        let root = parsed.syntax_node();
        let at = TextSize::from(source.find("$name").unwrap() as u32);
        let token = php::query::token_at_offset(&root, at)
            .right_biased()
            .unwrap();
        assert_eq!(token.text(), "$name");
        assert_eq!(token.kind().token(), Some(php::PhpTokenKind::Variable));
    }
}

#[cfg(all(test, feature = "python"))]
mod token_at_offset_tests {
    use super::*;

    #[test]
    fn matches_rowan_at_every_offset() {
        let text = "import os\nx = 1  # é comment\n\ndef f(a, b):\n    return a + 'ü'\n\n\nclass C:\n    pass\n";
        let root = parse(text).syntax_node();
        for offset in 0..=text.len() {
            if !text.is_char_boundary(offset) {
                continue;
            }
            let offset = TextSize::from(offset as u32);
            let expected: Vec<_> = root.token_at_offset(offset).collect();
            let actual: Vec<_> = token_at_offset(&root, offset).collect();
            assert_eq!(actual, expected, "offset {offset:?}");
        }
    }
}
