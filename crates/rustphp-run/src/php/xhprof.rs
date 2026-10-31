//! Bounded import of XHProf / Tideways-XHProf JSON callgraph snapshots.
use std::collections::BTreeMap;

use anyhow::{bail, ensure, Context, Result};
use serde_json::{Map, Value};

use crate::profile::{CallerRef, FunctionStats, ProfileReport};

pub const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const MAX_RECORDS: usize = 100_000;
const MAX_FUNCTIONS: usize = 20_000;
pub(super) const MAX_SYMBOL_BYTES: usize = 4_096;

#[derive(Clone, Copy)]
struct Metrics {
    calls: u64,
    wall: Option<f64>,
    cpu: Option<f64>,
    memory: Option<i64>,
    peak: Option<i64>,
}

fn metrics(value: &Value) -> Result<Metrics> {
    let object = value
        .as_object()
        .context("XHProf entry must be an object")?;
    let calls = object
        .get("ct")
        .and_then(Value::as_u64)
        .context("XHProf ct must be a positive integer")?;
    ensure!(
        (1..=1_000_000_000).contains(&calls),
        "XHProf ct is outside the supported range"
    );
    let clock = |key: &str| -> Result<Option<f64>> {
        let Some(value) = object.get(key) else {
            return Ok(None);
        };
        let time = value
            .as_f64()
            .with_context(|| format!("XHProf {key} must be numeric"))?;
        ensure!(
            time.is_finite() && (0.0..=1e15).contains(&time),
            "XHProf {key} must be finite and nonnegative"
        );
        Ok(Some(time / 1_000_000.0))
    };
    let memory = |key: &str| -> Result<Option<i64>> {
        object
            .get(key)
            .map(|value| {
                value
                    .as_i64()
                    .with_context(|| format!("XHProf {key} must be an integer"))
            })
            .transpose()
    };
    let wall = clock("wt")?;
    let cpu = clock("cpu")?;
    ensure!(
        wall.is_some() || cpu.is_some(),
        "XHProf entry needs wt or cpu"
    );
    Ok(Metrics {
        calls,
        wall,
        cpu,
        memory: memory("mu")?,
        peak: memory("pmu")?,
    })
}

fn symbol(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && name.len() <= MAX_SYMBOL_BYTES && !name.contains('\0'),
        "XHProf function name is empty or too long"
    );
    Ok(())
}

fn stats(name: &str) -> FunctionStats {
    FunctionStats {
        file: "~".into(),
        name: name.into(),
        ..Default::default()
    }
}

fn add_memory(target: &mut Option<i64>, value: Option<i64>) {
    if let Some(value) = value {
        *target = Some(target.unwrap_or(0).saturating_add(value));
    }
}

/// Identify raw XHProf maps without mistaking serialized ProfileReports for them.
pub fn looks_like(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.contains_key("main()")
        || object.keys().any(|name| name.contains("==>"))
        || object.get("xhprof").is_some_and(|inner| {
            inner.as_object().is_some_and(|map| {
                map.contains_key("main()") || map.keys().any(|name| name.contains("==>"))
            })
        })
}

