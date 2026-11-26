//! FINAL PERFORMANCE GATE ONLY. Native PHP project workload, not a giant editor
//! document and not PHP execution. The final driver supplies CPU affinity,
//! niceness, two-worker limits, a nested TMPDIR and the whole-tree RSS watchdog.
use rayon::prelude::*;
use rustphp_analysis::php::{self, registry::UNDEFINED_VARIABLE};
use rustphp_index::php::{
    ParserScanner, PhpIndex, PhpIndexFilter, PhpIndexInput, PhpOrigin, PhpRoot,
};
use rustphp_semantic::php::{
    db::{IndexSource, NamespaceFiles, PhpSource, SymbolScope},
    PhpDb,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Instant,
};

const FILES: usize = 512; // Exceeds the native 257-entry parse-cache generation.
const WORKERS_PER_FILE: usize = 48;
const MARKER: &str = "RUSTPHP_PHP_MILLION ";
const MISSING: &str = "$missing_λ";

/// Resident set size of this process in MiB (Linux; 0 elsewhere).
fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        })
        .unwrap_or(0)
        / 1024
}

/// Real PHP declarations, typed calls, branches, loops and exception flow.
/// Physical lines are counted from the generated source, not extrapolated from
/// a tiny sample or padded with comments/blank lines.
fn file_source(part: usize) -> String {
    let mut source = format!("<?php\ndeclare(strict_types=1);\nnamespace Perf\\Part{part};\n");
    for worker in 0..WORKERS_PER_FILE {
        source.push_str(&format!(
            r#"final class Worker{worker}
{{
    private int $value;
    public function __construct(int $value)
    {{
        $this->value = $value;
    }}
    public function apply(array $values, bool $enabled): int
    {{
        $result = $this->value;
        foreach ($values as $item) {{
            if ($enabled && $item > 0) {{
                $result += $item;
            }} else {{
                $result -= $item;
            }}
        }}
        try {{
            if ($result < 0) {{
                throw new \RuntimeException('negative');
            }}
        }} catch (\RuntimeException $error) {{
            $result = 0;
        }} finally {{
            $result += 1;
        }}
        $result += match ($enabled) {{
            true => 2,
            false => 3,
        }};
        return $result;
    }}
    public function doubled(): int
    {{
        return $this->value * 2;
    }}
    public function label(): string
    {{
        return (string) $this->value;
    }}
}}
function evaluate{worker}(int $value): int
{{
    $worker = new Worker{worker}($value);
    $values = [$value, $worker->doubled(), 2];
    $result = $worker->apply($values, true);
    if ($worker->label() !== '') {{
        return $result;
    }}
    return 0;
}}
"#
        ));
    }
    source.push_str(&format!(
        "function bridge(): int {{ return (new \\Perf\\Part{}\\Worker0(2))->doubled(); }}\nfunction anchor(): int {{ return {MISSING}; }}\n",
        (part + 1) % FILES
    ));
    source
}

/// Records allocation liveness without retaining source strings in the probe.
/// Lookup is the real origin-aware native index; no synthetic MemorySource
/// retains every parsed declaration/text before measurement starts.
struct MeasuredSource {
    inner: IndexSource,
    allocations: Mutex<Vec<(Weak<str>, usize)>>,
}
impl MeasuredSource {
    fn retained(&self) -> (usize, usize) {
        self.allocations
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(weak, bytes)| weak.upgrade().map(|_| *bytes))
            .fold((0, 0), |(n, total), bytes| (n + 1, total + bytes))
    }
}
impl PhpSource for MeasuredSource {
    fn origin(&self, path: &Path) -> Option<SymbolScope> {
        self.inner.origin(path)
    }
    fn namespace_files(&self, namespace: &str) -> Option<NamespaceFiles> {
        self.inner.namespace_files(namespace)
    }
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.inner.class_files(fqn)
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.inner.function_files(fqn)
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.inner.constant_files(fqn)
    }
    fn reads_disk(&self) -> bool {
        true
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        let source = self.inner.read(path)?;
        self.allocations
            .lock()
            .unwrap()
            .push((Arc::downgrade(&source), source.len()));
        Some(source)
    }
}

