//! Xdebug profiler (roadmap §3.4 "Xdebug profiler"): "Run with Profile"
//! for PHP launches (`-dzend_extension=xdebug -dxdebug.mode=profile …`) and
//! reading Xdebug's cachegrind snapshots (`cachegrind.out.*`, also gzip
//! compressed) into the profiler's [`ProfileReport`], so the Profiler tool
//! window shows Execution Statistics, the Call Tree and callers/callees.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{bail, Context, Result};

use crate::profile::{CallerRef, FunctionStats, ProfileReport};

/// `-d` options that make PHP write a profile of the whole run into `dir`.
/// `load_extension`: add `zend_extension=xdebug` (when the interpreter does
/// not load Xdebug from its php.ini).
pub fn profile_options(dir: &Path, load_extension: bool) -> Vec<String> {
    let mut v = Vec::new();
    if load_extension {
        v.push("-dzend_extension=xdebug".to_string());
    }
    v.extend([
        "-dxdebug.mode=profile".to_string(),
        "-dxdebug.start_with_request=yes".to_string(),
        format!("-dxdebug.output_dir={}", dir.display()),
        "-dxdebug.profiler_output_name=cachegrind.out.%p.%r".to_string(),
    ]);
    v
}

/// Whether `php` has Xdebug loaded already (`php -m` lists it).
pub fn xdebug_loaded(php: &Path) -> bool {
    std::process::Command::new(php)
        .arg("-m")
        .stdin(std::process::Stdio::null())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == "xdebug")
        })
        .unwrap_or(false)
}

/// Whether `php` can load Xdebug (`-dzend_extension=xdebug -m`).
pub fn xdebug_loadable(php: &Path) -> bool {
    std::process::Command::new(php)
        .args(["-dzend_extension=xdebug", "-m"])
        .stdin(std::process::Stdio::null())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == "xdebug")
        })
        .unwrap_or(false)
}

/// Inserts the profile options into a PHP command line right after the
/// `php` executable (`args` are the arguments after the program). `None`
/// when `program` is not a PHP executable (a remote wrapper).
pub fn with_profile_options(
    program: &Path,
    args: &[String],
    dir: &Path,
    load_extension: bool,
) -> Option<Vec<String>> {
    let name = program.file_name()?.to_str()?.to_ascii_lowercase();
    if !(name.starts_with("php") && !name.starts_with("phpunit") && !name.starts_with("phpstan")) {
        return None;
    }
    let mut out = profile_options(dir, load_extension);
    out.extend(args.iter().cloned());
    Some(out)
}

/// The newest `cachegrind.out.*` in `dir` written at or after `since`.
pub fn newest_snapshot(dir: &Path, since: SystemTime) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("cachegrind.out")
        })
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            (modified >= since).then_some((modified, e.path()))
        })
        .max_by_key(|(m, _)| *m)
        .map(|(_, p)| p)
}

