//! Shared streamed process tasks for Composer and optional Python package managers.

use std::io::{BufRead, BufReader};
#[cfg(feature = "python")]
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageTaskKind {
    Command {
        label: String,
    },
    #[cfg(feature = "python")]
    Install {
        spec: String,
    },
    #[cfg(feature = "python")]
    Uninstall {
        name: String,
    },
    #[cfg(feature = "python")]
    Upgrade {
        name: String,
    },
    #[cfg(feature = "python")]
    InstallRequirements {
        path: PathBuf,
    },
}

impl PackageTaskKind {
    /// Short description for the UI, e.g. `Installing requests`.
    pub fn label(&self) -> String {
        match self {
            PackageTaskKind::Command { label } => label.clone(),
            #[cfg(feature = "python")]
            PackageTaskKind::Install { spec } => format!("Installing {spec}"),
            #[cfg(feature = "python")]
            PackageTaskKind::Uninstall { name } => format!("Uninstalling {name}"),
            #[cfg(feature = "python")]
            PackageTaskKind::Upgrade { name } => format!("Upgrading {name}"),
            #[cfg(feature = "python")]
            PackageTaskKind::InstallRequirements { path } => {
                format!("Installing requirements from {}", path.display())
            }
        }
    }
}

/// A running (or finished) package-manager process whose output is read in
/// the background. Poll it from the UI thread; drop or `stop` to terminate.
pub struct PackageTask {
    pub kind: PackageTaskKind,
    pub command_line: String,
    pub started: Instant,
    child: Option<Child>,
    rx: Receiver<String>,
    readers_done: bool,
    exit: Option<i32>,
    killed: bool,
    /// Retired only after the owned child has been reaped.
    credentials: Option<Box<dyn Send>>,
}

impl PackageTask {
    /// Runs a package-manager command through streamed output and process
    /// ownership. No shell is involved.
    pub fn spawn_command(
        kind: PackageTaskKind,
        cmd: Command,
        command_line: String,
    ) -> Result<Self> {
        Self::spawn_command_owned(kind, cmd, command_line, None)
    }

    /// Retain a transport's private resources until physical child retirement.
    pub fn spawn_command_owned(
        kind: PackageTaskKind,
        mut cmd: Command,
        command_line: String,
        credentials: Option<Box<dyn Send>>,
    ) -> Result<Self> {
        #[cfg(feature = "python")]
        {
            cmd.env("PIP_DISABLE_PIP_VERSION_CHECK", "1");
            cmd.env("PYTHONIOENCODING", "utf-8");
            cmd.env("PYTHONUNBUFFERED", "1");
        }
        cmd.env("NO_COLOR", "1");
        cmd.env("TERM", "dumb");
        // Pass the IDE's manual HTTP proxy to package managers when configured.
        cmd.envs(rustphp_net::proxy_env_vars());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("cannot start {command_line}"))?;
        let (tx, rx) = channel::<String>();
        let streams: Vec<Box<dyn std::io::Read + Send>> = [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        .collect();
        for stream in streams {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let text = String::from_utf8_lossy(&buf);
                            // Progress output uses carriage returns; keep the last segment.
                            let line = text
                                .trim_end_matches(['\n', '\r'])
                                .rsplit('\r')
                                .next()
                                .unwrap_or("")
                                .to_string();
                            if tx.send(line).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
        drop(tx);
        Ok(PackageTask {
            kind,
            command_line,
            started: Instant::now(),
            child: Some(child),
            rx,
            readers_done: false,
            exit: None,
            killed: false,
            credentials,
        })
    }

    /// New output lines since the last poll (non-blocking).
    pub fn poll(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(l) => lines.push(l),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.readers_done = true;
                    break;
                }
            }
        }
        if self.exit.is_none() && self.readers_done {
            if let Some(child) = &mut self.child {
                if let Ok(Some(status)) = child.try_wait() {
                    self.exit = Some(status.code().unwrap_or(if self.killed { 130 } else { -1 }));
                    self.child = None;
                    self.credentials = None;
                }
            }
        }
        lines
    }

    pub fn is_running(&self) -> bool {
        self.exit.is_none()
    }

    /// Exit code once the process has finished and all output was delivered.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit
    }

    /// True when `stop` was used.
    pub fn was_stopped(&self) -> bool {
        self.killed
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Terminates the process (and its process group on Unix).
    pub fn stop(&mut self) {
        if self.killed {
            return;
        }
        if let Some(child) = &mut self.child {
            self.killed = true;
            #[cfg(unix)]
            {
                let pid = child.id() as i32;
                // SAFETY: plain libc call with a valid pid and signal number.
                unsafe { kill(-pid, 15) };
                std::thread::sleep(Duration::from_millis(50));
            }
            #[cfg(unix)]
            {
                // SAFETY: spawn_command_owned assigns this child its own
                // process group; force only that owned group after TERM.
                unsafe { kill(-(child.id() as i32), 9) };
            }
            let _ = child.kill();
            let _ = child.wait();
            // Keep the reaped child until poll drains its remaining output and
            // publishes the cached exit status.
            self.credentials = None;
        }
    }
}

impl Drop for PackageTask {
    fn drop(&mut self) {
        if self.child.is_some() {
            self.stop();
            if let Some(mut c) = self.child.take() {
                let _ = c.wait();
            }
        }
    }
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}
