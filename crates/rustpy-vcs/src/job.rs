//! Git processes run off the UI thread (roadmap §4.1 "Fetch / Pull / Push",
//! "Clone … progress"): output is streamed line by line, progress updates
//! (carriage-return segments) are kept apart, the process never prompts on a
//! terminal, and credentials go through the ask-pass bridge instead.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use anyhow::Context;

static GIT_PROGRAM: RwLock<String> = RwLock::new(String::new());

/// Sets the git executable for CLI operations (Settings › Version Control ›
/// Git › "Path to Git executable"); empty means `git` on the PATH.
pub fn set_git_program(path: &str) {
    let path = path.trim();
    if GIT_PROGRAM.read().map(|p| p.as_str() == path).unwrap_or(true) {
        return;
    }
    if let Ok(mut p) = GIT_PROGRAM.write() {
        *p = path.to_string();
    }
}

/// The git executable to run.
pub fn git_program() -> String {
    GIT_PROGRAM.read().ok().map(|p| p.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| "git".to_string())
}

/// Extra environment for a git process (the ask-pass variables).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitEnv {
    pub vars: Vec<(String, String)>,
}

/// A `git` command that cannot prompt on a terminal: stdin is closed,
/// `GIT_TERMINAL_PROMPT=0`, and on Unix the process starts a new session, so
/// ssh has no controlling terminal and falls back to `SSH_ASKPASS`.
pub fn git_command(cwd: &Path, args: &[String], env: &GitEnv) -> Command {
    let mut cmd = Command::new(git_program());
    cmd.args(args).current_dir(cwd).stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    for (k, v) in &env.vars {
        cmd.env(k, v);
    }
    detach(&mut cmd);
    cmd
}

#[cfg(unix)]
fn detach(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid() is async-signal-safe and touches no Rust state.
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
}

#[cfg(windows)]
fn detach(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(any(unix, windows)))]
fn detach(_cmd: &mut Command) {}

#[cfg(unix)]
extern "C" {
    fn setsid() -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
}

enum Chunk {
    Line(String),
    Progress(String),
}

/// Splits a byte stream into lines (`\n`, `\r\n`) and progress updates (a lone `\r`).
fn pump(mut stream: impl Read, tx: Sender<Chunk>) {
    let mut buf: Vec<u8> = Vec::new();
    let mut cr = false;
    let mut bytes = [0u8; 4096];
    let flush = |buf: &mut Vec<u8>, progress: bool, tx: &Sender<Chunk>| -> bool {
        let text = String::from_utf8_lossy(buf).trim_end().to_string();
        buf.clear();
        if text.trim().is_empty() {
            return true;
        }
        tx.send(if progress { Chunk::Progress(text) } else { Chunk::Line(text) }).is_ok()
    };
    loop {
        let n = match stream.read(&mut bytes) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &bytes[..n] {
            if cr {
                cr = false;
                if b == b'\n' {
                    if !flush(&mut buf, false, &tx) {
                        return;
                    }
                    continue;
                }
                if !flush(&mut buf, true, &tx) {
                    return;
                }
            }
            match b {
                b'\n' => {
                    if !flush(&mut buf, false, &tx) {
                        return;
                    }
                }
                b'\r' => cr = true,
                _ => buf.push(b),
            }
        }
    }
    flush(&mut buf, false, &tx);
}

/// A running (or finished) git process. Poll it from the UI thread; `stop`
/// or drop it to terminate the process.
pub struct GitJob {
    /// `git <args>` for logs and the Git console.
    pub command_line: String,
    pub started: Instant,
    /// Every output line so far (stdout and stderr interleaved).
    pub lines: Vec<String>,
    /// Latest progress update (`Receiving objects:  45% …`), if any.
    pub progress: Option<String>,
    child: Option<Child>,
    rx: Receiver<Chunk>,
    readers_done: bool,
    exit: Option<i32>,
    killed: bool,
}

