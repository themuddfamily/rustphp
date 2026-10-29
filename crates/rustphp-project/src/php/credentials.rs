//! Saved-password SSH authentication for PHP consumers that have no UI prompt
//! loop. Reuse vcs's authenticated askpass transport rather than creating a
//! second protocol; vcs does not depend on the project model.
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rustphp_vcs::askpass::{AskpassServer, PromptKind};

/// Owns a private listener and responder for exactly one SSH password attempt.
/// No password is placed in process arguments, environment variables or files.
/// Drop after process retirement (including cancellation/error/timeout).
pub struct SshPasswordBridge {
    env: Vec<(String, String)>,
    stop: Arc<AtomicBool>,
    responder: Option<JoinHandle<()>>,
    failure: Arc<Mutex<Option<String>>>,
}

impl SshPasswordBridge {
    pub(crate) fn start(key: String, destination: String, helper: &Path) -> Result<Self, String> {
        if !helper.is_file() {
            return Err("The RustPHP SSH askpass helper is unavailable".into());
        }
        let server = AskpassServer::start()
            .map_err(|_| "Cannot start the PHP SSH credential bridge".to_string())?;
        let env = server.env(helper, 0);
        let stop = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));
        // Keyring calls may block on an OS unlock operation. Keep that call off
        // both the UI and responder threads: cancelling the bridge must always
        // retire its listener promptly. A late lookup only sends to a closed
        // channel and cannot answer any helper after its owner has gone away.
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("php-ssh-password-safe".into())
            .spawn(move || {
                let _ = tx.send(rustphp_secrets::get(&key));
            })
            .map_err(|_| "Cannot read the PHP SSH password safe".to_string())?;
        let cancelled = stop.clone();
        let problem = failure.clone();
        let responder = std::thread::Builder::new()
            .name("php-ssh-askpass".into())
            .spawn(move || {
                let mut password = None;
                let mut lookup_done = false;
                let mut pending = None;
                let mut answered = false;
                while !cancelled.load(Ordering::Acquire) {
                    if !lookup_done {
                        match rx.try_recv() {
                            Ok(Ok(Some(secret))) if !secret.contains(['\n', '\r', '\0']) => {
                                password = Some(secret);
                                lookup_done = true;
                            }
                            Ok(result) => {
                                lookup_done = true;
                                let message = if matches!(result, Ok(None)) {
                                    "No saved SSH password for this PHP interpreter"
                                } else {
                                    "Cannot read the saved SSH password; check the password safe"
                                };
                                *problem.lock().unwrap_or_else(|error| error.into_inner()) =
                                    Some(message.into());
                            }
                            Err(mpsc::TryRecvError::Disconnected) => lookup_done = true,
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                    }
                    if pending.is_none() {
                        pending = server.try_recv();
                    }
                    if let Some(request) = pending.take() {
                        if answered
                            || request.kind() != PromptKind::Secret
                            || !password_prompt(
                                &request.prompt,
                                &request.hint,
                                &destination,
                            )
                        {
                            if request.kind() == PromptKind::Secret {
                                *problem.lock().unwrap_or_else(|error| error.into_inner()) = Some(
                                    "The PHP SSH password prompt is unsupported or was rejected; use host-qualified password authentication or an SSH key".into(),
                                );
                            }
                            request.cancel();
                        } else if !lookup_done {
                            pending = Some(request);
                        } else if let Some(secret) = password.take() {
                            // One attempt only; never replay this password to
                            // another target, passphrase, host-key or OTP prompt.
                            if !cancelled.load(Ordering::Acquire) {
                                request.answer(&secret);
                                answered = true;
                            }
                        } else {
                            request.cancel();
                        }
                    }
                    std::thread::park_timeout(Duration::from_millis(10));
                }
                // Dropping pending requests refuses them; dropping the server
                // closes the listener and releases queued prompt replies.
            })
            .map_err(|_| "Cannot start the PHP SSH password responder".to_string())?;
        Ok(Self {
            env,
            stop,
            responder: Some(responder),
            failure,
        })
    }

    pub fn configure(&self, command: &mut Command) {
        command.envs(self.env.iter().cloned());
        // Force English local OpenSSH prompts; no remote environment assignment
        // or host-key option is changed by the credential bridge.
        command.env("LC_ALL", "C");
        if std::env::var_os("DISPLAY").is_none() {
            command.env("DISPLAY", "rustphp-askpass");
        }
    }

    /// A sanitized safe-lookup error, useful when a probe exits unsuccessfully.
    pub fn failure_reason(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl Drop for SshPasswordBridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(responder) = self.responder.take() {
            responder.thread().unpark();
            let _ = responder.join();
        }
    }
}

