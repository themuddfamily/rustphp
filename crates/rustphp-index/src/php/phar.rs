//! Read-only access to Phar archives (`composer.phar`, `phpunit.phar`): the
//! loader stub, the manifest (alias, metadata, entries) and the entries'
//! contents, so the index can scan the classes inside and the IDE can show
//! an archive as a read-only directory.
//!
//! Native, USTAR/GNU-tar and classic ZIP Phar containers are read without
//! executing stubs or deserializing PHP metadata. Every decompression and
//! manifest inventory has explicit byte/entry limits.

use sha2::Digest;
use std::path::{Path, PathBuf};

#[cfg(test)]
#[path = "phar_containers_tests.rs"]
mod container_tests;
#[path = "phar_containers.rs"]
mod containers;
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_METADATA_BYTES: usize = 1024 * 1024;
const ZLIB: u32 = 0x0000_1000;
const BZIP2: u32 = 0x0000_2000;

/// Physical container framing, independent of filename or outer compression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PharContainerKind {
    Native,
    Tar,
    Zip,
}

/// Bounds for inert archive inspection. Custom bounds can tighten the native
/// safety ceilings; they never enable execution or metadata deserialization.
/// `max_archive_bytes` bounds both supplied and outer-inflated bytes;
/// `max_total_bytes` bounds declared decoded entries (including TAR links),
/// native stub/alias/metadata and ZIP comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PharReadLimits {
    pub max_archive_bytes: usize,
    pub max_entry_bytes: usize,
    pub max_total_bytes: u64,
    pub max_entries: usize,
    /// Individual stub, alias and opaque metadata payload bounds.
    pub max_metadata_bytes: usize,
}
impl Default for PharReadLimits {
    fn default() -> Self {
        Self {
            max_archive_bytes: MAX_ARCHIVE_BYTES,
            max_entry_bytes: MAX_ENTRY_BYTES,
            max_total_bytes: MAX_TOTAL_BYTES,
            max_entries: MAX_ENTRIES,
            max_metadata_bytes: MAX_METADATA_BYTES,
        }
    }
}
impl PharReadLimits {
    fn effective(self) -> Self {
        Self {
            max_archive_bytes: self.max_archive_bytes.min(MAX_ARCHIVE_BYTES),
            max_entry_bytes: self.max_entry_bytes.min(MAX_ENTRY_BYTES),
            max_total_bytes: self.max_total_bytes.min(MAX_TOTAL_BYTES),
            max_entries: self.max_entries.min(MAX_ENTRIES),
            max_metadata_bytes: self
                .max_metadata_bytes
                .min(MAX_METADATA_BYTES)
                .min(self.max_entry_bytes)
                .min(self.max_archive_bytes)
                .min(usize::try_from(self.max_total_bytes).unwrap_or(usize::MAX)),
        }
    }
}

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
    directory: bool,
    metadata_bytes: Vec<u8>,
}

impl PharEntry {
    /// Exact inert metadata bytes; never PHP-unserialized.
    pub fn raw_metadata(&self) -> &[u8] {
        &self.metadata_bytes
    }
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
    metadata_bytes: Vec<u8>,
    limits: PharReadLimits,
    container_kind: PharContainerKind,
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

const EXTENSIONS: &[&str] = &[
    ".phar.tar.bz2",
    ".phar.tar.gz",
    ".phar.tgz",
    ".phar.tbz2",
    ".phar.tbz",
    ".phar.tar",
    ".phar.zip",
    ".phar.bz2",
    ".phar.gz",
    ".phar",
];
/// Physical Phar container names, independent of format sniffing. Virtual
/// entry URLs are deliberately excluded from filesystem discovery.
pub fn is_phar_path(path: &Path) -> bool {
    !path.to_string_lossy().starts_with("phar://")
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                EXTENSIONS.iter().any(|ext| name.ends_with(ext))
            })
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
    let lower = rest.to_ascii_lowercase();
    let at = EXTENSIONS
        .iter()
        .filter_map(|extension| {
            let boundary = format!("{extension}/");
            lower.find(&boundary).map(|at| at + extension.len())
        })
        .min()?;
    Some((PathBuf::from(&rest[..at]), rest[at + 1..].to_owned()))
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], PharError> {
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
    fn raw_string(&mut self, limit: usize) -> Result<&'a [u8], PharError> {
        let length = self.u32()? as usize;
        if length > limit {
            return Err(format("Phar metadata exceeds the configured byte limit"));
        }
        self.take(length)
    }
}

