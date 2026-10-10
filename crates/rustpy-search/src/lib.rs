//! RustPy IDE — Find in Files, file finder and fuzzy matching
//! (roadmap §2.7 "Find in Files", "Go to File", "Search Everywhere").
//!
//! Project-wide walks honor a [`ProjectScope`] (extra content roots and the
//! directories marked Excluded); [`FileIndex`] keeps the scope's file list
//! up to date on a background thread so popups never walk the disk on the
//! UI thread.

mod index;

pub use index::FileIndex;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_words: bool,
    pub regex: bool,
    /// File masks such as `*.py, !*test*` (empty = all text files).
    pub file_mask: String,
    pub max_results: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self { case_sensitive: false, whole_words: false, regex: false, file_mask: String::new(), max_results: 5000 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub path: PathBuf,
    /// 0-based line index.
    pub line: usize,
    /// Byte columns within the line.
    pub start: usize,
    pub end: usize,
    pub line_text: String,
}

#[derive(Clone, Debug, Default)]
pub struct SearchResults {
    pub matches: Vec<SearchMatch>,
    pub files_searched: usize,
    pub truncated: bool,
}

const SKIP_DIRS: &[&str] = &["__pycache__", "node_modules", ".git", ".hg", ".svn", "venv", ".venv", "env", ".env", ".mypy_cache", ".pytest_cache", ".ruff_cache", ".tox", "build", "dist", "target", ".idea", ".rustpy"];

/// Compiles the regex for a query under the given options.
pub fn build_regex(query: &str, opts: &SearchOptions) -> Result<regex::Regex, String> {
    let mut pattern = if opts.regex { query.to_string() } else { regex::escape(query) };
    if opts.whole_words {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    regex::RegexBuilder::new(&pattern).case_insensitive(!opts.case_sensitive).build().map_err(|e| e.to_string())
}

/// Parses a file mask like `*.py, *.pyi, !*_test.py` into (include, exclude) globs.
fn parse_mask(mask: &str) -> (Vec<glob_like::Pattern>, Vec<glob_like::Pattern>) {
    let mut inc = Vec::new();
    let mut exc = Vec::new();
    for part in mask.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(neg) = part.strip_prefix('!') {
            exc.push(glob_like::Pattern::new(neg));
        } else {
            inc.push(glob_like::Pattern::new(part));
        }
    }
    (inc, exc)
}

mod glob_like {
    /// Tiny glob: `*` and `?` only, matched against the file name (or path when it contains `/`).
    #[derive(Clone, Debug)]
    pub struct Pattern {
        text: String,
    }
    impl Pattern {
        pub fn new(s: &str) -> Self {
            Self { text: s.to_string() }
        }
        pub fn matches(&self, name: &str) -> bool {
            fn m(p: &[char], s: &[char]) -> bool {
                match (p.first(), s.first()) {
                    (None, None) => true,
                    (Some('*'), _) => m(&p[1..], s) || (!s.is_empty() && m(p, &s[1..])),
                    (Some('?'), Some(_)) => m(&p[1..], &s[1..]),
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && m(&p[1..], &s[1..]),
                    _ => false,
                }
            }
            let p: Vec<char> = self.text.chars().collect();
            let s: Vec<char> = name.chars().collect();
            m(&p, &s)
        }
        pub fn has_slash(&self) -> bool {
            self.text.contains('/')
        }
    }
}

fn is_text_file(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    const BINARY: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "ico", "pdf", "zip", "gz", "tar", "xz", "7z", "exe", "dll", "so", "dylib", "pyc", "pyo", "whl", "ttf", "otf", "woff", "woff2", "mp3", "mp4", "wav", "db", "sqlite", "class", "jar", "o", "a", "lock"];
    !BINARY.contains(&ext.as_str())
}

/// What a project-wide walk covers: the project root plus extra content roots,
/// minus VCS/cache directories and the directories marked Excluded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectScope {
    pub root: PathBuf,
    /// Content roots besides `root` (attached folders); nested ones are walked once.
    pub content_roots: Vec<PathBuf>,
    /// Absolute directories whose files are left out of search, navigation and refactoring.
    pub excluded: Vec<PathBuf>,
}

