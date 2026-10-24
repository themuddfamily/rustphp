//! DBGp proxy registration (team debug proxies, e.g. Xdebug's `dbgpProxy`):
//! the IDE registers its listening port under an IDE key with `proxyinit`
//! and cancels it with `proxystop`; the proxy then forwards engine
//! connections with that key to the IDE.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use super::dbgp::quote_arg;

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
    let mut text = String::from_utf8_lossy(raw).into_owned();
    if let Some((length, rest)) = text.split_once('\0') {
        if length.trim().chars().all(|c| c.is_ascii_digit()) && !length.trim().is_empty() {
            text = rest.to_string();
        }
    }
    let text = text.trim_end_matches('\0').trim();
    let document =
        roxmltree::Document::parse(text).map_err(|e| format!("invalid proxy reply: {e}"))?;
    let root = document.root_element();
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
    let mut stream = TcpStream::connect(proxy)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut bytes = command.as_bytes().to_vec();
    bytes.push(0);
    stream.write_all(&bytes)?;
    let mut reply = Vec::new();
    let _ = stream.read_to_end(&mut reply);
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
    fn parses_unframed_replies() {
        let reply =
            parse_reply(br#"<proxyinit success="1" idekey="k" address="127.0.0.1" port="9001"/>"#)
                .unwrap();
        assert!(reply.success);
        assert_eq!(reply.address.as_deref(), Some("127.0.0.1"));
        assert!(parse_reply(b"garbage").is_err());
    }
}
