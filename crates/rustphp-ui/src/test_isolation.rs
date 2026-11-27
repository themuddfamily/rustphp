//! Unit tests never touch the user's configuration: before any test runs, an
//! unset `RUSTPHP_CONFIG_DIR` points at a per-process directory under the temp
//! directory (`$TMPDIR/rustphp-ui-tests/config-<pid>`), so every
//! `Settings::save` and index write of a test stays private; the directory is
//! removed when the test process exits. A test, or the
//! caller of `cargo test`, that sets `RUSTPHP_CONFIG_DIR` explicitly keeps it.
//!
//! The same initializer points the temp directory at its canonical spelling, so
//! `tempfile::tempdir()` paths equal the canonical paths the app stores for opened
//! files and project roots. Windows runners set `TEMP` to an 8.3 short name
//! (`C:\Users\RUNNER~1\...`) and macOS uses `/var`, an alias of `/private/var`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the isolation chose the directory (the caller did not set one).
static ISOLATED: AtomicBool = AtomicBool::new(false);

/// The shared parent of the per-process configuration directories.
fn root() -> PathBuf {
    std::env::temp_dir().join("rustphp-ui-tests")
}

/// The configuration directory of the test process `pid`.
pub(crate) fn config_dir(pid: u32) -> PathBuf {
    root().join(format!("config-{pid}"))
}

/// Removes the directories of test processes that are gone (Linux: no `/proc/<pid>`).
fn remove_stale(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix("config-"))
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != std::process::id()
            && cfg!(target_os = "linux")
            && !Path::new(&format!("/proc/{pid}")).exists()
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Sets the temp directory variables to the canonical (ordinary-spelling) temp directory.
fn canonical_temp_dir() {
    let temp = std::env::temp_dir();
    let Ok(canonical) = crate::plain_path::canonicalize(&temp) else {
        return;
    };
    if canonical == temp {
        return;
    }
    let names: &[&str] = if cfg!(windows) {
        &["TMP", "TEMP"]
    } else {
        &["TMPDIR"]
    };
    for name in names {
        std::env::set_var(name, &canonical);
    }
}

/// Git repositories the tests create keep the bytes the tests write: Git for
/// Windows (and GitHub's Windows runners) default to `core.autocrlf=true`, which
/// rewrites checked-out, applied and committed text. Command-line-level
/// configuration (`GIT_CONFIG_COUNT`) overrides system and global files.
fn hermetic_git_line_endings() {
    if std::env::var_os("GIT_CONFIG_COUNT").is_some() {
        return;
    }
    std::env::set_var("GIT_CONFIG_COUNT", "1");
    std::env::set_var("GIT_CONFIG_KEY_0", "core.autocrlf");
    std::env::set_var("GIT_CONFIG_VALUE_0", "false");
}

extern "C" fn isolate_config_dir() {
    // Runs before `main`, while the process is still single-threaded.
    canonical_temp_dir();
    hermetic_git_line_endings();
    if std::env::var_os("RUSTPHP_CONFIG_DIR").is_some_and(|d| !d.is_empty()) {
        return;
    }
    remove_stale(&root());
    // Runs before `main`, while the process is still single-threaded.
    std::env::set_var("RUSTPHP_CONFIG_DIR", config_dir(std::process::id()));
    ISOLATED.store(true, Ordering::SeqCst);
    // The test harness ends with `exit`: remove this process's directory then
    // (the stale sweep above still covers killed or crashed runs).
    #[cfg(unix)]
    // SAFETY: registers a plain `extern "C"` function with no arguments.
    unsafe {
        libc::atexit(remove_own_config_dir);
    }
}

#[cfg(unix)]
extern "C" fn remove_own_config_dir() {
    let _ = std::fs::remove_dir_all(config_dir(std::process::id()));
    let _ = std::fs::remove_dir(root());
}

// A static initializer (what the `ctor` crate does), so no test can save
// before the isolation is in place.
#[used]
#[cfg_attr(
    any(target_os = "linux", target_os = "android", target_os = "freebsd"),
    link_section = ".init_array"
)]
#[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
#[cfg_attr(windows, link_section = ".CRT$XCU")]
static ISOLATE_CONFIG_DIR: extern "C" fn() = isolate_config_dir;

#[test]
fn temp_directories_are_canonical() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        crate::plain_path::canonicalize(dir.path()).unwrap(),
        dir.path()
    );
}

#[test]
fn settings_saves_go_to_a_private_directory_by_default() {
    let dir = rustphp_settings::Settings::config_dir();
    if ISOLATED.load(Ordering::SeqCst) {
        assert_eq!(dir, config_dir(std::process::id()));
    }
    let real = dirs::config_dir().map(|d| d.join(rustphp_settings::APP_DIR_NAME));
    assert_ne!(Some(dir), real, "tests must not write the user's settings");
}