impl ProjectScope {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), ..Default::default() }
    }

    pub fn with_excluded(mut self, excluded: impl IntoIterator<Item = PathBuf>) -> Self {
        self.excluded = excluded.into_iter().collect();
        self.excluded.sort();
        self
    }

    pub fn with_content_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.content_roots = roots.into_iter().collect();
        self.content_roots.sort();
        self
    }

    /// Whether `path` is an excluded directory or inside one (component-wise).
    pub fn is_excluded(&self, path: &Path) -> bool {
        self.excluded.iter().any(|e| path.starts_with(e))
    }

    /// Whether `path` is under a walked root and not excluded.
    pub fn contains(&self, path: &Path) -> bool {
        self.walk_roots().iter().any(|r| path.starts_with(r)) && !self.is_excluded(path)
    }

    /// The directories to walk: the root, then the content roots that are not
    /// inside another root.
    pub fn walk_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        for r in std::iter::once(&self.root).chain(self.content_roots.iter()) {
            if r.as_os_str().is_empty() || roots.iter().any(|seen| r.starts_with(seen)) {
                continue;
            }
            roots.retain(|seen| !seen.starts_with(r));
            roots.push(r.clone());
        }
        roots
    }

    /// Drops the excluded files from a list built before a folder was excluded.
    pub fn filter(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        if self.excluded.is_empty() {
            return files.to_vec();
        }
        files.iter().filter(|p| !self.is_excluded(p)).cloned().collect()
    }
}

/// Lists project files (respecting .gitignore and skipping caches).
pub fn project_files(root: &Path) -> Vec<PathBuf> {
    project_files_in(&ProjectScope::new(root))
}

/// Lists the files of `scope`, sorted: `.gitignore` is respected, caches and
/// VCS directories are skipped and excluded directories are not entered.
pub fn project_files_in(scope: &ProjectScope) -> Vec<PathBuf> {
    let roots = scope.walk_roots();
    let Some((first, rest)) = roots.split_first() else { return Vec::new() };
    let mut builder = ignore::WalkBuilder::new(first);
    for r in rest {
        builder.add(r);
    }
    let excluded = scope.excluded.clone();
    builder.hidden(true).git_ignore(true).git_exclude(true).follow_links(false).max_depth(Some(24)).filter_entry(move |e| {
        let skipped = e.path().file_name().and_then(|n| n.to_str()).is_some_and(|n| SKIP_DIRS.contains(&n));
        !skipped && !excluded.iter().any(|x| e.path().starts_with(x))
    });
    let mut files: Vec<PathBuf> = builder.build().flatten().filter(|e| e.file_type().is_some_and(|t| t.is_file())).map(|e| e.into_path()).collect();
    files.sort();
    files.dedup();
    files
}

/// Searches `root` for `query` (parallel over files). `cancel` may be set to stop early.
pub fn find_in_files(root: &Path, query: &str, opts: &SearchOptions, cancel: Option<Arc<AtomicBool>>) -> Result<SearchResults, String> {
    find_in_files_in(&ProjectScope::new(root), query, opts, cancel)
}

/// Searches the files of `scope` for `query` (excluded directories are skipped).
pub fn find_in_files_in(scope: &ProjectScope, query: &str, opts: &SearchOptions, cancel: Option<Arc<AtomicBool>>) -> Result<SearchResults, String> {
    if query.is_empty() {
        return Ok(SearchResults::default());
    }
    build_regex(query, opts)?;
    find_in_files_among(&scope.root, &project_files_in(scope), query, opts, cancel)
}

