//! PHP ext/phar tar.c and zip.c container rules; metadata is opaque bytes.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};
pub(super) fn name(raw: &str) -> Result<String, PharError> {
    let raw = raw.strip_prefix("./").unwrap_or(raw);
    if raw.is_empty()
        || raw.len() > 65535
        || raw.starts_with('/')
        || raw.contains(['\\', '\0', ':'])
        || raw
            .trim_end_matches('/')
            .split('/')
            .any(|s| s.is_empty() || matches!(s, "." | ".."))
    {
        return Err(format("Unsafe or unsupported Phar entry path"));
    }
    Ok(raw.into())
}
#[cfg(test)]
pub(super) fn budget(size: u64, total: &mut u64) -> Result<(), PharError> {
    budget_with_limits(size, total, PharReadLimits::default())
}
pub(super) fn budget_with_limits(
    size: u64,
    total: &mut u64,
    limits: PharReadLimits,
) -> Result<(), PharError> {
    if size > limits.max_entry_bytes as u64 {
        return Err(format(
            "Phar entry exceeds the configured decoded byte limit",
        ));
    }
    materialized(size, total, limits)
}
pub(super) fn materialized(
    size: u64,
    total: &mut u64,
    limits: PharReadLimits,
) -> Result<(), PharError> {
    *total = total
        .checked_add(size)
        .filter(|n| *n <= limits.max_total_bytes)
        .ok_or_else(|| format("Phar exceeds the configured total decoded-byte limit"))?;
    Ok(())
}
pub(super) fn bounded(reader: &mut impl Read, limit: usize) -> Result<Vec<u8>, PharError> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader.read(&mut chunk).map_err(PharError::Io)?;
        if n == 0 {
            return Ok(out);
        }
        if out.len().checked_add(n).is_none_or(|size| size > limit) {
            return Err(format("Phar decompression exceeds its decoded-byte limit"));
        }
        out.try_reserve_exact(n)
            .map_err(|_| format("Cannot allocate bounded Phar output"))?;
        out.extend_from_slice(&chunk[..n]);
    }
}
pub(super) fn unwrap_with_limits(
    bytes: Vec<u8>,
    limits: PharReadLimits,
) -> Result<(Vec<u8>, u32), PharError> {
    if bytes.starts_with(b"\x1f\x8b") {
        let mut decoder = flate2::bufread::GzDecoder::new(bytes.as_slice());
        let out = bounded(&mut decoder, limits.max_archive_bytes)?;
        if !decoder.into_inner().is_empty() {
            return Err(format("Trailing data after gzip Phar stream"));
        }
        Ok((out, ZLIB))
    } else if bytes.starts_with(b"BZh") {
        Ok((inflate(&bytes, limits.max_archive_bytes, true)?, BZIP2))
    } else {
        Ok((bytes, 0))
    }
}
#[cfg(test)]
pub(super) fn decode(raw: &[u8], size: usize, flags: u32) -> Result<Vec<u8>, PharError> {
    decode_with_limits(raw, size, flags, PharReadLimits::default())
}
pub(super) fn decode_with_limits(
    raw: &[u8],
    size: usize,
    flags: u32,
    limits: PharReadLimits,
) -> Result<Vec<u8>, PharError> {
    if size > limits.max_entry_bytes || size as u64 > limits.max_total_bytes {
        return Err(format(
            "Phar entry exceeds the configured decoded byte limit",
        ));
    }
    if flags & (ZLIB | BZIP2) == (ZLIB | BZIP2) {
        return Err(format("Conflicting Phar compression flags"));
    }
    let data = if flags & ZLIB != 0 {
        inflate(raw, size, false)?
    } else if flags & BZIP2 != 0 {
        inflate(raw, size, true)?
    } else {
        if raw.len() != size {
            return Err(format("Stored Phar entry size mismatch"));
        }
        raw.to_vec()
    };
    if data.len() != size {
        return Err(format("Phar entry decoded size mismatch"));
    }
    Ok(data)
}
enum Inflater {
    Deflate(flate2::Decompress),
    Bzip(bzip2::Decompress),
}
impl Inflater {
    fn totals(&self) -> (u64, u64) {
        match self {
            Self::Deflate(d) => (d.total_in(), d.total_out()),
            Self::Bzip(d) => (d.total_in(), d.total_out()),
        }
    }
    fn step(&mut self, input: &[u8], out: &mut [u8]) -> Result<bool, PharError> {
        match self {
            Self::Deflate(d) => d
                .decompress(input, out, flate2::FlushDecompress::Finish)
                .map(|s| s == flate2::Status::StreamEnd)
                .map_err(|e| format(e.to_string())),
            Self::Bzip(d) => d
                .decompress(input, out)
                .map(|s| s == bzip2::Status::StreamEnd)
                .map_err(|e| format(e.to_string())),
        }
    }
}
fn inflate(raw: &[u8], limit: usize, bzip: bool) -> Result<Vec<u8>, PharError> {
    let mut decoder = if bzip {
        Inflater::Bzip(bzip2::Decompress::new(false))
    } else {
        Inflater::Deflate(flate2::Decompress::new(false))
    };
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let (input, output) = decoder.totals();
        let done = decoder.step(&raw[input as usize..], &mut chunk)?;
        let (used, produced) = decoder.totals();
        let n = (produced - output) as usize;
        if out.len().checked_add(n).is_none_or(|n| n > limit) {
            return Err(format("Phar decompression exceeds its decoded-byte limit"));
        }
        out.try_reserve_exact(n)
            .map_err(|_| format("Cannot allocate bounded Phar output"))?;
        out.extend_from_slice(&chunk[..n]);
        if done {
            if used != raw.len() as u64 {
                return Err(format("Trailing data in compressed Phar stream"));
            }
            return Ok(out);
        }
        if input == used && output == produced {
            return Err(format("Truncated compressed Phar stream"));
        }
    }
}
fn crc(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}
pub(super) fn text_with_limit(bytes: &[u8], limit: usize) -> Result<String, PharError> {
    // Lossy UTF-8 can expand invalid bytes threefold: preflight the actual
    // display allocation while preserving the original metadata separately.
    let mut size = 0usize;
    for chunk in bytes.utf8_chunks() {
        size = size
            .checked_add(chunk.valid().len())
            .and_then(|n| n.checked_add(if chunk.invalid().is_empty() { 0 } else { 3 }))
            .filter(|n| *n <= limit)
            .ok_or_else(|| format("Phar text exceeds the configured metadata byte limit"))?;
    }
    Ok(String::from_utf8_lossy(bytes).into_owned())
}
fn signature_record(record: &[u8], parts: &[&[u8]]) -> Result<PharSignature, PharError> {
    if record.len() <= 8 {
        return Err(format("Truncated container Phar signature"));
    }
    let kind = u32::from_le_bytes(record[..4].try_into().unwrap());
    let len = u32::from_le_bytes(record[4..8].try_into().unwrap()) as usize;
    if len != record.len() - 8 {
        return Err(format("Container Phar signature length mismatch"));
    }
    let (algorithm, expected) = match kind {
        1 => ("MD5", 16),
        2 => ("SHA-1", 20),
        3 => ("SHA-256", 32),
        4 => ("SHA-512", 64),
        0x10..=0x12 => return Ok(PharSignature::Unchecked("OpenSSL")),
        _ => return Ok(PharSignature::Unchecked("unknown")),
    };
    if len != expected {
        return Ok(PharSignature::Invalid(algorithm));
    }
    let valid = match kind {
        3 => {
            let mut h = sha2::Sha256::new();
            for p in parts {
                h.update(p)
            }
            h.finalize().as_slice() == &record[8..]
        }
        4 => {
            let mut h = sha2::Sha512::new();
            for p in parts {
                h.update(p)
            }
            h.finalize().as_slice() == &record[8..]
        }
        _ => return Ok(PharSignature::Unchecked(algorithm)),
    };
    Ok(if valid {
        PharSignature::Verified(algorithm)
    } else {
        PharSignature::Invalid(algorithm)
    })
}
fn archive(
    path: &Path,
    bytes: Vec<u8>,
    entries: Vec<PharEntry>,
    metadata: Option<Vec<u8>>,
    limits: PharReadLimits,
    signature: PharSignature,
    kind: &str,
) -> Result<PharArchive, PharError> {
    let mut archive = PharArchive {
        path: path.into(),
        bytes: bytes.into(),
        stub: String::new(),
        alias: String::new(),
        metadata: match &metadata {
            Some(b) => text_with_limit(b, limits.max_metadata_bytes)?,
            None => String::new(),
        },
        metadata_bytes: metadata.unwrap_or_default(),
        limits,
        container_kind: if kind == "TAR" {
            PharContainerKind::Tar
        } else {
            PharContainerKind::Zip
        },
        api: format!("not applicable ({kind})"),
        flags: if signature == PharSignature::None {
            0
        } else {
            0x10000
        },
        entries,
        signature,
    };
    for (name, which) in [
        (".phar/stub.php", 0),
        (".phar/alias.txt", 1),
        (".phar/.metadata.bin", 2),
    ] {
        if which == 2 && kind != "TAR" {
            continue;
        }
        if let Some(entry) = archive.entry(name) {
            if entry.size as usize > limits.max_metadata_bytes {
                return Err(format(
                    "Phar special entry exceeds the 1 MiB metadata limit",
                ));
            }
            let raw = archive.read(entry)?;
            let value = text_with_limit(&raw, limits.max_metadata_bytes)?;
            match which {
                0 => archive.stub = value,
                1 => archive.alias = value,
                _ if kind == "TAR" => {
                    archive.metadata = value;
                    archive.metadata_bytes = raw;
                }
                _ => {}
            }
        }
    }
    if kind == "TAR" {
        // PHP ext/phar/tar.c phar_tar_process_metadata:
        // .phar/.metadata/<entry>/.metadata.bin is inert entry metadata.
        // https://github.com/php/php-src/blob/PHP-8.4/ext/phar/tar.c
        for i in 0..archive.entries.len() {
            let Some(target) = archive.entries[i]
                .name
                .strip_prefix(".phar/.metadata/")
                .and_then(|n| n.strip_suffix("/.metadata.bin"))
                .map(str::to_owned)
            else {
                continue;
            };
            if archive.entries[i].size as usize > limits.max_metadata_bytes {
                return Err(format("TAR entry metadata exceeds caller limit"));
            }
            if let Some(index) = archive.entries.iter().position(|e| e.name == target) {
                let raw = archive.read(&archive.entries[i])?;
                archive.entries[index].metadata_bytes = raw;
            }
        }
    }
    if archive.stub.is_empty() {
        return Err(format("Not an executable Phar: missing .phar/stub.php"));
    }
    // Do not parse/execute the stub. It is displayed as untrusted source only.
    Ok(archive)
}
pub(super) fn is_tar(bytes: &[u8]) -> bool {
    let Some(header) = bytes.get(..512) else {
        return false;
    };
    if header.get(257..262) == Some(b"ustar") {
        return true;
    }
    // Old tar has no magic. Require a plausible physical header and its
    // checksum, rather than a filename substring also present in native stubs.
    let Ok(expected) = number(&header[148..156]) else {
        return false;
    };
    let checksum = header
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if (148..156).contains(&index) {
                32
            } else {
                u64::from(*byte)
            }
        })
        .sum::<u64>();
    expected == checksum
        && field(&header[..100]).is_ok_and(|name| !name.is_empty())
        && [100..108, 108..116, 116..124, 124..136, 136..148]
            .into_iter()
            .all(|range| number(&header[range]).is_ok())
        && matches!(header[156], 0 | b'0'..=b'7' | b'L' | b'K' | b'x' | b'g')
}
fn number(raw: &[u8]) -> Result<u64, PharError> {
    if raw.first().is_some_and(|b| b & 0x80 != 0) {
        if raw[0] & 0x40 != 0 {
            return Err(format("Negative tar number is unsupported"));
        }
        let mut value = u64::from(raw[0] & 0x7f);
        for b in &raw[1..] {
            value = value
                .checked_mul(256)
                .and_then(|v| v.checked_add(u64::from(*b)))
                .ok_or_else(|| format("Tar numeric field overflow"))?
        }
        return Ok(value);
    }
    let raw = raw
        .iter()
        .copied()
        .take_while(|b| *b != 0)
        .collect::<Vec<_>>();
    let value = std::str::from_utf8(&raw)
        .map_err(|_| format("Invalid tar numeric field"))?
        .trim();
    if value.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(value, 8).map_err(|_| format("Invalid tar octal field"))
}
fn field(raw: &[u8]) -> Result<String, PharError> {
    std::str::from_utf8(raw.split(|b| *b == 0).next().unwrap_or_default())
        .map(str::to_owned)
        .map_err(|_| format("Tar filename is not UTF-8"))
}
pub(super) fn tar_with_limits(
    path: &Path,
    bytes: Vec<u8>,
    limits: PharReadLimits,
) -> Result<PharArchive, PharError> {
    let mut at = 0usize;
    let mut entries = Vec::new();
    let mut names = HashSet::new();
    let mut links = HashMap::new();
    let mut long_name = None;
    let mut total = 0;
    let mut signature = PharSignature::None;
    let mut ended = false;
    let mut records = 0;
    while at.checked_add(512).is_some_and(|end| end <= bytes.len()) {
        let header_at = at;
        let h = &bytes[at..at + 512];
        at += 512;
        if h.iter().all(|b| *b == 0) {
            if long_name.is_some() {
                return Err(format("Dangling GNU tar long filename"));
            }
            if bytes.len() - header_at < 1024 || bytes[header_at..].iter().any(|b| *b != 0) {
                return Err(format("Truncated tar terminator or entries after tar end"));
            }
            ended = true;
            break;
        }
        records += 1;
        if records > limits.max_entries {
            return Err(format("Tar Phar exceeds the entry-count limit"));
        }
        let expected = number(&h[148..156])?;
        let sum = h
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    32
                } else {
                    u64::from(*b)
                }
            })
            .sum::<u64>();
        if sum != expected {
            return Err(format("Tar header checksum mismatch"));
        }
        let size = number(&h[124..136])?;
        budget_with_limits(size, &mut total, limits)?;
        let size = usize::try_from(size).map_err(|_| format("Tar size overflow"))?;
        let end = at
            .checked_add(size)
            .filter(|e| *e <= bytes.len())
            .ok_or_else(|| format("Truncated tar entry"))?;
        let next = at
            .checked_add(
                size.checked_add(511)
                    .ok_or_else(|| format("Tar size overflow"))?
                    & !511,
            )
            .filter(|e| *e <= bytes.len())
            .ok_or_else(|| format("Truncated tar padding"))?;
        let raw = &bytes[at..end];
        let ty = h[156];
        let old_name = field(&h[..100])?;
        if matches!(ty, b'x' | b'g') {
            at = next;
            continue;
        } // PHP ignores PAX metadata, not a second path authority.
        if ty == b'L' {
            if long_name.is_some() || size == 0 || size > 65536 {
                return Err(format("Invalid GNU tar long filename"));
            }
            long_name = Some(field(raw)?);
            at = next;
            continue;
        }
        if ty == b'K' {
            return Err(format("GNU tar long link targets are unsupported"));
        }
        let prefix = if h.get(257..262) == Some(b"ustar") {
            field(&h[345..500])?
        } else {
            String::new()
        };
        let full = long_name.take().unwrap_or_else(|| {
            if prefix.is_empty() {
                old_name
            } else {
                format!("{prefix}/{old_name}")
            }
        });
        let mut name = name(&full)?;
        if !names.insert(name.trim_end_matches('/').to_string()) {
            return Err(format("Duplicate tar Phar entry path"));
        }
        if name == ".phar/signature.bin" {
            if size > 511 {
                return Err(format("Tar Phar signature exceeds PHP's 511-byte limit"));
            }
            signature = signature_record(raw, &[&bytes[..header_at]])?;
            if bytes.len() - next < 1024 || bytes[next..].iter().any(|b| *b != 0) {
                return Err(format("Entries or truncation after tar Phar signature"));
            }
            ended = true;
            break;
        }
        let directory = ty == b'5';
        if directory {
            if size != 0 {
                return Err(format("Tar directory contains file data"));
            }
            if !name.ends_with('/') {
                name.push('/')
            }
        }
        if !matches!(ty, 0 | b'0' | b'1' | b'2' | b'5') {
            return Err(format("Unsupported tar Phar special entry type"));
        }
        if matches!(ty, b'1' | b'2') {
            if size != 0 {
                return Err(format("Tar link contains file data"));
            }
            let target = field(&h[157..257])?;
            let target = link_target(&name, &target, ty == b'2')?;
            links.insert(name.clone(), target);
        }
        entries.push(PharEntry {
            name,
            size: size as u32,
            compressed_size: size as u32,
            timestamp: u32::try_from(number(&h[136..148])?)
                .map_err(|_| format("Tar timestamp exceeds Phar API range"))?,
            crc32: crc(raw),
            flags: (number(&h[100..108])? as u32) & 0o777,
            offset: at as u64,
            directory,
            metadata_bytes: Vec::new(),
        });
        at = next;
    }
    if !ended {
        return Err(format("Truncated tar Phar archive"));
    }
    for i in 0..entries.len() {
        if let Some(target) = links.get(&entries[i].name) {
            let mut target = target.clone();
            let mut seen = HashSet::new();
            while let Some(next) = links.get(&target) {
                if seen.len() >= 32 || !seen.insert(target.clone()) {
                    return Err(format("Cyclic or excessive tar links"));
                }
                target = next.clone();
            }
            let source = entries
                .iter()
                .find(|e| e.name.trim_end_matches('/') == target)
                .cloned()
                .ok_or_else(|| format("Tar link target is absent"))?;
            if source.directory {
                return Err(format("Tar directory links are unsupported"));
            }
            budget_with_limits(u64::from(source.size), &mut total, limits)?;
            entries[i].size = source.size;
            entries[i].compressed_size = source.compressed_size;
            entries[i].crc32 = source.crc32;
            entries[i].offset = source.offset;
        }
    }
    archive(path, bytes, entries, None, limits, signature, "TAR")
}
fn link_target(name: &str, target: &str, relative: bool) -> Result<String, PharError> {
    if target.starts_with('/') || target.contains(['\\', '\0', ':']) {
        return Err(format("Unsafe tar link target"));
    }
    let mut parts: Vec<&str> = if relative {
        name.rsplit_once('/')
            .map(|(p, _)| p.split('/').collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    for p in target.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(format("Tar link escapes archive root"));
                }
            }
            _ => parts.push(p),
        }
    }
    if parts.is_empty() {
        return Err(format("Tar link resolves to archive root"));
    }
    Ok(parts.join("/"))
}
fn u16le(bytes: &[u8], at: usize) -> Result<u16, PharError> {
    Ok(u16::from_le_bytes(
        bytes
            .get(at..at + 2)
            .ok_or_else(|| format("Truncated ZIP header"))?
            .try_into()
            .unwrap(),
    ))
}
fn u32le(bytes: &[u8], at: usize) -> Result<u32, PharError> {
    Ok(u32::from_le_bytes(
        bytes
            .get(at..at + 4)
            .ok_or_else(|| format("Truncated ZIP header"))?
            .try_into()
            .unwrap(),
    ))
}
fn extra(bytes: &[u8]) -> Result<Option<u32>, PharError> {
    let mut at = 0;
    let mut permissions = None;
    while at < bytes.len() {
        let kind = u16le(bytes, at)?;
        let size = u16le(bytes, at + 2)? as usize;
        at += 4;
        let value = bytes
            .get(at..at + size)
            .ok_or_else(|| format("Truncated ZIP extra field"))?;
        if kind == 1 {
            return Err(format("ZIP64 Phar archives are unsupported"));
        }
        // ASi Unix extra record: CRC32, mode, sizdev, uid, gid, link target.
        // Info-ZIP computes the CRC over the whole record after the CRC; the
        // PHP engine (ext/phar/zip.c) computes it over the 16-bit mode only.
        if kind == 0x756e {
            if value.len() < 14
                || (crc(&value[4..]) != u32le(value, 0)? && crc(&value[4..6]) != u32le(value, 0)?)
            {
                return Err(format("Invalid ZIP Unix extra field"));
            }
            permissions = Some(u32::from(u16le(value, 4)?) & 0o777);
        }
        at += size;
    }
    Ok(permissions)
}
pub(super) fn zip_with_limits(
    path: &Path,
    bytes: Vec<u8>,
    limits: PharReadLimits,
) -> Result<PharArchive, PharError> {
    let min = bytes.len().saturating_sub(65535 + 22);
    let eocd = (min..bytes.len().saturating_sub(21))
        .rev()
        .find(|&i| {
            bytes.get(i..i + 4) == Some(b"PK\x05\x06")
                && u16le(&bytes, i + 20)
                    .ok()
                    .is_some_and(|n| i + 22 + n as usize == bytes.len())
        })
        .ok_or_else(|| format("Missing or truncated ZIP end directory"))?;
    if u16le(&bytes, eocd + 4)? != 0
        || u16le(&bytes, eocd + 6)? != 0
        || u16le(&bytes, eocd + 8)? != u16le(&bytes, eocd + 10)?
    {
        return Err(format("Multi-disk ZIP Phar archives are unsupported"));
    }
    let count = u16le(&bytes, eocd + 10)? as usize;
    let central_size = u32le(&bytes, eocd + 12)? as usize;
    let central = u32le(&bytes, eocd + 16)? as usize;
    if count == 65535 || central_size == u32::MAX as usize || central == u32::MAX as usize {
        return Err(format("ZIP64 Phar archives are unsupported"));
    }
    if count > limits.max_entries || central.checked_add(central_size) != Some(eocd) {
        return Err(format("Invalid ZIP central-directory bounds"));
    }
    let comment = &bytes[eocd + 22..];
    if comment.len() > limits.max_metadata_bytes {
        return Err(format("ZIP archive metadata exceeds caller limit"));
    }
    let mut at = central;
    let mut entries = Vec::new();
    let mut names = HashSet::new();
    let mut spans = Vec::new();
    let mut total = 0;
    materialized(comment.len() as u64, &mut total, limits)?;
    let mut signature = PharSignature::None;
    for i in 0..count {
        let central_header = at;
        let header = bytes
            .get(at..at + 46)
            .filter(|h| &h[..4] == b"PK\x01\x02")
            .ok_or_else(|| format("Truncated ZIP central record"))?;
        let flags = u16le(header, 8)?;
        let method = u16le(header, 10)?;
        let checksum = u32le(header, 16)?;
        let compressed = u32le(header, 20)?;
        let size = u32le(header, 24)?;
        budget_with_limits(size as u64, &mut total, limits)?;
        if method == 0 && compressed != size {
            return Err(format("Stored ZIP entry sizes differ"));
        }
        if flags & 0x2061 != 0 {
            return Err(format(
                "Encrypted or patched ZIP Phar entries are unsupported",
            ));
        }
        if !matches!(method, 0 | 8 | 12) {
            return Err(format("Unsupported ZIP Phar compression method"));
        }
        if u16le(header, 34)? != 0 {
            return Err(format("Multi-disk ZIP entry is unsupported"));
        }
        let name_len = u16le(header, 28)? as usize;
        let extra_len = u16le(header, 30)? as usize;
        let comment_len = u16le(header, 32)? as usize;
        materialized(comment_len as u64, &mut total, limits)?;
        if comment_len > limits.max_metadata_bytes {
            return Err(format("ZIP entry metadata exceeds caller limit"));
        }
        let name_at = at + 46;
        at = name_at
            .checked_add(name_len + extra_len + comment_len)
            .filter(|v| *v <= eocd)
            .ok_or_else(|| format("Truncated ZIP central name/extra/comment"))?;
        let raw_name = &bytes[name_at..name_at + name_len];
        let name = name(
            std::str::from_utf8(raw_name).map_err(|_| format("ZIP Phar filename is not UTF-8"))?,
        )?;
        if !names.insert(name.trim_end_matches('/').to_owned()) {
            return Err(format("Duplicate ZIP Phar entry path"));
        }
        let unix = extra(&bytes[name_at + name_len..name_at + name_len + extra_len])?;
        let local = u32le(header, 42)? as usize;
        let local_header_end = local
            .checked_add(30)
            .ok_or_else(|| format("ZIP local header offset overflow"))?;
        let lh = bytes
            .get(local..local_header_end)
            .filter(|h| &h[..4] == b"PK\x03\x04")
            .ok_or_else(|| format("Missing ZIP local entry header"))?;
        if u16le(lh, 6)? != flags || u16le(lh, 8)? != method || u16le(lh, 26)? as usize != name_len
        {
            return Err(format("ZIP local/central header mismatch"));
        }
        let local_extra = u16le(lh, 28)? as usize;
        let local_name_end = local_header_end
            .checked_add(name_len)
            .ok_or_else(|| format("ZIP local name length overflow"))?;
        let start = local_name_end
            .checked_add(local_extra)
            .filter(|s| *s <= central)
            .ok_or_else(|| format("ZIP local header exceeds central directory"))?;
        if bytes.get(local_header_end..local_name_end) != Some(raw_name) {
            return Err(format("ZIP local/central filename mismatch"));
        }
        extra(&bytes[local_name_end..start])?;
        let end = start
            .checked_add(compressed as usize)
            .filter(|e| *e <= central)
            .ok_or_else(|| format("Truncated ZIP entry data"))?;
        let mut span_end = end;
        if flags & 8 != 0 {
            let descriptor = if bytes.get(end..end + 4) == Some(b"PK\x07\x08") {
                end + 4
            } else {
                end
            };
            span_end = descriptor
                .checked_add(12)
                .filter(|e| *e <= central)
                .ok_or_else(|| format("Truncated ZIP data descriptor"))?;
            if u32le(&bytes, descriptor)? != checksum
                || u32le(&bytes, descriptor + 4)? != compressed
                || u32le(&bytes, descriptor + 8)? != size
            {
                return Err(format("ZIP data descriptor mismatch"));
            }
            for (offset, expected) in [(14, checksum), (18, compressed), (22, size)] {
                let actual = u32le(lh, offset)?;
                if actual != 0 && actual != expected {
                    return Err(format("ZIP streamed local header mismatch"));
                }
            }
        } else if u32le(lh, 14)? != checksum
            || u32le(lh, 18)? != compressed
            || u32le(lh, 22)? != size
        {
            return Err(format("ZIP local/central size or CRC mismatch"));
        }
        spans.push((local, span_end));
        let entry_flags = unix.unwrap_or((u32le(header, 38)? >> 16) & 0o777)
            | match method {
                8 => ZLIB,
                12 => BZIP2,
                _ => 0,
            };
        if name == ".phar/signature.bin" {
            if i + 1 != count || size > 65536 || method != 0 || flags & 8 != 0 {
                return Err(format("Invalid ZIP Phar signature entry"));
            }
            let raw = &bytes[start..end];
            if crc(raw) != checksum {
                return Err(format("ZIP signature CRC32 mismatch"));
            }
            signature = signature_record(
                raw,
                &[&bytes[..local], &bytes[central..central_header], comment],
            )?;
            if spans.iter().take(spans.len() - 1).any(|(_, e)| *e > local) {
                return Err(format("ZIP entries exist after Phar signature"));
            }
            continue;
        }
        let directory = name.ends_with('/');
        if directory && size != 0 {
            return Err(format("ZIP directory contains data"));
        }
        entries.push(PharEntry {
            name,
            size,
            compressed_size: compressed,
            timestamp: dos_time(u16le(header, 14)?, u16le(header, 12)?),
            crc32: checksum,
            flags: entry_flags,
            offset: start as u64,
            directory,
            // PHP ext/phar/zip.c treats each central comment as opaque
            // per-entry metadata; no serializer is invoked here.
            // https://github.com/php/php-src/blob/PHP-8.4/ext/phar/zip.c
            metadata_bytes: bytes[name_at + name_len + extra_len..at].to_vec(),
        });
    }
    if at != eocd {
        return Err(format("ZIP central-directory count/size mismatch"));
    }
    spans.sort_unstable();
    if spans.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err(format("Overlapping ZIP local entry records"));
    }
    let metadata = comment.to_vec();
    archive(
        path,
        bytes,
        entries,
        Some(metadata),
        limits,
        signature,
        "ZIP",
    )
}
fn dos_time(date: u16, time: u16) -> u32 {
    let y = i64::from((date >> 9) + 1980);
    let m = i64::from((date >> 5) & 15);
    let d = i64::from(date & 31);
    let hour = u32::from(time >> 11);
    let min = u32::from((time >> 5) & 63);
    let sec = u32::from(time & 31) * 2;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hour > 23 || min > 59 || sec > 59 {
        return 0;
    }
    // DOS time has no timezone; use its fields as UTC for deterministic display.
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yo = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let days = era * 146097 + yo * 365 + yo / 4 - yo / 100 + doy - 719468;
    u32::try_from(days * 86400 + i64::from(hour * 3600 + min * 60 + sec)).unwrap_or(0)
}

#[cfg(test)]
mod detection_tests {
    use super::*;

    #[test]
    fn large_native_phar_with_dot_phar_stub_is_not_tar() {
        let payload = "content\n".repeat(200);
        let bytes = super::super::tests_support::build_phar(&[("one.txt", &payload, false)]);
        assert!(bytes.len() > 512);
        assert!(bytes[..100].windows(5).any(|part| part == b".phar"));
        assert!(!is_tar(&bytes));
        assert!(PharArchive::parse(Path::new("native.phar"), bytes).is_ok());
    }

    #[test]
    fn old_tar_needs_a_valid_header_checksum_while_ustar_keeps_format_detection() {
        let mut bytes = super::super::tests_support::build_tar_phar(&[]);
        assert!(is_tar(&bytes));
        bytes[257..265].fill(0);
        bytes[148..156].fill(b' ');
        let checksum = bytes[..512]
            .iter()
            .map(|byte| u32::from(*byte))
            .sum::<u32>();
        bytes[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
        assert!(is_tar(&bytes));
        bytes[100] ^= 1;
        assert!(!is_tar(&bytes));
        bytes[257..262].copy_from_slice(b"ustar");
        assert!(is_tar(&bytes));
    }
}
