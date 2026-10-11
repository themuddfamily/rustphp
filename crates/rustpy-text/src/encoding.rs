//! Line endings and character encodings (roadmap §0.2).

use std::fmt;

/// Line separator convention of a file on disk. Documents are always stored
/// with `\n` internally; the original convention is restored on save.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }

    /// Short label used in the status bar, e.g. `LF`.
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
        }
    }

    /// The platform default (`CRLF` on Windows, `LF` elsewhere).
    pub fn platform() -> Self {
        if cfg!(windows) {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        }
    }

    /// Detects the dominant line ending; returns `(ending, mixed)`.
    pub fn detect(text: &str) -> (Self, bool) {
        let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        crlf += 1;
                        i += 1;
                    } else {
                        cr += 1;
                    }
                }
                b'\n' => lf += 1,
                _ => {}
            }
            i += 1;
        }
        let kinds = [(lf, LineEnding::Lf), (crlf, LineEnding::CrLf), (cr, LineEnding::Cr)];
        let present = kinds.iter().filter(|(n, _)| *n > 0).count();
        let best = kinds.iter().max_by_key(|(n, _)| *n).map(|(_, e)| *e).unwrap_or_else(Self::platform);
        (if lf + crlf + cr == 0 { Self::platform() } else { best }, present > 1)
    }

    /// Normalizes every line break in `text` to `\n`.
    pub fn normalize_to_lf(text: &str) -> std::borrow::Cow<'_, str> {
        if !text.contains('\r') {
            return std::borrow::Cow::Borrowed(text);
        }
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            } else {
                out.push(c);
            }
        }
        std::borrow::Cow::Owned(out)
    }

    /// Converts LF-normalized text to this convention.
    pub fn apply(self, text: &str) -> std::borrow::Cow<'_, str> {
        match self {
            LineEnding::Lf => std::borrow::Cow::Borrowed(text),
            other => std::borrow::Cow::Owned(text.replace('\n', other.as_str())),
        }
    }
}

impl fmt::Display for LineEnding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Character encoding of a file. Internally everything is UTF-8.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Latin1,
}

/// A decoding or serialization failure; no partial text or bytes are returned.
#[derive(Debug, thiserror::Error)]
pub enum EncodingError {
    #[error("invalid UTF-8: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    #[error("invalid UTF-16: {0}")]
    Utf16(#[from] std::string::FromUtf16Error),
    #[error("invalid UTF-16: odd byte length")]
    OddUtf16Length,
    #[error("unsupported Python encoding cookie: {0}")]
    UnsupportedCookie(String),
    #[error("Python encoding cookie conflicts with the file encoding")]
    CookieConflict,
    #[error("UTF-16 is supported for text editing but is not a Python source encoding")]
    Utf16PythonSource,
    #[error("character {character:?} at UTF-8 byte {offset} cannot be encoded as Latin-1; select UTF-8 and update the encoding cookie")]
    Unrepresentable { character: char, offset: usize },
}

/// Shared frontend policy: Python files must use a Python source encoding.
/// Cython and generic text files keep generic BOM/UTF-16 text support.
pub fn is_python_source_path(path: &std::path::Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ["py", "pyi", "pyw"].iter().any(|suffix| ext.eq_ignore_ascii_case(suffix)))
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Latin1 => "ISO-8859-1",
        }
    }

    /// Decodes without replacing malformed declared Unicode. Undeclared
    /// invalid UTF-8 retains the editor's explicit, lossless Latin-1 fallback.
    pub fn decode(bytes: &[u8]) -> Result<(String, Encoding), EncodingError> {
        if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            if python_cookie(rest)?.is_some_and(|encoding| encoding != Encoding::Utf8) {
                return Err(EncodingError::CookieConflict);
            }
            return Ok((std::str::from_utf8(rest)?.to_owned(), Encoding::Utf8Bom));
        }
        for (bom, encoding) in [([0xFF, 0xFE], Encoding::Utf16Le), ([0xFE, 0xFF], Encoding::Utf16Be)] {
            if let Some(rest) = bytes.strip_prefix(&bom) {
                if rest.len() % 2 != 0 { return Err(EncodingError::OddUtf16Length); }
                let units: Vec<u16> = rest.chunks_exact(2).map(|c| if encoding == Encoding::Utf16Le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
                return Ok((String::from_utf16(&units)?, encoding));
            }
        }
        match python_cookie(bytes)? {
            Some(Encoding::Latin1) => return Ok((bytes.iter().map(|&b| b as char).collect(), Encoding::Latin1)),
            Some(Encoding::Utf8) => return Ok((std::str::from_utf8(bytes)?.to_owned(), Encoding::Utf8)),
            _ => {}
        }
        Ok(match std::str::from_utf8(bytes) {
            Ok(s) => (s.to_owned(), Encoding::Utf8),
            Err(_) => (bytes.iter().map(|&b| b as char).collect(), Encoding::Latin1),
        })
    }

    /// Python source cannot use UTF-16; generic text documents can.
    pub fn decode_python_source(bytes: &[u8]) -> Result<String, EncodingError> {
        let (text, encoding) = Self::decode(bytes)?;
        if matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be) { return Err(EncodingError::Utf16PythonSource); }
        Ok(text)
    }

    /// Encodes without replacing characters or contradicting a Python cookie.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, EncodingError> {
        if !matches!(self, Encoding::Utf16Le | Encoding::Utf16Be) {
            let actual = if self == Encoding::Utf8Bom { Encoding::Utf8 } else { self };
            if python_cookie(text.as_bytes())?.is_some_and(|declared| declared != actual) { return Err(EncodingError::CookieConflict); }
        }
        Ok(match self {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::Utf8Bom => {
                let mut v = vec![0xEF, 0xBB, 0xBF]; v.extend_from_slice(text.as_bytes()); v
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let mut v = if self == Encoding::Utf16Le { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] };
                for u in text.encode_utf16() { v.extend_from_slice(&if self == Encoding::Utf16Le { u.to_le_bytes() } else { u.to_be_bytes() }); }
                v
            }
            Encoding::Latin1 => {
                let mut bytes = Vec::with_capacity(text.len());
                for (offset, c) in text.char_indices() {
                    if c as u32 > 255 { return Err(EncodingError::Unrepresentable { character: c, offset }); }
                    bytes.push(c as u8);
                }
                bytes
            }
        })
    }

}

