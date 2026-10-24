//! Zend Debugger client (default port 10137). The engine connects to the
//! IDE and sends binary messages: a 4-byte big-endian length, a 2-byte
//! message type, then the fields — integers as 4-byte big-endian values and
//! strings as a length followed by their bytes. Requests carry a request id
//! that the matching response repeats. Variable values come back in PHP's
//! `serialize()` format.
//!
//! The message numbers follow the Zend Debugger protocol as implemented by
//! Eclipse PDT (protocol `2012121702`). No Zend Debugger build is available
//! for PHP 8.4 here, so the client is tested against a protocol-level fake
//! engine (`tests` below), not a real one.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError};

use super::backend::{
    BackendEvent, BreakpointRequest, BreakpointResult, DebugBackend, FrameInfo, Resume, ScopeInfo,
    VariableInfo,
};
use super::dbgp::Property;
use super::mapping::PathMapper;

/// Default Zend Debugger port.
pub const ZEND_PORT: u16 = 10137;
/// Protocol version the client asks for.
pub const PROTOCOL_ID: i32 = 2012121702;

/// Message types.
pub mod msg {
    pub const START_REQUEST: u16 = 1;
    pub const STEP_INTO_REQUEST: u16 = 11;
    pub const STEP_OVER_REQUEST: u16 = 12;
    pub const STEP_OUT_REQUEST: u16 = 13;
    pub const GO_REQUEST: u16 = 14;
    pub const PAUSE_REQUEST: u16 = 19;
    pub const ADD_BREAKPOINT_REQUEST: u16 = 21;
    pub const CANCEL_BREAKPOINT_REQUEST: u16 = 22;
    pub const EVAL_REQUEST: u16 = 31;
    pub const GET_VARIABLE_VALUE_REQUEST: u16 = 32;
    pub const GET_CALL_STACK_REQUEST: u16 = 34;
    pub const SET_PROTOCOL_REQUEST: u16 = 10000;
    /// Responses are the request type + 1000.
    pub const RESPONSE_OFFSET: u16 = 1000;
    pub const SCRIPT_ENDED_NOTIFICATION: u16 = 2002;
    pub const READY_NOTIFICATION: u16 = 2003;
    pub const OUTPUT_NOTIFICATION: u16 = 2004;
    pub const SESSION_STARTED_NOTIFICATION: u16 = 2005;
    pub const PARSING_ERROR_NOTIFICATION: u16 = 2006;
    pub const DEBUGGER_ERROR_NOTIFICATION: u16 = 2007;
    pub const CLOSE_SESSION_NOTIFICATION: u16 = 3;
}

/// Writes message fields.
#[derive(Default)]
pub struct Writer(Vec<u8>);

impl Writer {
    pub fn int(mut self, v: i32) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn string(mut self, s: &str) -> Self {
        self.0.extend_from_slice(&(s.len() as i32).to_be_bytes());
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    /// The framed message.
    pub fn message(self, kind: u16) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.0.len() + 6);
        out.extend_from_slice(&((self.0.len() + 2) as i32).to_be_bytes());
        out.extend_from_slice(&kind.to_be_bytes());
        out.extend_from_slice(&self.0);
        out
    }
}

/// Reads message fields.
pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader(data)
    }
    pub fn int(&mut self) -> Option<i32> {
        let (head, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(i32::from_be_bytes(*head))
    }
    pub fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.int()?).ok()?;
        if self.0.len() < len {
            return None;
        }
        let (text, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(String::from_utf8_lossy(text).into_owned())
    }
}

/// A received message: `(type, payload)`.
pub type Message = (u16, Vec<u8>);

/// Reads one framed message.
pub fn read_message(stream: &mut impl Read) -> std::io::Result<Message> {
    let mut length = [0u8; 4];
    stream.read_exact(&mut length)?;
    let length = i32::from_be_bytes(length);
    if !(2..=64 * 1024 * 1024).contains(&length) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "bad Zend message length",
        ));
    }
    let mut body = vec![0u8; length as usize];
    stream.read_exact(&mut body)?;
    let kind = u16::from_be_bytes([body[0], body[1]]);
    Ok((kind, body[2..].to_vec()))
}

/// A value in PHP's `serialize()` format.
#[derive(Clone, Debug, PartialEq)]
pub enum PhpValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<(PhpValue, PhpValue)>),
    Object(String, Vec<(String, PhpValue)>),
}

