//! "Run with Coverage": runs a configuration under `coverage.py` and parses
//! the JSON report into per-file line states (roadmap §3.4).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};

use crate::config::{RunConfig, RunConfigKind};
use crate::interpreter::Interpreter;
use crate::streamed::{run_quiet, PythonCommand, Streamed};

/// True when `import coverage` works for the interpreter.
pub fn coverage_available(interpreter: &Path) -> bool {
    run_quiet(interpreter, &["-c", "import coverage"], None, Duration::from_secs(15)).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCoverage {
    Covered,
    Missed,
    Excluded,
}

/// Coverage of one source file (line numbers are 1-based and sorted).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileCoverage {
    pub path: PathBuf,
    pub executed: Vec<usize>,
    pub missing: Vec<usize>,
    pub excluded: Vec<usize>,
    pub percent: f32,
}

impl FileCoverage {
    /// State of a 1-based line; `None` for lines that are not statements.
    pub fn line_state(&self, line: usize) -> Option<LineCoverage> {
        if self.executed.binary_search(&line).is_ok() {
            Some(LineCoverage::Covered)
        } else if self.missing.binary_search(&line).is_ok() {
            Some(LineCoverage::Missed)
        } else if self.excluded.binary_search(&line).is_ok() {
            Some(LineCoverage::Excluded)
        } else {
            None
        }
    }

