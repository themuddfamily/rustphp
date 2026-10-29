//! Portable pstat operations, comparisons and bounded aggregate call layouts.
#[cfg(feature = "python")]
use crate::profile::{load_json_lines, RUNNER_SOURCE};
use crate::profile::{FunctionStats, ProfileReport};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
#[cfg(feature = "python")]
use std::path::PathBuf;
#[cfg(feature = "python")]
fn helper(root: &Path) -> anyhow::Result<PathBuf> {
    let directory = root.join(".rustphp/profiles");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("profile_tools.py");
    std::fs::write(&path, RUNNER_SOURCE)?;
    Ok(path)
}
pub fn import_report(path: &Path, python: &Path, root: &Path) -> anyhow::Result<ProfileReport> {
    if crate::php::spx::is_snapshot_name(path) {
        return crate::php::spx::load_snapshot(path);
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("txt" | "log")
    ) {
        let mut prefix = Vec::new();
        std::fs::File::open(path)?
            .take(64 * 1024)
            .read_to_end(&mut prefix)?;
        if String::from_utf8_lossy(&prefix).contains("*** SPX Report ***") {
            return crate::php::spx::load_snapshot(path);
        }
    }
    let xhprof_file = name.ends_with(".xhprof.json") || name.ends_with(".tideways.json");
    let serialized_file = matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("xhprof" | "tideways")
    ) || name.ends_with(".xhprof.ser")
        || name.ends_with(".tideways.ser");
    if serialized_file {
        let limit = crate::php::xhprof_serialized::MAX_SERIALIZED_BYTES;
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= limit,
            "PHP serialized XHProf snapshot exceeds the import limit"
        );
        let mut report = crate::php::xhprof_serialized::parse(&bytes)?;
        report.raw_file = Some(path.into());
        return Ok(report);
    }
    if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        let limit = if xhprof_file {
            crate::php::xhprof::MAX_JSON_BYTES
        } else {
            64 * 1024 * 1024
        };
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= limit,
            "Profiler JSON exceeds the {limit}-byte import limit"
        );
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        if xhprof_file || crate::php::xhprof::looks_like(&value) {
            anyhow::ensure!(
                bytes.len() as u64 <= crate::php::xhprof::MAX_JSON_BYTES,
                "XHProf JSON exceeds the import limit"
            );
            let mut report = crate::php::xhprof::parse(&value)?;
            report.raw_file = Some(path.into());
            return Ok(report);
        }
        anyhow::ensure!(
            value
                .get("functions")
                .is_some_and(serde_json::Value::is_array),
            "Unrecognized profiler JSON; expected a ProfileReport or XHProf metric map"
        );
        return Ok(serde_json::from_value(value)?);
    }
    import_python_report(path, python, root)
}

#[cfg(feature = "python")]
fn import_python_report(path: &Path, python: &Path, root: &Path) -> anyhow::Result<ProfileReport> {
    let output = rustphp_project::interpreter::interpreter_command(python)
        .arg(helper(root)?)
        .arg(
            if path
                .extension()
                .is_some_and(|extension| extension == "vmprof")
            {
                "--rustphp-vmprof-import"
            } else {
                "--rustphp-import"
            },
        )
        .arg(path)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "Cannot read pstat: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut report = load_json_lines(&String::from_utf8_lossy(&output.stdout))?;
    report.raw_file = Some(path.into());
    if !report.sampling {
        report.pstat_file = Some(path.into());
    }
    Ok(report)
}
pub fn save_report(
    report: &ProfileReport,
    path: &Path,
    python: &Path,
    root: &Path,
) -> anyhow::Result<()> {
    if report.sampling
        && path
            .extension()
            .is_some_and(|extension| extension == "vmprof")
    {
        let original = report
            .raw_file
            .as_ref()
            .filter(|file| file.is_file())
            .ok_or_else(|| {
                anyhow::anyhow!("Raw sampling profile is unavailable; save as .pstat or .json")
            })?;
        if original != path {
            std::fs::copy(original, path)?;
        }
        return Ok(());
    }
    if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        std::fs::write(path, serde_json::to_vec_pretty(report)?)?;
        return Ok(());
    }
    if let Some(original) = report
        .pstat_file
        .as_ref()
        .filter(|original| original.is_file())
    {
        if original != path {
            std::fs::copy(original, path)?;
        }
        return Ok(());
    }
    save_python_report(report, path, python, root)
}

