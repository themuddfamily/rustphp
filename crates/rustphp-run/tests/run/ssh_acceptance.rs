//! Real-SSH acceptance of the PHP consumers that have an SSH transport: the
//! browser preview relay and Composer through an SSH interpreter, each with
//! key authentication and with saved-password authentication typed through
//! the askpass bridge (no TTY). Runs only with `RUSTPHP_SSH_ACCEPTANCE=1`
//! against the sshd described by `rustphp_project::php::ssh_acceptance`.
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustphp_packages::composer::{ComposerAction, ComposerExecutable};
use rustphp_project::php::probe::output_with_askpass_helper;
use rustphp_project::php::ssh_acceptance::SshAcceptance;
use rustphp_project::php::PhpInterpreter;
use rustphp_run::php::{InterpreterLauncher, PreviewServer};

/// The `--exact` name of [`askpass_process`] in this test binary: the module
/// path below the binary's root (`tests/run/main.rs` declares this file as
/// `mod ssh_acceptance`). A bare `askpass_process` matches nothing, and the
/// password tests then get no password.
const ASKPASS_TEST: &str = "ssh_acceptance::askpass_process";

/// Started only by the acceptance askpass helper script.
#[test]
fn askpass_process() {
    rustphp_project::php::ssh_acceptance::askpass_process_main();
}

/// `php -r code -- args` on the host (uploads, listings, cleanup).
fn remote_php(
    php: &PhpInterpreter,
    root: &Path,
    helper: Option<&Path>,
    code: &str,
    args: &[&str],
) -> String {
    let mut argv = vec!["-r", code, "--"];
    argv.extend(args);
    output_with_askpass_helper(php, root, &argv, helper)
        .unwrap_or_else(|error| panic!("remote php -r {code}: {error}"))
}

/// Creates `remote_root` on the host with the given files.
fn upload(
    php: &PhpInterpreter,
    root: &Path,
    helper: Option<&Path>,
    remote_root: &str,
    files: &[(&str, &str)],
) {
    let code = "@mkdir($argv[1], 0755, true); for ($i = 2; $i + 1 < count($argv); $i += 2) { $f = $argv[1] . '/' . $argv[$i]; @mkdir(dirname($f), 0755, true); file_put_contents($f, $argv[$i + 1]); }";
    let mut args = vec![remote_root];
    for (name, content) in files {
        args.push(name);
        args.push(content);
    }
    remote_php(php, root, helper, code, &args);
}

fn remove(php: &PhpInterpreter, root: &Path, helper: Option<&Path>, remote_root: &str) {
    remote_php(php, root, helper, "$d = function ($p) use (&$d) { foreach (glob($p . '/{,.}*', GLOB_BRACE) as $e) { if (basename($e) === '.' || basename($e) === '..') continue; is_dir($e) && !is_link($e) ? $d($e) : unlink($e); } rmdir($p); }; $d($argv[1]);", &[remote_root]);
}

fn http_get(port: u16, path: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response
}

fn check_preview(
    label: &str,
    php: &PhpInterpreter,
    root: &Path,
    helper: Option<&Path>,
    remote_root: &str,
) {
    upload(
        php,
        root,
        helper,
        remote_root,
        &[
            ("index.php", "<?php echo '<html><body>ssh PHP preview ', PHP_VERSION, ' ', getcwd(), '</body></html>';"),
            ("static.txt", "static over ssh"),
        ],
    );
    let state = root.parent().unwrap().join(format!("state-{label}"));
    let mut server =
        PreviewServer::start_remote_with_askpass_helper(php, root, &state, true, helper)
            .unwrap_or_else(|error| panic!("{label}: SSH preview starts: {error}"));
    let url = server.url(&root.join("index.php")).unwrap();
    assert_eq!(url, format!("http://127.0.0.1:{}/index.php", server.port));
    let page = http_get(server.port, "/index.php");
    assert!(page.contains("ssh PHP preview 8.3."), "{label}: {page}");
    assert!(page.contains(remote_root), "{label}: {page}");
    assert!(page.contains("/_rustphp/revision"), "{label}: {page}");
    assert!(http_get(server.port, "/static.txt").ends_with("static over ssh"));
    assert!(http_get(server.port, "/_rustphp/revision").ends_with("\r\n\r\n1"));
    server.note_saved(&root.join("index.php"));
    assert!(http_get(server.port, "/_rustphp/revision").ends_with("\r\n\r\n2"));
    assert!(http_get(server.port, "/missing.php").contains("404"));
    let port = server.port;
    drop(server);
    assert!(!rustphp_run::php::is_listening(
        "127.0.0.1",
        port,
        Duration::from_millis(200)
    ));
    // The target-side guardian retired its PHP server and state directory.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let leftovers = remote_php(
            php,
            root,
            helper,
            "$s = []; foreach (glob(sys_get_temp_dir() . '/rustphp-preview-*') as $d) { if (preg_match('/^rustphp-preview-[0-9a-f]{32}$/', basename($d))) { $s[] = $d; } } foreach (glob('/proc/[0-9]*/cmdline') as $f) { if ($f === '/proc/' . getmypid() . '/cmdline') { continue; } $c = str_replace(\"\\0\", ' ', (string) @file_get_contents($f)); if (preg_match('# -S 127\\.0\\.0\\.1:[0-9]+ -t #', $c) && preg_match('#/router\\.php#', $c)) { $s[] = $c; } } echo implode(\"\\n\", $s);",
            &[],
        );
        if leftovers.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "{label}: remote preview leftovers: {leftovers}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    remove(php, root, helper, remote_root);
}

