//! Bounded lossless outer-code layout. JS retains every existing newline (ASI),
//! and only adds breaks after explicit statement semicolons. CSS selector gaps
//! and custom-property values remain opaque. Identity is checked after layout.
use super::*;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Literal,
    Comment,
    Raw,
    Punct,
}
#[derive(Clone)]
struct Token<'a> {
    text: &'a str,
    start: usize,
    end: usize,
    kind: Kind,
}
fn quoted(source: &str, start: usize, nesting: usize) -> Option<usize> {
    if nesting > 64 {
        return None;
    }
    let bytes = source.as_bytes();
    let quote = *bytes.get(start)?;
    let mut at = start + 1;
    while at < bytes.len() {
        let ch = bytes[at];
        if ch == b'\\' {
            at += if bytes.get(at + 1..at + 3) == Some(b"\r\n") {
                3
            } else {
                2
            };
            continue;
        }
        if ch == quote {
            return Some(at + 1);
        }
        if quote != b'`' && matches!(ch, b'\r' | b'\n') {
            return None;
        }
        if quote == b'`' && bytes[at..].starts_with(b"${") {
            at += 2;
            let mut depth = 1;
            while depth > 0 {
                match *bytes.get(at)? {
                    b'\'' | b'"' | b'`' => {
                        at = quoted(source, at, nesting + 1)?;
                        continue;
                    }
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    b'/' => return None,
                    _ => {}
                }
                if depth > 64 {
                    return None;
                }
                at += 1;
            }
            continue;
        }
        at += 1;
    }
    None
}
fn lex(source: &str, css: bool) -> Option<Vec<Token<'_>>> {
    let bytes = source.as_bytes();
    let mut at = 0;
    let mut out: Vec<Token<'_>> = Vec::new();
    while at < bytes.len() {
        if bytes[at].is_ascii_whitespace() {
            at += 1;
            continue;
        }
        let start = at;
        let mut kind = Kind::Punct;
        if !css && bytes[at..].starts_with(b"//") {
            kind = Kind::Comment;
            at = source[at..].find('\n').map_or(bytes.len(), |n| at + n);
        } else if bytes[at..].starts_with(b"/*") {
            kind = Kind::Comment;
            at += 2;
            at += source[at..].find("*/")? + 2;
        } else if matches!(bytes[at], b'\'' | b'"' | b'`') {
            kind = Kind::Literal;
            at = quoted(source, at, 0)?;
        } else if bytes[at].is_ascii_digit()
            || bytes[at] == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit)
        {
            kind = Kind::Literal;
            at += 1;
            while at < bytes.len() {
                let ch = bytes[at];
                if ch.is_ascii_alphanumeric()
                    || matches!(ch, b'_' | b'.')
                    || matches!(ch, b'+' | b'-') && matches!(bytes[at - 1], b'e' | b'E')
                {
                    at += 1;
                } else {
                    break;
                }
            }
        } else if css
            && bytes[at..].starts_with(b"--")
            && out.last().is_some_and(|p| {
                matches!(p.text, "{" | ";") || p.kind == Kind::Raw && p.text.ends_with(';')
            })
        {
            kind = Kind::Raw;
            let mut nesting = 0usize;
            while at < bytes.len() {
                match bytes[at] {
                    b'\'' | b'"' => {
                        at = quoted(source, at, 0)?;
                        continue;
                    }
                    b'(' | b'[' | b'{' => nesting += 1,
                    b')' | b']' => nesting = nesting.checked_sub(1)?,
                    b'}' if nesting == 0 => break,
                    b'}' => nesting -= 1,
                    b';' if nesting == 0 => {
                        at += 1;
                        break;
                    }
                    _ => {}
                }
                if nesting > 64 {
                    return None;
                }
                at += 1;
            }
        } else if bytes[at].is_ascii_alphabetic()
            || bytes[at] >= 128
            || matches!(bytes[at], b'_' | b'$')
        {
            kind = Kind::Word;
            at += 1;
            while bytes.get(at).is_some_and(|b| {
                b.is_ascii_alphanumeric() || *b >= 128 || matches!(*b, b'_' | b'$')
            }) {
                at += 1;
            }
            if css && source[start..at].eq_ignore_ascii_case("url") && bytes.get(at) == Some(&b'(')
            {
                kind = Kind::Literal;
                let mut level = 1;
                at += 1;
                while level > 0 {
                    match *bytes.get(at)? {
                        b'\'' | b'"' => {
                            at = quoted(source, at, 0)?;
                            continue;
                        }
                        b'\\' => {
                            at += 2;
                            continue;
                        }
                        b'(' => level += 1,
                        b')' => level -= 1,
                        _ => {}
                    }
                    if level > 64 {
                        return None;
                    }
                    at += 1;
                }
            }
        } else if bytes[at] == b'\\' {
            return None;
        } else if !css
            && bytes[at] == b'#'
            && bytes
                .get(at + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || matches!(*b, b'_' | b'$'))
        {
            kind = Kind::Word;
            at += 2;
            while bytes
                .get(at)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'$'))
            {
                at += 1;
            }
        } else if !css && bytes[at] == b'/' {
            let proven = out.last().is_some_and(|p| {
                p.kind == Kind::Literal
                    || p.kind == Kind::Word
                        && !matches!(
                            p.text,
                            "return"
                                | "throw"
                                | "yield"
                                | "await"
                                | "case"
                                | "else"
                                | "do"
                                | "new"
                                | "delete"
                                | "typeof"
                                | "void"
                                | "in"
                                | "of"
                        )
            });
            if !proven {
                return None;
            }
            at += if bytes.get(at + 1) == Some(&b'=') {
                2
            } else {
                1
            };
        } else {
            let operators = [
                "===", "!==", ">>>", "**=", "...", "=>", "==", "!=", "<=", ">=", "++", "--", "&&",
                "||", "??", "?.", "+=", "-=", "*=", "**", "<<", ">>",
            ];
            at += operators
                .iter()
                .find(|op| source[at..].starts_with(**op))
                .map_or(1, |op| op.len());
        }
        if !source.is_char_boundary(at) || out.len() >= 40_000 {
            return None;
        }
        out.push(Token {
            text: &source[start..at],
            start,
            end: at,
            kind,
        });
    }
    Some(out)
}
fn identity<'a>(tokens: &[Token<'a>]) -> Vec<(u8, &'a str)> {
    tokens
        .iter()
        .map(|t| {
            (
                match t.kind {
                    Kind::Word => 0,
                    Kind::Literal => 1,
                    Kind::Comment => 2,
                    Kind::Raw => 3,
                    Kind::Punct => 4,
                },
                t.text,
            )
        })
        .collect()
}
pub(super) fn format(source: &str, language: &str, options: &Options<'_>) -> Option<String> {
    let css = language == "css";
    let json = language == "json";
    let tokens = lex(source, css)?;
    if json {
        serde_json::from_str::<serde_json::Value>(source).ok()?;
    }
    let declarations: std::collections::HashSet<_> = if css {
        tokens
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                t.text == ":"
                    && *i > 0
                    && tokens[*i - 1].kind == Kind::Word
                    && tokens[*i + 1..]
                        .iter()
                        .find(|n| matches!(n.text, "{" | ";" | "}"))
                        .is_some_and(|n| n.text != "{")
            })
            .map(|(i, _)| i)
            .collect()
    } else {
        Default::default()
    };
    let layout = options.style.reindent_outer || json;
    let unit = options.style.outer_indent.clamp(1, 16);
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut out = String::new();
    let mut depth = 0usize;
    let mut parens = 0usize;
    let mut stack = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let previous = i.checked_sub(1).map(|n| &tokens[n]);
        let gap = previous.map_or(&source[..t.start], |p| &source[p.end..t.start]);
        if t.text == "}" || json && t.text == "]" {
            depth = depth.saturating_sub(1);
        }
        if t.text == ")" {
            parens = parens.saturating_sub(1);
        }
        let added = layout
            && previous.is_some_and(|p| {
                if json {
                    matches!(p.text, "{" | "[" | ",") && !matches!(t.text, "}" | "]")
                } else if css {
                    parens == 0
                        && (matches!(p.text, "{" | ";" | "}")
                            || p.kind == Kind::Raw && p.text.ends_with(';'))
                } else {
                    p.text == ";" && parens == 0
                }
            });
        let closing = (json && matches!(t.text, "}" | "]") || css && layout && t.text == "}")
            && previous.is_some_and(|p| !matches!(p.text, "{" | "["));
        if gap.contains('\n') || added || closing {
            let count = if gap.contains('\n') {
                gap.matches('\n').count().clamp(1, 3)
            } else {
                1
            };
            out.push_str(&newline.repeat(count));
            if layout {
                out.push_str(&" ".repeat(depth * unit));
            } else {
                out.push_str(gap.rsplit('\n').next().unwrap_or(""));
            }
        } else if let Some(p) = previous {
            let space = if p.kind == Kind::Comment || t.kind == Kind::Comment {
                !gap.is_empty()
            } else if json {
                matches!(p.text, ":" | ",")
            } else if css {
                if t.text == "{" {
                    true
                } else if matches!(t.text, ";" | ",") {
                    false
                } else if t.text == ":" {
                    if declarations.contains(&i) {
                        false
                    } else {
                        !gap.is_empty()
                    }
                } else if p.text == ":" {
                    if declarations.contains(&(i - 1)) {
                        true
                    } else {
                        !gap.is_empty()
                    }
                } else if p.text == ";" {
                    true
                } else {
                    !gap.is_empty()
                }
            } else if matches!(t.text, ";" | "," | ")" | "]" | "." | "?.")
                || matches!(p.text, "(" | "[" | "." | "?.")
            {
                false
            } else if t.text == "(" {
                matches!(p.text, "if" | "for" | "while" | "switch" | "catch" | "with")
            } else {
                true
            };
            if space {
                out.push(' ');
            }
        } else {
            out.push_str(gap);
        }
        out.push_str(t.text);
        match t.text {
            "{" => {
                depth += 1;
                stack.push("}");
            }
            "[" if json => {
                depth += 1;
                stack.push("]");
            }
            "}" | "]" if json || t.text == "}" => {
                if stack.pop()? != t.text {
                    return None;
                }
            }
            "(" => parens += 1,
            _ => {}
        }
        if depth > 64 || parens > 128 {
            return None;
        }
    }
    if !stack.is_empty() {
        return None;
    }
    out.push_str(tokens.last().map_or(source, |t| &source[t.end..]));
    let after = lex(&out, css)?;
    if identity(&tokens) != identity(&after) {
        return None;
    }
    if !css && !json {
        for (before, after) in tokens.windows(2).zip(after.windows(2)) {
            if source[before[0].end..before[1].start].contains('\n')
                && !out[after[0].end..after[1].start].contains('\n')
            {
                return None;
            }
        }
    }
    if json
        && serde_json::from_str::<serde_json::Value>(&out).ok()?
            != serde_json::from_str::<serde_json::Value>(source).ok()?
    {
        return None;
    }
    Some(out)
}
