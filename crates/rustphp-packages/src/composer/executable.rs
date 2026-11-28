//! Running Composer: which executable (a project `composer.phar`, a system
//! `composer`, or Composer inside a PHP interpreter's environment such as a
//! Docker container), the command lines of the IDE's Composer actions, and
//! downloading `composer.phar` into a project.
//!
//! Remote interpreters plug in through [`PhpLauncher`], a narrow command
//! builder: the interpreter model (local, Docker, SSH, WSL, …) only has to
//! turn "run `program args` in the project directory" into a local
//! [`Command`].

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::task::{PackageTask, PackageTaskKind};

/// A command plus resources that must outlive its physical process (for
/// example a private SSH password responder). Resources are never displayed.
pub struct PreparedPhpCommand {
    pub command: Command,
    pub credentials: Option<Box<dyn Send>>,
}

impl PreparedPhpCommand {
    pub fn new(command: Command) -> Self {
        Self {
            command,
            credentials: None,
        }
    }
}

/// Builds commands that run inside a PHP interpreter's environment.
pub trait PhpLauncher: Send + Sync + fmt::Debug {
    /// Display name (`PHP 8.4 (Docker: app)`).
    fn label(&self) -> String;
    /// The PHP executable as the environment calls it (`php`,
    /// `/usr/local/bin/php`).
    fn php(&self) -> String;
    /// A local command that runs `program args` in the environment, in the
    /// directory corresponding to the local project directory `cwd`.
    fn command(&self, program: &str, args: &[String], cwd: &Path) -> Result<Command, String>;
    /// Owned launch variant. Consumers retain `credentials` until physical
    /// retirement, including stop/drop, rather than dropping it after spawn.
    fn prepare_command(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<PreparedPhpCommand, String> {
        self.command(program, args, cwd)
            .map(PreparedPhpCommand::new)
    }
    /// The environment's path for a local path (identity for local
    /// interpreters; mapped for containers and remote hosts).
    fn map_path(&self, local: &Path) -> Result<String, String> {
        Ok(local.display().to_string())
    }
}

/// A PHP binary on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPhp {
    pub php: PathBuf,
}

impl PhpLauncher for LocalPhp {
    fn label(&self) -> String {
        format!("PHP ({})", self.php.display())
    }

    fn php(&self) -> String {
        self.php.display().to_string()
    }

    fn command(&self, program: &str, args: &[String], cwd: &Path) -> Result<Command, String> {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(cwd);
        Ok(cmd)
    }
}

/// How Composer is started.
#[derive(Clone, Debug)]
pub enum ComposerExecutable {
    /// A `composer` executable (system installation or a configured path).
    Binary(PathBuf),
    /// `php composer.phar` with a local PHP (`None`: `php` on `PATH`).
    Phar { phar: PathBuf, php: Option<PathBuf> },
    /// Composer in an interpreter's environment: its `composer`, or a
    /// `composer.phar` (a local path, mapped through the launcher).
    Interpreter {
        launcher: Arc<dyn PhpLauncher>,
        phar: Option<PathBuf>,
    },
}

impl PartialEq for ComposerExecutable {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Binary(a), Self::Binary(b)) => a == b,
            (Self::Phar { phar: a, php: p }, Self::Phar { phar: b, php: q }) => a == b && p == q,
            (
                Self::Interpreter {
                    launcher: a,
                    phar: p,
                },
                Self::Interpreter {
                    launcher: b,
                    phar: q,
                },
            ) => Arc::ptr_eq(a, b) && p == q,
            _ => false,
        }
    }
}

/// Options added to every Composer invocation: no prompts, no colors.
pub const GLOBAL_OPTIONS: [&str; 2] = ["--no-interaction", "--no-ansi"];

