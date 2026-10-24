//! Corpus spot check of native PHP completion and Parameter Info: for a
//! sample of the member accesses (`$x->name`, `X::name`) in the analysed
//! files, deletes the member name, completes after the operator and checks
//! that the real name is offered; for a sample of calls, checks that
//! Parameter Info finds the callee inside the argument list. Reports hit
//! rates, panics and timing.
//!
//! Usage: `php_completion_corpus <analyse-dir> <index-root> [<stub-cache-dir>] [<every-nth>]`
//! (build with `--release`).
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustphp_core::TextSize;
use rustphp_index::php::{ParserScanner, PhpIndex, PhpIndexInput, PhpOrigin, PhpRoot};
use rustphp_semantic::php::completion::{complete, CompletionOptions};
use rustphp_semantic::php::db::IndexSource;
use rustphp_semantic::php::signature::signature_help;
use rustphp_semantic::php::PhpDb;
use rustphp_syntax::php::{tokenize, PhpTokenKind as T};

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

#[derive(Default)]
struct Tally {
    tried: usize,
    /// Some items were offered (the receiver type was known).
    offered: usize,
    hit: usize,
    time: Duration,
    worst: Duration,
}

impl Tally {
    fn report(&self, what: &str) {
        let pct = |n: usize| 100.0 * n as f64 / self.tried.max(1) as f64;
        println!(
            "{what}: {} tried, items offered {:.1}%, expected name offered {:.1}% ({:.1}% of offered), mean {:?}, worst {:?}",
            self.tried,
            pct(self.offered),
            pct(self.hit),
            100.0 * self.hit as f64 / self.offered.max(1) as f64,
            self.time / self.tried.max(1) as u32,
            self.worst
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let started = Instant::now();
    let mut analysed = Vec::new();
    walk(Path::new(&args[0]), &mut analysed);
    let mut roots = vec![PhpRoot {
        path: PathBuf::from(args.get(1).unwrap_or(&args[0])),
        origin: PhpOrigin::Project,
    }];
    if let Some(cache) = args.get(2).filter(|a| !a.is_empty()) {
        let dir = rustphp_index::php::stubs::materialize(Path::new(cache)).expect("stubs");
        roots.extend(rustphp_index::php::stubs::stub_roots(&dir));
    }
    let every: usize = args.get(3).and_then(|n| n.parse().ok()).unwrap_or(25);
    let (index, stats) = PhpIndex::build(
        &PhpIndexInput {
            roots,
            ..Default::default()
        },
        &ParserScanner,
        None,
    );
    println!(
        "index: {} files, {} symbols in {:?}",
        stats.files,
        stats.symbols,
        started.elapsed()
    );
    let db = PhpDb::new(Arc::new(IndexSource {
        index: Arc::new(index),
        filter: Default::default(),
    }));
    let options = CompletionOptions {
        second_press: true,
        ..Default::default()
    };
    let (mut arrow, mut colons, mut params) =
        (Tally::default(), Tally::default(), Tally::default());
    let mut panics = 0;
    let mut seen = 0usize;
    let started = Instant::now();
    for path in &analysed {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let (tokens, _) = tokenize(&text);
        for w in tokens.windows(2) {
            let (op, name) = (&w[0], &w[1]);
            let member = matches!(
                op.kind,
                T::ObjectOperator | T::NullsafeObjectOperator | T::DoubleColon
            ) && name.kind == T::String;
            let call = op.kind == T::String && name.kind == T::LParen;
            if !member && !call {
                continue;
            }
            seen += 1;
            if !seen.is_multiple_of(every) {
                continue;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if member {
                    let at = usize::from(name.range.start());
                    let end = usize::from(name.range.end());
                    let expected = &text[at..end];
                    let edited = format!("{}{}", &text[..at], &text[end..]);
                    let t0 = Instant::now();
                    let c = complete(&db, path, &edited, at, &options);
                    let elapsed = t0.elapsed();
                    let tally = if op.kind == T::DoubleColon {
                        &mut colons
                    } else {
                        &mut arrow
                    };
                    tally.tried += 1;
                    tally.time += elapsed;
                    tally.worst = tally.worst.max(elapsed);
                    if !c.items.is_empty() {
                        tally.offered += 1;
                    }
                    if c.items.iter().any(|i| {
                        i.label
                            .trim_start_matches('$')
                            .eq_ignore_ascii_case(expected)
                    }) {
                        tally.hit += 1;
                    }
                } else {
                    let at = usize::from(name.range.end());
                    db.set_overlay(path.clone(), &text);
                    let t0 = Instant::now();
                    let h = signature_help(&db, path, TextSize::new(at as u32));
                    let elapsed = t0.elapsed();
                    params.tried += 1;
                    params.time += elapsed;
                    params.worst = params.worst.max(elapsed);
                    if h.is_some() {
                        params.offered += 1;
                        params.hit += 1;
                    }
                }
            }));
            if result.is_err() {
                panics += 1;
                eprintln!("panic in {}", path.display());
            }
        }
        db.remove_overlay(path);
    }
    println!(
        "{} files, {} candidate positions (every {every}th sampled), {panics} panics, {:?}",
        analysed.len(),
        seen,
        started.elapsed()
    );
    arrow.report("completion after ->");
    colons.report("completion after ::");
    params.report("parameter info in (");
}
