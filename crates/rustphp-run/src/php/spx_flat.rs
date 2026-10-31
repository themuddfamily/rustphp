//! Parser for SPX's human-readable flat reporter. Its rounded top-N rows have
//! no call relationships; preserve that limitation in the report model.
//! Format/units: upstream spx_reporter_fp.c, spx_metric.c and spx_fmt.c.
use super::{
    metric_unit, symbol_location, FunctionStats, ProfileMetric, ProfileReport, TimeMetric,
    MAX_FUNCTIONS, MAX_REPORT,
};
use anyhow::{ensure, Context, Result};
use std::collections::{BTreeMap, HashSet};

fn key(label: &str) -> &str {
    match label {
        "Wall time" => "wt",
        "CPU time" => "ct",
        "Idle time" => "it",
        "ZE memory" | "ZE memory usage" => "zm",
        "ZE alloc count" => "zmac",
        "ZE alloc bytes" => "zmab",
        "ZE free count" => "zmfc",
        "ZE free bytes" => "zmfb",
        "ZE GC runs" => "zgr",
        "ZE GC root buffer" => "zgb",
        "ZE GC collected" => "zgc",
        "ZE file count" => "zif",
        "ZE line count" => "zil",
        "ZE class count" => "zuc",
        "ZE func. count" => "zuf",
        "ZE opcodes count" => "zuo",
        "ZE object count" => "zo",
        "ZE error count" => "ze",
        "Own RSS" => "mor",
        "I/O Bytes" => "io",
        "I/O Read Bytes" => "ior",
        "I/O Written Bytes" => "iow",
        other => other,
    }
}

/// SPX uses decimal quantity suffixes, binary memory suffixes (despite the KB
/// spelling), and seconds/ms/us/ns. Percentages remain percentages, not seconds.
fn number(text: &str, expected: &str) -> Result<(f64, String)> {
    let text = text.trim();
    let (numeric, scale, unit) = if let Some(n) = text.strip_suffix('%') {
        (n, 1.0, "%")
    } else if expected == "s" {
        let (n, scale) = [("ns", 1e-9), ("us", 1e-6), ("ms", 1e-3), ("s", 1.0)]
            .into_iter()
            .find_map(|(suffix, scale)| text.strip_suffix(suffix).map(|n| (n, scale)))
            .context("Invalid SPX flat time unit")?;
        (n, scale, "s")
    } else if expected == "bytes" {
        let (n, scale) = [
            ("GB", 1073741824.0),
            ("MB", 1048576.0),
            ("KB", 1024.0),
            ("B", 1.0),
        ]
        .into_iter()
        .find_map(|(suffix, scale)| text.strip_suffix(suffix).map(|n| (n, scale)))
        .context("Invalid SPX flat memory unit")?;
        (n, scale, "bytes")
    } else {
        let (n, scale) = [("G", 1e9), ("M", 1e6), ("K", 1e3)]
            .into_iter()
            .find_map(|(suffix, scale)| text.strip_suffix(suffix).map(|n| (n, scale)))
            .unwrap_or((text, 1.0));
        (n, scale, expected)
    };
    let value = numeric.trim().parse::<f64>()? * scale;
    ensure!(
        value.is_finite() && value.abs() <= 1e15,
        "SPX flat value is out of range"
    );
    Ok((value, unit.into()))
}