impl ComposerExecutable {
    /// Display text for settings and consoles.
    pub fn label(&self) -> String {
        match self {
            Self::Binary(p) => p.display().to_string(),
            Self::Phar { phar, php } => format!(
                "{} {}",
                php.as_deref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "php".into()),
                phar.display()
            ),
            Self::Interpreter { launcher, phar } => match phar {
                Some(phar) => format!(
                    "{} {} ({})",
                    launcher.php(),
                    phar.display(),
                    launcher.label()
                ),
                None => format!("composer ({})", launcher.label()),
            },
        }
    }

    /// The program and arguments for `composer <args>` (global options
    /// first), before any launcher wrapping.
    fn program_and_args(
        &self,
        args: &[String],
        launcher_paths: Option<&dyn PhpLauncher>,
    ) -> Result<(String, Vec<String>), String> {
        let mut full: Vec<String> = GLOBAL_OPTIONS.iter().map(|s| s.to_string()).collect();
        full.extend(args.iter().cloned());
        Ok(match self {
            Self::Binary(p) => (p.display().to_string(), full),
            Self::Phar { phar, php } => {
                let mut v = vec![phar.display().to_string()];
                v.extend(full);
                (
                    php.as_deref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "php".into()),
                    v,
                )
            }
            Self::Interpreter { launcher, phar } => match phar {
                Some(phar) => {
                    let mapped = launcher_paths
                        .ok_or("Composer interpreter has no path mapper")?
                        .map_path(phar)?;
                    let mut v = vec![mapped];
                    v.extend(full);
                    (launcher.php(), v)
                }
                None => ("composer".into(), full),
            },
        })
    }

    /// A command running `composer <args>` in `project`, and its display
    /// line. Output is plain (no ANSI) and Composer never prompts.
    pub fn command(&self, project: &Path, args: &[String]) -> Result<(Command, String), String> {
        let (mut cmd, line) = match self {
            Self::Interpreter { launcher, .. } => {
                let (program, full) = self.program_and_args(args, Some(launcher.as_ref()))?;
                let line = display_line(&program, &full);
                (launcher.command(&program, &full, project)?, line)
            }
            _ => {
                let (program, full) = self.program_and_args(args, None)?;
                let line = display_line(&program, &full);
                let mut cmd = Command::new(&program);
                cmd.args(&full).current_dir(project);
                (cmd, line)
            }
        };
        cmd.env("COMPOSER_NO_INTERACTION", "1");
        cmd.env("NO_COLOR", "1");
        cmd.envs(rustphp_net::proxy_env_vars());
        cmd.stdin(Stdio::null());
        Ok((cmd, line))
    }

    /// Prepare an owned launch for transports that need an authentication
    /// responder. The caller must retain the resource through process retirement.
    pub fn prepared_command(
        &self,
        project: &Path,
        args: &[String],
    ) -> Result<(PreparedPhpCommand, String), String> {
        let Self::Interpreter { launcher, .. } = self else {
            return self
                .command(project, args)
                .map(|(command, line)| (PreparedPhpCommand::new(command), line));
        };
        let (program, full) = self.program_and_args(args, Some(launcher.as_ref()))?;
        let line = display_line(&program, &full);
        let mut prepared = launcher.prepare_command(&program, &full, project)?;
        prepared
            .command
            .env("COMPOSER_NO_INTERACTION", "1")
            .env("NO_COLOR", "1")
            .envs(rustphp_net::proxy_env_vars())
            .stdin(Stdio::null());
        Ok((prepared, line))
    }

    /// Starts `composer <args>` with streamed output (the IDE console).
    pub fn spawn(&self, project: &Path, label: &str, args: &[String]) -> Result<PackageTask> {
        let (prepared, line) = self
            .prepared_command(project, args)
            .map_err(anyhow::Error::msg)?;
        PackageTask::spawn_command_owned(
            PackageTaskKind::Command {
                label: label.to_string(),
            },
            prepared.command,
            line,
            prepared.credentials,
        )
    }

    /// Runs `composer <args>` to completion: `(exit code, stdout, stderr)`.
    /// A non-zero exit is not an error (`composer audit` and `outdated
    /// --strict` report findings through it); failing to start is.
    pub fn run(&self, project: &Path, args: &[String]) -> Result<(i32, String, String)> {
        let (mut prepared, line) = self
            .prepared_command(project, args)
            .map_err(anyhow::Error::msg)?;
        let out = prepared
            .command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .with_context(|| format!("cannot run {line}"))?;
        drop(prepared.credentials);
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    /// `composer --version` (first line), to check the executable works.
    pub fn version(&self, project: &Path) -> Result<String> {
        let (code, out, err) = self.run(project, &["--version".to_string()])?;
        if code != 0 {
            bail!("composer --version failed ({code}): {}", err.trim());
        }
        Ok(out.lines().next().unwrap_or("").trim().to_string())
    }
}

