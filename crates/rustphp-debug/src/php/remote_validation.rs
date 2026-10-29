//! Owned, authenticated web validation through an explicitly chosen PHP target.
use super::{validate, Finding, VALIDATION_SCRIPT};
use anyhow::{bail, ensure, Context, Result};
use rustphp_core::process_tree::ProcessTree;
use rustphp_project::php::PhpInterpreter;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REPORT: u64 = 64 * 1024;

fn encoded(value: &str) -> String {
    format!(
        "base64_decode('{}')",
        super::super::dbgp::base64_encode(value.as_bytes())
    )
}

struct OwnedScript {
    path: String,
    url: String,
    content: String,
    token: String,
}

impl OwnedScript {
    fn new(root: &str, web_url: &str) -> Result<Self> {
        ensure!(
            !root.is_empty() && root.len() <= 4096 && !root.contains(['\0', '\n', '\r']),
            "Enter a valid web root on the interpreter target"
        );
        // ureq validates the authority when executing; reject query/fragment here
        // because the selected URL must identify a directory, not a request.
        ensure!(
            (web_url.starts_with("http://") || web_url.starts_with("https://"))
                && !web_url.contains(['?', '#', '\r', '\n'])
                && web_url.len() <= 8192,
            "Enter an HTTP(S) web-root URL without query or fragment"
        );
        let mut random = [0u8; 32];
        getrandom::fill(&mut random)
            .map_err(|_| anyhow::anyhow!("Cannot generate validation token"))?;
        let token = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let file = format!("rustphp-validation-{token}.php");
        let content = VALIDATION_SCRIPT.replacen("<?php", &format!("<?php\nif (!isset($_GET['rustphp_token']) || !is_string($_GET['rustphp_token']) || !hash_equals('{token}', $_GET['rustphp_token'])) {{ http_response_code(404); exit; }}\nheader('Cache-Control: no-store');"), 1)
            .replacen("'php' =>", &format!("'rustphp_token' => '{token}',\n    'php' =>"), 1);
        Ok(Self {
            path: format!("{}/{file}", root.trim_end_matches('/')),
            url: format!(
                "{}/{file}?rustphp_token={token}",
                web_url.trim_end_matches('/')
            ),
            content,
            token,
        })
    }

    fn stage(&self) -> String {
        format!("$p={};$s={};$f=@fopen($p,'x');if(!$f){{exit(71);}}$n=0;while($n<strlen($s)){{$w=fwrite($f,substr($s,$n));if($w===false||$w===0){{fclose($f);exit(72);}}$n+=$w;}}fclose($f);", encoded(&self.path), encoded(&self.content))
    }

    fn cleanup(&self) -> String {
        // Never remove a file changed by the server/user, or follow a symlink.
        format!("$p={};$s={};if(is_link($p)){{exit(73);}}if(!file_exists($p)){{exit(0);}}if(@file_get_contents($p)!==$s){{exit(74);}}if(!@unlink($p)){{exit(75);}}", encoded(&self.path), encoded(&self.content))
    }
}