impl GitJob {
    /// Starts `git <args>` in `cwd`.
    pub fn spawn(cwd: &Path, args: &[String], env: &GitEnv) -> anyhow::Result<GitJob> {
        let command_line = std::iter::once("git".to_string()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ");
        let mut cmd = git_command(cwd, args, env);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().with_context(|| format!("cannot start {} ({})", command_line, git_program()))?;
        let (tx, rx) = channel();
        if let Some(out) = child.stdout.take() {
            let tx = tx.clone();
            std::thread::spawn(move || pump(out, tx));
        }
        if let Some(err) = child.stderr.take() {
            let tx = tx.clone();
            std::thread::spawn(move || pump(err, tx));
        }
        drop(tx);
        Ok(GitJob { command_line, started: Instant::now(), lines: Vec::new(), progress: None, child: Some(child), rx, readers_done: false, exit: None, killed: false })
    }

    /// Collects output and the exit status (non-blocking); returns the new lines.
    pub fn poll(&mut self) -> Vec<String> {
        let mut new = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(Chunk::Line(l)) => {
                    self.progress = None;
                    new.push(l);
                }
                Ok(Chunk::Progress(p)) => self.progress = Some(p),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.readers_done = true;
                    break;
                }
            }
        }
        self.lines.extend(new.iter().cloned());
        if self.exit.is_none() && self.readers_done {
            if let Some(child) = &mut self.child {
                if let Ok(Some(status)) = child.try_wait() {
                    self.exit = Some(status.code().unwrap_or(if self.killed { 130 } else { -1 }));
                    self.child = None;
                    self.progress = None;
                }
            }
        }
        new
    }

    pub fn is_running(&self) -> bool {
        self.exit.is_none()
    }

    /// Exit code once the process ended and all its output was read.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit
    }

    pub fn succeeded(&self) -> bool {
        self.exit == Some(0) && !self.killed
    }

    /// True when `stop` ended the process.
    pub fn was_stopped(&self) -> bool {
        self.killed
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// The whole output as one text.
    pub fn output(&self) -> String {
        self.lines.join("\n")
    }

    /// The most telling output line: the last error (`fatal:`/`error:`) or
    /// rejection, else the last line.
    pub fn summary_line(&self) -> String {
        let pick = |pred: &dyn Fn(&str) -> bool| self.lines.iter().rev().find(|l| pred(l.trim())).map(|l| l.trim().to_string());
        pick(&|l: &str| l.starts_with("fatal:") || l.starts_with("error:") || l.starts_with("ERROR:") || l.contains("[rejected]") || l.contains("Permission denied"))
            .or_else(|| pick(&|l: &str| !l.is_empty()))
            .unwrap_or_default()
    }

    /// Terminates the process (with its ssh/helper children on Unix).
    pub fn stop(&mut self) {
        if let Some(child) = &mut self.child {
            self.killed = true;
            #[cfg(unix)]
            {
                // The child leads its own session and process group (see `detach`).
                // SAFETY: plain libc call with a valid pid and signal number.
                unsafe { kill(-(child.id() as i32), 15) };
            }
            let _ = child.kill();
        }
    }

    /// Blocks until the process ended (tests, short local commands).
    pub fn wait(&mut self, timeout: Duration) -> bool {
        let start = Instant::now();
        while self.is_running() {
            self.poll();
            if start.elapsed() > timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }
}

impl Drop for GitJob {
    fn drop(&mut self) {
        if self.child.is_some() {
            self.stop();
            if let Some(mut c) = self.child.take() {
                let _ = c.wait();
            }
        }
    }
}

/// A git error line for the status bar: without the `fatal:` prefix, and
/// a cancelled credential prompt ("… terminal prompts disabled", as the
/// IDE runs git without a terminal) said in words.
pub fn describe_failure(line: &str) -> String {
    let s = line.trim();
    let s = s.strip_prefix("fatal: ").or_else(|| s.strip_prefix("error: ")).unwrap_or(s);
    match s.split_once(": terminal prompts disabled") {
        Some((what, _)) => format!("{what}: no answer was given"),
        None => s.to_string(),
    }
}

/// Did the git output say that authentication failed?
pub fn is_auth_failure(output: &str) -> bool {
    ["could not read Username", "could not read Password", "Authentication failed", "Permission denied (publickey", "Permission denied, please try again", "terminal prompts disabled", "Host key verification failed", "incorrect passphrase", "bad passphrase"].iter().any(|m| output.contains(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunks(input: &[u8]) -> Vec<String> {
        let (tx, rx) = channel();
        pump(input, tx);
        rx.into_iter().map(|c| match c {
            Chunk::Line(l) => format!("L:{l}"),
            Chunk::Progress(p) => format!("P:{p}"),
        }).collect()
    }

    #[test]
    fn lines_and_progress_are_split() {
        assert_eq!(chunks(b"one\ntwo\r\nthree"), vec!["L:one", "L:two", "L:three"]);
        assert_eq!(chunks(b"Receiving objects:  10% (1/10)\rReceiving objects: 100% (10/10), done.\nok\n"), vec!["P:Receiving objects:  10% (1/10)", "L:Receiving objects: 100% (10/10), done.", "L:ok"]);
        assert_eq!(chunks(b"\n\n  \nx\r"), vec!["L:x"]);
    }

    #[test]
    fn a_job_streams_output_and_reports_failure() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut job = GitJob::spawn(dir.path(), &["--version".to_string()], &GitEnv::default()).unwrap();
        assert!(job.wait(Duration::from_secs(20)));
        assert!(job.succeeded(), "{:?}", job.lines);
        assert!(job.output().starts_with("git version"));
        let mut job = GitJob::spawn(dir.path(), &["log".to_string()], &GitEnv::default()).unwrap();
        assert!(job.wait(Duration::from_secs(20)));
        assert!(!job.succeeded());
        assert!(job.summary_line().starts_with("fatal:"), "{}", job.summary_line());
    }

    #[test]
    fn stop_ends_a_running_job() {
        if Command::new("git").arg("--version").output().is_err() || cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // `git hash-object --stdin` would read stdin, which is closed; a
        // nonexistent remote helper is not portable either, so wait on a
        // never-ending upload-pack served by a slow ssh replacement.
        std::fs::write(dir.path().join("slow-ssh"), "#!/bin/sh\nsleep 30\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path().join("slow-ssh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let env = GitEnv { vars: vec![("GIT_SSH".into(), dir.path().join("slow-ssh").display().to_string())] };
        let mut job = GitJob::spawn(dir.path(), &["ls-remote".into(), "ssh://example.invalid/repo.git".into()], &env).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        job.poll();
        assert!(job.is_running());
        let start = Instant::now();
        job.stop();
        assert!(job.wait(Duration::from_secs(10)), "the process group was killed");
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(job.was_stopped() && !job.succeeded());
    }

    #[test]
    fn auth_failures_are_recognised() {
        assert_eq!(describe_failure("fatal: could not read Username for 'https://github.com': terminal prompts disabled"), "could not read Username for 'https://github.com': no answer was given");
        assert_eq!(describe_failure("fatal: Authentication failed for 'https://x/'"), "Authentication failed for 'https://x/'");
        assert!(is_auth_failure("fatal: could not read Username for 'https://github.com': terminal prompts disabled"));
        assert!(is_auth_failure("git@github.com: Permission denied (publickey)."));
        assert!(!is_auth_failure("fatal: repository 'x' not found"));
    }
}