fn password_prompt(prompt: &str, hint: &str, destination: &str) -> bool {
    if !hint.is_empty() {
        return false;
    }
    let prompt = prompt.trim();
    let Some(identity) = prompt.strip_suffix("'s password:") else {
        return false;
    };
    identity == destination
        || (!destination.contains('@')
            && identity
                .rsplit_once('@')
                .is_some_and(|(_, host)| host == destination))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_vcs::askpass::{ask, ADDR_ENV, TOKEN_ENV};
    use std::io::Write;
    use std::time::Instant;

    fn value<'a>(bridge: &'a SshPasswordBridge, key: &str) -> &'a str {
        bridge
            .env
            .iter()
            .find(|(name, _)| name == key)
            .unwrap()
            .1
            .as_str()
    }

    fn seeded_key(root: &Path) -> String {
        let key = format!("test/php-ssh-askpass/{}", root.display());
        // Cache only: never configure or read a user's actual password safe.
        rustphp_secrets::keep_for_session(&key, "fixture-ssh-secret");
        key
    }

    #[test]
    fn password_prompts_are_scoped_and_other_auth_questions_are_refused() {
        let destination = "dev@php-fixture.invalid";
        assert!(password_prompt(
            "dev@php-fixture.invalid's password: ",
            "",
            destination
        ));
        assert!(
            !password_prompt("Password:", "", destination),
            "password prompts must identify the target"
        );
        for (prompt, hint) in [
            ("jump@other.invalid's password:", ""),
            ("Enter passphrase for key '/home/dev/id_rsa':", ""),
            ("Verification code:", ""),
            ("Are you sure you want to continue connecting (yes/no)?", ""),
            ("Password:", "confirm"),
            ("Password:", "none"),
        ] {
            assert!(!password_prompt(prompt, hint, destination));
        }
    }

    #[test]
    fn authenticated_bridge_rejects_wrong_tokens_and_retires_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = SshPasswordBridge::start(
            seeded_key(dir.path()),
            "dev@php-fixture.invalid".into(),
            &std::env::current_exe().unwrap(),
        )
        .unwrap();
        let addr = value(&bridge, ADDR_ENV).to_string();
        let token = value(&bridge, TOKEN_ENV).to_string();
        assert!(ask(
            &addr,
            "wrong-token",
            0,
            "",
            "dev@php-fixture.invalid's password:"
        )
        .unwrap()
        .is_none());
        assert!(ask(&addr, &token, 0, "confirm", "Password:")
            .unwrap()
            .is_none());
        assert!(ask(&addr, &token, 0, "", "other@jump.invalid's password:")
            .unwrap()
            .is_none());
        assert_eq!(
            ask(&addr, &token, 0, "", "dev@php-fixture.invalid's password:")
                .unwrap()
                .as_deref(),
            Some("fixture-ssh-secret")
        );
        assert!(
            ask(&addr, &token, 0, "", "dev@php-fixture.invalid's password:")
                .unwrap()
                .is_none(),
            "one password attempt only"
        );
        drop(bridge);
        let deadline = Instant::now() + Duration::from_secs(2);
        while std::net::TcpStream::connect(&addr).is_ok() {
            assert!(
                Instant::now() < deadline,
                "credential listener outlived its owner"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn safe_lookup_failure_is_sanitized_and_missing_helper_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let key = seeded_key(dir.path());
        rustphp_secrets::keep_for_session(&key, "invalid\npassword");
        let bridge = SshPasswordBridge::start(
            key.clone(),
            "dev@php-fixture.invalid".into(),
            &std::env::current_exe().unwrap(),
        )
        .unwrap();
        assert!(ask(
            value(&bridge, ADDR_ENV),
            value(&bridge, TOKEN_ENV),
            0,
            "",
            "dev@php-fixture.invalid's password:"
        )
        .unwrap()
        .is_none());
        let reason = bridge.failure_reason().unwrap();
        assert!(reason.contains("password safe"));
        assert!(!reason.contains("invalid\npassword"));
        assert!(SshPasswordBridge::start(
            key,
            "dev@php-fixture.invalid".into(),
            &dir.path().join("missing-helper")
        )
        .is_err());
    }

    /// Spawned only by the explicit fake helper fixture below, never by a real
    /// SSH client or a user configuration. Exit before libtest prints a result.
    #[test]
    fn askpass_fixture_process() {
        if std::env::var_os("RUSTPHP_PHP_ASKPASS_FIXTURE").is_none() {
            return;
        }
        let answer = ask(
            &std::env::var(ADDR_ENV).unwrap(),
            &std::env::var(TOKEN_ENV).unwrap(),
            0,
            "",
            &std::env::var("RUSTPHP_PHP_ASKPASS_FIXTURE_PROMPT").unwrap(),
        )
        .unwrap();
        if let Some(answer) = answer {
            writeln!(std::io::stdout(), "{answer}").unwrap();
            std::io::stdout().flush().unwrap();
            std::process::exit(0);
        }
        std::process::exit(1);
    }

    #[cfg(unix)]
    fn fake_ssh(root: &Path) -> (super::super::remote::CommandLine, std::path::PathBuf) {
        use super::super::remote::{PhpTarget, SshAuth, SshTarget};
        use std::os::unix::fs::PermissionsExt;
        let helper = root.join("fake-askpass");
        std::fs::write(&helper, "#!/bin/sh\nexport RUSTPHP_PHP_ASKPASS_FIXTURE_PROMPT=\"$1\"\n\"$RUSTPHP_PHP_ASKPASS_FIXTURE_EXE\" --exact php::credentials::tests::askpass_fixture_process --format terse --nocapture | tail -n 1\n").unwrap();
        let ssh = root.join("fake-ssh");
        std::fs::write(&ssh, "#!/bin/sh\ncase \" $* \" in *' StrictHostKeyChecking=yes '*) ;; *) exit 9;; esac\nanswer=$(\"$SSH_ASKPASS\" \"dev@php-fixture.invalid's password:\")\n[ \"$answer\" = 'fixture-ssh-secret' ] || exit 10\nif [ -n \"$RUSTPHP_PHP_ASKPASS_FIXTURE_HANG\" ]; then sleep 30; fi\nprintf 'PHP 8.4.1 (cli)\\n'\n").unwrap();
        for path in [&helper, &ssh] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let interpreter = super::super::PhpInterpreter::remote(
            "Fixture SSH",
            PhpTarget::Ssh(SshTarget {
                host: "php-fixture.invalid".into(),
                user: "dev".into(),
                auth: SshAuth::Password,
                ..Default::default()
            }),
            "php",
        );
        let mut line = interpreter
            .command_line(root, &["-v".into()], None)
            .unwrap();
        line.program = ssh;
        line.password_key = Some(seeded_key(root));
        line.env
            .push(("RUSTPHP_PHP_ASKPASS_FIXTURE".into(), "1".into()));
        line.env.push((
            "RUSTPHP_PHP_ASKPASS_FIXTURE_EXE".into(),
            std::env::current_exe().unwrap().to_string_lossy().into(),
        ));
        (line, helper)
    }

    #[cfg(unix)]
    #[test]
    fn fake_ssh_authenticates_with_saved_password_without_secret_in_command_or_env() {
        let dir = tempfile::tempdir().unwrap();
        let (line, helper) = fake_ssh(dir.path());
        let mut command = line.to_command();
        let bridge = line
            .prepare_credentials_with_helper(&mut command, &helper)
            .unwrap()
            .unwrap();
        assert!(!line.display().contains("fixture-ssh-secret"));
        assert!(!format!("{command:?}").contains("fixture-ssh-secret"));
        assert!(line
            .args
            .iter()
            .any(|arg| arg == "StrictHostKeyChecking=yes"));
        let output = crate::probe::command_output(command, Duration::from_secs(5)).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "PHP 8.4.1 (cli)\n");
        assert!(bridge.failure_reason().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn fake_ssh_timeout_retires_credential_listener() {
        let dir = tempfile::tempdir().unwrap();
        let (line, helper) = fake_ssh(dir.path());
        let mut command = line.to_command();
        command.env("RUSTPHP_PHP_ASKPASS_FIXTURE_HANG", "1");
        let bridge = line
            .prepare_credentials_with_helper(&mut command, &helper)
            .unwrap()
            .unwrap();
        let addr = value(&bridge, ADDR_ENV).to_string();
        assert_eq!(
            crate::probe::command_output(command, Duration::from_millis(200)),
            Err(crate::probe::ProbeError::TimedOut)
        );
        drop(bridge);
        let deadline = Instant::now() + Duration::from_secs(2);
        while std::net::TcpStream::connect(&addr).is_ok() {
            assert!(
                Instant::now() < deadline,
                "timeout leaked the credential listener"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