#[test]
fn real_ssh_preview_routes_through_the_relay_with_key_and_password_authentication() {
    let dir = tempfile::tempdir().unwrap();
    let Some(ssh) = SshAcceptance::from_env(&dir.path().join("ssh")) else {
        eprintln!("skipped: set RUSTPHP_SSH_ACCEPTANCE=1");
        return;
    };
    let root = dir.path().join("site");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php // local copy\n").unwrap();
    std::fs::write(root.join("static.txt"), "static over ssh").unwrap();
    let pid = std::process::id();

    // An unmapped root is refused before any transport starts.
    let unmapped = ssh.key_interpreter("SSH key PHP");
    let refused =
        PreviewServer::start_remote(&unmapped, &root, &dir.path().join("state-unmapped"), true)
            .err()
            .expect("unmapped root is refused");
    assert!(refused.contains("Map the PHP preview root"), "{refused}");

    let remote_root = format!("/tmp/rustphp-ssh-site-key-{pid}");
    let mut key = ssh.key_interpreter("SSH key PHP");
    SshAcceptance::map(&mut key, &root, &remote_root);
    check_preview("key", &key, &root, None, &remote_root);

    let helper = SshAcceptance::askpass_helper(dir.path(), ASKPASS_TEST);
    let remote_root = format!("/tmp/rustphp-ssh-site-password-{pid}");
    let mut password = ssh.password_interpreter("SSH password PHP");
    SshAcceptance::map(&mut password, &root, &remote_root);
    check_preview("password", &password, &root, Some(&helper), &remote_root);
}

