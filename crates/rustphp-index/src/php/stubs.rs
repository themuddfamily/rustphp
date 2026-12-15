//! The bundled PHP runtime stubs (provenance and licences in `php-stubs/REVISION`,
//! the upstream licence is the archive's `LICENSE` member, see [`license_text`]):
//! declarations of PHP's core and extension functions, classes and constants,
//! one directory per extension.
//!
//! The stubs ship as one gzip-compressed tar. [`materialize`] unpacks them once into a versioned cache
//! directory so they can be indexed, opened read-only and navigated to like
//! any other file; [`stub_roots`] gives one index root per extension, whose
//! [`PhpOrigin::Stub`] lets lookups honour Settings › PHP › PHP Runtime.

use super::index::{PhpOrigin, PhpRoot};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Upstream stubs commit the bundle was made from.
pub const STUBS_COMMIT: &str = "d6bffbcc3afad4eb789240915e3690eefcc3e279";

/// Content identity includes source changes and generator revisions.
pub const BUNDLE_ID: &str = include_str!("../../php-stubs/BUNDLE_ID");

static BUNDLE: &[u8] = include_bytes!("../../php-stubs/php-stubs.tar.gz");

/// Stub directories that are part of every PHP (always enabled).
pub const ALWAYS_ENABLED: &[&str] = &["Core", "standard", "superglobals", "meta"];

/// `(relative path, contents)` of every bundled stub file (`.php` only).
pub fn files() -> std::io::Result<Vec<(String, Vec<u8>)>> {
    Ok(members()?
        .into_iter()
        .filter(|(path, _)| path.ends_with(".php"))
        .collect())
}

fn members() -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(BUNDLE).read_to_end(&mut tar)?;
    untar(&tar)
}

/// The bundled source licences, shipped as the archive's `LICENSE` member. For
/// About › Third-party licences and generated notices.
pub fn license_text() -> std::io::Result<String> {
    let (_, data) = members()?
        .into_iter()
        .find(|(path, _)| path == "LICENSE")
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "stubs archive has no LICENSE")
        })?;
    String::from_utf8(data)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

/// The provenance of the bundled stubs (upstream commit, date, licence),
/// shipped as the archive's `THIRD_PARTY_REVISION` member.
pub fn provenance_text() -> std::io::Result<String> {
    let (_, data) = members()?
        .into_iter()
        .find(|(path, _)| path == "THIRD_PARTY_REVISION")
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "stubs archive has no provenance",
            )
        })?;
    String::from_utf8(data)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

/// RustPHP's attribute namespace for generated helpers and test fixtures.
/// This contract does not depend on attributes being declared in the bundle.
pub fn attribute_namespace() -> Option<&'static str> {
    Some(rustphp_core::php_names::STUB_ATTRIBUTE_NAMESPACE)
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

/// RustPHP's version-availability attribute name for helpers and fixtures.
pub fn availability_attribute() -> Option<&'static str> {
    Some(rustphp_core::php_names::STUB_AVAILABILITY_ATTRIBUTE)
}

/// Test sources name the stub attributes through placeholders: `@STUBNS@`
/// becomes [`attribute_namespace`] and `@AVAILABLE@` [`availability_attribute`].
#[doc(hidden)]
pub fn expand_stub_names(source: &str) -> String {
    source
        .replace(
            "@STUBNS@",
            attribute_namespace().expect("stub attribute namespace"),
        )
        .replace(
            "@AVAILABLE@",
            availability_attribute().expect("stub availability attribute"),
        )
}

