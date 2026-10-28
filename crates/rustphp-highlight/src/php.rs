//! PHP highlighter (roadmap §1.1 / §2.3, lexical part): colors the tokens of
//! the native PHP lexer (`rustphp_syntax::php`) with rustphp's PHP
//! attributes. Identifiers are classified from their neighbouring tokens
//! (declarations, calls, members, constants, named arguments, type hints);
//! strings get escape sequences, heredocs and interpolation; PHPDoc comments
//! get tags and types; inline HTML is colored by the HTML highlighter.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::{self, PhpToken, PhpTokenKind as K};

use crate::common::is_todo_comment;
use crate::{highlight_html, HighlightTag as T, Span};

/// Superglobals and other predefined variables.
const SUPERGLOBALS: &[&str] = &[
    "$GLOBALS",
    "$_SERVER",
    "$_GET",
    "$_POST",
    "$_FILES",
    "$_COOKIE",
    "$_SESSION",
    "$_REQUEST",
    "$_ENV",
    "$argv",
    "$argc",
    "$http_response_header",
];

/// Type names highlighted as primitive type hints.
const PRIMITIVE_TYPES: &[&str] = &[
    "int", "float", "string", "bool", "void", "mixed", "never", "iterable", "object", "null",
    "false", "true", "self", "parent", "resource", "numeric", "scalar",
];

const CLASS_KEYWORDS: &[K] = &[
    K::Class,
    K::Interface,
    K::Trait,
    K::Enum,
    K::Extends,
    K::Implements,
    K::New,
    K::InstanceOf,
    K::InsteadOf,
];

/// Highlights a PHP file (`.php`, `.phtml`, …).
pub fn highlight_php(src: &str) -> Vec<Span> {
    highlight_php_with_outer(src, "html")
}

/// Highlights a PHP file whose template data (inline text outside
/// `<?php … ?>`) is in language `outer` (a [`crate::highlight_for`] name:
/// `html`, `xml`, `javascript`, `css`, `json`, `markdown`, `text`; Settings ›
/// Template Data Languages).
pub fn highlight_php_with_outer(src: &str, outer: &str) -> Vec<Span> {
    let (tokens, _) = php::tokenize(src);
    let mut hl = Highlighter {
        outer,
        src,
        tokens: &tokens,
        spans: Vec::with_capacity(tokens.len()),
        strings: Vec::new(),
        paren_depth: 0,
        param_depth: None,
        pending_params: false,
        attribute_depths: Vec::new(),
        bracket_depth: 0,
    };
    for i in 0..tokens.len() {
        hl.token(i);
    }
    debug_assert!(hl
        .spans
        .windows(2)
        .all(|w| w[0].range.end() <= w[1].range.start()));
    hl.spans
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum StringKind {
    Double,
    Exec,
    Heredoc,
    Nowdoc,
}

struct Highlighter<'a> {
    /// The template data language of inline text.
    outer: &'a str,
    src: &'a str,
    tokens: &'a [PhpToken],
    spans: Vec<Span>,
    /// Open interpolated strings / heredocs.
    strings: Vec<StringKind>,
    paren_depth: usize,
    /// Parenthesis depth of the parameter list being scanned.
    param_depth: Option<usize>,
    /// After `function`/`fn`: the next `(` opens a parameter list.
    pending_params: bool,
    /// Bracket depths at which `#[` attribute groups were opened.
    attribute_depths: Vec<usize>,
    bracket_depth: usize,
}

