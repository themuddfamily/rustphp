//! Laravel project performance probe (roadmap "Performance" and
//! "Performance targets"): indexes a Laravel app with its vendor directory
//! cold (empty cache) and warm (persisted cache), then measures completion
//! latency through the semantic engine the IDE's completion worker uses,
//! with the IDE's Laravel extensions (Eloquent, container metadata, Pest,
//! framework plugins) installed.
//!
//! ```text
//! cargo run --release -p rustphp-analysis --features dev-examples --example php_laravel_latency -- \
//!     --root ~/.local/share/rustphp-tools/laravel-app --cache "$TMPDIR/latency-cache" \
//!     [--samples 30] [--json out.json]
//! ```
//!
//! Each scenario is completed once on a fresh database (the first popup after
//! opening the file, every lazily built model cold), then `--samples` more
//! times with the text edited between requests as typing does. The probe
//! file is an editor overlay; nothing is written into the project.
use rustphp_analysis::php::project::ProjectIndex;
use rustphp_semantic::php::{
    cms::frameworks::FrameworkPlugins,
    completion::{complete, CompletionOptions},
    laravel::{eloquent::Eloquent, meta::LaravelMeta},
    pest::Pest,
    PhpDb,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const PROBE: &str = r#"<?php

namespace App\Http\Controllers;

use App\Models\User;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Route;

class PerfProbeController extends Controller
{
    public function index(Request $request)
    {
        $this->/*this*/;
        $request->/*request*/;
        User::/*static*/;
        User::where('email', 'a@b.c')->/*builder*/;
        $user = User::first();
        $user->/*model*/;
        Route::/*facade*/;
        DB::table('users')->/*query*/;
        collect([1, 2])->/*collection*/;
        return response()->/*response*/;
    }
}
"#;

const SCENARIOS: [(&str, &str); 9] = [
    ("this", "$this->"),
    ("request", "$request->"),
    ("static", "User::"),
    ("builder", "User::where(...)->"),
    ("model", "$user->"),
    ("facade", "Route::"),
    ("query", "DB::table(...)->"),
    ("collection", "collect(...)->"),
    ("response", "response()->"),
];

fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn database(project: &ProjectIndex, root: &Path) -> PhpDb {
    let db = project.db();
    db.add_extension(Arc::new(Eloquent::new(root)));
    db.add_extension(Arc::new(LaravelMeta::load(root)));
    db.add_extension(Arc::new(Pest::new(root)));
    if let Some(plugins) = FrameworkPlugins::load(root) {
        db.add_extension(Arc::new(plugins));
    }
    db
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut root = PathBuf::from("/root/.local/share/rustphp-tools/laravel-app");
    let mut cache = std::env::temp_dir().join("rustphp-laravel-latency-cache");
    let mut samples = 30usize;
    let mut json_out: Option<PathBuf> = None;
    let mut file: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => root = PathBuf::from(args.next().expect("--root dir")),
            "--cache" => cache = PathBuf::from(args.next().expect("--cache dir")),
            "--samples" => samples = args.next().and_then(|v| v.parse().ok()).expect("N"),
            "--json" => json_out = Some(PathBuf::from(args.next().expect("--json file"))),
            // Also complete variables at the end of this project file.
            "--file" => file = Some(PathBuf::from(args.next().expect("--file path"))),
            other => panic!("unknown argument {other}"),
        }
    }
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();

    let started = Instant::now();
    let cold = ProjectIndex::build(&root, Some(&cache), None);
    let index_cold = started.elapsed();
    let files = cold.index.files().len();
    drop(cold);
    let started = Instant::now();
    let project = ProjectIndex::build(&root, Some(&cache), None);
    let index_warm = started.elapsed();
    let rss_after_index = rss_kb();
    eprintln!(
        "indexed {files} files: cold {:.1} s, warm {:.2} s (scanned {}), RSS {} MB",
        index_cold.as_secs_f64(),
        index_warm.as_secs_f64(),
        project.stats.scanned,
        rss_after_index / 1024
    );

    let probe = root.join("app/Http/Controllers/PerfProbeController.php");
    let options = CompletionOptions {
        explicit: true,
        ..CompletionOptions::default()
    };
    let mut results = Vec::new();
    for (marker, label) in SCENARIOS {
        let tag = format!("/*{marker}*/");
        let at = PROBE.find(&tag).expect("marker");
        let text = PROBE.replacen(&tag, "", 1);
        // First request on a fresh database: what the first popup costs.
        let db = database(&project, &root);
        let started = Instant::now();
        let first = complete(&db, &probe, &text, at, &options);
        let first_ms = ms(started.elapsed());
        let items = first.items.len();
        // Typing: each request sees a changed buffer (a growing comment
        // elsewhere in the file), as keystrokes before the popup do.
        let mut times = Vec::with_capacity(samples);
        for sample in 0..samples {
            let edited = format!("{text}// {}\n", "x".repeat(sample + 1));
            let started = Instant::now();
            let out = complete(&db, &probe, &edited, at, &options);
            times.push(ms(started.elapsed()));
            assert_eq!(out.items.len(), items, "{label}: stable result");
        }
        times.sort_by(|a, b| a.total_cmp(b));
        let (p50, p95, max) = (
            percentile(&times, 50.0),
            percentile(&times, 95.0),
            *times.last().unwrap_or(&0.0),
        );
        eprintln!(
            "{label:<22} items {items:>4}  first {first_ms:>8.1} ms  p50 {p50:>6.1} ms  p95 {p95:>6.1} ms  max {max:>6.1} ms"
        );
        results.push(serde_json::json!({
            "scenario": label, "items": items, "first_ms": first_ms,
            "p50_ms": p50, "p95_ms": p95, "max_ms": max, "samples": samples,
        }));
    }
    if let Some(file) = &file {
        let path = root.join(file);
        let base = std::fs::read_to_string(&path).expect("--file is readable");
        let db = database(&project, &root);
        let mut times = Vec::new();
        let mut items = 0;
        for sample in 0..=samples {
            let text = format!("{base}{}$", "\n".repeat(sample % 2));
            let started = Instant::now();
            let out = complete(&db, &path, &text, text.len(), &options);
            times.push(ms(started.elapsed()));
            items = out.items.len();
        }
        let first = times.remove(0);
        times.sort_by(|a, b| a.total_cmp(b));
        let label = format!("{} end: $", file.display());
        eprintln!(
            "{label:<22} items {items:>4}  first {first:>8.1} ms  p50 {:>6.1} ms  p95 {:>6.1} ms",
            percentile(&times, 50.0),
            percentile(&times, 95.0)
        );
        results.push(serde_json::json!({
            "scenario": label, "items": items, "first_ms": first,
            "p50_ms": percentile(&times, 50.0), "p95_ms": percentile(&times, 95.0),
            "max_ms": times.last().copied().unwrap_or(0.0), "samples": samples,
        }));
    }
    let summary = serde_json::json!({
        "schema": 1,
        "root": root,
        "files_indexed": files,
        "index_cold_s": index_cold.as_secs_f64(),
        "index_warm_s": index_warm.as_secs_f64(),
        "rss_after_index_mb": rss_after_index / 1024,
        "peak_rss_mb": peak_rss_kb() / 1024,
        "threads": rayon::current_num_threads(),
        "completion": results,
    });
    eprintln!("peak RSS {} MB", peak_rss_kb() / 1024);
    let text = serde_json::to_string_pretty(&summary).unwrap();
    if let Some(path) = json_out {
        std::fs::write(path, &text).unwrap();
    }
    println!("{text}");
}
