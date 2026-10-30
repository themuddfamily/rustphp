//! Native PHP source corpus contracts. No PHP interpreter or external oracle.
use std::{
    io::Read,
    path::{Path, PathBuf},
};
const MAX_FILES: usize = 4096;
// Shared with scripts/quality.py, including non-source and symlink entries.
const MAX_ENTRIES: usize = 50_000;
const MAX_FILE: usize = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 64 * 1024 * 1024;
fn collect(root: &Path, files: &mut Vec<PathBuf>, depth: usize, entries: &mut usize) {
    assert!(depth <= 32, "corpus directory depth exceeds 32");
    for item in std::fs::read_dir(root).expect("read corpus root") {
        *entries = entries
            .checked_add(1)
            .filter(|n| *n <= MAX_ENTRIES)
            .expect("declared corpus exceeds 50000 directory entries; split into explicit batches");
        let item = item.unwrap();
        let kind = item.file_type().unwrap();
        if kind.is_symlink() {
            continue;
        }
        let path = item.path();
        if kind.is_dir() {
            collect(&path, files, depth + 1, entries)
        } else if kind.is_file()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| matches!(s, "php" | "phtml" | "inc"))
        {
            assert!(
                files.len() < MAX_FILES,
                "declared corpus exceeds 4096 source files; split into explicit batches"
            );
            files.push(path);
        }
    }
}
fn check(source: &str) {
    let parsed = rustphp_syntax::php::parse(source);
    assert_eq!(parsed.syntax_node().text().to_string(), source);
    assert!(parsed.errors().is_empty(), "{:?}", parsed.errors());
}
#[test]
fn original_native_php_sources_are_lossless_and_error_free() {
    for source in [
        include_str!("fixtures/php/models.php"),
        include_str!("fixtures/php/control.php"),
        include_str!("fixtures/php/anonymous.php"),
    ] {
        check(source)
    }
}
#[test]
fn original_unfinished_editor_source_remains_lossless() {
    let source = include_str!("../fuzz/corpus/php/incomplete.php");
    let parsed = rustphp_syntax::php::parse(source);
    assert_eq!(parsed.syntax_node().text().to_string(), source);
    assert!(!parsed.errors().is_empty());
}
#[test]
#[ignore = "requires explicit provisioned valid PHP source corpus roots"]
fn declared_valid_corpora_are_lossless_and_error_free() {
    let roots = std::env::var_os("RUSTPHP_VALID_CORPUS_DIRS")
        .expect("set valid .php/.phtml/.inc roots; no source is executed");
    let mut files = Vec::new();
    let mut entries = 0usize;
    for root in std::env::split_paths(&roots) {
        let metadata = std::fs::symlink_metadata(&root).expect("declared root exists");
        assert!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "root must be a regular directory"
        );
        let before = files.len();
        collect(&root, &mut files, 0, &mut entries);
        assert!(
            files.len() > before,
            "each root must contribute regular PHP sources"
        );
    }
    files.sort();
    files.dedup();
    assert!(!files.is_empty(), "empty corpus is not success");
    let mut total = 0usize;
    let mut failures = Vec::new();
    for path in &files {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .unwrap()
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)
            .unwrap();
        assert!(
            bytes.len() <= MAX_FILE,
            "oversize declared source {}",
            path.display()
        );
        total = total
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_TOTAL)
            .expect("declared corpus exceeds 64 MiB; split into explicit batches");
        let Ok(source) = std::str::from_utf8(&bytes) else {
            failures.push(format!(
                "{}: native UTF-8 corpus admission rejected binary/other encoding",
                path.display()
            ));
            continue;
        };
        let parsed = rustphp_syntax::php::parse(source);
        if parsed.syntax_node().text().to_string() != source || !parsed.errors().is_empty() {
            failures.push(format!("{}: {:?}", path.display(), parsed.errors()));
        }
    }
    assert!(
        failures.is_empty(),
        "{} / {} failed:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
}

#[test]
#[should_panic(expected = "declared corpus exceeds 50000 directory entries")]
fn non_php_entries_consume_the_global_discovery_budget() {
    // Two existing license files, neither a source candidate. The second entry
    // must fail the shared budget even though MAX_FILES has not been touched.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("php-corpus/conformance/licenses");
    let mut entries = MAX_ENTRIES - 1;
    let mut files = Vec::new();
    collect(&root, &mut files, 0, &mut entries);
}