/// Parses `serialize()` output.
pub fn unserialize(text: &str) -> Option<PhpValue> {
    let mut parser = Unserializer {
        bytes: text.as_bytes(),
        at: 0,
    };
    parser.value()
}

struct Unserializer<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Unserializer<'_> {
    fn expect(&mut self, b: u8) -> Option<()> {
        (self.bytes.get(self.at) == Some(&b)).then(|| self.at += 1)
    }
    fn until(&mut self, end: u8) -> Option<&str> {
        let start = self.at;
        let len = self.bytes[start..].iter().position(|&c| c == end)?;
        self.at = start + len + 1;
        std::str::from_utf8(&self.bytes[start..start + len]).ok()
    }
    fn string_body(&mut self) -> Option<String> {
        let len: usize = self.until(b':')?.parse().ok()?;
        self.expect(b'"')?;
        let bytes = self.bytes.get(self.at..self.at + len)?;
        self.at += len;
        self.expect(b'"')?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
    fn value(&mut self) -> Option<PhpValue> {
        let tag = *self.bytes.get(self.at)?;
        self.at += 1;
        if tag == b'N' {
            self.expect(b';')?;
            return Some(PhpValue::Null);
        }
        self.expect(b':')?;
        Some(match tag {
            b'b' => PhpValue::Bool(self.until(b';')? == "1"),
            b'i' => PhpValue::Int(self.until(b';')?.parse().ok()?),
            b'd' => PhpValue::Float(self.until(b';')?.parse().ok()?),
            b's' => {
                let s = self.string_body()?;
                self.expect(b';')?;
                PhpValue::String(s)
            }
            b'a' => {
                let count: usize = self.until(b':')?.parse().ok()?;
                self.expect(b'{')?;
                let mut items = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    let key = self.value()?;
                    let value = self.value()?;
                    items.push((key, value));
                }
                self.expect(b'}')?;
                PhpValue::Array(items)
            }
            b'O' => {
                let class = self.string_body()?;
                self.expect(b':')?;
                let count: usize = self.until(b':')?.parse().ok()?;
                self.expect(b'{')?;
                let mut members = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    let name = match self.value()? {
                        // Private `\0Class\0name`, protected `\0*\0name`.
                        PhpValue::String(s) => s.rsplit('\0').next().unwrap_or("").to_string(),
                        other => key_text(&other),
                    };
                    members.push((name, self.value()?));
                }
                self.expect(b'}')?;
                PhpValue::Object(class, members)
            }
            _ => return None,
        })
    }
}

fn key_text(value: &PhpValue) -> String {
    match value {
        PhpValue::String(s) => s.clone(),
        PhpValue::Int(i) => i.to_string(),
        other => format!("{other:?}"),
    }
}

impl PhpValue {
    /// As a DBGp-style property (so values show like Xdebug's).
    pub fn to_property(&self, name: &str, fullname: &str) -> Property {
        let mut p = Property {
            name: name.to_string(),
            fullname: fullname.to_string(),
            ..Default::default()
        };
        match self {
            PhpValue::Null => p.kind = "null".into(),
            PhpValue::Bool(b) => {
                p.kind = "bool".into();
                p.value = Some(if *b { "1" } else { "0" }.into());
            }
            PhpValue::Int(i) => {
                p.kind = "int".into();
                p.value = Some(i.to_string());
            }
            PhpValue::Float(f) => {
                p.kind = "float".into();
                p.value = Some(f.to_string());
            }
            PhpValue::String(s) => {
                p.kind = "string".into();
                p.value = Some(s.clone());
            }
            PhpValue::Array(items) => {
                p.kind = "array".into();
                p.has_children = !items.is_empty();
                p.numchildren = items.len();
                p.children = items
                    .iter()
                    .map(|(k, v)| {
                        let key = key_text(k);
                        let child = match k {
                            PhpValue::Int(_) => format!("{fullname}[{key}]"),
                            _ => format!("{fullname}['{key}']"),
                        };
                        v.to_property(&key, &child)
                    })
                    .collect();
            }
            PhpValue::Object(class, members) => {
                p.kind = "object".into();
                p.classname = Some(class.clone());
                p.has_children = !members.is_empty();
                p.numchildren = members.len();
                p.children = members
                    .iter()
                    .map(|(k, v)| v.to_property(k, &format!("{fullname}->{k}")))
                    .collect();
            }
        }
        p
    }
}