impl PharArchive {
    pub fn open(path: &Path) -> Result<PharArchive, PharError> {
        let mut file = std::fs::File::open(path).map_err(PharError::Io)?;
        let bytes = containers::bounded(&mut file, MAX_ARCHIVE_BYTES)?;
        Self::parse(path, bytes)
    }

    pub fn parse(path: &Path, bytes: Vec<u8>) -> Result<PharArchive, PharError> {
        Self::parse_with_limits(path, bytes, PharReadLimits::default())
    }

    /// Parse exactly the caller's captured bytes, applying limits before any
    /// container inflation, entry materialization or metadata allocation.
    pub fn parse_with_limits(
        path: &Path,
        bytes: Vec<u8>,
        limits: PharReadLimits,
    ) -> Result<PharArchive, PharError> {
        let limits = limits.effective();
        if bytes.len() > limits.max_archive_bytes {
            return Err(format("Phar exceeds the configured archive byte limit"));
        }
        let (bytes, outer_flags) = containers::unwrap_with_limits(bytes, limits)?;
        if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
            let mut archive = containers::zip_with_limits(path, bytes, limits)?;
            archive.flags |= outer_flags;
            return Ok(archive);
        }
        if containers::is_tar(&bytes) {
            let mut archive = containers::tar_with_limits(path, bytes, limits)?;
            archive.flags |= outer_flags;
            return Ok(archive);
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
        if at > limits.max_metadata_bytes {
            return Err(format(
                "Phar loader stub exceeds the configured metadata limit",
            ));
        }
        let mut total = 0u64;
        containers::materialized(at as u64, &mut total, limits)?;
        let stub = containers::text_with_limit(&bytes[..at], limits.max_metadata_bytes)?;
        let mut cursor = Cursor { bytes: &bytes, at };
        let manifest_length = cursor.u32()? as usize;
        let data_start = at
            .checked_add(4)
            .and_then(|at| at.checked_add(manifest_length))
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| format("Phar manifest exceeds the file"))?;
        cursor.bytes = &bytes[..data_start];
        let count = cursor.u32()?;
        let api = cursor.u16_be()?;
        let flags = cursor.u32()?;
        if count as usize > limits.max_entries || count as usize > manifest_length / 24 + 1 {
            return Err(format("Implausible Phar entry count"));
        }
        let alias_bytes = cursor.raw_string(limits.max_metadata_bytes)?;
        containers::materialized(alias_bytes.len() as u64, &mut total, limits)?;
        let alias = containers::text_with_limit(alias_bytes, limits.max_metadata_bytes)?;
        let metadata_raw = cursor.raw_string(limits.max_metadata_bytes)?;
        containers::materialized(metadata_raw.len() as u64, &mut total, limits)?;
        let metadata_bytes = metadata_raw.to_vec();
        let metadata = containers::text_with_limit(&metadata_bytes, limits.max_metadata_bytes)?;
        let mut entries = Vec::with_capacity(count as usize);
        let mut offset = data_start as u64;
        let mut names = std::collections::HashSet::new();
        for _ in 0..count {
            let name_length = cursor.u32()? as usize;
            let name = std::str::from_utf8(cursor.take(name_length)?)
                .map_err(|_| format("Phar entry name is not UTF-8"))?;
            let name = containers::name(name)?;
            if !names.insert(name.clone()) {
                return Err(format("Duplicate Phar entry name"));
            }
            let size = cursor.u32()?;
            let timestamp = cursor.u32()?;
            let compressed_size = cursor.u32()?;
            let crc32 = cursor.u32()?;
            let entry_flags = cursor.u32()?;
            let metadata_length = cursor.u32()? as usize;
            if metadata_length > limits.max_metadata_bytes {
                return Err(format(
                    "Phar entry metadata exceeds the configured metadata limit",
                ));
            }
            containers::budget_with_limits(size as u64, &mut total, limits)?;
            containers::materialized(metadata_length as u64, &mut total, limits)?;
            let metadata_bytes = cursor.take(metadata_length)?.to_vec();
            if entry_flags & (ZLIB | BZIP2) == 0 && size != compressed_size {
                return Err(format("Stored Phar entry sizes differ"));
            }
            if name.ends_with('/') && size != 0 {
                return Err(format("Phar directory contains file data"));
            }
            if entry_flags & (ZLIB | BZIP2) == (ZLIB | BZIP2) {
                return Err(format("Conflicting Phar compression flags"));
            }
            entries.push(PharEntry {
                directory: name.ends_with('/'),
                metadata_bytes,
                name,
                size,
                compressed_size,
                timestamp,
                crc32,
                flags: entry_flags,
                offset,
            });
            offset = offset
                .checked_add(u64::from(compressed_size))
                .ok_or_else(|| format("Phar data offset overflow"))?;
        }
        if cursor.at != data_start {
            return Err(format("Phar manifest length mismatch"));
        }
        if offset > bytes.len() as u64 {
            return Err(format("Phar entries exceed the file"));
        }
        if let Some(end) = native_signed_end(&bytes, flags) {
            if offset > end as u64 {
                return Err(format("Phar entries overlap the signature"));
            }
        }
        let signature = signature(&bytes, flags);
        Ok(PharArchive {
            path: path.to_path_buf(),
            bytes: bytes.into(),
            stub,
            alias,
            metadata,
            metadata_bytes,
            limits,
            container_kind: PharContainerKind::Native,
            api: format!("{}.{}.{}", api >> 12, (api >> 8) & 0xF, (api >> 4) & 0xF),
            flags: flags | outer_flags,
            entries,
            signature,
        })
    }

    /// TAR/ZIP containers reserve `.phar/*` control records; native manifest
    /// members with these names remain ordinary entries.
    pub fn container_kind(&self) -> PharContainerKind {
        self.container_kind
    }
    pub fn is_container_phar(&self) -> bool {
        self.container_kind != PharContainerKind::Native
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
    /// Exact inert archive metadata, including non-UTF-8 bytes.
    pub fn raw_metadata(&self) -> &[u8] {
        &self.metadata_bytes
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
        if !self.entries.iter().any(|e| e == entry) {
            return Err(format("Phar entry does not belong to this archive"));
        }
        let start =
            usize::try_from(entry.offset).map_err(|_| format("Phar entry offset overflow"))?;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| format("Phar entry size overflow"))?;
        let raw = self
            .bytes
            .get(start..end)
            .ok_or_else(|| format("Phar entry data exceeds the file"))?;
        let data =
            containers::decode_with_limits(raw, entry.size as usize, entry.flags, self.limits)?;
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
                None => (rest, entry.directory),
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

fn native_signed_end(bytes: &[u8], flags: u32) -> Option<usize> {
    if flags & 0x10000 == 0 || bytes.len() < 8 || &bytes[bytes.len() - 4..] != b"GBMB" {
        return None;
    }
    let kind = u32::from_le_bytes(bytes[bytes.len() - 8..bytes.len() - 4].try_into().ok()?);
    let len = match kind {
        1 => 16,
        2 => 20,
        3 => 32,
        4 => 64,
        0x10..=0x12 => {
            let at = bytes.len().checked_sub(12)?;
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().ok()?) as usize;
            return at.checked_sub(len);
        }
        _ => return None,
    };
    bytes.len().checked_sub(8 + len)
}

