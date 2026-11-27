//! Canonical paths in their ordinary spelling (`C:\x`, not the verbatim `\\?\C:\x`
//! that `std::fs::canonicalize` returns on Windows), so they compare equal to editor,
//! URI, settings and project paths. Everything in this crate canonicalizes through
//! here; the implementation is shared with the other crates in `rustphp_core::vfs`.

pub(crate) use rustphp_core::vfs::{
    canonicalize_plain as canonicalize, PlainCanonicalize as CanonicalizePlain,
};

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

/// Platform-neutral absolute paths for tests written with POSIX paths.
#[cfg(test)]
pub(crate) mod test_paths {
    pub(crate) use rustphp_core::test_paths::{abs, abs_str};
}
