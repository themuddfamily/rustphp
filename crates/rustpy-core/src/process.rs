//! External commands under a cancellation token: what background tasks use
//! for `git push`, `git fetch` and other network-bound tools, so the cancel
//! button of the status bar stops the process instead of waiting for it.
//!
//! A cancelled command is asked to terminate first (SIGTERM on Unix, so
//! `git` removes its lock files) and killed after [`TERMINATE_GRACE`]. On
//! Linux the processes it started (an `ssh` transport, a credential helper)
//! are stopped with it; they stay in the IDE's process group, so an `ssh`
//! passphrase prompt in the terminal the IDE was started from still works.

use std::io::Read;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use crate::cancel::CancellationToken;
use crate::tasks::TaskError;

/// Why [`output_cancellable`] produced no output.
#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<ProcessError> for TaskError {
    fn from(e: ProcessError) -> Self {
        match e {
            ProcessError::Cancelled => TaskError::Cancelled,
            ProcessError::Io(e) => TaskError::Failed(e.to_string()),
        }
    }
}

/// How often the child is polled for exit and the token for cancellation.
const POLL: Duration = Duration::from_millis(15);

/// How long a cancelled command may take to exit before it is killed.
pub const TERMINATE_GRACE: Duration = Duration::from_secs(2);

/// Runs `cmd` to completion and collects its output like
/// [`Command::output`], but kills the process as soon as `token` is
/// cancelled. Stdout and stderr are captured; stdin is whatever `cmd` sets
/// (background commands should use `Stdio::null()`).
pub fn output_cancellable(cmd: &mut Command, token: &CancellationToken) -> Result<Output, ProcessError> {
    if token.is_cancelled() {
        return Err(ProcessError::Cancelled);
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // Drain both pipes on their own threads so a chatty process never blocks on a full pipe.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        pipe.map(|mut p| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = p.read_to_end(&mut buf);
                buf
            })
        })
    };
    let stdout = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    loop {
        if let Some(status) = child.try_wait()? {
            let collect = |h: Option<std::thread::JoinHandle<Vec<u8>>>| h.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
            return Ok(Output { status, stdout: collect(stdout), stderr: collect(stderr) });
        }
        if token.is_cancelled() {
            terminate(&mut child, TERMINATE_GRACE);
            // The reader threads end once every process holding the pipes
            // exits (a grandchild may keep them open); nobody waits for them.
            return Err(ProcessError::Cancelled);
        }
        std::thread::sleep(POLL);
    }
}

/// Stops `child` and the processes it started: politely first, then after
/// `grace` by force. Returns once `child` has exited.
fn terminate(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    {
        let tree = process_tree(child.id());
        signal(&tree, sys::SIGTERM);
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                // Helpers that ignored the request (or were waiting on the
                // parent) must not outlive it.
                signal(&tree[1..], sys::SIGKILL);
                return;
            }
            std::thread::sleep(POLL);
        }
        signal(&tree, sys::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = grace;
    let _ = child.kill();
    let _ = child.wait();
}

/// `pid` followed by its descendants (Linux: from `/proc`; elsewhere just `pid`).
#[cfg(unix)]
fn process_tree(pid: u32) -> Vec<u32> {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut out = vec![pid];
    #[cfg(target_os = "linux")]
    {
        // Parent of every process: `/proc/<pid>/stat` is `pid (comm) state ppid ...`.
        let mut children: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
        for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(p) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
            let ppid = stat.rfind(')').and_then(|i| stat[i + 1..].split_whitespace().nth(1)).and_then(|s| s.parse::<u32>().ok());
            if let Some(ppid) = ppid {
                children.entry(ppid).or_default().push(p);
            }
        }
        let mut i = 0;
        while i < out.len() {
            if let Some(kids) = children.get(&out[i]) {
                let new: Vec<u32> = kids.iter().copied().filter(|k| !out.contains(k)).collect();
                out.extend(new);
            }
            i += 1;
        }
    }
    out
}