fn display_line(program: &str, args: &[String]) -> String {
    std::iter::once(program.to_string())
        .chain(args.iter().map(|a| {
            if a.is_empty() || a.contains(char::is_whitespace) {
                format!("'{a}'")
            } else {
                a.clone()
            }
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where the IDE looks for Composer, in order: a `composer.phar` in the
/// project, then `composer` (or `composer.phar`) on `PATH`, then the usual
/// install locations. `None` when there is none.
pub fn detect(project: &Path) -> Option<ComposerExecutable> {
    let phar = project.join("composer.phar");
    if phar.is_file() {
        return Some(ComposerExecutable::Phar { phar, php: None });
    }
    if let Ok(path) = which::which("composer") {
        return Some(ComposerExecutable::Binary(path));
    }
    if let Ok(path) = which::which("composer.phar") {
        return Some(ComposerExecutable::Phar {
            phar: path,
            php: None,
        });
    }
    let mut candidates = vec![
        PathBuf::from("/usr/local/bin/composer"),
        PathBuf::from("/usr/bin/composer"),
        PathBuf::from("/opt/homebrew/bin/composer"),
    ];
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".local/bin/composer"));
        candidates.push(home.join(".config/composer/composer.phar"));
    }
    candidates.into_iter().find(|p| p.is_file()).map(|p| {
        if p.extension().is_some_and(|e| e == "phar") {
            ComposerExecutable::Phar { phar: p, php: None }
        } else {
            ComposerExecutable::Binary(p)
        }
    })
}

/// Arguments of the IDE's Composer actions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerAction {
    /// `init --name vendor/pkg [--type …] [--description …]`.
    Init {
        name: String,
        package_type: Option<String>,
        description: Option<String>,
    },
    Install,
    /// `update` for every package (empty) or the selected ones.
    Update {
        packages: Vec<String>,
    },
    /// `require [--dev] pkg:constraint…`.
    Require {
        specs: Vec<String>,
        dev: bool,
    },
    Remove {
        packages: Vec<String>,
        dev: bool,
    },
    DumpAutoload {
        optimize: bool,
    },
    Validate,
    /// `outdated --format=json` (direct dependencies only when `direct`).
    Outdated {
        direct: bool,
    },
    /// `audit --format=json --locked`.
    Audit,
    /// `run-script <name> -- <args>`.
    RunScript {
        name: String,
        args: Vec<String>,
    },
}

impl ComposerAction {
    /// The Composer arguments (global options are added by
    /// [`ComposerExecutable::command`]).
    pub fn args(&self) -> Vec<String> {
        let s = |x: &str| x.to_string();
        match self {
            Self::Init {
                name,
                package_type,
                description,
            } => {
                let mut v = vec![s("init"), s("--name"), name.clone()];
                if let Some(t) = package_type {
                    v.extend([s("--type"), t.clone()]);
                }
                if let Some(d) = description {
                    v.extend([s("--description"), d.clone()]);
                }
                v
            }
            Self::Install => vec![s("install")],
            Self::Update { packages } => {
                let mut v = vec![s("update")];
                v.extend(packages.iter().cloned());
                v
            }
            Self::Require { specs, dev } => {
                let mut v = vec![s("require")];
                if *dev {
                    v.push(s("--dev"));
                }
                v.extend(specs.iter().cloned());
                v
            }
            Self::Remove { packages, dev } => {
                let mut v = vec![s("remove")];
                if *dev {
                    v.push(s("--dev"));
                }
                v.extend(packages.iter().cloned());
                v
            }
            Self::DumpAutoload { optimize } => {
                let mut v = vec![s("dump-autoload")];
                if *optimize {
                    v.push(s("--optimize"));
                }
                v
            }
            Self::Validate => vec![s("validate")],
            Self::Outdated { direct } => {
                let mut v = vec![s("outdated"), s("--format=json")];
                if *direct {
                    v.push(s("--direct"));
                }
                v
            }
            Self::Audit => vec![s("audit"), s("--format=json"), s("--locked")],
            Self::RunScript { name, args } => {
                let mut v = vec![s("run-script"), name.clone()];
                if !args.is_empty() {
                    v.push(s("--"));
                    v.extend(args.iter().cloned());
                }
                v
            }
        }
    }

