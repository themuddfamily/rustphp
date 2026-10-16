//! Real loopback OpenSSH acceptance. Explicitly run this test alone: it starts
//! its own daemon and keys, never uses an existing server or user SSH config.
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustpy_deploy::{
    exec::{self, CommandSpec},
    SftpTransport, SshTarget, Transport,
};
use rustpy_project::interpreter_remote::{discover_configured, RemoteCandidate, RemoteKind};
use rustpy_run::process_owner::ProcessOwner;

fn executable(name: &str) -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os(name).unwrap_or_else(|| panic!("required explicit executable {name}")),
    );
    assert!(
        path.is_absolute() && path.is_file(),
        "{name} must select an absolute executable"
    );
    path
}

fn run(program: &Path, args: &[String]) -> exec::Output {
    let output = exec::run(
        &CommandSpec::new(program.to_string_lossy()).args(args.iter().cloned()),
        Duration::from_secs(15),
    )
    .unwrap_or_else(|error| panic!("admitted tool {} failed: {error}", program.display()));
    assert!(output.success, "{}: {}", program.display(), output.stderr);
    output
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[derive(Clone, Copy, Debug)]
struct Identity {
    pid: u32,
    start: u64,
    parent: u32,
}
fn identity(pid: u32) -> Option<Identity> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some(Identity {
        pid,
        parent: fields.get(1)?.parse().ok()?,
        start: fields.get(19)?.parse().ok()?,
    })
}
fn is_owned_descendant(mut child: Identity, ancestor: Identity) -> bool {
    for _ in 0..64 {
        if child.pid == ancestor.pid {
            return child.start == ancestor.start;
        }
        let Some(parent) = identity(child.parent) else {
            return false;
        };
        if parent.pid == child.pid {
            return false;
        }
        child = parent;
    }
    false
}
fn retired(captured: Identity) -> bool {
    identity(captured.pid).is_none_or(|current| current.start != captured.start)
}

