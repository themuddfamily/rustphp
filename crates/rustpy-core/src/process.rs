//! External commands under a cancellation token: what background tasks use
//! for `git push`, `git fetch` and other network-bound tools, so the cancel
//! button of the status bar kills the process instead of waiting for it.

use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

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
            let _ = child.kill();
            let _ = child.wait();
            // The reader threads end once every process holding the pipes
            // exits (a grandchild may keep them open); nobody waits for them.
            return Err(ProcessError::Cancelled);
        }
        std::thread::sleep(POLL);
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

    #[test]
    fn missing_programs_are_io_errors() {
        let r = output_cancellable(&mut Command::new("/nonexistent/program-xyz"), &CancellationToken::new());
        assert!(matches!(r, Err(ProcessError::Io(_))));
        assert!(matches!(TaskError::from(r.unwrap_err()), TaskError::Failed(_)));
    }
}