fn signature(bytes: &[u8], flags: u32) -> PharSignature {
    const HAS_SIGNATURE: u32 = 0x0001_0000;
    if flags & HAS_SIGNATURE == 0 {
        return PharSignature::None;
    }
    if bytes.len() < 8 || &bytes[bytes.len() - 4..] != b"GBMB" {
        return PharSignature::Invalid("missing");
    }

    let kind = u32::from_le_bytes(bytes[bytes.len() - 8..bytes.len() - 4].try_into().unwrap());
    let (name, length) = match kind {
        0x0001 => ("MD5", 16),
        0x0002 => ("SHA-1", 20),
        0x0003 => ("SHA-256", 32),
        0x0004 => ("SHA-512", 64),
        0x0010 => return PharSignature::Unchecked("OpenSSL"),
        0x0011 => return PharSignature::Unchecked("OpenSSL-SHA256"),
        0x0012 => return PharSignature::Unchecked("OpenSSL-SHA512"),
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
    /// Minimal stored ZIP Phar fixture, with an inert stub; no tool execution.
    #[doc(hidden)]
    pub fn build_zip_phar(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut local = Vec::new();
        let mut central = Vec::new();
        let stub = "<?php __HALT_COMPILER();";
        let all = std::iter::once((".phar/stub.php", stub)).chain(entries.iter().copied());
        for (name, text) in all {
            let mut crc = flate2::Crc::new();
            crc.update(text.as_bytes());
            let offset = local.len() as u32;
            local.extend(b"PK\x03\x04");
            for n in [20u16, 0, 0, 0, 0] {
                local.extend(n.to_le_bytes());
            }
            for n in [crc.sum(), text.len() as u32, text.len() as u32] {
                local.extend(n.to_le_bytes());
            }
            local.extend((name.len() as u16).to_le_bytes());
            local.extend(0u16.to_le_bytes());
            local.extend(name.as_bytes());
            local.extend(text.as_bytes());
            central.extend(b"PK\x01\x02");
            for n in [20u16, 20, 0, 0, 0, 0] {
                central.extend(n.to_le_bytes());
            }
            for n in [crc.sum(), text.len() as u32, text.len() as u32] {
                central.extend(n.to_le_bytes());
            }
            central.extend((name.len() as u16).to_le_bytes());
            for n in [0u16; 4] {
                central.extend(n.to_le_bytes());
            }
            central.extend(0u32.to_le_bytes());
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let start = local.len() as u32;
        let length = central.len() as u32;
        local.extend(central);
        local.extend(b"PK\x05\x06");
        for n in [
            0u16,
            0,
            (entries.len() + 1) as u16,
            (entries.len() + 1) as u16,
        ] {
            local.extend(n.to_le_bytes());
        }
        local.extend(length.to_le_bytes());
        local.extend(start.to_le_bytes());
        local.extend(0u16.to_le_bytes());
        local
    }

    /// Writes an actual uncompressed USTAR Phar with its reserved stub and a
    /// PHP-format SHA-256 signature. Fixture data only; no archive execution.
    #[doc(hidden)]
    pub fn build_tar_phar(entries: &[(&str, &str)]) -> Vec<u8> {
        fn append(out: &mut Vec<u8>, name: &str, data: &[u8]) {
            assert!(name.len() <= 100);
            let mut h = [0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[100..108].copy_from_slice(b"0000644\0");
            h[108..116].copy_from_slice(b"0000000\0");
            h[116..124].copy_from_slice(b"0000000\0");
            h[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
            h[136..148].copy_from_slice(b"00000000000\0");
            h[148..156].fill(b' ');
            h[156] = b'0';
            h[257..263].copy_from_slice(b"ustar\0");
            h[263..265].copy_from_slice(b"00");
            let checksum = h.iter().map(|b| u32::from(*b)).sum::<u32>();
            h[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
            out.extend(h);
            out.extend(data);
            out.resize(out.len().next_multiple_of(512), 0);
        }
        let mut out = Vec::new();
        append(&mut out, ".phar/stub.php", b"<?php __HALT_COMPILER();");
        for (name, text) in entries {
            append(&mut out, name, text.as_bytes())
        }
        let mut signature = 3u32.to_le_bytes().to_vec();
        signature.extend(32u32.to_le_bytes());
        signature.extend(sha2::Sha256::digest(&out));
        append(&mut out, ".phar/signature.bin", &signature);
        out.extend([0u8; 1024]);
        out
    }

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