/// [`DebugBackend`] over a Zend Debugger connection.
pub struct ZendBackend {
    stream: TcpStream,
    incoming: Receiver<std::io::Result<Message>>,
    queued: VecDeque<Message>,
    next_request: i32,
    mapper: PathMapper,
    /// Engine breakpoint ids per local file.
    breakpoints: HashMap<PathBuf, Vec<i32>>,
    /// Values handed out: reference → children.
    handles: Vec<Vec<Property>>,
    events: VecDeque<BackendEvent>,
    stepping: Option<Resume>,
    ended: bool,
    /// The URL / script of the session (from the session-started message).
    pub script: String,
}

impl ZendBackend {
    /// Reads the session-started notification and selects the protocol.
    pub fn handshake(stream: TcpStream, mapper: PathMapper) -> anyhow::Result<Self> {
        let mut reader = stream.try_clone()?;
        let (tx, rx) = unbounded();
        std::thread::Builder::new()
            .name("zend-reader".into())
            .spawn(move || loop {
                let message = read_message(&mut reader);
                let failed = message.is_err();
                if tx.send(message).is_err() || failed {
                    return;
                }
            })?;
        let (kind, payload) = rx.recv_timeout(Duration::from_secs(10))??;
        anyhow::ensure!(
            kind == msg::SESSION_STARTED_NOTIFICATION,
            "Zend Debugger: expected the session start, got message {kind}"
        );
        let mut fields = Reader::new(&payload);
        let _file = fields.string();
        let uri = fields.string().unwrap_or_default();
        let mut backend = ZendBackend {
            stream,
            incoming: rx,
            queued: VecDeque::new(),
            next_request: 1,
            mapper,
            breakpoints: HashMap::new(),
            handles: Vec::new(),
            events: VecDeque::new(),
            stepping: None,
            ended: false,
            script: uri,
        };
        let (_, response) = backend.request(
            msg::SET_PROTOCOL_REQUEST,
            Writer::default().int(PROTOCOL_ID),
        )?;
        let accepted = Reader::new(&response).int().unwrap_or(0);
        anyhow::ensure!(
            accepted != 0,
            "Zend Debugger: protocol {PROTOCOL_ID} not supported"
        );
        Ok(backend)
    }

    /// Path mappings, once the IDE knows which server the script runs on.
    pub fn set_mapper(&mut self, mapper: PathMapper) {
        self.mapper = mapper;
    }

    /// Sends a request; returns its id.
    fn send(&mut self, kind: u16, fields: Writer) -> anyhow::Result<i32> {
        let id = self.next_request;
        self.next_request += 1;
        let mut body = Writer::default().int(id);
        body.0.extend_from_slice(&fields.0);
        self.stream.write_all(&body.message(kind))?;
        Ok(id)
    }

