//! DBGp proxy registration (team debug proxies, e.g. Xdebug's `dbgpProxy`):
//! the IDE registers its listening port under an IDE key with `proxyinit`
//! and cancels it with `proxystop`; the proxy then forwards engine
//! connections with that key to the IDE.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use super::dbgp::quote_arg;

const MAX_REPLY_BYTES: usize = 64 * 1024;
const PROXY_TIMEOUT: Duration = Duration::from_secs(5);

/// The proxy's answer to `proxyinit` / `proxystop`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxyReply {
    pub success: bool,
    pub idekey: Option<String>,
    pub address: Option<String>,
    pub port: Option<u16>,
    pub error: Option<String>,
}

/// Parses a proxy reply: XML, with or without DBGp `LENGTH\0…\0` framing.
pub fn parse_reply(raw: &[u8]) -> Result<ProxyReply, String> {
    let xml = if let Some(separator) = raw.iter().position(|byte| *byte == 0) {
        let prefix = &raw[..separator];
        if prefix.is_empty() || !prefix.iter().all(u8::is_ascii_digit) {
            return Err("invalid DBGp proxy reply length".into());
        }
        let length = std::str::from_utf8(prefix)
            .ok()
            .and_then(|number| number.parse::<usize>().ok())
            .filter(|length| *length <= MAX_REPLY_BYTES)
            .ok_or("invalid DBGp proxy reply length")?;
        if raw.len() != separator + 1 + length + 1 || raw.last() != Some(&0) {
            return Err("incomplete DBGp proxy reply frame".into());
        }
        &raw[separator + 1..separator + 1 + length]
    } else {
        raw
    };
    if xml.len() > MAX_REPLY_BYTES {
        return Err("DBGp proxy reply exceeds the size limit".into());
    }
    let text = std::str::from_utf8(xml).map_err(|_| "invalid DBGp proxy reply encoding")?;
    let document =
        roxmltree::Document::parse(text.trim()).map_err(|e| format!("invalid proxy reply: {e}"))?;
    let root = document.root_element();
    if !matches!(root.tag_name().name(), "proxyinit" | "proxystop") {
        return Err("unexpected DBGp proxy reply element".into());
    }
    let attr = |name: &str| root.attribute(name).map(str::to_string);
    let error = root
        .descendants()
        .find(|n| n.has_tag_name("message"))
        .and_then(|n| n.text())
        .map(str::to_string)
        .or_else(|| {
            root.descendants()
                .find(|n| n.has_tag_name("error"))
                .map(|n| {
                    format!(
                        "error {}",
                        n.attribute("id").or(n.attribute("code")).unwrap_or("?")
                    )
                })
        });
    Ok(ProxyReply {
        success: attr("success").as_deref() == Some("1"),
        idekey: attr("idekey"),
        address: attr("address"),
        port: attr("port").and_then(|p| p.parse().ok()),
        error,
    })
}

