//! Completion and inlay-hint latency on the performance driver's 5,000-line
//! top-level script (qa/performance `active_document`), the case behind the
//! "Performance targets" typing/completion gates.
//!
//! ```text
//! cargo run --release -p rustphp-semantic --features dev-examples --example php_script_completion -- [samples]
//! ```
use rustphp_semantic::php::{
    completion::{complete, CompletionOptions},
    hints::{inlay_hints, HintOptions},
    MemorySource, PhpDb,
};
use std::{path::Path, sync::Arc, time::Instant};

fn main() {
    let samples: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(25);
    let lines: usize = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(4998);
    let mut text = String::from("<?php\n");
    for i in 0..lines {
        text.push_str(&format!("$value_{i:04} = {i};\n"));
    }
    text.push_str(&format!(
        "$result = $value_{:04};\n",
        lines.saturating_sub(1)
    ));
    let path = Path::new("/project/active.php");
    let source = Arc::new(MemorySource::new());
    source.insert(path, &text);
    let db = PhpDb::new(source);
    let options = CompletionOptions {
        explicit: true,
        ..CompletionOptions::default()
    };
    let mut times = Vec::new();
    for sample in 0..=samples {
        // As the driver: Ctrl+Space at the end, then `x` + Backspace.
        let edited = if sample % 2 == 1 {
            format!("{text}x")
        } else {
            text.clone()
        };
        let offset = edited.len();
        let started = Instant::now();
        let result = complete(&db, path, &edited, offset, &options);
        let elapsed = started.elapsed();
        if sample > 0 {
            times.push(elapsed);
        }
        if sample == 0 {
            println!("first: {elapsed:?} ({} items)", result.items.len());
        }
    }
    times.sort();
    println!(
        "completion p50 {:?} p95 {:?}",
        times[times.len() / 2],
        times[times.len() * 95 / 100]
    );
    let mut hint_times = Vec::new();
    for sample in 0..samples {
        let edited = if sample % 2 == 1 {
            format!("{text}x")
        } else {
            text.clone()
        };
        db.set_overlay(path, &edited);
        let started = Instant::now();
        let hints = inlay_hints(
            &db,
            path,
            HintOptions {
                parameters: true,
                types: true,
            },
        );
        hint_times.push(started.elapsed());
        if sample == 0 {
            println!("hints: {}", hints.len());
        }
    }
    hint_times.sort();
    println!(
        "hints p50 {:?} p95 {:?}",
        hint_times[hint_times.len() / 2],
        hint_times[hint_times.len() * 95 / 100]
    );
}
