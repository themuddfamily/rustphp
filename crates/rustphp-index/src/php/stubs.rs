//! The bundled rustphp rustphp-stubs (Apache-2.0; provenance in
//! `rustphp-stubs/THIRD_PARTY_REVISION`): declarations of PHP's core and
//! extension functions, classes and constants, one directory per extension.
//!
//! The stubs ship as one gzip-compressed tar (about 1.5 MB for 10 MB of
//! sources). [`materialize`] unpacks them once into a versioned cache
//! directory so they can be indexed, opened read-only and navigated to like
//! any other file; [`stub_roots`] gives one index root per extension, whose
//! [`PhpOrigin::Stub`] lets lookups honour Settings › PHP › PHP Runtime.

use super::index::{PhpOrigin, PhpRoot};
use std::io::Read;
use std::path::{Path, PathBuf};

/// rustphp-stubs commit the bundle was made from.
pub const STUBS_COMMIT: &str = "d6bffbcc3afad4eb789240915e3690eefcc3e279";

static BUNDLE: &[u8] = include_bytes!("../../rustphp-stubs/rustphp-stubs.tar.gz");

/// Stub directories that are part of every PHP (always enabled).
pub const ALWAYS_ENABLED: &[&str] = &["Core", "standard", "superglobals", "meta"];

/// `(relative path, contents)` of every bundled stub file.
pub fn files() -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(BUNDLE).read_to_end(&mut tar)?;
    untar(&tar)
}

/// Minimal ustar reader (the bundle is written with `tar --format=ustar`).
fn untar(tar: &[u8]) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let bad =
        |message: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, message.to_owned());
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 512 <= tar.len() {
        let header = &tar[at..at + 512];
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let field = |range: std::ops::Range<usize>| {
            let raw = &header[range];
            let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
            String::from_utf8_lossy(&raw[..end]).into_owned()
        };
        let name = field(0..100);
        let prefix = field(345..500);
        let size =
            usize::from_str_radix(field(124..136).trim(), 8).map_err(|_| bad("Bad tar size"))?;
        let kind = header[156];
        at += 512;
        let data = tar.get(at..at + size).ok_or_else(|| bad("Truncated tar"))?;
        if kind == b'0' || kind == 0 {
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            out.push((path, data.to_vec()));
        }
        at += size.div_ceil(512) * 512;
    }
    Ok(out)
}

/// The extension (top-level directory) of a stub path.
pub fn extension_of(relative: &str) -> &str {
    relative.split('/').next().unwrap_or(relative)
}

/// Extensions with bundled stubs, sorted case-insensitively.
pub fn extensions() -> Vec<String> {
    let mut out: Vec<String> = files()
        .unwrap_or_default()
        .iter()
        .map(|(path, _)| extension_of(path).to_owned())
        .collect();
    out.sort_by_key(|name| name.to_ascii_lowercase());
    out.dedup();
    out
}

/// Unpacks the stubs into `<cache>/rustphp-stubs-<commit>` (once; a marker
/// file records completion) and returns that directory.
pub fn materialize(cache: &Path) -> std::io::Result<PathBuf> {
    let dir = cache.join(format!("rustphp-stubs-{}", &STUBS_COMMIT[..12]));
    let marker = dir.join(".complete");
    if marker.is_file() {
        return Ok(dir);
    }
    let staging = cache.join(format!(
        ".rustphp-stubs-{}-{}",
        &STUBS_COMMIT[..12],
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    for (relative, data) in files()? {
        // Paths come from the bundle built in this repository; still never
        // write outside the target.
        if relative
            .split('/')
            .any(|part| part == ".." || part.is_empty())
        {
            continue;
        }
        let path = staging.join(&relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, data)?;
    }
    std::fs::write(staging.join(".complete"), STUBS_COMMIT)?;
    match std::fs::rename(&staging, &dir) {
        Ok(()) => Ok(dir),
        // Another process finished first.
        Err(_) if marker.is_file() => {
            let _ = std::fs::remove_dir_all(&staging);
            Ok(dir)
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

/// One root per extension directory of a materialized stub tree (or of a
/// custom stub directory: its subdirectories are extensions too).
pub fn stub_roots(dir: &Path) -> Vec<PhpRoot> {
    let mut out: Vec<PhpRoot> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| PhpRoot {
            path: entry.path(),
            origin: PhpOrigin::Stub(entry.file_name().to_string_lossy().into_owned()),
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::super::extract::TokenScanner;
    use super::super::index::{PhpIndex, PhpIndexFilter, PhpIndexInput};
    use super::*;

    #[test]
    fn bundle_unpacks_and_indexes_core_and_extension_declarations() {
        let files = files().unwrap();
        assert!(files.len() > 500, "{} stub files", files.len());
        let names: Vec<String> = extensions();
        for extension in ["Core", "standard", "mbstring", "Zend OPcache", "redis"] {
            assert!(names.iter().any(|name| name == extension), "{extension}");
        }
        let cache = tempfile::tempdir().unwrap();
        let dir = materialize(cache.path()).unwrap();
        assert_eq!(materialize(cache.path()).unwrap(), dir, "unpacked once");
        assert!(dir.join("standard/standard_1.php").is_file());
        let (index, stats) = PhpIndex::build(
            &PhpIndexInput {
                roots: stub_roots(&dir),
                ..Default::default()
            },
            &TokenScanner,
            None,
        );
        assert!(stats.files > 500 && stats.symbols > 10_000, "{stats:?}");
        let core_only = PhpIndexFilter {
            extensions: Some(["standard".to_string()].into()),
            language_level: Some((8, 3)),
        };
        assert!(
            index.class("ArrayAccess", &core_only).is_some(),
            "Core is always enabled"
        );
        assert!(index.functions("strlen", &core_only).len() == 1);
        assert!(index.functions("str_contains", &core_only).len() == 1);
        assert!(
            index.functions("mb_strlen", &core_only).is_empty(),
            "mbstring disabled"
        );
        let with_mbstring = PhpIndexFilter {
            extensions: Some(["mbstring".to_string()].into()),
            language_level: Some((8, 3)),
        };
        assert_eq!(index.functions("mb_strlen", &with_mbstring).len(), 1);
        // Version-specific declarations: str_contains is PHP 8.0+.
        let php74 = PhpIndexFilter {
            extensions: None,
            language_level: Some((7, 4)),
        };
        assert!(index.functions("str_contains", &php74).is_empty());
        assert!(!index.members("ArrayAccess", &core_only).is_empty());
    }
}