/// Reads a snapshot file (plain or gzip).
pub fn read_snapshot(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut text = String::new();
        flate2::read::MultiGzDecoder::new(&bytes[..])
            .read_to_string(&mut text)
            .with_context(|| format!("cannot decompress {}", path.display()))?;
        Ok(text)
    } else {
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Loads a snapshot into a report.
pub fn load_snapshot(path: &Path) -> Result<ProfileReport> {
    let mut report = parse_cachegrind(&read_snapshot(path)?)?;
    report.raw_file = Some(path.to_path_buf());
    Ok(report)
}

/// Loads a snapshot with a project's unambiguous PHP server path mapping.
/// When several mapped servers exist, the snapshot does not identify which
/// server wrote it, so the remote paths are left intact rather than guessed.
pub fn load_snapshot_for_project(path: &Path, root: &Path) -> Result<ProfileReport> {
    let mut report = load_snapshot(path)?;
    let settings = rustphp_project::php::PhpProjectSettings::load(root);
    let mut servers = settings
        .servers
        .iter()
        .map(|server| server.path_mappings(root))
        .filter(|mappings| !mappings.is_empty());
    if let Some(mappings) = servers.next() {
        if servers.next().is_none() {
            map_report_paths(&mut report, &mappings);
        }
    }
    Ok(report)
}

/// Maps both function locations and their caller edges, keeping built-in and
/// unmapped paths unchanged. The original snapshot location is not a PHP file.
pub fn map_report_paths(
    report: &mut ProfileReport,
    mappings: &[rustphp_project::php::remote::PathMapping],
) {
    let local = |remote: &str| {
        if !Path::new(remote).is_absolute() {
            return None;
        }
        rustphp_project::php::remote::map_to_local(mappings, remote)
            .map(|path| path.to_string_lossy().into_owned())
    };
    for function in &mut report.functions {
        if let Some(path) = local(&function.file) {
            function.file = path;
        }
        for caller in &mut function.callers {
            if let Some(path) = local(&caller.file) {
                caller.file = path;
            }
        }
    }
}

/// Whether a file name looks like an Xdebug / callgrind snapshot.
pub fn is_snapshot_name(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.starts_with("cachegrind.out")
            || n.starts_with("callgrind.out")
            || n.ends_with(".cachegrind")
    })
}

/// Seconds per unit of the time event (`Time_(10ns)` → 1e-8).
fn time_scale(event: &str) -> f64 {
    let unit = event
        .split_once('(')
        .map(|(_, u)| u.trim_end_matches(')').to_ascii_lowercase())
        .unwrap_or_default();
    match unit.as_str() {
        "10ns" => 1e-8,
        "ns" => 1e-9,
        "100ns" => 1e-7,
        "µs" | "us" | "microseconds" => 1e-6,
        "ms" => 1e-3,
        "s" => 1.0,
        // Xdebug 2 wrote plain `Time` in 100 ns units.
        _ => 1e-7,
    }
}

/// `(1) name` / `(1)` / `name` → the name, recording compressed names.
fn name(table: &mut HashMap<String, String>, value: &str) -> String {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('(') {
        if let Some((id, tail)) = rest.split_once(')') {
            let tail = tail.trim();
            if tail.is_empty() {
                return table.get(id).cloned().unwrap_or_else(|| format!("({id})"));
            }
            table.insert(id.to_string(), tail.to_string());
            return tail.to_string();
        }
    }
    value.to_string()
}

#[derive(Default)]
struct Acc {
    file: String,
    name: String,
    line: usize,
    self_cost: u64,
    invocations: u64,
    /// Outgoing edges: callee key → (calls, inclusive cost).
    callees: HashMap<(String, String), (u64, u64)>,
}

