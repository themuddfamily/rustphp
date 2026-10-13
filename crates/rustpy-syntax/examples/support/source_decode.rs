//! Inert source decoding: no codec imports, filesystem lookups or Python runtime.
#[derive(Debug)]
pub enum DecodeError {
    Invalid(&'static str),
    Unsupported(String),
}
fn cookie(line: &[u8]) -> Option<String> {
    let first = line
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\x0c'))?;
    if line[first] != b'#' {
        return None;
    }
    let tail = &line[first + 1..];
    for i in 0..tail.len().saturating_sub(6) {
        if !tail[i..].starts_with(b"coding") {
            continue;
        }
        let marker = *tail.get(i + 6)?;
        if !matches!(marker, b':' | b'=') {
            continue;
        }
        let mut at = i + 7;
        while tail.get(at).is_some_and(|b| matches!(b, b' ' | b'\t')) {
            at += 1;
        }
        let end = tail[at..]
            .iter()
            .position(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'-' | b'_' | b'.'))
            .map_or(tail.len(), |n| at + n);
        if end > at {
            return Some(String::from_utf8(tail[at..end].to_vec()).expect("ASCII cookie"));
        }
    }
    None
}
pub fn decode(bytes: &[u8]) -> Result<String, DecodeError> {
    let bom = bytes.starts_with(&[0xef, 0xbb, 0xbf]);
    let bytes = if bom { &bytes[3..] } else { bytes };
    let mut header = Vec::with_capacity(bytes.len());
    let mut physical = bytes.iter().peekable();
    while let Some(&b) = physical.next() {
        if b == b'\r' {
            header.push(b'\n');
            if physical.peek().is_some_and(|b| **b == b'\n') {
                physical.next();
            }
        } else {
            header.push(b);
        }
    }
    let mut lines = header.split(|b| *b == b'\n');
    let first = lines.next().unwrap_or_default();
    let mut encoding = cookie(first);
    // CPython accepts a second-line cookie only if first line is blank/comment.
    let first_content = first
        .iter()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\x0c' | b'\r'));
    if encoding.is_none() && first_content.is_none_or(|b| *b == b'#') {
        encoding = lines.next().and_then(cookie);
    }
    let original = encoding.unwrap_or_else(|| "utf-8".into());
    let normalized = original.to_ascii_lowercase().replace('_', "-");
    let utf8 = matches!(normalized.as_str(), "utf-8" | "utf8" | "utf-8-sig")
        || normalized.starts_with("utf-8-");
    let latin1 = matches!(
        normalized.as_str(),
        "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1" | "iso-latin-1"
    ) || normalized.starts_with("latin-1-")
        || normalized.starts_with("iso-8859-1-")
        || normalized.starts_with("iso-latin-1-");
    // CPython's BOM agreement check uses normalized "utf-8", not generic
    // codec alias lookup: bare utf8 is accepted without BOM, rejected with BOM.
    if bom && (!utf8 || normalized == "utf8") {
        return Err(DecodeError::Invalid(
            "UTF8 BOM conflicts with declared source encoding",
        ));
    }
    let text = if utf8 {
        std::str::from_utf8(bytes)
            .map_err(|_| DecodeError::Invalid("Invalid UTF8 source"))?
            .to_owned()
    } else if latin1 {
        bytes.iter().map(|b| char::from(*b)).collect()
    } else if matches!(normalized.as_str(), "ascii" | "us-ascii") {
        if !bytes.is_ascii() {
            return Err(DecodeError::Invalid("Non-ASCII byte in ASCII source"));
        }
        String::from_utf8(bytes.to_vec()).expect("ASCII")
    } else {
        return Err(DecodeError::Unsupported(format!(
            "Independent source codec not mapped: {original}"
        )));
    };
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn primary_cpython_byte_source_goldens() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("source-bytes-goldens.json")).unwrap();
        for fixture in fixtures["fixtures"].as_array().unwrap() {
            let hex = fixture["bytes_hex"].as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            match decode(&bytes) {
                Ok(text) => {
                    let ast = crate::cpython_ast::export(&text).unwrap();
                    assert_eq!(
                        ast.is_some(),
                        fixture["oracle"]["accepted"].as_bool().unwrap(),
                        "{hex}"
                    );
                    if let Some(ast) = ast {
                        assert_eq!(ast, fixture["oracle"]["ast"], "{hex}");
                    }
                }
                Err(DecodeError::Invalid(_)) => {
                    assert_eq!(fixture["oracle"]["accepted"], false, "{hex}")
                }
                Err(DecodeError::Unsupported(message)) => {
                    panic!("primary fixture unsupported: {message}")
                }
            }
        }
    }
    #[test]
    fn actual_cookie_scope_and_lossless_decoded_semantics() {
        assert_eq!(
            decode(b"# coding: latin-1\nx='\xff'\r\n").unwrap(),
            "# coding: latin-1\nx='ÿ'\n"
        );
        assert_eq!(
            decode(b"#!/usr/bin/python\n# coding=ascii\nx=1\n").unwrap(),
            "#!/usr/bin/python\n# coding=ascii\nx=1\n"
        );
        assert!(matches!(
            decode(b"x=1\n# coding: latin-1\nx='\xff'"),
            Err(DecodeError::Invalid(_))
        ));
        assert!(matches!(
            decode(b"\xef\xbb\xbf# coding: latin-1\nx=1"),
            Err(DecodeError::Invalid(_))
        ));
        assert!(matches!(
            decode(b"# coding: cp1252\nx=1"),
            Err(DecodeError::Unsupported(_))
        ));
        assert_eq!(
            decode(b"# ordinary coding mention\nx=1\r").unwrap(),
            "# ordinary coding mention\nx=1\n"
        );
    }
}
