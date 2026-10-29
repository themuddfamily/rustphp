//! Cache-only credential and fake local SSH fixtures; never contacts a host.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const SECRET: &str = "rustphp-run-fixture-password";

pub(crate) fn interpreter(root: &Path, php: &Path) -> rustphp_project::php::PhpInterpreter {
    use rustphp_project::php::{PathMapping, PhpInterpreter, PhpTarget, SshAuth, SshTarget};
    let target = SshTarget {
        host: "php-run-fixture.invalid".into(),
        user: "dev".into(),
        auth: SshAuth::Password,
        ..Default::default()
    };
    rustphp_secrets::keep_for_session(&target.credential_key(), SECRET);
    let mut interpreter =
        PhpInterpreter::remote("Fixture SSH", PhpTarget::Ssh(target), php.to_string_lossy());
    // The fake remote shell runs locally, but the actual transport is still the
    // SSH command plan and owns a separate helper protocol/lifetime.
    interpreter
        .path_mappings
        .push(PathMapping::new(root, root.to_string_lossy()));
    interpreter
}

pub(crate) fn scripts(root: &Path) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let helper = root.join("fake-askpass");
    std::fs::write(&helper, "#!/bin/sh\nexport RUSTPHP_RUN_ASKPASS_PROMPT=\"$1\"\n\"$RUSTPHP_RUN_ASKPASS_TEST_EXE\" --exact php::interpreter::ssh_fixture::askpass_process --format terse --nocapture | tail -n 1\n").unwrap();
    let ssh = root.join("fake-ssh");
    std::fs::write(&ssh, format!("#!/bin/sh\ncase \" $* \" in *' StrictHostKeyChecking=yes '*) ;; *) exit 9;; esac\nanswer=$(\"$SSH_ASKPASS\" \"${{RUSTPHP_RUN_ASKPASS_PROMPT_OVERRIDE:-dev@php-run-fixture.invalid's password:}}\")\n[ \"$answer\" = '{SECRET}' ] || exit 10\nprintf started > \"$RUSTPHP_RUN_FIXTURE_ROOT/started\"\nif [ -n \"$RUSTPHP_RUN_FIXTURE_HANG\" ]; then sleep 30; fi\nfor last do :; done\nexec sh -c \"$last\"\n")).unwrap();
    for path in [&helper, &ssh] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (ssh, helper)
}

pub(crate) fn env(root: &Path) -> Vec<(String, String)> {
    vec![
        ("RUSTPHP_RUN_ASKPASS_FIXTURE".into(), "1".into()),
        (
            "RUSTPHP_RUN_ASKPASS_TEST_EXE".into(),
            std::env::current_exe().unwrap().to_string_lossy().into(),
        ),
        (
            "RUSTPHP_RUN_FIXTURE_ROOT".into(),
            root.to_string_lossy().into(),
        ),
    ]
}

pub(crate) fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(Instant::now() < deadline, "fake SSH did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) fn retired(address: &str) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while std::net::TcpStream::connect(address).is_ok() {
        assert!(
            Instant::now() < deadline,
            "SSH credential listener outlived process retirement"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn askpass_process() {
    if std::env::var_os("RUSTPHP_RUN_ASKPASS_FIXTURE").is_none() {
        return;
    }
    let reply = rustphp_vcs::askpass::ask(
        &std::env::var(rustphp_vcs::askpass::ADDR_ENV).unwrap(),
        &std::env::var(rustphp_vcs::askpass::TOKEN_ENV).unwrap(),
        0,
        "",
        &std::env::var("RUSTPHP_RUN_ASKPASS_PROMPT").unwrap(),
    )
    .unwrap();
    if let Some(reply) = reply {
        writeln!(std::io::stdout(), "{reply}").unwrap();
        std::io::stdout().flush().unwrap();
        std::process::exit(0);
    }
    std::process::exit(1);
}
