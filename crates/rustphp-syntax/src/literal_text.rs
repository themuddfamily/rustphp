//! Python string literal decoding shared with the optional Python AST and
//! formatter. This byte-independent helper does not need the Python CST.

/// Decodes a Python string literal (prefix + quotes + escapes) into its value.
#[cfg(feature = "python")]
pub fn decode_string_literal(raw: &str) -> String {
    let prefix: String = raw
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    let is_raw = prefix.to_ascii_lowercase().contains('r');
    let body = &raw[prefix.len()..];
    let quote_len = if body.starts_with("\"\"\"") || body.starts_with("'''") {
        3
    } else {
        1
    };
    let mut inner = &body[quote_len.min(body.len())..];
    if inner.len() >= quote_len
        && (inner.ends_with("\"\"\"")
            || inner.ends_with("'''")
            || (quote_len == 1 && (inner.ends_with('"') || inner.ends_with('\''))))
    {
        inner = &inner[..inner.len() - quote_len];
    }
    if is_raw || !inner.contains('\\') {
        return inner.to_string();
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('f') => out.push('\x0c'),
            Some('v') => out.push('\x0b'),
            Some('\\') => out.push('\\'),
            Some('\'') => out.push('\''),
            Some('"') => out.push('"'),
            Some('\n') => {}
            Some('x') => push_hex(&mut chars, 2, &mut out),
            Some('u') => push_hex(&mut chars, 4, &mut out),
            Some('U') => push_hex(&mut chars, 8, &mut out),
            Some('N') => {
                // Named escapes need the unicode database; keep as-is.
                out.push_str("\\N");
            }
            Some(d) if ('0'..='7').contains(&d) => {
                let mut v = d.to_digit(8).unwrap();
                for _ in 0..2 {
                    match chars.peek() {
                        Some(n) if ('0'..='7').contains(n) => {
                            v = v * 8 + n.to_digit(8).unwrap();
                            chars.next();
                        }
                        _ => break,
                    }
                }
                out.push(char::from_u32(v).unwrap_or('\u{FFFD}'));
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(feature = "python")]
fn push_hex(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, n: usize, out: &mut String) {
    let mut v = 0u32;
    let mut taken = 0;
    while taken < n {
        match chars.peek().and_then(|c| c.to_digit(16)) {
            Some(d) => {
                v = v * 16 + d;
                chars.next();
                taken += 1;
            }
            None => break,
        }
    }
    out.push(char::from_u32(v).unwrap_or('\u{FFFD}'));
}

#[cfg(all(test, feature = "python"))]
mod tests {
    use super::decode_string_literal;

    #[test]
    fn python_feature_decodes_literal_escapes_without_ast() {
        assert_eq!(decode_string_literal(r#""a\n\x41é\101""#), "a\nAéA");
        assert_eq!(decode_string_literal("r'\\n'"), "\\n");
        assert_eq!(decode_string_literal("'''x'''"), "x");
    }
}

/// Fallible compatibility adapter for callers shared with PHP-only builds.
/// Decoding Python escapes requires the explicit `python` feature.
pub fn try_decode_string_literal(raw: &str) -> Result<String, &'static str> {
    #[cfg(feature = "python")]
    {
        Ok(decode_string_literal(raw))
    }
    #[cfg(not(feature = "python"))]
    {
        let _ = raw;
        Err("Python literal decoding requires the python feature")
    }
}

#[cfg(all(test, not(feature = "python")))]
mod disabled_tests {
    #[test]
    fn python_literal_decoding_refuses_while_native_php_strings_roundtrip() {
        assert_eq!(
            super::try_decode_string_literal(r#""a\n\u0041""#),
            Err("Python literal decoding requires the python feature")
        );
        let source = r#"<?php $value = "a\n\u{41}"; $raw = '\n';"#;
        let parsed = crate::php::parse(source);
        assert!(parsed.errors().is_empty());
        assert_eq!(parsed.syntax_node().text().to_string(), source);
    }
}