#[cfg(feature = "python")]
fn save_python_report(
    report: &ProfileReport,
    path: &Path,
    python: &Path,
    root: &Path,
) -> anyhow::Result<()> {
    let source = root.join(".rustphp/profiles/export.json");
    let script = helper(root)?;
    std::fs::write(&source, serde_json::to_vec(report)?)?;
    let output = rustphp_project::interpreter::interpreter_command(python)
        .arg(script)
        .arg("--rustphp-save")
        .arg(&source)
        .arg(path)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()?;
    let _ = std::fs::remove_file(source);
    anyhow::ensure!(
        output.status.success(),
        "Cannot save pstat: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileDelta {
    pub function: FunctionStats,
    pub own_delta: f64,
    pub total_delta: f64,
    pub calls_delta: i64,
}
pub fn compare(current: &ProfileReport, baseline: &ProfileReport) -> Vec<ProfileDelta> {
    let mut values = BTreeMap::<(String, usize, String), (FunctionStats, f64, f64, i128)>::new();
    for function in &current.functions {
        values.insert(
            (function.file.clone(), function.line, function.name.clone()),
            (
                function.clone(),
                function.tottime,
                function.cumtime,
                function.ncalls as i128,
            ),
        );
    }
    for function in &baseline.functions {
        let entry = values
            .entry((function.file.clone(), function.line, function.name.clone()))
            .or_insert_with(|| (function.clone(), 0.0, 0.0, 0));
        entry.1 -= function.tottime;
        entry.2 -= function.cumtime;
        entry.3 -= function.ncalls as i128;
    }
    let mut out: Vec<_> = values
        .into_values()
        .map(|(function, own_delta, total_delta, calls)| ProfileDelta {
            function,
            own_delta,
            total_delta,
            calls_delta: calls.clamp(i64::MIN as i128, i64::MAX as i128) as i64,
        })
        .collect();
    out.sort_by(|a, b| b.own_delta.total_cmp(&a.own_delta));
    out
}
#[derive(Clone, Debug, PartialEq)]
pub struct CallNode {
    pub function: usize,
    pub parent: Option<usize>,
    pub depth: usize,
    pub x: f32,
    pub width: f32,
    pub recursive: bool,
}
pub fn call_tree(
    report: &ProfileReport,
    root: Option<usize>,
    max_depth: usize,
    limit: usize,
) -> Vec<CallNode> {
    fn visit(
        report: &ProfileReport,
        index: usize,
        parent: Option<usize>,
        position: (usize, f32, f32),
        path: &mut Vec<usize>,
        out: &mut Vec<CallNode>,
        bounds: (usize, usize),
    ) {
        let (depth, x, width) = position;
        let (max_depth, limit) = bounds;
        if out.len() >= limit || depth > max_depth || width < 0.00001 {
            return;
        }
        let recursive = path.contains(&index);
        let own = out.len();
        out.push(CallNode {
            function: index,
            parent,
            depth,
            x,
            width,
            recursive,
        });
        if recursive {
            return;
        }
        path.push(index);
        let children = report.callees_of(index);
        let mut weights: Vec<_> = children
            .iter()
            .map(|(child, _)| {
                let parent = &report.functions[index];
                report.functions[*child]
                    .callers
                    .iter()
                    .find(|caller| {
                        caller.file == parent.file
                            && caller.line == parent.line
                            && caller.name == parent.name
                    })
                    .map(|caller| caller.cumtime.max(0.0))
                    .unwrap_or(0.0)
            })
            .collect();
        if weights.iter().all(|weight| *weight == 0.0) {
            for (weight, (_, calls)) in weights.iter_mut().zip(&children) {
                *weight = *calls as f64;
            }
        }
        let total: f64 = weights.iter().sum();
        let mut offset = x;
        for ((child, _), weight) in children.into_iter().zip(weights) {
            let fraction = if total > 0.0 {
                (weight / total) as f32
            } else {
                0.0
            };
            let w = width * fraction;
            visit(
                report,
                child,
                Some(own),
                (depth + 1, offset, w),
                path,
                out,
                bounds,
            );
            offset += w;
        }
        path.pop();
    }
    let roots: Vec<_> = if let Some(root) = root.filter(|root| *root < report.functions.len()) {
        vec![root]
    } else {
        let roots: Vec<_> = report
            .functions
            .iter()
            .enumerate()
            .filter(|(_, function)| function.callers.is_empty())
            .map(|(index, _)| index)
            .collect();
        if roots.is_empty() {
            report.sorted_by_cumtime().into_iter().take(1).collect()
        } else {
            roots
        }
    };
    let mut out = Vec::new();
    let total: f64 = roots
        .iter()
        .map(|root| report.functions[*root].cumtime.max(0.0))
        .sum();
    let mut x = 0.0;
    let root_count = roots.len().max(1) as f32;
    for root in roots {
        let width = if total > 0.0 {
            (report.functions[root].cumtime.max(0.0) / total) as f32
        } else {
            1.0 / root_count
        };
        visit(
            report,
            root,
            None,
            (0, x, width),
            &mut Vec::new(),
            &mut out,
            (max_depth.min(64), limit.min(10000)),
        );
        x += width;
    }
    out
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
pub fn export_svg(report: &ProfileReport, root: Option<usize>, path: &Path) -> anyhow::Result<()> {
    let nodes = call_tree(report, root, 20, 2000);
    let height = (nodes.iter().map(|node| node.depth).max().unwrap_or(0) + 1) * 36;
    let mut svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='1200' height='{height}' viewBox='0 0 1200 {height}'>"
    );
    for (node_id, node) in nodes.into_iter().enumerate() {
        let function = &report.functions[node.function];
        let ratio = if report.total_time > 0.0 {
            (function.tottime / report.total_time).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let green = (190.0 * (1.0 - ratio)) as u8;
        let x = node.x * 1200.0;
        let width = node.width * 1200.0;
        let y = node.depth * 36;
        svg.push_str(&format!("<g><title>{} — {:.6}s own / {:.6}s total</title><rect x='{x}' y='{y}' width='{width}' height='32' fill='rgb(245,{green},80)' stroke='white'/><clipPath id='n{}'><rect x='{x}' y='{y}' width='{width}' height='32'/></clipPath><text x='{}' y='{}' font-size='12' clip-path='url(#n{})'>{}{}</text></g>",escape(&function.display_name()),function.tottime,function.cumtime,node_id,x+3.0,y+21,node_id,escape(&function.name),if node.recursive{" [recursive]"}else{""}));
    }
    svg.push_str("</svg>");
    std::fs::write(path, svg)?;
    Ok(())
}

#[cfg(not(feature = "python"))]
fn import_python_report(
    _path: &Path,
    _python: &Path,
    _root: &Path,
) -> anyhow::Result<ProfileReport> {
    anyhow::bail!("Python profile import requires the python feature")
}

#[cfg(not(feature = "python"))]
fn save_python_report(
    _report: &ProfileReport,
    _path: &Path,
    _python: &Path,
    _root: &Path,
) -> anyhow::Result<()> {
    anyhow::bail!("Python profile export requires the python feature")
}

/// Resource-metric comparison. Missing functions in a top-N flat report are
/// unknown, whereas a missing function in a complete report contributed zero.
#[derive(Clone, Debug)]
pub struct MetricDelta {
    pub function: FunctionStats,
    pub calls: Option<i128>,
    pub own: Option<f64>,
    pub inclusive: Option<f64>,
}

pub fn compare_metric(
    report: &ProfileReport,
    baseline: &ProfileReport,
    key: &str,
) -> Option<Vec<MetricDelta>> {
    let current = report.metrics.iter().find(|m| m.key == key)?;
    let previous = baseline
        .metrics
        .iter()
        .find(|m| m.key == key && m.unit == current.unit)?;
    let indices = |profile: &ProfileReport| {
        profile
            .functions
            .iter()
            .enumerate()
            .map(|(i, f)| ((f.file.clone(), f.line, f.name.clone()), i))
            .collect::<BTreeMap<_, _>>()
    };
    let after = indices(report);
    let before = indices(baseline);
    let mut keys: std::collections::BTreeSet<_> = after.keys().cloned().collect();
    keys.extend(before.keys().cloned());
    Some(
        keys.into_iter()
            .map(|identity| {
                let a = after.get(&identity).copied();
                let b = before.get(&identity).copied();
                let function = a
                    .map(|i| &report.functions[i])
                    .or_else(|| b.map(|i| &baseline.functions[i]))
                    .unwrap()
                    .clone();
                let unknown = a.is_none() && report.flat || b.is_none() && baseline.flat;
                let value = |values: &[f64], index: Option<usize>| match index {
                    Some(i) => values.get(i).copied().filter(|n| n.is_finite()),
                    None => Some(0.0),
                };
                let subtract = |after: &[f64], before: &[f64]| {
                    if unknown {
                        None
                    } else {
                        value(after, a)
                            .zip(value(before, b))
                            .map(|(a, b)| a - b)
                            .filter(|n| n.is_finite())
                    }
                };
                MetricDelta {
                    function,
                    calls: (!unknown).then(|| {
                        a.map_or(0, |i| report.functions[i].ncalls as i128)
                            - b.map_or(0, |i| baseline.functions[i].ncalls as i128)
                    }),
                    own: subtract(&current.own, &previous.own),
                    inclusive: subtract(&current.inclusive, &previous.inclusive),
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod metric_comparison_tests {
    use super::*;
    #[test]
    fn flat_omissions_remain_unknown_and_matching_resources_compare() {
        let row = |name: &str| FunctionStats {
            name: name.into(),
            file: "<SPX symbol>".into(),
            ncalls: 1,
            ..Default::default()
        };
        let a = ProfileReport {
            flat: true,
            functions: vec![row("shared"), row("new")],
            metrics: vec![crate::profile::ProfileMetric {
                key: "zm".into(),
                unit: "bytes".into(),
                own: vec![8.0, 4.0],
                inclusive: vec![16.0, 4.0],
            }],
            ..Default::default()
        };
        let b = ProfileReport {
            flat: true,
            functions: vec![row("shared"), row("old")],
            metrics: vec![crate::profile::ProfileMetric {
                key: "zm".into(),
                unit: "bytes".into(),
                own: vec![3.0, 7.0],
                inclusive: vec![9.0, 7.0],
            }],
            ..Default::default()
        };
        let deltas = compare_metric(&a, &b, "zm").unwrap();
        assert_eq!(
            deltas
                .iter()
                .find(|d| d.function.name == "shared")
                .unwrap()
                .own,
            Some(5.0)
        );
        for name in ["new", "old"] {
            let row = deltas.iter().find(|d| d.function.name == name).unwrap();
            assert!(row.calls.is_none() && row.own.is_none() && row.inclusive.is_none());
        }
        assert!(compare_metric(&a, &b, "ct").is_none());
    }
}
