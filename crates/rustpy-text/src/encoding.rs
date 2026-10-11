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

    /// Decodes raw bytes, detecting BOMs and falling back to Latin-1 for
    /// invalid UTF-8. Supported UTF-8 and Latin-1 Python encoding cookies take
    /// precedence over that fallback. Unknown codecs and BOM/cookie conflicts
    /// still need a fallible decoding API. Returns the text and encoding.
    pub fn decode(bytes: &[u8]) -> (String, Encoding) {
        if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            return (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8Bom);
        }
        if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
            let units: Vec<u16> = rest.chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
            return (String::from_utf16_lossy(&units), Encoding::Utf16Le);
        }
        if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
            let units: Vec<u16> = rest.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
            return (String::from_utf16_lossy(&units), Encoding::Utf16Be);
        }
        match python_cookie(bytes) {
            Some(Encoding::Latin1) => return (bytes.iter().map(|&b| b as char).collect(), Encoding::Latin1),
            Some(Encoding::Utf8) => return (String::from_utf8_lossy(bytes).into_owned(), Encoding::Utf8),
            _ => {}
        }
        match std::str::from_utf8(bytes) {
            Ok(s) => (s.to_owned(), Encoding::Utf8),
            Err(_) => (bytes.iter().map(|&b| b as char).collect(), Encoding::Latin1),
        }
    }

    /// Encodes UTF-8 text into this encoding's byte representation.
    pub fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::Utf8Bom => {
                let mut v = vec![0xEF, 0xBB, 0xBF];
                v.extend_from_slice(text.as_bytes());
                v
            }
            Encoding::Utf16Le => {
                let mut v = vec![0xFF, 0xFE];
                for u in text.encode_utf16() {
                    v.extend_from_slice(&u.to_le_bytes());
                }
                v
            }
            Encoding::Utf16Be => {
                let mut v = vec![0xFE, 0xFF];
                for u in text.encode_utf16() {
                    v.extend_from_slice(&u.to_be_bytes());
                }
                v
            }
            Encoding::Latin1 => text.chars().map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }).collect(),
        }
    }
}

// Match PEP 263's comment grammar without scanning beyond the first two lines.
// An unsupported first cookie must not make a second cookie authoritative.
fn python_cookie(bytes: &[u8]) -> Option<Encoding> {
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
    if let Some(name) = line_cookie(first) { return supported(name); }
    // Python only consults line two after a comment or blank first line.
    let first = first.iter().copied().find(|b| !matches!(b, b' ' | b'\t' | 0x0c));
    if !matches!(first, None | Some(b'#')) { return None; }
    supported(line_cookie(physical_line(rest).0)?)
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
            let (text, encoding) = Encoding::decode(&bytes);
            assert_eq!(encoding, Encoding::Latin1, "{alias}");
            assert!(text.contains("Ã©"), "{alias}: {text}");
            assert_eq!(encoding.encode(&text), bytes);
        }
        for alias in ["utf-8", "UTF_8", "utf8", "utf-8-extra"] {
            let bytes = format!("# coding={alias}\ns = \"é\"\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()), (bytes, Encoding::Utf8));
        }
    }

    #[test]
    fn cookie_lines_follow_python_comment_boundaries() {
        for prefix in ["", "#!/usr/bin/python\n", "# comment\n", " \t\x0c\n", "\r\n"] {
            let bytes = format!("{prefix} \t\x0c# -*- coding: latin-1 -*-\r\ns = \"é\"\r\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()).1, Encoding::Latin1, "{prefix:?}");
        }
        for prefix in ["x = 1\n", "# comment\n# another\n", "# coding: utf-8\n", "# coding: unknown-codec\n"] {
            let bytes = format!("{prefix}# coding: latin-1\ns = \"é\"\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()).1, Encoding::Utf8, "{prefix:?}");
        }
        for comment in ["# Coding: latin-1", "# coding : latin-1", "x = '# coding: latin-1'", "# coding: ", "# coding: latin-1.extra"] {
            let bytes = format!("{comment}\ns = \"é\"\n");
            assert_eq!(Encoding::decode(bytes.as_bytes()).1, Encoding::Utf8, "{comment}");
        }
    }

    #[test]
    fn cookies_do_not_change_bom_decoding() {
        let text = "# coding: utf-8\ns = \"😀é\"\r\n";
        for encoding in [Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be] {
            let bytes = encoding.encode(text);
            assert_eq!(Encoding::decode(&bytes), (text.into(), encoding));
        }
    }

    #[test]
    fn decodes_boms() {
        assert_eq!(Encoding::decode(&[0xEF, 0xBB, 0xBF, b'h', b'i']), ("hi".into(), Encoding::Utf8Bom));
        assert_eq!(Encoding::decode(&[0xFF, 0xFE, b'h', 0, b'i', 0]), ("hi".into(), Encoding::Utf16Le));
        assert_eq!(Encoding::decode(&[0xE9]), ("é".into(), Encoding::Latin1));
        assert_eq!(Encoding::Latin1.encode("é"), vec![0xE9]);
    }
}
