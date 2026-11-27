//! Canonical paths in their ordinary spelling.
//!
//! On Windows `std::fs::canonicalize` returns verbatim paths (`\\?\C:\x`,
//! `\\?\UNC\server\share\x`). Editors, URIs, settings, project roots normalized by
//! `rustphp_core::vfs::normalize_path` and paths typed by the user use the ordinary
//! spelling (`C:\x`), so a verbatim path never compares equal to them and shows the
//! `\\?\` prefix in the UI. Everything in this crate canonicalizes through here.
//! Elsewhere the functions are plain `canonicalize`.

use std::io;
use std::path::{Path, PathBuf};

/// [`std::fs::canonicalize`] without the Windows verbatim prefix.
pub(crate) fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).map(rustphp_core::vfs::without_verbatim_prefix)
}

/// `path.canonicalize_plain()`: [`canonicalize`] as a method of paths.
pub(crate) trait CanonicalizePlain {
    fn canonicalize_plain(&self) -> io::Result<PathBuf>;
}

impl CanonicalizePlain for Path {
    fn canonicalize_plain(&self) -> io::Result<PathBuf> {
        canonicalize(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_paths_have_no_verbatim_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("π.txt");
        std::fs::write(&path, "").unwrap();
        let canonical = path.canonicalize_plain().unwrap();
        assert!(
            !canonical.to_string_lossy().starts_with(r"\\?\"),
            "{canonical:?}"
        );
        assert!(canonical.is_absolute());
        assert_eq!(canonical, canonicalize(&canonical).unwrap());
        assert_eq!(
            std::fs::canonicalize(&path).unwrap(),
            std::fs::canonicalize(&canonical).unwrap()
        );
    }
}
