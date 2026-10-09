//! Debug Adapter Protocol transport: `Content-Length` framed JSON over TCP.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver};
use serde_json::{json, Value};

/// An incoming protocol message.
#[derive(Clone, Debug)]
pub enum Message {
    Event { event: String, body: Value },
    Response { request_seq: u64, command: String, success: bool, message: Option<String>, body: Value },
    Request { seq: u64, command: String, arguments: Value },
}

pub struct DapClient {
    writer: TcpStream,
    seq: u64,
    pub incoming: Receiver<Message>,
}

impl DapClient {
    /// Connects to a DAP server, retrying until `timeout` elapses.
    pub fn connect(addr: &str, timeout: Duration) -> anyhow::Result<DapClient> {
        let start = std::time::Instant::now();
        let stream = loop {
            match TcpStream::connect(addr) {
                Ok(s) => break s,
                Err(e) => {
                    if start.elapsed() > timeout {
                        anyhow::bail!("cannot connect to debug adapter at {addr}: {e}");
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        };
        stream.set_nodelay(true)?;
        let reader = stream.try_clone()?;
        let (tx, rx) = unbounded();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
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
                let Ok(v) = serde_json::from_slice::<Value>(&body) else { continue };
                let msg = match v.get("type").and_then(Value::as_str) {
                    Some("event") => Message::Event { event: v["event"].as_str().unwrap_or("").to_string(), body: v.get("body").cloned().unwrap_or(Value::Null) },
                    Some("response") => Message::Response { request_seq: v["request_seq"].as_u64().unwrap_or(0), command: v["command"].as_str().unwrap_or("").to_string(), success: v["success"].as_bool().unwrap_or(false), message: v.get("message").and_then(Value::as_str).map(str::to_owned), body: v.get("body").cloned().unwrap_or(Value::Null) },
                    Some("request") => Message::Request { seq: v["seq"].as_u64().unwrap_or(0), command: v["command"].as_str().unwrap_or("").to_string(), arguments: v.get("arguments").cloned().unwrap_or(Value::Null) },
                    _ => continue,
                };
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
        Ok(DapClient { writer: stream, seq: 0, incoming: rx })
    }

    /// Sends a request and returns its sequence number.
    pub fn request(&mut self, command: &str, arguments: Value) -> anyhow::Result<u64> {
        self.seq += 1;
        let seq = self.seq;
        let msg = json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments });
        self.send(&msg)?;
        Ok(seq)
    }

    /// Replies to a reverse request (e.g. `runInTerminal`).
    pub fn respond(&mut self, request_seq: u64, command: &str, success: bool, body: Value) -> anyhow::Result<()> {
        self.seq += 1;
        let msg = json!({ "seq": self.seq, "type": "response", "request_seq": request_seq, "command": command, "success": success, "body": body });
        self.send(&msg)
    }

    fn send(&mut self, msg: &Value) -> anyhow::Result<()> {
        let body = serde_json::to_vec(msg)?;
        self.writer.write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())?;
        self.writer.write_all(&body)?;
        self.writer.flush()?;
        Ok(())
    }
}
