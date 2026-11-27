//! Windows + real WSL acceptance (`RUSTPHP_WSL_ACCEPTANCE=1`, see
//! `rustphp_project::php::wsl_acceptance`): Composer, the PHP preview server and the
//! Xdebug connection plan through a WSL interpreter, run from a Windows process.
use std::io::{Read, Write};
use std::path::Path;

use rustphp_packages::composer::PhpLauncher;
use rustphp_project::php::remote::wsl_path;
use rustphp_project::php::wsl_acceptance::WslAcceptance;

use super::composer_launcher::InterpreterLauncher;
use super::preview::PreviewServer;

fn http_get(url: &str) -> String {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut stream = std::net::TcpStream::connect(host).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    write!(stream, "GET /{path} HTTP/1.0\r\nHost: {host}\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

/// Composer in the distribution through the Vagrant/WSL interpreter launcher (the
/// Composer tool window's `PhpLauncher::command`): `composer install` writes `vendor/`
/// into the Windows project through `/mnt/<drive>`.
#[test]
fn real_wsl_composer_install_writes_the_windows_project_autoloader() {
    let Some(wsl) = WslAcceptance::from_env() else {
        return;
    };
    let root = wsl.windows_project("composer");
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("composer.json"),
        r#"{"name":"acme/app","autoload":{"psr-4":{"App\\":"src/"}},"require":{}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src").join("Greeter.php"),
        "<?php\nnamespace App;\nfinal class Greeter { public function hi(): string { return 'hi from ' . PHP_OS; } }\n",
    )
    .unwrap();
    let launcher = InterpreterLauncher::new(wsl.interpreter("WSL PHP"), &root);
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
    assert!(root.join("vendor").join("autoload.php").is_file());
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
}

/// The PHP preview of a Windows project with a WSL interpreter: `php -S` runs in the
/// distribution behind the owned stdio relay; Windows fetches pages from its own
/// loopback port (no inbound firewall rule involved) and sees saved changes.
#[test]
fn real_wsl_preview_serves_the_windows_project_on_windows_loopback() {
    let Some(wsl) = WslAcceptance::from_env() else {
        return;
    };
    let root = wsl.windows_project("preview");
    std::fs::write(
        root.join("index.php"),
        "<?php echo 'preview from ', PHP_OS, ' at ', __FILE__;",
    )
    .unwrap();
    let state = wsl.windows_project("preview-state");
    let mut server =
        PreviewServer::start_remote(&wsl.interpreter("WSL PHP"), &root, &state, false).unwrap();
    let url = server.url(&root.join("index.php")).unwrap();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let remote = wsl_path(&root.to_string_lossy()).unwrap();
    let mut response = String::new();
    for _ in 0..60 {
        response = http_get(&url);
        if response.contains("preview from") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    assert!(
        response.contains(&format!("preview from Linux at {remote}/index.php")),
        "{response}"
    );
    std::fs::write(root.join("index.php"), "<?php echo 'changed in Windows';").unwrap();
    server.note_saved(&root.join("index.php"));
    let response = http_get(&server.url(&root.join("index.php")).unwrap());
    assert!(response.contains("changed in Windows"), "{response}");
    server.stop();
}

/// Debugging a script over WSL (NAT networking): the planned command resolves the
/// Windows host in the distribution at launch (the IPv4 default gateway; localhost in
/// mirrored mode) and Xdebug connects there with the IDE port and key. No listener is
/// opened on Windows (an inbound connection from the WSL network would need a Windows
/// Firewall rule), so Xdebug's own log proves where it connected.
#[test]
fn real_wsl_xdebug_targets_the_windows_host_with_the_ide_port_and_key() {
    let Some(wsl) = WslAcceptance::from_env() else {
        return;
    };
    let root = wsl.windows_project("debug");
    std::fs::write(
        root.join("debugged.php"),
        "<?php echo 'ran ', basename(__FILE__);",
    )
    .unwrap();
    let log = format!("/tmp/rustphp-wsl-xdebug-{}.log", std::process::id());
    let mut php = wsl.interpreter("WSL Xdebug");
    php.options.extend([
        rustphp_project::php::IniDirective::new("xdebug.log", &log),
        rustphp_project::php::IniDirective::new("xdebug.connect_timeout_ms", "300"),
    ]);
    let port = 49_317;
    let line = super::debug_connection::command(
        &php,
        &root,
        &root,
        &[root.join("debugged.php").to_string_lossy().into_owned()],
        &[],
        &[],
        true,
        port,
        "RUSTPHP-WSL",
        false,
    )
    .unwrap();
    assert_eq!(line.program, Path::new("wsl.exe"));
    let output = line.to_command().output().unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("ran debugged.php"),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let route = wsl
        .wsl(&["--exec", "ip", "-4", "route", "show", "default"])
        .output()
        .unwrap();
    let route = String::from_utf8_lossy(&route.stdout).into_owned();
    let mode = wsl
        .wsl(&["--exec", "wslinfo", "--networking-mode"])
        .output()
        .unwrap();
    let mirrored = String::from_utf8_lossy(&mode.stdout).trim() == "mirrored";
    let host = if mirrored {
        "127.0.0.1".to_string()
    } else {
        route
            .split_whitespace()
            .nth(2)
            .expect("default gateway")
            .to_string()
    };
    let xdebug_log = wsl.wsl(&["--exec", "cat", &log]).output().unwrap();
    let xdebug_log = String::from_utf8_lossy(&xdebug_log.stdout).into_owned();
    let _ = wsl.wsl(&["--exec", "rm", "-f", &log]).status();
    assert!(
        xdebug_log.contains(&format!("{host}:{port}")),
        "Xdebug connects to the Windows host {host}:{port}: {xdebug_log}"
    );
    // The planned command runs the mapped script with the IDE key and port.
    let remote = wsl_path(&root.to_string_lossy()).unwrap();
    let planned = line.args.join(" ");
    assert!(
        planned.contains(&format!("{remote}/debugged.php")),
        "{planned}"
    );
    assert!(planned.contains("RUSTPHP-WSL"), "{planned}");
    assert!(planned.contains(&port.to_string()), "{planned}");
}
