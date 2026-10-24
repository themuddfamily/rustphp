//! Read-only access to Phar archives (`composer.phar`, `phpunit.phar`): the
//! loader stub, the manifest (alias, metadata, entries) and the entries'
//! contents, so the index can scan the classes inside and the IDE can show
//! an archive as a read-only directory.
//!
//! Only the native Phar format is read (what `box`, Composer and PHPUnit
//! ship); tar- and zip-based archives are reported as unsupported. Entries
//! may be stored or deflate-compressed; bzip2 entries are listed but cannot
//! be read.

use sha2::Digest;
use std::io::Read;
use std::path::{Path, PathBuf};

const ZLIB: u32 = 0x0000_1000;
const BZIP2: u32 = 0x0000_2000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PharEntry {
    /// Path inside the archive (`src/Composer/Composer.php`).
    pub name: String,
    pub size: u32,
    pub compressed_size: u32,
    pub timestamp: u32,
    pub crc32: u32,
    pub flags: u32,
    /// Offset of the entry's data in the archive file.
    offset: u64,
}

impl PharEntry {
    pub fn compression(&self) -> &'static str {
        if self.flags & ZLIB != 0 {
            "gzip"
        } else if self.flags & BZIP2 != 0 {
            "bzip2"
        } else {
            "none"
        }
    }
    /// Unix permission bits.
    pub fn permissions(&self) -> u32 {
        self.flags & 0o777
    }
}