/// Runs an action with streamed output, like the IDE console.
fn run(exe: &ComposerExecutable, dir: &Path, action: &ComposerAction) -> (i32, Vec<String>) {
    let mut task = exe.spawn(dir, &action.label(), &action.args()).unwrap();
    let start = Instant::now();
    let mut lines = Vec::new();
    while task.is_running() {
        lines.extend(task.poll());
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "{} timed out: {lines:#?}",
            action.label()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    lines.extend(task.poll());
    (task.exit_code().unwrap_or(-1), lines)
}

fn check_composer(
    label: &str,
    php: PhpInterpreter,
    root: &Path,
    helper: Option<&Path>,
    remote_root: &str,
) {
    upload(
        &php,
        root,
        helper,
        remote_root,
        &[
            (
                "composer.json",
                r#"{"name":"rustphp/ssh-acceptance","description":"RustPHP SSH acceptance","license":"MIT","autoload":{"psr-4":{"App\\":"src/"}},"scripts":{"hello":"@php -r \"echo 'hello from ', getcwd();\""}}"#,
            ),
            ("src/Greeter.php", "<?php\nnamespace App;\nclass Greeter { public static function hi(): string { return 'hi over ssh'; } }\n"),
        ],
    );
    let mut launcher = InterpreterLauncher::new(php.clone(), root);
    if let Some(helper) = helper {
        launcher = launcher.with_askpass_helper(helper);
    }
    let launcher: Arc<dyn rustphp_packages::composer::PhpLauncher> = Arc::new(launcher);
    let composer = ComposerExecutable::Interpreter {
        launcher: launcher.clone(),
        phar: None,
    };
    assert_eq!(composer.label(), format!("composer ({})", php.name));
    let version = composer
        .version(root)
        .unwrap_or_else(|error| panic!("{label}: composer --version over SSH: {error}"));
    assert!(
        version.starts_with("Composer version 2."),
        "{label}: {version}"
    );

    let (code, out) = run(&composer, root, &ComposerAction::Validate);
    assert_eq!(code, 0, "{label}: {out:#?}");
    let (code, out) = run(&composer, root, &ComposerAction::Install);
    assert_eq!(code, 0, "{label}: {out:#?}");
    assert!(
        out.iter()
            .any(|line| line.contains("Generating autoload files")),
        "{label}: {out:#?}"
    );
    let (code, out) = run(
        &composer,
        root,
        &ComposerAction::DumpAutoload { optimize: true },
    );
    assert_eq!(code, 0, "{label}: {out:#?}");
    let (code, out) = run(
        &composer,
        root,
        &ComposerAction::RunScript {
            name: "hello".into(),
            args: Vec::new(),
        },
    );
    assert_eq!(code, 0, "{label}: {out:#?}");
    assert!(
        out.iter()
            .any(|line| line.contains(&format!("hello from {remote_root}"))),
        "{label}: {out:#?}"
    );
    // The generated autoloader lives on the host and resolves the PSR-4 root.
    let greeting = remote_php(
        &php,
        root,
        helper,
        "require $argv[1] . '/vendor/autoload.php'; echo \\App\\Greeter::hi();",
        &[remote_root],
    );
    assert_eq!(greeting, "hi over ssh", "{label}");

    // A `composer.phar` in the project is mapped to the host's project path.
    remote_php(
        &php,
        root,
        helper,
        "copy('/usr/local/bin/composer', $argv[1] . '/composer.phar');",
        &[remote_root],
    );
    std::fs::write(root.join("composer.phar"), "").unwrap();
    let phar = ComposerExecutable::Interpreter {
        launcher,
        phar: Some(root.join("composer.phar")),
    };
    assert_eq!(
        phar.label(),
        format!(
            "php {} ({})",
            root.join("composer.phar").display(),
            php.name
        )
    );
    let (code, stdout, stderr) = phar.run(root, &["--version".into()]).unwrap();
    assert_eq!(code, 0, "{label}: {stderr}");
    assert!(
        stdout.starts_with("Composer version 2."),
        "{label}: {stdout}"
    );
    assert!(
        !stderr.contains("password") && !stdout.contains("password"),
        "{label}: {stdout}{stderr}"
    );
    remove(&php, root, helper, remote_root);
}

#[test]
fn real_ssh_composer_runs_through_the_interpreter_with_key_and_password_authentication() {
    let dir = tempfile::tempdir().unwrap();
    let Some(ssh) = SshAcceptance::from_env(&dir.path().join("ssh")) else {
        eprintln!("skipped: set RUSTPHP_SSH_ACCEPTANCE=1");
        return;
    };
    let pid = std::process::id();
    let root = dir.path().join("app");
    std::fs::create_dir(&root).unwrap();

    let remote_root = format!("/tmp/rustphp-composer-key-{pid}");
    let mut key = ssh.key_interpreter("SSH key PHP");
    SshAcceptance::map(&mut key, &root, &remote_root);
    check_composer("key", key, &root, None, &remote_root);

    let helper = SshAcceptance::askpass_helper(dir.path(), ASKPASS_TEST);
    let remote_root = format!("/tmp/rustphp-composer-password-{pid}");
    let mut password = ssh.password_interpreter("SSH password PHP");
    SshAcceptance::map(&mut password, &root, &remote_root);
    // Without an owned command the password transport is refused, never
    // started with a prompt nobody answers.
    let launcher = InterpreterLauncher::new(password.clone(), &root);
    let composer = ComposerExecutable::Interpreter {
        launcher: Arc::new(launcher),
        phar: None,
    };
    assert!(composer
        .command(&root, &["--version".into()])
        .unwrap_err()
        .contains("owned Composer command"));
    check_composer("password", password, &root, Some(&helper), &remote_root);
}
