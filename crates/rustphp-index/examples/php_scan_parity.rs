//! Compares the token-based and the parser-based PHP declaration scanners
//! over a corpus: `php_scan_parity <dirs…>` (build with `--release`).
use rustphp_index::php::{parse_scan, scan};
use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|e| e == "php") {
            out.push(p);
        }
    }
}

fn main() {
    let mut files = Vec::new();
    for dir in std::env::args().skip(1) {
        walk(Path::new(&dir), &mut files);
    }
    let (mut same, mut differ, mut shown) = (0, 0, 0);
    let (mut t_tokens, mut t_parser) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        let start = std::time::Instant::now();
        let a = scan(&src);
        t_tokens += start.elapsed();
        let start = std::time::Instant::now();
        let b = parse_scan(&src);
        t_parser += start.elapsed();
        if a == b {
            same += 1;
            continue;
        }
        differ += 1;
        if shown < 15 {
            shown += 1;
            let only_a: Vec<_> = a
                .symbols
                .iter()
                .filter(|s| !b.symbols.contains(s))
                .take(3)
                .collect();
            let only_b: Vec<_> = b
                .symbols
                .iter()
                .filter(|s| !a.symbols.contains(s))
                .take(3)
                .collect();
            println!(
                "DIFF {}\n  tokens only: {only_a:?}\n  parser only: {only_b:?}",
                path.display()
            );
            if only_a.is_empty() && only_b.is_empty() {
                println!(
                    "  (order or namespaces: {:?} vs {:?})",
                    a.namespaces, b.namespaces
                );
            }
        }
    }
    println!("files: {}, identical: {same}, different: {differ}; token scanner {t_tokens:?}, parser scanner {t_parser:?}", files.len());
}