impl Highlighter<'_> {
    fn push(&mut self, range: TextRange, tag: T) {
        if !range.is_empty() {
            self.spans.push(Span { range, tag });
        }
    }

    fn text(&self, i: usize) -> &str {
        self.tokens[i].text(self.src)
    }

    /// Previous / next significant (non-trivia) token index.
    fn prev(&self, i: usize) -> Option<usize> {
        (0..i).rev().find(|&j| !self.tokens[j].kind.is_trivia())
    }

    fn next(&self, i: usize) -> Option<usize> {
        (i + 1..self.tokens.len()).find(|&j| !self.tokens[j].kind.is_trivia())
    }

    fn kind(&self, i: Option<usize>) -> Option<K> {
        i.map(|i| self.tokens[i].kind)
    }

    fn token(&mut self, i: usize) {
        let t = self.tokens[i];
        let tag = match t.kind {
            K::Whitespace => return,
            K::InlineHtml => {
                let offset = t.range.start();
                let spans = if self.outer.eq_ignore_ascii_case("html") {
                    highlight_html(self.text(i))
                } else {
                    crate::highlight_for(self.outer, self.text(i))
                };
                self.spans.extend(spans.into_iter().map(|s| Span {
                    range: s.range + offset,
                    tag: s.tag,
                }));
                return;
            }
            K::OpenTag | K::OpenTagWithEcho | K::CloseTag => T::PhpTag,
            K::Comment => {
                if is_todo_comment(self.text(i)) {
                    T::TodoComment
                } else {
                    T::PhpComment
                }
            }
            K::DocComment => {
                self.doc_comment(t.range);
                return;
            }
            K::Variable => self.variable(i),
            K::Dollar => {
                if matches!(self.kind(self.next(i)), Some(K::Variable | K::Dollar)) {
                    T::PhpVarVar
                } else {
                    T::PhpOperator
                }
            }
            K::StringVarname => T::PhpVar,
            K::String | K::NameQualified | K::NameFullyQualified | K::NameRelative => self.name(i),
            K::LNumber | K::DNumber | K::NumString => T::PhpNumber,
            K::Attribute => {
                self.attribute_depths.push(self.bracket_depth);
                self.bracket_depth += 1;
                T::PhpAttribute
            }
            K::BadCharacter => T::PhpBadCharacter,
            k if k.is_magic_constant() => T::PhpPredefined,
            K::Function | K::Fn => {
                self.pending_params = true;
                T::PhpKeyword
            }
            K::Class if self.kind(self.prev(i)) == Some(K::DoubleColon) => T::PhpPredefined,
            k if CLASS_KEYWORDS.contains(&k) => T::PhpKeyword,
            k if k.is_keyword() || k.is_cast() => T::PhpKeyword,
            // Strings.
            K::ConstantEncapsedString => {
                let text = self.text(i);
                let double = text.starts_with('"') || text[1..].starts_with('"');
                let escapes = if double {
                    Escapes::Double
                } else {
                    Escapes::Single
                };
                self.string_part(t.range, T::PhpString, escapes);
                return;
            }
            K::DoubleQuote => {
                self.toggle(StringKind::Double);
                T::PhpString
            }
            K::Backtick => {
                self.toggle(StringKind::Exec);
                T::PhpExecCommand
            }
            K::StartHeredoc => {
                let nowdoc = self.text(i).contains('\'');
                self.strings.push(if nowdoc {
                    StringKind::Nowdoc
                } else {
                    StringKind::Heredoc
                });
                T::PhpHeredocId
            }
            K::EndHeredoc => {
                self.strings.pop();
                T::PhpHeredocId
            }
            K::EncapsedAndWhitespace => {
                let (tag, escapes) = match self.strings.last() {
                    Some(StringKind::Heredoc) => (T::PhpHeredocContent, Escapes::Double),
                    Some(StringKind::Nowdoc) => (T::PhpHeredocContent, Escapes::None),
                    Some(StringKind::Exec) => (T::PhpExecCommand, Escapes::Double),
                    Some(StringKind::Double) => (T::PhpString, Escapes::Double),
                    // Unterminated single-quoted literal.
                    None => (T::PhpString, Escapes::Single),
                };
                self.string_part(t.range, tag, escapes);
                return;
            }
            K::CurlyOpen | K::DollarOpenCurlyBraces => T::PhpBraces,
            // Punctuation.
            K::LParen => {
                self.paren_depth += 1;
                if std::mem::take(&mut self.pending_params) {
                    self.param_depth = Some(self.paren_depth);
                }
                T::PhpParentheses
            }
            K::RParen => {
                if self.param_depth == Some(self.paren_depth) {
                    self.param_depth = None;
                }
                self.paren_depth = self.paren_depth.saturating_sub(1);
                T::PhpParentheses
            }
            K::LBracket => {
                self.bracket_depth += 1;
                T::PhpBrackets
            }
            K::RBracket => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
                if self.attribute_depths.last() == Some(&self.bracket_depth) {
                    self.attribute_depths.pop();
                    T::PhpAttribute
                } else {
                    T::PhpBrackets
                }
            }
            K::LBrace | K::RBrace => {
                // A body starts: a `function` keyword no longer expects parameters.
                self.pending_params = false;
                T::PhpBraces
            }
            K::Comma => T::PhpComma,
            K::Semicolon => {
                self.pending_params = false;
                T::PhpSemicolon
            }
            K::Dot | K::ConcatEqual => T::PhpConcatenation,
            k if k.is_operator() => T::PhpOperator,
            _ => return,
        };
        self.push(t.range, tag);
    }

    fn toggle(&mut self, kind: StringKind) {
        if self.strings.last() == Some(&kind) {
            self.strings.pop();
        } else {
            self.strings.push(kind);
        }
    }

    fn variable(&self, i: usize) -> T {
        let text = self.text(i);
        if text == "$this" {
            return T::PhpThis;
        }
        if SUPERGLOBALS.contains(&text) {
            return T::PhpPredefined;
        }
        match self.kind(self.prev(i)) {
            Some(K::DoubleColon) => return T::PhpStaticField,
            Some(K::Dollar) => return T::PhpVarVar,
            _ => {}
        }
        if self.param_depth == Some(self.paren_depth) {
            return T::PhpParameter;
        }
        T::PhpVar
    }

    /// The declaration keyword governing the name at `i` in lists such as
    /// `class A extends B implements I, J`.
    fn class_keyword(&self, i: usize) -> Option<K> {
        let mut j = i;
        for _ in 0..64 {
            let p = self.prev(j)?;
            match self.tokens[p].kind {
                k if CLASS_KEYWORDS.contains(&k) => return Some(k),
                K::Comma => {
                    let name = self.prev(p)?;
                    if !self.tokens[name].kind.is_name() {
                        return None;
                    }
                    j = name;
                }
                _ => return None,
            }
        }
        None
    }

    fn name(&self, i: usize) -> T {
        let text = self.text(i);
        let lower = text.to_ascii_lowercase();
        let previous = self.prev(i);
        let prev = self.kind(previous);
        let next = self.kind(self.next(i));
        let in_attribute = matches!(prev, Some(K::Attribute | K::Comma))
            && self.attribute_depths.last().map(|d| d + 1) == Some(self.bracket_depth);
        if in_attribute {
            return T::PhpAttribute;
        }
        match prev {
            Some(K::ObjectOperator | K::NullsafeObjectOperator) => {
                return if next == Some(K::LParen) {
                    T::PhpMethodCall
                } else {
                    T::PhpField
                };
            }
            Some(K::DoubleColon) => {
                return if next == Some(K::LParen) {
                    T::PhpStaticMethodCall
                } else {
                    T::PhpConstant
                };
            }
            Some(K::Function) => return T::PhpFunction,
            Some(K::AmpersandFollowedByVarOrVararg | K::AmpersandNotFollowedByVarOrVararg)
                if self.kind(previous.and_then(|p| self.prev(p))) == Some(K::Function) =>
            {
                return T::PhpFunction;
            }
            // `const NAME`, but `const int NAME` (typed, PHP 8.3) starts with a type.
            Some(K::Const) if next == Some(K::Eq) => return T::PhpConstant,
            _ if next == Some(K::Eq) && self.after_typed_const(i) => return T::PhpConstant,
            Some(K::Case) if next != Some(K::Colon) => return T::PhpConstant,
            Some(K::Namespace) => return T::PhpIdentifier,
            _ => {}
        }
        match self.class_keyword(i) {
            Some(K::Interface | K::Implements) => return T::PhpInterface,
            Some(_) => return T::PhpClass,
            None => {}
        }
        if matches!(lower.as_str(), "true" | "false" | "null") && next != Some(K::LParen) {
            return T::PhpKeyword;
        }
        if next == Some(K::LParen) {
            return T::PhpFunctionCall;
        }
        if next == Some(K::DoubleColon) {
            return T::PhpClass;
        }
        if next == Some(K::Colon)
            && matches!(prev, Some(K::LParen | K::Comma))
            && self.paren_depth > 0
        {
            return T::PhpNamedArgument;
        }
        if PRIMITIVE_TYPES.contains(&lower.as_str()) {
            return T::PhpPrimitiveType;
        }
        if self.tokens[i].kind != K::String {
            // Qualified names: `use` imports, type hints, `new`, `instanceof`.
            return T::PhpClass;
        }
        let type_position = next == Some(K::Variable)
            || (matches!(prev, Some(K::Colon | K::Question | K::Bar)) && starts_upper(text));
        if type_position && !is_constant_name(text) {
            // Type hints: `Foo $x`, `): Foo`, `?Foo`, `A|B`.
            return T::PhpClass;
        }
        if is_constant_name(text) {
            return T::PhpConstant;
        }
        T::PhpIdentifier
    }

    /// Whether the name at `i` follows `const <type>` (`const int|string X`).
    fn after_typed_const(&self, i: usize) -> bool {
        let mut j = i;
        for _ in 0..16 {
            let Some(p) = self.prev(j) else {
                return false;
            };
            match self.tokens[p].kind {
                K::Const => return j != i,
                K::Bar | K::Question | K::LParen | K::RParen => {}
                K::AmpersandNotFollowedByVarOrVararg => {}
                k if k.is_name() || k == K::Array || k == K::Static => {}
                _ => return false,
            }
            j = p;
        }
        false
    }

    /// Literal string text with escape sequences.
    fn string_part(&mut self, range: TextRange, tag: T, escapes: Escapes) {
        let start = usize::from(range.start());
        let bytes = self.src[range].as_bytes();
        let mut pos = 0;
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != b'\\' {
                i += 1;
                continue;
            }
            let (len, valid) = escape_len(&bytes[i..], escapes);
            if len == 0 {
                i += 1;
                continue;
            }
            self.push(at(start + pos, start + i), tag);
            let escape = if valid {
                T::PhpEscape
            } else {
                T::InvalidEscapeSequence
            };
            self.push(at(start + i, start + i + len), escape);
            i += len;
            pos = i;
        }
        self.push(at(start + pos, start + bytes.len()), tag);
    }

    /// `/** … */`: `@tags`, and the type and `$variable` after them.
    fn doc_comment(&mut self, range: TextRange) {
        let start = usize::from(range.start());
        let text = &self.src[range];
        let bytes = text.as_bytes();
        let mut pos = 0;
        let mut i = 0;
        while i < bytes.len() {
            let tag_start = bytes[i] == b'@'
                && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'*' | b'{' | b'\n'))
                && bytes.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic());
            if !tag_start {
                i += 1;
                continue;
            }
            let mut end = i + 1;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'_' | b'\\'))
            {
                end += 1;
            }
            self.push(at(start + pos, start + i), T::PhpDocComment);
            self.push(at(start + i, start + end), T::PhpDocTag);
            let tag_name = &text[i + 1..end];
            pos = end;
            i = end;
            if !takes_type(tag_name) {
                continue;
            }
            // Up to a type and a `$variable` (`@param int $x`, `@var $x`).
            for _ in 0..2 {
                let mut j = i;
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                let word_end = doc_word_end(bytes, j);
                if word_end == j || j == i {
                    break;
                }
                self.push(at(start + pos, start + j), T::PhpDocComment);
                self.push(at(start + j, start + word_end), T::PhpDocIdentifier);
                pos = word_end;
                i = word_end;
                if bytes[j] == b'$' {
                    break;
                }
            }
        }
        self.push(at(start + pos, start + bytes.len()), T::PhpDocComment);
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Escapes {
    /// `'…'`: only `\\` and `\'`.
    Single,
    /// `"…"`, heredoc, backticks.
    Double,
    /// Nowdoc: none.
    None,
}

