//! PAC loading, evaluation through the registered engine (`rustphp-pac`, see [`set_engine`])
//! and ordered proxy transport failover.
//! Standard helper semantics: Mozilla's Proxy Auto-Configuration PAC reference.
use crate::{NetConfig, ProxyChoice, ProxyMode, ProxyServer, SocksVersion};
use std::collections::HashMap;
use std::io::{self, Read};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_SCRIPT: usize = 256 * 1024;
const MAX_RESULT: usize = 8192;
const MAX_ROUTES: usize = 16;
#[derive(Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    location: String,
    system: bool,
    automatic: bool,
    directory: Option<std::path::PathBuf>,
}
struct Cached {
    source: Arc<String>,
    fetched: Instant,
    generation: u64,
}
fn cache() -> &'static Mutex<HashMap<CacheKey, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Cached>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}
pub fn clear_cache() {
    cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}
fn source(cfg: &NetConfig) -> Result<Arc<String>, String> {
    let location = cfg.proxy.pac_url.trim();
    let normalized_scheme = location.to_ascii_lowercase();
    if location.is_empty() {
        return Err("Enter a PAC URL or local file".into());
    }
    let key = CacheKey {
        location: location.into(),
        system: cfg.certificates.use_system_store,
        automatic: cfg.certificates.accept_automatically,
        directory: cfg.certs_dir.clone(),
    };
    let generation = crate::GENERATION.load(Ordering::SeqCst);
    let age = Duration::from_secs(cfg.proxy.pac_refresh_seconds.clamp(30, 86400));
    if let Some(entry) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if entry.generation == generation && entry.fetched.elapsed() < age {
            return Ok(entry.source.clone());
        }
    }
    let mut bytes = Vec::new();
    if normalized_scheme.starts_with("http://") || normalized_scheme.starts_with("https://") {
        let url = url::Url::parse(location).map_err(|_| "Invalid PAC URL")?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("PAC URLs must not contain credentials".into());
        }
        let mut bootstrap = cfg.clone();
        bootstrap.proxy.mode = ProxyMode::NoProxy;
        let response = crate::agent_builder_with(&bootstrap, location)
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .redirects(3)
            .user_agent(crate::USER_AGENT)
            .build()
            .get(location)
            .call()
            .map_err(|e| format!("Cannot load PAC: {e}"))?;
        response
            .into_reader()
            .take((MAX_SCRIPT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
    } else {
        let path = if normalized_scheme.starts_with("file:") {
            url::Url::parse(location)
                .map_err(|_| "Invalid PAC file URL")?
                .to_file_path()
                .map_err(|_| "PAC file URL must identify a local file")?
        } else {
            if location.contains("://") {
                return Err("PAC supports HTTP, HTTPS and local files".into());
            }
            std::path::PathBuf::from(location)
        };
        std::fs::File::open(path)
            .map_err(|e| format!("Cannot open PAC: {e}"))?
            .take((MAX_SCRIPT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
    }
    if bytes.len() > MAX_SCRIPT {
        return Err("PAC script exceeds 256 KiB".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "PAC must be UTF-8 JavaScript")?;
    let text = Arc::new(text.trim_start_matches('\u{feff}').to_owned());
    let mut entries = cache().lock().unwrap_or_else(|e| e.into_inner());
    if entries.len() >= 8 {
        if let Some(oldest) = entries
            .iter()
            .min_by_key(|(_, v)| v.fetched)
            .map(|(k, _)| k.clone())
        {
            entries.remove(&oldest);
        }
    }
    entries.insert(
        key,
        Cached {
            source: text.clone(),
            fetched: Instant::now(),
            generation,
        },
    );
    Ok(text)
}
fn reserve_worker(counter: &AtomicUsize, limit: usize) -> bool {
    let mut current = counter.load(Ordering::SeqCst);
    loop {
        if current >= limit {
            return false;
        }
        match counter.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

/// The PAC engine: evaluates `FindProxyForURL(url, host)` of a script for a target URL.
pub type Engine = fn(script: &str, target: &str) -> Result<String, String>;
static ENGINE: OnceLock<Engine> = OnceLock::new();
/// Registers the JavaScript engine that evaluates PAC scripts (`rustphp-pac`, installed by
/// the `rustphp` binary at start-up). Keeping the engine out of this crate keeps every
/// library and test that only makes HTTP requests from linking a JavaScript interpreter.
pub fn set_engine(engine: Engine) {
    let _ = ENGINE.set(engine);
}
/// Whether a PAC engine is registered.
pub fn has_engine() -> bool {
    ENGINE.get().is_some()
}
/// Evaluates a PAC script with the registered engine (see [`set_engine`]).
pub fn evaluate(script: &str, target: &str) -> Result<String, String> {
    match ENGINE.get() {
        Some(engine) => engine(script, target),
        None => Err(
            "PAC scripts need the JavaScript engine, which this program does not include".into(),
        ),
    }
}

pub fn parse_result(
    result: &str,
    settings: &crate::ProxySettings,
) -> Result<Vec<ProxyChoice>, String> {
    if result.len() > MAX_RESULT {
        return Err("PAC result exceeds 8 KiB".into());
    }
    let mut routes = Vec::new();
    for directive in result.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if routes.len() >= MAX_ROUTES {
            return Err("PAC returned more than 16 routes".into());
        }
        let parts: Vec<_> = directive.split_whitespace().collect();
        if parts.len() == 1 && parts[0].eq_ignore_ascii_case("DIRECT") {
            routes.push(ProxyChoice::Direct);
            continue;
        }
        if parts.len() != 2 {
            return Err("Invalid PAC proxy directive".into());
        }
        let parsed = url::Url::parse(&format!("http://{}", parts[1]))
            .map_err(|_| "Invalid PAC proxy address")?;
        if !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.path() != "/"
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err("PAC proxy address must be host:port without credentials".into());
        }
        let port = parts[1]
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .filter(|p| *p != 0)
            .ok_or("PAC proxy must include a port")?;
        let host = parsed
            .host_str()
            .ok_or("PAC proxy has no host")?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let credentials = settings.credentials();
        let server = ProxyServer {
            host,
            port,
            user: credentials.map(|(u, _)| u.to_owned()),
            password: credentials.map(|(_, p)| p.to_owned()),
        };
        routes.push(match parts[0].to_ascii_uppercase().as_str() {
            "PROXY" | "HTTP" => ProxyChoice::Http(server),
            "SOCKS" => ProxyChoice::Socks(server, SocksVersion::V4a),
            "SOCKS4" => ProxyChoice::Socks(server, SocksVersion::V4),
            "SOCKS5" => ProxyChoice::Socks(server, SocksVersion::V5),
            _ => {
                return Err(
                    "Unsupported PAC proxy protocol (use PROXY, SOCKS, SOCKS4, SOCKS5 or DIRECT)"
                        .into(),
                )
            }
        });
    }
    if routes.is_empty() {
        return Err("PAC returned no routes".into());
    }
    Ok(routes)
}
pub fn choose_with(cfg: &NetConfig, target: &str) -> ProxyChoice {
    if let Some((_, host, port)) = crate::proxy::url_target(target) {
        if crate::proxy::is_loopback(&host)
            || crate::proxy::no_proxy_matches(&cfg.proxy.no_proxy, &host, port)
        {
            return ProxyChoice::Direct;
        }
    }
    match source(cfg)
        .and_then(|script| evaluate(&script, target))
        .and_then(|result| parse_result(&result, &cfg.proxy))
    {
        Ok(routes) => ProxyChoice::Pac(routes),
        Err(error) => ProxyChoice::Unavailable(format!("PAC: {error}")),
    }
}
/// PAC never falls back to direct unless the script explicitly returned DIRECT.
/// Failover happens on transport connection errors, not on HTTP origin statuses.
pub struct PacResolver {
    pub config: Arc<NetConfig>,
}
static BRIDGES: AtomicUsize = AtomicUsize::new(0);
impl ureq::Resolver for PacResolver {
    fn resolve(&self, netloc: &str) -> io::Result<Vec<SocketAddr>> {
        let (host, port) = crate::socks::split_netloc(netloc)?;
        if !reserve_worker(&BRIDGES, 32) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Too many active PAC connections",
            ));
        }
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                BRIDGES.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let permit = Permit;
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let cfg = self.config.clone();
        std::thread::Builder::new()
            .name("rustphp-pac-connection".into())
            .spawn(move || {
                let _permit = permit;
                let Some(client) = crate::socks::accept_one(listener) else {
                    return;
                };
                if let Err(error) = serve(client, &cfg, &host, port) {
                    log::warn!("PAC connection: {error}");
                }
            })?;
        Ok(vec![address])
    }
}
fn serve(
    mut client: std::net::TcpStream,
    cfg: &NetConfig,
    host: &str,
    port: u16,
) -> io::Result<()> {
    use std::io::Write;
    const TIMEOUT: Duration = Duration::from_secs(15);
    client.set_read_timeout(Some(TIMEOUT))?;
    let mut first = [0u8; 1];
    if client.peek(&mut first)? == 0 {
        return Ok(());
    }
    let tls = first[0] == 0x16;
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let (head, rest, target) = if tls {
        (Vec::new(), Vec::new(), format!("https://{authority}/"))
    } else {
        let (head, rest) = crate::http_bridge::read_head(&mut client)?;
        let line = std::str::from_utf8(head.split(|b| *b == b'\n').next().unwrap_or_default())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid HTTP request"))?;
        let path = line
            .split_whitespace()
            .nth(1)
            .filter(|p| p.starts_with('/'))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "PAC accepts only origin-form requests",
                )
            })?;
        let target = format!("http://{authority}{path}");
        (head, rest, target)
    };
    // Evaluate for the actual HTTP request, not just the URL used when the agent
    // was constructed. HTTPS has host-only PAC semantics. Redirects and shared
    // agents therefore reevaluate the destination instead of inheriting a route.
    let routes = match choose_with(cfg, &target) {
        ProxyChoice::Pac(routes) => routes,
        ProxyChoice::Direct => vec![ProxyChoice::Direct],
        ProxyChoice::Unavailable(error) => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, error))
        }
        other => vec![other],
    };
    let deadline = Instant::now() + TIMEOUT;
    let mut last = io::Error::new(io::ErrorKind::NotConnected, "No PAC route connected");
    for route in routes {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(5));
        if timeout.is_zero() {
            break;
        }
        let result = match &route {
            ProxyChoice::Direct => crate::socks::connect_proxy(
                &ProxyServer {
                    host: host.into(),
                    port,
                    user: None,
                    password: None,
                },
                timeout,
            ),
            ProxyChoice::Http(proxy) => {
                crate::socks::connect_proxy(proxy, timeout).and_then(|mut stream| {
                    stream.set_read_timeout(Some(timeout))?;
                    stream.set_write_timeout(Some(timeout))?;
                    if tls {
                        crate::http_bridge::connect_tunnel(&mut stream, proxy, host, port)?;
                    }
                    Ok(stream)
                })
            }
            ProxyChoice::Socks(proxy, version) => {
                crate::socks::connect(proxy, *version, host, port, timeout)
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid nested PAC route",
            )),
        };
        let mut upstream = match result {
            Ok(upstream) => upstream,
            Err(error) => {
                // Authentication refusals do not silently bypass the policy with a
                // later DIRECT result; an unavailable proxy can use explicit fallback.
                if error.kind() == io::ErrorKind::PermissionDenied {
                    return Err(error);
                }
                last = error;
                continue;
            }
        };
        upstream.set_read_timeout(None)?;
        upstream.set_write_timeout(None)?;
        client.set_read_timeout(None)?;
        if tls {
            crate::socks::relay(client, upstream);
            return Ok(());
        }
        let request = match &route {
            ProxyChoice::Http(proxy) => crate::http_bridge::rewrite_request_head(
                &head, host, port, proxy,
            )
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid proxied request"))?,
            _ => origin_head(&head)?,
        };
        upstream.write_all(&request)?;
        upstream.write_all(&rest)?;
        return crate::http_bridge::relay_one_request(client, upstream);
    }
    Err(last)
}
fn origin_head(head: &[u8]) -> io::Result<Vec<u8>> {
    let text = std::str::from_utf8(head)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid request head"))?;
    let mut lines = text.split("\r\n");
    let first = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing request line"))?;
    let mut out = format!("{first}\r\n");
    for line in lines.filter(|line| !line.is_empty()) {
        let name = line.split(':').next().unwrap_or_default().trim();
        if [
            "connection",
            "proxy-connection",
            "proxy-authorization",
            "keep-alive",
        ]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
        {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    Ok(out.into_bytes())
}
pub struct UnavailableResolver(pub String);
impl ureq::Resolver for UnavailableResolver {
    fn resolve(&self, _netloc: &str) -> io::Result<Vec<SocketAddr>> {
        Err(io::Error::new(io::ErrorKind::InvalidInput, self.0.clone()))
    }
}

#[cfg(test)]
mod fixtures {
    use super::*;
    #[test]
    fn credentials_are_only_proxy_transport_data_and_origin_headers_are_scrubbed() {
        let settings = crate::ProxySettings {
            authenticate: true,
            login: "user".into(),
            password: "private-password".into(),
            ..Default::default()
        };
        let routes = parse_result("PROXY gateway.test:8080; DIRECT", &settings).unwrap();
        assert!(!format!("{routes:?}").contains("private-password"));
        assert!(!format!("{settings:?}").contains("private-password"));
        assert!(
            matches!(&routes[0],ProxyChoice::Http(proxy) if proxy.password.as_deref()==Some("private-password"))
        );
        let head=origin_head(b"GET /path HTTP/1.1\r\nHost: origin.test\r\nProxy-Authorization: Basic private\r\nConnection: keep-alive\r\n\r\n").unwrap();
        let head = String::from_utf8(head).unwrap();
        assert!(!head.contains("private"));
        assert!(!head.contains("keep-alive"));
        assert!(head.ends_with("Connection: close\r\n\r\n"));
    }
}

#[cfg(test)]
mod automatic_proxy_fixtures {
    use super::*;
    #[test]
    fn invalid_environment_proxy_cannot_bypass_policy_or_downgrade_tls_credentials() {
        let settings = crate::ProxySettings::default();
        let env = |name: &str| {
            (name == "HTTPS_PROXY").then(|| "https://user:private-password@gateway.test:443".into())
        };
        let route = crate::proxy::choose(&settings, "https://origin.test/", &env);
        assert!(matches!(&route, ProxyChoice::Unavailable(_)));
        assert!(!format!("{route:?}").contains("private-password"));
        assert!(
            crate::proxy::parse_proxy_url("https://user:private-password@gateway.test:443")
                .is_err()
        );
    }
}

#[cfg(test)]
mod transport_fixtures {
    use super::*;
    use std::io::Write;
    /// A stand-in PAC engine for this crate's transport tests (the JavaScript engine lives in
    /// rustphp-pac, which has its own evaluation tests): each script line is
    /// `<host> <url-glob> <result>`; the first matching line wins.
    fn rule_engine(script: &str, target: &str) -> Result<String, String> {
        fn glob(pattern: &str, text: &str) -> bool {
            match pattern.split_once('*') {
                None => pattern == text,
                Some((head, rest)) => {
                    text.starts_with(head)
                        && (0..=text.len() - head.len())
                            .any(|i| glob(rest, &text[head.len() + i..]))
                }
            }
        }
        let url = url::Url::parse(target).map_err(|e| e.to_string())?;
        let host = url.host_str().unwrap_or_default();
        script
            .lines()
            .filter_map(|line| {
                let mut parts = line.trim().splitn(3, ' ');
                Some((parts.next()?, parts.next()?, parts.next()?))
            })
            .find(|(h, pattern, _)| *h == host && glob(pattern, url.as_str()))
            .map(|(_, _, result)| result.to_string())
            .ok_or_else(|| "Wrong PAC destination".into())
    }
    fn proxy(response: String) -> (u16, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let worker = std::thread::spawn(move || {
            let started = Instant::now();
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && started.elapsed() < Duration::from_secs(5) =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("PAC fixture proxy: {error}"),
                }
            };
            // Windows sockets inherit the listener's non-blocking mode.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let (head, _) = crate::http_bridge::read_head(&mut stream).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8(head).unwrap()
        });
        (port, worker)
    }
    #[test]
    fn reused_agent_redirect_reevaluates_pac_host_and_http_path_with_proxy_only_credentials() {
        let _guard = crate::test_lock();
        let (second, second_request) =
            proxy("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into());
        let (first,first_request)=proxy("HTTP/1.1 302 Found\r\nLocation: http://second.test/private/report\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("proxy.pac");
        set_engine(rule_engine);
        std::fs::write(
            &file,
            format!("first.test * PROXY 127.0.0.1:{first}\nsecond.test http://*/private/* PROXY 127.0.0.1:{second}\n"),
        )
        .unwrap();
        let cfg = NetConfig {
            proxy: crate::ProxySettings {
                mode: ProxyMode::Pac,
                pac_url: file.display().to_string(),
                authenticate: true,
                login: "fixture-user".into(),
                password: "fixture-password".into(),
                ..Default::default()
            },
            certificates: crate::CertificateSettings {
                use_system_store: false,
                ..Default::default()
            },
            certs_dir: None,
        };
        let response = crate::agent_builder_with(&cfg, "http://first.test/begin")
            .timeout(Duration::from_secs(10))
            .build()
            .get("http://first.test/begin")
            .call()
            .unwrap();
        assert_eq!(response.into_string().unwrap(), "ok");
        let first = first_request.join().unwrap();
        let second = second_request.join().unwrap();
        assert!(first.starts_with("GET http://first.test/begin HTTP/1.1"));
        assert!(second.starts_with("GET http://second.test/private/report HTTP/1.1"));
        for head in [first, second] {
            assert!(head.contains("Proxy-Authorization: Basic "));
            assert!(!head.contains("fixture-password"));
            assert!(head.contains("Connection: close"));
        }
        clear_cache();
    }
    #[test]
    fn without_a_registered_engine_pac_evaluation_fails_instead_of_going_direct() {
        let _guard = crate::test_lock();
        if has_engine() {
            return; // another test of this binary registered the stand-in engine
        }
        assert!(evaluate(
            "function FindProxyForURL(){return 'DIRECT'}",
            "http://a.test/"
        )
        .unwrap_err()
        .contains("JavaScript engine"));
    }
}
