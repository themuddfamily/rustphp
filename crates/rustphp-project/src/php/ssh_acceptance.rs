//! Real-SSH acceptance environment shared by the PHP consumers' tests.
//!
//! Opt in with `RUSTPHP_SSH_ACCEPTANCE=1` and describe a disposable sshd that
//! has `php` (and `composer`) on its `PATH`:
//!
//! | variable                          | meaning                                  |
//! |-----------------------------------|------------------------------------------|
//! | `RUSTPHP_SSH_ACCEPTANCE_HOST`     | host name or address (`127.0.0.1`)       |
//! | `RUSTPHP_SSH_ACCEPTANCE_PORT`     | sshd port (`22`)                         |
//! | `RUSTPHP_SSH_ACCEPTANCE_USER`     | login user (`dev`)                       |
//! | `RUSTPHP_SSH_ACCEPTANCE_PASSWORD` | the user's password (password tests)     |
//! | `RUSTPHP_SSH_ACCEPTANCE_KEY`      | private key authorized for the user      |
//!
//! The host key is pinned with `ssh-keyscan` into a private `known_hosts`
//! (the transport keeps `StrictHostKeyChecking=yes`), and the saved password
//! lives only in the session cache of the password safe. Password tests need
//! an askpass helper: the test binary itself answers through
//! [`askpass_process_main`], started by the script [`SshAcceptance::askpass_helper`]
//! writes, exactly like the production `rustphp` executable does.
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{PathMapping, PhpInterpreter, PhpTarget, SshAuth, SshTarget};

/// `RUSTPHP_SSH_ACCEPTANCE_PROMPT`: the prompt the helper script forwards.
pub const PROMPT_ENV: &str = "RUSTPHP_SSH_ACCEPTANCE_PROMPT";
/// `RUSTPHP_SSH_ACCEPTANCE_ASKPASS`: set only for the helper process.
pub const ASKPASS_ENV: &str = "RUSTPHP_SSH_ACCEPTANCE_ASKPASS";

/// A reachable sshd with PHP for acceptance tests.
#[derive(Clone, Debug)]
pub struct SshAcceptance {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub key: Option<PathBuf>,
    /// `ssh -F` file pinning the host key into a private `known_hosts`.
    pub config_file: PathBuf,
}

impl SshAcceptance {
    /// `None` unless `RUSTPHP_SSH_ACCEPTANCE=1`. `dir` receives the pinned
    /// `known_hosts` and the ssh configuration file.
    pub fn from_env(dir: &Path) -> Option<Self> {
        std::env::var_os("RUSTPHP_SSH_ACCEPTANCE")?;
        let var = |name: &str| std::env::var(format!("RUSTPHP_SSH_ACCEPTANCE_{name}")).ok();
        let host = var("HOST").unwrap_or_else(|| "127.0.0.1".into());
        let port = var("PORT")
            .map(|port| port.parse().expect("RUSTPHP_SSH_ACCEPTANCE_PORT"))
            .unwrap_or(22);
        let user = var("USER").unwrap_or_else(|| "dev".into());
        let scan = Command::new("ssh-keyscan")
            .args(["-p", &port.to_string(), "-T", "5", &host])
            .output()
            .expect("ssh-keyscan");
        let known_hosts = String::from_utf8_lossy(&scan.stdout).into_owned();
        assert!(
            known_hosts.lines().any(|line| !line.starts_with('#')),
            "ssh-keyscan found no host key at {host}:{port}: {}",
            String::from_utf8_lossy(&scan.stderr)
        );
        std::fs::create_dir_all(dir).expect("acceptance directory");
        let known_hosts_file = dir.join("known_hosts");
        std::fs::write(&known_hosts_file, known_hosts).expect("known_hosts");
        let config_file = dir.join("ssh_config");
        std::fs::write(
            &config_file,
            format!(
                "Host *\n    UserKnownHostsFile {}\n    GlobalKnownHostsFile /dev/null\n    HashKnownHosts no\n",
                known_hosts_file.display()
            ),
        )
        .expect("ssh_config");
        Some(Self {
            host,
            port,
            user,
            password: var("PASSWORD").filter(|password| !password.is_empty()),
            key: var("KEY").map(PathBuf::from),
            config_file,
        })
    }

    pub fn target(&self, auth: SshAuth) -> SshTarget {
        SshTarget {
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            auth,
            ssh_config_file: Some(self.config_file.clone()),
            ..Default::default()
        }
    }

    /// `user@host`, as the transport and its password prompts name it.
    pub fn destination(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }

    /// An interpreter authenticating with the configured key pair.
    pub fn key_interpreter(&self, name: &str) -> PhpInterpreter {
        let key_file = self
            .key
            .clone()
            .expect("RUSTPHP_SSH_ACCEPTANCE_KEY is required for key authentication");
        PhpInterpreter::remote(
            name,
            PhpTarget::Ssh(self.target(SshAuth::KeyPair { key_file })),
            "php",
        )
    }

    /// An interpreter authenticating with the password saved in the session
    /// cache of the password safe (never the user's actual safe).
    pub fn password_interpreter(&self, name: &str) -> PhpInterpreter {
        let password = self
            .password
            .clone()
            .expect("RUSTPHP_SSH_ACCEPTANCE_PASSWORD is required for password authentication");
        let target = self.target(SshAuth::Password);
        rustphp_secrets::keep_for_session(&target.credential_key(), &password);
        PhpInterpreter::remote(name, PhpTarget::Ssh(target), "php")
    }

    /// Maps the local project `root` onto `remote_root` on the host.
    pub fn map(interpreter: &mut PhpInterpreter, root: &Path, remote_root: &str) {
        interpreter
            .path_mappings
            .push(PathMapping::new(root, remote_root));
    }

    /// Writes an askpass helper script that answers through this test
    /// binary's `exact_test` (a `#[test]` calling [`askpass_process_main`]).
    pub fn askpass_helper(dir: &Path, exact_test: &str) -> PathBuf {
        let helper = dir.join("rustphp-askpass");
        let exe = std::env::current_exe().expect("test executable");
        std::fs::write(
            &helper,
            format!(
                "#!/bin/sh\nexport {ASKPASS_ENV}=1 {PROMPT_ENV}=\"$1\"\n'{}' --exact {exact_test} --format terse --nocapture | tail -n 1\n",
                exe.display()
            ),
        )
        .expect("askpass helper");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755))
                .expect("askpass helper mode");
        }
        helper
    }
}

/// Body of the `#[test]` the helper script starts: answers one prompt from
/// the credential bridge and exits before libtest prints its summary. Returns
/// immediately outside a helper process.
pub fn askpass_process_main() {
    use std::io::Write;
    if std::env::var_os(ASKPASS_ENV).is_none() {
        return;
    }
    let reply = rustphp_vcs::askpass::ask(
        &std::env::var(rustphp_vcs::askpass::ADDR_ENV).unwrap_or_default(),
        &std::env::var(rustphp_vcs::askpass::TOKEN_ENV).unwrap_or_default(),
        0,
        &std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default(),
        &std::env::var(PROMPT_ENV).unwrap_or_default(),
    );
    if let Ok(Some(reply)) = reply {
        let _ = writeln!(std::io::stdout(), "{reply}");
        let _ = std::io::stdout().flush();
        std::process::exit(0);
    }
    std::process::exit(1);
}
