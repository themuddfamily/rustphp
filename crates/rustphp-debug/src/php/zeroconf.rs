//! Zero-configuration web debugging: browser bookmarklets that set the
//! Xdebug session cookie, and the "Web Server Debug Validation" script and
//! checks that explain why a server does not connect to the IDE.

use serde_json::Value;

#[path = "remote_validation.rs"]
pub mod remote;

/// `(label, javascript: URL)` bookmarklets for `idekey`.
pub fn bookmarklets(idekey: &str) -> Vec<(&'static str, String)> {
    let key: String = idekey
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let set = format!(
        "document.cookie='XDEBUG_SESSION={key};path=/;';document.cookie='XDEBUG_TRIGGER={key};path=/;';"
    );
    let clear = "document.cookie='XDEBUG_SESSION=;path=/;expires=Thu, 01 Jan 1970 00:00:01 GMT';\
                 document.cookie='XDEBUG_TRIGGER=;path=/;expires=Thu, 01 Jan 1970 00:00:01 GMT';";
    vec![
        (
            "Start debugger",
            format!("javascript:(function(){{{set}}})()"),
        ),
        (
            "Stop debugger",
            format!("javascript:(function(){{{clear}}})()"),
        ),
        (
            "Debug this page",
            format!("javascript:(function(){{{set}document.location.reload();}})()"),
        ),
    ]
}

/// The validation script deployed to the web server: it reports the
/// Xdebug configuration of the server as JSON.
pub const VALIDATION_SCRIPT: &str = r#"<?php
// Created by RustPHP's Web Server Debug Validation; safe to delete.
header('Content-Type: application/json');
$x = function ($k) { $v = ini_get($k); return $v === false ? null : $v; };
echo json_encode([
    'php' => PHP_VERSION,
    'sapi' => PHP_SAPI,
    'xdebug' => phpversion('xdebug') ?: null,
    'mode' => $x('xdebug.mode'),
    'client_host' => $x('xdebug.client_host'),
    'client_port' => $x('xdebug.client_port'),
    'start_with_request' => $x('xdebug.start_with_request'),
    'discover_client_host' => $x('xdebug.discover_client_host'),
    'idekey' => $x('xdebug.idekey'),
    'remote_enable' => $x('xdebug.remote_enable'),
    'remote_host' => $x('xdebug.remote_host'),
    'remote_connect_back' => $x('xdebug.remote_connect_back'),
    'remote_port' => $x('xdebug.remote_port'),
    'remote_addr' => isset($_SERVER['REMOTE_ADDR']) ? $_SERVER['REMOTE_ADDR'] : null,
    'zend_debugger' => extension_loaded('Zend Debugger'),
]);
"#;

/// File name the validation script is created as.
pub const VALIDATION_FILE: &str = "rustphp_debug_validation.php";

/// A problem with the server's debug configuration and how to fix it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub ok: bool,
    pub message: String,
}

