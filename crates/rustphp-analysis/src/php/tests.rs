//! Golden tests: each `tests/fixtures/php-inspections/<name>.php` is
//! inspected with the bundled rustphp-stubs available, and the problems are
//! compared with `<name>.expected` (`line:column Code: message`, one per
//! line; `RUSTPHP_UPDATE_GOLDEN=1` rewrites them). `clean.php` must have none.

use super::*;
use rustphp_semantic::php::MemorySource;
use std::path::PathBuf;
use std::sync::OnceLock;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/php-inspections")
}

/// The runtime stubs, parsed once.
fn stub_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let cache = std::env::temp_dir().join(format!(
            "rustphp-php-inspection-stubs-{}",
            std::process::id()
        ));
        rustphp_index::php::stubs::materialize(&cache).unwrap()
    })
}

fn db_with(files: &[(PathBuf, String)]) -> PhpDb {
    let source = MemorySource::new();
    for dir in ["Core", "standard", "SPL", "date", "pcre", "json"] {
        source.insert_dir(&stub_dir().join(dir));
    }
    for (path, text) in files {
        source.insert(path.clone(), text);
    }
    PhpDb::new(Arc::new(source))
}

fn render(text: &str, problems: &[Problem]) -> String {
    let mut out = String::new();
    for p in problems {
        let start = usize::from(p.diagnostic.range.start());
        let line = text[..start].matches('\n').count() + 1;
        let column = start - text[..start].rfind('\n').map_or(0, |i| i + 1) + 1;
        let fix = p
            .fixes
            .first()
            .map(|f| format!(" [fix: {}]", f.title))
            .unwrap_or_default();
        out.push_str(&format!(
            "{line}:{column} {}: {}{fix}\n",
            p.diagnostic.code, p.diagnostic.message
        ));
    }
    out
}

