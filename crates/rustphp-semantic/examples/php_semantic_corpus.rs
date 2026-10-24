//! Corpus sanity check of the PHP semantic model: loads every `.php` file of
//! the given directories (e.g. a Composer `vendor` with laravel/framework,
//! plus the runtime stubs), analyses every function, method and file body,
//! and reports how many expressions got a known type, by kind, with timing.
//! A panic in a file is caught and counted.
//!
//! Usage: `php_semantic_corpus <analyse-dir> [<extra-source-dir>…]`
//! (build with `--release`).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use rustphp_semantic::php::infer::{Analyzer, Env};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::{MemorySource, PhpDb};
use rustphp_syntax::php::ast::{ClassLike, FunctionLike, PhpAstNode};
use rustphp_syntax::php::PhpNodeKind as N;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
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
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let started = Instant::now();
    let source = MemorySource::new();
    let mut analysed = Vec::new();
    walk(&args[0], &mut analysed);
    let mut all = analysed.clone();
    for extra in &args[1..] {
        walk(extra, &mut all);
    }
    for path in &all {
        if let Ok(text) = std::fs::read_to_string(path) {
            source.insert(path.clone(), &text);
        }
    }
    let load = started.elapsed();
    let db = PhpDb::new(Arc::new(source));
    let started = Instant::now();
    let mut by_kind: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
    let (mut units, mut panics) = (0usize, 0usize);
    for path in &analysed {
        let Some(parse) = db.parse(path) else { continue };
        let root = parse.syntax_node();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let model = db.file_model(path).unwrap_or_default();
            let mut stats: Vec<(&'static str, bool)> = Vec::new();
            let mut count = 0;
            let mut record = |out: &rustphp_semantic::php::infer::BodyTypes, root: &rustphp_syntax::php::PhpSyntaxNode| {
                for node in root.descendants() {
                    let Some(kind) = node.kind().node() else { continue };
                    let label = match kind {
                        N::Variable => "variable",
                        N::MethodCall | N::NullsafeMethodCall => "method call",
                        N::StaticCall => "static call",
                        N::FuncCall => "function call",
                        N::PropertyFetch | N::NullsafePropertyFetch => "property fetch",
                        N::NewExpr => "new",
                        N::ArrayDimFetch => "array access",
                        _ => continue,
                    };
                    if let Some(t) = out.type_of(&node) {
                        stats.push((label, t.is_known()));
                    }
                }
            };
            let mut top = Analyzer::new(&db, NameContext::at(&root, rustphp_syntax::TextSize::new(0)), None);
            top.statements(&root, Some(Env::default()));
            count += 1;
            // Only top-level expressions are counted here (bodies below).
            let top_types = top.out;
            for node in root.descendants() {
                let Some(func) = FunctionLike::cast(node.clone()) else { continue };
                if !matches!(func, FunctionLike::FunctionDecl(_) | FunctionLike::MethodDecl(_)) {
                    continue;
                }
                let names = NameContext::at(&root, node.text_range().start());
                let class = node.ancestors().find_map(ClassLike::cast).and_then(|c| {
                    let range = c.name()?.syntax().text_range();
                    model.classes.iter().find(|m| m.location.range == range).cloned()
                });
                let mut analyzer = Analyzer::new(&db, names, class);
                analyzer.function(&func, Env::default());
                count += 1;
                record(&analyzer.out, &node);
            }
            let _ = top_types;
            (stats, count)
        }));
        match result {
            Ok((stats, count)) => {
                units += count;
                for (label, known) in stats {
                    let e = by_kind.entry(label).or_default();
                    e.0 += 1;
                    if known {
                        e.1 += 1;
                    }
                }
            }
            Err(_) => {
                panics += 1;
                eprintln!("PANIC {}", path.display());
            }
        }
    }
    let took = started.elapsed();
    let (mut total, mut known) = (0, 0);
    println!("expressions with a known type, by kind:");
    for (label, (n, k)) in &by_kind {
        total += n;
        known += k;
        println!("  {label:15} {k:8} / {n:8} ({:.1}%)", 100.0 * *k as f64 / (*n).max(1) as f64);
    }
    println!(
        "files: {} analysed ({} loaded, {load:?}), units: {units}, panics: {panics}, \
         typed: {known}/{total} ({:.1}%), analysis: {took:?}",
        analysed.len(),
        all.len(),
        100.0 * known as f64 / total.max(1) as f64
    );
}