    /// Number of measured statements (covered + missed).
    pub fn statements(&self) -> usize {
        self.executed.len() + self.missing.len()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CoverageReport {
    pub files: Vec<FileCoverage>,
    pub total_percent: f32,
}

impl CoverageReport {
    /// Coverage for an absolute path.
    pub fn file(&self, path: &Path) -> Option<&FileCoverage> {
        self.files.iter().find(|f| f.path == path)
    }

    /// `(covered, statements)` over all files.
    pub fn totals(&self) -> (usize, usize) {
        self.files.iter().fold((0, 0), |(c, s), f| (c + f.executed.len(), s + f.statements()))
    }
}

/// Parses `coverage json` output; relative file names are resolved against `root`.
pub fn load_json(text: &str, root: &Path) -> anyhow::Result<CoverageReport> {
    let v: serde_json::Value = serde_json::from_str(text)?;
    let mut files = Vec::new();
    let as_lines = |v: &serde_json::Value| -> Vec<usize> {
        let mut out: Vec<usize> = v.as_array().map(|a| a.iter().filter_map(|n| n.as_u64()).map(|n| n as usize).collect()).unwrap_or_default();
        out.sort_unstable();
        out.dedup();
        out
    };
    if let Some(map) = v.get("files").and_then(|f| f.as_object()) {
        for (name, entry) in map {
            let p = PathBuf::from(name);
            let path = if p.is_absolute() { p } else { root.join(p) };
            let percent = entry.pointer("/summary/percent_covered").and_then(|p| p.as_f64()).unwrap_or(0.0) as f32;
            files.push(FileCoverage { path, executed: as_lines(&entry["executed_lines"]), missing: as_lines(&entry["missing_lines"]), excluded: as_lines(&entry["excluded_lines"]), percent });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let total_percent = v.pointer("/totals/percent_covered").and_then(|p| p.as_f64()).unwrap_or(0.0) as f32;
    Ok(CoverageReport { files, total_percent })
}

enum Outcome {
    Report(CoverageReport),
    Failed(String),
}

/// A run under `coverage run`; the report becomes available after the process exits.
pub struct CoverageRun {
    pub id: u64,
    pub name: String,
    pub command_line: String,
    process: Streamed,
    /// `(python, cwd, data file, result sender)` until the export has started.
    exporter: Option<(PathBuf, PathBuf, PathBuf, Sender<Outcome>)>,
    outcome_rx: Option<Receiver<Outcome>>,
    report: Option<CoverageReport>,
    error: Option<String>,
    exit_code: Option<i32>,
}

/// Starts `python -m coverage run … <target>` for the configuration.
pub fn run_with_coverage(id: u64, cfg: &RunConfig, interpreter: Option<&Interpreter>, project_root: &Path) -> anyhow::Result<CoverageRun> {
    let cmd = PythonCommand::for_config(cfg, interpreter, project_root, "Run with Coverage")?;
    if !coverage_available(&cmd.python) {
        anyhow::bail!("The 'coverage' package is not installed for {}. Install it with: {} -m pip install coverage", cmd.python.display(), cmd.python.display());
    }
    let data_file = std::env::temp_dir().join(format!("rustpy-coverage-{}-{}.dat", std::process::id(), id));
    let _ = std::fs::remove_file(&data_file);
    let mut inserted: Vec<String> = vec!["-m".into(), "coverage".into(), "run".into(), format!("--data-file={}", data_file.display())];
    // Restrict measurement to the project when the target lives inside it.
    let in_project = match &cfg.kind {
        RunConfigKind::Python { script } => script.starts_with(project_root) || !script.is_absolute(),
        _ => true,
    };
    if in_project {
        inserted.push(format!("--source={}", project_root.display()));
    }
    let mut args = cmd.interpreter_options.clone();
    args.extend(inserted.iter().cloned());
    args.extend(cmd.target.iter().cloned());
    let mut env = cmd.env.clone();
    env.insert("COVERAGE_FILE".into(), data_file.to_string_lossy().into_owned());
    let command_line = cmd.command_line(&inserted);
    let process = Streamed::spawn(&cmd.python, &args, &cmd.cwd, &env, cmd.stdin())?;
    let (tx, rx) = unbounded();
    Ok(CoverageRun { id, name: cfg.name.clone(), command_line, process, exporter: Some((cmd.python.clone(), cmd.cwd.clone(), data_file, tx)), outcome_rx: Some(rx), report: None, error: None, exit_code: None })
}

impl CoverageRun {
    /// New output lines as `(text, is_stderr)`; the last lines announce the report.
    pub fn poll(&mut self) -> Vec<(String, bool)> {
        let mut lines = self.process.poll_lines();
        if let Some(exit) = self.process.exit().cloned() {
            if let Some((python, cwd, data_file, tx)) = self.exporter.take() {
                self.exit_code = exit.code();
                if exit.code().is_none() {
                    let _ = std::fs::remove_file(&data_file);
                    let _ = tx.send(Outcome::Failed("Process was stopped before coverage data could be collected".into()));
                } else {
                    std::thread::spawn(move || {
                        let json_file = data_file.with_extension("json");
                        let args = ["-m".to_string(), "coverage".to_string(), "json".to_string(), format!("--data-file={}", data_file.display()), "-o".to_string(), json_file.to_string_lossy().into_owned(), "-q".to_string(), "--ignore-errors".to_string()];
                        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
                        let result = match run_quiet(&python, &arg_refs, Some(&cwd), Duration::from_secs(60)) {
                            Some(_) => match std::fs::read_to_string(&json_file) {
                                Ok(text) => load_json(&text, &cwd).map(Outcome::Report).unwrap_or_else(|e| Outcome::Failed(format!("Cannot parse coverage report: {e}"))),
                                Err(e) => Outcome::Failed(format!("Cannot read coverage report: {e}")),
                            },
                            None => Outcome::Failed("coverage json failed (no data was collected?)".into()),
                        };
                        let _ = std::fs::remove_file(&data_file);
                        let _ = std::fs::remove_file(&json_file);
                        let _ = tx.send(result);
                    });
                }
            }
        }
        if let Some(rx) = &self.outcome_rx {
            if let Ok(outcome) = rx.try_recv() {
                match outcome {
                    Outcome::Report(r) => {
                        lines.push((format!("Coverage: {:.1}% of statements in {} file(s)", r.total_percent, r.files.len()), false));
                        self.report = Some(r);
                    }
                    Outcome::Failed(e) => {
                        lines.push((e.clone(), true));
                        self.error = Some(e);
                    }
                }
                self.outcome_rx = None;
            }
        }
        lines
    }

    /// True while the program runs or the report is still being produced.
    pub fn is_running(&self) -> bool {
        self.process.is_running() || self.outcome_rx.is_some()
    }

    pub fn stop(&mut self) {
        self.process.stop();
    }

    pub fn report(&self) -> Option<&CoverageReport> {
        self.report.as_ref()
    }

    /// Exit code of the program (`None` while running or when killed).
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn elapsed(&self) -> Duration {
        self.process.elapsed()
    }
}