/// Searches `files` (for example a [`FileIndex`] list) for `query` without
/// walking the disk. File masks that contain `/` match the path relative to `root`.
pub fn find_in_files_among(root: &Path, files: &[PathBuf], query: &str, opts: &SearchOptions, cancel: Option<Arc<AtomicBool>>) -> Result<SearchResults, String> {
    if query.is_empty() {
        return Ok(SearchResults::default());
    }
    let re = build_regex(query, opts)?;
    let (inc, exc) = parse_mask(&opts.file_mask);
    let files: Vec<&PathBuf> = files
        .iter()
        .filter(|p| is_text_file(p))
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
            let ok_inc = inc.is_empty() || inc.iter().any(|g| if g.has_slash() { g.matches(&rel) } else { g.matches(name) });
            let ok_exc = !exc.iter().any(|g| if g.has_slash() { g.matches(&rel) } else { g.matches(name) });
            ok_inc && ok_exc
        })
        .collect();
    let count = AtomicUsize::new(0);
    let truncated = AtomicBool::new(false);
    let results: Mutex<Vec<SearchMatch>> = Mutex::new(Vec::new());
    let max = opts.max_results;
    files.par_iter().for_each(|&path| {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) || truncated.load(Ordering::Relaxed) {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else { return };
        if bytes.len() > 4 * 1024 * 1024 || bytes.iter().take(8000).any(|b| *b == 0) {
            return;
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut local = Vec::new();
        for (i, line) in text.lines().enumerate() {
            for m in re.find_iter(line) {
                local.push(SearchMatch { path: path.clone(), line: i, start: m.start(), end: m.end(), line_text: line.to_string() });
                if local.len() > 500 {
                    break;
                }
            }
        }
        if !local.is_empty() {
            let n = count.fetch_add(local.len(), Ordering::Relaxed);
            if n + local.len() > max {
                truncated.store(true, Ordering::Relaxed);
                local.truncate(max.saturating_sub(n));
            }
            results.lock().unwrap().extend(local);
        }
    });
    let mut matches = results.into_inner().unwrap();
    matches.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)).then(a.start.cmp(&b.start)));
    Ok(SearchResults { matches, files_searched: files.len(), truncated: truncated.load(Ordering::Relaxed) })
}

/// Replaces all matches of `query` in `path`'s content with `replacement` (regex groups allowed).
pub fn replace_in_file(path: &Path, query: &str, replacement: &str, opts: &SearchOptions) -> Result<usize, String> {
    let re = build_regex(query, opts)?;
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let n = re.find_iter(&text).count();
    if n == 0 {
        return Ok(0);
    }
    let out = if opts.regex { re.replace_all(&text, replacement).into_owned() } else { re.replace_all(&text, regex::NoExpand(replacement)).into_owned() };
    std::fs::write(path, out).map_err(|e| e.to_string())?;
    Ok(n)
}

// ---------------------------------------------------------------------------
// Fuzzy matching (Go to File / Class / Symbol, Search Everywhere)

/// Scores how well `query` matches `candidate` (higher is better); `None` = no match.
/// Supports prefix, substring, camel-hump (`fb` → `FooBar`) and subsequence matching.
pub fn fuzzy_score(candidate: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let cand: Vec<char> = candidate.chars().collect();
    let q: Vec<char> = query.chars().collect();
    let lower_c = candidate.to_lowercase();
    let lower_q = query.to_lowercase();
    if lower_c == lower_q {
        return Some(1000);
    }
    if lower_c.starts_with(&lower_q) {
        return Some(800 - candidate.len() as i32);
    }
    if let Some(pos) = lower_c.find(&lower_q) {
        let boundary = pos == 0 || !cand[pos - 1].is_alphanumeric() || (cand[pos].is_uppercase() && cand[pos - 1].is_lowercase());
        return Some(if boundary { 600 } else { 400 } - pos as i32 - candidate.len() as i32 / 4);
    }
    // Subsequence with hump bonuses.
    let mut qi = 0;
    let mut score = 0i32;
    let mut prev_matched = false;
    for (i, c) in cand.iter().enumerate() {
        if qi < q.len() && c.to_lowercase().next() == q[qi].to_lowercase().next() {
            let is_start = i == 0 || !cand[i - 1].is_alphanumeric() || (c.is_uppercase() && !cand[i - 1].is_uppercase());
            score += if is_start { 30 } else if prev_matched { 15 } else { 3 };
            if c.is_uppercase() == q[qi].is_uppercase() {
                score += 2;
            }
            qi += 1;
            prev_matched = true;
        } else {
            prev_matched = false;
        }
    }
    if qi == q.len() {
        Some(score - candidate.len() as i32 / 8)
    } else {
        None
    }
}

