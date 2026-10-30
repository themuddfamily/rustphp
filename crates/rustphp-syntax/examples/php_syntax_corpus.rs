//! Dev tool: parse a PHP corpus with the native parser and report syntax
//! errors, round-trip failures and timing.
//!
//! Usage: `php_syntax_corpus [--errors N] [--list FILE] [--skip-invalid FILE] <dirs-or-files…>`
//!
//! * directories are walked for `*.php` / `*.phpt`-extracted files;
//! * `--list FILE` reads one path per line;
//! * `--skip-invalid FILE` lists paths `php -l` rejects (they are parsed and
//!   round-tripped but their errors are not counted as false errors).
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let path = e.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|x| x == "php") {
            out.push(path);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut files = Vec::new();
    let mut show = 20usize;
    let mut invalid: HashSet<PathBuf> = HashSet::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--errors" => {
                show = args[i + 1].parse().unwrap();
                i += 1;
            }
            "--list" => {
                let text = std::fs::read_to_string(&args[i + 1]).unwrap();
                files.extend(text.lines().filter(|l| !l.is_empty()).map(PathBuf::from));
                i += 1;
            }
            "--skip-invalid" => {
                let text = std::fs::read_to_string(&args[i + 1]).unwrap();
                invalid.extend(text.lines().filter(|l| !l.is_empty()).map(PathBuf::from));
                i += 1;
            }
            path => {
                let path = PathBuf::from(path);
                if path.is_dir() {
                    walk(&path, &mut files);
                } else {
                    files.push(path);
                }
            }
        }
        i += 1;
    }
    let mut total = Duration::ZERO;
    let mut bytes = 0usize;
    let (mut with_errors, mut lossy, mut shown, mut skipped) = (0, 0, 0, 0);
    let mut slowest: Vec<(Duration, PathBuf)> = Vec::new();
    for path in &files {
        let Ok(raw) = std::fs::read(path) else {
            continue;
        };
        let src = String::from_utf8_lossy(&raw).into_owned();
        bytes += src.len();
        let start = Instant::now();
        let parse = rustphp_syntax::php::parse(&src);
        let took = start.elapsed();
        total += took;
        slowest.push((took, path.clone()));
        if parse.syntax_node().text() != src.as_str() {
            lossy += 1;
            println!("LOSSY {}", path.display());
        }
        if parse.errors().is_empty() {
            continue;
        }
        if invalid.contains(path) {
            skipped += 1;
            continue;
        }
        with_errors += 1;
        for e in parse.errors().iter().take(3) {
            if shown >= show {
                break;
            }
            shown += 1;
            let start: usize = e.range.start().into();
            let line = src[..start].matches('\n').count() + 1;
            let line_start = src[..start].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let line_text = src[line_start..].lines().next().unwrap_or("");
            println!(
                "{}:{line}:{}: {}\n    {}",
                path.display(),
                start - line_start + 1,
                e.message,
                line_text.trim_end()
            );
        }
    }
    slowest.sort();
    for (took, path) in slowest.iter().rev().take(3) {
        println!("slow: {took:?} {}", path.display());
    }
    println!(
        "files: {}, with errors: {with_errors} (+{skipped} known invalid), lossy: {lossy}, \
         {:.1} MB in {total:?} ({:.1} MB/s)",
        files.len(),
        bytes as f64 / 1e6,
        bytes as f64 / 1e6 / total.as_secs_f64().max(1e-9)
    );
}
