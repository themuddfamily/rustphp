//! Local PHP built-in web server with an installed Xdebug extension. Nothing
//! listens outside loopback, and the owned child is reaped even on assertion
//! failure or an HTTP timeout.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustphp_debug::php::launch::{xdebug_available, xdebug_extension_to_load};
use rustphp_debug::php::zeroconf::{fetch_json, validate, validate_server, VALIDATION_FILE};

struct OwnedServer(Child);

impl Drop for OwnedServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn real_xdebug_web_validation_reports_configuration_and_preserves_existing_script() {
    let Ok(php) = which::which("php") else {
        eprintln!("SKIP live web validation: PHP CLI is unavailable");
        return;
    };
    if !xdebug_available(&php) {
        eprintln!(
            "SKIP live web validation: Xdebug extension is unavailable for {}",
            php.display()
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let ide_port = 9003;
    let idekey = "RUSTPHP-WEB-VALIDATION";
    let load = xdebug_extension_to_load(&php);
    // A free port is only probed, never reserved: another process can take it
    // before PHP binds. A server that exits (bind failure) is restarted on a
    // fresh port within the readiness deadline instead of failing the test.
    let spawn = || -> (OwnedServer, String) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut command = Command::new(&php);
        if let Some(extension) = &load {
            command.arg(format!("-dzend_extension={extension}"));
        }
        let server = OwnedServer(
            command
                .args([
                    "-dxdebug.mode=debug".to_string(),
                    "-dxdebug.start_with_request=trigger".to_string(),
                    "-dxdebug.client_host=127.0.0.1".to_string(),
                    format!("-dxdebug.client_port={ide_port}"),
                    format!("-dxdebug.idekey={idekey}"),
                    "-S".to_string(),
                    format!("127.0.0.1:{port}"),
                    "-t".to_string(),
                ])
                .arg(root.path())
                .env_remove("XDEBUG_CONFIG")
                .env("XDEBUG_MODE", "debug")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        (server, format!("http://127.0.0.1:{port}/{VALIDATION_FILE}"))
    };
    let (mut server, mut url) = spawn();
    let script = root.path().join(VALIDATION_FILE);
    std::fs::write(&script, "<?php echo 'existing project script';").unwrap();
    let error = validate_server(root.path(), &url, ide_port, idekey)
        .unwrap_err()
        .to_string();
    assert!(error.contains("already exists"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        "<?php echo 'existing project script';"
    );
    std::fs::remove_file(&script).unwrap();

    // Bounded readiness: a loaded host can delay PHP's startup and its
    // single-threaded request handling by seconds.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut restarts = 0;
    let findings = loop {
        match validate_server(root.path(), &url, ide_port, idekey) {
            Ok(findings) => break findings,
            Err(error) => {
                assert!(
                    Instant::now() < deadline,
                    "PHP web server did not validate: {error:#}"
                );
                if server.0.try_wait().unwrap().is_some() {
                    restarts += 1;
                    assert!(
                        restarts <= 5,
                        "PHP web server kept exiting before validation: {error:#}"
                    );
                    drop(server);
                    (server, url) = spawn();
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    };
    assert!(findings.iter().all(|finding| finding.ok), "{findings:?}");
    assert!(findings
        .iter()
        .any(|finding| finding.message.contains("xdebug.client_port = 9003")));
    assert!(findings.iter().any(|finding| finding
        .message
        .contains("xdebug.idekey = RUSTPHP-WEB-VALIDATION")));
    // The server answered validation already; a repeat fetch may still be
    // starved on a loaded host, so retry transport failures within a bound.
    let report = loop {
        match fetch_json(&url) {
            Ok(report) => break report,
            Err(error) => {
                assert!(
                    Instant::now() < deadline + Duration::from_secs(30),
                    "validation report fetch failed: {error:#}"
                );
                assert!(
                    server.0.try_wait().unwrap().is_none(),
                    "PHP web server exited after validation: {error:#}"
                );
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    };
    assert!(
        report["xdebug"]
            .as_str()
            .is_some_and(|version| version.starts_with("3.")),
        "{report}"
    );
    assert_eq!(report["sapi"], "cli-server");
    assert_eq!(report["mode"], "debug");
    assert_eq!(report["start_with_request"], "trigger");
    assert_eq!(report["client_host"], "127.0.0.1");
    assert_eq!(report["client_port"], "9003");
    assert_eq!(report["idekey"], idekey);
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        rustphp_debug::php::zeroconf::VALIDATION_SCRIPT
    );
    let wrong: Vec<_> = validate(&report, ide_port + 1, "DIFFERENT")
        .into_iter()
        .filter(|finding| !finding.ok)
        .map(|finding| finding.message)
        .collect();
    assert_eq!(wrong.len(), 2, "{wrong:?}");
    assert!(wrong.iter().any(|message| message.contains("client_port")));
    assert!(wrong.iter().any(|message| message.contains("idekey")));
}
