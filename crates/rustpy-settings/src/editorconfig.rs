//! Minimal `.editorconfig` support: walks from the file's directory upwards,
//! collects matching sections and resolves indent/line-length properties.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorConfigProps {
    pub indent_style: Option<String>,
    pub indent_size: Option<usize>,
    pub tab_width: Option<usize>,
    pub max_line_length: Option<usize>,
    pub end_of_line: Option<String>,
    pub insert_final_newline: Option<bool>,
    pub trim_trailing_whitespace: Option<bool>,
    pub charset: Option<String>,
}

struct Section {
    pattern: String,
    props: BTreeMap<String, String>,
}

struct File {
    root: bool,
    sections: Vec<Section>,
    dir: PathBuf,
}

fn parse(text: &str, dir: &Path) -> File {
    let mut file = File {
        root: false,
        sections: Vec::new(),
        dir: dir.to_path_buf(),
    };
    let mut current: Option<Section> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(s) = current.take() {
                file.sections.push(s);
            }
            current = Some(Section {
                pattern: line[1..line.len() - 1].to_string(),
                props: BTreeMap::new(),
            });
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim().to_lowercase(), v.trim().to_string());
        match &mut current {
            Some(s) => {
                s.props.insert(k, v);
            }
            None => {
                if k == "root" && v.eq_ignore_ascii_case("true") {
                    file.root = true;
                }
            }
        }
    }
    if let Some(s) = current.take() {
        file.sections.push(s);
    }
    file
}