    /// Sends a request and waits for its response: `(type, fields after the id)`.
    fn request(&mut self, kind: u16, fields: Writer) -> anyhow::Result<Message> {
        let id = self.send(kind, fields)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let (got, payload) = match self.incoming.recv_timeout(left) {
                Ok(message) => message?,
                Err(_) => anyhow::bail!("no answer from the Zend Debugger"),
            };
            if got == kind + msg::RESPONSE_OFFSET {
                let mut fields = Reader::new(&payload);
                if fields.int() == Some(id) {
                    return Ok((got, payload[4..].to_vec()));
                }
            }
            self.queued.push_back((got, payload));
        }
    }

    fn handle(&mut self, children: Vec<Property>) -> i64 {
        self.handles.push(children);
        self.handles.len() as i64
    }

    fn variable(&mut self, p: Property) -> VariableInfo {
        let reference = if p.children.is_empty() {
            0
        } else {
            self.handle(p.children.clone())
        };
        VariableInfo {
            value: p.display(),
            kind: p.type_label(),
            evaluate_name: Some(p.fullname.clone()),
            children: p.numchildren,
            name: p.name,
            reference,
        }
    }

    fn eval_value(&mut self, expression: &str) -> anyhow::Result<PhpValue> {
        let (_, payload) = self.request(
            msg::EVAL_REQUEST,
            Writer::default().string(&format!("serialize({expression})")),
        )?;
        let mut fields = Reader::new(&payload);
        let status = fields.int().unwrap_or(-1);
        let result = fields.string().unwrap_or_default();
        anyhow::ensure!(status == 0, "cannot evaluate {expression}");
        // The result is the PHP string returned by serialize().
        let text = match unserialize(&result) {
            Some(PhpValue::String(s)) => s,
            _ => result,
        };
        unserialize(&text).ok_or_else(|| anyhow::anyhow!("cannot read the value of {expression}"))
    }

    fn handle_message(&mut self, (kind, payload): Message) {
        let mut fields = Reader::new(&payload);
        match kind {
            msg::READY_NOTIFICATION => {
                self.handles.clear();
                let _file = fields.string();
                let reason = match self.stepping.take() {
                    Some(Resume::Continue) | None => "breakpoint",
                    Some(_) => "step",
                };
                self.events.push_back(BackendEvent::Stopped {
                    reason: reason.into(),
                    description: None,
                    text: None,
                });
            }
            msg::OUTPUT_NOTIFICATION => self.events.push_back(BackendEvent::Output {
                category: "stdout".into(),
                text: fields.string().unwrap_or_default(),
            }),
            msg::PARSING_ERROR_NOTIFICATION | msg::DEBUGGER_ERROR_NOTIFICATION => {
                let _ = fields.int();
                let _ = fields.string();
                let _ = fields.int();
                self.events.push_back(BackendEvent::Output {
                    category: "stderr".into(),
                    text: format!("{}\n", fields.string().unwrap_or_default()),
                });
            }
            msg::SCRIPT_ENDED_NOTIFICATION | msg::CLOSE_SESSION_NOTIFICATION => self.end(),
            _ => {}
        }
    }

    fn end(&mut self) {
        if !self.ended {
            self.ended = true;
            self.events.push_back(BackendEvent::Terminated);
        }
    }
}

impl DebugBackend for ZendBackend {
    fn exception_filters(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[BreakpointRequest],
    ) -> Vec<BreakpointResult> {
        for id in self.breakpoints.remove(path).unwrap_or_default() {
            let _ = self.request(msg::CANCEL_BREAKPOINT_REQUEST, Writer::default().int(id));
        }
        let remote = super::mapping::uri_to_path(&self.mapper.to_remote(path)).unwrap_or_default();
        let mut ids = Vec::new();
        let results = requested
            .iter()
            .map(|b| {
                // type 1 = line breakpoint, lifetime 2 = permanent.
                let reply = self.request(
                    msg::ADD_BREAKPOINT_REQUEST,
                    Writer::default()
                        .int(1)
                        .int(2)
                        .string(&remote)
                        .int(b.line as i32),
                );
                match reply {
                    Ok((_, payload)) => {
                        let mut fields = Reader::new(&payload);
                        let status = fields.int().unwrap_or(-1);
                        let id = fields.int().unwrap_or(0);
                        if status == 0 {
                            ids.push(id);
                        }
                        BreakpointResult {
                            id: i64::from(id),
                            verified: status == 0,
                            line: b.line,
                            message: (status != 0).then(|| "rejected by the Zend Debugger".into()),
                        }
                    }
                    Err(error) => BreakpointResult {
                        id: 0,
                        verified: false,
                        line: b.line,
                        message: Some(error.to_string()),
                    },
                }
            })
            .collect();
        self.breakpoints.insert(path.to_path_buf(), ids);
        results
    }

    fn set_exception_breakpoints(&mut self, _filters: &[String]) -> anyhow::Result<()> {
        Ok(())
    }

    fn configuration_done(&mut self) -> anyhow::Result<()> {
        self.stepping = Some(Resume::Continue);
        self.request(msg::START_REQUEST, Writer::default())?;
        Ok(())
    }

    fn resume(&mut self, how: Resume) -> anyhow::Result<()> {
        anyhow::ensure!(!self.ended, "the PHP script has finished");
        self.handles.clear();
        let kind = match how {
            Resume::Continue => msg::GO_REQUEST,
            Resume::StepOver => msg::STEP_OVER_REQUEST,
            Resume::StepInto => msg::STEP_INTO_REQUEST,
            Resume::StepOut => msg::STEP_OUT_REQUEST,
        };
        self.stepping = Some(how);
        self.send(kind, Writer::default())?;
        Ok(())
    }

    fn pause(&mut self) -> anyhow::Result<()> {
        self.send(msg::PAUSE_REQUEST, Writer::default())?;
        Ok(())
    }