// Match PEP 263's comment grammar without scanning beyond the first two lines.
// An unsupported first cookie must not make a second cookie authoritative.
fn python_cookie(bytes: &[u8]) -> Result<Option<Encoding>, EncodingError> {
    fn line_cookie(line: &[u8]) -> Option<&[u8]> {
        let start = line.iter().position(|b| !matches!(b, b' ' | b'\t' | 0x0c))?;
        if line[start] != b'#' { return None; }
        let comment = &line[start + 1..];
        for i in 0..comment.len().saturating_sub(6) {
            if &comment[i..i + 6] != b"coding" || !matches!(comment[i + 6], b':' | b'=') { continue; }
            let rest = &comment[i + 7..];
            let start = rest.iter().position(|b| !matches!(b, b' ' | b'\t')).unwrap_or(rest.len());
            let name = &rest[start..];
            let end = name.iter().position(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'-' | b'_' | b'.')).unwrap_or(name.len());
            if end > 0 { return Some(&name[..end]); }
        }
        None
    }
    fn supported(name: &[u8]) -> Option<Encoding> {
        let name = std::str::from_utf8(name).ok()?.to_ascii_lowercase().replace('_', "-");
        let prefix: String = name.chars().take(12).collect();
        if matches!(name.as_str(), "utf8" | "utf-8" | "u8" | "utf") || prefix.starts_with("utf-8-") {
            Some(Encoding::Utf8)
        } else if matches!(name.as_str(), "latin1" | "latin-1" | "latin" | "l1" | "iso8859-1" | "iso-8859-1" | "iso-latin-1" | "cp819" | "ibm819" | "8859" )
            || ["latin-1-", "iso-8859-1-", "iso-latin-1-"].iter().any(|p| prefix.starts_with(p)) {
            Some(Encoding::Latin1)
        } else { None }
    }
    fn physical_line(bytes: &[u8]) -> (&[u8], &[u8]) {
        let end = bytes.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(bytes.len());
        let separator = if bytes.get(end) == Some(&b'\r') && bytes.get(end + 1) == Some(&b'\n') { 2 } else { usize::from(end < bytes.len()) };
        (&bytes[..end], &bytes[end + separator..])
    }
    let (first, rest) = physical_line(bytes);
    if let Some(name) = line_cookie(first) { return supported(name).map(Some).ok_or_else(|| EncodingError::UnsupportedCookie(String::from_utf8_lossy(name).into_owned())); }
    // Python only consults line two after a comment or blank first line.
    let first = first.iter().copied().find(|b| !matches!(b, b' ' | b'\t' | 0x0c));
    if !matches!(first, None | Some(b'#')) { return Ok(None); }
    match line_cookie(physical_line(rest).0) {
        Some(name) => supported(name).map(Some).ok_or_else(|| EncodingError::UnsupportedCookie(String::from_utf8_lossy(name).into_owned())),
        None => Ok(None),
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_line_endings() {
        assert_eq!(LineEnding::detect("a\nb\n"), (LineEnding::Lf, false));
        assert_eq!(LineEnding::detect("a\r\nb\r\n"), (LineEnding::CrLf, false));
        assert_eq!(LineEnding::detect("a\r\nb\n"), (LineEnding::CrLf, true));
        assert_eq!(LineEnding::detect("a\rb\r"), (LineEnding::Cr, false));
    }

    #[test]
    fn normalizes_and_restores() {
        let n = LineEnding::normalize_to_lf("a\r\nb\rc\n");
        assert_eq!(n, "a\nb\nc\n");
        assert_eq!(LineEnding::CrLf.apply(&n), "a\r\nb\r\nc\r\n");
    }

    #[test]
    fn python_cookies_precede_utf8_detection() {
        for alias in ["latin-1", "LATIN_1", "iso-8859-1", "iso_latin_1", "latin1", "l1", "cp819", "latin-1-extra"] {
            let bytes = format!("# coding: {alias}\ns = \"é\"\n").into_bytes();
            let (text, encoding) = Encoding::decode(&bytes).unwrap();
            assert_eq!(encoding, Encoding::Latin1, "{alias}");
            assert!(text.contains("Ã©"), "{alias}: {text}");
            assert_eq!(encoding.encode(&text).unwrap(), bytes);
        }
        for alias in ["utf-8", "UTF_8", "utf8", "utf-8-extra"] {
            let bytes = format!("# coding={alias}\ns = \"é\"\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()).unwrap(), (bytes, Encoding::Utf8));
        }
    }

    #[test]
    fn cookie_lines_follow_python_comment_boundaries() {
        for prefix in ["", "#!/usr/bin/python\n", "# comment\n", " \t\x0c\n", "\r\n"] {
            let bytes = format!("{prefix} \t\x0c# -*- coding: latin-1 -*-\r\ns = \"é\"\r\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()).unwrap().1, Encoding::Latin1, "{prefix:?}");
        }
        for prefix in ["x = 1\n", "# comment\n# another\n", "# coding: utf-8\n"] {
            let bytes = format!("{prefix}# coding: latin-1\ns = \"é\"\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()).unwrap().1, Encoding::Utf8, "{prefix:?}");
        }
        for comment in ["# Coding: latin-1", "# coding : latin-1", "x = '# coding: latin-1'", "# coding: "] {
            let bytes = format!("{comment}\ns = \"é\"\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()).unwrap().1, Encoding::Utf8, "{comment}");
        }
    }

    #[test]
    fn cookies_do_not_change_bom_decoding() {
        let text = "# coding: utf-8\ns = \"😀é\"\r\n";
        for encoding in [Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be] {
            let bytes = encoding.encode(text).unwrap();
            assert_eq!(Encoding::decode(&bytes).unwrap(), (text.into(), encoding));
        }
    }

    #[test]
    fn malformed_declared_unicode_and_cookie_errors_are_not_replaced() {
        for bytes in [b"\xef\xbb\xbf\xff".as_slice(), b"# coding: utf-8\n\xff", b"\xff\xfea", b"\xff\xfe\x00\xd8", b"\xfe\xff\xdc\x00", b"# coding: unknown-codec\n", b"# coding: latin-1.extra\n", b"\xef\xbb\xbf# coding: latin-1\nx=1"] {
            assert!(Encoding::decode(bytes).is_err(), "{bytes:?}");
        }
        assert!(matches!(Encoding::Latin1.encode("é😀"), Err(EncodingError::Unrepresentable { character: '😀', .. })));
        assert!(Encoding::Utf8.encode("# coding: latin-1\nx=1").is_err());
        assert_eq!(Encoding::decode(b"\xff").unwrap(), ("ÿ".into(), Encoding::Latin1));
        let bytes = Encoding::Utf16Le.encode("x=1").unwrap();
        assert!(Encoding::decode(&bytes).is_ok());
        assert!(matches!(Encoding::decode_python_source(&bytes), Err(EncodingError::Utf16PythonSource)));
    }

    #[test]
    fn decodes_boms() {
        assert_eq!(Encoding::decode(&[0xEF, 0xBB, 0xBF, b'h', b'i']).unwrap(), ("hi".into(), Encoding::Utf8Bom));
        assert_eq!(Encoding::decode(&[0xFF, 0xFE, b'h', 0, b'i', 0]).unwrap(), ("hi".into(), Encoding::Utf16Le));
        assert_eq!(Encoding::decode(&[0xE9]).unwrap(), ("é".into(), Encoding::Latin1));
        assert_eq!(Encoding::Latin1.encode("é").unwrap(), vec![0xE9]);
    }
}
