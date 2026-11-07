//! Shared owned runner for PHP quality analysis and formatting, including
//! saved-password SSH transport and unsaved source input.
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{ToolCommand, ToolOutput};

pub(super) const MAX_OUTPUT: usize = 16 * 1024 * 1024;

struct OwnedChild {
    child: Child,
    tree: crate::ProcessTree,
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        self.tree.force(&mut self.child);
    }
}

pub fn run_tool_cancellable(
    command: &ToolCommand,
    timeout: Duration,
    cancel: &rustphp_core::CancellationToken,
) -> Result<ToolOutput, String> {
    execute(command, timeout, cancel, None)
}

fn execute(
    command: &ToolCommand,
    timeout: Duration,
    cancel: &rustphp_core::CancellationToken,
    helper: Option<&Path>,
) -> Result<ToolOutput, String> {
    if cancel.is_cancelled() {
        return Err("PHP quality job cancelled".into());
    }
    if command
        .input
        .as_ref()
        .is_some_and(|input| input.len() > MAX_OUTPUT)
    {
        return Err("PHP formatter input exceeds the 16 MiB limit".into());
    }
    let mut process = command.to_command();
    let credentials = match helper {
        Some(helper) => command.prepare_credentials_with_helper(&mut process, helper),
        None => command.prepare_credentials(&mut process),
    }?;
    process
        .env("NO_COLOR", "1")
        .stdin(if command.input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::ProcessTree::prepare(&mut process);
    let mut child = process
        .spawn()
        .map_err(|error| format!("Cannot run {}: {error}", command.program.display()))?;
    let tree = match crate::ProcessTree::new(&mut child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.to_string());
        }
    };
    let overflow = Arc::new(AtomicBool::new(false));
    let io_failed = Arc::new(AtomicBool::new(false));
    let reader = |mut pipe: Box<dyn Read + Send>| {
        let overflow = overflow.clone();
        let io_failed = io_failed.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if pipe
                .by_ref()
                .take(MAX_OUTPUT as u64 + 1)
                .read_to_end(&mut bytes)
                .is_err()
            {
                io_failed.store(true, Ordering::Release);
            }
            if bytes.len() > MAX_OUTPUT {
                overflow.store(true, Ordering::Release);
            }
            bytes
        })
    };
    let stdout = reader(Box::new(child.stdout.take().expect("piped stdout")));
    let stderr = reader(Box::new(child.stderr.take().expect("piped stderr")));
    let input = command.input.clone().map(|input| {
        let mut stdin = child.stdin.take().expect("piped stdin");
        std::thread::spawn(move || stdin.write_all(&input))
    });
    let mut owner = OwnedChild { child, tree };
    let started = Instant::now();
    let mut cancelled = false;
    let mut timed_out = false;
    let status = loop {
        cancelled |= cancel.is_cancelled();
        timed_out |= started.elapsed() >= timeout;
        if cancelled
            || timed_out
            || overflow.load(Ordering::Acquire)
            || io_failed.load(Ordering::Acquire)
        {
            owner.tree.request_force();
        }
        match owner.tree.poll(&mut owner.child) {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(error.to_string()),
        }
    };
    // The tree must physically retire before credentials are released; this
    // also unblocks readers and the stdin writer on every cancellation path.
    drop(owner);
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    let input_ok = input.is_none_or(|writer| matches!(writer.join(), Ok(Ok(()))));
    if cancelled || cancel.is_cancelled() {
        return Err("PHP quality job cancelled".into());
    }
    if timed_out {
        return Err(format!(
            "{} timed out after {}s",
            command.tool.label(),
            timeout.as_secs()
        ));
    }
    if overflow.load(Ordering::Acquire) {
        return Err("PHP quality output exceeds the 16 MiB limit".into());
    }
    if !input_ok || io_failed.load(Ordering::Acquire) {
        return Err("Cannot transfer PHP formatter input or quality output".into());
    }
    if let Some(reason) = credentials
        .as_ref()
        .and_then(|bridge| bridge.failure_reason())
    {
        return Err(reason);
    }
    Ok(ToolOutput {
        stdout: String::from_utf8(stdout)
            .map_err(|_| "PHP quality tool returned non-UTF-8 output".to_string())?,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        code: status.code(),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::php::interpreter::ssh_fixture as fixture;
    use crate::php::quality::{self, Purpose, QualityTool, ToolConfig};
    use crate::php::{PhpInterpreterLookup, PhpInterpreterRegistry};

    fn registry(root: &Path, php: &Path) -> PhpInterpreterRegistry {
        let interpreter = fixture::interpreter(root, php);
        let mut registry = PhpInterpreterRegistry {
            project: Some(interpreter.name.clone()),
            ..Default::default()
        };
        registry.interpreters.interpreters.push(interpreter);
        registry
    }

    #[test]
    fn remote_quality_and_unsaved_formatting_authenticate_without_local_temp_paths() {
        let Some(php) = which::which("php").ok() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (ssh, helper) = fixture::scripts(dir.path());
        let registry = registry(dir.path(), &php);
        let tool = dir.path().join("quality.php");
        std::fs::write(&tool, "<?php if (in_array('--report=json', $argv, true)) { echo '{\"files\":{}}'; exit; } $file = $argv[count($argv)-1]; file_put_contents($file, str_replace('unformatted', 'formatted', file_get_contents($file))); echo 'tool chatter'; fwrite(STDERR, 'tool warning');\n").unwrap();
        let config = ToolConfig {
            path: tool.to_string_lossy().into(),
            ..ToolConfig::for_tool(QualityTool::PhpCsFixer)
        };
        let file = dir.path().join("source.php");
        let source = "<?php // unformatted unsaved source\n";
        std::fs::write(&file, "<?php // disk\n").unwrap();
        let mut command = quality::remote_format_command(
            QualityTool::PhpCsFixer,
            &config,
            dir.path(),
            &file,
            source,
            &registry,
            true,
        )
        .unwrap()
        .unwrap();
        command.program = ssh.clone();
        command.env.extend(fixture::env(dir.path()));
        let staging = dir.path().join("remote-tmp");
        std::fs::create_dir(&staging).unwrap();
        command
            .env
            .push(("TMPDIR".into(), staging.to_string_lossy().into()));
        assert!(command.password_key.is_some());
        assert!(!command.command_line().contains(source));
        assert!(!format!("{command:?}").contains(source));
        let output = execute(
            &command,
            Duration::from_secs(5),
            &rustphp_core::CancellationToken::new(),
            Some(&helper),
        )
        .unwrap();
        assert_eq!(output.code, Some(0), "{}", output.stderr);
        assert_eq!(output.stdout, "<?php // formatted unsaved source\n");
        assert!(output.stderr.contains("tool chatter"));
        assert!(output.stderr.contains("tool warning"));
        assert_eq!(
            std::fs::read_dir(&staging).unwrap().count(),
            0,
            "remote staging files leaked after success"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "<?php // disk\n");
        let config = ToolConfig {
            path: tool.to_string_lossy().into(),
            ..ToolConfig::for_tool(QualityTool::Phpcs)
        };
        let mut analyze = quality::tool_command(
            QualityTool::Phpcs,
            &config,
            dir.path(),
            Purpose::Analyze(std::slice::from_ref(&file)),
            &registry,
            true,
        )
        .unwrap();
        analyze.program = ssh;
        analyze.env.extend(fixture::env(dir.path()));
        let output = execute(
            &analyze,
            Duration::from_secs(5),
            &rustphp_core::CancellationToken::new(),
            Some(&helper),
        )
        .unwrap();
        assert_eq!(output.stdout, "{\"files\":{}}");
        assert_eq!(output.code, Some(0));
        assert!(!format!("{analyze:?}").contains(fixture::SECRET));
        assert!(quality::remote_format_command(
            QualityTool::PhpCsFixer,
            &config,
            dir.path(),
            &file,
            source,
            &registry,
            false
        )
        .is_err());
    }

    /// `RUSTPHP_DOCKER_TESTS=1` with a cached `php:8.3-cli` image and the
    /// vendored php-cs-fixer phar (`RUSTPHP_PHP_CS_FIXER_PHAR`, default
    /// `~/.local/share/rustphp-tools/php-cs-fixer/php-cs-fixer.phar`): the
    /// external formatter runs through a Docker interpreter. The unsaved
    /// text travels over stdin and is staged inside the container, so the
    /// interpreter never needs to see a host temporary copy.
    #[test]
    fn docker_interpreter_formats_unsaved_text_through_stdin() {
        use rustphp_project::php::{DockerTarget, PhpInterpreter, PhpTarget};
        if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
            return;
        }
        let phar = std::env::var_os("RUSTPHP_PHP_CS_FIXER_PHAR")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| {
                    Path::new(&home)
                        .join(".local/share/rustphp-tools/php-cs-fixer/php-cs-fixer.phar")
                })
            })
            .filter(|path| path.is_file());
        let Some(phar) = phar else {
            eprintln!("php-cs-fixer phar not vendored; skipping");
            return;
        };
        // The project must be on a path the Docker daemon can bind-mount
        // (a snap daemon cannot see this process's /tmp): under the
        // persistent tools directory, removed with `dir`.
        let contexts = phar
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .join("docker-ctx");
        std::fs::create_dir_all(&contexts).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("rustphp-format-test-")
            .tempdir_in(&contexts)
            .unwrap();
        let root = dir.path().join("app");
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        // The tool lives in the project so the interpreter's path mapping
        // (project root → /opt/project) covers it.
        std::fs::copy(&phar, root.join("tools/php-cs-fixer.phar")).unwrap();
        let interpreter = PhpInterpreter::remote(
            "Docker PHP 8.3",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                run_options: "--cpuset-cpus=0-9".into(),
                ..Default::default()
            }),
            "php",
        );
        let mut registry = PhpInterpreterRegistry {
            project: Some(interpreter.name.clone()),
            ..Default::default()
        };
        registry.interpreters.interpreters.push(interpreter);
        let config = ToolConfig {
            path: root
                .join("tools/php-cs-fixer.phar")
                .to_string_lossy()
                .into(),
            timeout_secs: 120,
            ..ToolConfig::for_tool(QualityTool::PhpCsFixer)
        };
        let file = root.join("src/Sample.php");
        std::fs::write(&file, "<?php // on disk\n").unwrap();
        let source = "<?php\nnamespace App;\nclass Sample {\npublic function a( ){return 1;}\n}\n";
        let command = quality::remote_format_command(
            QualityTool::PhpCsFixer,
            &config,
            &root,
            &file,
            source,
            &registry,
            true,
        )
        .unwrap()
        .expect("a Docker interpreter formats remotely");
        let line = command.command_line();
        assert!(
            line.contains("/opt/project/tools/php-cs-fixer.phar"),
            "{line}"
        );
        assert!(!line.contains(source), "source travels over stdin: {line}");
        let formatted = quality::format_text(
            QualityTool::PhpCsFixer,
            &config,
            &root,
            &file,
            source,
            &registry,
            true,
        )
        .unwrap();
        assert_eq!(
            formatted,
            "<?php\n\nnamespace App;\n\nclass Sample\n{\n    public function a()\n    {\n        return 1;\n    }\n}\n"
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "<?php // on disk\n",
            "the file on disk is untouched"
        );
        assert!(
            !root
                .join("src")
                .read_dir()
                .unwrap()
                .any(|e| { e.unwrap().file_name() != "Sample.php" }),
            "no staging copy in the project"
        );
    }

    #[test]
    fn remote_quality_rejects_interactive_prompts_and_cancels_owned_helpers() {
        let Some(php) = which::which("php").ok() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (ssh, helper) = fixture::scripts(dir.path());
        let registry = registry(dir.path(), &php);
        let interpreter = registry.project_interpreter().unwrap();
        let line = interpreter
            .command_line(dir.path(), &["-v".into()], Some(dir.path()))
            .unwrap();
        let mut command = ToolCommand {
            tool: QualityTool::Phpcs,
            program: ssh,
            args: line.args,
            cwd: dir.path().into(),
            env: fixture::env(dir.path()),
            password_key: line.password_key,
            input: None,
            mapper: Default::default(),
        };
        command.env.push((
            "RUSTPHP_RUN_ASKPASS_PROMPT_OVERRIDE".into(),
            "Verification code:".into(),
        ));
        let error = execute(
            &command,
            Duration::from_secs(5),
            &rustphp_core::CancellationToken::new(),
            Some(&helper),
        )
        .unwrap_err();
        assert!(error.contains("unsupported"), "{error}");
        command
            .env
            .retain(|(key, _)| key != "RUSTPHP_RUN_ASKPASS_PROMPT_OVERRIDE");
        command
            .env
            .push(("RUSTPHP_RUN_FIXTURE_HANG".into(), "1".into()));
        let cancel = rustphp_core::CancellationToken::new();
        let worker_cancel = cancel.clone();
        let worker = std::thread::spawn(move || {
            execute(
                &command,
                Duration::from_secs(30),
                &worker_cancel,
                Some(&helper),
            )
        });
        fixture::wait_for(&dir.path().join("started"));
        let started = Instant::now();
        cancel.cancel();
        assert!(worker.join().unwrap().unwrap_err().contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