/// Parses the cachegrind format Xdebug writes (one block per invocation:
/// `fl=`/`fn=`, self cost lines, then `cfl=`/`cfn=`/`calls=` followed by the
/// call's inclusive cost), with name compression. Times become seconds;
/// memory is not kept. Built-in functions (`php:internal`) get the file `~`.
/// A recursive function's total time counts its recursion once.
pub fn parse_cachegrind(text: &str) -> Result<ProfileReport> {
    let mut files: HashMap<String, String> = HashMap::new();
    let mut fns: HashMap<String, String> = HashMap::new();
    let mut scale = None;
    let mut time_index = 0usize;
    let mut summary: Option<f64> = None;
    let mut acc: HashMap<(String, String), Acc> = HashMap::new();
    let mut order: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, String)> = None;
    let mut fl = String::new();
    let mut cfl: Option<String> = None;
    let mut pending_call: Option<((String, String), u64)> = None;
    let mut new_block = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(events) = line.strip_prefix("events:") {
            let events: Vec<&str> = events.split_whitespace().collect();
            time_index = events
                .iter()
                .position(|e| e.starts_with("Time"))
                .unwrap_or(0);
            scale = Some(time_scale(
                events.get(time_index).copied().unwrap_or("Time"),
            ));
            continue;
        }
        if let Some(s) = line.strip_prefix("summary:") {
            summary = s
                .split_whitespace()
                .nth(time_index)
                .and_then(|v| v.parse::<f64>().ok());
            continue;
        }
        if let Some(v) = line
            .strip_prefix("fl=")
            .or_else(|| line.strip_prefix("fi="))
            .or_else(|| line.strip_prefix("fe="))
        {
            let is_fl = line.starts_with("fl=");
            let f = name(&mut files, v);
            if is_fl {
                fl = f;
                new_block = true;
            }
            continue;
        }
        if let Some(v) = line.strip_prefix("fn=") {
            let n = name(&mut fns, v);
            let key = (fl.clone(), n.clone());
            if !acc.contains_key(&key) {
                order.push(key.clone());
            }
            let entry = acc.entry(key.clone()).or_insert_with(|| Acc {
                file: fl.clone(),
                name: n,
                ..Default::default()
            });
            if new_block || current.as_ref() != Some(&key) {
                entry.invocations += 1;
            }
            new_block = false;
            current = Some(key);
            cfl = None;
            continue;
        }
        if let Some(v) = line
            .strip_prefix("cfl=")
            .or_else(|| line.strip_prefix("cfi="))
        {
            cfl = Some(name(&mut files, v));
            continue;
        }
        if let Some(v) = line.strip_prefix("cfn=") {
            let callee = name(&mut fns, v);
            let callee_file = cfl.clone().unwrap_or_else(|| fl.clone());
            pending_call = Some(((callee_file, callee), 0));
            continue;
        }
        if let Some(v) = line.strip_prefix("calls=") {
            let count = v
                .split_whitespace()
                .next()
                .and_then(|c| c.parse().ok())
                .unwrap_or(1);
            if let Some((_, c)) = pending_call.as_mut() {
                *c = count;
            }
            continue;
        }
        if line.contains(':')
            && !line.starts_with(|c: char| c.is_ascii_digit() || c == '+' || c == '-' || c == '*')
        {
            // Header lines (`version:`, `cmd:`, `positions:` …).
            continue;
        }
        // A cost line: `<line> <time> [<memory>]`.
        let mut parts = line.split_whitespace();
        let position = parts.next().unwrap_or("0");
        let costs: Vec<u64> = parts.map(|p| p.parse().unwrap_or(0)).collect();
        let time = costs.get(time_index).copied().unwrap_or(0);
        let Some(key) = current.clone() else { continue };
        let Some(entry) = acc.get_mut(&key) else {
            continue;
        };
        match pending_call.take() {
            Some((callee, calls)) => {
                let edge = entry.callees.entry(callee).or_default();
                edge.0 += calls.max(1);
                edge.1 += time;
            }
            None => {
                entry.self_cost += time;
                let line_no = position
                    .trim_start_matches(['+', '-'])
                    .parse::<usize>()
                    .unwrap_or(0);
                if entry.line == 0 || (line_no > 0 && line_no < entry.line) {
                    entry.line = line_no;
                }
            }
        }
    }
    let Some(scale) = scale else {
        bail!("not a cachegrind profile (no `events:` line)");
    };
    if acc.is_empty() {
        bail!("the profile contains no functions");
    }
    // Incoming edges (callers) per callee.
    let mut callers: HashMap<(String, String), Vec<CallerRef>> = HashMap::new();
    let mut incoming_calls: HashMap<(String, String), u64> = HashMap::new();
    for key in &order {
        let a = &acc[key];
        for (callee, (calls, inclusive)) in &a.callees {
            *incoming_calls.entry(callee.clone()).or_default() += calls;
            callers.entry(callee.clone()).or_default().push(CallerRef {
                file: display_file(&a.file),
                line: a.line,
                name: a.name.clone(),
                ncalls: *calls,
                primitive_calls: *calls,
                tottime: 0.0,
                cumtime: *inclusive as f64 * scale,
            });
        }
    }
    let mut functions = Vec::new();
    for key in &order {
        let a = &acc[key];
        let outgoing: u64 = a
            .callees
            .iter()
            .filter(|(callee, _)| *callee != key)
            .map(|(_, (_, inclusive))| *inclusive)
            .sum();
        let calls = incoming_calls
            .get(key)
            .copied()
            .unwrap_or(0)
            .max(a.invocations)
            .max(1);
        let recursive_calls = a.callees.get(key).map_or(0, |(c, _)| *c);
        let mut caller_refs = callers.remove(key).unwrap_or_default();
        caller_refs.sort_by(|x, y| y.cumtime.total_cmp(&x.cumtime));
        functions.push(FunctionStats {
            file: display_file(&a.file),
            line: a.line,
            name: a.name.clone(),
            ncalls: calls,
            primitive_calls: calls.saturating_sub(recursive_calls).max(1),
            tottime: a.self_cost as f64 * scale,
            cumtime: (a.self_cost + outgoing) as f64 * scale,
            callers: caller_refs,
        });
    }
    let total_time = functions.iter().map(|f| f.tottime).sum();
    let total_calls = functions.iter().map(|f| f.ncalls).sum();
    Ok(ProfileReport {
        engine: "xdebug".into(),
        functions,
        total_time,
        total_calls,
        elapsed: summary.map(|s| s * scale).unwrap_or(total_time),
        ..Default::default()
    })
}