    /// Console title, e.g. `composer require monolog/monolog`.
    pub fn label(&self) -> String {
        let args = self.args();
        let shown: Vec<&str> = args
            .iter()
            .map(String::as_str)
            .filter(|a| !a.starts_with("--format"))
            .collect();
        format!("composer {}", shown.join(" "))
    }
}

/// The upgrade fix for a vulnerable package: `require [--dev]
/// pkg:^fixed`.
pub fn upgrade_action(package: &str, fixed_version: &str, dev: bool) -> ComposerAction {
    let constraint = super::constraint::recommended_constraint(fixed_version)
        .unwrap_or_else(|| format!("^{}", fixed_version.trim_start_matches(['v', 'V'])));
    ComposerAction::Require {
        specs: vec![format!("{package}:{constraint}")],
        dev,
    }
}

const PHAR_URL: &str = "https://getcomposer.org/download/latest-stable/composer.phar";

/// Downloads the latest stable `composer.phar` into `dir` and checks it
/// against the published SHA-256. Returns its path. Blocks; run on a
/// worker thread.
pub fn download_phar(dir: &Path) -> Result<PathBuf> {
    let agent = rustphp_net::agent_builder(PHAR_URL)
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build();
    let fetch = |url: &str, limit: u64| -> Result<Vec<u8>> {
        let resp = agent.get(url).call().map_err(|e| match e {
            ureq::Error::Status(code, _) => anyhow::anyhow!("{url} returned HTTP {code}"),
            ureq::Error::Transport(t) => anyhow::anyhow!(
                "cannot reach getcomposer.org: {}",
                rustphp_net::describe_transport_error(&t)
            ),
        })?;
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(limit)
            .read_to_end(&mut bytes)
            .context("cannot read the download")?;
        Ok(bytes)
    };
    let phar = fetch(PHAR_URL, 64 * 1024 * 1024)?;
    let expected = String::from_utf8_lossy(&fetch(&format!("{PHAR_URL}.sha256"), 4096)?)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let actual = sha256_hex(&phar);
    if expected.len() != 64 || expected != actual {
        bail!("composer.phar checksum mismatch (expected {expected}, got {actual})");
    }
    let path = dir.join("composer.phar");
    let tmp = dir.join(".composer.phar.download");
    std::fs::write(&tmp, &phar).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("cannot write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    Ok(path)
}

/// SHA-256 of `data`, lower-case hex.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Docker;

    impl PhpLauncher for Docker {
        fn label(&self) -> String {
            "Docker: app".into()
        }
        fn php(&self) -> String {
            "php".into()
        }
        fn command(&self, program: &str, args: &[String], cwd: &Path) -> Result<Command, String> {
            let mut cmd = Command::new("docker");
            cmd.args(["exec", "-w"])
                .arg(self.map_path(cwd)?)
                .arg("app")
                .arg(program)
                .args(args);
            Ok(cmd)
        }
        fn map_path(&self, local: &Path) -> Result<String, String> {
            match local.strip_prefix("/home/me/proj") {
                Ok(rel) if rel.as_os_str().is_empty() => Ok("/app".into()),
                // Container paths are POSIX on every host.
                Ok(rel) => Ok(rel.components().fold("/app".to_string(), |path, part| {
                    format!("{path}/{}", part.as_os_str().to_string_lossy())
                })),
                Err(_) => Err("path is outside the container project".into()),
            }
        }
    }

    fn argv(cmd: &Command) -> Vec<String> {
        std::iter::once(cmd.get_program())
            .chain(cmd.get_args())
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn builds_commands_for_each_executable() {
        let project = Path::new("/home/me/proj");
        let args = ComposerAction::Install.args();
        let (cmd, line) = ComposerExecutable::Binary("/usr/local/bin/composer".into())
            .command(project, &args)
            .unwrap();
        assert_eq!(
            argv(&cmd),
            [
                "/usr/local/bin/composer",
                "--no-interaction",
                "--no-ansi",
                "install"
            ]
        );
        assert_eq!(
            line,
            "/usr/local/bin/composer --no-interaction --no-ansi install"
        );
        assert_eq!(cmd.get_current_dir(), Some(project));
        let phar_path = project.join("composer.phar");
        let phar_text = phar_path.to_string_lossy();
        let phar = ComposerExecutable::Phar {
            phar: phar_path.clone(),
            php: Some("/usr/bin/php8.4".into()),
        };
        assert_eq!(
            argv(&phar.command(project, &args).unwrap().0),
            [
                "/usr/bin/php8.4",
                &*phar_text,
                "--no-interaction",
                "--no-ansi",
                "install"
            ]
        );
        let docker: Arc<dyn PhpLauncher> = Arc::new(Docker);
        let remote = ComposerExecutable::Interpreter {
            launcher: docker.clone(),
            phar: None,
        };
        assert_eq!(
            argv(&remote.command(project, &args).unwrap().0),
            [
                "docker",
                "exec",
                "-w",
                "/app",
                "app",
                "composer",
                "--no-interaction",
                "--no-ansi",
                "install"
            ]
        );
        let remote_phar = ComposerExecutable::Interpreter {
            launcher: docker,
            phar: Some(project.join("composer.phar")),
        };
        assert_eq!(
            argv(&remote_phar.command(project, &args).unwrap().0)[5..7],
            ["php".to_string(), "/app/composer.phar".to_string()]
        );
        assert_eq!(
            remote_phar.label(),
            format!("php {phar_text} (Docker: app)")
        );
        let outside = ComposerExecutable::Interpreter {
            launcher: Arc::new(Docker),
            phar: Some("/outside/composer.phar".into()),
        };
        assert!(outside.command(project, &args).is_err());
    }

    #[test]
    fn action_arguments() {
        assert_eq!(
            ComposerAction::Require {
                specs: vec!["monolog/monolog:^3.0".into()],
                dev: true
            }
            .args(),
            ["require", "--dev", "monolog/monolog:^3.0"]
        );
        assert_eq!(
            ComposerAction::Update { packages: vec![] }.args(),
            ["update"]
        );
        assert_eq!(
            ComposerAction::Update {
                packages: vec!["a/b".into(), "c/d".into()]
            }
            .args(),
            ["update", "a/b", "c/d"]
        );
        assert_eq!(
            ComposerAction::RunScript {
                name: "test".into(),
                args: vec!["--filter".into(), "Foo".into()]
            }
            .args(),
            ["run-script", "test", "--", "--filter", "Foo"]
        );
        assert_eq!(
            ComposerAction::DumpAutoload { optimize: true }.args(),
            ["dump-autoload", "--optimize"]
        );
        assert_eq!(
            ComposerAction::Audit.args(),
            ["audit", "--format=json", "--locked"]
        );
        assert_eq!(
            ComposerAction::Outdated { direct: true }.label(),
            "composer outdated --direct"
        );
        assert_eq!(
            ComposerAction::Init {
                name: "acme/demo".into(),
                package_type: Some("project".into()),
                description: None
            }
            .args(),
            ["init", "--name", "acme/demo", "--type", "project"]
        );
        assert_eq!(
            upgrade_action("symfony/http-kernel", "v5.4.20", false).args(),
            ["require", "symfony/http-kernel:^5.4"]
        );
        assert_eq!(
            upgrade_action("x/y", "0.3.2", true).args(),
            ["require", "--dev", "x/y:^0.3.2"]
        );
    }

    #[test]
    fn sha256_matches_known_digests() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn detects_a_project_phar_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("composer.phar"), b"<?php").unwrap();
        assert_eq!(
            detect(dir.path()),
            Some(ComposerExecutable::Phar {
                phar: dir.path().join("composer.phar"),
                php: None
            })
        );
    }
}

