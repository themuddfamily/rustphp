//! Native PHP-SPX full-report pairs and captured flat text reports.
//! Format reference (independent parser, no upstream code copied):
//! https://github.com/NoiseByNorthwest/php-spx/blob/master/src/spx_reporter_full.c
//! `flush_buffer`, `finalize`, and `metadata_save`; wt is microseconds, zm bytes.
//! SPX records symbols only: source file/line and per-function peaks are unavailable.
use crate::profile::{CallerRef, FunctionStats, ProfileMetric, ProfileReport, TimeMetric};
use anyhow::{ensure, Context, Result};
use std::{collections::BTreeMap, io::Read, path::Path};

const MAX_METADATA: u64 = 1024 * 1024;
const MAX_REPORT: u64 = 64 * 1024 * 1024;
const MAX_EVENTS: usize = 1_000_000;
const MAX_FUNCTIONS: usize = 20_000;

pub fn is_snapshot_name(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        (n.starts_with("spx-full-")
            && (n.ends_with(".json") || n.ends_with(".txt.gz") || n.ends_with(".txt")))
            || n.ends_with(".spx")
            || n.ends_with(".spx.txt")
            || n.starts_with("spx-flat-")
    })
}

fn bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "SPX input exceeds {limit}-byte limit"
    );
    Ok(bytes)
}

/// Open either member of a standard SPX pair; never use metadata's key as a path.
pub fn load_snapshot(path: &Path) -> Result<ProfileReport> {
    if !path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("spx-full-"))
    {
        let bytes = bounded(std::fs::File::open(path)?, MAX_REPORT)?;
        let mut report = parse_flat(std::str::from_utf8(&bytes)?)?;
        report.raw_file = Some(path.into());
        return Ok(report);
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid SPX filename")?;
    let stem = name
        .strip_suffix(".txt.gz")
        .or_else(|| name.strip_suffix(".json"))
        .or_else(|| name.strip_suffix(".txt"))
        .context("Select an SPX .json or .txt.gz report")?;
    let metadata = path.with_file_name(format!("{stem}.json"));
    let meta: serde_json::Value =
        serde_json::from_slice(&bounded(std::fs::File::open(metadata)?, MAX_METADATA)?)?;
    let data = if name.ends_with(".json") {
        path.with_file_name(format!("{stem}.txt.gz"))
    } else {
        path.into()
    };
    let file =
        std::fs::File::open(&data).context("SPX event file must be kept beside its metadata")?;
    ensure!(
        file.metadata()?.len() <= MAX_REPORT,
        "Compressed SPX report is too large"
    );
    let bytes = if data.extension().is_some_and(|e| e == "gz") {
        bounded(flate2::read::MultiGzDecoder::new(file), MAX_REPORT)?
    } else {
        bounded(file, MAX_REPORT)?
    };
    let mut report = parse(&meta, std::str::from_utf8(&bytes)?)?;
    report.raw_file = Some(path.into());
    Ok(report)
}

struct Frame {
    id: usize,
    time: f64,
    memory: f64,
    children: f64,
    child_memory: f64,
    recursive: bool,
    values: Vec<f64>,
    child_values: Vec<f64>,
}

fn signed_bytes(value: f64) -> Result<i64> {
    let rounded = value.round();
    ensure!(
        rounded.is_finite() && rounded >= i64::MIN as f64 && rounded < -(i64::MIN as f64),
        "SPX memory delta out of range"
    );
    Ok(rounded as i64)
}