#[test]
#[ignore = "native PHP million-line project; execute only in the final capped performance stage"]
fn php_million_line_project_preserves_native_diagnostics_and_bounded_retention() {
    let workers = std::env::var("RAYON_NUM_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(2)
        .clamp(1, 2);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .unwrap();
    let directory = tempfile::TempDir::with_prefix("rustphp-php-million-project").unwrap();
    let generation = Instant::now();
    let mut paths = Vec::with_capacity(FILES);
    let mut offsets = Vec::with_capacity(FILES);
    let (mut lines, mut code_lines, mut source_bytes) = (0usize, 0usize, 0usize);
    for part in 0..FILES {
        let source = file_source(part);
        lines += source.lines().count();
        code_lines += source
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with("//"))
            .count();
        source_bytes += source.len();
        offsets.push(source.find(MISSING).unwrap());
        let path = directory.path().join(format!("part_{part:03}.php"));
        std::fs::write(&path, source).unwrap();
        paths.push(path);
    }
    assert!(lines >= 1_000_000, "actual PHP physical lines: {lines}");
    assert!(
        code_lines >= 900_000,
        "actual nonblank PHP lines: {code_lines}"
    );
    let generation_ms = generation.elapsed().as_secs_f64() * 1000.0;

    let parser = Instant::now();
    for path in &paths {
        let source = std::fs::read_to_string(path).unwrap();
        let parsed = rustphp_syntax::php::parse(&source);
        assert!(
            parsed.errors().is_empty(),
            "{}: {:?}",
            path.display(),
            parsed.errors()
        );
        assert_eq!(parsed.syntax_node().text().to_string(), source);
    }
    let parser_ms = parser.elapsed().as_secs_f64() * 1000.0;

    let input = PhpIndexInput {
        roots: vec![PhpRoot {
            path: directory.path().to_owned(),
            origin: PhpOrigin::Project,
        }],
        ..PhpIndexInput::default()
    };
    let indexing = Instant::now();
    let (index, stats) = pool.install(|| PhpIndex::build(&input, &ParserScanner, None));
    let index_ms = indexing.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(stats.files, FILES);
    assert_eq!(stats.scanned, FILES);
    assert_eq!(index.files().len(), FILES);
    assert!(index.symbol_count() >= FILES * WORKERS_PER_FILE);
    let filter = PhpIndexFilter::default();
    for (part, path) in paths.iter().enumerate() {
        let hit = index
            .class(&format!("Perf\\Part{part}\\Worker0"), &filter)
            .unwrap();
        assert_eq!(&hit.file.path, path);
    }
    let rss_index = rss_mb();
    let warm = Instant::now();
    let (warm_index, warm_stats) =
        pool.install(|| PhpIndex::build(&input, &ParserScanner, Some(&index)));
    let warm_index_ms = warm.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(warm_stats.files, FILES);
    assert_eq!(warm_stats.scanned, 0);
    assert_eq!(warm_index.files(), index.files());
    drop(warm_index);
    let symbols = index.symbol_count();
    let source = Arc::new(MeasuredSource {
        inner: IndexSource {
            index: Arc::new(index),
            filter,
        },
        allocations: Mutex::new(Vec::new()),
    });
    let db = PhpDb::new(source.clone());
    // Retain one original tree explicitly, so allocator-address reuse cannot
    // pretend that an evicted parse was retained in the database.
    let original_tree = db.parse(&paths[0]).unwrap().syntax_node();
    let options = php::Options {
        level: Some((8, 3)),
        ..php::Options::default()
    };
    let inspection = Instant::now();
    let findings: Vec<_> = pool.install(|| {
        paths
            .par_iter()
            .enumerate()
            .map(|(part, path)| {
                let problems = php::inspect_with(&db, path, &options);
                let anchors: Vec<_> = problems
                    .iter()
                    .filter(|p| {
                        p.diagnostic.code == UNDEFINED_VARIABLE
                            && usize::from(p.diagnostic.range.start()) == offsets[part]
                    })
                    .collect();
                assert_eq!(
                    anchors.len(),
                    1,
                    "{}: missing native undefined-variable anchor",
                    path.display()
                );
                assert_eq!(
                    usize::from(anchors[0].diagnostic.range.len()),
                    MISSING.len()
                );
                problems
            })
            .collect()
    });
    let inspection_ms = inspection.elapsed().as_secs_f64() * 1000.0;
    let rss_inspection = rss_mb();
    assert_eq!(findings.len(), FILES);
    let (retained_source_files, retained_source_bytes) = source.retained();
    assert!(retained_source_files > 0 && retained_source_files <= FILES);
    assert!(retained_source_bytes > 0 && retained_source_bytes <= source_bytes);
    let reinspection = Instant::now();
    let reopened_tree = db.parse(&paths[0]).unwrap().syntax_node();
    assert!(
        !std::ptr::eq(
            original_tree.green().as_ref(),
            reopened_tree.green().as_ref()
        ),
        "native parse cache must evict the initial generation rather than retain the whole corpus"
    );
    assert_eq!(
        original_tree.text().to_string(),
        reopened_tree.text().to_string()
    );
    let signature = |problems: &[rustphp_analysis::inspections::Problem]| {
        problems
            .iter()
            .map(|p| {
                (
                    p.diagnostic.code.clone(),
                    p.diagnostic.range,
                    p.diagnostic.message.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    for (part, path) in paths.iter().enumerate() {
        let repeated = php::inspect_with(&db, path, &options);
        assert_eq!(
            signature(&repeated),
            signature(&findings[part]),
            "parallel/serial diagnostic mismatch: {}",
            path.display()
        );
    }
    // Previously collected diagnostics must survive subsequent cache turnover.
    for (part, problems) in findings.iter().enumerate() {
        assert_eq!(
            problems
                .iter()
                .filter(|p| p.diagnostic.code == UNDEFINED_VARIABLE
                    && usize::from(p.diagnostic.range.start()) == offsets[part])
                .count(),
            1
        );
    }
    let reinspect_ms = reinspection.elapsed().as_secs_f64() * 1000.0;
    let rss_reinspect = rss_mb();
    drop(db);
    let rss_released = rss_mb();
    let problems: usize = findings.iter().map(Vec::len).sum();
    let mut codes = std::collections::BTreeMap::<String, usize>::new();
    for problem in findings.iter().flatten() {
        *codes
            .entry(problem.diagnostic.code.to_string())
            .or_default() += 1;
    }
    assert_eq!(
        source.retained(),
        (0, 0),
        "raw disk-source allocations must be released with their database"
    );
    eprintln!(
        "{MARKER}{}",
        serde_json::json!({
            "schema": 1, "language": "php", "files": FILES, "lines": lines,
            "nonblank_code_lines": code_lines, "source_bytes": source_bytes,
            "index_scanned": stats.scanned, "index_reused": warm_stats.files - warm_stats.scanned,
            "symbols": symbols, "diagnostic_files": findings.len(), "anchor_diagnostics": FILES,
            "retained_source_files": retained_source_files, "retained_source_bytes": retained_source_bytes,
            "parse_cache_eviction_proven": true, "all_sources_released": true,
            "parallel_serial_equivalent": true, "analysis_workers": workers,
            "rss_mb": {"index": rss_index, "inspection": rss_inspection, "reinspect": rss_reinspect, "database_dropped": rss_released},
            "problems": problems, "problem_codes": codes,
            "phase_ms": {"generation": generation_ms, "parser": parser_ms, "index": index_ms,
                "warm_index": warm_index_ms, "inspection": inspection_ms, "reinspect": reinspect_ms}
        })
    );
}
