//! Presentation categories from native PHPDoc scopes, without name-resolution guesses.
use crate::{HighlightTag as T, Span};
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::phpdoc::{self, ScopeKind};
use std::collections::BTreeSet;
fn range(a: usize, b: usize) -> TextRange {
    TextRange::new(TextSize::new(a as u32), TextSize::new(b as u32))
}
fn word_end(bytes: &[u8], mut at: usize) -> usize {
    while bytes
        .get(at)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b >= 128)
    {
        at += 1;
    }
    at
}
fn skip(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}
fn tag_name(text: &str) -> &str {
    let tag = text.trim_start_matches('@');
    tag.strip_prefix("phpstan-")
        .or_else(|| tag.strip_prefix("psalm-"))
        .unwrap_or(tag)
}

pub(crate) fn highlight(text: &str, offset: TextSize) -> Vec<Span> {
    let scopes = phpdoc::scopes(text);
    let bytes = text.as_bytes();
    let mut base = Vec::new();
    let mut overrides = Vec::new();
    let mut templates = BTreeSet::new();
    let mut at = 0;
    let mut tag = "";
    for scope in &scopes {
        let a = usize::from(scope.range.start());
        let b = usize::from(scope.range.end());
        if at < a {
            base.push((at, a, T::PhpDocComment));
        }
        let category = match scope.kind {
            ScopeKind::Tag => {
                tag = tag_name(&text[a..b]);
                T::PhpDocTag
            }
            ScopeKind::Variable => match tag {
                "param" | "param-out" | "method" => T::PhpDocParameter,
                "property" | "property-read" | "property-write" => T::PhpDocProperty,
                "var" | "global" => T::PhpDocVar,
                _ => T::PhpDocIdentifier,
            },
            _ => T::PhpDocIdentifier,
        };
        base.push((a, b, category));
        at = b;
        if scope.kind != ScopeKind::Tag {
            continue;
        }
        let payload = skip(bytes, b);
        if matches!(
            tag,
            "template" | "template-covariant" | "template-contravariant"
        ) {
            let end = word_end(bytes, payload);
            if end > payload
                && (bytes[payload].is_ascii_alphabetic()
                    || bytes[payload] == b'_'
                    || bytes[payload] >= 128)
            {
                templates.insert(text[payload..end].to_string());
                overrides.push((payload, end, T::PhpDocTemplateParameter));
            }
        }
        if tag == "method" {
            let mut start = payload;
            let first = word_end(bytes, start);
            if text.get(start..first) == Some("static") {
                start = skip(bytes, first);
            }
            let first_end = word_end(bytes, start);
            let omitted = bytes.get(skip(bytes, first_end)) == Some(&b'(')
                && !text[start..first_end].eq_ignore_ascii_case("callable")
                && !text[start..first_end].eq_ignore_ascii_case("closure");
            let method = if omitted {
                Some((start, first_end))
            } else {
                scopes
                    .iter()
                    .find(|next| {
                        next.kind == ScopeKind::Type && usize::from(next.range.start()) >= start
                    })
                    .and_then(|ty| {
                        // A later tag's type cannot supply this declaration's name.
                        let ty_start = usize::from(ty.range.start());
                        if scopes.iter().any(|next| {
                            next.kind == ScopeKind::Tag
                                && usize::from(next.range.start()) > b
                                && usize::from(next.range.start()) < ty_start
                        }) {
                            return None;
                        }
                        let mut start = skip(bytes, usize::from(ty.range.end()));
                        if bytes.get(start) == Some(&b'&') {
                            start += 1;
                        }
                        let end = word_end(bytes, start);
                        (end > start && bytes.get(skip(bytes, end)) == Some(&b'('))
                            .then_some((start, end))
                    })
            };
            if let Some((start, end)) = method {
                overrides.push((start, end, T::PhpDocMethod));
            }
        }
    }
    if at < text.len() {
        base.push((at, text.len(), T::PhpDocComment));
    }
    // Declared templates are proven local type names, including inside nested
    // generic/callable types. Do not color quoted literals or shape field keys.
    for scope in scopes.iter().filter(|scope| scope.kind == ScopeKind::Type) {
        let mut at = usize::from(scope.range.start());
        let end = usize::from(scope.range.end());
        let mut quote = None;
        while at < end && overrides.len() < 4096 {
            let b = bytes[at];
            if let Some(q) = quote {
                if b == b'\\' {
                    at = (at + 2).min(end);
                    continue;
                }
                if b == q {
                    quote = None;
                }
                at += 1;
                continue;
            }
            if matches!(b, b'\'' | b'"') {
                quote = Some(b);
                at += 1;
                continue;
            }
            if b.is_ascii_alphabetic() || b == b'_' || b >= 128 {
                let next = word_end(bytes, at).min(end);
                if templates.contains(&text[at..next])
                    && bytes.get(skip(bytes, next)) != Some(&b':')
                    && (at == 0 || !matches!(bytes[at - 1], b'\\' | b'$'))
                {
                    overrides.push((at, next, T::PhpDocTemplateParameter));
                }
                at = next;
            } else {
                at += 1;
            }
        }
    }
    // HTML markup is recognized only outside type expressions (where angle
    // brackets delimit generics) and only for actual markup tag names.
    let mut i = 0;
    while i < bytes.len() && overrides.len() < 4096 {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let start = i;
        let name_start = i + 1 + usize::from(bytes.get(i + 1) == Some(&b'/'));
        let name_end = word_end(bytes, name_start);
        let html = matches!(
            text.get(name_start..name_end),
            Some(
                "a" | "p"
                    | "b"
                    | "i"
                    | "u"
                    | "em"
                    | "strong"
                    | "code"
                    | "pre"
                    | "br"
                    | "ul"
                    | "ol"
                    | "li"
                    | "span"
                    | "div"
                    | "table"
                    | "tr"
                    | "td"
            )
        );
        if !html
            || scopes.iter().any(|scope| {
                scope.kind != ScopeKind::Tag && scope.range.contains(TextSize::new(start as u32))
            })
        {
            i += 1;
            continue;
        }
        let mut end = name_end;
        let mut quote = None;
        while end < bytes.len() && end - start < 4096 {
            let b = bytes[end];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if matches!(b, b'\'' | b'"') {
                quote = Some(b);
            } else if b == b'>' {
                end += 1;
                break;
            } else if matches!(b, b'\n' | b'\r') {
                break;
            }
            end += 1;
        }
        if end > start && bytes.get(end - 1) == Some(&b'>') {
            overrides.push((start, end, T::PhpDocMarkup));
            i = end;
        } else {
            i += 1;
        }
    }
    overrides.sort_by_key(|&(a, b, _)| (a, b));
    overrides.dedup();
    let mut boundaries = vec![0, text.len()];
    for &(a, b, _) in base.iter().chain(overrides.iter()) {
        boundaries.extend([a, b]);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut out: Vec<Span> = Vec::new();
    let mut bi = 0;
    let mut oi = 0;
    for points in boundaries.windows(2) {
        let (a, b) = (points[0], points[1]);
        if a == b {
            continue;
        }
        while bi + 1 < base.len() && base[bi].1 <= a {
            bi += 1;
        }
        while oi < overrides.len() && overrides[oi].1 <= a {
            oi += 1;
        }
        let category = overrides
            .get(oi)
            .filter(|&&(x, y, _)| x <= a && b <= y)
            .map_or_else(
                || base.get(bi).map_or(T::PhpDocComment, |entry| entry.2),
                |entry| entry.2,
            );
        let current = range(a, b) + offset;
        if let Some(last) = out
            .last_mut()
            .filter(|last| last.tag == category && last.range.end() == current.start())
        {
            last.range = TextRange::new(last.range.start(), current.end());
        } else {
            out.push(Span {
                range: current,
                tag: category,
            });
        }
    }
    out
}
