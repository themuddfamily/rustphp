//! What happens to a document when it is saved (roadmap §0.2 "Trailing
//! whitespace stripping and final newline enforcement on save", §1.6
//! EditorConfig and "safe write"): strip trailing spaces (none / modified
//! lines / all), ensure a final line break, apply EditorConfig `end_of_line`
//! and `charset`, and write through a temporary file.

use std::collections::HashSet;
use std::path::Path;

use rustpy_core::{TextRange, TextSize};
use rustpy_settings::editorconfig::EditorConfigProps;
use rustpy_settings::StripTrailing;
use rustpy_text::{Document, Edit, Encoding, LineEnding};

/// Save actions for one file: the IDE settings, overridden by its EditorConfig.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavePolicy {
    pub strip: StripTrailing,
    pub final_newline: bool,
    /// EditorConfig `end_of_line`.
    pub line_ending: Option<LineEnding>,
    /// EditorConfig `charset`.
    pub encoding: Option<Encoding>,
}

impl SavePolicy {
    /// `trim_trailing_whitespace` (true = all lines, false = none) and
    /// `insert_final_newline` win over the settings.
    pub fn resolve(strip_setting: StripTrailing, ensure_newline: bool, ec: &EditorConfigProps) -> Self {
        let strip = match ec.trim_trailing_whitespace {
            Some(true) => StripTrailing::All,
            Some(false) => StripTrailing::None,
            None => strip_setting,
        };
        Self { strip, final_newline: ec.insert_final_newline.unwrap_or(ensure_newline), line_ending: ec.end_of_line.as_deref().and_then(parse_end_of_line), encoding: ec.charset.as_deref().and_then(parse_charset) }
    }
}

/// EditorConfig `end_of_line` value.
pub fn parse_end_of_line(value: &str) -> Option<LineEnding> {
    match value.trim().to_ascii_lowercase().as_str() {
        "lf" => Some(LineEnding::Lf),
        "crlf" => Some(LineEnding::CrLf),
        "cr" => Some(LineEnding::Cr),
        _ => None,
    }
}

/// EditorConfig `charset` value.
pub fn parse_charset(value: &str) -> Option<Encoding> {
    match value.trim().to_ascii_lowercase().as_str() {
        "utf-8" => Some(Encoding::Utf8),
        "utf-8-bom" => Some(Encoding::Utf8Bom),
        "latin1" => Some(Encoding::Latin1),
        "utf-16le" => Some(Encoding::Utf16Le),
        "utf-16be" => Some(Encoding::Utf16Be),
        _ => None,
    }
}

/// Whether `text` survives a round trip through `encoding`.
pub fn can_encode(text: &str, encoding: Encoding) -> bool {
    encoding != Encoding::Latin1 || text.chars().all(|c| (c as u32) < 256)
}

/// 0-based lines of `new` that are not unchanged lines of `old` (inserted or edited).
pub fn changed_lines(old: &str, new: &str) -> HashSet<usize> {
    let diff = similar::TextDiff::configure().timeout(std::time::Duration::from_millis(500)).diff_lines(old, new);
    diff.iter_all_changes().filter(|c| c.tag() == similar::ChangeTag::Insert).filter_map(|c| c.new_index()).collect()
}

/// Ranges of Python string-literal tokens (their content may end lines with
/// significant whitespace).
pub fn python_string_ranges(text: &str) -> Vec<TextRange> {
    use rustpy_syntax::SyntaxKind;
    rustpy_syntax::tokenize(text).0.into_iter().filter(|t| matches!(t.kind, SyntaxKind::STRING | SyntaxKind::FSTRING_MIDDLE | SyntaxKind::TSTRING_MIDDLE)).map(|t| t.range).collect()
}