pub fn parse(meta: &serde_json::Value, text: &str) -> Result<ProfileReport> {
    ensure!(text.len() as u64 <= MAX_REPORT, "SPX report is too large");
    let metrics = meta["enabled_metrics"]
        .as_array()
        .context("SPX metadata needs enabled_metrics")?;
    ensure!(
        !metrics.is_empty() && metrics.len() <= 64,
        "Invalid SPX metric count"
    );
    let mut keys = std::collections::HashSet::new();
    for metric in metrics {
        ensure!(
            keys.insert(metric.as_str().context("Invalid SPX metric key")?),
            "Duplicate SPX metric"
        );
    }
    let clock = ["wt", "ct", "it"]
        .into_iter()
        .find_map(|key| metrics.iter().position(|v| v == key));
    let basis = clock.map_or(TimeMetric::Unavailable, |i| match metrics[i].as_str() {
        Some("wt") => TimeMetric::Wall,
        Some("ct") => TimeMetric::Cpu,
        _ => TimeMetric::Idle,
    });
    let memory = metrics.iter().position(|v| v == "zm");
    let body = text
        .strip_prefix("[events]\n")
        .context("Missing SPX events section")?;
    let (events, symbols) = body
        .split_once("[functions]\n")
        .context("Missing SPX functions section")?;
    let mut functions = Vec::new();
    let mut names = std::collections::HashSet::new();
    for symbol in symbols.lines() {
        ensure!(
            !symbol.is_empty() && symbol.len() <= 4096 && !symbol.chars().any(char::is_control),
            "Invalid SPX symbol"
        );
        ensure!(functions.len() < MAX_FUNCTIONS, "Too many SPX functions");
        ensure!(names.insert(symbol), "Duplicate SPX function symbol");
        let (file, line) = symbol_location(symbol);
        functions.push(FunctionStats {
            file,
            line,
            name: symbol.into(),
            own_memory_bytes: memory.map(|_| 0),
            total_memory_bytes: memory.map(|_| 0),
            ..Default::default()
        });
    }
    ensure!(!functions.is_empty(), "Empty SPX function table");
    let mut extra: Vec<ProfileMetric> = metrics
        .iter()
        .map(|key| ProfileMetric {
            key: key.as_str().unwrap().into(),
            unit: metric_unit(key.as_str().unwrap()).into(),
            own: vec![0.0; functions.len()],
            inclusive: vec![0.0; functions.len()],
        })
        .collect();
    let mut stack: Vec<Frame> = Vec::new();
    let mut active = vec![0usize; functions.len()];
    let mut edges: BTreeMap<(usize, usize), (u64, f64, f64)> = BTreeMap::new();
    let mut previous_time = 0.0;
    let mut total_calls = 0;
    let mut root_time = 0.0;
    for (number, line) in events.lines().enumerate() {
        ensure!(number < MAX_EVENTS, "Too many SPX events");
        let fields: Vec<_> = line.split_whitespace().take(67).collect();
        ensure!(fields.len() == metrics.len() + 2, "Invalid SPX event width");
        let id: usize = fields[0].parse()?;
        ensure!(id < functions.len(), "Unknown SPX function index");
        let mut values: Vec<f64> = fields[2..]
            .iter()
            .map(|v| v.parse())
            .collect::<std::result::Result<_, _>>()?;
        ensure!(
            values.iter().all(|v| v.is_finite() && v.abs() <= 1e15),
            "SPX metric out of range"
        );
        for (i, value) in values.iter_mut().enumerate() {
            if extra[i].unit == "s" {
                *value /= 1_000_000.0;
            }
        }
        let time = clock.map_or(0.0, |i| values[i]);
        ensure!(time >= previous_time, "SPX time metric moved backwards");
        previous_time = time;
        let mem = memory.map_or(0.0, |m| values[m]);
        match fields[1] {
            "1" => {
                ensure!(stack.len() < 4096, "SPX stack depth limit exceeded");
                stack.push(Frame {
                    id,
                    time,
                    memory: mem,
                    children: 0.0,
                    child_memory: 0.0,
                    recursive: active[id] > 0,
                    child_values: vec![0.0; values.len()],
                    values,
                });
                active[id] += 1;
            }
            "0" => {
                let frame = stack.pop().context("SPX end without start")?;
                ensure!(frame.id == id, "Mismatched SPX call stack");
                active[id] -= 1;
                let inclusive = time - frame.time;
                let own = (inclusive - frame.children).max(0.0);
                let delta = mem - frame.memory;
                let f = &mut functions[id];
                f.ncalls += 1;
                f.tottime += own;
                if !frame.recursive {
                    f.primitive_calls += 1;
                    f.cumtime += inclusive;
                }
                if memory.is_some() {
                    let own_memory = f.own_memory_bytes.as_mut().unwrap();
                    *own_memory = own_memory
                        .checked_add(signed_bytes(delta - frame.child_memory)?)
                        .context("SPX memory total overflow")?;
                    if !frame.recursive {
                        let total_memory = f.total_memory_bytes.as_mut().unwrap();
                        *total_memory = total_memory
                            .checked_add(signed_bytes(delta)?)
                            .context("SPX memory total overflow")?;
                    }
                }
                for (i, metric) in extra.iter_mut().enumerate() {
                    let delta = values[i] - frame.values[i];
                    metric.own[id] += delta - frame.child_values[i];
                    if !frame.recursive {
                        metric.inclusive[id] += delta;
                    }
                    ensure!(
                        metric.own[id].is_finite() && metric.inclusive[id].is_finite(),
                        "SPX metric total overflow"
                    );
                }
                total_calls += 1;
                if let Some(parent) = stack.last_mut() {
                    for (i, child) in parent.child_values.iter_mut().enumerate() {
                        *child += values[i] - frame.values[i];
                    }

                    parent.children += inclusive;
                    parent.child_memory += delta;
                    let edge = edges.entry((parent.id, id)).or_default();
                    edge.0 += 1;
                    edge.1 += own;
                    edge.2 += inclusive;
                } else {
                    root_time += inclusive;
                }
            }
            _ => anyhow::bail!("Invalid SPX start/end flag"),
        }
    }
    ensure!(
        stack.is_empty() && total_calls > 0,
        "Incomplete SPX event stream"
    );
    if let Some(recorded) = meta["recorded_call_count"].as_u64() {
        ensure!(
            recorded == total_calls,
            "SPX metadata/event call count mismatch"
        );
    }
    for ((caller, callee), (calls, own, inclusive)) in edges {
        let name = functions[caller].name.clone();
        let file = functions[caller].file.clone();
        let line = functions[caller].line;
        functions[callee].callers.push(CallerRef {
            file,
            line,
            name,
            ncalls: calls,
            primitive_calls: calls,
            tottime: own,
            cumtime: inclusive,
        });
    }
    Ok(ProfileReport {
        engine: "spx".into(),
        time_metric: basis,
        metrics: extra,
        total_time: functions.iter().map(|f| f.tottime).sum(),
        elapsed: meta["wall_time_ms"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 1e12)
            .map(|ms| ms / 1000.0)
            .unwrap_or(if basis == TimeMetric::Wall {
                root_time
            } else {
                0.0
            }),
        total_calls,
        functions,
        ..Default::default()
    })
}

