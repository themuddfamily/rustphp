//! Process execution with streamed output (roadmap §3.2).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossbeam_channel::{unbounded, Receiver, Sender};
use once_cell::sync::Lazy;
use regex::Regex;

use crate::config::{RunConfig, RunConfigKind};
use crate::console_buffer::ConsoleBuffer;
use crate::interpreter::Interpreter;

/// Bytes of raw output a session keeps; older chunks are dropped. The console
/// view has its own line-based cycle buffer ([`ConsoleBuffer`]).
pub const RAW_OUTPUT_LIMIT: usize = 4 << 20;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Stdout,
    Stderr,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputChunk {
    pub kind: OutputKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Running,
    Exited(i32),
    Killed,
    Failed(String),
}

/// A running (or finished) process with its captured output.
pub struct RunSession {
    pub id: u64,
    pub name: String,
    pub command_line: String,
    pub started: Instant,
    pub status: SessionStatus,
    /// Raw output chunks as read, the newest [`RAW_OUTPUT_LIMIT`] bytes.
    pub output: Vec<OutputChunk>,
    /// The output as console lines (colors, `\r` progress bars, cycle buffer).
    pub console: ConsoleBuffer,
    output_bytes: usize,
    pub finished_at: Option<Instant>,
    /// The configuration this session runs (set by [`RunSession::spawn`]), so
    /// Rerun can repeat it even when it is not a stored run configuration.
    pub config: Option<RunConfig>,
    child: Option<Arc<Mutex<Child>>>,
    rx: Receiver<OutputChunk>,
    status_rx: Receiver<SessionStatus>,
    stdin: Option<Arc<Mutex<std::process::ChildStdin>>>,
}