    fn stack(&mut self) -> anyhow::Result<Vec<FrameInfo>> {
        let (_, payload) = self.request(msg::GET_CALL_STACK_REQUEST, Writer::default())?;
        let mut fields = Reader::new(&payload);
        let count = fields.int().unwrap_or(0).max(0);
        let mut layers = Vec::new();
        for _ in 0..count {
            let called_file = fields.string().unwrap_or_default();
            let called_line = fields.int().unwrap_or(0);
            let called_function = fields.string().unwrap_or_default();
            let _caller_file = fields.string();
            let _caller_line = fields.int();
            let _caller_function = fields.string();
            let params = fields.int().unwrap_or(0).max(0);
            for _ in 0..params {
                let _ = fields.string();
                let _ = fields.string();
            }
            layers.push((called_file, called_line, called_function));
        }
        // The engine lists the outermost layer first.
        Ok(layers
            .into_iter()
            .rev()
            .enumerate()
            .map(|(i, (file, line, function))| FrameInfo {
                id: i as i64 + 1,
                name: if function.is_empty() {
                    "{main}".into()
                } else {
                    function
                },
                path: self.mapper.to_local(&super::mapping::path_to_uri(&file)),
                line: line.max(0) as usize,
                code_uri: None,
            })
            .collect())
    }

    fn scopes(&mut self, _frame: i64) -> anyhow::Result<Vec<ScopeInfo>> {
        let locals = self.eval_value("get_defined_vars()")?;
        let property = locals.to_property("Locals", "");
        let mut children = property.children;
        for child in &mut children {
            child.fullname = format!("${}", child.name);
            child.name = child.fullname.clone();
        }
        Ok(vec![ScopeInfo {
            name: "Locals".into(),
            reference: self.handle(children),
            expensive: false,
        }])
    }

    fn variables(&mut self, reference: i64) -> anyhow::Result<Vec<VariableInfo>> {
        let children = usize::try_from(reference - 1)
            .ok()
            .and_then(|i| self.handles.get(i).cloned())
            .ok_or_else(|| anyhow::anyhow!("stale variables reference {reference}"))?;
        Ok(children.into_iter().map(|p| self.variable(p)).collect())
    }

    fn evaluate(
        &mut self,
        expression: &str,
        _frame: Option<i64>,
        _context: &str,
    ) -> anyhow::Result<VariableInfo> {
        let value = self.eval_value(expression)?;
        let property = value.to_property(expression, expression);
        Ok(self.variable(property))
    }

    fn set_variable(
        &mut self,
        _reference: i64,
        name: &str,
        value: &str,
    ) -> anyhow::Result<VariableInfo> {
        self.eval_value(&format!("{name} = {value}"))?;
        self.evaluate(name, None, "watch")
    }

    fn exception_info(&self) -> Option<(String, String)> {
        None
    }

    fn source(&mut self, path: &Path) -> anyhow::Result<String> {
        Ok(std::fs::read_to_string(path)?)
    }

    fn disconnect(&mut self, _terminate: bool) {
        if !self.ended {
            let _ = self
                .stream
                .write_all(&Writer::default().message(msg::CLOSE_SESSION_NOTIFICATION));
        }
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        self.end();
    }

    fn poll_events(&mut self, timeout: Duration) -> Vec<BackendEvent> {
        while let Some(message) = self.queued.pop_front() {
            self.handle_message(message);
        }
        let mut wait = timeout;
        loop {
            match self.incoming.recv_timeout(wait) {
                Ok(Ok(message)) => self.handle_message(message),
                Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
                    self.end();
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
            }
            wait = Duration::ZERO;
        }
        self.events.drain(..).collect()
    }
}

/// Listens for Zend Debugger connections.
pub struct ZendListener {
    listener: TcpListener,
}

