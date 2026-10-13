//! Independent Python literal values. Unsupported semantics never become guessed values.
use super::{Result, Unsupported};
use serde_json::{json, Number, Value};
use std::str::FromStr;
use unicode_normalization::UnicodeNormalization;

pub(super) fn identifier(text: &str) -> Result<String> {
    if text.is_empty() {
        return Err(Unsupported("Empty identifier".into()));
    }
    if !super::unicode15_ident::identifier(text) {
        return Err(Unsupported(
            "Identifier outside CPython3.12 Unicode15 repertoire".into(),
        ));
    }
    Ok(text.nfkc().collect())
}
pub(super) fn decimal_limit_exceeded(text: &str) -> bool {
    let digits = text.replace('_', "");
    // CPython's lexer special-cases all-zero decimal literals: those need no
    // decimal-to-bigint conversion. Radix conversions are exempt from this limit.
    digits.bytes().all(|b| b.is_ascii_digit())
        && digits.bytes().any(|b| b != b'0')
        && digits.len() > 4300
}
pub(super) fn integer(text: &str) -> Result<Value> {
    if decimal_limit_exceeded(text) {
        return Err(Unsupported(
            "CPython default decimal4300-digit admission exceeded".into(),
        ));
    }
    let clean = text.replace('_', "");
    if clean.len() > 8192 {
        return Err(Unsupported(
            "Integer conversion exceeds 8192-digit budget".into(),
        ));
    }
    let (radix, digits) = if clean.starts_with("0x") || clean.starts_with("0X") {
        (16, &clean[2..])
    } else if clean.starts_with("0o") || clean.starts_with("0O") {
        (8, &clean[2..])
    } else if clean.starts_with("0b") || clean.starts_with("0B") {
        (2, &clean[2..])
    } else {
        (10, clean.as_str())
    };
    if digits.is_empty() {
        return Err(Unsupported("Empty integer".into()));
    }
    // Base conversion into little-endian decimal digits avoids machine-sized truncation.
    let mut decimal = vec![0u8];
    for c in digits.chars() {
        let mut carry = c
            .to_digit(radix)
            .ok_or_else(|| Unsupported("Invalid integer digit".into()))?;
        for d in &mut decimal {
            let n = u32::from(*d) * radix + carry;
            *d = (n % 10) as u8;
            carry = n / 10;
        }
        while carry > 0 {
            decimal.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    let text: String = decimal
        .iter()
        .rev()
        .map(|d| char::from(b'0' + *d))
        .collect();
    Ok(Value::Number(Number::from_str(&text).map_err(|_| {
        Unsupported("JSON arbitrary_precision feature required".into())
    })?))
}
fn float_repr(value: f64) -> String {
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-inf"
        } else {
            "inf"
        }
        .into();
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .into();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let shortest = value.abs().to_string();
    let (mantissa, extra) = shortest
        .split_once(['e', 'E'])
        .map_or((shortest.as_str(), 0), |(m, e)| {
            (m, e.parse::<i32>().expect("Rust decimal exponent"))
        });
    let point = mantissa.find('.').unwrap_or(mantissa.len()) as i32;
    let mut digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let leading = digits.chars().take_while(|c| *c == '0').count();
    digits.drain(..leading);
    let exponent = point + extra - leading as i32 - 1;
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    if !(-4..16).contains(&exponent) {
        let mut m = digits[..1].to_owned();
        if digits.len() > 1 {
            m.push('.');
            m.push_str(&digits[1..]);
        }
        format!(
            "{sign}{m}e{}{:02}",
            if exponent < 0 { '-' } else { '+' },
            exponent.abs()
        )
    } else {
        let point = exponent + 1;
        let value = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        };
        format!("{sign}{value}")
    }
}
pub(super) fn float(text: &str, imaginary: bool) -> Result<Value> {
    let clean = text.trim_end_matches(['j', 'J']).replace('_', "");
    let value = clean
        .parse::<f64>()
        .map_err(|_| Unsupported("Invalid float literal".into()))?;
    if value.is_nan() {
        return Err(Unsupported("NaN literal".into()));
    }
    let mut repr = float_repr(value);
    if imaginary {
        if repr.ends_with(".0") {
            repr.truncate(repr.len() - 2);
        }
        repr.push('j');
    }
    Ok(json!({"literal_type":if imaginary{"complex"}else{"float"},"repr":repr}))
}
pub(super) enum Decoded {
    Text(String, Option<String>),
    Bytes(Vec<u8>),
}
fn scalar(value: u32) -> Result<char> {
    char::from_u32(value).ok_or_else(|| {
        Unsupported(
            "Lone-surrogate/out-of-range string scalar not representable in JSON String".into(),
        )
    })
}
pub(super) fn string(raw: &str) -> Result<Decoded> {
    let prefix_len = raw.bytes().take_while(u8::is_ascii_alphabetic).count();
    let prefix = &raw[..prefix_len];
    let lower = prefix.to_ascii_lowercase();
    if !matches!(lower.as_str(), "" | "r" | "u" | "b" | "br" | "rb") {
        return Err(Unsupported("Formatted/template string literal".into()));
    }
    let body = &raw[prefix_len..];
    let q = if body.starts_with("\"\"\"") || body.starts_with("'''") {
        3
    } else {
        1
    };
    if body.len() < 2 * q {
        return Err(Unsupported("Unterminated string token".into()));
    }
    let inner = body[q..body.len() - q]
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let bytes = lower.contains('b');
    let raw_mode = lower.contains('r');
    if bytes && !inner.is_ascii() {
        return Err(Unsupported("Non-ASCII source in bytes literal".into()));
    }
    let mut out = String::new();
    let mut byte_out = Vec::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        let mut pieces = String::new();
        let mut byte = None;
        if c != '\\' || raw_mode {
            pieces.push(c);
        } else {
            let e = chars
                .next()
                .ok_or_else(|| Unsupported("Dangling string escape".into()))?;
            match e {
                '\n' => {}
                '\\' | '\'' | '"' => pieces.push(e),
                'a' => pieces.push('\x07'),
                'b' => pieces.push('\x08'),
                'f' => pieces.push('\x0c'),
                'n' => pieces.push('\n'),
                'r' => pieces.push('\r'),
                't' => pieces.push('\t'),
                'v' => pieces.push('\x0b'),
                '0'..='7' => {
                    let mut n = e.to_digit(8).unwrap();
                    for _ in 0..2 {
                        if chars.peek().is_some_and(|c| matches!(c, '0'..='7')) {
                            n = n * 8 + chars.next().unwrap().to_digit(8).unwrap();
                        } else {
                            break;
                        }
                    }
                    if bytes {
                        byte = Some((n % 256) as u8);
                    } else {
                        pieces.push(scalar(n)?);
                    }
                }
                'x' | 'u' | 'U' if e == 'x' || !bytes => {
                    let count = match e {
                        'x' => 2,
                        'u' => 4,
                        _ => 8,
                    };
                    let mut n = 0;
                    for _ in 0..count {
                        n = n * 16
                            + chars
                                .next()
                                .and_then(|c| c.to_digit(16))
                                .ok_or_else(|| Unsupported("Malformed hex escape".into()))?;
                    }
                    if bytes {
                        byte = Some(n as u8);
                    } else {
                        pieces.push(scalar(n)?);
                    }
                }
                'N' if !bytes => {
                    return Err(Unsupported("Named Unicode escape lookup not mapped".into()))
                }
                _ => {
                    pieces.push('\\');
                    pieces.push(e);
                }
            }
        }
        if bytes {
            if let Some(b) = byte {
                byte_out.push(b);
            } else {
                byte_out.extend(pieces.bytes());
            }
        } else {
            out.push_str(&pieces);
        }
    }
    Ok(if bytes {
        Decoded::Bytes(byte_out)
    } else {
        Decoded::Text(
            out,
            if prefix == "u" {
                Some("u".into())
            } else {
                None
            },
        )
    })
}
pub(super) fn append(left: Decoded, right: Decoded) -> Result<Decoded> {
    Ok(match (left, right) {
        (Decoded::Text(mut a, kind), Decoded::Text(b, _)) => {
            a.push_str(&b);
            Decoded::Text(a, kind)
        }
        (Decoded::Bytes(mut a), Decoded::Bytes(b)) => {
            a.extend(b);
            Decoded::Bytes(a)
        }
        _ => return Err(Unsupported("Mixed bytes and text concatenation".into())),
    })
}
pub(super) fn constant(value: Decoded) -> Value {
    match value {
        Decoded::Text(value, kind) => json!({"value":value,"kind":kind}),
        Decoded::Bytes(bytes) => {
            let quote = if bytes.contains(&b'\'') && !bytes.contains(&b'"') {
                b'"'
            } else {
                b'\''
            };
            let mut repr = format!("b{}", char::from(quote));
            for b in bytes {
                match b {
                    b'\\' => repr.push_str("\\\\"),
                    b'\n' => repr.push_str("\\n"),
                    b'\r' => repr.push_str("\\r"),
                    b'\t' => repr.push_str("\\t"),
                    _ if b == quote => {
                        repr.push('\\');
                        repr.push(char::from(b));
                    }
                    32..=126 => repr.push(char::from(b)),
                    _ => repr.push_str(&format!("\\x{b:02x}")),
                }
            }
            repr.push(char::from(quote));
            json!({"value":{"literal_type":"bytes","repr":repr},"kind":null})
        }
    }
}
