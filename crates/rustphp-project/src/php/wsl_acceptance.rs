//! Real-WSL acceptance environment shared by the PHP consumers' tests (Windows only).
//!
//! Opt in on a Windows host with WSL 2 by setting `RUSTPHP_WSL_ACCEPTANCE=1` and
//! `RUSTPHP_WSL_SCRATCH` (an absolute Windows directory for test projects, e.g.
//! `C:\Users\Public\rustphp-acceptance\scratch`). The distribution is
//! `RUSTPHP_WSL_DISTRIBUTION` (default `Ubuntu`); it needs `php` on its PATH, and
//! Composer / npm for the tests that use them. Xdebug is loaded per interpreter
//! with `zend_extension=xdebug.so` (installed but not enabled is enough), so the
//! distribution's PHP configuration is not changed.
//!
//! Projects live on the Windows side (mapped through the `/mnt/<drive>` automount)
//! or inside the distribution (`\\wsl.localhost\<distribution>\…`, see
//! [`WslAcceptance::linux_project`]).
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{IniDirective, PhpInterpreter, PhpTarget, WslTarget};

/// The WSL acceptance configuration.
#[derive(Debug, Clone)]
pub struct WslAcceptance {
    pub distribution: String,
    /// Windows directory for test projects.
    pub scratch: PathBuf,
}

impl WslAcceptance {
    /// `None` unless the tests are enabled and runnable here (prints why).
    pub fn from_env() -> Option<Self> {
        std::env::var_os("RUSTPHP_WSL_ACCEPTANCE")?;
        if !cfg!(windows) {
            eprintln!("SKIP: WSL acceptance runs on Windows");
            return None;
        }
        let scratch = PathBuf::from(std::env::var_os("RUSTPHP_WSL_SCRATCH")?);
        assert!(
            scratch.is_absolute(),
            "RUSTPHP_WSL_SCRATCH must be absolute"
        );
        std::fs::create_dir_all(&scratch).expect("RUSTPHP_WSL_SCRATCH");
        Some(Self {
            distribution: std::env::var("RUSTPHP_WSL_DISTRIBUTION")
                .unwrap_or_else(|_| "Ubuntu".into()),
            scratch,
        })
    }

    /// A fresh empty project directory on the Windows side.
    pub fn windows_project(&self, tag: &str) -> PathBuf {
        let dir = self.scratch.join(unique(tag));
        std::fs::create_dir_all(&dir).expect("project directory");
        dir
    }

    /// A fresh empty project directory inside the distribution, as Windows opens it:
    /// `\\wsl.localhost\<distribution>\tmp\rustphp-wsl-acceptance\<tag>-…`.
    pub fn linux_project(&self, tag: &str) -> PathBuf {
        let linux = format!("/tmp/rustphp-wsl-acceptance/{}", unique(tag));
        let status = self
            .wsl(&["--exec", "mkdir", "-p", &linux])
            .status()
            .expect("wsl.exe");
        assert!(status.success(), "mkdir {linux} in {}", self.distribution);
        PathBuf::from(format!(
            r"\\wsl.localhost\{}{}",
            self.distribution,
            linux.replace('/', r"\")
        ))
    }

    /// `wsl.exe --distribution <distribution> <args>`.
    pub fn wsl(&self, args: &[&str]) -> Command {
        let mut command = Command::new("wsl.exe");
        command
            .args(["--distribution", &self.distribution])
            .args(args);
        command
    }

    pub fn target(&self) -> PhpTarget {
        PhpTarget::Wsl(WslTarget {
            distribution: self.distribution.clone(),
            user: None,
        })
    }

    /// `php` in the distribution, with Xdebug loaded for the run.
    pub fn interpreter(&self, name: &str) -> PhpInterpreter {
        let mut php = PhpInterpreter::remote(name, self.target(), "php");
        php.options = vec![IniDirective::new("zend_extension", "xdebug.so")];
        php
    }

    /// Removes the distribution-side projects (Windows-side ones live in the scratch
    /// directory, which the caller deletes).
    pub fn remove_linux_projects(&self) {
        let _ = self
            .wsl(&["--exec", "rm", "-rf", "/tmp/rustphp-wsl-acceptance"])
            .status();
    }
}

fn unique(tag: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{tag}-{}-{n}", std::process::id())
}

/// Reads a file in a project directory (Windows or `\\wsl.localhost` path).
pub fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}
