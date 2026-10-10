//! HTTP proxies that `ureq` cannot drive on its own.
//!
//! ureq 2 sends `Proxy-Authorization` only with `CONNECT` (HTTPS) and never with
//! the absolute-form requests it sends a proxy for `http://` URLs, so an
//! authenticating proxy answers those with 407. Adding the header as a request
//! header would also send it to origin servers: ureq keeps custom headers on a
//! redirect to `https://`, and logs them at debug level. It also cannot use a
//! proxy at an IPv6 address.
//!
//! [`HttpProxyResolver`] works like the SOCKS bridge ([`crate::socks`]): it
//! "resolves" every host to a one-shot listener on 127.0.0.1 and forwards the
//! connection ureq makes to it to the proxy. A connection that starts with a
//! TLS handshake (an `https://` URL, also after a redirect) is tunnelled with
//! `CONNECT`; otherwise the request line is rewritten to absolute form. Either
//! way the credentials are added to what is sent to the proxy, never to the
//! origin, and `Connection: close` keeps it to one request per connection.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use base64::Engine as _;

use crate::proxy::ProxyServer;
use crate::socks::{accept_one, connect_proxy, relay, split_netloc, HANDSHAKE_TIMEOUT};

/// Largest request or CONNECT response head handled.
const MAX_HEAD: usize = 64 * 1024;
/// First byte of a TLS handshake record (ClientHello).
const TLS_HANDSHAKE: u8 = 0x16;

/// `user:password` for Basic authentication (None without a user).
fn basic_credentials(proxy: &ProxyServer) -> Option<String> {
    let user = proxy.user.as_deref().filter(|u| !u.is_empty())?;
    Some(base64::engine::general_purpose::STANDARD.encode(format!("{user}:{}", proxy.password.as_deref().unwrap_or(""))))
}

/// `host:port` for request lines (IPv6 in brackets; port 80 implied for `http://`).
fn authority(host: &str, port: u16, default_port: Option<u16>) -> String {
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    if default_port == Some(port) {
        host
    } else {
        format!("{host}:{port}")
    }
}

