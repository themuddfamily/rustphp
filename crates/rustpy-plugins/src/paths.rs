//! Plugin-relative paths: what a manifest or bundle may name, and resolving
//! those names to files that really are inside the plugin directory.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Characters Windows does not allow in file names (paths must be portable).
const NOT_PORTABLE: &[char] = &['<', '>', ':', '"', '|', '?', '*'];

/// Checks a path written in a manifest or bundle (`colors/dark.json`): it must
/// be relative, use `/` as separator, never leave the plugin directory (`..`)
/// and only use file names that work on every OS. Returns the path to join
/// onto the plugin directory; `.` and empty segments are dropped.
pub(crate) fn safe_relative_path(raw: &str) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("the path is empty".into());
    }
    if raw.chars().any(char::is_control) {
        return Err(format!(
            "`{}` contains control characters",
            raw.escape_debug()
        ));
    }
    if raw.contains('\\') {
        return Err(format!("`{raw}` uses `\\`; separate directories with `/`"));
    }
    let bytes = raw.as_bytes();
    if raw.starts_with('/')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return Err(format!(
            "`{raw}` is an absolute path; paths must be relative to the plugin directory"
        ));
    }
    let mut out = PathBuf::new();
    for segment in raw.split('/') {
        match segment {
            "" | "." => continue,
            ".." => {
                return Err(format!(
                    "`{raw}` points outside the plugin directory (`..` is not allowed)"
                ))
            }
            _ => {}
        }
        if segment.chars().all(|c| c == '.') {
            return Err(format!(
                "`{raw}` contains the invalid file name `{segment}`"
            ));
        }
        if let Some(c) = segment.chars().find(|c| NOT_PORTABLE.contains(c)) {
            return Err(format!(
                "`{raw}` contains `{c}`, which is not allowed in file names"
            ));
        }
        if segment.ends_with(['.', ' ']) {
            return Err(format!(
                "`{raw}`: file names must not end with a dot or a space (`{segment}`)"
            ));
        }
        out.push(segment);
    }
    if out.as_os_str().is_empty() {
        return Err(format!("`{raw}` does not name a file"));
    }
    debug_assert!(out.components().all(|c| matches!(c, Component::Normal(_))));
    Ok(out)
}

/// Resolves `raw` (already accepted by [`safe_relative_path`]) inside `dir` and
/// checks it is an existing regular file that — after following symbolic
/// links — still lies inside `dir`. Returns `dir.join(raw)`.
pub(crate) fn existing_file_inside(dir: &Path, raw: &str) -> Result<PathBuf, String> {
    let rel = safe_relative_path(raw)?;
    let path = dir.join(rel);
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("`{raw}` does not exist in the plugin directory"))
        }
        Err(e) => return Err(format!("`{raw}`: {e}")),
    };
    if !meta.is_file() {
        return Err(format!("`{raw}` is not a regular file"));
    }
    let real_dir = fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let real = fs::canonicalize(&path).map_err(|e| format!("`{raw}`: {e}"))?;
    if !real.starts_with(&real_dir) {
        return Err(format!(
            "`{raw}` is a link to a file outside the plugin directory"
        ));
    }
    Ok(path)
}

/// Reads a UTF-8 text file of at most `max` bytes.
pub(crate) fn read_text_limited(path: &Path, max: u64, shown: &str) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| format!("`{shown}`: {e}"))?;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("`{shown}`: {e}"))?;
    if bytes.len() as u64 > max {
        return Err(format!("`{shown}` is larger than {} KiB", max / 1024));
    }
    String::from_utf8(bytes).map_err(|_| format!("`{shown}` is not UTF-8 text"))
}

/// `path` made absolute against the current directory (without touching the
/// file system, so it also works for paths that do not exist yet).
pub(crate) fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A suffix for temporary names that is unique within the machine.
pub(crate) fn unique_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_relative_paths() {
        assert_eq!(
            safe_relative_path("colors/dark.json").unwrap(),
            PathBuf::from("colors").join("dark.json")
        );
        assert_eq!(
            safe_relative_path("./a//b.json").unwrap(),
            PathBuf::from("a").join("b.json")
        );
        assert_eq!(
            safe_relative_path("plugin.json").unwrap(),
            PathBuf::from("plugin.json")
        );
        assert!(safe_relative_path(".hidden/file").is_ok());
    }

    #[test]
    fn rejects_escapes_and_non_portable_names() {
        for bad in [
            "",
            "  ",
            "/etc/passwd",
            "../x.json",
            "a/../../x",
            "a/..",
            "C:/x.json",
            "c:x",
            "colors\\x.json",
            "\\\\server\\share",
            "a/.../b",
            "a\nb",
            "con:x",
            "a/b?.json",
            "dir./x",
            "x ",
            ".",
            "./",
        ] {
            assert!(
                safe_relative_path(bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
        assert!(safe_relative_path("../x")
            .unwrap_err()
            .contains("outside the plugin directory"));
        assert!(safe_relative_path("/x").unwrap_err().contains("absolute"));
    }

    #[test]
    fn unique_suffixes_differ() {
        assert_ne!(unique_suffix(), unique_suffix());
    }
}
