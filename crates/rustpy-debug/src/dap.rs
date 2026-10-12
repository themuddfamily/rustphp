//! Debug Adapter Protocol transport: `Content-Length` framed JSON over TCP.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, Sender};
use serde_json::{json, Value};

/// An incoming protocol message.
#[derive(Clone, Debug)]
pub enum Message {
    Event {
        event: String,
        body: Value,
    },
    Response {
        request_seq: u64,
        command: String,
        success: bool,
        message: Option<String>,
        body: Value,
    },
    Request {
        seq: u64,
        command: String,
        arguments: Value,
    },
    /// The adapter could not be reached; nothing else arrives.
    ConnectFailed(String),
}

/// A connection to a debug adapter. It is made in the background: requests
/// sent before it is up wait in a queue and go out once it is.
pub struct DapClient {
    seq: u64,
    /// Encoded messages for the writer thread.
    outgoing: Sender<Vec<u8>>,
    pub incoming: Receiver<Message>,
    connected: Arc<AtomicBool>,
    /// Set when the client is dropped: stops connection attempts.
    closed: Arc<AtomicBool>,
}

impl DapClient {
    /// Starts connecting to a DAP server, retrying until `timeout` elapses, and
    /// returns at once: the caller (the UI thread) never waits for the adapter
    /// to come up. A failure arrives as [`Message::ConnectFailed`].
    pub fn connect(addr: &str, timeout: Duration) -> anyhow::Result<DapClient> {
        let (in_tx, incoming) = unbounded();
        let (outgoing, out_rx) = unbounded::<Vec<u8>>();
        let connected = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicBool::new(false));
        let (addr, up, stop) = (addr.to_string(), connected.clone(), closed.clone());
        std::thread::Builder::new()
            .name("dap-connect".into())
            .spawn(move || {
                let stream = match connect_until(&addr, timeout, &stop) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = in_tx.send(Message::ConnectFailed(e));
                        return;
                    }
                };
                let mut writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(e) => {
                        let _ = in_tx.send(Message::ConnectFailed(format!(
                            "cannot use the debug adapter connection: {e}"
                        )));
                        return;
                    }
                };
                up.store(true, Ordering::SeqCst);
                std::thread::spawn(move || {
                    for frame in out_rx {
                        if writer
                            .write_all(&frame)
                            .and_then(|_| writer.flush())
                            .is_err()
                        {
                            return;
                        }
                    }
                });
                read_messages(stream, &in_tx);
            })?;
        Ok(DapClient {
            seq: 0,
            outgoing,
            incoming,
            connected,
            closed,
        })
    }

    /// Whether the connection to the adapter is up.
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Sends a request and returns its sequence number.
    pub fn request(&mut self, command: &str, arguments: Value) -> anyhow::Result<u64> {
        self.seq += 1;
        let seq = self.seq;
        let msg =
            json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments });
        self.send(&msg)?;
        Ok(seq)
    }

    /// Replies to a reverse request (e.g. `runInTerminal`).
    pub fn respond(
        &mut self,
        request_seq: u64,
        command: &str,
        success: bool,
        body: Value,
    ) -> anyhow::Result<()> {
        self.seq += 1;
        let msg = json!({ "seq": self.seq, "type": "response", "request_seq": request_seq, "command": command, "success": success, "body": body });
        self.send(&msg)
    }

    fn send(&mut self, msg: &Value) -> anyhow::Result<()> {
        let body = serde_json::to_vec(msg)?;
        let mut frame = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        frame.extend_from_slice(&body);
        self.outgoing
            .send(frame)
            .map_err(|_| anyhow::anyhow!("the connection to the debug adapter is closed"))
    }
}