/// Unpacks the stubs into `<cache>/php-runtime-stubs-<commit>` (once; a marker
/// file records completion) and returns that directory.
pub fn materialize(cache: &Path) -> std::io::Result<PathBuf> {
    let dir = cache.join(format!(
        "{}-{}",
        rustphp_core::php_names::BUNDLED_STUBS,
        BUNDLE_ID.trim()
    ));
    let marker = dir.join(".complete");
    if marker.is_file() {
        return Ok(dir);
    }
    // One staging tree per call: concurrent callers in the same process (an
    // abandoned build of the previous project, another window) must not
    // delete, rename or interleave each other's partial trees.
    static CALL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let staging = cache.join(format!(
        ".{}-{}-{}-{}",
        rustphp_core::php_names::BUNDLED_STUBS,
        BUNDLE_ID.trim(),
        std::process::id(),
        CALL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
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
    std::fs::write(staging.join(".complete"), BUNDLE_ID.trim())?;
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

    #[test]
    fn fixture_attribute_names_do_not_depend_on_vendor_archive_declarations() {
        use rustphp_core::php_names::*;
        let expanded = expand_stub_names(r"#[@STUBNS@\Pure] #[@AVAILABLE@(from: '8.0')]");
        assert!(expanded.contains(STUB_ATTRIBUTE_NAMESPACE));
        assert!(mentions_availability_attribute(&expanded));
        assert!(is_stub_attribute(
            &format!("{}\\Pure", attribute_namespace().unwrap()),
            "Pure"
        ));
    }

    #[test]
    fn license_ships_inside_the_archive_and_is_not_a_stub_extension() {
        let license = license_text().unwrap();
        assert!(license.contains("MIT") || license.contains("Permission is hereby granted"));
        assert!(license.contains("PHP License") || license.contains("PHP-3.01"));
        assert!(!extensions().iter().any(|name| name == "LICENSE"));
        assert!(provenance_text().unwrap().contains(STUBS_COMMIT));
        assert!(files()
            .unwrap()
            .iter()
            .all(|(path, _)| path.ends_with(".php")));
        assert!(!files().unwrap().is_empty());
    }
    use super::super::extract::TokenScanner;
    use super::super::index::{PhpIndex, PhpIndexFilter, PhpIndexInput};
    use super::*;

    #[test]
    fn concurrent_materialize_calls_in_one_process_all_get_the_complete_tree() {
        let cache = tempfile::tempdir().unwrap();
        let expected = files().unwrap().len();
        let barrier = std::sync::Barrier::new(4);
        let dirs: Vec<PathBuf> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        materialize(cache.path()).unwrap()
                    })
                })
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        assert!(dirs.windows(2).all(|pair| pair[0] == pair[1]));
        assert!(dirs[0].join(".complete").is_file());
        let unpacked = walkdir_files(&dirs[0]);
        assert_eq!(unpacked, expected, "every stub file present exactly once");
        let leftovers: Vec<_> = std::fs::read_dir(cache.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .filter(|name| name.to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "staging trees removed: {leftovers:?}");
    }

    fn walkdir_files(dir: &Path) -> usize {
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                count += walkdir_files(&entry.path());
            } else if entry.file_name() != ".complete" {
                count += 1;
            }
        }
        count
    }

    #[test]
    fn bundle_unpacks_and_indexes_core_and_extension_declarations() {
        let files = files().unwrap();
        assert!(!files.is_empty());
        let names: Vec<String> = extensions();
        for extension in ["Core", "standard", "mbstring"] {
            assert!(
                names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(extension)),
                "{extension}"
            );
        }
        let cache = tempfile::tempdir().unwrap();
        let dir = materialize(cache.path()).unwrap();
        assert_eq!(materialize(cache.path()).unwrap(), dir, "unpacked once");
        assert!(dir.join("standard").is_dir());
        let (index, stats) = PhpIndex::build(
            &PhpIndexInput {
                roots: stub_roots(&dir),
                ..Default::default()
            },
            &TokenScanner,
            None,
        );
        assert!(stats.files > 0 && stats.symbols > 1_000, "{stats:?}");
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
        let manual = PhpIndexFilter {
            extensions: Some(["apcu".to_string(), "ds".to_string()].into()),
            language_level: Some((8, 3)),
        };
        assert_eq!(index.constants("APC_ITER_ALL", &manual).len(), 1);
        assert!(index.constants("APC_ITER_ALL", &core_only).is_empty());
        assert!(index.class(r"Ds\Collection", &manual).is_some());
        let apcu = std::fs::read_to_string(dir.join("apcu/apcu.php")).unwrap();
        assert!(apcu.contains("Fetch a stored value from the cache"));
        let ds = std::fs::read_to_string(dir.join("ds/ds.php")).unwrap();
        assert!(ds.contains(r"class Deque implements \Ds\Sequence, \ArrayAccess"));
        assert!(ds.contains("public const MIN_CAPACITY = null;"));
        assert!(index.functions("callback", &manual).is_empty());
        for (extension, function) in [
            ("brotli", "brotli_compress"),
            ("zstd", "zstd_uncompress"),
            ("opentelemetry", r"OpenTelemetry\Instrumentation\hook"),
        ] {
            let filter = PhpIndexFilter {
                extensions: Some([extension.to_owned()].into()),
                language_level: Some((8, 3)),
            };
            assert_eq!(index.functions(function, &filter).len(), 1, "{extension}");
            assert!(index.functions(function, &core_only).is_empty());
        }
        let yac = std::fs::read_to_string(dir.join("yac/yac.php")).unwrap();
        assert!(yac.contains("@overload public function add(array $values"));
        // Version-specific declarations: str_contains is PHP 8.0+.
        let php74 = PhpIndexFilter {
            extensions: None,
            language_level: Some((7, 4)),
        };
        assert!(index.functions("str_contains", &php74).is_empty());
        assert!(!index.members("ArrayAccess", &core_only).is_empty());
    }
}