fn at(start: usize, end: usize) -> TextRange {
    TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32))
}

/// Length of the escape sequence at `b[0] == '\\'` (0: not an escape) and
/// whether it is valid.
fn escape_len(b: &[u8], escapes: Escapes) -> (usize, bool) {
    let Some(&c) = b.get(1) else {
        return (0, true);
    };
    match escapes {
        Escapes::None => (0, true),
        Escapes::Single if matches!(c, b'\\' | b'\'') => (2, true),
        Escapes::Single => (0, true),
        Escapes::Double => match c {
            b'n' | b't' | b'r' | b'v' | b'e' | b'f' | b'\\' | b'$' | b'"' => (2, true),
            b'0'..=b'7' => {
                let n = b[1..]
                    .iter()
                    .take(3)
                    .take_while(|c| (b'0'..=b'7').contains(*c))
                    .count();
                (1 + n, true)
            }
            b'x' => {
                let n = b[2..]
                    .iter()
                    .take(2)
                    .take_while(|c| c.is_ascii_hexdigit())
                    .count();
                if n == 0 {
                    (0, true)
                } else {
                    (2 + n, true)
                }
            }
            b'u' if b.get(2) == Some(&b'{') => {
                let digits = b[3..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
                if digits > 0 && b.get(3 + digits) == Some(&b'}') {
                    (4 + digits, true)
                } else {
                    // `\u{` without a valid code point is a compile error.
                    let rest = b[3..]
                        .iter()
                        .take_while(|c| c.is_ascii_alphanumeric())
                        .count();
                    (3 + rest, false)
                }
            }
            _ => (0, true),
        },
    }
}

/// PHPDoc tags followed by a type (and for some, a variable).
fn takes_type(tag: &str) -> bool {
    let tag = tag
        .strip_prefix("psalm-")
        .or_else(|| tag.strip_prefix("phpstan-"))
        .unwrap_or(tag);
    matches!(
        tag,
        "param"
            | "var"
            | "return"
            | "throws"
            | "property"
            | "property-read"
            | "property-write"
            | "method"
            | "mixin"
            | "extends"
            | "implements"
            | "use"
            | "template"
            | "template-covariant"
            | "template-contravariant"
            | "template-extends"
            | "template-implements"
            | "template-use"
            | "see"
            | "global"
            | "type"
    )
}

/// End of a PHPDoc type expression or `$variable` starting at `i`.
fn doc_word_end(b: &[u8], i: usize) -> usize {
    let mut j = i;
    let mut depth = 0i32;
    while j < b.len() {
        match b[j] {
            b'<' | b'(' | b'{' | b'[' => depth += 1,
            b'>' | b')' | b'}' | b']' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            b'*' if b.get(j + 1) == Some(&b'/') => break,
            b' ' | b'\t' if depth > 0 => {}
            c if c.is_ascii_whitespace() => break,
            _ => {}
        }
        j += 1;
    }
    j
}

fn starts_upper(text: &str) -> bool {
    text.bytes().next().is_some_and(|c| c.is_ascii_uppercase())
}

/// `FOO`, `PHP_EOL`, `E_ALL`: upper case with at least one letter.
fn is_constant_name(text: &str) -> bool {
    text.len() > 1
        && text.bytes().any(|c| c.is_ascii_uppercase())
        && text
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

#[cfg(test)]
mod tests;