/// Finds files matching `query`; `query` may contain `/` (path match) and a
/// trailing `:line[:col]`.
pub fn find_files(root: &Path, query: &str, limit: usize) -> Vec<(PathBuf, i32)> {
    find_files_among(root, &project_files(root), query, limit)
}

/// [`find_files`] over the files of `scope` (excluded directories are skipped).
pub fn find_files_in(scope: &ProjectScope, query: &str, limit: usize) -> Vec<(PathBuf, i32)> {
    find_files_among(&scope.root, &project_files_in(scope), query, limit)
}

/// [`find_files`] over a cached file list (no disk access); paths inside
/// `root` are matched relative to it.
pub fn find_files_among(root: &Path, files: &[PathBuf], query: &str, limit: usize) -> Vec<(PathBuf, i32)> {
    let (q, _) = split_line_suffix(query);
    let q = q.trim();
    let mut scored: Vec<(PathBuf, i32)> = files
        .par_iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let s = if q.contains('/') { fuzzy_score(&rel, q) } else { fuzzy_score(name, q).or_else(|| fuzzy_score(&rel, q).map(|s| s - 200)) }?;
            Some((p.clone(), s))
        })
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored.truncate(limit);
    scored
}

/// Splits `name:12:3` into (`name`, Some((12, Some(3)))).
pub fn split_line_suffix(query: &str) -> (&str, Option<(usize, Option<usize>)>) {
    let mut parts = query.splitn(3, ':');
    let name = parts.next().unwrap_or("");
    let line = parts.next().and_then(|l| l.trim().parse::<usize>().ok());
    let col = parts.next().and_then(|c| c.trim().parse::<usize>().ok());
    match line {
        Some(l) => (name, Some((l, col))),
        None => (query, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_matches_with_options() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pkg")).unwrap();
        std::fs::write(dir.path().join("a.py"), "def Hello():\n    hello = 1\n    return hello_world\n").unwrap();
        std::fs::write(dir.path().join("pkg/b.py"), "HELLO = 'x'\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "hello there\n").unwrap();
        let r = find_in_files(dir.path(), "hello", &SearchOptions::default(), None).unwrap();
        assert_eq!(r.matches.len(), 5);
        let r = find_in_files(dir.path(), "hello", &SearchOptions { case_sensitive: true, ..Default::default() }, None).unwrap();
        assert_eq!(r.matches.len(), 3);
        let r = find_in_files(dir.path(), "hello", &SearchOptions { whole_words: true, case_sensitive: true, ..Default::default() }, None).unwrap();
        assert_eq!(r.matches.len(), 2);
        let r = find_in_files(dir.path(), "hel+o", &SearchOptions { regex: true, file_mask: "*.py".into(), ..Default::default() }, None).unwrap();
        assert_eq!(r.matches.len(), 4);
        let r = find_in_files(dir.path(), "hello", &SearchOptions { file_mask: "*.py, !pkg/*".into(), ..Default::default() }, None).unwrap();
        assert_eq!(r.matches.len(), 3);
        assert_eq!(replace_in_file(&dir.path().join("notes.txt"), "hello", "bye", &SearchOptions::default()).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(), "bye there\n");
    }

    #[test]
    fn fuzzy_and_file_finder() {
        assert!(fuzzy_score("FooBar", "fb").is_some());
        assert!(fuzzy_score("FooBar", "foo").unwrap() > fuzzy_score("BarFoo", "foo").unwrap());
        assert!(fuzzy_score("main.py", "mp").is_some());
        assert_eq!(fuzzy_score("abc", "x"), None);
        assert_eq!(split_line_suffix("main.py:12:3"), ("main.py", Some((12, Some(3)))));
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/util")).unwrap();
        std::fs::write(dir.path().join("src/util/helpers.py"), "").unwrap();
        std::fs::write(dir.path().join("src/main.py"), "").unwrap();
        let found = find_files(dir.path(), "help", 10);
        assert_eq!(found[0].0.file_name().unwrap(), "helpers.py");
        let found = find_files(dir.path(), "util/hel", 10);
        assert_eq!(found.len(), 1);
        let found = find_files(dir.path(), "mai:5", 10);
        assert_eq!(found[0].0.file_name().unwrap(), "main.py");
    }

    /// A project with vendored code in an excluded folder and an attached sibling folder.
    fn scoped_project() -> (tempfile::TempDir, ProjectScope) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        for d in ["src", "vendor/lib", "vendorx"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("shared")).unwrap();
        std::fs::write(root.join("src/main.py"), "import helpers\nhelpers.run()\n").unwrap();
        std::fs::write(root.join("vendor/lib/helpers.py"), "def run(): pass  # helpers\n").unwrap();
        std::fs::write(root.join("vendorx/helpers_x.py"), "helpers = 1\n").unwrap();
        std::fs::write(dir.path().join("shared/helpers_shared.py"), "helpers = 2\n").unwrap();
        let scope = ProjectScope::new(&root).with_excluded([root.join("vendor")]).with_content_roots([dir.path().join("shared"), root.join("src")]);
        (dir, scope)
    }

    #[test]
    fn excluded_folders_are_not_listed_or_searched() {
        let (dir, scope) = scoped_project();
        let root = scope.root.clone();
        let files = project_files_in(&scope);
        let mut expected = vec![root.join("src/main.py"), root.join("vendorx/helpers_x.py"), dir.path().join("shared/helpers_shared.py")];
        expected.sort();
        assert_eq!(files, expected);
        assert!(scope.is_excluded(&root.join("vendor/lib/helpers.py")));
        assert!(!scope.is_excluded(&root.join("vendorx/helpers_x.py")), "prefix match is per path component");
        assert_eq!(scope.walk_roots(), vec![root.clone(), dir.path().join("shared")], "a content root inside the root is walked once");
        // Without the scope the vendored file is found.
        assert_eq!(project_files(&root).len(), 3);

        let r = find_in_files_in(&scope, "helpers", &SearchOptions::default(), None).unwrap();
        let hit_files: std::collections::BTreeSet<_> = r.matches.iter().map(|m| m.path.clone()).collect();
        assert!(!hit_files.contains(&root.join("vendor/lib/helpers.py")), "{hit_files:?}");
        assert!(hit_files.contains(&root.join("src/main.py")));
        assert!(hit_files.contains(&dir.path().join("shared/helpers_shared.py")), "content roots are searched");
        assert!(find_in_files_in(&scope, "(", &SearchOptions { regex: true, ..Default::default() }, None).is_err());

        let found: Vec<PathBuf> = find_files_in(&scope, "helpers", 10).into_iter().map(|(p, _)| p).collect();
        assert!(!found.contains(&root.join("vendor/lib/helpers.py")), "{found:?}");
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn cached_lists_need_no_walk() {
        let (_dir, scope) = scoped_project();
        let root = scope.root.clone();
        // A cached list may name files that no longer exist: scoring never touches the disk.
        let cached = vec![root.join("src/main.py"), root.join("gone/helpers_cached.py")];
        let found = find_files_among(&root, &cached, "helpers", 10);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, root.join("gone/helpers_cached.py"));
        let found = find_files_among(&root, &cached, "gone/hel", 10);
        assert_eq!(found.len(), 1);
        let r = find_in_files_among(&root, &cached, "helpers", &SearchOptions::default(), None).unwrap();
        assert_eq!(r.files_searched, 2);
        assert_eq!(r.matches.len(), 2, "only main.py is readable");
        let cancel = Arc::new(AtomicBool::new(true));
        let r = find_in_files_among(&root, &cached, "helpers", &SearchOptions::default(), Some(cancel)).unwrap();
        assert!(r.matches.is_empty(), "a cancelled search stops");
        assert_eq!(scope.filter(&[root.join("vendor/x.py"), root.join("src/main.py")]), vec![root.join("src/main.py")]);
    }
}
