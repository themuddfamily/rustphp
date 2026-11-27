//! Zend Debugger web triggers: the `start_debug` query parameters a browser
//! request carries ("Start Debugger" for a web page) and the toolbar cookie
//! that repeats the same parameters on later requests.
//!
//! Parameter names follow the Zend Studio / Eclipse PDT web launch
//! (`start_debug`, `debug_host`, `debug_port`, `debug_stop`,
//! `debug_session_id`, `debug_start_session`, `send_sess_end`,
//! `original_url`). Without the query, the engine (Zend Debugger 9.2.0,
//! verified) starts a session from the same parameters as individual cookies
//! (`start_debug=1; debug_host=…; debug_port=…`, see [`ZendTrigger::cookies`]);
//! a single `ZendDebuggerCookie` holding the query does not start one.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The cookie the Zend browser toolbar sets for a debugged site.
pub const COOKIE_NAME: &str = "ZendDebuggerCookie";

const MAX_QUERY_BYTES: usize = 16 * 1024;
const MAX_HOST_BYTES: usize = 255;

/// The parameters the IDE puts into a web request to start a Zend session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZendTrigger {
    /// The IDE address as the web server reaches it.
    pub host: String,
    /// The IDE's Zend Debugger listener port.
    pub port: u16,
    /// `debug_session_id`: lets the IDE match the session to its launch.
    pub session_id: Option<String>,
    /// `original_url`: the page the request was started from.
    pub original_url: Option<String>,
    /// `debug_stop=1`: break at the first line of the request.
    pub stop_at_first_line: bool,
}

impl ZendTrigger {
    /// A trigger for the IDE listening at `host:port`; the host must be a
    /// plain host name / IP literal and the port nonzero.
    pub fn new(host: &str, port: u16) -> Result<Self, String> {
        let host = validate_host(host)?;
        if port == 0 {
            return Err("Enter a reachable Zend Debugger host and nonzero port".into());
        }
        Ok(Self {
            host: host.to_string(),
            port,
            session_id: None,
            original_url: None,
            stop_at_first_line: true,
        })
    }

    pub fn with_session(mut self, session_id: &str) -> Self {
        let session_id = session_id.trim();
        self.session_id = (!session_id.is_empty()).then(|| session_id.to_string());
        self
    }

    pub fn with_original_url(mut self, url: &str) -> Self {
        let url = url.trim();
        self.original_url = (!url.is_empty()).then(|| url.to_string());
        self
    }

    /// The query parameters, in the order Zend Studio sends them.
    pub fn query(&self) -> String {
        let mut query = format!(
            "start_debug=1&debug_host={}&debug_port={}",
            encode(&self.host),
            self.port
        );
        if self.stop_at_first_line {
            query.push_str("&debug_stop=1");
        }
        if let Some(session) = &self.session_id {
            query.push_str("&debug_session_id=");
            query.push_str(&encode(session));
            query.push_str("&debug_start_session=1&send_sess_end=1");
        }
        if let Some(url) = &self.original_url {
            query.push_str("&original_url=");
            query.push_str(&encode(url));
        }
        query
    }

    /// `page` with the trigger parameters appended (keeping its query and
    /// fragment). Only `http(s)` pages can start a Zend session.
    pub fn url(&self, page: &str) -> Result<String, String> {
        let page = page.trim();
        if !(page.starts_with("http://") || page.starts_with("https://")) {
            return Err(format!("Not an HTTP URL: {page}"));
        }
        let (base, fragment) = match page.split_once('#') {
            Some((base, fragment)) => (base, Some(fragment)),
            None => (page, None),
        };
        let separator = if base.contains('?') {
            if base.ends_with('?') || base.ends_with('&') {
                ""
            } else {
                "&"
            }
        } else {
            "?"
        };
        let mut url = format!("{base}{separator}{}", self.query());
        if let Some(fragment) = fragment {
            url.push('#');
            url.push_str(fragment);
        }
        Ok(url)
    }

    /// The toolbar cookie value: the same parameters, percent-encoded so the
    /// value never contains a cookie delimiter.
    pub fn cookie_value(&self) -> String {
        self.query()
    }

