//! NEON highlighter (`phpstan.neon`, Nette configuration): keys, `-` items,
//! strings (also `'''` multi-line), numbers, booleans/null, `%parameters%`,
//! `@service` references, entity names `Name(`, comments.

use crate::common::{comment_tag, finish, lines, scan_number, scan_quoted, skip_blank, Sink};
use crate::{HighlightTag, Span};

/// Start of a `#` comment (after a blank or at the start, outside quotes).
fn comment_start(bytes: &[u8], from: usize, end: usize) -> Option<usize> {
    let mut quote = 0u8;
    let mut i = from;
    while i < end {
        let b = bytes[i];
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if b == b'#' && (i == from || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn word_tag(word: &str) -> Option<HighlightTag> {
    match word.to_ascii_lowercase().as_str() {
        "true" | "false" | "yes" | "no" | "on" | "off" | "null" => Some(HighlightTag::Keyword),
        _ => None,
    }
}

/// Highlights an inline value region.
fn value(sink: &mut Sink, src: &str, start: usize, end: usize) {
    let bytes = src.as_bytes();
    let mut i = start;
    while i < end {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b',' => i += 1,
            b'"' | b'\'' => {
                let e = scan_quoted(bytes, i, b, b == b'"', false).min(end);
                sink.push(i, e, HighlightTag::String);
                i = e.max(i + 1);
            }
            b'[' | b']' | b'{' | b'}' | b'(' | b')' | b'=' | b':' => {
                sink.push(i, i + 1, HighlightTag::Operator);
                i += 1;
            }
            b'%' => {
                let e = bytes[i + 1..end]
                    .iter()
                    .position(|c| *c == b'%')
                    .map_or(end, |p| i + 1 + p + 1);
                sink.push(i, e, HighlightTag::Variable);
                i = e;
            }
            b'@' => {
                let mut e = i + 1;
                while e < end
                    && !matches!(bytes[e], b' ' | b',' | b']' | b'}' | b')' | b'(' | b'\t')
                {
                    e += 1;
                }
                sink.push(i, e, HighlightTag::Decorator);
                i = e;
            }
            b'-' | b'0'..=b'9' | b'.'
                if i < end
                    && (b.is_ascii_digit() || bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) =>
            {
                let e = scan_number(bytes, i).min(end);
                // A number followed by letters is a plain string (`1st`).
                if e < end && bytes[e].is_ascii_alphabetic() {
                    i = e;
                    continue;
                }
                sink.push(i, e, HighlightTag::Number);
                i = e.max(i + 1);
            }
            _ => {
                // A bare word up to a delimiter (stays a plain string),
                // unless it is a keyword or an entity name.
                let mut e = i;
                while e < end
                    && !matches!(bytes[e], b',' | b']' | b'}' | b')' | b'(' | b'=' | b'\n')
                {
                    if bytes[e] == b':' && (e + 1 >= end || bytes[e + 1] == b' ') {
                        break;
                    }
                    e += 1;
                }
                let word = src[i..e].trim_end();
                let we = i + word.len();
                if e < end && bytes[e] == b'(' {
                    sink.push(i, we, HighlightTag::ClassDefinition);
                } else if let Some(tag) = word_tag(word) {
                    sink.push(i, we, tag);
                }
                i = e.max(i + 1);
            }
        }
    }
}

pub fn highlight_neon(src: &str) -> Vec<Span> {
    let bytes = src.as_bytes();
    let mut sink = Sink::default();
    // An open ''' / """ string: its quote byte.
    let mut multiline: Option<u8> = None;
    for (start, end) in lines(src) {
        let i = skip_blank(bytes, start);
        if let Some(q) = multiline {
            let fence = [q, q, q];
            if bytes[i..end].starts_with(&fence)
                && src[i..end].trim() == std::str::from_utf8(&fence).unwrap_or("")
            {
                multiline = None;
            }
            sink.push(start, end, HighlightTag::String);
            continue;
        }
        if i >= end {
            continue;
        }
        let content_end = comment_start(bytes, i, end).unwrap_or(end);
        if content_end < end {
            sink.push(content_end, end, comment_tag(&src[content_end..end]));
        }
        let mut j = i;
        // `- ` list markers (also `- - x`).
        while j < content_end && bytes[j] == b'-' && (j + 1 == content_end || bytes[j + 1] == b' ')
        {
            sink.push(j, j + 1, HighlightTag::Operator);
            j = skip_blank(bytes, j + 1);
        }
        // `key:` (block mapping key).
        let rest = &src[j..content_end];
        let key_end = {
            let mut quote = 0u8;
            let mut depth = 0i32;
            let mut found = None;
            for (k, b) in rest.bytes().enumerate() {
                if quote != 0 {
                    if b == quote {
                        quote = 0;
                    }
                    continue;
                }
                match b {
                    b'"' | b'\'' => quote = b,
                    b'[' | b'{' | b'(' => depth += 1,
                    b']' | b'}' | b')' => depth -= 1,
                    b':' if depth == 0
                        && (k + 1 == rest.len() || rest.as_bytes()[k + 1] == b' ') =>
                    {
                        found = Some(k);
                        break;
                    }
                    _ => {}
                }
            }
            found
        };
        let mut v = j;
        if let Some(k) = key_end {
            let key = rest[..k].trim_end();
            if key.starts_with(['"', '\'']) {
                sink.push(j, j + key.len(), HighlightTag::String);
            } else {
                sink.push(j, j + key.len(), HighlightTag::Key);
            }
            sink.push(j + k, j + k + 1, HighlightTag::Operator);
            v = skip_blank(bytes, j + k + 1);
        }
        let tail = src[v..content_end].trim_end();
        if tail == "'''" || tail == "\"\"\"" {
            multiline = Some(tail.as_bytes()[0]);
            sink.push(v, content_end, HighlightTag::String);
            continue;
        }
        value(&mut sink, src, v, content_end);
    }
    finish(src, sink.spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::testing::{check_all, has, tagged};

    const SAMPLE: &str = "# PHPStan\nincludes:\n    - vendor/x/rules.neon\nparameters:\n    level: 8\n    reportUnmatchedIgnoredErrors: false\n    tmpDir: %rootDir%/../tmp # cache\n    ignoreErrors:\n        - '#^Call to#'\n    inline: [a, {b: 1}]\nservices:\n    - App\\Rule(@logger, yes)\ntext: '''\n  multi: line\n'''\nafter: 1\n";

    #[test]
    fn highlights_neon() {
        let spans = highlight_neon(SAMPLE);
        let t = tagged(SAMPLE, &spans);
        assert!(has(&t, "# PHPStan", HighlightTag::Comment));
        assert!(has(&t, "includes", HighlightTag::Key));
        assert!(has(&t, "level", HighlightTag::Key));
        assert!(has(&t, "8", HighlightTag::Number));
        assert!(has(&t, "false", HighlightTag::Keyword));
        assert!(has(&t, "%rootDir%", HighlightTag::Variable));
        assert!(has(&t, "# cache", HighlightTag::Comment));
        assert!(has(&t, "'#^Call to#'", HighlightTag::String));
        assert!(has(&t, "App\\Rule", HighlightTag::ClassDefinition));
        assert!(has(&t, "@logger", HighlightTag::Decorator));
        assert!(has(&t, "yes", HighlightTag::Keyword));
        assert!(has(&t, "  multi: line", HighlightTag::String));
        assert!(has(&t, "after", HighlightTag::Key));
        assert!(has(&t, "-", HighlightTag::Operator));
        check_all(highlight_neon, SAMPLE);
    }
}