#[cfg(all(test, unix))]
mod owned_launch_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    #[derive(Debug)]
    struct OwnedLauncher {
        root: PathBuf,
        retired: Arc<AtomicBool>,
        program: PathBuf,
    }

    struct Resource {
        marker: PathBuf,
        retired: Arc<AtomicBool>,
    }

    impl Drop for Resource {
        fn drop(&mut self) {
            self.retired.store(true, Ordering::SeqCst);
            let _ = std::fs::write(&self.marker, "retired");
        }
    }

    impl PhpLauncher for OwnedLauncher {
        fn label(&self) -> String {
            "Owned fixture".into()
        }
        fn php(&self) -> String {
            "php".into()
        }
        fn command(&self, _: &str, _: &[String], _: &Path) -> Result<Command, String> {
            Err("This transport requires an owned launch".into())
        }
        fn prepare_command(
            &self,
            _: &str,
            _: &[String],
            _: &Path,
        ) -> Result<PreparedPhpCommand, String> {
            let mut command = Command::new(&self.program);
            command.args(["-c", "[ ! -f retired ] || exit 11; printf started > started; while [ ! -f release ]; do sleep 0.01; done; [ ! -f retired ] || exit 12; printf 'composer fixture\\n'"])
                .current_dir(&self.root);
            Ok(PreparedPhpCommand {
                command,
                credentials: Some(Box::new(Resource {
                    marker: self.root.join("retired"),
                    retired: self.retired.clone(),
                })),
            })
        }
    }

    fn fixture(root: &Path, program: &str) -> (ComposerExecutable, Arc<AtomicBool>) {
        let retired = Arc::new(AtomicBool::new(false));
        (
            ComposerExecutable::Interpreter {
                launcher: Arc::new(OwnedLauncher {
                    root: root.into(),
                    retired: retired.clone(),
                    program: program.into(),
                }),
                phar: None,
            },
            retired,
        )
    }

    #[test]
    fn composer_run_keeps_transport_resources_until_output_is_reaped() {
        let dir = tempfile::tempdir().unwrap();
        let (composer, retired) = fixture(dir.path(), "sh");
        std::fs::write(dir.path().join("release"), "").unwrap();
        let (code, stdout, _) = composer.run(dir.path(), &["--version".into()]).unwrap();
        assert_eq!(code, 0);
        assert_eq!(stdout, "composer fixture\n");
        assert!(retired.load(Ordering::SeqCst));
        assert!(dir.path().join("retired").exists());
    }

    #[test]
    fn composer_streamed_launch_retires_on_completion_stop_and_spawn_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (composer, retired) = fixture(dir.path(), "sh");
        let mut task = composer
            .spawn(dir.path(), "fixture", &["install".into()])
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !dir.path().join("started").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!retired.load(Ordering::SeqCst));
        std::fs::write(dir.path().join("release"), "").unwrap();
        let mut output = Vec::new();
        while task.is_running() {
            assert!(Instant::now() < deadline);
            output.extend(task.poll());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(task.exit_code(), Some(0));
        assert!(output.iter().any(|line| line == "composer fixture"));
        assert!(retired.load(Ordering::SeqCst));

        let cancelled = tempfile::tempdir().unwrap();
        let (composer, retired) = fixture(cancelled.path(), "sh");
        let mut task = composer.spawn(cancelled.path(), "fixture", &[]).unwrap();
        assert!(!retired.load(Ordering::SeqCst));
        task.stop();
        assert!(retired.load(Ordering::SeqCst));
        drop(task);

        let failed = tempfile::tempdir().unwrap();
        let (composer, retired) = fixture(failed.path(), "/nonexistent/php-composer-fixture");
        assert!(composer.spawn(failed.path(), "fixture", &[]).is_err());
        assert!(retired.load(Ordering::SeqCst));
    }
}