impl RunSession {
    /// Builds the command for a configuration.
    pub fn command_for(cfg: &RunConfig, interpreter: Option<&Interpreter>, project_root: &Path) -> (PathBuf, Vec<String>, PathBuf, BTreeMap<String, String>) {
        let python = cfg.interpreter.clone().or_else(|| interpreter.map(|i| i.path.clone())).unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "python" } else { "python3" }));
        let mut args: Vec<String> = Vec::new();
        let mut program = python.clone();
        let interp_opts = RunConfig::split_args(&cfg.interpreter_options);
        match &cfg.kind {
            RunConfigKind::Python { script } => {
                args.extend(interp_opts);
                args.push(script.to_string_lossy().into_owned());
            }
            RunConfigKind::PythonModule { module } => {
                args.extend(interp_opts);
                args.push("-m".into());
                args.push(module.clone());
            }
            RunConfigKind::Pytest { target, keywords } => {
                args.extend(interp_opts);
                args.extend(["-m".to_string(), "pytest".to_string()]);
                if !target.is_empty() {
                    args.push(target.clone());
                }
                if !keywords.is_empty() {
                    args.push("-k".into());
                    args.push(keywords.clone());
                }
            }
            RunConfigKind::Unittest { target } => {
                args.extend(interp_opts);
                args.extend(["-m".to_string(), "unittest".to_string()]);
                if !target.is_empty() {
                    args.push(target.clone());
                } else {
                    args.push("discover".into());
                }
            }
            RunConfigKind::ShellScript { script } => {
                program = PathBuf::from(if cfg!(windows) { "cmd" } else { "sh" });
                args.push(script.to_string_lossy().into_owned());
            }
            RunConfigKind::Program { program: p, args: a } => {
                program = resolve_program(p);
                args.extend(a.iter().cloned());
            }
        }
        args.extend(RunConfig::split_args(&cfg.parameters));
        let cwd = cfg.working_dir.clone().unwrap_or_else(|| project_root.to_path_buf());
        let mut env = cfg.env.clone();
        env.entry("PYTHONUNBUFFERED".into()).or_insert("1".into());
        env.entry("PYTHONIOENCODING".into()).or_insert("utf-8".into());
        if cfg.add_content_roots {
            let mut pp = project_root.to_string_lossy().into_owned();
            if let Ok(existing) = std::env::var("PYTHONPATH") {
                if !existing.is_empty() {
                    pp.push(if cfg!(windows) { ';' } else { ':' });
                    pp.push_str(&existing);
                }
            }
            env.entry("PYTHONPATH".into()).or_insert(pp);
        }
        (program, args, cwd, env)
    }

    /// Spawns the configuration's process.
    pub fn spawn(id: u64, cfg: &RunConfig, interpreter: Option<&Interpreter>, project_root: &Path) -> RunSession {
        let (program, args, cwd, env) = Self::command_for(cfg, interpreter, project_root);
        let mut session = Self::spawn_command(id, &cfg.name, &program, &args, &cwd, &env);
        session.config = Some(cfg.clone());
        session
    }

    /// Spawns an explicit command line as a run session.
    pub fn spawn_command(id: u64, name: &str, program: &Path, args: &[String], cwd: &Path, env: &BTreeMap<String, String>) -> RunSession {
        let command_line = std::iter::once(program.to_string_lossy().into_owned()).chain(args.iter().cloned()).map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a }).collect::<Vec<_>>().join(" ");
        let (tx, rx) = unbounded();
        let (status_tx, status_rx) = unbounded();
        let mut session = RunSession { id, name: name.to_string(), command_line: command_line.clone(), started: Instant::now(), status: SessionStatus::Running, output: Vec::new(), console: ConsoleBuffer::default(), output_bytes: 0, finished_at: None, config: None, child: None, rx, status_rx, stdin: None };
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(cwd).envs(env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                let stderr = child.stderr.take();
                let stdin = child.stdin.take().map(|s| Arc::new(Mutex::new(s)));
                let child = Arc::new(Mutex::new(child));
                session.child = Some(child.clone());
                session.stdin = stdin;
                let _ = tx.send(OutputChunk { kind: OutputKind::System, text: format!("{command_line}\n") });
                if let Some(out) = stdout {
                    spawn_reader(out, OutputKind::Stdout, tx.clone());
                }
                if let Some(err) = stderr {
                    spawn_reader(err, OutputKind::Stderr, tx.clone());
                }
                std::thread::spawn(move || {
                    let status = loop {
                        let r = child.lock().map(|mut c| c.try_wait().ok().flatten());
                        match r {
                            Ok(Some(s)) => break s,
                            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(30)),
                            Err(_) => return,
                        }
                    };
                    let code = status.code().unwrap_or(-1);
                    #[cfg(unix)]
                    let killed = {
                        use std::os::unix::process::ExitStatusExt;
                        status.signal().is_some()
                    };
                    #[cfg(not(unix))]
                    let killed = false;
                    // Give readers a moment to flush.
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    let _ = status_tx.send(if killed { SessionStatus::Killed } else { SessionStatus::Exited(code) });
                });
            }
            Err(e) => {
                session.status = SessionStatus::Failed(format!("Cannot run program \"{}\": {e}", program.display()));
                session.finished_at = Some(Instant::now());
                session.push_output(OutputChunk { kind: OutputKind::System, text: format!("{command_line}\n") });
                session.push_output(OutputChunk { kind: OutputKind::Stderr, text: format!("Cannot run program \"{}\": {e}\n", program.display()) });
            }
        }
        session
    }

    /// Records a chunk of output: in the console and in the raw log, whose
    /// oldest chunks go once it exceeds [`RAW_OUTPUT_LIMIT`].
    fn push_output(&mut self, chunk: OutputChunk) {
        self.console.push(chunk.kind, &chunk.text);
        self.output_bytes += chunk.text.len();
        self.output.push(chunk);
        if self.output_bytes > RAW_OUTPUT_LIMIT {
            // Drop down to 3/4 of the limit so the shift is amortized.
            let mut n = 0;
            while self.output_bytes > RAW_OUTPUT_LIMIT / 4 * 3 && n + 1 < self.output.len() {
                self.output_bytes -= self.output[n].text.len();
                n += 1;
            }
            self.output.drain(..n);
        }
    }

    /// Clears the console and the raw output ("Clear All").
    pub fn clear_output(&mut self) {
        self.output.clear();
        self.output_bytes = 0;
        self.console.clear();
    }

    /// Drains new output; returns true if anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(chunk) = self.rx.try_recv() {
            self.push_output(chunk);
            changed = true;
        }
        if self.status == SessionStatus::Running {
            if let Ok(status) = self.status_rx.try_recv() {
                while let Ok(chunk) = self.rx.try_recv() {
                    self.push_output(chunk);
                }
                let msg = match &status {
                    SessionStatus::Exited(code) => format!("\nProcess finished with exit code {code}\n"),
                    SessionStatus::Killed => "\nProcess finished with exit code 137 (interrupted by signal 9:SIGKILL)\n".to_string(),
                    SessionStatus::Failed(e) => format!("\n{e}\n"),
                    SessionStatus::Running => String::new(),
                };
                self.push_output(OutputChunk { kind: OutputKind::System, text: msg });
                self.status = status;
                self.finished_at = Some(Instant::now());
                changed = true;
            }
        }
        changed
    }

    pub fn is_running(&self) -> bool {
        self.status == SessionStatus::Running
    }

    /// Terminates the process (SIGTERM-ish via kill).
    pub fn stop(&mut self) {
        if let Some(child) = &self.child {
            if let Ok(mut c) = child.lock() {
                #[cfg(unix)]
                {
                    let pid = c.id() as i32;
                    // Terminate the whole process group first.
                    unsafe {
                        libc_kill(-pid, 15);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
                let _ = c.kill();
            }
        }
    }

    /// Writes to the process's stdin.
    pub fn write_stdin(&mut self, text: &str) {
        if let Some(stdin) = &self.stdin {
            if let Ok(mut s) = stdin.lock() {
                let _ = s.write_all(text.as_bytes());
                let _ = s.flush();
            }
        }
        self.push_output(OutputChunk { kind: OutputKind::System, text: text.to_string() });
    }

    pub fn elapsed(&self) -> std::time::Duration {
        self.finished_at.unwrap_or_else(Instant::now).duration_since(self.started)
    }

    /// Whole output as plain text.
    pub fn text(&self) -> String {
        self.output.iter().map(|c| c.text.as_str()).collect()
    }
}

#[cfg(unix)]
unsafe fn libc_kill(pid: i32, sig: i32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe { kill(pid, sig) };
}

/// A bare program name (`black`) looked up on `PATH` the way the shell would,
/// including `PATHEXT` on Windows (`black.cmd`); paths and unknown names are
/// returned as they are, so the spawn error names what the user typed.
pub fn resolve_program(program: &Path) -> PathBuf {
    if program.components().count() == 1 && !program.is_absolute() {
        if let Ok(found) = which::which(program) {
            return found;
        }
    }
    program.to_path_buf()
}

/// Forwards a pipe's output as soon as it arrives, not only at line ends, so
/// prompts and `\r` progress bars show while they are written.
fn spawn_reader<R: Read + Send + 'static>(mut reader: R, kind: OutputKind, tx: Sender<OutputChunk>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    let text = take_utf8_prefix(&mut pending);
                    if !text.is_empty() && tx.send(OutputChunk { kind, text }).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if !pending.is_empty() {
            let _ = tx.send(OutputChunk { kind, text: String::from_utf8_lossy(&pending).into_owned() });
        }
    });
}

