//! Xdebug profiler (roadmap §3.4 "Xdebug profiler"): "Run with Profile"
//! for PHP launches (`-dzend_extension=xdebug -dxdebug.mode=profile …`) and
//! reading Xdebug's cachegrind snapshots (`cachegrind.out.*`, also gzip
//! compressed) into the profiler's [`ProfileReport`], so the Profiler tool
//! window shows Execution Statistics, the Call Tree and callers/callees.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, Context, Result};
use rustphp_project::php::remote::{CommandLine, PhpTarget};
use rustphp_project::php::PhpInterpreter;

use crate::profile::{CallerRef, FunctionStats, ProfileReport};

/// Maximum wire size of one remote cachegrind snapshot (including gzip data).
pub const REMOTE_SNAPSHOT_LIMIT: usize = 8 * 1024 * 1024;
/// Deadline for the entire remote transport, including connection and transfer.
pub const REMOTE_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(30);

// The path is passed as hex data after `--`, never interpolated into PHP or a
// remote shell. PHP also checks the type and size before it starts streaming.
const REMOTE_READER: &str = r#"$p=hex2bin($argv[1]??''); if ($p===false || !is_file($p) || !str_starts_with(basename($p),'cachegrind.out')) {fwrite(STDERR,'Invalid cachegrind snapshot'); exit(2);} $f=@fopen($p,'rb'); if ($f===false) {fwrite(STDERR,'Cannot open snapshot'); exit(2);} $n=0; while (!feof($f)) {$b=fread($f,min(65536,8388609-$n)); if ($b===false) {exit(2);} $l=strlen($b); $n+=$l; if ($n>8388608) {fwrite(STDERR,'Snapshot exceeds 8 MiB'); exit(3);} $o=0; while ($o<$l) {$w=fwrite(STDOUT,substr($b,$o)); if ($w===false || $w===0) {exit(2);} $o+=$w;} if (!$l && !feof($f)) {exit(2);}}"#;