fn exchange(proxy: &str, command: &str) -> anyhow::Result<ProxyReply> {
    let addresses = proxy.to_socket_addrs()?;
    let mut last_error = None;
    let mut stream = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, PROXY_TIMEOUT) {
            Ok(connection) => {
                stream = Some(connection);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let mut stream = stream.ok_or_else(|| {
        last_error.map_or_else(
            || anyhow::anyhow!("the DBGp proxy address has no usable endpoints"),
            anyhow::Error::from,
        )
    })?;
    stream.set_read_timeout(Some(PROXY_TIMEOUT))?;
    stream.set_write_timeout(Some(PROXY_TIMEOUT))?;
    let mut bytes = command.as_bytes().to_vec();
    bytes.push(0);
    stream.write_all(&bytes)?;
    let mut reply = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(size) => {
                reply.extend_from_slice(&chunk[..size]);
                anyhow::ensure!(
                    reply.len() <= MAX_REPLY_BYTES + 8,
                    "DBGp proxy reply exceeds the size limit"
                );
                if let Some(separator) = reply.iter().position(|byte| *byte == 0) {
                    // A framed reply is complete at the declared byte length and trailing NUL.
                    if reply[..separator].iter().all(u8::is_ascii_digit) {
                        let length = std::str::from_utf8(&reply[..separator])?.parse::<usize>()?;
                        anyhow::ensure!(
                            length <= MAX_REPLY_BYTES,
                            "DBGp proxy reply exceeds the size limit"
                        );
                        if reply.len() > separator + 1 + length {
                            break;
                        }
                    } else {
                        break;
                    }
                } else if parse_reply(&reply).is_ok() {
                    break;
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::ensure!(
        !reply.is_empty(),
        "the DBGp proxy closed the connection without a reply"
    );
    let reply = parse_reply(&reply).map_err(anyhow::Error::msg)?;
    anyhow::ensure!(
        reply.success,
        "the DBGp proxy refused: {}",
        reply
            .error
            .clone()
            .unwrap_or_else(|| "no reason given".into())
    );
    Ok(reply)
}

/// A proxy address as typed in Settings / the Register IDE dialog:
/// `host:port` (IPv6 literals in brackets). Returns the normalized address.
pub fn parse_address(address: &str) -> Result<String, String> {
    let address = address.trim();
    let (host, port) = address
        .rsplit_once(':')
        .ok_or("Enter the DBGp proxy as host:port (for example proxy.example.test:9001)")?;
    let host = host.trim();
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    if bare.is_empty()
        || bare.len() > 255
        || (host.contains(':') && !(host.starts_with('[') && host.ends_with(']')))
        || !bare
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':'))
    {
        return Err("Enter the DBGp proxy host as a host name or IP address".into());
    }
    let port: u16 = port
        .trim()
        .parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or("Enter a DBGp proxy port between 1 and 65535")?;
    Ok(format!("{host}:{port}"))
}

/// An IDE key for `proxyinit -k`: non-empty, without whitespace or quotes
/// (the proxy matches it against `xdebug.idekey` / `XDEBUG_SESSION`).
pub fn validate_idekey(idekey: &str) -> Result<&str, String> {
    let idekey = idekey.trim();
    if idekey.is_empty()
        || idekey.len() > 128
        || idekey
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\\'))
    {
        return Err("Enter an IDE key without spaces, quotes or control characters".into());
    }
    Ok(idekey)
}

/// An IDE registration the proxy currently holds for this IDE.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyRegistration {
    pub proxy: String,
    pub idekey: String,
    /// The IDE's listening port the proxy forwards engine connections to.
    pub ide_port: u16,
}

impl ProxyRegistration {
    pub fn describe(&self) -> String {
        format!(
            "IDE key '{}' registered with the DBGp proxy {}; engine connections with that key are forwarded to port {}",
            self.idekey, self.proxy, self.ide_port
        )
    }
}

/// "Register IDE": `proxyinit -p PORT -k IDEKEY -m 1` (multiple sessions).
pub fn register(proxy: &str, ide_port: u16, idekey: &str) -> anyhow::Result<ProxyReply> {
    exchange(
        proxy,
        &format!("proxyinit -p {ide_port} -k {} -m 1", quote_arg(idekey)),
    )
}

