//! PHP console filters (roadmap §3.2): clickable file locations in PHP
//! process output, with remote → local path mapping.
//!
//! Recognised forms (real PHP 8.4 / tool output, see `tests/php_console.rs`):
//! - `… in /path/file.php on line 12` (warnings, notices, parse/fatal errors, `thrown in`)
//! - `… in <b>/path/file.php</b> on line <b>12</b>` (`html_errors=1`)
//! - `#0 /path/file.php(12): fn()` stack-trace frames
//! - `/path/file.php:12` (uncaught exception messages, PHPUnit failure
//!   locations, Pest `at tests/X.php:3`, PHPStan `--error-format=raw`
//!   `file:line:message`, Psalm `src/X.php:4:28`)
use std::ops::Range;
use std::path::{Path, PathBuf};

use once_cell::sync::Lazy;
use regex::Regex;

/// File extensions treated as PHP sources in output.
const EXTENSIONS: &str = r"(?:php|phtml|phpt|inc|php[3-8])";

static ON_LINE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"\bin (?:<b>)?(?P<path>(?:[A-Za-z]:[\\/]|/|\\\\)[^<>:\r\n]*?\.{EXTENSIONS})(?:</b>)? on line (?:<b>)?(?P<line>\d+)"
    ))
    .unwrap()
});
static FRAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"#\d+ (?P<path>(?:[A-Za-z]:)?[^\s()]+\.{EXTENSIONS})\((?P<line>\d+)\)"
    ))
    .unwrap()
});
static PATH_LINE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r#"(?:^|[\s(\[='"])(?P<path>(?:[A-Za-z]:)?[^\s:"'()\[\]<>]+\.{EXTENSIONS}):(?P<line>\d+)"#
    ))
    .unwrap()
});

/// A clickable PHP file location: `(byte range of path…line, path, line)`.
pub type PhpLink = (Range<usize>, PathBuf, usize);

/// The PHP file locations on one output line, left to right, without overlaps.
pub fn php_file_links(line: &str) -> Vec<PhpLink> {
    // Cheap pre-check: most output lines mention no PHP file.
    if !line.contains(".php") && !line.contains(".phtml") && !line.contains(".inc") {
        return Vec::new();
    }
    let mut out: Vec<PhpLink> = Vec::new();
    for pattern in [&*ON_LINE, &*FRAME, &*PATH_LINE] {
        for captures in pattern.captures_iter(line) {
            let (Some(path), Some(number)) = (captures.name("path"), captures.name("line")) else {
                continue;
            };
            let range = path.start()..number.end();
            if out
                .iter()
                .any(|(other, ..)| other.start < range.end && range.start < other.end)
            {
                continue;
            }
            let number = number.as_str().parse::<usize>().unwrap_or(1).max(1);
            out.push((range, PathBuf::from(path.as_str()), number));
        }
    }
    out.sort_by_key(|(range, ..)| range.start);
    out
}

/// Remote → local path mappings (Settings › PHP › Servers, remote
/// interpreters, Docker): the longest matching remote prefix wins.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathMapper {
    /// `(local, remote)` pairs.
    mappings: Vec<(PathBuf, String)>,
}

impl PathMapper {
    /// From `(local, remote)` pairs, as `ConfigurationSpec::path_mappings` stores them.
    pub fn new<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut mappings: Vec<(PathBuf, String)> = pairs
            .into_iter()
            .filter(|(local, remote)| !local.trim().is_empty() && !remote.trim().is_empty())
            .map(|(local, remote)| {
                (
                    PathBuf::from(local.trim()),
                    normalise(remote.trim()).trim_end_matches('/').to_string(),
                )
            })
            .collect();
        // Longest remote prefix first.
        mappings.sort_by_key(|(_, remote)| std::cmp::Reverse(remote.len()));
        Self { mappings }
    }

    pub fn is_empty(&self) -> bool {
        self.mappings.is_empty()
    }

    /// The local file for a remote path, or `None` when no mapping applies.
    pub fn to_local(&self, remote: &Path) -> Option<PathBuf> {
        let text = normalise(&remote.to_string_lossy());
        self.mappings.iter().find_map(|(local, prefix)| {
            let rest = if prefix.is_empty() {
                text.strip_prefix('/')
            } else {
                text.strip_prefix(prefix.as_str())
                    .filter(|rest| rest.is_empty() || rest.starts_with('/'))
                    .map(|rest| rest.trim_start_matches('/'))
            }?;
            // Join per segment: host separators (`C:\\app\\src\\A.php`), not a
            // mixed `C:\\app\\src/A.php`, in links and tracebacks on Windows.
            Some(
                rest.split('/')
                    .filter(|part| !part.is_empty())
                    .fold(local.clone(), |path, part| path.join(part)),
            )
        })
    }

    /// Maps a link target: mapped when a mapping applies, otherwise unchanged.
    pub fn map(&self, path: &Path) -> PathBuf {
        self.to_local(path).unwrap_or_else(|| path.to_path_buf())
    }
}

fn normalise(path: &str) -> String {
    path.replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(line: &str) -> Vec<(String, usize)> {
        php_file_links(line)
            .into_iter()
            .map(|(_, path, line)| (path.to_string_lossy().into_owned(), line))
            .collect()
    }

    #[test]
    fn recognises_the_php_location_forms() {
        assert_eq!(
            links("PHP Warning:  Undefined variable $x in /app/a.php on line 4"),
            [("/app/a.php".into(), 4)]
        );
        assert_eq!(
            links("<b>Warning</b>:  Undefined variable $x in <b>/app/a b.php</b> on line <b>4</b><br />"),
            [("/app/a b.php".into(), 4)]
        );
        assert_eq!(
            links("#0 C:\\www\\a.php(12): inner()"),
            [("C:\\www\\a.php".into(), 12)]
        );
        assert_eq!(
            links("Uncaught RuntimeException: boom in /app/a.php:2"),
            [("/app/a.php".into(), 2)]
        );
        assert_eq!(
            links("ERROR: InvalidReturnType - src/Calc.php:4:28 - The declared"),
            [("src/Calc.php".into(), 4)]
        );
        assert!(links("#2 {main}").is_empty());
        assert!(links("see https://example.org/x.php").is_empty());
        assert!(links("version 8.4:1").is_empty());
    }

    #[test]
    fn path_mapping_prefers_the_longest_remote_prefix() {
        let mapper = PathMapper::new([
            ("/home/me/project", "/var/www/html"),
            ("/home/me/vendor", "/var/www/html/vendor"),
        ]);
        assert_eq!(
            mapper.to_local(Path::new("/var/www/html/src/A.php")),
            Some(PathBuf::from("/home/me/project/src/A.php"))
        );
        assert_eq!(
            mapper.to_local(Path::new("/var/www/html/vendor/x/B.php")),
            Some(PathBuf::from("/home/me/vendor/x/B.php"))
        );
        assert_eq!(mapper.to_local(Path::new("/var/www/htmlx/A.php")), None);
        assert_eq!(
            mapper.map(Path::new("/elsewhere/C.php")),
            PathBuf::from("/elsewhere/C.php")
        );
        // Mapped files are spelled with host separators (shown in tracebacks).
        use rustphp_core::test_paths::abs_str;
        let local = abs_str("/home/me/project");
        let mapper = PathMapper::new([(local.as_str(), "/var/www/html")]);
        assert_eq!(
            mapper
                .to_local(Path::new("/var/www/html/src/A.php"))
                .unwrap()
                .to_string_lossy(),
            abs_str("/home/me/project/src/A.php")
        );
    }
}