/// Import a raw JSON metric map or `{ "xhprof": { ... } }` wrapper.
pub fn parse(value: &Value) -> Result<ProfileReport> {
    let outer = value
        .as_object()
        .context("XHProf snapshot must be an object")?;
    let records: &Map<String, Value> = outer
        .get("xhprof")
        .unwrap_or(value)
        .as_object()
        .context("XHProf metric map must be an object")?;
    ensure!(
        !records.is_empty() && records.len() <= MAX_RECORDS,
        "XHProf snapshot has too many or no records"
    );
    let mut parsed = Vec::with_capacity(records.len());
    for (name, value) in records {
        let (caller, callee) = if let Some((caller, callee)) = name.split_once("==>") {
            symbol(caller)?;
            symbol(callee)?;
            ensure!(
                !callee.contains("==>"),
                "XHProf edge has multiple separators"
            );
            (Some(caller), callee)
        } else {
            symbol(name)?;
            (None, name.as_str())
        };
        parsed.push((
            caller,
            callee,
            metrics(value).with_context(|| format!("XHProf entry {name}"))?,
        ));
    }
    let wall = parsed.iter().all(|(_, _, m)| m.wall.is_some());
    ensure!(
        wall || parsed.iter().all(|(_, _, m)| m.cpu.is_some()),
        "XHProf entries mix unavailable wall and CPU clocks"
    );
    let time = |m: Metrics| {
        if wall {
            m.wall.unwrap_or(0.0)
        } else {
            m.cpu.unwrap_or(0.0)
        }
    };
    let mut functions = BTreeMap::<String, FunctionStats>::new();
    let mut outgoing = BTreeMap::<String, (f64, i128, bool)>::new();
    let mut roots = 0_u64;
    let mut elapsed = 0.0;
    for (caller, callee, m) in parsed {
        let inclusive = time(m);
        if let Some(caller) = caller {
            functions
                .entry(caller.into())
                .or_insert_with(|| stats(caller));
            let entry = outgoing.entry(caller.into()).or_default();
            entry.0 += inclusive;
            entry.1 += i128::from(m.memory.unwrap_or(0));
            entry.2 |= m.memory.is_none();
        } else if callee == "main()" {
            roots += 1;
            elapsed = inclusive;
        }
        // Other parentless entries (Tideways-XHProf records functions called
        // from an included file's top level, and its own disable call, that
        // way) are kept as functions without callers.
        let function = functions
            .entry(callee.into())
            .or_insert_with(|| stats(callee));
        function.ncalls = function.ncalls.saturating_add(m.calls);
        function.primitive_calls = function.primitive_calls.saturating_add(m.calls);
        function.cumtime += inclusive;
        add_memory(&mut function.total_memory_bytes, m.memory);
        if let Some(peak) = m.peak {
            function.peak_memory_bytes =
                Some(function.peak_memory_bytes.map_or(peak, |old| old.max(peak)));
        }
        if let Some(caller) = caller {
            if caller == callee {
                function.primitive_calls = function.primitive_calls.saturating_sub(m.calls);
            }
            function.callers.push(CallerRef {
                file: "~".into(),
                name: caller.into(),
                ncalls: m.calls,
                primitive_calls: if caller == callee { 0 } else { m.calls },
                cumtime: inclusive,
                ..Default::default()
            });
        }
        ensure!(
            functions.len() <= MAX_FUNCTIONS,
            "XHProf snapshot has too many functions"
        );
    }
    ensure!(
        roots == 1,
        "XHProf snapshot requires exactly one main() root"
    );
    for (name, function) in &mut functions {
        let (child_time, child_memory, missing_memory) =
            outgoing.get(name).copied().unwrap_or_default();
        function.tottime = (function.cumtime - child_time).max(0.0);
        function.own_memory_bytes =
            function
                .total_memory_bytes
                .filter(|_| !missing_memory)
                .map(|total| {
                    (i128::from(total) - child_memory)
                        .clamp(i128::from(i64::MIN), i128::from(i64::MAX))
                        as i64
                });
    }
    let functions: Vec<_> = functions.into_values().collect();
    let total_time: f64 = functions.iter().map(|f| f.tottime).sum();
    let total_calls: u64 = functions.iter().map(|f| f.ncalls).sum();
    if !total_time.is_finite() {
        bail!("XHProf total time exceeds the supported range");
    }
    Ok(ProfileReport {
        time_metric: if wall {
            crate::profile::TimeMetric::Wall
        } else {
            crate::profile::TimeMetric::Cpu
        },
        engine: if wall { "xhprof" } else { "xhprof (cpu)" }.into(),
        functions,
        total_time,
        total_calls,
        elapsed: if wall { elapsed } else { 0.0 },
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_callgraph_memory_peak_and_recursion() {
        let raw: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/php-xhprof.json")).unwrap();
        let report = parse(&raw).unwrap();
        assert_eq!(report.engine, "xhprof");
        assert_eq!(report.elapsed, 0.01);
        let child = report
            .functions
            .iter()
            .find(|f| f.name == "App\\Service::run")
            .unwrap();
        assert_eq!(child.ncalls, 3);
        assert_eq!(child.primitive_calls, 2);
        assert_eq!(child.callers.len(), 2);
        assert_eq!(child.total_memory_bytes, Some(120));
        assert_eq!(child.peak_memory_bytes, Some(4096));
        assert_eq!(child.own_memory_bytes, Some(90));
        assert_eq!(child.cumtime, 0.008);
        assert_eq!(child.tottime, 0.006);
        assert!(child.is_builtin());
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "main()")
                .unwrap()
                .peak_memory_bytes,
            Some(8192)
        );
    }

    #[test]
    fn cpu_only_and_missing_metrics_are_distinct() {
        let raw = serde_json::json!({"main()": {"ct": 1, "cpu": 200, "mu": 0}, "main()==>f": {"ct": 1, "cpu": 100}});
        let report = parse(&raw).unwrap();
        assert_eq!(report.engine, "xhprof (cpu)");
        assert_eq!(report.elapsed, 0.0);
        let root = report
            .functions
            .iter()
            .find(|f| f.name == "main()")
            .unwrap();
        assert_eq!(root.total_memory_bytes, Some(0));
        assert_eq!(root.own_memory_bytes, None);
        assert_eq!(root.peak_memory_bytes, None);
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "f")
                .unwrap()
                .total_memory_bytes,
            None
        );
    }

    #[test]
    fn parentless_entries_are_kept_without_inventing_a_caller() {
        let raw = serde_json::json!({
            "main()": {"ct": 1, "wt": 5, "mu": 128},
            "App\\work": {"ct": 1, "wt": 4000, "mu": 64},
            "App\\work==>usleep": {"ct": 1, "wt": 2000, "mu": 0},
        });
        let report = parse(&raw).unwrap();
        let work = report
            .functions
            .iter()
            .find(|f| f.name == "App\\work")
            .unwrap();
        assert!(work.callers.is_empty());
        assert_eq!(work.tottime, 0.002);
        assert_eq!(report.elapsed, 0.000005);
        assert_eq!(report.total_calls, 3);
        assert!(parse(&serde_json::json!({"f": {"ct": 1, "wt": 1}})).is_err());
    }

    #[test]
    fn rejects_malformed_and_oversized_records() {
        for raw in [
            serde_json::json!({"main()": {"ct": -1, "wt": 1}}),
            serde_json::json!({"main()": {"ct": 1, "wt": -1}}),
            serde_json::json!({"main()": {"ct": 1, "wt": 1}, "main()==>f": {"ct": 1, "cpu": 1}}),
            serde_json::json!({"main()": {"ct": 1, "wt": 1}, "main()==>f==>g": {"ct": 1, "wt": 1}}),
            serde_json::json!({"main()": {"ct": 1, "wt": 1}, "main()==>f": {"ct": 1, "wt": 1, "pmu": 0.5}}),
        ] {
            assert!(parse(&raw).is_err(), "accepted {raw}");
        }
    }
}
