//! Race-free fake executables for this crate's unit tests.
//!
//! Writing a script in-process and then executing it races with every other
//! test thread's `fork`: a child forked while the writer fd is open inherits
//! it until its own `exec`, and the kernel refuses to execute a file that has
//! a writer (`ETXTBSY`, "Text file busy"). Renaming does not help because the
//! inode is the same. Instead the file is written by a short-lived `sh`
//! child, so the only writable descriptor lives (and dies) outside this
//! process before the file is ever executed.
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Writes `contents` to `path` with permission `mode`, ready to execute.
pub(crate) fn write(path: &Path, contents: impl AsRef<[u8]>, mode: u32) {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "umask 077 && cat > \"$1\"", "write-test-executable"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn test executable writer");
    {
        let mut stdin = child.stdin.take().expect("writer stdin");
        stdin
            .write_all(contents.as_ref())
            .expect("write test executable");
    }
    let status = child.wait().expect("wait test executable writer");
    assert!(status.success(), "cannot write {}", path.display());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), contents.as_ref());
}

/// Runs `command`, retrying a bounded number of times while the executable
/// is briefly busy. Needed for executables written by production code under
/// test (a concurrently forked sibling may still hold its writer).
pub(crate) fn output(command: &mut Command) -> std::process::Output {
    const ETXTBSY: i32 = 26;
    let mut attempts = 0;
    loop {
        match command.output() {
            Err(error) if error.raw_os_error() == Some(ETXTBSY) && attempts < 100 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result.expect("run test executable"),
        }
    }
}