/// Glob matching for editorconfig patterns: `*`, `**`, `?`, `[abc]`, `{a,b}`.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    // Expand braces first.
    if let Some(start) = pattern.find('{') {
        if let Some(end) = pattern[start..].find('}') {
            let end = start + end;
            let prefix = &pattern[..start];
            let suffix = &pattern[end + 1..];
            return pattern[start + 1..end]
                .split(',')
                .any(|alt| glob_match(&format!("{prefix}{alt}{suffix}"), path));
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = path.chars().collect();
    fn rec(p: &[char], s: &[char]) -> bool {
        if p.is_empty() {
            return s.is_empty();
        }
        match p[0] {
            '*' => {
                if p.len() > 1 && p[1] == '*' {
                    // `**` matches across separators.
                    let rest = &p[2..];
                    (0..=s.len()).any(|i| rec(rest, &s[i..]))
                } else {
                    let rest = &p[1..];
                    (0..=s.len())
                        .take_while(|i| *i == 0 || s[i - 1] != '/')
                        .any(|i| rec(rest, &s[i..]))
                }
            }
            '?' => !s.is_empty() && s[0] != '/' && rec(&p[1..], &s[1..]),
            '[' => {
                let Some(close) = p.iter().position(|c| *c == ']') else {
                    return false;
                };
                if s.is_empty() {
                    return false;
                }
                let set = &p[1..close];
                let (negate, set) = if set.first() == Some(&'!') {
                    (true, &set[1..])
                } else {
                    (false, set)
                };
                let mut hit = false;
                let mut i = 0;
                while i < set.len() {
                    if i + 2 < set.len() && set[i + 1] == '-' {
                        if set[i] <= s[0] && s[0] <= set[i + 2] {
                            hit = true;
                        }
                        i += 3;
                    } else {
                        if set[i] == s[0] {
                            hit = true;
                        }
                        i += 1;
                    }
                }
                hit != negate && rec(&p[close + 1..], &s[1..])
            }
            c => !s.is_empty() && s[0] == c && rec(&p[1..], &s[1..]),
        }
    }
    rec(&p, &s)
}

fn section_matches(section_dir: &Path, pattern: &str, file: &Path) -> bool {
    let rel = file
        .strip_prefix(section_dir)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/");
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if pattern.contains('/') {
        let pat = pattern.trim_start_matches('/');
        glob_match(pat, &rel)
    } else {
        glob_match(pattern, &name) || glob_match(&format!("**/{pattern}"), &rel)
    }
}

/// Resolves the properties applying to `file` (closest `.editorconfig` wins).
pub fn resolve(file: &Path) -> EditorConfigProps {
    let mut files: Vec<File> = Vec::new();
    let mut dir = file.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        let p = d.join(".editorconfig");
        if let Ok(text) = std::fs::read_to_string(&p) {
            let f = parse(&text, &d);
            let is_root = f.root;
            files.push(f);
            if is_root {
                break;
            }
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    // Apply from the farthest to the closest so closer files override.
    let mut merged: BTreeMap<String, String> = BTreeMap::new();
    for f in files.iter().rev() {
        for s in &f.sections {
            if section_matches(&f.dir, &s.pattern, file) {
                for (k, v) in &s.props {
                    merged.insert(k.clone(), v.clone());
                }
            }
        }
    }
    let get_usize = |k: &str| merged.get(k).and_then(|v| v.parse::<usize>().ok());
    // `unset` (or an unknown value) removes a property instead of turning it off.
    let get_bool = |k: &str| match merged.get(k).map(|v| v.to_ascii_lowercase()).as_deref() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    };
    let mut props = EditorConfigProps {
        indent_style: merged
            .get("indent_style")
            .filter(|v| v.eq_ignore_ascii_case("tab") || v.eq_ignore_ascii_case("space"))
            .cloned(),
        indent_size: get_usize("indent_size"),
        tab_width: get_usize("tab_width"),
        max_line_length: get_usize("max_line_length"),
        end_of_line: merged.get("end_of_line").cloned(),
        insert_final_newline: get_bool("insert_final_newline"),
        trim_trailing_whitespace: get_bool("trim_trailing_whitespace"),
        charset: merged.get("charset").cloned(),
    };
    if props.indent_size.is_none() && merged.get("indent_size").is_some_and(|v| v == "tab") {
        props.indent_size = props.tab_width;
    }
    if props.tab_width.is_none() {
        props.tab_width = props.indent_size;
    }
    props
}

/// How long [`resolve_cached`] reuses a result before reading the files again.
const CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(2);

type Cache =
    std::sync::Mutex<std::collections::HashMap<PathBuf, (std::time::Instant, EditorConfigProps)>>;

fn cache() -> &'static Cache {
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// [`resolve`] with a short-lived per-path cache: the editor asks every frame,
/// and edits of `.editorconfig` files still apply within a couple of seconds
/// (saving one in the IDE calls [`invalidate_cache`]).
pub fn resolve_cached(file: &Path) -> EditorConfigProps {
    let now = std::time::Instant::now();
    if let Some((_, props)) = cache().lock().ok().and_then(|map| {
        map.get(file)
            .filter(|(at, _)| now.duration_since(*at) < CACHE_TTL)
            .cloned()
    }) {
        return props;
    }
    let props = resolve(file);
    if let Ok(mut map) = cache().lock() {
        if map.len() > 1024 {
            map.clear();
        }
        map.insert(file.to_path_buf(), (now, props.clone()));
    }
    props
}

/// Forgets cached [`resolve_cached`] results (an `.editorconfig` changed).
pub fn invalidate_cache() {
    if let Ok(mut map) = cache().lock() {
        map.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("*.py", "main.py"));
        assert!(!glob_match("*.py", "dir/main.py"));
        assert!(glob_match("**/*.py", "dir/sub/main.py"));
        assert!(glob_match("*.{py,pyi}", "x.pyi"));
        assert!(glob_match("test_?.py", "test_a.py"));
        assert!(glob_match("[a-c]*.py", "bx.py"));
        assert!(!glob_match("[!a-c]*.py", "bx.py"));
    }

    #[test]
    fn resolves_nearest_config() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".editorconfig"), "root = true\n[*]\nindent_style = space\nindent_size = 2\nmax_line_length = 100\n[*.py]\nindent_size = 4\n").unwrap();
        let sub = dir.path().join("pkg");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(".editorconfig"), "[*.py]\nmax_line_length = 79\n").unwrap();
        let props = resolve(&sub.join("mod.py"));
        assert_eq!(props.indent_size, Some(4));
        assert_eq!(props.max_line_length, Some(79));
        assert_eq!(props.indent_style.as_deref(), Some("space"));
        let txt = resolve(&sub.join("notes.txt"));
        assert_eq!(txt.indent_size, Some(2));
        assert_eq!(txt.max_line_length, Some(100));
    }

    #[test]
    fn unset_removes_a_property() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".editorconfig"), "root = true\n[*]\nindent_style = tab\ntrim_trailing_whitespace = true\ninsert_final_newline = true\n[*.py]\nindent_style = unset\ntrim_trailing_whitespace = unset\ninsert_final_newline = FALSE\n").unwrap();
        let py = resolve(&dir.path().join("a.py"));
        assert_eq!(py.indent_style, None, "unset is not 'spaces'");
        assert_eq!(
            py.trim_trailing_whitespace, None,
            "unset is not 'false': the IDE setting applies"
        );
        assert_eq!(py.insert_final_newline, Some(false));
        let txt = resolve(&dir.path().join("a.txt"));
        assert_eq!(
            (txt.indent_style.as_deref(), txt.trim_trailing_whitespace),
            (Some("tab"), Some(true))
        );
    }

    #[test]
    fn cached_resolution_until_invalidated() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.py");
        std::fs::write(
            dir.path().join(".editorconfig"),
            "root = true\n[*.py]\nindent_size = 2\n",
        )
        .unwrap();
        assert_eq!(resolve_cached(&file).indent_size, Some(2));
        std::fs::write(
            dir.path().join(".editorconfig"),
            "root = true\n[*.py]\nindent_size = 3\n",
        )
        .unwrap();
        assert_eq!(
            resolve_cached(&file).indent_size,
            Some(2),
            "served from the cache"
        );
        invalidate_cache();
        assert_eq!(resolve_cached(&file).indent_size, Some(3));
    }
}