impl ZendListener {
    pub fn bind(port: u16, loopback_only: bool) -> anyhow::Result<Self> {
        let host = if loopback_only {
            "127.0.0.1"
        } else {
            "0.0.0.0"
        };
        let listener = TcpListener::bind((host, port))?;
        listener.set_nonblocking(true)?;
        Ok(ZendListener { listener })
    }
    pub fn port(&self) -> u16 {
        self.listener.local_addr().map(|a| a.port()).unwrap_or(0)
    }
    /// An accepted engine connection, if one is waiting.
    pub fn try_accept(&self) -> Option<TcpStream> {
        let (stream, _) = self.listener.accept().ok()?;
        stream.set_nonblocking(false).ok()?;
        Some(stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unserializes_php_values() {
        let text = r#"a:4:{s:1:"x";i:21;s:3:"arr";a:2:{i:0;d:1.5;i:1;b:1;}s:1:"o";O:5:"Point":2:{s:1:"a";N;s:7:" * tags";s:3:"hé";}s:1:"s";s:5:"hi;"x";}"#;
        let value = unserialize(text).unwrap();
        let PhpValue::Array(items) = &value else {
            panic!()
        };
        assert_eq!(items[0], (PhpValue::String("x".into()), PhpValue::Int(21)));
        let property = value.to_property("$v", "$v");
        assert_eq!(property.display(), "array(4)");
        let o = &property.children[2];
        assert_eq!(o.display(), "{Point}");
        assert_eq!(o.children[0].fullname, "$v['o']->a");
        assert_eq!(o.children[1].name, " * tags".rsplit('\0').next().unwrap());
        assert_eq!(property.children[3].value.as_deref(), Some("hi;\"x"));
        assert_eq!(property.children[1].children[0].display(), "1.5");
        assert_eq!(property.children[1].children[1].display(), "true");
        assert!(unserialize("x:1;").is_none());
        // Private members: "\0Class\0name".
        let private = "O:1:\"A\":1:{s:4:\"\0A\0p\";i:1;}";
        let PhpValue::Object(_, members) = unserialize(private).unwrap() else {
            panic!()
        };
        assert_eq!(members[0].0, "p");
    }

    #[test]
    fn frames_round_trip() {
        let bytes = Writer::default().int(7).string("héllo").message(42);
        let (kind, payload) = read_message(&mut bytes.as_slice()).unwrap();
        assert_eq!(kind, 42);
        let mut r = Reader::new(&payload);
        assert_eq!(r.int(), Some(7));
        assert_eq!(r.string().as_deref(), Some("héllo"));
        assert_eq!(r.int(), None);
    }

    /// A fake Zend Debugger engine speaking the protocol over a socket.
    fn fake_engine(port: u16, script: &str) -> std::thread::JoinHandle<Vec<u16>> {
        let script = script.to_string();
        std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let mut seen = Vec::new();
            let start = Writer::default()
                .string(&script)
                .string(&script)
                .string("start_debug=1")
                .string("")
                .int(PROTOCOL_ID)
                .message(msg::SESSION_STARTED_NOTIFICATION);
            s.write_all(&start).unwrap();
            let respond = |s: &mut TcpStream, kind: u16, id: i32, fields: Writer| {
                let mut body = Writer::default().int(id);
                body.0.extend_from_slice(&fields.0);
                s.write_all(&body.message(kind + msg::RESPONSE_OFFSET))
                    .unwrap();
            };
            while let Ok((kind, payload)) = read_message(&mut s) {
                seen.push(kind);
                let mut r = Reader::new(&payload);
                if kind == msg::CLOSE_SESSION_NOTIFICATION {
                    break;
                }
                let id = r.int().unwrap_or(0);
                match kind {
                    msg::SET_PROTOCOL_REQUEST => {
                        respond(&mut s, kind, id, Writer::default().int(PROTOCOL_ID))
                    }
                    msg::ADD_BREAKPOINT_REQUEST => {
                        let (_t, _l, file, line) =
                            (r.int(), r.int(), r.string().unwrap(), r.int().unwrap());
                        assert_eq!(file, script);
                        assert_eq!(line, 4);
                        respond(&mut s, kind, id, Writer::default().int(0).int(77));
                    }
                    msg::START_REQUEST => {
                        respond(&mut s, kind, id, Writer::default().int(0));
                        s.write_all(
                            &Writer::default()
                                .string("hello\n")
                                .message(msg::OUTPUT_NOTIFICATION),
                        )
                        .unwrap();
                        s.write_all(
                            &Writer::default()
                                .string(&script)
                                .int(4)
                                .message(msg::READY_NOTIFICATION),
                        )
                        .unwrap();
                    }
                    msg::GET_CALL_STACK_REQUEST => {
                        let w = Writer::default()
                            .int(2)
                            .string(&script)
                            .int(9)
                            .string("")
                            .string("")
                            .int(0)
                            .string("")
                            .int(0)
                            .string(&script)
                            .int(4)
                            .string("add")
                            .string(&script)
                            .int(9)
                            .string("")
                            .int(0);
                        respond(&mut s, kind, id, w);
                    }
                    msg::EVAL_REQUEST => {
                        let expr = r.string().unwrap();
                        let value = match expr.as_str() {
                            "serialize(get_defined_vars())" => {
                                r#"a:2:{s:1:"a";i:2;s:5:"items";a:1:{i:0;s:1:"x";}}"#
                            }
                            "serialize($a + 1)" => "i:3;",
                            _ => "N;",
                        };
                        let as_php = format!("s:{}:\"{}\";", value.len(), value);
                        respond(&mut s, kind, id, Writer::default().int(0).string(&as_php));
                    }
                    msg::STEP_OVER_REQUEST => {
                        s.write_all(
                            &Writer::default()
                                .string(&script)
                                .int(5)
                                .message(msg::READY_NOTIFICATION),
                        )
                        .unwrap();
                    }
                    msg::GO_REQUEST => {
                        s.write_all(
                            &Writer::default()
                                .int(0)
                                .message(msg::SCRIPT_ENDED_NOTIFICATION),
                        )
                        .unwrap();
                    }
                    _ => {}
                }
            }
            seen
        })
    }