/// Deletions of trailing spaces and tabs on `lines` (every line when `None`),
/// except on the `keep` lines (the caret lines) and where the whitespace lies
/// inside one of the sorted `strings` ranges (multi-line string literals).
pub fn trailing_ws_edits(doc: &Document, lines: Option<&HashSet<usize>>, keep: &HashSet<usize>, strings: &[TextRange]) -> Vec<Edit> {
    let count = doc.line_count();
    let candidates: Vec<usize> = match lines {
        Some(set) => {
            let mut v: Vec<usize> = set.iter().copied().filter(|l| *l < count).collect();
            v.sort_unstable();
            v
        }
        None => (0..count).collect(),
    };
    let mut edits = Vec::new();
    for line in candidates {
        if keep.contains(&line) {
            continue;
        }
        let text = doc.line_text(line);
        let trimmed = text.trim_end_matches([' ', '\t']).len();
        if trimmed == text.len() {
            continue;
        }
        let start = doc.line_range(line).start();
        let range = TextRange::new(start + TextSize::new(trimmed as u32), start + TextSize::new(text.len() as u32));
        let i = strings.partition_point(|s| s.start() < range.end());
        if i > 0 && strings[i - 1].end() > range.start() {
            continue;
        }
        edits.push(Edit::delete(range));
    }
    edits
}

/// The edits to make before writing `doc`: trailing whitespace per `policy`
/// and the final line break, in document order. `disk_text` is the file's
/// current content, which decides the "modified lines" (`None`: a new file,
/// every line counts as modified).
pub fn save_edits(doc: &Document, policy: &SavePolicy, disk_text: Option<&str>, keep: &HashSet<usize>, strings: &[TextRange]) -> Vec<Edit> {
    let mut edits = match (policy.strip, disk_text) {
        (StripTrailing::None, _) => Vec::new(),
        (StripTrailing::ModifiedLines, Some(old)) => trailing_ws_edits(doc, Some(&changed_lines(old, &doc.text())), keep, strings),
        (StripTrailing::All | StripTrailing::ModifiedLines, _) => trailing_ws_edits(doc, None, keep, strings),
    };
    if policy.final_newline && !doc.is_empty() && doc.char_before(doc.len()) != Some('\n') {
        edits.push(Edit::insert(doc.len(), "\n"));
    }
    edits
}