struct Daemon {
    child: Child,
    owner: ProcessOwner,
    identity: Identity,
    stopped: bool,
}
impl Daemon {
    fn start(sshd: &Path, config: &Path, log: &Path) -> Self {
        let mut command = Command::new(sshd);
        command
            .args(["-D", "-e", "-f"])
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(log).unwrap());
        ProcessOwner::prepare(&mut command);
        let mut child = command.spawn().expect("explicit sshd must start");
        let owner = ProcessOwner::attach(&mut child).unwrap_or_else(|error| {
            let _ = child.kill();
            let _ = child.wait();
            panic!("cannot own sshd: {error}")
        });
        let captured = identity(child.id()).expect("Linux /proc sshd identity required");
        Self {
            child,
            owner,
            identity: captured,
            stopped: false,
        }
    }
    fn stop(&mut self) {
        if !self.stopped {
            self.owner.stop(&mut self.child);
            self.stopped = true;
        }
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

#[test]
#[ignore = "requires explicit RUSTPY_OPENSSH_ADMITTED=1, absolute SSHD/SSH/SCP/SSH_KEYGEN/PYTHON paths and existing login user; Linux only"]
fn configured_real_openssh_sdk_sftp_host_key_and_owned_retirement() {
    assert!(
        Path::new("/proc/self/stat").is_file(),
        "this acceptance uses Linux /proc physical identity, never silently skips"
    );
    assert_eq!(std::env::var("RUSTPY_OPENSSH_ADMITTED").as_deref(), Ok("1"));
    let sshd = executable("RUSTPY_TEST_SSHD");
    let ssh = executable("RUSTPY_TEST_SSH");
    let scp = executable("RUSTPY_TEST_SCP");
    let keygen = executable("RUSTPY_TEST_SSH_KEYGEN");
    let python = executable("RUSTPY_PROVIDER_PYTHON");
    let user =
        std::env::var("RUSTPY_TEST_SSH_USER").expect("explicit existing local login user required");
    assert!(
        !user.is_empty()
            && user
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)),
        "literal login user required"
    );
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for name in ["host", "user", "wrong-host"] {
        run(
            &keygen,
            &[
                "-q".into(),
                "-t".into(),
                "ed25519".into(),
                "-N".into(),
                "".into(),
                "-f".into(),
                root.join(name).to_string_lossy().into_owned(),
            ],
        );
    }
    let authorized = root.join("authorized_keys");
    std::fs::copy(root.join("user.pub"), &authorized).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&authorized, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener); // sshd must own the actual listener; a bind race fails readiness.
    let server_config = root.join("sshd_config");
    let path = |name: &str| root.join(name).to_string_lossy().into_owned();
    std::fs::write(&server_config, format!(
        "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile {}\nAuthorizedKeysFile {}\nAllowUsers {user}\nAuthenticationMethods publickey\nPubkeyAuthentication yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nPermitRootLogin prohibit-password\nStrictModes yes\nUseDNS no\nAllowAgentForwarding no\nAllowTcpForwarding no\nX11Forwarding no\nPermitTunnel no\nPermitUserEnvironment no\nSubsystem sftp internal-sftp\nLogLevel VERBOSE\n",
        quote(&path("host")), quote(&path("sshd.pid")), quote(&authorized.to_string_lossy())
    )).unwrap();
    let known = root.join("known_hosts");
    let known_line = |key: &str| {
        format!(
            "[127.0.0.1]:{port} {}\n",
            std::fs::read_to_string(root.join(key)).unwrap().trim()
        )
    };
    std::fs::write(&known, known_line("host.pub")).unwrap();
    let client_config = root.join("ssh_config");
    std::fs::write(&client_config, format!(
        "Host *\n  HostName 127.0.0.1\n  Port {port}\n  User {user}\n  IdentityFile {}\n  IdentitiesOnly yes\n  IdentityAgent none\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking yes\n  BatchMode yes\n  ConnectTimeout 2\n  ConnectionAttempts 1\n  ControlMaster no\n  ControlPath none\n  RequestTTY no\n  ForwardAgent no\n  ClearAllForwardings yes\n",
        quote(&path("user")), quote(&known.to_string_lossy())
    )).unwrap();
    let log = root.join("sshd.log");
    let mut daemon = Daemon::start(&sshd, &server_config, &log);
    let target = SshTarget::new("127.0.0.1", port, &user, Some(root.join("user")));
    let context = rustpy_deploy::transfer::Context {
        options: rustpy_deploy::options::Options {
            ssh_config_file: client_config.to_string_lossy().into_owned(),
            ssh_auth: "key".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    rustpy_deploy::transfer::with_context(context, || {
        let transport = SftpTransport::new(target.clone(), path("remote"))
            .unwrap()
            .with_programs(ssh.to_string_lossy(), scp.to_string_lossy())
            .with_scp_mode(rustpy_deploy::ScpMode::Sftp)
            .with_timeouts(Duration::from_secs(5), Duration::from_secs(10));
        std::fs::create_dir(root.join("remote")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match transport.test_connection() {
                Ok(_) => break,
                Err(error) => {
                    assert!(
                        daemon.owner.poll(&mut daemon.child).unwrap().is_none(),
                        "sshd exited: {}",
                        std::fs::read_to_string(&log).unwrap()
                    );
                    assert!(
                        Instant::now() < deadline,
                        "real sshd readiness/auth failed: {error:#}; {}",
                        std::fs::read_to_string(&log).unwrap()
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
        // A real host-key mismatch must fail closed, without transferring data
        // or rewriting the isolated known_hosts authority.
        let wrong = known_line("wrong-host.pub");
        std::fs::write(&known, &wrong).unwrap();
        let error = transport
            .test_connection()
            .expect_err("changed host key must refuse authentication");
        assert!(
            format!("{error:#}").to_lowercase().contains("host key"),
            "{error:#}"
        );
        assert_eq!(std::fs::read_to_string(&known).unwrap(), wrong);
        std::fs::write(&known, known_line("host.pub")).unwrap();
        let payload = b"actual SFTP \0 unicode: \xcf\x80\n";
        let local = root.join("source with spaces.bin");
        std::fs::write(&local, payload).unwrap();
        let remote = path("remote/roundtrip with spaces.bin");
        transport.upload(&local, &remote).unwrap();
        assert_eq!(
            transport.scp_mode(),
            rustpy_deploy::ScpMode::Sftp,
            "must exercise real SFTP, not legacy fallback"
        );
        let entries = transport.list(&path("remote")).unwrap();
        assert!(entries
            .iter()
            .any(|entry| entry.name == "roundtrip with spaces.bin"
                && entry.size == payload.len() as u64
                && !entry.is_dir));
        let downloaded = root.join("downloaded.bin");
        transport.download(&remote, &downloaded).unwrap();
        assert_eq!(std::fs::read(downloaded).unwrap(), payload);

        // This adapter passes arguments to REAL SSH with the private config.
        // No command is locally substituted; probe_detailed owns its child.
        let adapter = root.join("remote-python");
        let remote_quote = r#"remote_quote() { printf "'"; printf '%s' "$1" | sed "s/'/'\\\\''/g"; printf "'"; }
"#;
        let script = format!("#!/bin/sh\n{remote_quote}remote=$(remote_quote {})\nfor arg do remote=\"$remote $(remote_quote \"$arg\")\"; done\nexec {} -F {} -- {} \"$remote\"\n", quote(&python.to_string_lossy()), quote(&ssh.to_string_lossy()), quote(&client_config.to_string_lossy()), quote(&target.destination()));
        std::fs::write(&adapter, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let candidate = RemoteCandidate {
            kind: RemoteKind::Ssh,
            target: target.destination(),
            python: python.to_string_lossy().into_owned(),
            project_root: root.into(),
        };
        let rejected = discover_configured(std::slice::from_ref(&candidate), false, |_| {
            panic!("untrusted discovery must not execute transport")
        });
        assert!(rejected[0].is_err());
        let metadata = discover_configured(&[candidate], true, |_| {
            rustpy_project::interpreter::probe_detailed(&adapter, "configured loopback SSH")
                .map_err(|error| error.label())
        })
        .pop()
        .unwrap()
        .unwrap();
        let local_metadata =
            rustpy_project::interpreter::probe_detailed(&python, "configured local reference")
                .unwrap();
        assert_eq!(
            metadata.interpreter.version,
            local_metadata.interpreter.version
        );
        assert_eq!(
            metadata.interpreter.prefix,
            local_metadata.interpreter.prefix
        );
        assert_eq!(metadata.sysconfig, local_metadata.sysconfig);
        assert_eq!(metadata.bits, local_metadata.bits);
        assert_eq!(metadata.interpreter.path, adapter);

        let marker = root.join("owned-python.pid");
        let source = format!(
            "import os,time;open({},'w').write(str(os.getpid()));time.sleep(60)",
            serde_json::to_string(&marker.to_string_lossy()).unwrap()
        );
        let remote = rustpy_deploy::ssh::remote_sh(&format!(
            "exec {} -I -c {}",
            quote(&python.to_string_lossy()),
            quote(&source)
        ));
        let spec =
            rustpy_deploy::ssh::ssh_command(&target, &remote).with_program(ssh.to_string_lossy());
        let captured_context = rustpy_deploy::transfer::current();
        std::thread::scope(|scope| {
            let client = scope.spawn(move || {
                rustpy_deploy::transfer::with_context(captured_context, || {
                    exec::run(&spec, Duration::from_secs(12))
                })
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            let remote_identity = loop {
                if let Ok(pid) = std::fs::read_to_string(&marker) {
                    if let Ok(pid) = pid.parse::<u32>() {
                        if let Some(captured) = identity(pid) {
                            break captured;
                        }
                    }
                }
                assert!(
                    Instant::now() < deadline,
                    "real authenticated Python never published owned identity"
                );
                std::thread::sleep(Duration::from_millis(10));
            };
            assert!(
                is_owned_descendant(remote_identity, daemon.identity),
                "only this fixture daemon may own retirement target"
            );
            daemon.stop(); // Normal shared supervisor retirement, never signal guessed PIDs.
            let disconnected = client.join().unwrap();
            assert!(
                disconnected.is_err() || disconnected.is_ok_and(|output| !output.success),
                "stopping owned daemon interrupts actual remote child"
            );
            assert!(
                retired(remote_identity),
                "authenticated remote Python physically retired"
            );
        });
    });
    assert!(
        retired(daemon.identity),
        "sshd must be physically gone, not just stop-requested"
    );
}