/// Execution seam for remote-reader fixtures; implementations must honor the
/// supplied limit, deadline and cancellation flag while reading stdout.
pub trait RemoteSnapshotExecutor {
    fn execute(
        &self,
        command: CommandLine,
        limit: usize,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> Result<Vec<u8>>;
}

/// Streams a remote snapshot with a bounded stdout buffer and kills the child
/// on cancellation, deadline or excess output. Stderr is drained separately so
/// a noisy transport cannot block the stdout reader.
pub struct ProcessSnapshotExecutor;

impl RemoteSnapshotExecutor for ProcessSnapshotExecutor {
    fn execute(
        &self,
        command: CommandLine,
        limit: usize,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> Result<Vec<u8>> {
        self.execute_with_helper(command, limit, timeout, cancelled, None)
    }
}

impl ProcessSnapshotExecutor {
    fn execute_with_helper(
        &self,
        command: CommandLine,
        limit: usize,
        timeout: Duration,
        cancelled: &AtomicBool,
        helper: Option<&Path>,
    ) -> Result<Vec<u8>> {
        if cancelled.load(Ordering::Relaxed) {
            bail!("remote snapshot retrieval cancelled");
        }
        let mut process = command.to_command();
        let credentials = match helper {
            Some(helper) => command.prepare_credentials_with_helper(&mut process, helper),
            None => command.prepare_credentials(&mut process),
        }
        .map_err(anyhow::Error::msg)?;
        process
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::ProcessTree::prepare(&mut process);
        let mut child = process
            .spawn()
            .context("cannot start remote PHP snapshot reader")?;
        let tree = match crate::ProcessTree::new(&mut child) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        };
        struct ReaderOwner {
            child: std::process::Child,
            tree: crate::ProcessTree,
        }
        impl Drop for ReaderOwner {
            fn drop(&mut self) {
                self.tree.force(&mut self.child);
            }
        }
        let stdout = child.stdout.take().context("missing snapshot stdout")?;
        let stderr = child.stderr.take().context("missing snapshot stderr")?;
        let oversized = Arc::new(AtomicBool::new(false));
        let too_large = Arc::clone(&oversized);
        let output = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.take(limit as u64 + 1).read_to_end(&mut bytes);
            if bytes.len() > limit {
                too_large.store(true, Ordering::Relaxed);
            }
            read.map(|_| bytes)
        });
        let errors = std::thread::spawn(move || {
            let mut stderr = stderr;
            let mut message = Vec::new();
            let read = (&mut stderr).take(4096).read_to_end(&mut message);
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            read.map(|_| message)
        });
        let mut owner = ReaderOwner { child, tree };
        let deadline = Instant::now() + timeout;
        let status = loop {
            if cancelled.load(Ordering::Relaxed)
                || Instant::now() >= deadline
                || oversized.load(Ordering::Relaxed)
            {
                owner.tree.request_force();
            }
            if let Some(status) = owner
                .tree
                .poll(&mut owner.child)
                .context("cannot poll remote PHP reader")?
            {
                break status;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        drop(owner);
        let bytes = output
            .join()
            .map_err(|_| anyhow::anyhow!("snapshot reader panicked"))??;
        let message = errors
            .join()
            .map_err(|_| anyhow::anyhow!("snapshot stderr reader panicked"))??;
        if cancelled.load(Ordering::Relaxed) {
            bail!("remote snapshot retrieval cancelled");
        }
        if bytes.len() > limit {
            bail!("remote snapshot exceeds 8 MiB");
        }
        if Instant::now() >= deadline {
            bail!("remote snapshot retrieval timed out");
        }
        if let Some(reason) = credentials
            .as_ref()
            .and_then(|bridge| bridge.failure_reason())
        {
            bail!(reason);
        }
        if !status.success() {
            bail!(
                "remote PHP snapshot reader failed: {}",
                String::from_utf8_lossy(&message).trim()
            );
        }
        Ok(bytes)
    }
}

/// Retrieve one remote cachegrind snapshot as raw bytes (plain or gzip).
/// The caller chooses a configured remote interpreter and its remote path;
/// it may persist the returned bytes and use the existing local parser.
pub fn read_remote_snapshot(
    interpreter: &PhpInterpreter,
    project_root: &Path,
    remote_path: &str,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>> {
    read_remote_snapshot_with_executor(
        interpreter,
        project_root,
        remote_path,
        cancelled,
        &ProcessSnapshotExecutor,
    )
}

/// Executor-injected variant for tests and alternate noninteractive transports.
pub fn read_remote_snapshot_with_executor(
    interpreter: &PhpInterpreter,
    project_root: &Path,
    remote_path: &str,
    cancelled: &AtomicBool,
    executor: &dyn RemoteSnapshotExecutor,
) -> Result<Vec<u8>> {
    if !matches!(
        interpreter.target,
        PhpTarget::Ssh(_)
            | PhpTarget::Docker(_)
            | PhpTarget::ContainerExec(_)
            | PhpTarget::Compose(_)
            | PhpTarget::Wsl(_)
    ) {
        bail!("snapshot retrieval requires an SSH, Docker, Compose or WSL interpreter");
    }
    if remote_path.len() > 4096
        || !remote_path.starts_with('/')
        || remote_path.contains('\0')
        || !Path::new(remote_path)
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("cachegrind.out"))
    {
        bail!("expected an absolute remote cachegrind snapshot path");
    }
    if cancelled.load(Ordering::Relaxed) {
        bail!("remote snapshot retrieval cancelled");
    }
    let encoded = remote_path
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let args = [
        "-dxdebug.mode=off".to_string(),
        "-r".to_string(),
        REMOTE_READER.to_string(),
        "--".to_string(),
        encoded,
    ];
    // Do not pass the raw absolute path to command_line: that API remaps
    // absolute argv paths intended to be local project files.
    let command = interpreter
        .command_line(project_root, &args, None)
        .map_err(anyhow::Error::msg)?;
    let bytes = executor.execute(
        command,
        REMOTE_SNAPSHOT_LIMIT,
        REMOTE_SNAPSHOT_TIMEOUT,
        cancelled,
    )?;
    anyhow::ensure!(
        bytes.len() <= REMOTE_SNAPSHOT_LIMIT,
        "remote snapshot exceeds 8 MiB"
    );
    Ok(bytes)
}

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
    read_snapshot_limited(path, REMOTE_SNAPSHOT_LIMIT, 64 * 1024 * 1024)
}

