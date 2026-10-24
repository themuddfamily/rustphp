//! Read-only virtual paths: Phar archive entries (`phar:///p/tool.phar/src/A.php`)
//! next to the bundled `<typeshed>` stubs. Both have no disk file of their
//! own, so file watching, permissions, encodings and local history skip them.

use rustphp_index::php::{phar_url, split_phar_url, PharArchive};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A `phar://` entry or directory inside an archive.
pub fn is_phar_url(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|text| text.starts_with("phar://"))
}

/// A `.phar` archive on disk (shown as a read-only directory).
pub fn is_phar_file(path: &Path) -> bool {
    !is_phar_url(path)
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("phar"))
        && path.is_file()
}

/// A path without a disk file of its own (bundled stubs, archive entries).
pub fn is_virtual(path: &Path) -> bool {
    path.starts_with("<typeshed>") || is_phar_url(path)
}

type Cached = (Option<std::time::SystemTime>, u64, Arc<PharArchive>);

/// The archive at `path`, parsed once per modification.
pub fn archive(path: &Path) -> Result<Arc<PharArchive>, String> {
    static CACHE: Mutex<Option<HashMap<PathBuf, Cached>>> = Mutex::new(None);
    let meta = std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let stamp = (meta.modified().ok(), meta.len());
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((modified, len, archive)) = cache.get(path) {
        if (*modified, *len) == stamp {
            return Ok(archive.clone());
        }
    }
    let archive =
        Arc::new(PharArchive::open(path).map_err(|error| format!("{}: {error}", path.display()))?);
    if cache.len() > 16 {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), (stamp.0, stamp.1, archive.clone()));
    Ok(archive)
}

/// Text of a `phar://` entry (lossy UTF-8).
pub fn read_entry(path: &Path) -> Result<String, String> {
    let url = path.to_string_lossy();
    let (archive_path, name) =
        split_phar_url(&url).ok_or_else(|| format!("Not a Phar entry: {url}"))?;
    let archive = archive(&archive_path)?;
    let entry = archive
        .entry(&name)
        .ok_or_else(|| format!("{name} is not in {}", archive_path.display()))?;
    let bytes = archive.read(entry).map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The archive and entry directory a tree node stands for: the `.phar` file
/// itself (its root) or a `phar://` directory inside it.
fn archive_dir(dir: &Path) -> Option<(PathBuf, String)> {
    if is_phar_url(dir) {
        let url = dir.to_string_lossy();
        if let Some(split) = split_phar_url(&url) {
            return Some(split);
        }
        // `phar:///p/tool.phar` (no entry part).
        let archive = url.strip_prefix("phar://")?;
        return Some((PathBuf::from(archive), String::new()));
    }
    is_phar_file(dir).then(|| (dir.to_path_buf(), String::new()))
}

/// `(path, name, is_dir)` children of a Phar node, or None for other paths.
pub fn children(dir: &Path) -> Option<Vec<(PathBuf, String, bool)>> {
    let (archive_path, inner) = archive_dir(dir)?;
    let archive = archive(&archive_path).ok()?;
    Some(
        archive
            .list(&inner)
            .into_iter()
            .map(|(name, is_dir)| {
                let entry = if inner.is_empty() {
                    name.clone()
                } else {
                    format!("{inner}/{name}")
                };
                (PathBuf::from(phar_url(&archive_path, &entry)), name, is_dir)
            })
            .collect(),
    )
}

/// The archive file a `phar://` path belongs to.
pub fn archive_of(path: &Path) -> Option<PathBuf> {
    archive_dir(path).map(|(archive, _)| archive)
}

/// Text for Phar Info: manifest summary, signature and the loader stub.
pub fn describe(path: &Path) -> Result<(String, String), String> {
    let archive = archive(path)?;
    Ok((archive.describe(), archive.stub().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phar_nodes_list_entries_and_read_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool.phar");
        std::fs::write(
            &path,
            rustphp_index::php::phar::tests_support::build_phar(&[
                ("src/Tool.php", "<?php class Tool {}", true),
                ("README.md", "# Tool", false),
            ]),
        )
        .unwrap();
        assert!(is_phar_file(&path) && !is_virtual(&path));
        let root = children(&path).unwrap();
        assert_eq!(
            root.iter()
                .map(|(_, name, is_dir)| (name.as_str(), *is_dir))
                .collect::<Vec<_>>(),
            [("src", true), ("README.md", false)]
        );
        let src = &root[0].0;
        assert!(is_phar_url(src) && is_virtual(src));
        let files = children(src).unwrap();
        assert_eq!(files[0].1, "Tool.php");
        assert_eq!(read_entry(&files[0].0).unwrap(), "<?php class Tool {}");
        assert_eq!(archive_of(&files[0].0).unwrap(), path);
        assert!(children(dir.path()).is_none());
        let (summary, stub) = describe(&path).unwrap();
        assert!(summary.contains("Entries: 2") && stub.contains("__HALT_COMPILER"));
        assert!(read_entry(&PathBuf::from(phar_url(&path, "missing.php"))).is_err());
    }
}
