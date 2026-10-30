//! Frozen read-only Phar inventory. Only already bounded captured bytes enter
//! the native reader; stubs and metadata are never executed/deserialized.
use super::*;
use rustphp_index::php::phar::{
    is_phar_path, phar_url, PharArchive, PharContainerKind, PharReadLimits, PharSignature,
};

pub(super) fn virtual_path(path: &Path) -> bool {
    path.to_string_lossy().starts_with("phar://")
}
pub(super) fn candidate_path(path: &Path) -> bool {
    if is_phar_path(path) {
        return true;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    [".phar", ".zip", ".tar", ".gz", ".tgz", ".bz2", ".7z"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}
pub(super) fn candidate(path: &Path, bytes: &[u8]) -> bool {
    candidate_path(path)
        || bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"\x1f\x8b")
        || bytes.starts_with(b"BZh")
        || bytes.get(257..262) == Some(b"ustar")
        || bytes
            .windows(b"__HALT_COMPILER();".len())
            .any(|b| b == b"__HALT_COMPILER();")
}
/// Explicit PHP tags distinguish extensionless executable members from XML
/// processing instructions. Documentation remains external-reference data.
pub(super) fn has_php_tag(text: &str) -> bool {
    if text.contains("<?=") {
        return true;
    }
    let bytes = text.as_bytes();
    bytes.windows(5).enumerate().any(|(at, tag)| {
        tag.eq_ignore_ascii_case(b"<?php")
            && bytes
                .get(at + 5)
                .is_none_or(|next| next.is_ascii_whitespace())
    })
}
fn invalid(path: &Path, message: impl Into<String>) -> CaptureError {
    error(CaptureErrorKind::InvalidSource, Some(path.into()), message)
}
fn charge(reader: &mut Reader<'_>, path: &Path, count: usize) -> Result<(), CaptureError> {
    reader.bytes = reader.bytes.checked_add(count).ok_or_else(|| {
        error(
            CaptureErrorKind::Budget,
            Some(path.into()),
            "Expanded archive byte overflow",
        )
    })?;
    if reader.bytes > reader.limits.max_total_bytes {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(path.into()),
            "Expanded archive exceeds frozen source byte budget",
        ));
    }
    Ok(())
}
fn alias(
    aliases: &mut BTreeMap<String, PathBuf>,
    name: String,
    path: &Path,
) -> Result<(), CaptureError> {
    if aliases.get(&name).is_some_and(|prior| prior != path) {
        return Err(invalid(
            path,
            format!("Conflicting frozen Phar alias {name:?}"),
        ));
    }
    aliases.insert(name, path.into());
    if aliases.len() > 1024 {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(path.into()),
            "Frozen Phar aliases exceed 1024",
        ));
    }
    Ok(())
}
/// Returns one physical-path executable stub plus canonical virtual text
/// members. Directory/special metadata records never become duplicate PHP files.
pub(super) fn capture(
    reader: &mut Reader<'_>,
    path: &Path,
    bytes: Vec<u8>,
    aliases: &mut BTreeMap<String, PathBuf>,
    references: &mut BTreeSet<String>,
) -> Result<Vec<(PathBuf, Arc<str>)>, CaptureError> {
    check(reader.token)?;
    if path.to_str().is_none() {
        return Err(invalid(
            path,
            "Phar physical path is not lossless UTF-8 for frozen URI identity",
        ));
    }
    let remaining = reader.limits.max_total_bytes.saturating_sub(reader.bytes);
    let limits = PharReadLimits {
        max_archive_bytes: remaining,
        max_entry_bytes: reader.limits.max_file_bytes,
        max_total_bytes: remaining as u64,
        max_entries: reader.limits.max_files,
        max_metadata_bytes: reader.limits.max_file_bytes.min(remaining),
    };
    let archive = PharArchive::parse_with_limits(path, bytes, limits)
        .map_err(|e| invalid(path, format!("Phar inventory unavailable: {e}")))?;
    check(reader.token)?;
    // Source inventory never executes or authenticates an archive. An
    // unchecked legacy/OpenSSL signature does not hide fully decoded sources;
    // entry CRCs and exact frozen bytes still apply. Do not call it verified.
    if matches!(archive.signature(), PharSignature::Invalid(_)) {
        return Err(invalid(
            path,
            "Invalid Phar signature prevents complete archive inventory",
        ));
    }
    if archive.stub().contains('\u{fffd}')
        || archive.alias().contains('\u{fffd}')
        || archive.metadata().contains('\u{fffd}')
    {
        return Err(invalid(
            path,
            "Phar stub/alias/metadata is not proven lossless UTF-8",
        ));
    }
    if archive.stub().len() > reader.limits.max_file_bytes
        || archive.entries().len() > reader.limits.max_files
    {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(path.into()),
            "Phar stub/entry count exceeds snapshot budget",
        ));
    }
    let mut expanded = archive.stub().len();
    for entry in archive.entries() {
        check(reader.token)?;
        if entry.size as usize > reader.limits.max_file_bytes {
            return Err(error(
                CaptureErrorKind::Budget,
                Some(path.into()),
                "Phar entry exceeds per-file source budget",
            ));
        }
        expanded = expanded.checked_add(entry.size as usize).ok_or_else(|| {
            error(
                CaptureErrorKind::Budget,
                Some(path.into()),
                "Phar expanded size overflow",
            )
        })?;
    }
    if expanded > reader.limits.max_total_bytes.saturating_sub(reader.bytes) {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(path.into()),
            "Phar expanded inventory exceeds remaining source byte budget",
        ));
    }
    alias(aliases, path.to_string_lossy().into_owned(), path)?;
    let declared = archive.alias();
    if !declared.is_empty() {
        if declared.len() > 1024
            || !declared
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
            || matches!(declared, "." | "..")
        {
            return Err(invalid(
                path,
                "Phar declared alias is not a proven simple local archive alias",
            ));
        }
        alias(aliases, declared.into(), path)?;
    }
    let metadata = std::str::from_utf8(archive.raw_metadata()).map_err(|_| {
        invalid(
            path,
            "Binary Phar metadata cannot establish complete external-reference inventory",
        )
    })?;
    charge(reader, path, metadata.len())?;
    retain_names(
        vec![metadata.to_owned()],
        references,
        reader.limits.max_external_references,
    )?;
    charge(reader, path, archive.stub().len())?;
    let mut result = vec![(path.to_path_buf(), Arc::<str>::from(archive.stub()))];
    for entry in archive.entries() {
        check(reader.token)?;
        let metadata = std::str::from_utf8(entry.raw_metadata()).map_err(|_| {
            invalid(
                path,
                "Binary Phar entry metadata cannot establish complete external-reference inventory",
            )
        })?;
        charge(reader, path, metadata.len())?;
        retain_names(
            vec![metadata.to_owned()],
            references,
            reader.limits.max_external_references,
        )?;
        let data = archive.read(entry).map_err(|e| {
            invalid(
                path,
                format!("Phar entry {} cannot be inventoried: {e}", entry.name),
            )
        })?;
        charge(reader, path, data.len())?;
        if entry.name.ends_with('/') {
            continue;
        }
        // Native manifests with reserved control names are ambiguous source
        // ownership; refuse instead of silently hiding a possible PHP member.
        if entry.name.starts_with(".phar/") && !archive.is_container_phar() {
            return Err(invalid(
                path,
                "Native Phar reserved control members are not proven container metadata",
            ));
        }
        // TAR/ZIP control records do not execute as additional PHP sources.
        if entry.name == ".phar/stub.php" {
            if data.as_slice() != archive.stub().as_bytes() {
                return Err(invalid(
                    path,
                    "Phar container stub bytes differ from loader source",
                ));
            }
            continue;
        }
        if matches!(
            entry.name.as_str(),
            ".phar/alias.txt" | ".phar/signature.bin"
        ) || (archive.container_kind() == PharContainerKind::Tar
            && (entry.name == ".phar/.metadata.bin"
                || (entry.name.starts_with(".phar/.metadata/")
                    && entry.name.ends_with("/.metadata.bin"))))
        {
            continue;
        }
        let virtual_path = PathBuf::from(phar_url(path, &entry.name));
        if candidate(Path::new(&entry.name), &data) {
            return Err(invalid(
                path,
                "Nested archives are not part of the proven frozen Phar inventory",
            ));
        }
        let text = match String::from_utf8(data) {
            Ok(text) => text,
            Err(e) if asset(e.as_bytes()) => continue,
            Err(_) => {
                return Err(invalid(
                    path,
                    format!(
                        "Phar entry {} has unproven binary/UTF-8 external references",
                        entry.name
                    ),
                ))
            }
        };
        if ini::is_ini(Path::new(&entry.name)) && !ini::paths(&text, &virtual_path)?.is_empty() {
            return Err(error(CaptureErrorKind::Incomplete,Some(virtual_path),"Phar-embedded INI include directories are not part of the proven filesystem library inventory"));
        }
        result.push((virtual_path, Arc::from(text)));
    }
    Ok(result)
}