fn display_file(file: &str) -> String {
    if file == "php:internal" || file.is_empty() {
        "~".into()
    } else {
        file.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "version: 1\ncreator: xdebug 3.5.3 (PHP 8.4.27)\ncmd: /p/a.php\npart: 1\npositions: line\n\nevents: Time_(10ns) Memory_(bytes)\n\nfl=(1) php:internal\nfn=(1) php::strlen\n3 100 0\n\nfl=(2) /p/a.php\nfn=(2) helper\n3 200 0\ncfl=(1)\ncfn=(1)\ncalls=1 0 0\n3 100 0\n\nfl=(2)\nfn=(3) rec\n5 50 0\n\nfl=(2)\nfn=(3)\n5 70 0\ncfl=(2)\ncfn=(3)\ncalls=1 0 0\n5 50 0\n\nfl=(2)\nfn=(4) {main}\n1 1000 0\ncfl=(2)\ncfn=(2)\ncalls=1 0 0\n7 300 0\ncfl=(2)\ncfn=(3)\ncalls=1 0 0\n8 120 0\n\nsummary: 1420 0\n";

    #[test]
    fn parses_blocks_edges_and_compressed_names() {
        let r = parse_cachegrind(SAMPLE).unwrap();
        assert_eq!(r.engine, "xdebug");
        let f = |n: &str| r.functions.iter().find(|f| f.name == n).unwrap();
        let strlen = f("php::strlen");
        assert_eq!(strlen.file, "~");
        assert!(strlen.is_builtin());
        assert_eq!(strlen.ncalls, 1);
        assert!((strlen.tottime - 100e-8).abs() < 1e-12);
        assert_eq!(strlen.callers[0].name, "helper");
        let helper = f("helper");
        assert_eq!(helper.line, 3);
        assert!((helper.cumtime - 300e-8).abs() < 1e-12);
        let rec = f("rec");
        assert_eq!(rec.ncalls, 2);
        assert_eq!(rec.primitive_calls, 1);
        assert!((rec.tottime - 120e-8).abs() < 1e-12);
        // Recursion counted once.
        assert!((rec.cumtime - 120e-8).abs() < 1e-12);
        let main = f("{main}");
        assert!((main.cumtime - 1420e-8).abs() < 1e-12);
        assert!((r.elapsed - 1420e-8).abs() < 1e-12);
        assert!((r.total_time - 1420e-8).abs() < 1e-12);
        assert_eq!(
            r.callees_of(r.find("/p/a.php", 1, "{main}").unwrap()).len(),
            2
        );
        assert!(parse_cachegrind("hello").is_err());
    }

    #[test]
    fn imported_remote_snapshot_maps_functions_and_caller_edges() {
        use rustphp_project::php::{PhpProjectSettings, PhpServer};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let snapshot = root.join("cachegrind.out.remote");
        std::fs::write(&snapshot, SAMPLE.replace("/p/a.php", "/srv/app/a.php")).unwrap();
        let mut settings = PhpProjectSettings::load(root);
        settings.servers.push(PhpServer {
            name: "remote".into(),
            use_path_mappings: true,
            mappings: vec![("$PROJECT_DIR$".into(), "/srv/app".into())],
            ..Default::default()
        });
        settings.save(root).unwrap();
        let report = load_snapshot_for_project(&snapshot, root).unwrap();
        let helper = report
            .functions
            .iter()
            .find(|f| f.name == "helper")
            .unwrap();
        assert_eq!(helper.file, root.join("a.php").to_string_lossy());
        let main = report
            .functions
            .iter()
            .find(|f| f.name == "{main}")
            .unwrap();
        assert_eq!(main.file, root.join("a.php").to_string_lossy());
        assert_eq!(helper.callers[0].file, main.file);
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "php::strlen")
                .unwrap()
                .file,
            "~"
        );
        assert_eq!(report.raw_file.as_deref(), Some(snapshot.as_path()));

        settings.servers.push(PhpServer {
            name: "another".into(),
            use_path_mappings: true,
            mappings: vec![("$PROJECT_DIR$/other".into(), "/srv/app".into())],
            ..Default::default()
        });
        settings.save(root).unwrap();
        let ambiguous = load_snapshot_for_project(&snapshot, root).unwrap();
        assert_eq!(
            ambiguous
                .functions
                .iter()
                .find(|f| f.name == "helper")
                .unwrap()
                .file,
            "/srv/app/a.php"
        );
    }

    #[test]
    fn more_specific_remote_mapping_wins_and_unmapped_sources_stay_remote() {
        use rustphp_project::php::remote::PathMapping;

        let mut report = parse_cachegrind(SAMPLE).unwrap();
        let mappings = [
            PathMapping::new("/project", "/p"),
            PathMapping::new("/vendor/library", "/p/vendor"),
        ];
        report
            .functions
            .iter_mut()
            .find(|f| f.name == "helper")
            .unwrap()
            .file = "/p/vendor/package.php".into();
        map_report_paths(&mut report, &mappings);
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "helper")
                .unwrap()
                .file,
            "/vendor/library/package.php"
        );
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "php::strlen")
                .unwrap()
                .file,
            "~"
        );
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "{main}")
                .unwrap()
                .file,
            "/project/a.php"
        );
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "helper")
                .unwrap()
                .callers[0]
                .file,
            "/project/a.php"
        );
    }

    #[test]
    fn options_and_names() {
        let dir = Path::new("/tmp/x");
        let args = with_profile_options(Path::new("/usr/bin/php8.4"), &["a.php".into()], dir, true)
            .unwrap();
        assert_eq!(args[0], "-dzend_extension=xdebug");
        assert!(args.contains(&"-dxdebug.mode=profile".to_string()));
        assert!(args.contains(&"-dxdebug.output_dir=/tmp/x".to_string()));
        assert_eq!(args.last().unwrap(), "a.php");
        assert!(with_profile_options(Path::new("/usr/bin/docker"), &[], dir, true).is_none());
        assert!(!profile_options(dir, false)[0].contains("zend_extension"));
        assert!(is_snapshot_name(Path::new("/x/cachegrind.out.123.gz")));
        assert!(!is_snapshot_name(Path::new("/x/a.php")));
        assert_eq!(time_scale("Time_(10ns)"), 1e-8);
        assert_eq!(time_scale("Time_(µs)"), 1e-6);
    }
}
