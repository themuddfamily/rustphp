//! Lexer-backed Find contexts for Python and PHP. Token categories, not color or regex guesses.
use crate::editor::Language;
use rustphp_core::TextRange;
use rustphp_syntax::{php, SyntaxKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchFilter {
    #[default]
    Anywhere,
    Comments,
    Strings,
    ExceptComments,
    ExceptStrings,
    ExceptCommentsAndStrings,
}
impl SearchFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Anywhere => "Anywhere",
            Self::Comments => "Comments",
            Self::Strings => "Strings",
            Self::ExceptComments => "Except comments",
            Self::ExceptStrings => "Except strings",
            Self::ExceptCommentsAndStrings => "Except comments & strings",
        }
    }
}
pub fn supports_filter(language: Language) -> bool {
    matches!(
        language,
        Language::Python | Language::Cython | Language::Php
    )
}

pub(super) struct Contexts {
    filter: SearchFilter,
    comments: Vec<TextRange>,
    strings: Vec<TextRange>,
}
impl Contexts {
    pub fn new(text: &str, filter: SearchFilter, language: Language) -> Self {
        let mut out = Self {
            filter,
            comments: Vec::new(),
            strings: Vec::new(),
        };
        if filter == SearchFilter::Anywhere {
            return out;
        }
        if language == Language::Php {
            use php::PhpTokenKind as P;
            let (tokens, _) = php::tokenize(text);
            for token in tokens {
                let ranges = match token.kind {
                    P::Comment | P::DocComment => &mut out.comments,
                    P::ConstantEncapsedString
                    | P::EncapsedAndWhitespace
                    | P::DoubleQuote
                    | P::Backtick
                    | P::StartHeredoc
                    | P::EndHeredoc => &mut out.strings,
                    _ => continue,
                };
                Self::push_range(ranges, token.range);
            }
            return out;
        }
        let (tokens, _) = rustphp_syntax::tokenize(text);
        for token in tokens {
            let ranges = match token.kind {
                SyntaxKind::COMMENT => &mut out.comments,
                SyntaxKind::STRING
                | SyntaxKind::FSTRING_START
                | SyntaxKind::FSTRING_MIDDLE
                | SyntaxKind::FSTRING_END
                | SyntaxKind::TSTRING_START
                | SyntaxKind::TSTRING_MIDDLE
                | SyntaxKind::TSTRING_END => &mut out.strings,
                _ => continue,
            };
            Self::push_range(ranges, token.range);
        }
        out
    }

    fn push_range(ranges: &mut Vec<TextRange>, range: TextRange) {
        if let Some(last) = ranges.last_mut().filter(|last| last.end() == range.start()) {
            *last = TextRange::new(last.start(), range.end());
        } else {
            ranges.push(range);
        }
    }
    /// Nonempty include matches must fit wholly within one category interval.
    /// Exclusions reject any overlap. Zero-width matches belong to the token on
    /// their right (half-open intervals), so closing/EOF boundaries are code.
    pub fn accepts(&self, range: TextRange) -> bool {
        let intersects = |ranges: &[TextRange]| {
            let index = ranges.partition_point(|token| token.end() <= range.start());
            ranges.get(index).is_some_and(|token| {
                if range.is_empty() {
                    token.start() <= range.start() && range.start() < token.end()
                } else {
                    token.start() < range.end()
                }
            })
        };
        let contained = |ranges: &[TextRange]| {
            let index = ranges.partition_point(|token| token.end() <= range.start());
            ranges.get(index).is_some_and(|token| {
                token.start() <= range.start()
                    && range.end() <= token.end()
                    && (!range.is_empty() || range.start() < token.end())
            })
        };
        match self.filter {
            SearchFilter::Anywhere => true,
            SearchFilter::Comments => contained(&self.comments),
            SearchFilter::Strings => contained(&self.strings),
            SearchFilter::ExceptComments => !intersects(&self.comments),
            SearchFilter::ExceptStrings => !intersects(&self.strings),
            SearchFilter::ExceptCommentsAndStrings => {
                !intersects(&self.comments) && !intersects(&self.strings)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_core::TextSize;

    #[test]
    fn php_contexts_keep_utf8_offsets_and_inline_html_outside_php_tokens() {
        let source = "<p>π needle</p>\n<?php\n$needle = 'needle'; // needle\n/** needle */\n$caption = \"needle $needle\";\n?>needle";
        let word = |offset: usize| {
            TextRange::new(
                TextSize::new(offset as u32),
                TextSize::new((offset + "needle".len()) as u32),
            )
        };
        let html = word(source.find("needle").unwrap());
        let variable = word(source.find("$needle").unwrap() + 1);
        let single = word(source.find("'needle'").unwrap() + 1);
        let comment = word(source.find("// needle").unwrap() + 3);
        let doc = word(source.find("/** needle").unwrap() + 4);
        let interpolated_text = word(source.find("\"needle $").unwrap() + 1);
        let interpolated_variable = word(source.rfind("$needle").unwrap() + 1);
        let trailing_html = word(source.rfind("needle").unwrap());
        let comments = Contexts::new(source, SearchFilter::Comments, Language::Php);
        let strings = Contexts::new(source, SearchFilter::Strings, Language::Php);
        let code = Contexts::new(
            source,
            SearchFilter::ExceptCommentsAndStrings,
            Language::Php,
        );
        assert!(comments.accepts(comment) && comments.accepts(doc));
        assert!(!comments.accepts(html) && !comments.accepts(trailing_html));
        assert!(strings.accepts(single) && strings.accepts(interpolated_text));
        assert!(!strings.accepts(interpolated_variable) && !strings.accepts(html));
        assert!(code.accepts(variable) && code.accepts(interpolated_variable));
        assert!(code.accepts(html) && code.accepts(trailing_html));
        assert!(!code.accepts(comment) && !code.accepts(single));
    }
}