/// Decodes `bytes` up to an incomplete UTF-8 sequence at the end, which stays
/// in `bytes` for the next read; invalid bytes become U+FFFD.
fn take_utf8_prefix(bytes: &mut Vec<u8>) -> String {
    let keep = incomplete_utf8_tail(bytes);
    let rest = bytes.split_off(bytes.len() - keep);
    let text = String::from_utf8_lossy(bytes).into_owned();
    *bytes = rest;
    text
}

/// Length of a UTF-8 sequence cut off at the end of `b` (0 if none).
fn incomplete_utf8_tail(b: &[u8]) -> usize {
    for back in 1..=b.len().min(3) {
        let byte = b[b.len() - back];
        if byte & 0b1100_0000 == 0b1000_0000 {
            continue; // continuation byte: look further back for the lead byte
        }
        let need = match byte {
            0xF0..=0xF7 => 4,
            0xE0..=0xEF => 3,
            0xC0..=0xDF => 2,
            _ => 1,
        };
        return if need > back { back } else { 0 };
    }
    0
}

static TRACEBACK_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"File "([^"]+)", line (\d+)"#).unwrap());
static PATH_LINE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?:^|[\s(])((?:[A-Za-z]:)?[^\s:"()]+\.py):(\d+)"#).unwrap());

/// A clickable file link inside an output line: `(byte range, path, line)`.
pub fn file_links(line: &str) -> Vec<(std::ops::Range<usize>, PathBuf, usize)> {
    let mut out = Vec::new();
    for cap in TRACEBACK_RE.captures_iter(line) {
        let m = cap.get(0).unwrap();
        let path = PathBuf::from(&cap[1]);
        let line_no: usize = cap[2].parse().unwrap_or(1);
        out.push((m.range(), path, line_no));
    }
    if out.is_empty() {
        for cap in PATH_LINE_RE.captures_iter(line) {
            let m = cap.get(1).unwrap();
            let end = cap.get(2).unwrap().end();
            out.push((m.start()..end, PathBuf::from(&cap[1]), cap[2].parse().unwrap_or(1)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_runs_without_a_shell() {
        let Ok(py) = which::which("python3") else { return };
        let dir = tempfile::tempdir().unwrap();
        // Spaces, quotes and shell metacharacters reach the program unchanged.
        let args: Vec<String> = ["-c", "import sys; print(sys.argv[1:])", "/My Projects/a b.py", "$HOME;echo x|y", "it's"].iter().map(|s| s.to_string()).collect();
        let cfg = RunConfig { name: "tool".into(), kind: RunConfigKind::Program { program: py, args: args.clone() }, working_dir: Some(dir.path().to_path_buf()), ..Default::default() };
        let (_, built, cwd, _) = RunSession::command_for(&cfg, None, dir.path());
        assert_eq!(built, args);
        assert_eq!(cwd, dir.path());
        let mut s = RunSession::spawn(1, &cfg, None, dir.path());
        let start = Instant::now();
        while s.is_running() && start.elapsed().as_secs() < 20 {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        s.poll();
        let text = s.text();
        assert!(text.contains(r#"['/My Projects/a b.py', '$HOME;echo x|y', "it's"]"#), "{text}");
    }

    #[test]
    fn bare_program_names_resolve_on_path() {
        if which::which("python3").is_err() {
            return;
        }
        let p = resolve_program(Path::new("python3"));
        assert!(p.is_absolute(), "{p:?}");
        // Paths and names that are not found stay as written.
        assert_eq!(resolve_program(Path::new("./tool.sh")), PathBuf::from("./tool.sh"));
        assert_eq!(resolve_program(Path::new("no-such-program-xyz")), PathBuf::from("no-such-program-xyz"));
    }

    #[test]
    fn runs_python_and_captures_output() {
        let Ok(py) = which::which("python3") else { return };
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("s.py");
        std::fs::write(&script, "import sys\nprint('hello')\nprint('err', file=sys.stderr)\nsys.exit(3)\n").unwrap();
        let mut cfg = RunConfig::for_script(&script);
        cfg.interpreter = Some(py);
        let mut s = RunSession::spawn(1, &cfg, None, dir.path());
        let start = Instant::now();
        while s.is_running() && start.elapsed().as_secs() < 20 {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        s.poll();
        assert_eq!(s.status, SessionStatus::Exited(3));
        let text = s.text();
        assert!(text.contains("hello\n"), "{text}");
        assert!(s.output.iter().any(|c| c.kind == OutputKind::Stderr && c.text.contains("err")));
        assert!(text.contains("exit code 3"));
    }

    #[test]
    fn stops_running_process() {
        let Ok(py) = which::which("python3") else { return };
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("loop.py");
        std::fs::write(&script, "import time\nwhile True:\n    time.sleep(0.1)\n").unwrap();
        let mut cfg = RunConfig::for_script(&script);
        cfg.interpreter = Some(py);
        let mut s = RunSession::spawn(2, &cfg, None, dir.path());
        std::thread::sleep(std::time::Duration::from_millis(300));
        s.stop();
        let start = Instant::now();
        while s.is_running() && start.elapsed().as_secs() < 10 {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!s.is_running());
    }

    #[test]
    fn utf8_split_between_reads_is_kept_whole() {
        let mut b = "aé".as_bytes().to_vec();
        let tail = b.pop().unwrap(); // second byte of `é`
        assert_eq!(take_utf8_prefix(&mut b), "a");
        assert_eq!(b.len(), 1, "the lead byte waits for the rest");
        b.push(tail);
        b.extend_from_slice("€".as_bytes());
        assert_eq!(take_utf8_prefix(&mut b), "é€");
        assert!(b.is_empty());
        let mut euro = "€".as_bytes()[..2].to_vec();
        assert_eq!(take_utf8_prefix(&mut euro), "");
        assert_eq!(euro.len(), 2);
        let mut bad = vec![b'x', 0xFF];
        assert_eq!(take_utf8_prefix(&mut bad), "x\u{FFFD}");
    }

    #[test]
    fn streams_output_before_the_line_ends() {
        let Ok(py) = which::which("python3") else { return };
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("progress.py");
        std::fs::write(&script, "import sys, time\nsys.stdout.write('step 1/2')\nsys.stdout.flush()\ntime.sleep(2)\nsys.stdout.write('\\rstep 2/2 done\\n')\n").unwrap();
        let mut cfg = RunConfig::for_script(&script);
        cfg.interpreter = Some(py);
        let mut s = RunSession::spawn(3, &cfg, None, dir.path());
        let start = Instant::now();
        while !s.console.text().contains("step 1/2") && start.elapsed().as_secs() < 10 {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(s.is_running(), "the partial line arrived while the process still ran");
        assert!(s.console.text().contains("step 1/2"), "{}", s.console.text());
        while s.is_running() && start.elapsed().as_secs() < 20 {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let lines: Vec<String> = s.console.lines_from(0).map(|(_, l)| l.text.clone()).collect();
        assert!(lines.contains(&"step 2/2 done".to_string()), "carriage return replaced the line: {lines:?}");
        assert!(!lines.iter().any(|l| l.contains("step 1/2")), "{lines:?}");
    }

    #[test]
    fn raw_output_is_bounded_and_clear_resets_the_console() {
        let mut s = RunSession::spawn_command(4, "missing", Path::new("/nonexistent/rustpy-test-program"), &[], Path::new("."), &BTreeMap::new());
        assert!(matches!(s.status, SessionStatus::Failed(_)));
        let line = "x".repeat(1023) + "\n";
        for _ in 0..(RAW_OUTPUT_LIMIT / 1024 + 100) {
            s.push_output(OutputChunk { kind: OutputKind::Stdout, text: line.clone() });
        }
        let raw: usize = s.output.iter().map(|c| c.text.len()).sum();
        assert!(raw <= RAW_OUTPUT_LIMIT && raw == s.output_bytes, "raw output kept: {raw}");
        assert!(s.console.len() > raw / 1024, "the console has its own (line) limit");
        s.clear_output();
        assert!(s.output.is_empty() && s.console.is_empty() && s.output_bytes == 0);
    }

    #[test]
    fn finds_links() {
        let l = file_links("  File \"/tmp/x/main.py\", line 12, in <module>");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].1, PathBuf::from("/tmp/x/main.py"));
        assert_eq!(l[0].2, 12);
        let l = file_links("tests/test_a.py:7: AssertionError");
        assert_eq!(l[0].2, 7);
    }
}