fn text(report: &Value, key: &str) -> Option<String> {
    match &report[key] {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn is_local(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// Checks a validation report against the IDE's port and IDE key.
pub fn validate(report: &Value, ide_port: u16, idekey: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut add = |ok: bool, message: String| out.push(Finding { ok, message });
    let Some(version) = text(report, "xdebug") else {
        if report["zend_debugger"] == Value::Bool(true) {
            add(
                true,
                "Zend Debugger is loaded (use the Zend Debugger port)".into(),
            );
        } else {
            add(
                false,
                "Xdebug is not loaded: install it and enable it in php.ini (zend_extension=xdebug)"
                    .into(),
            );
        }
        return out;
    };
    add(
        true,
        format!(
            "Xdebug {version} on PHP {}",
            text(report, "php").unwrap_or_default()
        ),
    );
    let xdebug3 = !version.starts_with('2');
    if xdebug3 {
        let mode = text(report, "mode").unwrap_or_default();
        add(
            mode.split(',').any(|m| m.trim() == "debug"),
            format!("xdebug.mode = {mode:?} (must include \"debug\")"),
        );
        let start = text(report, "start_with_request").unwrap_or_else(|| "default".into());
        add(
            matches!(start.as_str(), "yes" | "trigger" | "default"),
            format!("xdebug.start_with_request = {start} (use \"trigger\" with the bookmarklets, or \"yes\")"),
        );
    } else {
        add(
            text(report, "remote_enable").as_deref() == Some("1"),
            "xdebug.remote_enable must be 1 (Xdebug 2)".into(),
        );
    }
    let port_key = if xdebug3 {
        "client_port"
    } else {
        "remote_port"
    };
    let port = text(report, port_key).and_then(|p| p.parse::<u16>().ok());
    add(
        port == Some(ide_port),
        format!(
            "xdebug.{port_key} = {} (the IDE listens on {ide_port})",
            port.map_or("unset".into(), |p| p.to_string())
        ),
    );
    let host_key = if xdebug3 {
        "client_host"
    } else {
        "remote_host"
    };
    let host = text(report, host_key).unwrap_or_else(|| "localhost".into());
    let discover_key = if xdebug3 {
        "discover_client_host"
    } else {
        "remote_connect_back"
    };
    let discover = text(report, discover_key).as_deref() == Some("1");
    let remote = text(report, "remote_addr").unwrap_or_default();
    let server_is_remote = !remote.is_empty() && !is_local(&remote);
    add(
        !(server_is_remote && is_local(&host) && !discover),
        format!(
            "xdebug.{host_key} = {host}{}",
            if server_is_remote && is_local(&host) && !discover {
                if xdebug3 {
                    " points at the server itself: set it to the IDE's address (host.docker.internal for Docker) or enable xdebug.discover_client_host"
                } else {
                    " points at the server itself: set it to the IDE's address (host.docker.internal for Docker) or enable xdebug.remote_connect_back"
                }
            } else {
                ""
            }
        ),
    );
    if let Some(key) = text(report, "idekey") {
        add(
            key == idekey || idekey.is_empty(),
            format!("xdebug.idekey = {key} (the IDE filters by {idekey})"),
        );
    }
    out
}

/// Creates the validation script in `web_root`, requests it at `url`
/// (plain HTTP) and checks the report. Returns the findings.
pub fn validate_server(
    web_root: &std::path::Path,
    url: &str,
    ide_port: u16,
    idekey: &str,
) -> anyhow::Result<Vec<Finding>> {
    let path = web_root.join(VALIDATION_FILE);
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(VALIDATION_SCRIPT.as_bytes())?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            anyhow::ensure!(
                std::fs::read(&path)? == VALIDATION_SCRIPT.as_bytes(),
                "{} already exists with different contents; remove or rename it before validation",
                path.display()
            );
        }
        Err(error) => return Err(error.into()),
    }
    let report = fetch_json(url)?;
    Ok(validate(&report, ide_port, idekey))
}

/// GETs `http://host[:port]/path` (HTTP/1.0, so no chunked bodies) and
/// parses the body as JSON.
pub fn fetch_json(url: &str) -> anyhow::Result<Value> {
    use std::io::{Read, Write};
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| anyhow::anyhow!("only http:// URLs can be validated"))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let address = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let mut stream = std::net::TcpStream::connect(address)?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: RustPHP\r\nConnection: close\r\n\r\n"
    )?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    let text = String::from_utf8_lossy(&response);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("invalid HTTP response"))?;
    let status = head.lines().next().unwrap_or_default();
    anyhow::ensure!(status.contains(" 200"), "the server answered {status}");
    serde_json::from_str(body.trim())
        .map_err(|e| anyhow::anyhow!("the validation script did not run ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bookmarklets_set_and_clear_the_session_cookie() {
        let marks = bookmarklets("ada's key");
        assert_eq!(marks.len(), 3);
        assert!(marks[0].1.starts_with("javascript:"));
        assert!(marks[0].1.contains("XDEBUG_SESSION=adaskey"));
        assert!(marks[1].1.contains("expires="));
        assert!(marks[2].1.contains("reload()"));
    }

    #[test]
    fn validation_reports_each_problem() {
        let good = json!({"php":"8.4.1","xdebug":"3.5.3","mode":"debug,develop","client_host":"host.docker.internal","client_port":"9003","start_with_request":"trigger","discover_client_host":"0","idekey":"","remote_addr":"172.17.0.1"});
        assert!(
            validate(&good, 9003, "RUSTPHP").iter().all(|f| f.ok),
            "{:?}",
            validate(&good, 9003, "RUSTPHP")
        );
        let bad = json!({"php":"8.4.1","xdebug":"3.5.3","mode":"develop","client_host":"localhost","client_port":"9000","start_with_request":"no","discover_client_host":"0","idekey":"OTHER","remote_addr":"10.0.0.7"});
        let findings = validate(&bad, 9003, "RUSTPHP");
        let failed: Vec<&str> = findings
            .iter()
            .filter(|f| !f.ok)
            .map(|f| f.message.as_str())
            .collect();
        assert_eq!(failed.len(), 5, "{failed:?}");
        assert!(failed.iter().any(|m| m.contains("mode")));
        assert!(failed.iter().any(|m| m.contains("client_port")));
        assert!(failed.iter().any(|m| m.contains("host.docker.internal")));
        assert!(failed.iter().any(|m| m.contains("idekey")));
        let missing = validate(&json!({"xdebug": null}), 9003, "K");
        assert!(!missing[0].ok);
        let x2 = validate(
            &json!({"xdebug":"2.9.8","remote_enable":"1","remote_port":"9000"}),
            9000,
            "",
        );
        assert!(x2.iter().all(|f| f.ok), "{x2:?}");
        let legacy = json!({"xdebug":"2.9.8","remote_enable":"1","remote_port":"9000", "remote_host":"127.0.0.1","remote_addr":"10.0.0.7"});
        let findings = validate(&legacy, 9000, "");
        assert!(findings
            .iter()
            .any(|f| !f.ok && f.message.contains("xdebug.remote_host")));
        let mut connect_back = legacy;
        connect_back["remote_connect_back"] = json!("1");
        assert!(validate(&connect_back, 9000, "").iter().all(|f| f.ok));
    }

    #[test]
    fn validation_never_overwrites_an_existing_web_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(VALIDATION_FILE);
        std::fs::write(&path, "<?php echo 'project file';").unwrap();
        let error = validate_server(dir.path(), "http://127.0.0.1:1/", 9003, "K")
            .unwrap_err()
            .to_string();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "<?php echo 'project file';"
        );
    }

    #[test]
    fn validation_script_reports_this_php() {
        let Ok(php) = which::which("php") else {
            return;
        };
        let output = std::process::Command::new(php)
            .args(["-r", &VALIDATION_SCRIPT.replace("<?php", "")])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(report["php"].is_string());
        assert_eq!(report["sapi"], "cli");
    }

    /// The validation script deployed to a real `php -S` server.
    #[test]
    fn validates_a_php_built_in_server() {
        let Ok(php) = which::which("php") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut server = std::process::Command::new(php)
            .args(["-S", &format!("127.0.0.1:{port}"), "-t"])
            .arg(dir.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let url = format!("http://127.0.0.1:{port}/{VALIDATION_FILE}");
        let mut findings = None;
        for _ in 0..100 {
            match validate_server(dir.path(), &url, 9003, "RUSTPHP") {
                Ok(f) => {
                    findings = Some(f);
                    break;
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        }
        let _ = server.kill();
        let _ = server.wait();
        let findings = findings.expect("the built-in server answered");
        // Xdebug is installed but not enabled for plain runs here.
        assert!(!findings.is_empty());
        assert!(dir.path().join(VALIDATION_FILE).is_file());
        assert!(fetch_json("https://example.invalid/").is_err());
    }
}
