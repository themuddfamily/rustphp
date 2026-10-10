#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    // Log to stderr and to <config>/log/rustpy.log (the idea.log equivalent).
    let log_dir = rustpy_settings::Settings::config_dir().join("log");
    let _ = std::fs::create_dir_all(&log_dir);
    // Rotate: rustpy.log -> rustpy.1.log -> ... -> rustpy.3.log once it exceeds 5 MB.
    let current = log_dir.join("rustpy.log");
    if std::fs::metadata(&current).map(|m| m.len() > 5 * 1024 * 1024).unwrap_or(false) {
        for i in (1..3).rev() {
            let _ = std::fs::rename(log_dir.join(format!("rustpy.{i}.log")), log_dir.join(format!("rustpy.{}.log", i + 1)));
        }
        let _ = std::fs::rename(&current, log_dir.join("rustpy.1.log"));
    }
    let verbose = std::env::args().any(|a| a == "--verbose");
    let file = std::fs::OpenOptions::new().create(true).append(true).open(log_dir.join("rustpy.log")).ok();
    struct Tee(Option<std::fs::File>);
    impl std::io::Write for Tee {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let _ = std::io::stderr().write_all(buf);
            if let Some(f) = &mut self.0 {
                let _ = f.write_all(buf);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            if let Some(f) = &mut self.0 {
                f.flush()?;
            }
            std::io::stderr().flush()
        }
    }
    // D-Bus (zbus: accessibility, the Secret Service keyring) logs every handshake at info.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(if verbose { "debug" } else { "info,zbus=warn,tracing=warn" })).target(env_logger::Target::Pipe(Box::new(Tee(file)))).init();
    // `rustpy lsp`: language server for other editors over stdio (no window; logs stay off stdout).
    if std::env::args().nth(1).as_deref() == Some("lsp") {
        return rustpy_lsp::run_stdio();
    }
    rustpy_ui::run(std::env::args().skip(1).collect())
}