/// Writes `bytes` to `path` through a temporary file in the same directory
/// that is then renamed over the original ("safe write"): a crash or a full
/// disk never leaves a truncated file. A symlink is written through to its
/// target and the file keeps its permissions. Files with several hard links,
/// or when no temporary file can be created, are written in place.
pub fn safe_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let meta = std::fs::metadata(&target).ok();
    // Renaming over the file needs only a writable directory: a file the user
    // may not write (read-only, or another user's) must fail as a plain write would.
    if meta.is_some() {
        std::fs::OpenOptions::new().write(true).open(&target)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.as_ref().is_some_and(|m| m.nlink() > 1) {
            return std::fs::write(&target, bytes);
        }
    }
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else { return std::fs::write(&target, bytes) };
    let tmp = dir.join(format!(".{}.rustpy-save-{}", name.to_string_lossy(), std::process::id()));
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        if let Some(m) = &meta {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return std::fs::write(&target, bytes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(doc: &mut Document, edits: Vec<Edit>) {
        doc.edit(edits, &[], &[], rustpy_text::EditGroup::Separate, None).unwrap();
    }

    fn policy(strip: StripTrailing, final_newline: bool) -> SavePolicy {
        SavePolicy { strip, final_newline, line_ending: None, encoding: None }
    }

    #[test]
    fn strips_all_lines_but_the_caret_line() {
        let mut doc = Document::new("a  \nb\t\n  \nc   ");
        let keep: HashSet<usize> = [3].into();
        let edits = save_edits(&doc, &policy(StripTrailing::All, true), None, &keep, &[]);
        apply(&mut doc, edits);
        assert_eq!(doc.text(), "a\nb\n\nc   \n");
    }

    #[test]
    fn strips_only_modified_lines() {
        let disk = "keep  \nold\n";
        let mut doc = Document::new("keep  \nnew  \nadded \n");
        let edits = save_edits(&doc, &policy(StripTrailing::ModifiedLines, false), Some(disk), &HashSet::new(), &[]);
        apply(&mut doc, edits);
        assert_eq!(doc.text(), "keep  \nnew\nadded\n", "the untouched line keeps its spaces");
        // A new file: every line counts as modified.
        let mut fresh = Document::new("x  \n");
        let edits = save_edits(&fresh, &policy(StripTrailing::ModifiedLines, false), None, &HashSet::new(), &[]);
        apply(&mut fresh, edits);
        assert_eq!(fresh.text(), "x\n");
        let none = save_edits(&Document::new("x  \n"), &policy(StripTrailing::None, true), None, &HashSet::new(), &[]);
        assert!(none.is_empty());
    }

    #[test]
    fn keeps_whitespace_inside_multiline_strings() {
        let text = "s = \"\"\"line  \nmore \"\"\"  \nx = 1  \n";
        let mut doc = Document::new(text);
        let strings = python_string_ranges(text);
        let edits = save_edits(&doc, &policy(StripTrailing::All, true), None, &HashSet::new(), &strings);
        apply(&mut doc, edits);
        assert_eq!(doc.text(), "s = \"\"\"line  \nmore \"\"\"\nx = 1\n");
    }

    #[test]
    fn final_newline_with_stripped_last_line() {
        let mut doc = Document::new("a\nb  ");
        let edits = save_edits(&doc, &policy(StripTrailing::All, true), None, &HashSet::new(), &[]);
        apply(&mut doc, edits);
        assert_eq!(doc.text(), "a\nb\n");
        assert!(save_edits(&Document::new(""), &policy(StripTrailing::All, true), None, &HashSet::new(), &[]).is_empty(), "empty files stay empty");
    }

    #[test]
    fn editorconfig_wins_over_the_settings() {
        let ec = EditorConfigProps { trim_trailing_whitespace: Some(false), insert_final_newline: Some(false), end_of_line: Some("CRLF".into()), charset: Some("utf-8-bom".into()), ..Default::default() };
        let p = SavePolicy::resolve(StripTrailing::All, true, &ec);
        assert_eq!(p, SavePolicy { strip: StripTrailing::None, final_newline: false, line_ending: Some(LineEnding::CrLf), encoding: Some(Encoding::Utf8Bom) });
        let ec = EditorConfigProps { trim_trailing_whitespace: Some(true), ..Default::default() };
        assert_eq!(SavePolicy::resolve(StripTrailing::ModifiedLines, true, &ec).strip, StripTrailing::All);
        let p = SavePolicy::resolve(StripTrailing::ModifiedLines, true, &EditorConfigProps::default());
        assert_eq!(p, SavePolicy { strip: StripTrailing::ModifiedLines, final_newline: true, line_ending: None, encoding: None });
        assert_eq!(parse_charset("latin1"), Some(Encoding::Latin1));
        assert!(can_encode("café", Encoding::Latin1) && !can_encode("€", Encoding::Latin1));
    }

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("rustpy-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn safe_write_replaces_content_and_keeps_permissions() {
        let dir = TempDir::new("safe-write");
        let path = dir.path().join("f.py");
        std::fs::write(&path, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        }
        safe_write(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temporary file left behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o750);
            // A symlink stays a symlink; its target gets the content.
            let link = dir.path().join("link.py");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            safe_write(&link, b"via link").unwrap();
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "via link");
            // Hard links keep sharing the content.
            let hard = dir.path().join("hard.py");
            std::fs::hard_link(&path, &hard).unwrap();
            safe_write(&path, b"shared").unwrap();
            assert_eq!(std::fs::read_to_string(&hard).unwrap(), "shared");
        }
        // A new file is created.
        let fresh = dir.path().join("new.txt");
        safe_write(&fresh, b"x").unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "x");
    }
}