    /// The trigger as individual cookies, the form the engine reads when a
    /// request has no `start_debug` query: one `(name, value)` per parameter,
    /// values percent-encoded (no cookie delimiters).
    pub fn cookies(&self) -> Vec<(String, String)> {
        self.query()
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    /// The [`Self::cookies`] as a `Cookie:` header value.
    pub fn cookie(&self) -> String {
        self.cookies()
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// What a Zend session's request query says about its trigger.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ZendRequest {
    pub start_debug: bool,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub session_id: Option<String>,
    pub original_url: Option<String>,
    pub stop_at_first_line: bool,
}

/// Parses the request query (or toolbar cookie value) an engine reports in
/// its session-started message. Unknown parameters are ignored; an oversized
/// query yields a default (untriggered) request.
pub fn parse_query(query: &str) -> ZendRequest {
    let mut request = ZendRequest::default();
    if query.len() > MAX_QUERY_BYTES {
        return request;
    }
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = decode(value);
        match name {
            "start_debug" => request.start_debug = value == "1",
            "debug_host" => request.host = (!value.is_empty()).then_some(value),
            "debug_port" => request.port = value.parse().ok().filter(|port| *port != 0),
            "debug_session_id" => request.session_id = (!value.is_empty()).then_some(value),
            "original_url" => request.original_url = (!value.is_empty()).then_some(value),
            "debug_stop" => request.stop_at_first_line = value == "1",
            _ => {}
        }
    }
    request
}

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A fresh numeric `debug_session_id` (unique within this IDE process).
pub fn new_session_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    let counter = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed) % 1000;
    format!("{}{counter:03}", millis % 1_000_000_000)
}

/// A host name / IP literal without separators that could alter the query.
pub fn validate_host(host: &str) -> Result<&str, String> {
    let host = host.trim();
    if host.is_empty()
        || host.len() > MAX_HOST_BYTES
        || !host.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
        })
    {
        return Err("Enter a reachable Zend Debugger host and nonzero port".into());
    }
    Ok(host)
}

fn encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = &value[index + 1..index + 3];
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_url_keeps_query_and_fragment_and_orders_parameters() {
        let trigger = ZendTrigger::new("127.0.0.1", 10137).unwrap();
        assert_eq!(
            trigger.url("https://example.test/shop/?page=2#cart").unwrap(),
            "https://example.test/shop/?page=2&start_debug=1&debug_host=127.0.0.1&debug_port=10137&debug_stop=1#cart"
        );
        assert_eq!(
            trigger.url("http://localhost:8080/").unwrap(),
            "http://localhost:8080/?start_debug=1&debug_host=127.0.0.1&debug_port=10137&debug_stop=1"
        );
        let full = trigger
            .clone()
            .with_session("4711")
            .with_original_url("http://localhost:8080/index.php?a=1");
        assert_eq!(
            full.query(),
            "start_debug=1&debug_host=127.0.0.1&debug_port=10137&debug_stop=1&debug_session_id=4711&debug_start_session=1&send_sess_end=1&original_url=http%3A%2F%2Flocalhost%3A8080%2Findex.php%3Fa%3D1"
        );
        assert!(trigger.url("ftp://example.test/").is_err());
        assert!(ZendTrigger::new("ide\r\nInjected:1", 10137).is_err());
        assert!(ZendTrigger::new("ide.internal", 0).is_err());
        assert_eq!(
            ZendTrigger::new("[::1]", 10137).unwrap().query(),
            "start_debug=1&debug_host=%5B%3A%3A1%5D&debug_port=10137&debug_stop=1"
        );
    }

    #[test]
    fn cookie_repeats_the_trigger_without_cookie_delimiters() {
        let trigger = ZendTrigger::new("10.0.0.5", 10137)
            .unwrap()
            .with_session("12")
            .with_original_url("http://app.test/a b;c");
        let cookie = trigger.cookie();
        assert!(cookie.starts_with("start_debug=1; debug_host=10.0.0.5; debug_port=10137"));
        for (name, value) in trigger.cookies() {
            assert!(!name.is_empty());
            assert!(
                !value
                    .chars()
                    .any(|c| matches!(c, ';' | ' ' | '"' | ',' | '\\')),
                "{name}={value}"
            );
        }
        // The engine side reads the same parameters back.
        let request = parse_query(&cookie.replace("; ", "&"));
        assert_eq!(
            request,
            ZendRequest {
                start_debug: true,
                host: Some("10.0.0.5".into()),
                port: Some(10137),
                session_id: Some("12".into()),
                original_url: Some("http://app.test/a b;c".into()),
                stop_at_first_line: true,
            }
        );
    }

    #[test]
    fn parses_engine_queries_leniently() {
        let request = parse_query("foo=bar&start_debug=1&debug_port=abc&debug_session_id=&x");
        assert!(request.start_debug);
        assert_eq!(request.port, None);
        assert_eq!(request.session_id, None);
        assert!(!request.stop_at_first_line);
        assert_eq!(parse_query(""), ZendRequest::default());
        assert_eq!(
            parse_query("debug_host=a%2Gb+c%41").host.as_deref(),
            Some("a%2Gb cA")
        );
        let oversized = format!("start_debug=1&x={}", "a".repeat(MAX_QUERY_BYTES));
        assert_eq!(parse_query(&oversized), ZendRequest::default());
    }

    #[test]
    fn session_ids_are_numeric_and_distinct() {
        let a = new_session_id();
        let b = new_session_id();
        assert!(a.bytes().all(|byte| byte.is_ascii_digit()), "{a}");
        assert_ne!(a, b);
    }
}
