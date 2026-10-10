//! Logging for every mode: `<log-dir>/rustpy.log` (PyCharm's idea.log,
//! rotated at 5 MB, three old files kept) plus stderr for the IDE windows.

use std::io::Write;

/// Where log records go besides the log file.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The IDE and the diff/merge windows: also stderr.
    Window,
    /// Headless commands (`format`, `inspect`): stderr only with `--verbose`,
    /// so their own output stays readable.
    Headless,
}

/// Rotates `rustpy.log` → `rustpy.1.log` → … → `rustpy.3.log` past 5 MB.
fn rotate(dir: &std::path::Path) {
    let current = dir.join("rustpy.log");
    if std::fs::metadata(&current).map(|m| m.len() > 5 * 1024 * 1024).unwrap_or(false) {
        for i in (1..3).rev() {
            let _ = std::fs::rename(dir.join(format!("rustpy.{i}.log")), dir.join(format!("rustpy.{}.log", i + 1)));
        }
        let _ = std::fs::rename(&current, dir.join("rustpy.1.log"));
    }
}

struct Tee {
    file: Option<std::fs::File>,
    stderr: bool,
}

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.stderr {
            let _ = std::io::stderr().write_all(buf);
        }
        if let Some(f) = &mut self.file {
            let _ = f.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(f) = &mut self.file {
            f.flush()?;
        }
        std::io::stderr().flush()
    }
}

/// Installs the logger (`RUST_LOG` filters; the default is `info`, or `debug`
/// with `--verbose`). Call once, after the global options are applied.
pub fn init(verbose: bool, mode: Mode) {
    let dir = rustpy_settings::Settings::log_dir();
    let _ = std::fs::create_dir_all(&dir);
    rotate(&dir);
    let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("rustpy.log")).ok();
    let stderr = mode == Mode::Window || verbose;
    // D-Bus (zbus: accessibility, the Secret Service keyring) logs every handshake at info.
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(if verbose { "debug" } else { "info,zbus=warn,tracing=warn" })).target(env_logger::Target::Pipe(Box::new(Tee { file, stderr }))).try_init();
}
