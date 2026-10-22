//! PHP highlighter: token-based coloring from the native PHP lexer
//! (`rustphp_syntax::php`). Inline HTML is colored by the HTML highlighter.
//! PHP-specific color attributes are a separate roadmap item; this maps the
//! tokens onto the shared tags.

use rustphp_core::TextRange;
use rustphp_syntax::php::{self, PhpTokenKind as K};

use crate::{highlight_html, HighlightTag, Span};

/// Highlights a PHP file (`.php`, `.phtml`, …).
pub fn highlight_php(src: &str) -> Vec<Span> {
    let (tokens, _) = php::tokenize(src);
    let mut spans = Vec::with_capacity(tokens.len());
    for t in &tokens {
        let tag = match t.kind {
            K::InlineHtml => {
                let offset = t.range.start();
                spans.extend(highlight_html(t.text(src)).into_iter().map(|s| Span {
                    range: TextRange::new(s.range.start() + offset, s.range.end() + offset),
                    tag: s.tag,
                }));
                continue;
            }
            K::Whitespace => continue,
            k if k.is_name() => continue,
            K::OpenTag | K::OpenTagWithEcho | K::CloseTag => HighlightTag::Tag,
            K::Comment => HighlightTag::Comment,
            K::DocComment => HighlightTag::Docstring,
            K::Variable | K::StringVarname => HighlightTag::Variable,
            K::LNumber | K::DNumber | K::NumString => HighlightTag::Number,
            K::Attribute => HighlightTag::Decorator,
            K::BadCharacter => HighlightTag::Error,
            K::CurlyOpen | K::DollarOpenCurlyBraces => HighlightTag::FStringBrace,
            K::LParen | K::RParen => HighlightTag::Parenthesis,
            K::LBracket | K::RBracket => HighlightTag::Bracket,
            K::LBrace | K::RBrace => HighlightTag::Brace,
            K::Comma => HighlightTag::Comma,
            K::Semicolon => HighlightTag::Punctuation,
            K::ObjectOperator | K::NullsafeObjectOperator | K::DoubleColon => HighlightTag::Dot,
            k if k.is_string_part() => HighlightTag::String,
            k if k.is_keyword() || k.is_cast() => HighlightTag::Keyword,
            k if k.is_operator() => HighlightTag::Operator,
            _ => continue,
        };
        spans.push(Span {
            range: t.range,
            tag,
        });
    }
    // Inline HTML spans stay inside their token, so `spans` is sorted.
    debug_assert!(spans
        .windows(2)
        .all(|w| w[0].range.end() <= w[1].range.start()));
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(src: &str) -> Vec<(&str, HighlightTag)> {
        highlight_php(src)
            .into_iter()
            .map(|s| (&src[s.range], s.tag))
            .collect()
    }

    #[test]
    fn colors_php_tokens() {
        let got = tags("<?php function f($x) { return \"a $x\" . 1; } // c");
        assert!(got.contains(&("<?php ", HighlightTag::Tag)));
        assert!(got.contains(&("function", HighlightTag::Keyword)));
        assert!(got.contains(&("$x", HighlightTag::Variable)));
        assert!(got.contains(&("a ", HighlightTag::String)));
        assert!(got.contains(&("1", HighlightTag::Number)));
        assert!(got.contains(&("// c", HighlightTag::Comment)));
    }

    #[test]
    fn inline_html_uses_the_html_highlighter() {
        let src = "<p class=\"x\"><?= $t ?></p>";
        let got = tags(src);
        assert!(got.iter().any(|(_, t)| *t == HighlightTag::Tag), "{got:?}");
        assert!(got.contains(&("$t", HighlightTag::Variable)));
    }
}
