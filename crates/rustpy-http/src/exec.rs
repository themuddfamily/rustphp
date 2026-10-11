//! Request execution with `ureq` (blocking, or on a background thread).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use serde::{Deserialize, Serialize};

use crate::parser::HttpRequest;

/// Maximum response body kept in memory.
const MAX_BODY: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HttpResponse {
    /// `0` when the request could not be sent (see `error`).
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    /// Response body as text; JSON bodies are pretty-printed.
    pub body: String,
    pub content_type: String,
    pub elapsed: Duration,
    /// Body size in bytes (before pretty-printing).
    pub size: usize,
    /// Transport / setup error (connection refused, DNS, missing body file, …).
    pub error: Option<String>,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        self.error.is_none() && (200..300).contains(&self.status)
    }

    /// `HTTP/1.1 200 OK` style status line.
    pub fn status_line(&self) -> String {
        match &self.error {
            Some(e) => format!("Error: {e}"),
            None => format!("{} {}", self.status, self.status_text),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn error_response(error: String, elapsed: Duration) -> HttpResponse {
    HttpResponse {
        error: Some(error),
        elapsed,
        ..Default::default()
    }
}

fn normalize_url(url: &str) -> String {
    let u = url.trim();
    if u.contains("://") {
        u.to_string()
    } else {
        format!("http://{u}")
    }
}

/// Executes `req` (variables must already be resolved) and returns the response.
/// Body files are resolved relative to `base_dir`. Never panics; failures are
/// reported through [`HttpResponse::error`].
pub fn execute(req: &HttpRequest, base_dir: &Path, timeout: Duration) -> HttpResponse {
    let started = Instant::now();
    let url = normalize_url(&req.url);
    if url.len() <= "http://".len() {
        return error_response("Request has no URL".into(), started.elapsed());
    }
    let body_bytes: Option<Vec<u8>> = match (&req.body_file, &req.body) {
        (Some(file), _) => {
            let path = if file.is_absolute() {
                file.clone()
            } else {
                base_dir.join(file)
            };
            match std::fs::read(&path) {
                Ok(b) => Some(b),
                Err(e) => {
                    return error_response(
                        format!("Cannot read body file {}: {e}", path.display()),
                        started.elapsed(),
                    )
                }
            }
        }
        (None, Some(text)) => Some(text.clone().into_bytes()),
        (None, None) => None,
    };
    // Proxy and certificate trust follow the IDE settings (HTTP Proxy, Server Certificates).
    let agent = rustpy_net::agent_builder(&url)
        .timeout(timeout)
        .redirects(if req.no_redirect { 0 } else { 10 })
        .build();
    let mut request = agent.request(&req.method, &url);
    for (k, v) in &req.headers {
        request = request.set(k, v);
    }
    let result = match body_bytes {
        Some(bytes) => request.send_bytes(&bytes),
        None => request.call(),
    };
    let response = match result {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(t)) => {
            return error_response(rustpy_net::describe_transport_error(&t), started.elapsed())
        }
    };
    let status = response.status();
    let status_text = response.status_text().to_string();
    let content_type = response.content_type().to_string();
    let mut headers: Vec<(String, String)> = Vec::new();
    for name in response.headers_names() {
        let values = response.all(&name).join(", ");
        headers.push((name, values));
    }
    let mut bytes = Vec::new();
    let read_err = response
        .into_reader()
        .take(MAX_BODY)
        .read_to_end(&mut bytes)
        .err();
    let elapsed = started.elapsed();
    let size = bytes.len();
    let mut body = String::from_utf8_lossy(&bytes).into_owned();
    if content_type.contains("json") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
            if let Ok(pretty) = serde_json::to_string_pretty(&v) {
                body = pretty;
            }
        }
    }
    HttpResponse {
        status,
        status_text,
        headers,
        body,
        content_type,
        elapsed,
        size,
        error: read_err.map(|e| format!("Error reading body: {e}")),
    }
}

/// Runs [`execute`] on a background thread; the receiver yields exactly one response.
pub fn execute_async(
    req: HttpRequest,
    base_dir: PathBuf,
    timeout: Duration,
) -> Receiver<HttpResponse> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        let resp = execute(&req, &base_dir, timeout);
        let _ = tx.send(resp);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_body_file_is_an_error() {
        let req = HttpRequest {
            method: "POST".into(),
            url: "http://127.0.0.1:9/x".into(),
            body_file: Some(PathBuf::from("nope.json")),
            ..Default::default()
        };
        let resp = execute(&req, Path::new("/tmp"), Duration::from_secs(1));
        assert!(resp.error.as_deref().unwrap_or("").contains("nope.json"));
        assert_eq!(resp.status, 0);
    }

    #[test]
    fn connection_refused_is_reported_not_panicked() {
        let req = HttpRequest {
            method: "GET".into(),
            url: "127.0.0.1:9".into(),
            ..Default::default()
        };
        let resp = execute(&req, Path::new("/tmp"), Duration::from_secs(2));
        assert!(resp.error.is_some());
        assert!(resp.status_line().starts_with("Error:"));
    }

    /// Serializes the tests that change or depend on the process-wide network settings.
    static NET: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn requests_use_the_configured_proxy() {
        use std::io::Write as _;
        let _g = NET.lock().unwrap_or_else(|e| e.into_inner());
        // A fake HTTP proxy: answers the (absolute-form) request itself and records it.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && c.read(&mut b).unwrap_or(0) == 1 {
                head.push(b[0]);
            }
            let _ = tx.send(
                String::from_utf8_lossy(&head)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string(),
            );
            let _ = c.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nproxy",
            );
        });
        rustpy_net::configure(rustpy_net::NetConfig {
            proxy: rustpy_net::ProxySettings {
                mode: rustpy_net::ProxyMode::Manual,
                host: "127.0.0.1".into(),
                port,
                ..Default::default()
            },
            ..Default::default()
        });
        // Only the proxy can answer for `*.test`.
        let req = HttpRequest {
            method: "GET".into(),
            url: "http://api.proxied.test/items".into(),
            ..Default::default()
        };
        let resp = execute(&req, Path::new("/tmp"), Duration::from_secs(10));
        rustpy_net::configure(rustpy_net::NetConfig::default());
        assert_eq!(resp.body, "proxy", "{:?}", resp.error);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "GET http://api.proxied.test/items HTTP/1.1"
        );
    }

    #[test]
    fn network_example_com() {
        let _g = NET.lock().unwrap_or_else(|e| e.into_inner());
        let req = HttpRequest {
            method: "GET".into(),
            url: "https://example.com".into(),
            ..Default::default()
        };
        let rx = execute_async(req, PathBuf::from("/tmp"), Duration::from_secs(10));
        let resp = rx
            .recv_timeout(Duration::from_secs(15))
            .expect("response within timeout");
        if let Some(e) = &resp.error {
            eprintln!("network test skipped: {e}");
            return;
        }
        assert_eq!(resp.status, 200, "{}", resp.status_line());
        assert!(resp.size > 0);
        assert!(resp.header("content-type").is_some());
        assert!(resp.is_success());
    }
}