#[test]
fn golden_fixtures() {
    let mut names: Vec<PathBuf> = std::fs::read_dir(fixtures())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "php"))
        .collect();
    names.sort();
    let update = std::env::var_os("RUSTPHP_UPDATE_GOLDEN").is_some();
    let mut failures = Vec::new();
    for path in names {
        let text = std::fs::read_to_string(&path).unwrap();
        let virtual_path = PathBuf::from(format!(
            "/project/{}",
            path.file_name().unwrap().to_string_lossy()
        ));
        let db = db_with(&[(virtual_path.clone(), text.clone())]);
        let problems = inspect(&db, &virtual_path);
        let actual = render(&text, &problems);
        let expected_path = path.with_extension("expected");
        if update {
            std::fs::write(&expected_path, &actual).unwrap();
            continue;
        }
        let expected = std::fs::read_to_string(&expected_path).unwrap_or_default();
        if actual != expected {
            failures.push(format!(
                "{}:\n--- expected\n{expected}--- actual\n{actual}",
                path.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_php_inspection_is_registered_with_a_description() {
    let ids: HashSet<&str> = PHP_REGISTRY.iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), PHP_REGISTRY.len(), "unique ids");
    for entry in PHP_REGISTRY {
        assert!(entry.description_html.starts_with("<p>"), "{}", entry.id);
        assert!(entry.group.starts_with("PHP|"), "{}", entry.id);
        assert!(
            crate::inspections::infrastructure::inspection(entry.id).is_some(),
            "{}",
            entry.id
        );
    }
    let presets = profile_presets();
    assert_eq!(presets[0].name, "rustphp default");
    assert!(!presets[0].inspections[LOOSE_COMPARISON].enabled);
    assert_eq!(
        presets[1].inspections[UNDEFINED_CLASS].severity.as_deref(),
        Some("Error")
    );
}

#[test]
fn quick_fixes_apply_cleanly() {
    let text = "<?php\nnamespace A;\n\nuse B\\Unused;\n\nfunction f(int $a): bool\n{\n    return $a == 1;\n}\n";
    let path = PathBuf::from("/project/fix.php");
    let db = db_with(&[(path.clone(), text.to_string())]);
    let problems = inspect(&db, &path);
    let apply = |code: &str| {
        let fix = problems
            .iter()
            .find(|p| p.diagnostic.code == code)
            .and_then(|p| p.fixes.first())
            .unwrap();
        rustphp_semantic::edit_helpers::apply_edits(text, &fix.edits)
    };
    assert_eq!(
        apply(UNUSED_IMPORT),
        "<?php\nnamespace A;\n\n\nfunction f(int $a): bool\n{\n    return $a == 1;\n}\n"
    );
    assert!(apply(LOOSE_COMPARISON).contains("$a === 1"));
}

/// Counts per inspection over a Composer corpus (laravel/framework and
/// symfony/symfony with their dependencies), for the false-positive budget:
/// `RUSTPHP_PHP_CORPUS=/tmp/rustpy-work/tmp/phpcorpus/frameworks cargo test -p rustphp-analysis php_corpus -- --ignored --nocapture`
#[test]
#[ignore = "needs a Composer corpus (RUSTPHP_PHP_CORPUS)"]
fn php_corpus_counts() {
    use rustphp_index::php::{
        stubs, PhpIndex, PhpIndexFilter, PhpIndexInput, PhpOrigin, PhpRoot, TokenScanner,
    };
    let root = PathBuf::from(std::env::var_os("RUSTPHP_PHP_CORPUS").unwrap());
    let started = std::time::Instant::now();
    let mut roots = vec![PhpRoot {
        path: root.join("vendor"),
        origin: PhpOrigin::Project,
    }];
    roots.extend(stubs::stub_roots(stub_dir()));
    let (index, stats) = PhpIndex::build(
        &PhpIndexInput {
            roots,
            ..Default::default()
        },
        &TokenScanner,
        None,
    );
    eprintln!("index: {} files in {:?}", stats.files, started.elapsed());
    let source = rustphp_semantic::php::db::IndexSource {
        index: Arc::new(index),
        filter: PhpIndexFilter {
            extensions: None,
            language_level: Some((8, 4)),
        },
    };
    let db = PhpDb::new(Arc::new(source));
    let targets: Vec<PathBuf> = ["vendor/laravel/framework/src", "vendor/symfony/symfony/src"]
        .iter()
        .flat_map(|dir| {
            let mut files = Vec::new();
            let mut stack = vec![root.join(dir)];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    let text = p.to_string_lossy();
                    if text.contains("/Tests/")
                        || text.contains("/Fixtures/")
                        || text.contains("/Resources/stubs")
                    {
                        continue;
                    }
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "php") {
                        files.push(p);
                    }
                }
            }
            files
        })
        .collect();
    let samples: usize = std::env::var("RUSTPHP_PHP_CORPUS_SAMPLES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let started = std::time::Instant::now();
    let mut counts: std::collections::BTreeMap<String, (usize, usize, Vec<String>)> =
        Default::default();
    for path in &targets {
        let laravel = path.to_string_lossy().contains("laravel");
        for p in inspect(&db, path) {
            let entry = counts.entry(p.diagnostic.code.to_string()).or_default();
            if laravel {
                entry.0 += 1
            } else {
                entry.1 += 1
            }
            if entry.2.len() < samples {
                let text = std::fs::read_to_string(path).unwrap_or_default();
                let line = text[..usize::from(p.diagnostic.range.start()).min(text.len())]
                    .matches('\n')
                    .count()
                    + 1;
                entry.2.push(format!(
                    "{}:{line} {}",
                    path.strip_prefix(&root).unwrap_or(path).display(),
                    p.diagnostic.message
                ));
            }
        }
    }
    eprintln!(
        "inspected {} files in {:?}",
        targets.len(),
        started.elapsed()
    );
    eprintln!("{:<45} {:>8} {:>8}", "inspection", "laravel", "symfony");
    for (code, (laravel, symfony, samples)) in &counts {
        eprintln!("{code:<45} {laravel:>8} {symfony:>8}");
        for s in samples {
            eprintln!("    {s}");
        }
    }
}
