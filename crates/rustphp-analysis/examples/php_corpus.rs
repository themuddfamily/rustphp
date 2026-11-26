//! PHP quality corpus runner (roadmap "PHP quality corpus", "Performance"):
//! indexes each corpus root (cold and warm), then over its PHP files runs
//! the parser, type inference (member receivers resolved to a type), the
//! native inspections and the PSR-12 formatter (idempotence and the
//! structural safety check), and writes a Markdown summary.
//!
//! ```text
//! cg run -p rustphp-analysis --features dev-examples --example php_corpus -- \
//!     --corpus laravel+symfony=/path/frameworks --corpus wordpress=/path/wordpress \
//!     --cache /tmp/…/cache --out qa/php-corpus/REPORT.md [--limit N] \
//!     [--inspections default|all]
//! ```
//!
//! Inspection problems are counted under the "rustphp default" profile
//! (`registry::enabled_by_default`), so reports stay comparable across
//! runs as opt-in inspections are added; `--inspections all` counts every
//! registered inspection.
//!
//! Work is spread over the Rayon pool (`RAYON_NUM_THREADS` caps it).
//! `RUSTPHP_CORPUS_TRACE=1` prints a `start`/`done` line per file (phase
//! times and peak RSS) to locate a file that hangs or explodes, and
//! `--only <substring>` restricts the checked files to matching paths
//! (the `--limit` sample is taken after the filter).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rayon::prelude::*;
use rustphp_analysis::php::project::ProjectIndex;
use rustphp_analysis::php::registry;
use rustphp_index::php::PhpOrigin;
use rustphp_semantic::php::query::unit_at;
use rustphp_semantic::php::PhpType;
use rustphp_settings::php_style::PhpStyle;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};

#[derive(Default)]
struct Stats {
    files: usize,
    bytes: usize,
    lines: usize,
    parse_errors: usize,
    receivers: usize,
    receivers_typed: usize,
    problems: BTreeMap<String, usize>,
    /// Problems of inspections the "rustphp default" profile disables,
    /// dropped unless `--inspections all` (counted for the report).
    problems_opt_in: usize,
    format_changed: usize,
    format_unchanged: usize,
    format_refused: usize,
    format_unsafe: usize,
    format_unstable: usize,
    unsafe_examples: Vec<String>,
    /// Problems printed for `RUSTPHP_CORPUS_SHOW`.
    shown: usize,
    parse_time: Duration,
    infer_time: Duration,
    inspect_time: Duration,
    format_time: Duration,
}

struct Corpus {
    name: String,
    root: PathBuf,
    stats: Stats,
    files_indexed: usize,
    index_cold: Duration,
    index_warm: Duration,
    peak_rss_kb: u64,
}

fn peak_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

fn known(ty: &PhpType) -> bool {
    !matches!(ty, PhpType::Mixed) && !ty.class_names().is_empty()
}

/// Which registered inspections count as problems.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspections {
    /// The "rustphp default" profile: opt-in inspections are dropped.
    Default,
    /// Every registered inspection.
    All,
}

impl Inspections {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    fn counts(self, code: &str) -> bool {
        self == Self::All || registry::enabled_by_default(code)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Default => {
                "rustphp default (opt-in inspections excluded; `--inspections all` counts them)"
            }
            Self::All => "all registered inspections (`--inspections all`)",
        }
    }
}

/// Receivers of `->` / `?->` member accesses inside a function-like body.
fn receivers(node: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    node.descendants()
        .filter(|n| {
            matches!(
                n.kind().node(),
                Some(
                    N::MethodCall
                        | N::NullsafeMethodCall
                        | N::PropertyFetch
                        | N::NullsafePropertyFetch
                )
            )
        })
        .filter_map(|n| n.first_child())
        .collect()
}

