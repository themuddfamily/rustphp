//! Bounded subprocess output for isolated interpreter metadata probes.
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeError {
    Spawn(String),
    Failed,
    TimedOut,
    OutputLimit,
    InvalidOutput,
}

/// Drains stdout while the child runs, so a full pipe cannot deadlock a probe.
/// Both output size and runtime are bounded; every child is reaped.
pub fn command_output(mut command: Command, timeout: Duration) -> Result<Vec<u8>, ProbeError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: captured metadata has no interactive console.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| ProbeError::Spawn(e.to_string()))?;
    let stdout = child.stdout.take().ok_or(ProbeError::InvalidOutput)?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ProbeError::InvalidOutput)
            .and({
                if bytes.len() > 1024 * 1024 {
                    Err(ProbeError::OutputLimit)
                } else {
                    Ok(bytes)
                }
            });
        let _ = tx.send(result);
    });
    let start = Instant::now();
    let mut output = None;
    let result = loop {
        if output.is_none() {
            match rx.try_recv() {
                Ok(Err(error)) => break Err(error),
                Ok(Ok(bytes)) => output = Some(bytes),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    break Err(ProbeError::InvalidOutput);
                }
                Err(_) => {}
            }
        }
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => break Err(ProbeError::Failed),
            Ok(Some(_)) if output.is_some() => break Ok(output.take().unwrap()),
            Err(_) => break Err(ProbeError::Failed),
            _ => {}
        }
        if start.elapsed() >= timeout {
            break Err(ProbeError::TimedOut);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    if result.is_err() {
        // A batch adapter can own Python/SSH/WSL descendants. Killing only
        // cmd.exe would leave both the process and its stdout reader alive.
        use std::os::windows::process::CommandExt;
        if let Ok(mut killer) = Command::new("taskkill.exe")
            .creation_flags(0x0800_0000)
            .args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let deadline = Instant::now() + Duration::from_secs(1);
            while matches!(killer.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = killer.kill();
            let _ = killer.wait();
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

pub fn probe_output(path: &Path, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    let mut command = Command::new(path);
    command.args(args);
    command_output(command, timeout).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_child_fixture() {
        match std::env::var("RUSTPY_METADATA_PROBE_FIXTURE").as_deref() {
            Ok("large") => {
                use std::io::Write;
                std::io::stdout()
                    .write_all(&vec![b'x'; 1024 * 1024 + 4096])
                    .unwrap();
            }
            Ok("timeout") => std::thread::sleep(Duration::from_secs(20)),
            #[cfg(windows)]
            Ok("no-window") => {
                #[link(name = "kernel32")]
                extern "system" {
                    fn GetConsoleWindow() -> *mut std::ffi::c_void;
                }
                assert!(
                    unsafe { GetConsoleWindow() }.is_null(),
                    "captured metadata child allocated a native console window"
                );
                println!("ACTUAL_METADATA_CHILD_NO_CONSOLE");
            }
            _ => {}
        }
    }
    fn child(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "probe::tests::output_child_fixture",
                "--nocapture",
            ])
            .env("RUSTPY_METADATA_PROBE_FIXTURE", mode);
        command
    }
    #[cfg(windows)]
    #[test]
    fn captured_metadata_child_has_no_console_window() {
        let output = command_output(child("no-window"), Duration::from_secs(5)).unwrap();
        assert!(String::from_utf8(output)
            .unwrap()
            .contains("ACTUAL_METADATA_CHILD_NO_CONSOLE"));
    }
    #[test]
    fn drains_large_output_without_pipe_deadlock_and_reaps_timeouts() {
        assert_eq!(
            command_output(child("large"), Duration::from_secs(3)),
            Err(ProbeError::OutputLimit)
        );
        let started = Instant::now();
        assert_eq!(
            command_output(child("timeout"), Duration::from_millis(100)),
            Err(ProbeError::TimedOut)
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