/// "Cancel IDE registration": `proxystop -k IDEKEY`.
pub fn unregister(proxy: &str, idekey: &str) -> anyhow::Result<ProxyReply> {
    exchange(proxy, &format!("proxystop -k {}", quote_arg(idekey)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A fake proxy answering one command with `reply` and reporting what it got.
    fn fake_proxy(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut byte = [0u8; 1];
            while stream.read(&mut byte).unwrap() == 1 && byte[0] != 0 {
                got.push(byte[0]);
            }
            let framed = format!("{}\0{reply}\0", reply.len());
            stream.write_all(framed.as_bytes()).unwrap();
            String::from_utf8(got).unwrap()
        });
        (address, handle)
    }

    #[test]
    fn registers_and_cancels_with_a_proxy() {
        let (proxy, got) = fake_proxy(
            r#"<?xml version="1.0" encoding="UTF-8"?><proxyinit success="1" idekey="team-ada" address="10.0.0.5" port="9003"/>"#,
        );
        let reply = register(&proxy, 9003, "team-ada").unwrap();
        assert_eq!(got.join().unwrap(), "proxyinit -p 9003 -k team-ada -m 1");
        assert_eq!(reply.idekey.as_deref(), Some("team-ada"));
        assert_eq!(reply.port, Some(9003));
        let (proxy, got) = fake_proxy(r#"<proxystop success="1" idekey="team-ada"/>"#);
        assert!(unregister(&proxy, "team-ada").unwrap().success);
        assert_eq!(got.join().unwrap(), "proxystop -k team-ada");
        let (proxy, _) = fake_proxy(
            r#"<proxyinit success="0"><error id="3"><message>IDE Key already exists</message></error></proxyinit>"#,
        );
        let error = register(&proxy, 9003, "taken").unwrap_err().to_string();
        assert!(error.contains("IDE Key already exists"), "{error}");
    }

    #[test]
    fn reads_a_reply_without_waiting_for_proxy_disconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (release, wait) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut byte = [0];
            while stream.read(&mut byte).unwrap() == 1 && byte[0] != 0 {}
            let xml = r#"<proxyinit success="1" idekey="team"/>"#;
            let frame = format!("{}\0{xml}\0", xml.len());
            for portion in frame.as_bytes().chunks(5) {
                stream.write_all(portion).unwrap();
            }
            wait.recv_timeout(Duration::from_secs(2)).unwrap();
        });
        let result = register(&address, 9003, "team");
        release.send(()).unwrap();
        server.join().unwrap();
        assert_eq!(result.unwrap().idekey.as_deref(), Some("team"));
    }

    #[test]
    fn rejects_corrupted_or_unbounded_frames() {
        for bytes in [
            b"5\0<proxyinit success=\"1\"/>\0".as_slice(),
            b"999999\0<proxyinit success=\"1\"/>\0",
            b"<unexpected success=\"1\"/>",
            b"<proxyinit success=\"1\"/>\0",
        ] {
            assert!(parse_reply(bytes).is_err(), "accepted {bytes:?}");
        }
        let oversized = vec![b' '; MAX_REPLY_BYTES + 1];
        assert!(parse_reply(&oversized).is_err());
    }

    #[test]
    fn validates_proxy_addresses_and_ide_keys() {
        assert_eq!(
            parse_address(" proxy.test:9001 ").unwrap(),
            "proxy.test:9001"
        );
        assert_eq!(parse_address("[::1]:9001").unwrap(), "[::1]:9001");
        for bad in [
            "",
            "proxy.test",
            "proxy.test:0",
            "proxy.test:70000",
            "::1:9001",
            "a b:9001",
            "proxy.test:x",
        ] {
            assert!(parse_address(bad).is_err(), "accepted {bad:?}");
        }
        assert_eq!(validate_idekey(" team-ada ").unwrap(), "team-ada");
        for bad in ["", "team ada", "team\"ada", "team\\ada", "a\nb"] {
            assert!(validate_idekey(bad).is_err(), "accepted {bad:?}");
        }
        let registration = ProxyRegistration {
            proxy: "proxy.test:9001".into(),
            idekey: "team-ada".into(),
            ide_port: 9003,
        };
        assert!(registration.describe().contains("forwarded to port 9003"));
    }

    #[test]
    fn parses_unframed_replies() {
        let reply =
            parse_reply(br#"<proxyinit success="1" idekey="k" address="127.0.0.1" port="9001"/>"#)
                .unwrap();
        assert!(reply.success);
        assert_eq!(reply.address.as_deref(), Some("127.0.0.1"));
        assert!(parse_reply(b"garbage").is_err());
    }
}
