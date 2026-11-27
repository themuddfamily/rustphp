//! Platform-neutral absolute paths for tests written with POSIX paths. Test support
//! only: product code never builds host paths this way.

use std::path::PathBuf;

/// An absolute host path for a POSIX-style test path: `/work/a.php` on Unix,
/// `C:\work\a.php` on Windows (where a driveless `/work` is not absolute).
pub fn abs(posix: &str) -> PathBuf {
    assert!(posix.starts_with('/'), "{posix}");
    if cfg!(windows) {
        PathBuf::from(format!("C:{}", posix.replace('/', "\\")))
    } else {
        PathBuf::from(posix)
    }
}

/// [`abs`] as a string.
pub fn abs_str(posix: &str) -> String {
    abs(posix).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn posix_test_paths_are_absolute_on_every_host() {
        assert!(super::abs("/work/a.php").is_absolute());
        assert!(super::abs("/").is_absolute());
        assert!(super::abs_str("/work/a.php").ends_with("a.php"));
    }
}
