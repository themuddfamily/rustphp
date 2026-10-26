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

fn encode_cookie_or_query_value(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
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

/// A self-contained browser helper. Generating it never reads or writes a web root.
/// Save/open it locally, then drag the links to browser bookmarks. Browser extensions
/// may instead use the same IDE key to set XDEBUG_SESSION / XDEBUG_TRIGGER.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserHelper {
    pub html: String,
    pub bookmarklets: [(&'static str, String); 3],
}

/// Build bookmarklets and an offline HTML page for the configured IDE key.
/// No user-controlled text is interpolated as JavaScript source or raw HTML.
pub fn browser_helper(ide_key: &str) -> Result<BrowserHelper, String> {
    let key = ide_key.trim();
    if key.is_empty() || key.chars().any(char::is_control) {
        return Err("Enter an IDE key without control characters".into());
    }
    // A JSON string is a JavaScript string literal; escape it again for the HTML
    // attribute and text contexts below. encodeURIComponent encodes cookie values.
    let literal = serde_json::to_string(key).map_err(|err| err.to_string())?;
    let set = format!(
        "var k=encodeURIComponent({literal});document.cookie='XDEBUG_SESSION='+k+';Path=/;SameSite=Lax';document.cookie='XDEBUG_TRIGGER='+k+';Path=/;SameSite=Lax';"
    );
    let clear = "document.cookie='XDEBUG_SESSION=;Path=/;Max-Age=0;SameSite=Lax';document.cookie='XDEBUG_TRIGGER=;Path=/;Max-Age=0;SameSite=Lax';";
    let bookmarklets = [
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
            format!("javascript:(function(){{{set}location.reload();}})()"),
        ),
    ];
    let escape = |value: &str| {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;")
    };
    let mut html = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>RustPHP browser debugger helper</title></head>\n<body><h1>PHP browser debugger helper</h1><p>IDE key: <code>{}</code></p>\n<p>Start listening for PHP debug connections in RustPHP. Drag these links to your browser bookmarks bar. Run a bookmark while viewing the site you are debugging, not on this helper page. Cookies are host-only and apply to the current host (Path=/).</p>\n<ul>\n",
        escape(key)
    );
    for (label, script) in &bookmarklets {
        html.push_str(&format!(
            "<li><a href=\"{}\">{}</a></li>\n",
            escape(script),
            escape(label)
        ));
    }
    html.push_str("</ul><p><b>Start debugger</b> sets both Xdebug cookies for later requests. <b>Debug this page</b> sets them and reloads the current page. <b>Stop debugger</b> expires both cookies on this host; it does not stop the IDE listener or cookies on other hosts.</p>\n<p>Browser extensions (for example Xdebug Helper or Xdebug helper for Firefox): set the extension's IDE key to the value above, turn on Debug for the target site, and turn it off afterward. For Xdebug 3 use <code>xdebug.mode=debug</code> and <code>xdebug.start_with_request=trigger</code>; configure the web server to connect to the IDE's listening address and port. Extensions and bookmarklets run in the browser; no PHP files are installed in your web root.</p>\n</body></html>\n");
    Ok(BrowserHelper { html, bookmarklets })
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
        with_query(
            &url,
            &format!(
                "XDEBUG_SESSION_START={}",
                encode_cookie_or_query_value(ide_key(spec))
            ),
        )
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
        text.push_str(&format!(
            "Cookie: XDEBUG_SESSION={}\n",
            encode_cookie_or_query_value(ide_key(spec))
        ));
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
        spec.php.ide_key = "ada\r\n &é?#".into();
        assert_eq!(
            web_page_url(&spec, true).unwrap(),
            "http://localhost:8080/shop/index.php?page=2&XDEBUG_SESSION_START=ada%0D%0A%20%26%C3%A9%3F%23#top"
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
    fn helper_encodes_key_expires_both_cookies_and_does_not_touch_webroot() {
        let webroot = tempfile::tempdir().unwrap();
        let before: Vec<_> = std::fs::read_dir(webroot.path()).unwrap().collect();
        let helper = browser_helper("ada's & <team> + %").unwrap();
        let start = &helper.bookmarklets[0].1;
        let stop = &helper.bookmarklets[1].1;
        let page = &helper.bookmarklets[2].1;
        assert!(start.contains("encodeURIComponent(\"ada's & <team> + %\")"));
        assert!(start.contains("XDEBUG_SESSION="));
        assert!(start.contains("XDEBUG_TRIGGER="));
        assert!(!start.contains("location.reload()"));
        assert!(page.contains("location.reload()"));
        for cookie in ["XDEBUG_SESSION=", "XDEBUG_TRIGGER="] {
            assert!(stop.contains(cookie));
        }
        assert_eq!(stop.matches("Max-Age=0").count(), 2);
        assert!(!stop.contains("location.reload()"));
        assert!(helper.html.contains("ada&#39;s &amp; &lt;team&gt; + %"));
        assert!(helper
            .html
            .contains("&quot;ada&#39;s &amp; &lt;team&gt; + %&quot;"));
        assert!(!helper.html.contains("<team>"));
        assert!(helper.html.contains("Browser extensions"));
        assert_eq!(
            std::fs::read_dir(webroot.path()).unwrap().count(),
            before.len()
        );
        assert!(browser_helper("\n").is_err());
        assert!(browser_helper("key\rvalue").is_err());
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