/// Reads up to the end of a head (`\r\n\r\n`); returns the head and any bytes after it.
fn read_head(stream: &mut impl Read) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(end + 4);
            return Ok((buf, rest));
        }
        if buf.len() > MAX_HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP head too large"));
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "connection closed before the end of the HTTP head"));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// Rewrites a request head ureq wrote for `host:port` into the form a proxy
/// expects: absolute-form target, the proxy's credentials, `Connection: close`
/// (hop-by-hop headers of the original are dropped). None when it is not an
/// HTTP request head.
pub(crate) fn rewrite_request_head(head: &[u8], host: &str, port: u16, proxy: &ProxyServer) -> Option<Vec<u8>> {
    let text = head.strip_suffix(b"\r\n\r\n")?;
    let mut lines = text.split(|b| *b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    let request_line = std::str::from_utf8(lines.next()?).ok()?;
    let mut parts = request_line.splitn(3, ' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if method.is_empty() || !version.starts_with("HTTP/") {
        return None;
    }
    let target = if target.starts_with('/') { format!("http://{}{target}", authority(host, port, Some(80))) } else { target.to_string() };
    let mut out = format!("{method} {target} {version}\r\n").into_bytes();
    for line in lines {
        let name = line.split(|b| *b == b':').next().unwrap_or_default();
        let name = String::from_utf8_lossy(name).trim().to_ascii_lowercase();
        if matches!(name.as_str(), "connection" | "proxy-connection" | "proxy-authorization" | "keep-alive") {
            continue;
        }
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    if let Some(credentials) = basic_credentials(proxy) {
        out.extend_from_slice(format!("Proxy-Authorization: Basic {credentials}\r\n").as_bytes());
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    Some(out)
}

/// Opens a `CONNECT` tunnel to `host:port` through the proxy on `stream`.
fn connect_tunnel(stream: &mut TcpStream, proxy: &ProxyServer, host: &str, port: u16) -> io::Result<()> {
    let target = authority(host, port, None);
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(credentials) = basic_credentials(proxy) {
        request.push_str(&format!("Proxy-Authorization: Basic {credentials}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes())?;
    let (head, rest) = read_head(stream)?;
    let status_line = String::from_utf8_lossy(head.split(|b| *b == b'\r').next().unwrap_or_default()).into_owned();
    let code: u16 = status_line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    if !(200..300).contains(&code) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("the proxy {} refused the tunnel to {target}: {status_line}", proxy.address())));
    }
    if !rest.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the proxy sent data before the TLS handshake"));
    }
    Ok(())
}

/// Forwards the connection ureq made to the bridge through the proxy.
fn forward(mut client: TcpStream, mut upstream: TcpStream, proxy: &ProxyServer, host: &str, port: u16, timeout: Duration) -> io::Result<()> {
    client.set_read_timeout(Some(timeout))?;
    upstream.set_read_timeout(Some(timeout))?;
    upstream.set_write_timeout(Some(timeout))?;
    let mut first = [0u8; 1];
    if client.peek(&mut first)? == 0 {
        return Ok(());
    }
    if first[0] == TLS_HANDSHAKE {
        connect_tunnel(&mut upstream, proxy, host, port)?;
    } else {
        let (head, rest) = read_head(&mut client)?;
        let head = rewrite_request_head(&head, host, port, proxy).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not an HTTP request"))?;
        upstream.write_all(&head)?;
        upstream.write_all(&rest)?;
    }
    client.set_read_timeout(None)?;
    upstream.set_read_timeout(None)?;
    upstream.set_write_timeout(None)?;
    let _ = upstream.set_nodelay(true);
    relay(client, upstream);
    Ok(())
}

/// ureq resolver that sends every connection through an HTTP proxy itself
/// (see the module documentation).
pub struct HttpProxyResolver {
    proxy: ProxyServer,
    timeout: Duration,
}

impl HttpProxyResolver {
    pub fn new(proxy: ProxyServer) -> Self {
        HttpProxyResolver { proxy, timeout: HANDSHAKE_TIMEOUT }
    }
}

impl ureq::Resolver for HttpProxyResolver {
    fn resolve(&self, netloc: &str) -> io::Result<Vec<SocketAddr>> {
        let (host, port) = split_netloc(netloc)?;
        let upstream = connect_proxy(&self.proxy, self.timeout)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let proxy = self.proxy.clone();
        let timeout = self.timeout;
        std::thread::Builder::new().name("rustpy-http-proxy".into()).spawn(move || {
            let Some(client) = accept_one(listener) else { return };
            if let Err(e) = forward(client, upstream, &proxy, &host, port, timeout) {
                log::warn!("HTTP proxy {}: {e}", proxy.address());
            }
        })?;
        Ok(vec![addr])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy(user: Option<&str>, password: Option<&str>) -> ProxyServer {
        ProxyServer { host: "proxy.corp".into(), port: 3128, user: user.map(str::to_string), password: password.map(str::to_string) }
    }

    #[test]
    fn request_heads_are_rewritten_for_the_proxy() {
        let head = b"POST /api/items?x=1 HTTP/1.1\r\nHost: far.test:8080\r\nConnection: keep-alive\r\nProxy-Authorization: Basic stale\r\nContent-Length: 2\r\n\r\n";
        let out = rewrite_request_head(head, "far.test", 8080, &proxy(Some("me"), Some("p:w"))).unwrap();
        let out = String::from_utf8(out).unwrap();
        let auth = base64::engine::general_purpose::STANDARD.encode("me:p:w");
        assert_eq!(out, format!("POST http://far.test:8080/api/items?x=1 HTTP/1.1\r\nHost: far.test:8080\r\nContent-Length: 2\r\nProxy-Authorization: Basic {auth}\r\nConnection: close\r\n\r\n"));
        // Port 80 is implied, IPv6 hosts are bracketed, no user means no credentials.
        let out = rewrite_request_head(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n", "fd00::1", 80, &proxy(None, None)).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "GET http://[fd00::1]/ HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        // An absolute-form target is kept.
        let out = rewrite_request_head(b"GET http://a.test/ HTTP/1.1\r\n\r\n", "a.test", 80, &proxy(None, None)).unwrap();
        assert!(String::from_utf8(out).unwrap().starts_with("GET http://a.test/ HTTP/1.1\r\n"));
        // Not HTTP.
        assert!(rewrite_request_head(b"\x16\x03\x01garbage\r\n\r\n", "a", 1, &proxy(None, None)).is_none());
        assert!(rewrite_request_head(b"GET / HTTP/1.1\r\n", "a", 1, &proxy(None, None)).is_none(), "incomplete head");
    }

    #[test]
    fn heads_are_read_up_to_the_blank_line() {
        let mut data: &[u8] = b"HTTP/1.1 200 OK\r\nX: y\r\n\r\nbody";
        let (head, rest) = read_head(&mut data).unwrap();
        assert_eq!(head, b"HTTP/1.1 200 OK\r\nX: y\r\n\r\n");
        assert_eq!(rest, b"body");
        let mut short: &[u8] = b"HTTP/1.1 200";
        assert_eq!(read_head(&mut short).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(basic_credentials(&proxy(Some(""), Some("x"))), None);
        assert_eq!(authority("::1", 443, None), "[::1]:443");
    }
}
