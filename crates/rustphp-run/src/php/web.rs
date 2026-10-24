//! URLs of PHP Web Page / Built-in Web Server configurations, the legacy PHP
//! HTTP Request (as an HTTP Client request), and built-in server readiness.
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
use rustphp_project::php_run::{join_url, server_url, DEFAULT_IDE_KEY};

fn ide_key(spec: &ConfigurationSpec) -> &str {
    let key = spec.php.ide_key.trim();
    if key.is_empty() {
        DEFAULT_IDE_KEY
    } else {
        key
    }
}

fn with_query(url: &str, query: &str) -> String {
    let query = query.trim().trim_start_matches(['?', '&']);
    if query.is_empty() {
        return url.to_string();
    }
    let (base, fragment) = match url.split_once('#') {
        Some((base, fragment)) => (base, Some(fragment)),
        None => (url, None),
    };
    let separator = if base.contains('?') { '&' } else { '?' };
    let mut result = format!("{base}{separator}{query}");
    if let Some(fragment) = fragment {
        result.push('#');
        result.push_str(fragment);
    }
    result
}

/// The URL a configuration opens: a Web Page's server URL + start path, or a
/// built-in server's `http://host:port/`. In debug mode the Xdebug trigger
/// `XDEBUG_SESSION_START=<ide key>` is added (the listener itself is P3).
pub fn web_page_url(spec: &ConfigurationSpec, debug: bool) -> Result<String, String> {
    let url = match spec.kind {
        ConfigurationType::PhpBuiltInServer => server_url(&spec.host, spec.port),
        ConfigurationType::PhpWebPage | ConfigurationType::PhpHttpRequest => {
            join_url(&spec.php.base_url(), &spec.target)
        }
        _ => return Err("Not a PHP web configuration".into()),
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("Not an HTTP URL: {url}"));
    }
    Ok(if debug {
        with_query(&url, &format!("XDEBUG_SESSION_START={}", ide_key(spec)))
    } else {
        url
    })
}

/// The legacy PHP HTTP Request as HTTP Client (`.http`) text: method, URL
/// with the query, an `XDEBUG_SESSION` cookie in debug mode, and the body.
pub fn http_request_text(spec: &ConfigurationSpec, debug: bool) -> Result<String, String> {
    let url = with_query(&web_page_url(spec, false)?, &spec.php.query);
    let method = spec.php.method.trim().to_ascii_uppercase();
    let method = if method.is_empty() {
        "GET".into()
    } else {
        method
    };
    let mut text = format!("### {}\n{method} {url}\n", spec.kind.label());
    if debug {
        text.push_str(&format!("Cookie: XDEBUG_SESSION={}\n", ide_key(spec)));
    }
    let body = spec.php.body.trim_end();
    if !body.is_empty() {
        let json = body.starts_with('{') || body.starts_with('[');
        text.push_str(if json {
            "Content-Type: application/json\n"
        } else {
            "Content-Type: application/x-www-form-urlencoded\n"
        });
        text.push('\n');
        text.push_str(body);
        text.push('\n');
    }
    Ok(text)
}

/// Is something accepting connections on `host:port` (one attempt per address)?
pub fn is_listening(host: &str, port: u16, attempt: Duration) -> bool {
    let host = match host.trim() {
        "" | "0.0.0.0" => "127.0.0.1",
        "::" | "[::]" => "::1",
        other => other.trim_start_matches('[').trim_end_matches(']'),
    };
    (host, port)
        .to_socket_addrs()
        .map(|addresses| {
            addresses
                .into_iter()
                .any(|address| TcpStream::connect_timeout(&address, attempt).is_ok())
        })
        .unwrap_or(false)
}

/// Waits (blocking) until `host:port` accepts connections or `timeout` passes.
pub fn wait_until_listening(host: &str, port: u16, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if is_listening(host, port, Duration::from_millis(100)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// "Open in browser on start" of a built-in server: polled each frame
/// (non-blocking) until the server listens, its session ends, or it times out.
#[derive(Clone, Debug)]
pub struct BuiltinServer {
    pub session: u64,
    pub host: String,
    pub port: u16,
    pub url: String,
    /// Browser profile id (blank: the default browser).
    pub browser: String,
    pub deadline: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerPoll {
    Waiting,
    Ready,
    TimedOut,
}

impl BuiltinServer {
    pub fn from_spec(session: u64, spec: &ConfigurationSpec, debug: bool) -> Option<Self> {
        (spec.kind == ConfigurationType::PhpBuiltInServer).then(|| Self {
            session,
            host: spec.host.clone(),
            port: spec.port,
            url: web_page_url(spec, debug).unwrap_or_else(|_| server_url(&spec.host, spec.port)),
            browser: spec.php.browser.clone(),
            deadline: Instant::now() + Duration::from_secs(15),
        })
    }

    pub fn poll(&self) -> ServerPoll {
        if is_listening(&self.host, self.port, Duration::from_millis(15)) {
            ServerPoll::Ready
        } else if Instant::now() >= self.deadline {
            ServerPoll::TimedOut
        } else {
            ServerPoll::Waiting
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_page_urls_and_the_debug_trigger() {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
        spec.php.server_url = "http://localhost:8080/".into();
        spec.target = "/shop/index.php?page=2#top".into();
        assert_eq!(
            web_page_url(&spec, false).unwrap(),
            "http://localhost:8080/shop/index.php?page=2#top"
        );
        assert_eq!(
            web_page_url(&spec, true).unwrap(),
            "http://localhost:8080/shop/index.php?page=2&XDEBUG_SESSION_START=RUSTPHP#top"
        );
        let mut server = ConfigurationSpec::new(ConfigurationType::PhpBuiltInServer);
        server.port = 8123;
        assert_eq!(
            web_page_url(&server, false).unwrap(),
            "http://localhost:8123/"
        );
        assert!(
            web_page_url(&ConfigurationSpec::new(ConfigurationType::PhpScript), false).is_err()
        );
    }

    #[test]
    fn legacy_http_request_becomes_http_client_text() {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpHttpRequest);
        spec.target = "api/items".into();
        spec.php.method = "post".into();
        spec.php.query = "?debug=1".into();
        spec.php.body = "{\"a\": 1}".into();
        spec.php.ide_key = "rustphp".into();
        let text = http_request_text(&spec, true).unwrap();
        assert_eq!(
            text,
            "### PHP HTTP Request (legacy)\nPOST http://localhost:8000/api/items?debug=1\nCookie: XDEBUG_SESSION=rustphp\nContent-Type: application/json\n\n{\"a\": 1}\n"
        );
        let requests = rustphp_http_like_parse(&text);
        assert_eq!(
            requests,
            (
                "POST".to_string(),
                "http://localhost:8000/api/items?debug=1".to_string()
            )
        );
    }

    /// Minimal check that the request line is where the HTTP Client expects it.
    fn rustphp_http_like_parse(text: &str) -> (String, String) {
        let line = text.lines().find(|line| !line.starts_with('#')).unwrap();
        let (method, url) = line.split_once(' ').unwrap();
        (method.into(), url.into())
    }

    #[test]
    fn readiness_of_a_listening_socket() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(wait_until_listening(
            "127.0.0.1",
            port,
            Duration::from_secs(2)
        ));
        drop(listener);
        assert!(!is_listening("127.0.0.1", port, Duration::from_millis(50)));
    }
}