impl Drop for DapClient {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

/// Connects to `addr`, retrying while the adapter starts, until `timeout`
/// elapses or `closed` is set.
fn connect_until(addr: &str, timeout: Duration, closed: &AtomicBool) -> Result<TcpStream, String> {
    let start = Instant::now();
    loop {
        match TcpStream::connect(addr) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => {
                if closed.load(Ordering::SeqCst) {
                    return Err(format!("stopped connecting to the debug adapter at {addr}"));
                }
                if start.elapsed() > timeout {
                    return Err(format!("cannot connect to debug adapter at {addr}: {e}"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// Forwards the messages read from `stream` until it closes.
fn read_messages(stream: TcpStream, tx: &Sender<Message>) {
    let mut reader = BufReader::new(stream);
    loop {
        let mut content_length: Option<usize> = None;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length:") {
                content_length = v.trim().parse().ok();
            }
        }
        let Some(len) = content_length else { return };
        let mut body = vec![0u8; len];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&body) else {
            continue;
        };
        let msg = match v.get("type").and_then(Value::as_str) {
            Some("event") => Message::Event {
                event: v["event"].as_str().unwrap_or("").to_string(),
                body: v.get("body").cloned().unwrap_or(Value::Null),
            },
            Some("response") => Message::Response {
                request_seq: v["request_seq"].as_u64().unwrap_or(0),
                command: v["command"].as_str().unwrap_or("").to_string(),
                success: v["success"].as_bool().unwrap_or(false),
                message: v.get("message").and_then(Value::as_str).map(str::to_owned),
                body: v.get("body").cloned().unwrap_or(Value::Null),
            },
            Some("request") => Message::Request {
                seq: v["seq"].as_u64().unwrap_or(0),
                command: v["command"].as_str().unwrap_or("").to_string(),
                arguments: v.get("arguments").cloned().unwrap_or(Value::Null),
            },
            _ => continue,
        };
        if tx.send(msg).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// Reads one framed message from `stream`.
    fn read_frame(reader: &mut BufReader<TcpStream>) -> Value {
        let mut len = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length:") {
                len = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// The adapter starts after the client: `connect` returns at once, and
    /// what was sent meanwhile arrives in order once the adapter listens.
    #[test]
    fn connect_returns_at_once_and_queues_requests_until_the_adapter_listens() {
        let port = free_port();
        let start = Instant::now();
        let mut client =
            DapClient::connect(&format!("127.0.0.1:{port}"), Duration::from_secs(20)).unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "connect waited for the adapter: {:?}",
            start.elapsed()
        );
        assert!(!client.is_connected());
        assert_eq!(
            client
                .request("initialize", json!({ "adapterID": "debugpy" }))
                .unwrap(),
            1
        );
        assert_eq!(client.request("attach", json!({})).unwrap(), 2);
        std::thread::sleep(Duration::from_millis(300));
        let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let first = read_frame(&mut reader);
        assert_eq!(
            (first["command"].as_str(), first["seq"].as_u64()),
            (Some("initialize"), Some(1))
        );
        assert_eq!(read_frame(&mut reader)["command"], "attach");
        assert!(client.is_connected());
        // Messages from the adapter arrive on `incoming`.
        let body = serde_json::to_vec(&json!({ "type": "response", "request_seq": 1, "command": "initialize", "success": true, "body": {} })).unwrap();
        let mut w = stream;
        w.write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
            .unwrap();
        w.write_all(&body).unwrap();
        match client
            .incoming
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
        {
            Message::Response {
                request_seq,
                command,
                success,
                ..
            } => assert_eq!(
                (request_seq, command.as_str(), success),
                (1, "initialize", true)
            ),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn an_adapter_that_never_listens_is_reported_as_a_message() {
        // Destination port zero cannot name a listening TCP service. An
        // ephemeral listener dropped before connect leaves its port available
        // for an unrelated parallel test or process to claim instead.
        let port = 0;
        let start = Instant::now();
        let client =
            DapClient::connect(&format!("127.0.0.1:{port}"), Duration::from_millis(200)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
        match client
            .incoming
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
        {
            Message::ConnectFailed(e) => assert!(e.contains(&format!("127.0.0.1:{port}")), "{e}"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(!client.is_connected());
    }

    #[test]
    fn dropping_the_client_stops_connecting() {
        let port = free_port();
        let client =
            DapClient::connect(&format!("127.0.0.1:{port}"), Duration::from_secs(60)).unwrap();
        let incoming = client.incoming.clone();
        drop(client);
        // The attempts end long before the 60 s timeout.
        match incoming.recv_timeout(Duration::from_secs(10)) {
            Ok(Message::ConnectFailed(e)) => assert!(e.contains("stopped connecting"), "{e}"),
            other => panic!("still connecting: {other:?}"),
        }
    }
}