/// SPX names a script's top-level code by its absolute path (the main script,
/// included files); that is a file location at line 1, so path mappings and
/// navigation apply. Other symbols carry no source location.
fn symbol_location(symbol: &str) -> (String, usize) {
    if symbol.starts_with('/') && !symbol.contains("::") && !symbol.contains('@') {
        (symbol.into(), 1)
    } else {
        ("<SPX symbol>".into(), 0)
    }
}

fn metric_unit(key: &str) -> &'static str {
    match key {
        "wt" | "ct" | "it" => "s",
        "zm" | "zmab" | "zmfb" | "mor" | "io" | "ior" | "iow" => "bytes",
        "zmac" | "zmfc" | "zgr" | "zgb" | "zgc" | "zif" | "zil" | "zuc" | "zuf" | "zuo" | "zo"
        | "ze" => "count",
        _ => "raw",
    }
}

#[path = "spx_flat.rs"]
mod flat;
pub use flat::parse_flat;

#[cfg(test)]
mod tests {
    use super::*;
    // Hand-authored trace in upstream full reporter format; not a captured PHP execution.
    const TRACE: &str = "[events]\n0 1 0 0\n1 1 100000 100\n1 0 400000 60\n0 0 1000000 20\n[functions]\n{main}\nApp\\Worker::run\n";
    fn metadata() -> serde_json::Value {
        serde_json::json!({"enabled_metrics":["wt","zm"],"recorded_call_count":2})
    }
    #[test]
    fn maps_microseconds_memory_and_callgraph() {
        let r = parse(&metadata(), TRACE).unwrap();
        assert_eq!(r.engine, "spx");
        assert_eq!(r.total_calls, 2);
        assert!((r.total_time - 1.0).abs() < 1e-9);
        assert!((r.functions[0].tottime - 0.7).abs() < 1e-9);
        assert_eq!(r.functions[0].own_memory_bytes, Some(60));
        assert_eq!(r.functions[1].total_memory_bytes, Some(-40));
        assert_eq!(r.callers_of(1), vec![(0, 1)]);
        assert_eq!(r.functions[0].line, 0);
        assert!(r.functions[0].is_builtin());
        let scripted = parse(&metadata(), &TRACE.replace("{main}", "/srv/app/index.php")).unwrap();
        assert_eq!(scripted.functions[0].file, "/srv/app/index.php");
        assert_eq!(scripted.functions[0].line, 1);
        assert_eq!(scripted.functions[1].callers[0].file, "/srv/app/index.php");
        assert_eq!(symbol_location("App\\Job::run"), ("<SPX symbol>".into(), 0));
    }
    #[test]
    fn recursive_calls_preserve_primitive_cumulative_time() {
        let trace =
            "[events]\n0 1 0\n0 1 100000\n0 0 400000\n0 0 1000000\n[functions]\nrecursive\n";
        let report = parse(&serde_json::json!({"enabled_metrics":["wt"]}), trace).unwrap();
        let function = &report.functions[0];
        assert_eq!(function.ncalls, 2);
        assert_eq!(function.primitive_calls, 1);
        assert!((function.cumtime - 1.0).abs() < 1e-9);
        assert!((function.tottime - 1.0).abs() < 1e-9);
        assert_eq!(report.callers_of(0), vec![(0, 1)]);
    }
    #[test]
    fn rejects_malformed_events_and_metadata() {
        for trace in [
            TRACE.replace("1 0", "0 0"),
            TRACE.replace("400000", "NaN"),
            TRACE.replace("1000000", "1000"),
            TRACE.replace("0 0 1000000 20\n", ""),
        ] {
            assert!(parse(&metadata(), &trace).is_err());
        }
        assert_eq!(
            parse(&serde_json::json!({"enabled_metrics":["ct","zm"]}), TRACE)
                .unwrap()
                .time_metric,
            TimeMetric::Cpu
        );
    }
    #[test]
    fn preserves_non_timing_metrics_and_marks_missing_function_time() {
        let trace = "[events]\n0 1 8 0\n0 0 4 3\n[functions]\nrelease\n";
        let report = parse(
            &serde_json::json!({"enabled_metrics":["zm","zmac"], "wall_time_ms":250}),
            trace,
        )
        .unwrap();
        assert!(!report.has_timing());
        assert!(report.has_callgraph());
        assert_eq!(report.elapsed, 0.25);
        assert_eq!(report.metrics[0].own, [-4.0]);
        assert_eq!(report.metrics[1].inclusive, [3.0]);
        assert_eq!(report.functions[0].own_memory_bytes, Some(-4));
        let restored: ProfileReport =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(restored, report);
        let legacy: ProfileReport =
            serde_json::from_str(r#"{"engine":"spx","functions":[]}"#).unwrap();
        assert!(legacy.has_timing() && legacy.has_callgraph());
    }

    #[test]
    fn imports_paired_gzip_without_trusting_metadata_key() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spx-full-test.json");
        let mut meta = metadata();
        meta["key"] = "../../do-not-open".into();
        std::fs::write(&path, meta.to_string()).unwrap();
        let data = std::fs::File::create(dir.path().join("spx-full-test.txt.gz")).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(data, flate2::Compression::default());
        encoder.write_all(TRACE.as_bytes()).unwrap();
        encoder.finish().unwrap();
        assert_eq!(load_snapshot(&path).unwrap().total_calls, 2);
        assert_eq!(
            load_snapshot(&dir.path().join("spx-full-test.txt.gz"))
                .unwrap()
                .total_calls,
            2
        );
        assert!(bounded(&b"oversized"[..], 3).is_err());
    }
}