fn read_snapshot_limited(
    path: &Path,
    compressed_limit: usize,
    expanded_limit: usize,
) -> Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut header = Vec::with_capacity(2);
    (&mut file).take(2).read_to_end(&mut header)?;
    let gzip = header == [0x1f, 0x8b];
    let limit = if gzip {
        compressed_limit
    } else {
        expanded_limit
    };
    anyhow::ensure!(
        file.metadata()?.len() <= limit as u64,
        "cachegrind snapshot exceeds the input size limit"
    );
    let mut bytes = header;
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= limit,
        "cachegrind snapshot exceeds the input size limit"
    );
    if gzip {
        let mut decoded = Vec::new();
        flate2::read::MultiGzDecoder::new(&bytes[..])
            .take(expanded_limit as u64 + 1)
            .read_to_end(&mut decoded)
            .context("cannot decompress cachegrind snapshot")?;
        anyhow::ensure!(
            decoded.len() <= expanded_limit,
            "expanded cachegrind snapshot exceeds the size limit"
        );
        String::from_utf8(decoded).context("cachegrind snapshot is not UTF-8")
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
    load_snapshot_for_project_server(path, root, None)
}

/// Uses the named PHP server's mappings, or the single mapped server if no
/// server is selected. A missing or ambiguous explicit choice is an error.
pub fn load_snapshot_for_project_server(
    path: &Path,
    root: &Path,
    server_name: Option<&str>,
) -> Result<ProfileReport> {
    let mut report = load_snapshot(path)?;
    let settings = rustphp_project::php::PhpProjectSettings::load(root);
    let servers: Vec<_> = settings
        .servers
        .iter()
        .map(|server| (server.name.as_str(), server.path_mappings(root)))
        .filter(|(_, mappings)| !mappings.is_empty())
        .collect();
    let mappings = if let Some(name) = server_name {
        let mut matches = servers.iter().filter(|(server, _)| *server == name);
        let selected = matches.next().ok_or_else(|| {
            anyhow::anyhow!("PHP server '{name}' has no configured path mappings")
        })?;
        anyhow::ensure!(
            matches.next().is_none(),
            "More than one PHP server named '{name}'"
        );
        Some(&selected.1)
    } else if servers.len() == 1 {
        Some(&servers[0].1)
    } else {
        None
    };
    if let Some(mappings) = mappings {
        map_report_paths(&mut report, mappings);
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
struct EdgeCost {
    calls: u64,
    time: u64,
    memory: Option<i64>,
}

#[derive(Default)]
struct Acc {
    file: String,
    name: String,
    line: usize,
    self_cost: u64,
    self_memory: Option<i64>,
    invocations: u64,
    /// Outgoing edges: callee key → cost of that call.
    callees: HashMap<(String, String), EdgeCost>,
}

/// Parses the cachegrind format Xdebug writes (one block per invocation:
/// `fl=`/`fn=`, self cost lines, then `cfl=`/`cfn=`/`calls=` followed by the
/// call's inclusive cost), with name compression. Times become seconds;
/// signed memory deltas remain bytes when the event is recorded. Built-in
/// functions (`php:internal`) get the file `~`.
/// A recursive function's total time counts its recursion once.
pub fn parse_cachegrind(text: &str) -> Result<ProfileReport> {
    let mut files: HashMap<String, String> = HashMap::new();
    let mut fns: HashMap<String, String> = HashMap::new();
    let mut scale = None;
    let mut time_index = 0usize;
    let mut memory_index = None;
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
            memory_index = events.iter().position(|e| e.starts_with("Memory"));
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
        // A cost line: `<line> <time> [<memory>]`, in `events:` order.
        let mut parts = line.split_whitespace();
        let position = parts.next().unwrap_or("0");
        let costs: Vec<&str> = parts.collect();
        let time = costs
            .get(time_index)
            .and_then(|cost| cost.parse::<u64>().ok())
            .unwrap_or(0);
        let memory = memory_index
            .and_then(|index| costs.get(index))
            .and_then(|cost| cost.parse::<i64>().ok());
        let Some(key) = current.clone() else { continue };
        let Some(entry) = acc.get_mut(&key) else {
            continue;
        };
        match pending_call.take() {
            Some((callee, calls)) => {
                let edge = entry.callees.entry(callee).or_default();
                edge.calls += calls.max(1);
                edge.time += time;
                if let Some(memory) = memory {
                    *edge.memory.get_or_insert(0) += memory;
                }
            }
            None => {
                entry.self_cost += time;
                if let Some(memory) = memory {
                    *entry.self_memory.get_or_insert(0) += memory;
                }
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
        for (callee, edge) in &a.callees {
            *incoming_calls.entry(callee.clone()).or_default() += edge.calls;
            callers.entry(callee.clone()).or_default().push(CallerRef {
                file: display_file(&a.file),
                line: a.line,
                name: a.name.clone(),
                ncalls: edge.calls,
                primitive_calls: edge.calls,
                tottime: 0.0,
                cumtime: edge.time as f64 * scale,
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
            .map(|(_, edge)| edge.time)
            .sum();
        let outgoing_memory = a
            .callees
            .iter()
            .filter(|(callee, _)| *callee != key)
            .filter_map(|(_, edge)| edge.memory)
            .reduce(|a, b| a + b);
        let total_memory = match (a.self_memory, outgoing_memory) {
            (Some(own), Some(outgoing)) => Some(own + outgoing),
            (own, outgoing) => own.or(outgoing),
        };
        let calls = incoming_calls
            .get(key)
            .copied()
            .unwrap_or(0)
            .max(a.invocations)
            .max(1);
        let recursive_calls = a.callees.get(key).map_or(0, |edge| edge.calls);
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
            own_memory_bytes: a.self_memory,
            total_memory_bytes: total_memory,
            peak_memory_bytes: None,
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

    #[cfg(unix)]
    #[test]
    fn saved_password_snapshot_reader_preserves_binary_gzip_and_retires_bridge() {
        use crate::php::interpreter::ssh_fixture as fixture;
        let Some(php) = which::which("php").ok() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (ssh, helper) = fixture::scripts(dir.path());
        let interpreter = fixture::interpreter(dir.path(), &php);
        let mut command = interpreter
            .command_line(
                dir.path(),
                &["-r".into(), "echo gzencode('snapshot fixture');".into()],
                None,
            )
            .unwrap();
        command.program = ssh;
        command.env.extend(fixture::env(dir.path()));
        let bytes = ProcessSnapshotExecutor
            .execute_with_helper(
                command,
                1024,
                Duration::from_secs(5),
                &AtomicBool::new(false),
                Some(&helper),
            )
            .unwrap();
        assert!(bytes.starts_with(&[0x1f, 0x8b]));
        let mut decoded = String::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .read_to_string(&mut decoded)
            .unwrap();
        assert_eq!(decoded, "snapshot fixture");
    }

    #[test]
    fn snapshot_reader_bounds_compressed_input_and_expanded_gzip() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cachegrind.out.fixture.gz");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&vec![b'x'; 4096]).unwrap();
        let bytes = encoder.finish().unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(read_snapshot_limited(&path, bytes.len(), 1024)
            .unwrap_err()
            .to_string()
            .contains("expanded"));
        assert!(read_snapshot_limited(&path, bytes.len() - 1, 8192)
            .unwrap_err()
            .to_string()
            .contains("input size"));
        assert_eq!(
            read_snapshot_limited(&path, bytes.len(), 4096)
                .unwrap()
                .len(),
            4096
        );
        std::fs::write(&path, b"ordinary snapshot").unwrap();
        assert!(read_snapshot_limited(&path, 1024, 4).is_err());
    }

    #[test]
    fn remote_reader_uses_structured_transport_and_bounded_executor() {
        use rustphp_project::php::remote::{
            ComposeTarget, DockerTarget, SshAuth, SshTarget, WslTarget,
        };
        use std::sync::Mutex;

        struct Fake(Mutex<Vec<CommandLine>>, Vec<u8>);
        impl RemoteSnapshotExecutor for Fake {
            fn execute(
                &self,
                line: CommandLine,
                limit: usize,
                timeout: Duration,
                _: &AtomicBool,
            ) -> Result<Vec<u8>> {
                assert_eq!(limit, REMOTE_SNAPSHOT_LIMIT);
                assert_eq!(timeout, REMOTE_SNAPSHOT_TIMEOUT);
                self.0.lock().unwrap().push(line);
                Ok(self.1.clone())
            }
        }
        let root = Path::new("/project");
        let path = "/tmp/cachegrind.out.$(touch-pwned)'\\n";
        let fake = Fake(Mutex::new(Vec::new()), SAMPLE.as_bytes().to_vec());
        let targets = [
            PhpTarget::Ssh(SshTarget {
                host: "password-fixture.invalid".into(),
                auth: SshAuth::Password,
                ..Default::default()
            }),
            PhpTarget::Ssh(SshTarget {
                host: "example.test".into(),
                ..Default::default()
            }),
            PhpTarget::Docker(DockerTarget {
                image: "php:8-cli".into(),
                ..Default::default()
            }),
            PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                ..Default::default()
            }),
            PhpTarget::Wsl(WslTarget::default()),
        ];
        for target in targets {
            let mut interpreter = PhpInterpreter::remote("remote", target, "php");
            interpreter
                .options
                .push(rustphp_project::php::IniDirective::new(
                    "memory_limit",
                    "64M",
                ));
            let bytes = read_remote_snapshot_with_executor(
                &interpreter,
                root,
                path,
                &AtomicBool::new(false),
                &fake,
            )
            .unwrap();
            assert_eq!(bytes, SAMPLE.as_bytes());
        }
        for line in fake.0.lock().unwrap().iter() {
            let argv = line.args.join(" ");
            assert!(!argv.contains(path));
            assert!(!argv.contains("touch-pwned"));
            assert!(argv.contains("hex2bin"));
            assert!(argv.contains("-dxdebug.mode=off"));
            assert!(argv.contains("memory_limit=64M"));
            assert!(argv.contains("--"));
            assert!(argv.contains(
                &path
                    .as_bytes()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ));
        }
        assert_eq!(fake.0.lock().unwrap().len(), 5);
        assert!(fake.0.lock().unwrap()[0].password_key.is_some());
    }

    #[test]
    fn remote_reader_rejects_bad_paths_cancelled_and_unbounded_executors() {
        use rustphp_project::php::remote::{DockerTarget, SshAuth, SshTarget};
        struct Oversized;
        impl RemoteSnapshotExecutor for Oversized {
            fn execute(
                &self,
                _: CommandLine,
                _: usize,
                _: Duration,
                _: &AtomicBool,
            ) -> Result<Vec<u8>> {
                Ok(vec![0; REMOTE_SNAPSHOT_LIMIT + 1])
            }
        }
        let root = Path::new("/project");
        let interpreter = PhpInterpreter::remote(
            "docker",
            PhpTarget::Docker(DockerTarget {
                image: "php:8-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        let cancelled = AtomicBool::new(false);
        for path in [
            "relative/cachegrind.out.1",
            "/tmp/other",
            "/tmp/cachegrind.out.1\0x",
        ] {
            assert!(read_remote_snapshot_with_executor(
                &interpreter,
                root,
                path,
                &cancelled,
                &Oversized
            )
            .is_err());
        }
        assert!(read_remote_snapshot_with_executor(
            &interpreter,
            root,
            "/tmp/cachegrind.out.1",
            &cancelled,
            &Oversized
        )
        .is_err());
        cancelled.store(true, Ordering::Relaxed);
        assert!(read_remote_snapshot_with_executor(
            &interpreter,
            root,
            "/tmp/cachegrind.out.1",
            &cancelled,
            &Oversized
        )
        .is_err());
        let ssh = PhpInterpreter::remote(
            "password",
            PhpTarget::Ssh(SshTarget {
                host: "example.test".into(),
                auth: SshAuth::Password,
                ..Default::default()
            }),
            "php",
        );
        assert!(read_remote_snapshot_with_executor(
            &ssh,
            root,
            "/tmp/cachegrind.out.1",
            &AtomicBool::new(false),
            &Oversized
        )
        .is_err());
    }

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
    fn memory_event_order_and_signed_deltas_preserve_time_and_calls() {
        let text = "events: Memory_(bytes) Time_(10ns)\nfl=/p/app.php\nfn=leaf\n2 -24 20\n3 0 30\nfl=/p/app.php\nfn=root\n1 100 100\ncfl=/p/app.php\ncfn=leaf\ncalls=2 0 0\n4 40 50\n";
        let report = parse_cachegrind(text).unwrap();
        let leaf = report.functions.iter().find(|f| f.name == "leaf").unwrap();
        assert_eq!(
            (leaf.own_memory_bytes, leaf.total_memory_bytes),
            (Some(-24), Some(-24))
        );
        assert_eq!(leaf.ncalls, 2);
        assert!((leaf.tottime - 50e-8).abs() < 1e-12);
        let root = report.functions.iter().find(|f| f.name == "root").unwrap();
        assert_eq!(
            (root.own_memory_bytes, root.total_memory_bytes),
            (Some(100), Some(140))
        );
        assert_eq!(root.ncalls, 1);
        assert!((root.cumtime - 150e-8).abs() < 1e-12);
        assert!((report.total_time - 150e-8).abs() < 1e-12);
    }

    #[test]
    fn missing_and_partial_memory_events_remain_unknown_not_zero() {
        let only_time = parse_cachegrind("events: Time_(10ns)\nfl=/p/a.php\nfn=a\n1 25\n").unwrap();
        assert_eq!(only_time.functions[0].own_memory_bytes, None);
        assert_eq!(only_time.functions[0].total_memory_bytes, None);
        assert_eq!(only_time.functions[0].ncalls, 1);
        assert!((only_time.total_time - 25e-8).abs() < 1e-12);

        let partial = parse_cachegrind("events: Time_(10ns) Memory_(bytes)\nfl=/p/a.php\nfn=a\n1 25\nfl=/p/a.php\nfn=b\n2 30 -8\n").unwrap();
        let a = partial.functions.iter().find(|f| f.name == "a").unwrap();
        let b = partial.functions.iter().find(|f| f.name == "b").unwrap();
        assert_eq!((a.own_memory_bytes, a.total_memory_bytes), (None, None));
        assert_eq!(
            (b.own_memory_bytes, b.total_memory_bytes),
            (Some(-8), Some(-8))
        );
        assert_eq!((a.ncalls, b.ncalls), (1, 1));
        assert!((partial.total_time - 55e-8).abs() < 1e-12);
        let serialized = serde_json::to_value(a).unwrap();
        assert!(serialized.get("own_memory_bytes").is_none());
        let restored: FunctionStats = serde_json::from_value(serialized).unwrap();
        assert_eq!(restored.own_memory_bytes, None);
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
        let selected = load_snapshot_for_project_server(&snapshot, root, Some("another")).unwrap();
        let helper = selected
            .functions
            .iter()
            .find(|f| f.name == "helper")
            .unwrap();
        assert_eq!(helper.file, root.join("other/a.php").to_string_lossy());
        assert_eq!(
            helper.callers[0].file,
            root.join("other/a.php").to_string_lossy()
        );
        assert!(load_snapshot_for_project_server(&snapshot, root, Some("missing")).is_err());

        settings.servers[0]
            .mappings
            .push(("$PROJECT_DIR$/vendor".into(), "/srv/app/vendor".into()));
        settings.save(root).unwrap();
        std::fs::write(
            &snapshot,
            SAMPLE.replace("/p/a.php", "/srv/app/vendor/a.php"),
        )
        .unwrap();
        let nested = load_snapshot_for_project_server(&snapshot, root, Some("remote")).unwrap();
        assert_eq!(
            nested
                .functions
                .iter()
                .find(|f| f.name == "helper")
                .unwrap()
                .file,
            root.join("vendor/a.php").to_string_lossy()
        );
        assert_eq!(
            nested
                .functions
                .iter()
                .find(|f| f.name == "helper")
                .unwrap()
                .callers[0]
                .file,
            root.join("vendor/a.php").to_string_lossy()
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
