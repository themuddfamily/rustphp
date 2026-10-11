//! Internal helper: a child process whose stdout/stderr lines are streamed
//! through channels (shared by the coverage and profiler runners).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, Sender};

use crate::process::RunSession;
use rustpy_project::config::{RunConfig, RunConfigKind};
use rustpy_project::interpreter::Interpreter;

/// How a child process ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Exit {
    Code(i32),
    Killed,
}

impl Exit {
    pub(crate) fn code(&self) -> Option<i32> {
        match self {
            Exit::Code(c) => Some(*c),
            Exit::Killed => None,
        }
    }
}

/// The pieces of a Python command line produced by [`RunSession::command_for`],
/// split so that `-m coverage run …`, the profiler runner or `-m debugpy …` can be
/// inserted between the interpreter options and the target.
pub struct PythonCommand {
    pub python: PathBuf,
    pub interpreter_options: Vec<String>,
    /// Everything after the interpreter options: `script args…` or `-m module args…`.
    pub target: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    /// The configuration's "Redirect input from" file.
    pub input: Option<PathBuf>,
}

impl PythonCommand {
    /// Splits the configuration's command; errors for non-Python configurations.
    pub fn for_config(
        cfg: &RunConfig,
        interpreter: Option<&Interpreter>,
        project_root: &Path,
        feature: &str,
    ) -> anyhow::Result<PythonCommand> {
        if matches!(
            cfg.kind,
            RunConfigKind::ShellScript { .. } | RunConfigKind::Program { .. }
        ) {
            anyhow::bail!("{feature} is only available for Python run configurations");
        }
        let (program, args, cwd, env) = RunSession::command_for(cfg, interpreter, project_root);
        let n = RunConfig::split_args(&cfg.interpreter_options)
            .len()
            .min(args.len());
        let (opts, target) = args.split_at(n);
        Ok(PythonCommand {
            python: program,
            interpreter_options: opts.to_vec(),
            target: target.to_vec(),
            cwd,
            env,
            input: cfg.input_file(project_root),
        })
    }

    /// Standard input of the process: the redirect file (empty when it
    /// cannot be opened), otherwise none.
    pub(crate) fn stdin(&self) -> Stdio {
        match &self.input {
            Some(path) => std::fs::File::open(path)
                .map(Stdio::from)
                .unwrap_or_else(|_| Stdio::null()),
            None => Stdio::null(),
        }
    }

    /// `python [opts] <inserted…> <target…>` rendered for display.
    pub fn command_line(&self, inserted: &[String]) -> String {
        std::iter::once(self.python.to_string_lossy().into_owned())
            .chain(self.interpreter_options.iter().cloned())
            .chain(inserted.iter().cloned())
            .chain(self.target.iter().cloned())
            .map(|a| {
                if a.contains(' ') {
                    format!("\"{a}\"")
                } else {
                    a
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// A spawned process with line-streamed output.
pub(crate) struct Streamed {
    child: Arc<Mutex<Child>>,
    rx: Receiver<(String, bool)>,
    exit_rx: Receiver<Exit>,
    exit: Option<Exit>,
    pub started: Instant,
    pub finished_at: Option<Instant>,
}

impl Streamed {
    pub(crate) fn spawn(
        python: &Path,
        args: &[String],
        cwd: &Path,
        env: &BTreeMap<String, String>,
        stdin: Stdio,
    ) -> anyhow::Result<Streamed> {
        let mut cmd = Command::new(python);
        cmd.args(args)
            .current_dir(cwd)
            .envs(env)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow::anyhow!("Cannot run program \"{}\": {e}", python.display()))?;
        let (tx, rx) = unbounded();
        let (exit_tx, exit_rx) = unbounded();
        if let Some(out) = child.stdout.take() {
            spawn_reader(out, false, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            spawn_reader(err, true, tx);
        }
        let child = Arc::new(Mutex::new(child));
        let waiter = child.clone();
        std::thread::spawn(move || {
            let status = loop {
                let r = waiter.lock().map(|mut c| c.try_wait().ok().flatten());
                match r {
                    Ok(Some(s)) => break s,
                    Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                    Err(_) => return,
                }
            };
            #[cfg(unix)]
            let killed = {
                use std::os::unix::process::ExitStatusExt;
                status.signal().is_some()
            };
            #[cfg(not(unix))]
            let killed = false;
            // Let the reader threads flush the last lines first.
            std::thread::sleep(Duration::from_millis(60));
            let _ = exit_tx.send(if killed {
                Exit::Killed
            } else {
                Exit::Code(status.code().unwrap_or(-1))
            });
        });
        Ok(Streamed {
            child,
            rx,
            exit_rx,
            exit: None,
            started: Instant::now(),
            finished_at: None,
        })
    }

    /// New `(line, is_stderr)` pairs (lines keep no trailing newline).
    pub(crate) fn poll_lines(&mut self) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        while let Ok(l) = self.rx.try_recv() {
            out.push(l);
        }
        if self.exit.is_none() {
            if let Ok(e) = self.exit_rx.try_recv() {
                while let Ok(l) = self.rx.try_recv() {
                    out.push(l);
                }
                self.exit = Some(e);
                self.finished_at = Some(Instant::now());
            }
        }
        out
    }

    pub(crate) fn exit(&self) -> Option<&Exit> {
        self.exit.as_ref()
    }

    pub(crate) fn is_running(&self) -> bool {
        self.exit.is_none()
    }

    pub(crate) fn stop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            #[cfg(unix)]
            {
                let pid = c.id() as i32;
                unsafe { kill_group(-pid, 15) };
                std::thread::sleep(Duration::from_millis(150));
            }
            let _ = c.kill();
        }
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.finished_at
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
    }
}

#[cfg(unix)]
unsafe fn kill_group(pid: i32, sig: i32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe { kill(pid, sig) };
}

fn spawn_reader<R: std::io::Read + Send + 'static>(
    reader: R,
    is_stderr: bool,
    tx: Sender<(String, bool)>,
) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let mut text = String::from_utf8_lossy(&buf).into_owned();
                    while text.ends_with('\n') || text.ends_with('\r') {
                        text.pop();
                    }
                    if tx.send((text, is_stderr)).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

/// Runs `python args…` to completion with a timeout, returning stdout on success.
pub(crate) fn run_quiet(
    python: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Option<String> {
    let mut cmd = Command::new(python);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = child.wait_with_output().ok()?;
                return status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).into_owned());
            }
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}