#[cfg(unix)]
fn signal(pids: &[u32], sig: i32) {
    for &pid in pids {
        if let Ok(pid) = i32::try_from(pid) {
            // SAFETY: kill(2) takes plain integers and has no memory-safety preconditions.
            unsafe {
                sys::kill(pid, sig);
            }
        }
    }
}

#[cfg(unix)]
mod sys {
    pub const SIGTERM: i32 = 15;
    pub const SIGKILL: i32 = 9;
    extern "C" {
        pub fn kill(pid: i32, sig: i32) -> i32;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn collects_output_and_status() {
        let out = output_cancellable(Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]), &CancellationToken::new()).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "out\n");
        assert_eq!(String::from_utf8_lossy(&out.stderr), "err\n");
        assert_eq!(out.status.code(), Some(3));
    }

    #[test]
    fn large_output_does_not_deadlock() {
        let out = output_cancellable(Command::new("sh").args(["-c", "head -c 300000 /dev/zero"]), &CancellationToken::new()).unwrap();
        assert_eq!(out.stdout.len(), 300_000);
    }

    #[test]
    fn cancelling_kills_the_process() {
        let token = CancellationToken::new();
        let t2 = token.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            t2.cancel();
        });
        let start = Instant::now();
        let r = output_cancellable(Command::new("sleep").arg("30"), &token);
        canceller.join().unwrap();
        assert!(matches!(r, Err(ProcessError::Cancelled)), "{r:?}");
        assert!(start.elapsed() < Duration::from_secs(10), "killed promptly: {:?}", start.elapsed());
        // Already cancelled: nothing is started.
        assert!(matches!(output_cancellable(&mut Command::new("true"), &token), Err(ProcessError::Cancelled)));
    }

    /// Whether `pid` is gone (or a zombie waiting for its new parent to reap it).
    #[cfg(target_os = "linux")]
    fn is_gone(pid: u32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => true,
            Ok(stat) => stat.rfind(')').and_then(|i| stat[i + 1..].split_whitespace().next()) == Some("Z"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cancelling_stops_the_processes_a_command_started() {
        let dir = std::env::temp_dir().join(format!("rustpy-cancel-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("pid");
        // A shell with a helper that would outlive it (like an ssh transport).
        let script = format!("sleep 30 & echo $! > {}; wait", pidfile.display());
        let token = CancellationToken::new();
        let t2 = token.clone();
        let watched = pidfile.clone();
        let canceller = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while std::fs::read_to_string(&watched).map_or(true, |s| s.trim().is_empty()) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            t2.cancel();
        });
        let start = Instant::now();
        let r = output_cancellable(Command::new("sh").args(["-c", &script]), &token);
        canceller.join().unwrap();
        assert!(matches!(r, Err(ProcessError::Cancelled)), "{r:?}");
        assert!(start.elapsed() < TERMINATE_GRACE + Duration::from_secs(5), "{:?}", start.elapsed());
        let helper: u32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !is_gone(helper) {
            assert!(Instant::now() < deadline, "the helper process {helper} survived the cancel");
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_command_ignoring_sigterm_is_killed_after_the_grace_period() {
        let mut child = Command::new("sh").args(["-c", "trap '' TERM; sleep 30"]).stdout(Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        terminate(&mut child, Duration::from_millis(300));
        assert!(start.elapsed() >= Duration::from_millis(250), "it waited for the grace period: {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(matches!(child.try_wait(), Ok(Some(_))));
    }

    #[test]
    fn missing_programs_are_io_errors() {
        let r = output_cancellable(&mut Command::new("/nonexistent/program-xyz"), &CancellationToken::new());
        assert!(matches!(r, Err(ProcessError::Io(_))));
        assert!(matches!(TaskError::from(r.unwrap_err()), TaskError::Failed(_)));
    }
}