fn run_file(
    project: &ProjectIndex,
    db: &rustphp_semantic::php::PhpDb,
    style: &PhpStyle,
    inspections: Inspections,
    path: &Path,
    stats: &Mutex<Stats>,
) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let trace = std::env::var_os("RUSTPHP_CORPUS_TRACE").is_some();
    if trace {
        eprintln!("start {}", path.display());
    }
    let started = Instant::now();
    let parse = rustphp_syntax::php::parse(&text);
    let parse_time = started.elapsed();
    let ok = parse.ok();
    let root = parse.syntax_node();
    // Type inference: every member receiver of every function body.
    let started = Instant::now();
    let (mut total, mut typed) = (0, 0);
    if ok {
        for func in root
            .descendants()
            .filter(|n| matches!(n.kind().node(), Some(N::FunctionDecl | N::MethodDecl)))
        {
            let Some(body) = func.children().find(|c| c.kind().node() == Some(N::Block)) else {
                continue;
            };
            let unit = unit_at(db, path, &root, body.text_range().start());
            for receiver in receivers(&body) {
                total += 1;
                if unit.types.type_of(&receiver).is_some_and(known) {
                    typed += 1;
                }
            }
        }
    }
    let infer_time = started.elapsed();
    let started = Instant::now();
    let problems = if ok {
        rustphp_analysis::php::inspect(db, path)
    } else {
        Vec::new()
    };
    let inspect_time = started.elapsed();
    let started = Instant::now();
    let formatted = rustphp_format::php::format_php(&text, style);
    let stable = match &formatted {
        Ok(once) => rustphp_format::php::format_php(once, style)
            .ok()
            .map(|twice| twice == *once),
        Err(_) => None,
    };
    let format_time = started.elapsed();
    if trace {
        eprintln!(
            "done {} parse {:.2}s infer {:.2}s inspect {:.2}s format {:.2}s rss {} MB",
            path.display(),
            parse_time.as_secs_f64(),
            infer_time.as_secs_f64(),
            inspect_time.as_secs_f64(),
            format_time.as_secs_f64(),
            peak_rss_kb() / 1024
        );
    }
    let _ = project;
    let mut s = stats.lock().unwrap();
    s.files += 1;
    s.bytes += text.len();
    s.lines += text.lines().count();
    s.parse_errors += usize::from(!ok);
    s.receivers += total;
    s.receivers_typed += typed;
    let show = std::env::var("RUSTPHP_CORPUS_SHOW").ok();
    for p in &problems {
        if !inspections.counts(p.diagnostic.code.as_str()) {
            s.problems_opt_in += 1;
            continue;
        }
        *s.problems.entry(p.diagnostic.code.to_string()).or_default() += 1;
        if show.as_deref() == Some(p.diagnostic.code.as_str()) && s.shown < 60 {
            s.shown += 1;
            let end = usize::from(p.diagnostic.range.start()).min(text.len());
            let line = text.as_bytes()[..end]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
                + 1;
            eprintln!("{}:{line}: {}", path.display(), p.diagnostic.message);
        }
    }
    match formatted {
        Ok(once) => {
            if once == text {
                s.format_unchanged += 1;
            } else {
                s.format_changed += 1;
            }
            if stable == Some(false) {
                s.format_unstable += 1;
            }
        }
        Err(rustphp_format::php::PhpFormatError::Syntax { .. }) => s.format_refused += 1,
        Err(rustphp_format::php::PhpFormatError::Unsafe(e)) => {
            s.format_unsafe += 1;
            if s.unsafe_examples.len() < 5 {
                s.unsafe_examples.push(format!("{}: {e}", path.display()));
            }
        }
    }
    s.parse_time += parse_time;
    s.infer_time += infer_time;
    s.inspect_time += inspect_time;
    s.format_time += format_time;
}

fn run_corpus(
    name: &str,
    root: &Path,
    cache: &Path,
    limit: usize,
    inspections: Inspections,
    only: Option<&str>,
) -> Corpus {
    let cache = cache.join(name);
    let _ = std::fs::remove_dir_all(&cache);
    let started = Instant::now();
    let cold = ProjectIndex::build(root, Some(&cache), None);
    let index_cold = started.elapsed();
    drop(cold);
    let started = Instant::now();
    let project = ProjectIndex::build(root, Some(&cache), None);
    let index_warm = started.elapsed();
    let db = project.db();
    let mut files: Vec<PathBuf> = project
        .index
        .files()
        .iter()
        .filter(|f| matches!(f.origin, PhpOrigin::Project | PhpOrigin::Vendor(_)))
        .filter(|f| f.path.extension().is_some_and(|e| e == "php"))
        .map(|f| f.path.clone())
        .collect();
    files.sort();
    if let Some(only) = only {
        files.retain(|f| f.to_string_lossy().contains(only));
    }
    if files.len() > limit {
        // An even sample across the corpus.
        let step = files.len().div_ceil(limit);
        files = files.into_iter().step_by(step).collect();
    }
    let style = PhpStyle::preset("PSR-12").expect("preset");
    let stats = Mutex::new(Stats::default());
    files
        .par_iter()
        .for_each(|path| run_file(&project, &db, &style, inspections, path, &stats));
    Corpus {
        name: name.into(),
        root: root.into(),
        stats: stats.into_inner().unwrap(),
        files_indexed: project.index.files().len(),
        index_cold,
        index_warm,
        peak_rss_kb: peak_rss_kb(),
    }
}

fn pct(a: usize, b: usize) -> String {
    if b == 0 {
        "–".into()
    } else {
        format!("{:.1}%", 100.0 * a as f64 / b as f64)
    }
}