pub fn parse_flat(text: &str) -> Result<ProfileReport> {
    ensure!(text.len() as u64 <= MAX_REPORT, "SPX report is too large");
    let clean = crate::ansi::strip(text);
    let start = clean
        .rfind("*** SPX Report ***")
        .context("Missing SPX flat report header")?;
    let report = &clean[start..];
    let (global, table) = report
        .split_once("Flat profile:")
        .context("Missing SPX flat table")?;
    let mut totals = BTreeMap::new();
    let mut total_calls = None;
    for line in global.lines() {
        if let Some((label, value)) = line.split_once(':') {
            let label = label.trim();
            if label == "Called functions" {
                let (count, unit) = number(value, "count")?;
                ensure!(
                    unit == "count" && count >= 0.0,
                    "Invalid SPX total call count"
                );
                total_calls = Some(count.round() as u64);
            } else {
                let name = key(label);
                if name != label {
                    totals.insert(name.to_owned(), number(value, metric_unit(name))?);
                }
            }
        }
    }
    let mut lines = table.lines().filter(|line| !line.trim().is_empty());
    let labels: Vec<_> = lines
        .next()
        .context("Missing SPX metric headers")?
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    ensure!(
        !labels.is_empty() && labels.len() <= 64,
        "Invalid SPX flat metric count"
    );
    let mut seen = HashSet::new();
    let mut metrics: Vec<_> = labels
        .iter()
        .map(|label| {
            let name = key(label);
            ensure!(seen.insert(name), "Duplicate SPX flat metric");
            Ok(ProfileMetric {
                key: name.into(),
                unit: metric_unit(name).into(),
                ..Default::default()
            })
        })
        .collect::<Result<_>>()?;
    let header: Vec<_> = lines
        .next()
        .context("Missing SPX flat subheaders")?
        .split('|')
        .map(|s| s.trim().trim_start_matches('*'))
        .collect();
    ensure!(
        header.len() == metrics.len() * 2 + 2
            && header[header.len() - 2] == "Called"
            && header[header.len() - 1] == "Function",
        "Invalid SPX flat table headers"
    );
    for pair in header[..header.len() - 2].as_chunks::<2>().0 {
        ensure!(
            *pair == ["Inc.", "Exc."],
            "Invalid SPX inclusive/exclusive headers"
        );
    }
    let separator = lines.next().context("Missing SPX flat separator")?;
    ensure!(
        separator.trim().chars().all(|c| matches!(c, '-' | '+')),
        "Invalid SPX flat separator"
    );
    let width = metrics.len() * 2 + 2;
    let mut functions = Vec::new();
    let mut names = HashSet::new();
    for line in lines {
        if !line.contains('|') {
            break;
        }
        ensure!(
            functions.len() < MAX_FUNCTIONS,
            "Too many SPX flat functions"
        );
        let fields: Vec<_> = line.splitn(width, '|').map(str::trim).collect();
        ensure!(fields.len() == width, "Invalid SPX flat row width");
        let name = fields[width - 1];
        ensure!(
            !name.is_empty()
                && name.len() <= 4096
                && !name.chars().any(char::is_control)
                && names.insert(name),
            "Invalid or duplicate SPX flat function"
        );
        let (calls, unit) = number(fields[width - 2], "count")?;
        ensure!(
            unit == "count" && calls >= 0.0,
            "Invalid SPX function call count"
        );
        for (i, metric) in metrics.iter_mut().enumerate() {
            let (inclusive, inc_unit) = number(fields[i * 2], metric_unit(&metric.key))?;
            let (own, own_unit) = number(fields[i * 2 + 1], metric_unit(&metric.key))?;
            ensure!(
                inc_unit == own_unit && (metric.own.is_empty() || metric.unit == own_unit),
                "Inconsistent SPX flat units"
            );
            metric.unit = own_unit;
            metric.own.push(own);
            metric.inclusive.push(inclusive);
        }
        let (file, line) = symbol_location(name);
        functions.push(FunctionStats {
            file,
            line,
            name: name.into(),
            ncalls: calls.round() as u64,
            primitive_calls: calls.round() as u64,
            ..Default::default()
        });
    }
    ensure!(!functions.is_empty(), "Empty SPX flat profile");
    let clock = ["wt", "ct", "it"]
        .into_iter()
        .find_map(|key| metrics.iter().position(|m| m.key == key && m.unit == "s"));
    let basis = clock.map_or(TimeMetric::Unavailable, |i| match metrics[i].key.as_str() {
        "wt" => TimeMetric::Wall,
        "ct" => TimeMetric::Cpu,
        _ => TimeMetric::Idle,
    });
    let memory = metrics
        .iter()
        .position(|m| m.key == "zm" && m.unit == "bytes");
    for (i, function) in functions.iter_mut().enumerate() {
        if let Some(clock) = clock {
            function.tottime = metrics[clock].own[i];
            function.cumtime = metrics[clock].inclusive[i];
            ensure!(
                function.tottime >= 0.0 && function.cumtime >= 0.0,
                "Negative SPX function time"
            );
        }
        if let Some(memory) = memory {
            function.own_memory_bytes = Some(metrics[memory].own[i].round() as i64);
            function.total_memory_bytes = Some(metrics[memory].inclusive[i].round() as i64);
        }
    }
    let total_time = clock.map_or(0.0, |clock| {
        totals
            .get(&metrics[clock].key)
            .filter(|(_, unit)| unit == "s")
            .map(|(n, _)| *n)
            .unwrap_or_else(|| functions.iter().map(|f| f.tottime).sum())
    });
    let elapsed = totals
        .get("wt")
        .filter(|(_, unit)| unit == "s")
        .map_or(0.0, |(n, _)| *n);
    let visible_calls = functions
        .iter()
        .try_fold(0u64, |sum, function| sum.checked_add(function.ncalls))
        .context("SPX flat call count overflow")?;
    Ok(ProfileReport {
        engine: "spx".into(),
        flat: true,
        time_metric: basis,
        metrics,
        total_time,
        elapsed,
        total_calls: total_calls.unwrap_or(visible_calls),
        functions,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    // Independent values in the producer's documented column layout.
    const FLAT: &str = "noise before\n*** SPX Report ***\nGlobal stats:\n Called functions : 2.0K\n CPU time : 2.50s\n Wall time : 3.00s\nFlat profile:\n CPU time | ZE memory |\n Inc. | *Exc. | Inc. | Exc. | Called | Function\n----------+----------+----------+----------+----------+----------\n 1.50s | 500.0ms | 2.0KB | -512B | 3 | Alpha::work\n 200.0us | 100.0us | 64B | 32B | 1 | Beta::read\n";

    #[test]
    fn imports_absolute_cpu_and_signed_memory_with_top_n_marker() {
        let report = parse_flat(FLAT).unwrap();
        assert!(report.flat && !report.has_callgraph());
        assert_eq!(report.time_metric, TimeMetric::Cpu);
        assert_eq!(report.total_calls, 2000);
        assert_eq!(report.total_time, 2.5);
        assert_eq!(report.elapsed, 3.0);
        assert_eq!(report.functions[0].tottime, 0.5);
        assert_eq!(report.functions[0].total_memory_bytes, Some(2048));
        assert_eq!(report.functions[0].own_memory_bytes, Some(-512));
        assert!(report.functions[0].callers.is_empty());
    }

    #[test]
    fn relative_and_memory_only_reports_never_invent_function_times() {
        let relative = FLAT
            .replace("1.50s | 500.0ms", "60.000% | 20.000%")
            .replace("200.0us | 100.0us", "0.008% | 0.004%");
        let report = parse_flat(&relative).unwrap();
        assert!(!report.has_timing());
        assert_eq!(report.metrics[0].unit, "%");
        assert_eq!(report.metrics[0].own[0], 20.0);
        let memory = "*** SPX Report ***\nFlat profile:\n ZE memory |\n Inc. | Exc. | Called | Function\n----------+----------+----------+----------\n -1.0KB | -512B | 1 | release\n";
        let report = parse_flat(memory).unwrap();
        assert!(!report.has_timing());
        assert_eq!(report.functions[0].own_memory_bytes, Some(-512));
    }

    #[test]
    fn last_live_frame_ansi_and_bad_rows_are_handled_without_guessing() {
        assert_eq!(
            parse_flat(&format!("{FLAT}\x1b[31m{FLAT}\x1b[0m"))
                .unwrap()
                .functions
                .len(),
            2
        );
        for bad in [
            FLAT.replace("500.0ms", "NaNs"),
            FLAT.replace("500.0ms", "2MB"),
            FLAT.replace("Alpha::work", "Beta::read"),
            FLAT.replace("Inc. | *Exc.", "Exc. | Inc."),
        ] {
            assert!(parse_flat(&bad).is_err());
        }
        assert!(parse_flat("not a profile").is_err());
    }
}
