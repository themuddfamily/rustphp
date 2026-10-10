//! Three-way merge of texts (`git merge-file`), for `rustpy merge`.

/// Merges the changes `ours` and `theirs` made to `base`. Returns the merged
/// text and whether it merged cleanly. Conflicts are marked like Git's
/// (`<<<<<<< ours`, `=======`, `>>>>>>> theirs`, with `||||||| base` and the base
/// lines in between when `diff3`), labelled with `labels` (ours, base, theirs).
pub fn merge_texts(base: &str, ours: &str, theirs: &str, labels: [&str; 3], diff3: bool) -> anyhow::Result<(String, bool)> {
    let mut b = git2::MergeFileInput::new();
    b.content(base.as_bytes());
    let mut o = git2::MergeFileInput::new();
    o.content(ours.as_bytes());
    let mut t = git2::MergeFileInput::new();
    t.content(theirs.as_bytes());
    let mut opts = git2::MergeFileOptions::new();
    opts.our_label(labels[0]).ancestor_label(labels[1]).their_label(labels[2]).style_diff3(diff3);
    let result = git2::merge_file(&b, &o, &t, Some(&mut opts))?;
    Ok((String::from_utf8_lossy(result.content()).into_owned(), result.is_automergeable()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_separate_changes_and_marks_conflicts() {
        let base = "a\nb\nc\nd\ne\n";
        let (merged, clean) = merge_texts(base, "A\nb\nc\nd\ne\n", "a\nb\nc\nd\nE\n", ["left", "base", "right"], false).unwrap();
        assert!(clean);
        assert_eq!(merged, "A\nb\nc\nd\nE\n");
        let (merged, clean) = merge_texts(base, "a\nB1\nc\nd\ne\n", "a\nB2\nc\nd\ne\n", ["left", "base", "right"], true).unwrap();
        assert!(!clean);
        assert_eq!(merged, "a\n<<<<<<< left\nB1\n||||||| base\nb\n=======\nB2\n>>>>>>> right\nc\nd\ne\n");
        let (merged, _) = merge_texts(base, "a\nB1\nc\nd\ne\n", "a\nB2\nc\nd\ne\n", ["left", "base", "right"], false).unwrap();
        assert_eq!(merged, "a\n<<<<<<< left\nB1\n=======\nB2\n>>>>>>> right\nc\nd\ne\n");
    }
}