fn report(corpora: &[Corpus], threads: usize, inspections: Inspections) -> String {
    let mut out = String::from("# PHP quality corpus report\n\n");
    out.push_str(&format!(
        "Generated by `crates/rustphp-analysis/examples/php_corpus.rs` (`RAYON_NUM_THREADS`={threads}, dev profile). Times are CPU-summed per phase over the worker threads; index times are wall-clock.\n\nInspection profile: {}.\n\n",
        inspections.label()
    ));
    out.push_str("| Corpus | Files indexed | Files checked | Lines | Parse OK | Receivers typed | Problems | Format: idempotent | Format: unsafe / refused | Index cold | Index warm | Peak RSS |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n");
    for c in corpora {
        let s = &c.stats;
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} / {} | {:.1} s | {:.1} s | {} MB |\n",
            c.name,
            c.files_indexed,
            s.files,
            s.lines,
            pct(s.files - s.parse_errors, s.files),
            pct(s.receivers_typed, s.receivers),
            s.problems.values().sum::<usize>(),
            pct(
                s.files - s.format_unstable - s.format_unsafe - s.format_refused,
                s.files - s.format_refused
            ),
            s.format_unsafe,
            s.format_refused,
            c.index_cold.as_secs_f64(),
            c.index_warm.as_secs_f64(),
            c.peak_rss_kb / 1024,
        ));
    }
    for c in corpora {
        let s = &c.stats;
        out.push_str(&format!(
            "\n## {}\n\nRoot: `{}`\n\n",
            c.name,
            c.root.display()
        ));
        out.push_str(&format!(
            "- Phase times (summed): parse {:.1} s, inference {:.1} s, inspections {:.1} s, formatter {:.1} s\n",
            s.parse_time.as_secs_f64(),
            s.infer_time.as_secs_f64(),
            s.inspect_time.as_secs_f64(),
            s.format_time.as_secs_f64()
        ));
        out.push_str(&format!(
            "- Member receivers with a known class type: {} of {} ({})\n- Formatter (PSR-12): {} reformatted, {} already formatted, {} refused (syntax), {} unsafe, {} not idempotent\n",
            s.receivers_typed,
            s.receivers,
            pct(s.receivers_typed, s.receivers),
            s.format_changed,
            s.format_unchanged,
            s.format_refused,
            s.format_unsafe,
            s.format_unstable
        ));
        for e in &s.unsafe_examples {
            out.push_str(&format!("  - unsafe: `{e}`\n"));
        }
        if inspections == Inspections::Default {
            out.push_str(&format!(
                "- Inspection problems: {} counted, {} of opt-in inspections not counted\n",
                s.problems.values().sum::<usize>(),
                s.problems_opt_in
            ));
        }
        let mut top: Vec<(&String, &usize)> = s.problems.iter().collect();
        top.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        out.push_str("\nInspection problems by inspection:\n\n| Inspection | Count |\n|---|---|\n");
        for (code, count) in top.iter().take(40) {
            out.push_str(&format!("| {code} | {count} |\n"));
        }
    }
    out
}

fn main() {
    let mut corpora = Vec::new();
    let mut out = PathBuf::from("qa/php-corpus/REPORT.md");
    let mut cache = std::env::temp_dir().join("rustphp-php-corpus-cache");
    let mut limit = usize::MAX;
    let mut inspections = Inspections::Default;
    let mut only: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--corpus" => {
                let spec = args.next().expect("--corpus name=path");
                let (name, path) = spec.split_once('=').expect("--corpus name=path");
                corpora.push((name.to_string(), PathBuf::from(path)));
            }
            "--out" => out = PathBuf::from(args.next().expect("--out file")),
            "--cache" => cache = PathBuf::from(args.next().expect("--cache dir")),
            "--limit" => limit = args.next().and_then(|v| v.parse().ok()).expect("--limit N"),
            "--only" => only = Some(args.next().expect("--only path-substring")),
            "--inspections" => {
                inspections = args
                    .next()
                    .and_then(|v| Inspections::parse(&v))
                    .expect("--inspections default|all")
            }
            other => panic!("unknown argument {other}"),
        }
    }
    let threads = rayon::current_num_threads();
    let mut results = Vec::new();
    for (name, root) in corpora {
        if !root.is_dir() {
            eprintln!("skipping {name}: {} is not a folder", root.display());
            continue;
        }
        eprintln!("corpus {name}…");
        let c = run_corpus(&name, &root, &cache, limit, inspections, only.as_deref());
        eprintln!(
            "  {} files checked in {:.1} s index cold / {:.1} s warm",
            c.stats.files,
            c.index_cold.as_secs_f64(),
            c.index_warm.as_secs_f64()
        );
        results.push(c);
    }
    let text = report(&results, threads, inspections);
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&out, &text).expect("write the report");
    print!("{text}");
}
