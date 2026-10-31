//! Parse-time measurement: builds one large PHP file (default 50 000 lines)
//! from a corpus directory, then times full parses and incremental
//! re-parses of single-character edits (and checks a sample of them against
//! full parses).
//!
//! Usage: `php_perf <corpus-dir> [lines]` (build with `--release`).
use std::time::{Duration, Instant};

use rustphp_syntax::php::reparse::{reparse_with_kind, ReparseKind};
use rustphp_syntax::{TextRange, TextSize};

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "php") {
            out.push(path);
        }
    }
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::PathBuf::from(&args[0]);
    let target_lines: usize = args.get(1).map_or(50_000, |a| a.parse().unwrap());
    let mut files = Vec::new();
    collect(&dir, &mut files);
    let mut text = String::from("<?php\n");
    for path in files {
        let Ok(src) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(body) = src.strip_prefix("<?php") else {
            continue;
        };
        if body.contains("?>")
            || body.contains("__halt_compiler")
            || !rustphp_syntax::php::parse(&src).ok()
        {
            continue;
        }
        text.push_str(body);
        text.push('\n');
        if text.lines().count() >= target_lines {
            break;
        }
    }
    let lines = text.lines().count();
    println!("file: {lines} lines, {:.2} MB", text.len() as f64 / 1e6);
    let full: Vec<Duration> = (0..9)
        .map(|_| {
            let start = Instant::now();
            let parse = rustphp_syntax::php::parse(&text);
            let took = start.elapsed();
            assert!(parse.ok(), "{:?}", &parse.errors()[..1]);
            took
        })
        .collect();
    println!(
        "full parse: median {:?} (min {:?})",
        median(full.clone()),
        full.iter().min().unwrap()
    );
    // Single-character edits inside function bodies.
    let mut parse = rustphp_syntax::php::parse(&text);
    let mut times = Vec::new();
    let mut kinds = std::collections::HashMap::new();
    let positions: Vec<usize> = text
        .match_indices("return ")
        .map(|(i, _)| i)
        .step_by(text.matches("return ").count().max(200) / 200)
        .collect();
    for (n, &pos) in positions.iter().enumerate() {
        let edit = TextRange::empty(TextSize::new(pos as u32));
        let mut new_text = text.clone();
        new_text.insert(pos, 'x');
        let start = Instant::now();
        let (new_parse, kind) = reparse_with_kind(&parse, &text, edit, "x", &new_text);
        times.push(start.elapsed());
        *kinds.entry(kind).or_insert(0usize) += 1;
        if n % 20 == 0 {
            let fresh = rustphp_syntax::php::parse(&new_text);
            assert_eq!(
                fresh.green(),
                new_parse.green(),
                "incremental != full at {pos}"
            );
            assert_eq!(fresh.errors(), new_parse.errors());
        }
        // Undo, incrementally as well.
        let undo = TextRange::new(TextSize::new(pos as u32), TextSize::new(pos as u32 + 1));
        let (back, _) = reparse_with_kind(&new_parse, &new_text, undo, "", &text);
        parse = back;
    }
    report("1-char edits in bodies", &times, &kinds);

    // Statement insertions between top-level declarations (file-level runs).
    let mut times = Vec::new();
    let mut kinds = std::collections::HashMap::new();
    let positions: Vec<usize> = text
        .match_indices("\nfunction ")
        .map(|(i, _)| i + 1)
        .step_by(text.matches("\nfunction ").count().max(100) / 100)
        .collect();
    let inserted = "$x = 1;\n";
    for (n, &pos) in positions.iter().enumerate() {
        let edit = TextRange::empty(TextSize::new(pos as u32));
        let mut new_text = text.clone();
        new_text.insert_str(pos, inserted);
        let start = Instant::now();
        let (new_parse, kind) = reparse_with_kind(&parse, &text, edit, inserted, &new_text);
        times.push(start.elapsed());
        *kinds.entry(kind).or_insert(0usize) += 1;
        if n % 10 == 0 {
            let fresh = rustphp_syntax::php::parse(&new_text);
            assert_eq!(
                fresh.green(),
                new_parse.green(),
                "incremental != full at {pos}"
            );
            assert_eq!(fresh.errors(), new_parse.errors());
        }
        let undo = TextRange::new(
            TextSize::new(pos as u32),
            TextSize::new((pos + inserted.len()) as u32),
        );
        let (back, _) = reparse_with_kind(&new_parse, &new_text, undo, "", &text);
        parse = back;
    }
    report("statement insertions at file level", &times, &kinds);
}

fn report(what: &str, times: &[Duration], kinds: &std::collections::HashMap<ReparseKind, usize>) {
    let count = |kind| kinds.get(&kind).copied().unwrap_or(0);
    println!(
        "incremental ({what}): median {:?}, max {:?}; block {}, file-run {}, full {} of {}",
        median(times.to_vec()),
        times.iter().max().unwrap(),
        count(ReparseKind::Block),
        count(ReparseKind::FileRun),
        count(ReparseKind::Full),
        times.len()
    );
}
