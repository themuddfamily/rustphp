//! Composer through a configured PHP interpreter (local or remote: Docker,
//! Compose, SSH, WSL, Vagrant) of `rustphp_project::php`, as a
//! [`PhpLauncher`] for `rustphp_packages::composer`.
use std::path::{Path, PathBuf};

use rustphp_packages::composer::{self, PhpLauncher};
use rustphp_project::php::{CommandLine, PhpInterpreter};

/// Runs Composer through a configured PHP interpreter.
#[derive(Debug)]
pub struct InterpreterLauncher {
    interpreter: PhpInterpreter,
    root: PathBuf,
    /// Replaces the IDE executable as the SSH password helper (embedders and
    /// protocol fixtures); `None` is the production path.
    askpass_helper: Option<PathBuf>,
}

impl InterpreterLauncher {
    pub fn new(interpreter: PhpInterpreter, root: impl Into<PathBuf>) -> Self {
        Self {
            interpreter,
            root: root.into(),
            askpass_helper: None,
        }
    }

    pub fn with_askpass_helper(mut self, helper: impl Into<PathBuf>) -> Self {
        self.askpass_helper = Some(helper.into());
        self
    }

    pub fn interpreter(&self) -> &PhpInterpreter {
        &self.interpreter
    }

    /// The local process running `program args` in the interpreter's
    /// environment, in the directory mapped from `cwd`.
    pub fn command_line(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<CommandLine, String> {
        if self.interpreter.target.is_remote()
            && self.interpreter.map_to_remote(&self.root, cwd).is_none()
        {
            return Err("Composer project directory has no PHP interpreter path mapping".into());
        }
        // `php <args>` maps straight to the interpreter; another program
        // (the environment's `composer`) is started by PHP itself, so every
        // transport the interpreter model supports works unchanged.
        let php_args: Vec<String> = if program == self.php() {
            args.to_vec()
        } else {
            let argv: Vec<String> = std::iter::once(program.to_string())
                .chain(args.iter().cloned())
                .map(|a| format!("'{}'", a.replace('\\', "\\\\").replace('\'', "\\'")))
                .collect();
            vec![
                "-r".into(),
                format!(
                    "$p = proc_open([{}], [STDIN, STDOUT, STDERR], $pipes); exit($p === false ? 127 : proc_close($p));",
                    argv.join(", ")
                ),
            ]
        };
        self.interpreter
            .command_line(&self.root, &php_args, Some(cwd))
    }
}

impl PhpLauncher for InterpreterLauncher {
    fn label(&self) -> String {
        self.interpreter.name.clone()
    }

    fn php(&self) -> String {
        self.interpreter.php.clone()
    }

    fn command(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<std::process::Command, String> {
        let line = self.command_line(program, args, cwd)?;
        if line.password_key.is_some() {
            return Err("SSH password authentication requires an owned Composer command".into());
        }
        Ok(line.to_command())
    }

    fn prepare_command(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<composer::PreparedPhpCommand, String> {
        let line = self.command_line(program, args, cwd)?;
        let mut command = line.to_command();
        let credentials = match &self.askpass_helper {
            Some(helper) => line.prepare_credentials_with_helper(&mut command, helper)?,
            None => line.prepare_credentials(&mut command)?,
        }
        .map(|bridge| Box::new(bridge) as Box<dyn Send>);
        Ok(composer::PreparedPhpCommand {
            command,
            credentials,
        })
    }

    fn map_path(&self, local: &Path) -> Result<String, String> {
        self.interpreter
            .map_to_remote(&self.root, local)
            .ok_or_else(|| {
                format!(
                    "Composer path {} has no interpreter mapping",
                    local.display()
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::php::{PathMapping, PhpTarget, SshAuth, SshTarget};

    #[test]
    fn composer_in_an_ssh_interpreter_runs_through_php_and_needs_an_owned_command() {
        let root = Path::new("/project/app");
        let mut interpreter = PhpInterpreter::remote(
            "SSH PHP",
            PhpTarget::Ssh(SshTarget {
                host: "php.invalid".into(),
                user: "dev".into(),
                auth: SshAuth::Password,
                ..Default::default()
            }),
            "/usr/local/bin/php",
        );
        interpreter
            .path_mappings
            .push(PathMapping::new(root, "/srv/app"));
        let launcher = InterpreterLauncher::new(interpreter, root);
        let args = vec!["--no-interaction".to_string(), "install".to_string()];
        let line = launcher.command_line("composer", &args, root).unwrap();
        assert_eq!(line.program, Path::new("ssh"));
        assert!(line.password_key.is_some());
        let remote = line.args.last().unwrap();
        assert!(remote.starts_with("cd "), "{remote}");
        for part in [
            "/srv/app",
            "&& exec ",
            "/usr/local/bin/php",
            "-r",
            "proc_open([",
            "composer",
            "--no-interaction",
            "install",
        ] {
            assert!(remote.contains(part), "{part} in {remote}");
        }
        assert!(!remote.contains("/project/app"), "{remote}");
        assert!(launcher
            .command("composer", &args, root)
            .unwrap_err()
            .contains("owned Composer command"));
        assert_eq!(
            launcher.map_path(&root.join("composer.phar")).unwrap(),
            "/srv/app/composer.phar"
        );
        assert!(launcher
            .command_line("composer", &args, Path::new("/elsewhere"))
            .unwrap_err()
            .contains("path mapping"));
    }

    /// `RUSTPHP_VAGRANT_ACCEPTANCE=1 RUSTPHP_VAGRANT_PROVIDER=libvirt` (see
    /// `rustphp_project::php::vagrant_acceptance`): Composer runs inside a real libvirt VM
    /// through the Vagrant interpreter (`PhpLauncher::command`, as the Composer tool window
    /// does). `composer install` writes `vendor/` through `/vagrant` into the project, and
    /// the generated autoloader then loads a project class in the guest.
    #[test]
    fn real_vagrant_libvirt_composer_install_writes_the_project_autoloader() {
        use rustphp_project::php::vagrant_acceptance::{Provider, VagrantAcceptance};
        if !VagrantAcceptance::enabled() || Provider::from_env() != Provider::Libvirt {
            return;
        }
        let base = std::env::var_os("RUSTPHP_DOCKER_SCRATCH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("vagrant-composer-")
            .tempdir_in(&base)
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(
            root.join("composer.json"),
            r#"{"name":"acme/app","autoload":{"psr-4":{"App\\":"src/"}},"require":{}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("src/Greeter.php"),
            "<?php\nnamespace App;\nfinal class Greeter { public function hi(): string { return 'hi from ' . PHP_OS; } }\n",
        )
        .unwrap();
        let machine = VagrantAcceptance::up(&root).unwrap();
        let launcher = InterpreterLauncher::new(machine.interpreter("Vagrant PHP"), &root);
        let run = |program: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            let output = launcher
                .command(program, &args, &root)
                .unwrap()
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{program} {args:?}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        assert!(run("composer", &["--version"]).contains("Composer"));
        run(
            "composer",
            &["install", "--no-interaction", "--no-progress"],
        );
        assert!(
            root.join("vendor/autoload.php").is_file(),
            "autoloader in the project"
        );
        assert_eq!(
            run(
                "php",
                &[
                    "-r",
                    "require 'vendor/autoload.php'; echo (new App\\Greeter)->hi();"
                ]
            ),
            "hi from Linux"
        );
        drop(machine);
    }
}