    fn wait(backend: &mut ZendBackend) -> Vec<BackendEvent> {
        // Output and the stop may arrive in different polls: keep them all.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut all = Vec::new();
        loop {
            all.extend(backend.poll_events(Duration::from_millis(50)));
            if all
                .iter()
                .any(|e| matches!(e, BackendEvent::Stopped { .. } | BackendEvent::Terminated))
            {
                return all;
            }
            assert!(Instant::now() < deadline, "no event");
        }
    }

    #[test]
    fn debugs_a_fake_zend_engine() {
        let listener = ZendListener::bind(0, true).unwrap();
        let script = "/srv/app/calc.php";
        let engine = fake_engine(listener.port(), script);
        let stream = loop {
            if let Some(s) = listener.try_accept() {
                break s;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let mapper = PathMapper::new(vec![rustphp_project::php::remote::PathMapping::new(
            "/home/u/app",
            "/srv/app",
        )]);
        let mut b = ZendBackend::handshake(stream, mapper).unwrap();
        assert_eq!(b.script, script);
        let local = PathBuf::from("/home/u/app/calc.php");
        let results = b.set_breakpoints(
            &local,
            &[BreakpointRequest {
                line: 4,
                ..Default::default()
            }],
        );
        assert!(results[0].verified);
        assert_eq!(results[0].id, 77);
        b.configuration_done().unwrap();
        let events = wait(&mut b);
        assert!(events.contains(&BackendEvent::Output {
            category: "stdout".into(),
            text: "hello\n".into()
        }));
        assert!(events
            .iter()
            .any(|e| matches!(e, BackendEvent::Stopped { reason, .. } if reason == "breakpoint")));
        let frames = b.stack().unwrap();
        assert_eq!((frames[0].name.as_str(), frames[0].line), ("add", 4));
        assert_eq!(frames[0].path.as_deref(), Some(local.as_path()));
        assert_eq!(frames[1].name, "{main}");
        let scopes = b.scopes(1).unwrap();
        let vars = b.variables(scopes[0].reference).unwrap();
        assert_eq!((vars[0].name.as_str(), vars[0].value.as_str()), ("$a", "2"));
        assert_eq!(vars[1].value, "array(1)");
        let items = b.variables(vars[1].reference).unwrap();
        assert_eq!(items[0].value, "\"x\"");
        assert_eq!(b.evaluate("$a + 1", Some(1), "repl").unwrap().value, "3");
        b.resume(Resume::StepOver).unwrap();
        let events = wait(&mut b);
        assert!(events
            .iter()
            .any(|e| matches!(e, BackendEvent::Stopped { reason, .. } if reason == "step")));
        b.resume(Resume::Continue).unwrap();
        assert!(wait(&mut b).contains(&BackendEvent::Terminated));
        b.disconnect(true);
        let seen = engine.join().unwrap();
        assert!(seen.contains(&msg::SET_PROTOCOL_REQUEST));
        assert!(seen.contains(&msg::START_REQUEST));
    }
}