fn run_php(
    interpreter: &PhpInterpreter,
    project: &Path,
    php: &str,
    cancel: &AtomicBool,
    cleanup: bool,
) -> Result<()> {
    if !cleanup && cancel.load(Ordering::Acquire) {
        bail!("Validation cancelled");
    }
    let line = interpreter
        .command_line(
            project,
            &["-dxdebug.mode=off".into(), "-r".into(), php.into()],
            None,
        )
        .map_err(anyhow::Error::msg)?;
    let mut command = line.to_command();
    let credentials = line
        .prepare_credentials(&mut command)
        .map_err(anyhow::Error::msg)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    ProcessTree::prepare(&mut command);
    let mut child = command
        .spawn()
        .context("Cannot start validation interpreter")?;
    let tree = match ProcessTree::new(&mut child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.into());
        }
    };
    let started = Instant::now();
    let result = loop {
        match tree.poll(&mut child) {
            Ok(Some(status)) => {
                break if status.success() {
                    Ok(())
                } else {
                    Err(anyhow::anyhow!("Validation interpreter failed ({status})"))
                }
            }
            Err(error) => break Err(error.into()),
            _ => {}
        }
        if started.elapsed() >= TIMEOUT || (!cleanup && cancel.load(Ordering::Acquire)) {
            break Err(anyhow::anyhow!(
                "Validation cancelled or interpreter timed out"
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    tree.force(&mut child);
    let _ = child.wait();
    // Askpass must remain alive until the entire owned SSH process tree retires.
    drop(credentials);
    result
}

fn fetch(url: &str, cancel: &AtomicBool) -> Result<Value> {
    ensure!(!cancel.load(Ordering::Acquire), "Validation cancelled");
    // Disable redirects: the authenticated URL must never travel to another host.
    let agent = rustphp_net::agent_builder(url)
        .redirects(0)
        .timeout(TIMEOUT)
        .build();
    let response = agent
        .get(url)
        .set("Cache-Control", "no-store")
        .call()
        .map_err(|_| anyhow::anyhow!("Web validation HTTP(S) request failed"))?;
    ensure!(
        response.status() == 200,
        "Web validation did not return HTTP 200"
    );
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_REPORT + 1)
        .read_to_end(&mut bytes)
        .context("Cannot read web validation response")?;
    ensure!(
        bytes.len() as u64 <= MAX_REPORT,
        "Web validation response is too large"
    );
    ensure!(!cancel.load(Ordering::Acquire), "Validation cancelled");
    serde_json::from_slice(&bytes).context("The validation script did not return JSON")
}

fn execute(
    owned: &OwnedScript,
    mut run: impl FnMut(&str, bool) -> Result<()>,
    mut get: impl FnMut(&str) -> Result<Value>,
    port: u16,
    key: &str,
) -> Result<Vec<Finding>> {
    // Cleanup is attempted even when staging/HTTP fails: a transport can lose
    // its response after writing the file. Only exact owned content is removed.
    let result = run(&owned.stage(), false).and_then(|()| {
        let report = get(&owned.url)?;
        ensure!(
            report["rustphp_token"].as_str() == Some(owned.token.as_str()),
            "Web-root URL did not reach this validation script"
        );
        Ok(validate(&report, port, key))
    });
    let cleanup = run(&owned.cleanup(), true);
    match (result, cleanup) {
        (result, Ok(())) => result,
        (Ok(_), Err(_)) => bail!(
            "Validation finished but its owned script could not be removed: {}",
            owned.path
        ),
        (Err(error), Err(_)) => Err(error.context(format!(
            "Owned validation script cleanup failed: {}",
            owned.path
        ))),
    }
}

/// Validates an explicitly chosen interpreter's web root. All configured target
/// command transports are supported; the root must be shared with its web SAPI.
/// The caller owns cancellation and must admit only trusted project execution.
pub fn validate_remote(
    interpreter: &PhpInterpreter,
    project: &Path,
    web_root: &str,
    web_url: &str,
    port: u16,
    key: &str,
    cancel: &AtomicBool,
) -> Result<Vec<Finding>> {
    let owned = OwnedScript::new(web_root, web_url)?;
    execute(
        &owned,
        |php, cleanup| run_php(interpreter, project, php, cancel, cleanup),
        |url| fetch(url, cancel),
        port,
        key,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn authenticated_report_is_checked_and_cleanup_runs_after_http_failure() {
        let script = OwnedScript::new("/srv/web", "https://example.invalid/app").unwrap();
        assert!(script.content.contains("hash_equals("));
        assert!(script.stage().contains("fopen($p,'x')"));
        assert!(script.cleanup().contains("file_get_contents($p)!==$s"));
        assert!(script.url.contains(&script.token));
        let calls = RefCell::new(Vec::new());
        let result = execute(
            &script,
            |_, cleanup| {
                calls.borrow_mut().push(cleanup);
                Ok(())
            },
            |_| bail!("HTTP failed"),
            9003,
            "key",
        );
        assert!(result.is_err());
        assert_eq!(*calls.borrow(), [false, true]);
        calls.borrow_mut().clear();
        let findings = execute(
            &script,
            |_, cleanup| {
                calls.borrow_mut().push(cleanup);
                Ok(())
            },
            |_| {
                Ok(serde_json::json!({"rustphp_token": script.token, "php": "8.3", "xdebug": null}))
            },
            9003,
            "key",
        )
        .unwrap();
        assert!(!findings[0].ok);
        assert_eq!(*calls.borrow(), [false, true]);
    }

    #[test]
    fn failed_staging_and_wrong_endpoint_still_cleanup_without_deleting_foreign_content() {
        let script = OwnedScript::new("/srv/web", "http://example.invalid").unwrap();
        let mut calls = 0;
        assert!(execute(
            &script,
            |_, cleanup| {
                calls += 1;
                if cleanup {
                    Ok(())
                } else {
                    bail!("lost staging response")
                }
            },
            |_| panic!("HTTP after failed stage"),
            9003,
            ""
        )
        .is_err());
        assert_eq!(calls, 2);
        assert!(execute(
            &script,
            |_, _| Ok(()),
            |_| Ok(serde_json::json!({"xdebug":"3.5"})),
            9003,
            ""
        )
        .is_err());
        assert!(OwnedScript::new("/srv/web", "https://example.invalid/?q=1").is_err());
    }
    #[test]
    fn bounded_http_fixture_receives_authenticated_request_and_honors_cancellation() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let script = OwnedScript::new(
            "/srv/web",
            &format!("http://{}", listener.local_addr().unwrap()),
        )
        .unwrap();
        let token = script.token.clone();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
                assert!(request.len() < 8192);
            }
            assert!(String::from_utf8(request)
                .unwrap()
                .contains(&format!("?rustphp_token={token} HTTP/1.1")));
            let body = serde_json::json!({"rustphp_token":token,"xdebug":null}).to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let cancel = AtomicBool::new(false);
        let report = fetch(&script.url, &cancel).unwrap();
        assert_eq!(
            report["rustphp_token"].as_str(),
            Some(script.token.as_str())
        );
        server.join().unwrap();
        cancel.store(true, Ordering::Release);
        assert!(fetch(&script.url, &cancel).is_err());
    }

    #[test]
    fn staging_collision_and_cleanup_failure_remain_visible() {
        let script = OwnedScript::new("/srv/web", "https://example.invalid").unwrap();
        let error = execute(
            &script,
            |_, _| bail!("foreign file must be retained"),
            |_| panic!("HTTP after collision"),
            9003,
            "",
        )
        .unwrap_err();
        assert!(error.to_string().contains("cleanup failed"));
        assert!(script.cleanup().contains("is_link($p)"));
        assert!(script.cleanup().contains("exit(74)"));
    }
    #[test]
    fn local_php_fixture_never_overwrites_or_removes_replaced_validation_file() {
        let Ok(php) = which::which("php") else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        let interpreter = PhpInterpreter::local("fixture", php);
        let owned =
            OwnedScript::new(root.path().to_str().unwrap(), "https://example.invalid").unwrap();
        let cancel = AtomicBool::new(false);
        run_php(&interpreter, root.path(), &owned.stage(), &cancel, false).unwrap();
        assert_eq!(std::fs::read_to_string(&owned.path).unwrap(), owned.content);
        assert!(run_php(&interpreter, root.path(), &owned.stage(), &cancel, false).is_err());
        std::fs::write(&owned.path, "user replacement").unwrap();
        assert!(run_php(&interpreter, root.path(), &owned.cleanup(), &cancel, true).is_err());
        assert_eq!(
            std::fs::read_to_string(&owned.path).unwrap(),
            "user replacement"
        );
        std::fs::write(&owned.path, &owned.content).unwrap();
        cancel.store(true, Ordering::Release);
        run_php(&interpreter, root.path(), &owned.cleanup(), &cancel, true).unwrap();
        assert!(!Path::new(&owned.path).exists());
    }

    #[test]
    fn http_fixture_rejects_redirects_and_oversized_reports() {
        use std::io::Write;
        for response in [
            "HTTP/1.1 302 Found\r\nLocation: https://example.invalid/leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", MAX_REPORT + 1, "x".repeat(MAX_REPORT as usize + 1)),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/probe", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut request = [0u8; 8192];
                let _ = socket.read(&mut request);
                let _ = socket.write_all(response.as_bytes());
            });
            assert!(fetch(&url, &AtomicBool::new(false)).is_err());
            server.join().unwrap();
        }
    }
    #[cfg(unix)]
    #[test]
    fn fake_interpreter_cancellation_retires_owned_command_promptly() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;
        let root = tempfile::tempdir().unwrap();
        let fake = root.path().join("php-fixture");
        std::fs::write(&fake, "#!/bin/sh\nsleep 30 &\nwait\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let interpreter = PhpInterpreter::local("fake", fake);
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            signal.store(true, Ordering::Release);
        });
        let start = Instant::now();
        assert!(run_php(&interpreter, root.path(), "echo 1;", &cancel, false).is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
        canceller.join().unwrap();
    }
}