/// Signature algorithm and whether it was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PharSignature {
    None,
    /// Verified against the archive contents.
    Verified(&'static str),
    /// Present but not checked here (MD5, SHA1, OpenSSL).
    Unchecked(&'static str),
    Invalid(&'static str),
}

#[derive(Clone, Debug)]
pub struct PharArchive {
    path: PathBuf,
    bytes: std::sync::Arc<[u8]>,
    stub: String,
    alias: String,
    /// Global metadata (PHP `serialize()` format), raw.
    metadata: String,
    api: String,
    /// Global manifest flags (signature present, default compression).
    pub flags: u32,
    entries: Vec<PharEntry>,
    signature: PharSignature,
}

#[derive(Debug)]
pub enum PharError {
    Io(std::io::Error),
    Format(String),
}

impl std::fmt::Display for PharError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PharError::Io(error) => error.fmt(f),
            PharError::Format(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for PharError {}

fn format(message: impl Into<String>) -> PharError {
    PharError::Format(message.into())
}

/// `phar://<archive>/<entry>`: the path index entries and editors use.
pub fn phar_url(archive: &Path, entry: &str) -> String {
    format!(
        "phar://{}/{}",
        archive.display(),
        entry.trim_start_matches('/')
    )
}

/// Splits a `phar://` path into the archive and the entry name.
pub fn split_phar_url(url: &str) -> Option<(PathBuf, String)> {
    let rest = url.strip_prefix("phar://")?;
    let at = rest.to_ascii_lowercase().find(".phar/")? + ".phar".len();
    Some((PathBuf::from(&rest[..at]), rest[at + 1..].to_owned()))
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], PharError> {
        let end = self
            .at
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| format("Truncated Phar manifest"))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }
    fn u32(&mut self) -> Result<u32, PharError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    /// The manifest API version is the one big-endian field.
    fn u16_be(&mut self) -> Result<u16, PharError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn string(&mut self) -> Result<String, PharError> {
        let length = self.u32()? as usize;
        Ok(String::from_utf8_lossy(self.take(length)?).into_owned())
    }
}

impl PharArchive {
    pub fn open(path: &Path) -> Result<PharArchive, PharError> {
        let bytes = std::fs::read(path).map_err(PharError::Io)?;
        Self::parse(path, bytes)
    }

    pub fn parse(path: &Path, bytes: Vec<u8>) -> Result<PharArchive, PharError> {
        if bytes.starts_with(b"PK\x03\x04") || bytes.get(257..262) == Some(b"ustar") {
            return Err(format("Zip- and tar-based Phar archives are not supported"));
        }
        let marker = b"__HALT_COMPILER();";
        let halt = bytes
            .windows(marker.len())
            .position(|window| window.eq_ignore_ascii_case(marker))
            .ok_or_else(|| format("Not a Phar archive: no __HALT_COMPILER(); stub"))?;
        let mut at = halt + marker.len();
        // ` ?>` and one newline may follow the call.
        if bytes[at..].starts_with(b" ?>") {
            at += 3;
        } else if bytes[at..].starts_with(b"?>") {
            at += 2;
        }
        if bytes[at..].starts_with(b"\r\n") {
            at += 2;
        } else if bytes[at..].starts_with(b"\n") {
            at += 1;
        }
        let stub = String::from_utf8_lossy(&bytes[..at]).into_owned();
        let mut cursor = Cursor { bytes: &bytes, at };
        let manifest_length = cursor.u32()? as usize;
        let data_start = at
            .checked_add(4 + manifest_length)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| format("Phar manifest exceeds the file"))?;
        let count = cursor.u32()?;
        let api = cursor.u16_be()?;
        let flags = cursor.u32()?;
        let alias = cursor.string()?;
        let metadata = cursor.string()?;
        if count as usize > manifest_length / 24 + 1 {
            return Err(format("Implausible Phar entry count"));
        }
        let mut entries = Vec::with_capacity(count as usize);
        let mut offset = data_start as u64;
        for _ in 0..count {
            let name = cursor.string()?;
            let size = cursor.u32()?;
            let timestamp = cursor.u32()?;
            let compressed_size = cursor.u32()?;
            let crc32 = cursor.u32()?;
            let entry_flags = cursor.u32()?;
            let _metadata = cursor.string()?;
            entries.push(PharEntry {
                name: name.trim_start_matches('/').replace('\\', "/"),
                size,
                compressed_size,
                timestamp,
                crc32,
                flags: entry_flags,
                offset,
            });
            offset += u64::from(compressed_size);
        }
        if offset > bytes.len() as u64 {
            return Err(format("Phar entries exceed the file"));
        }
        let signature = signature(&bytes, flags);
        Ok(PharArchive {
            path: path.to_path_buf(),
            bytes: bytes.into(),
            stub,
            alias,
            metadata,
            api: format!("{}.{}.{}", api >> 12, (api >> 8) & 0xF, (api >> 4) & 0xF),
            flags,
            entries,
            signature,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    /// The PHP loader stub (everything up to `__HALT_COMPILER();`).
    pub fn stub(&self) -> &str {
        &self.stub
    }
    pub fn alias(&self) -> &str {
        &self.alias
    }
    pub fn metadata(&self) -> &str {
        &self.metadata
    }
    pub fn api_version(&self) -> &str {
        &self.api
    }
    pub fn entries(&self) -> &[PharEntry] {
        &self.entries
    }
    pub fn entry(&self, name: &str) -> Option<&PharEntry> {
        let name = name.trim_start_matches('/');
        self.entries.iter().find(|entry| entry.name == name)
    }
    pub fn signature(&self) -> &PharSignature {
        &self.signature
    }

    /// The entry's contents (decompressed, CRC-checked).
    pub fn read(&self, entry: &PharEntry) -> Result<Vec<u8>, PharError> {
        let start = entry.offset as usize;
        let raw = self
            .bytes
            .get(start..start + entry.compressed_size as usize)
            .ok_or_else(|| format("Phar entry data exceeds the file"))?;
        let data = if entry.flags & ZLIB != 0 {
            let mut out = Vec::with_capacity(entry.size as usize);
            flate2::read::DeflateDecoder::new(raw)
                .take(u64::from(entry.size) + 1)
                .read_to_end(&mut out)
                .map_err(PharError::Io)?;
            out
        } else if entry.flags & BZIP2 != 0 {
            return Err(format(format!(
                "{}: bzip2-compressed Phar entries are not supported",
                entry.name
            )));
        } else {
            raw.to_vec()
        };
        if data.len() != entry.size as usize {
            return Err(format(format!("{}: size mismatch", entry.name)));
        }
        let mut crc = flate2::Crc::new();
        crc.update(&data);
        if crc.sum() != entry.crc32 {
            return Err(format(format!("{}: CRC32 mismatch", entry.name)));
        }
        Ok(data)
    }

    /// Directory listing for a read-only virtual directory: the direct
    /// children of `dir` (`""` for the root) as `(name, is_dir)`.
    pub fn list(&self, dir: &str) -> Vec<(String, bool)> {
        let dir = dir.trim_matches('/');
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut out: Vec<(String, bool)> = Vec::new();
        for entry in &self.entries {
            let Some(rest) = entry.name.strip_prefix(&prefix) else {
                continue;
            };
            let (name, is_dir) = match rest.split_once('/') {
                Some((name, _)) => (name, true),
                None => (rest, false),
            };
            if !name.is_empty() && !out.iter().any(|(n, d)| n == name && *d == is_dir) {
                out.push((name.to_owned(), is_dir));
            }
        }
        out.sort_by(|a, b| (!a.1, &a.0).cmp(&(!b.1, &b.0)));
        out
    }

    /// Summary shown for the archive (stub/manifest info).
    pub fn describe(&self) -> String {
        let compressed = self
            .entries
            .iter()
            .filter(|entry| entry.flags & (ZLIB | BZIP2) != 0)
            .count();
        let signature = match &self.signature {
            PharSignature::None => "none".to_owned(),
            PharSignature::Verified(kind) => format!("{kind} (verified)"),
            PharSignature::Unchecked(kind) => format!("{kind} (not checked)"),
            PharSignature::Invalid(kind) => format!("{kind} (INVALID)"),
        };
        format!(
            "Phar API {}\nAlias: {}\nEntries: {} ({} compressed)\nSignature: {}\nMetadata: {}\nStub: {} lines",
            self.api,
            if self.alias.is_empty() { "—" } else { &self.alias },
            self.entries.len(),
            compressed,
            signature,
            if self.metadata.is_empty() { "—" } else { &self.metadata },
            self.stub.lines().count()
        )
    }
}

fn signature(bytes: &[u8], flags: u32) -> PharSignature {
    const HAS_SIGNATURE: u32 = 0x0001_0000;
    if flags & HAS_SIGNATURE == 0 || bytes.len() < 8 || &bytes[bytes.len() - 4..] != b"GBMB" {
        return PharSignature::None;
    }
    let kind = u32::from_le_bytes(bytes[bytes.len() - 8..bytes.len() - 4].try_into().unwrap());
    let (name, length) = match kind {
        0x0001 => ("MD5", 16),
        0x0002 => ("SHA-1", 20),
        0x0003 => ("SHA-256", 32),
        0x0004 => ("SHA-512", 64),
        0x0010 => return PharSignature::Unchecked("OpenSSL"),
        _ => return PharSignature::Unchecked("unknown"),
    };
    let Some(signed_end) = bytes.len().checked_sub(8 + length) else {
        return PharSignature::Invalid(name);
    };
    let expected = &bytes[signed_end..bytes.len() - 8];
    let signed = &bytes[..signed_end];
    let matches = match kind {
        0x0003 => sha2::Sha256::digest(signed).as_slice() == expected,
        0x0004 => sha2::Sha512::digest(signed).as_slice() == expected,
        _ => return PharSignature::Unchecked(name),
    };
    if matches {
        PharSignature::Verified(name)
    } else {
        PharSignature::Invalid(name)
    }
}

#[doc(hidden)]
pub mod tests_support {
    use super::*;
    /// Writes a small native Phar (entries `(name, text, deflate)`, SHA-256
    /// signature) for tests of Phar consumers.
    #[doc(hidden)]
    pub fn build_phar(entries: &[(&str, &str, bool)]) -> Vec<u8> {
        use std::io::Write;
        let mut out = b"<?php echo 'stub'; __HALT_COMPILER(); ?>\r\n".to_vec();
        let mut manifest = Vec::new();
        let mut data = Vec::new();
        manifest.extend((entries.len() as u32).to_le_bytes());
        manifest.extend(0x1110u16.to_be_bytes());
        manifest.extend(0x0001_0000u32.to_le_bytes());
        manifest.extend(9u32.to_le_bytes());
        manifest.extend(b"test.phar");
        manifest.extend(0u32.to_le_bytes());
        for (name, text, compress) in entries {
            let stored = if *compress {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                encoder.write_all(text.as_bytes()).unwrap();
                encoder.finish().unwrap()
            } else {
                text.as_bytes().to_vec()
            };
            let mut crc = flate2::Crc::new();
            crc.update(text.as_bytes());
            manifest.extend((name.len() as u32).to_le_bytes());
            manifest.extend(name.as_bytes());
            manifest.extend((text.len() as u32).to_le_bytes());
            manifest.extend(1_700_000_000u32.to_le_bytes());
            manifest.extend((stored.len() as u32).to_le_bytes());
            manifest.extend(crc.sum().to_le_bytes());
            manifest.extend((0o644 | if *compress { ZLIB } else { 0 }).to_le_bytes());
            manifest.extend(0u32.to_le_bytes());
            data.extend(stored);
        }
        out.extend((manifest.len() as u32).to_le_bytes());
        out.extend(manifest);
        out.extend(data);
        let digest = sha2::Sha256::digest(&out);
        out.extend(digest);
        out.extend(3u32.to_le_bytes());
        out.extend(b"GBMB");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::build_phar;
    use super::*;

    #[test]
    fn native_phar_manifest_entries_and_signature_are_read() {
        let bytes = build_phar(&[
            (
                "src/Tool.php",
                "<?php namespace Tool; class Runner {}",
                false,
            ),
            (
                "src/Sub/Deep.php",
                "<?php class Deep { function go() {} }",
                true,
            ),
            ("bin/tool", "#!/usr/bin/env php", false),
        ]);
        let archive = PharArchive::parse(Path::new("/x/tool.phar"), bytes.clone()).unwrap();
        assert_eq!(archive.alias(), "test.phar");
        assert_eq!(archive.api_version(), "1.1.1");
        assert!(archive.stub().ends_with("__HALT_COMPILER(); ?>\r\n"));
        assert_eq!(archive.entries().len(), 3);
        assert_eq!(archive.signature(), &PharSignature::Verified("SHA-256"));
        let deep = archive.entry("src/Sub/Deep.php").unwrap();
        assert_eq!(deep.compression(), "gzip");
        assert_eq!(
            archive.read(deep).unwrap(),
            b"<?php class Deep { function go() {} }"
        );
        assert_eq!(
            archive.list(""),
            [("bin".to_string(), true), ("src".to_string(), true)]
        );
        assert_eq!(
            archive.list("src"),
            [("Sub".to_string(), true), ("Tool.php".to_string(), false)]
        );
        assert!(archive.describe().contains("SHA-256 (verified)"));
        // A flipped data byte breaks both the CRC and the signature.
        let mut damaged = bytes;
        let at = damaged.len() - 60;
        damaged[at] ^= 1;
        let damaged = PharArchive::parse(Path::new("/x/tool.phar"), damaged).unwrap();
        assert_eq!(damaged.signature(), &PharSignature::Invalid("SHA-256"));
        assert_eq!(
            split_phar_url(&phar_url(Path::new("/x/tool.phar"), "src/Tool.php")),
            Some((PathBuf::from("/x/tool.phar"), "src/Tool.php".into()))
        );
        assert!(PharArchive::parse(Path::new("a"), b"<?php echo 1;".to_vec()).is_err());
    }

    /// `RUSTPHP_PHAR=/usr/local/bin/composer cargo test -p rustphp-index real_phar -- --ignored`
    #[test]
    #[ignore = "needs a real Phar (RUSTPHP_PHAR)"]
    fn real_phar_reads_every_entry() {
        let path = PathBuf::from(std::env::var_os("RUSTPHP_PHAR").unwrap());
        let archive = PharArchive::open(&path).unwrap();
        let mut php = 0;
        for entry in archive.entries() {
            archive.read(entry).unwrap();
            php += usize::from(entry.name.ends_with(".php"));
        }
        eprintln!("{}\nPHP entries: {php}", archive.describe());
        assert!(php > 0);
        assert!(!matches!(archive.signature(), PharSignature::Invalid(_)));
    }
}
