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

#[path = "zend_breakpoints.rs"]
mod breakpoint_wire;
#[path = "zend_frames.rs"]
mod captured_wire;
use std::sync::Arc;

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
use super::zend_web;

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
    pub const GET_STACK_VARIABLE_VALUE_REQUEST: u16 = 35;
    pub const SET_PROTOCOL_REQUEST: u16 = 10000;
    /// Responses are the request type + 1000.
    pub const RESPONSE_OFFSET: u16 = 1000;
    pub const SCRIPT_ENDED_NOTIFICATION: u16 = 2002;
    pub const READY_NOTIFICATION: u16 = 2003;
    pub const OUTPUT_NOTIFICATION: u16 = 2004;
    pub const SESSION_STARTED_NOTIFICATION: u16 = 2005;
    pub const PARSING_ERROR_NOTIFICATION: u16 = 2006;
    pub const DEBUGGER_ERROR_NOTIFICATION: u16 = 2007;
    /// The engine starts processing a file (the script, then every include)
    /// and waits for [`CONTINUE_PROCESS_FILE_NOTIFICATION`]: PDT's hook for
    /// installing that file's breakpoints first. Unanswered, the script
    /// never runs (real Zend Debugger 9.2).
    pub const START_PROCESS_FILE_NOTIFICATION: u16 = 2009;
    /// The IDE's answer to [`START_PROCESS_FILE_NOTIFICATION`]: no fields.
    pub const CONTINUE_PROCESS_FILE_NOTIFICATION: u16 = 2010;
    pub const CLOSE_SESSION_NOTIFICATION: u16 = 3;
}

/// The globals of the debugged script, without PHP's superglobals.
const GLOBALS_EXPRESSION: &str = "\\array_diff_key($GLOBALS, \\array_flip(array('GLOBALS', '_GET', '_POST', '_COOKIE', '_FILES', '_SERVER', '_ENV', '_REQUEST', '_SESSION')))";

/// Writes message fields.
#[derive(Default)]
pub struct Writer(Vec<u8>);

impl Writer {
    pub fn short(mut self, value: u16) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }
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
    pub fn short(&mut self) -> Option<u16> {
        let (head, rest) = self.0.split_first_chunk::<2>()?;
        self.0 = rest;
        Some(u16::from_be_bytes(*head))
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

/// The script URI, request query and options of a session-started message.
/// The real engine (Zend Debugger 9.2) sends a leading integer (2004102501)
/// before the file name, URI, query and options strings, and reports
/// `original_url` in the options (`&original_url=…`, decoded); the PDT layout
/// has no leading integer. Both are accepted.
fn session_started_fields(payload: &[u8]) -> (String, String, String, String) {
    let mut fields = Reader::new(payload);
    if Reader::new(payload).string().is_none() {
        let _header = fields.int();
    }
    let file = fields.string().unwrap_or_default();
    let uri = fields.string().unwrap_or_default();
    let query = fields.string().unwrap_or_default();
    let options = fields.string().unwrap_or_default();
    (file, uri, query, options)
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
        remaining: 100_000,
        depth: 0,
    };
    if text.len() > 8 * 1024 * 1024 {
        return None;
    }
    let value = parser.value()?;
    (parser.at == parser.bytes.len()).then_some(value)
}

struct Unserializer<'a> {
    bytes: &'a [u8],
    at: usize,
    remaining: usize,
    depth: usize,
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
        let end = self.at.checked_add(len)?;
        let bytes = self.bytes.get(self.at..end)?;
        self.at = end;
        self.expect(b'"')?;
        String::from_utf8(bytes.to_vec()).ok()
    }
    fn value(&mut self) -> Option<PhpValue> {
        if self.depth >= 64 || self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        self.depth += 1;
        let value = self.value_inner();
        self.depth -= 1;
        value
    }
    fn value_inner(&mut self) -> Option<PhpValue> {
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
                            _ => format!("{fullname}[{}]", quoted_key(&key)),
                        };
                        v.to_property(&key, if fullname.is_empty() { "" } else { &child })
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
                    .map(|(k, v)| {
                        let expression = if !fullname.is_empty() && simple_local(&format!("${k}")) {
                            format!("{fullname}->{k}")
                        } else {
                            String::new()
                        };
                        v.to_property(k, &expression)
                    })
                    .collect();
            }
        }
        p
    }
}

fn simple_local(name: &str) -> bool {
    let Some(name) = name.strip_prefix('$') else {
        return false;
    };
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
fn quoted_key(key: &str) -> String {
    format!("'{}'", key.replace('\\', "\\\\").replace('\'', "\\'"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ArrayKey {
    Integer(i64),
    String(String),
}
impl ArrayKey {
    fn from_value(value: &PhpValue) -> Option<Self> {
        match value {
            PhpValue::Int(value) => Some(Self::Integer(*value)),
            PhpValue::String(value) => Some(Self::String(value.clone())),
            _ => None,
        }
    }
    fn source(&self) -> String {
        match self {
            Self::Integer(value) => value.to_string(),
            Self::String(value) if value.contains('\0') => format!(
                "\\base64_decode({})",
                quoted_key(&super::dbgp::base64_encode(value.as_bytes()))
            ),
            Self::String(value) => quoted_key(value),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct ArrayPath {
    root: String,
    keys: Vec<ArrayKey>,
}
impl ArrayPath {
    fn source(&self) -> String {
        let mut source = self.root.clone();
        for key in &self.keys {
            source.push_str(&format!("[{}]", key.source()));
        }
        source
    }
    fn prefix_of(&self, other: &Self) -> bool {
        self.root == other.root && other.keys.starts_with(&self.keys)
    }
    fn assignment(&self, value: &str) -> anyhow::Result<String> {
        if self.keys.is_empty() {
            return Ok(format!("({} = ({value}))", self.root));
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random)
            .map_err(|error| anyhow::anyhow!("Cannot allocate Zend scratch identity: {error}"))?;
        let suffix = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(self.assignment_using(value, &format!("$__rustphp_zend_value_{suffix}")))
    }
    fn assignment_using(&self, value: &str, scratch: &str) -> String {
        let mut current = self.root.clone();
        let mut guards = vec![format!("isset({current})")];
        for key in &self.keys {
            guards.push(format!("\\is_array({current})"));
            guards.push(format!("\\array_key_exists({}, {current})", key.source()));
            current.push_str(&format!("[{}]", key.source()));
        }
        let guard = guards.join(" && ");
        // PHP eval inherits the caller's actual variable scope. Statements,
        // unlike a root captured in a closure before argument evaluation, look
        // up the frame's current root binding AFTER the RHS has completed.
        // https://www.php.net/manual/en/function.eval.php
        // An occupied scratch is never overwritten (including null/references).
        // Finally removes only a name proven absent before this operation.
        // https://www.php.net/manual/en/control-structures.finally.php
        let code = format!("if (\\array_key_exists({}, \\get_defined_vars())) {{ return array(false, null, 'Zend scratch variable is occupied; retry the operation'); }} if (!({guard})) {{ return array(false, null); }} try {{ {scratch} = ({value}); if (!({guard})) {{ return array(false, null); }} return array(true, ({current} = {scratch})); }} finally {{ unset({scratch}); }}", quoted_key(scratch.trim_start_matches('$')));
        format!("(\\PHP_VERSION_ID >= 50500 ? eval(\\base64_decode({})) : array(false, null, 'Zend nested array writes require PHP 5.5 or newer'))", quoted_key(&super::dbgp::base64_encode(code.as_bytes())))
    }
}
#[derive(Clone, Debug)]
enum ContainerOrigin {
    Locals,
    Array(ArrayPath),
}
fn writable_local(name: &str) -> bool {
    simple_local(name)
        && !matches!(
            name,
            "$this"
                | "$GLOBALS"
                | "$_SERVER"
                | "$_GET"
                | "$_POST"
                | "$_FILES"
                | "$_COOKIE"
                | "$_SESSION"
                | "$_REQUEST"
                | "$_ENV"
        )
}
fn value_at<'a>(locals: &'a [(String, PhpValue)], path: &ArrayPath) -> Option<&'a PhpValue> {
    let mut value = &locals.iter().find(|(name, _)| name == &path.root)?.1;
    for key in &path.keys {
        let PhpValue::Array(items) = value else {
            return None;
        };
        value = &items
            .iter()
            .find(|(candidate, _)| ArrayKey::from_value(candidate).as_ref() == Some(key))?
            .1;
    }
    Some(value)
}
fn replace_value(
    locals: &mut [(String, PhpValue)],
    path: &ArrayPath,
    assigned: PhpValue,
) -> Option<()> {
    let mut value = &mut locals.iter_mut().find(|(name, _)| name == &path.root)?.1;
    for key in &path.keys {
        let PhpValue::Array(items) = value else {
            return None;
        };
        value = &mut items
            .iter_mut()
            .find(|(candidate, _)| ArrayKey::from_value(candidate).as_ref() == Some(key))?
            .1;
    }
    *value = assigned;
    Some(())
}

#[derive(Clone)]
struct CapturedFrame {
    layer: usize,
    values: Vec<(String, Arc<captured_wire::Value>)>,
}
#[derive(Clone)]
struct CapturedHandle {
    frame: i64,
    root: String,
    path: Vec<String>,
    value: Option<Arc<captured_wire::Value>>,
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
    handles: HashMap<i64, Vec<Property>>,
    origins: HashMap<i64, ContainerOrigin>,
    locals: Vec<(String, PhpValue)>,
    captured_frames: HashMap<i64, CapturedFrame>,
    captured_handles: HashMap<i64, CapturedHandle>,
    last_stop: Option<breakpoint_wire::ReadyLocation>,
    captured_bytes: usize,
    next_handle: i64,
    paused: bool,
    frame_base: i64,
    next_frame_base: i64,
    events: VecDeque<BackendEvent>,
    stepping: Option<Resume>,
    pause_requested: bool,
    ended: bool,
    /// The URL / script of the session (from the session-started message).
    pub script: String,
    /// The request query of the session-started message and what it says
    /// about the web trigger (`debug_session_id`, `original_url`, …).
    pub query: String,
    pub request: zend_web::ZendRequest,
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
        let (file, uri, query, options) = session_started_fields(&payload);
        let mut request = zend_web::parse_query(&query);
        // Cookie-started sessions report `original_url` only in the options,
        // already decoded (it may contain `&`): take it verbatim.
        if request.original_url.is_none() {
            request.original_url = options
                .strip_prefix("&original_url=")
                .filter(|url| !url.is_empty())
                .map(str::to_string);
        }
        let mut backend = ZendBackend {
            stream,
            incoming: rx,
            queued: VecDeque::new(),
            next_request: 1,
            mapper,
            breakpoints: HashMap::new(),
            handles: HashMap::new(),
            origins: HashMap::new(),
            locals: Vec::new(),
            captured_frames: HashMap::new(),
            captured_handles: HashMap::new(),
            last_stop: None,
            captured_bytes: 0,
            next_handle: 1,
            paused: false,
            frame_base: 0,
            next_frame_base: 1,
            events: VecDeque::new(),
            stepping: None,
            pause_requested: false,
            ended: false,
            // The engine's file path; the URI (web: `/index.php?…`) is only a
            // fallback when an engine leaves the file empty.
            script: if file.is_empty() { uri } else { file },
            query,
            request,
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

    /// The `debug_session_id` the request was started with, when the IDE's
    /// web trigger (or toolbar cookie) carried one.
    pub fn session_id(&self) -> Option<&str> {
        self.request.session_id.as_deref()
    }

    /// Lets the engine run the file it announced (see
    /// [`msg::START_PROCESS_FILE_NOTIFICATION`]). Breakpoints are installed up
    /// front with engine paths, so every file can continue at once.
    fn continue_process_file(&mut self) -> anyhow::Result<()> {
        self.stream
            .write_all(&Writer::default().message(msg::CONTINUE_PROCESS_FILE_NOTIFICATION))?;
        Ok(())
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
            if got == msg::START_PROCESS_FILE_NOTIFICATION {
                // The engine waits for this answer; never queue it.
                self.continue_process_file()?;
                continue;
            }
            self.queued.push_back((got, payload));
        }
    }

    fn invalidate_handles(&mut self) {
        self.handles.clear();
        self.origins.clear();
        self.locals.clear();
        self.captured_frames.clear();
        self.captured_handles.clear();
        self.captured_bytes = 0;
    }
    fn require_current_frame(&self, frame: Option<i64>) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.paused && !self.ended,
            "Zend Debugger evaluation requires a paused script"
        );
        anyhow::ensure!(
            !self.queued.iter().any(|(kind, _)| matches!(
                *kind,
                msg::READY_NOTIFICATION
                    | msg::SCRIPT_ENDED_NOTIFICATION
                    | msg::CLOSE_SESSION_NOTIFICATION
            )),
            "Zend Debugger stop changed before its pending notifications were processed"
        );
        anyhow::ensure!(frame.is_none_or(|frame|frame==self.frame_base && frame>0),"Zend Debugger cannot evaluate the requested non-current or stale stack frame; only the current top frame is supported");
        Ok(())
    }
    fn handle(&mut self, children: Vec<Property>) -> anyhow::Result<i64> {
        anyhow::ensure!(
            self.handles.len() + self.captured_handles.len() < 4096
                && self.next_handle < i32::MAX as i64,
            "Zend Debugger variable reference limit reached"
        );
        let reference = self.next_handle;
        self.next_handle += 1;
        self.handles.insert(reference, children);
        Ok(reference)
    }

    fn captured_handle(&mut self, handle: CapturedHandle) -> anyhow::Result<i64> {
        anyhow::ensure!(
            self.handles.len() + self.captured_handles.len() < 4096
                && self.next_handle < i32::MAX as i64,
            "Zend variable reference limit reached"
        );
        let id = self.next_handle;
        self.next_handle += 1;
        self.captured_handles.insert(id, handle);
        Ok(id)
    }
    fn captured_variables(
        &mut self,
        reference: i64,
        handle: CapturedHandle,
    ) -> anyhow::Result<Vec<VariableInfo>> {
        let frame = self
            .captured_frames
            .get(&handle.frame)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("stale captured frame reference"))?;
        let entries = if let Some(mut value) = handle.value.clone() {
            if value.children.is_none() && value.count > 0 {
                let fields = captured_wire::expansion(frame.layer, &handle.root, &handle.path)?;
                let (_, payload) = self.request(msg::GET_STACK_VARIABLE_VALUE_REQUEST, fields)?;
                self.require_current_frame(None)?;
                anyhow::ensure!(
                    self.captured_frames.contains_key(&handle.frame)
                        && self.captured_handles.contains_key(&reference),
                    "captured frame changed during expansion"
                );
                self.captured_bytes = self.captured_bytes.saturating_add(payload.len());
                anyhow::ensure!(
                    self.captured_bytes <= 32 * 1024 * 1024,
                    "Zend captured expansion budget exceeded; refresh stack"
                );
                let expanded = captured_wire::expanded(&payload)?;
                anyhow::ensure!(
                    value.same_container(&expanded) && expanded.children.is_some(),
                    "captured container changed or remained truncated"
                );
                value = expanded;
                self.captured_handles.get_mut(&reference).unwrap().value = Some(value.clone());
            }
            value.children.clone().unwrap_or_default()
        } else {
            frame.values
        };
        entries
            .into_iter()
            .map(|(name, value)| {
                let root = if handle.value.is_none() {
                    name.clone()
                } else {
                    handle.root.clone()
                };
                let mut path = handle.path.clone();
                if handle.value.is_some() {
                    path.push(name.clone());
                }
                anyhow::ensure!(path.len() <= 32, "captured value path exceeds 32 keys");
                let display = if handle.value.is_none() && !name.starts_with('$') {
                    format!("${name}")
                } else {
                    name
                };
                let p = value.property(&display);
                let child = if value.count > 0 {
                    self.captured_handle(CapturedHandle {
                        frame: handle.frame,
                        root,
                        path,
                        value: Some(value),
                    })?
                } else {
                    0
                };
                Ok(VariableInfo {
                    name: display,
                    value: p.display(),
                    kind: p.type_label(),
                    evaluate_name: None,
                    children: p.numchildren,
                    reference: child,
                })
            })
            .collect()
    }

    fn variable(&mut self, p: Property) -> anyhow::Result<VariableInfo> {
        self.variable_with_path(p, None)
    }
    fn variable_with_path(
        &mut self,
        p: Property,
        path: Option<ArrayPath>,
    ) -> anyhow::Result<VariableInfo> {
        let reference = if p.children.is_empty() {
            0
        } else {
            let reference = self.handle(p.children.clone())?;
            if p.kind == "array" {
                if let Some(path) = path {
                    self.origins.insert(reference, ContainerOrigin::Array(path));
                }
            }
            reference
        };
        Ok(VariableInfo {
            value: p.display(),
            kind: p.type_label(),
            evaluate_name: (!p.fullname.is_empty()).then(|| p.fullname.clone()),
            children: p.numchildren,
            name: p.name,
            reference,
        })
    }

    fn origin_values(
        &self,
        origin: &ContainerOrigin,
    ) -> anyhow::Result<Vec<(Property, Option<ArrayPath>)>> {
        let values = match origin {
            ContainerOrigin::Locals => self
                .locals
                .iter()
                .map(|(name, value)| {
                    let path = writable_local(name).then(|| ArrayPath {
                        root: name.clone(),
                        keys: Vec::new(),
                    });
                    (
                        value.to_property(name, path.as_ref().map_or("", |_| name)),
                        path,
                    )
                })
                .collect(),
            ContainerOrigin::Array(parent) => {
                let Some(PhpValue::Array(items)) = value_at(&self.locals, parent) else {
                    anyhow::bail!("Captured Zend array reference is stale");
                };
                anyhow::ensure!(
                    parent.keys.len() < 32,
                    "Zend writable array path exceeds 32 levels"
                );
                items
                    .iter()
                    .map(|(key, value)| {
                        let name = key_text(key);
                        let path = ArrayKey::from_value(key).map(|key| {
                            let mut path = parent.clone();
                            path.keys.push(key);
                            path
                        });
                        let source = path.as_ref().map(ArrayPath::source).unwrap_or_default();
                        (value.to_property(&name, &source), path)
                    })
                    .collect()
            }
        };
        Ok(values)
    }

    /// The script's global variables (without the superglobals) as a
    /// read-only variables handle: properties without an evaluation path.
    fn globals_handle(&mut self) -> anyhow::Result<i64> {
        let PhpValue::Array(globals) = self.eval_value(GLOBALS_EXPRESSION)? else {
            anyhow::bail!("Zend Debugger returned invalid globals");
        };
        let children = globals
            .iter()
            .map(|(key, value)| value.to_property(&format!("${}", key_text(key)), ""))
            .collect();
        self.handle(children)
    }

    fn eval_value(&mut self, expression: &str) -> anyhow::Result<PhpValue> {
        let frame = self.frame_base;
        self.require_current_frame(Some(frame))?;
        let (_, payload) = self.request(
            msg::EVAL_REQUEST,
            Writer::default().string(&format!("serialize({expression})")),
        )?;
        self.require_current_frame(Some(frame))?;
        let mut fields = Reader::new(&payload);
        let status = fields.int().unwrap_or(-1);
        let result = fields.string().unwrap_or_default();
        anyhow::ensure!(status == 0, "cannot evaluate {expression}");
        // The result is what `serialize()` returned. The real engine (Zend
        // Debugger 9.2.0) sends it as is (`i:23;`, `s:10:"HELLO ZEND";`); an
        // engine that wraps it once more as a PHP string is unwrapped only when
        // the inner text is itself a complete serialized value.
        match unserialize(&result) {
            Some(PhpValue::String(inner)) => {
                Ok(unserialize(&inner).unwrap_or(PhpValue::String(inner)))
            }
            Some(value) => Ok(value),
            None => anyhow::bail!("cannot read the value of {expression}"),
        }
    }

    fn handle_message(&mut self, (kind, payload): Message) {
        let mut fields = Reader::new(&payload);
        match kind {
            msg::READY_NOTIFICATION => {
                self.invalidate_handles();
                self.paused = true;
                self.frame_base = self.next_frame_base;
                self.next_frame_base = if self.next_frame_base > 0 {
                    self.next_frame_base
                        .checked_add(4096)
                        .filter(|next| *next <= i32::MAX as i64 - 4095)
                        .unwrap_or(0)
                } else {
                    0
                };
                let location = breakpoint_wire::ready_location(&payload);
                self.last_stop = location.clone();
                let previous_step = self.stepping.take();
                let reason = if std::mem::take(&mut self.pause_requested) {
                    "pause"
                } else {
                    match previous_step {
                        Some(Resume::Continue) | None => "breakpoint",
                        Some(_) => "step",
                    }
                };
                self.events.push_back(BackendEvent::Stopped {
                    reason: reason.into(),
                    description: Some(
                        location
                            .map(|location| format!("{}:{}", location.file, location.line))
                            .unwrap_or_else(|| {
                                "Zend stop location is malformed or unsupported".into()
                            }),
                    ),
                    text: None,
                });
            }
            msg::OUTPUT_NOTIFICATION => self.events.push_back(BackendEvent::Output {
                category: "stdout".into(),
                text: fields.string().unwrap_or_default(),
            }),
            msg::PARSING_ERROR_NOTIFICATION => {
                // PDT ParsingErrorNotification: level, file, line, text.
                // https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/messages/ParsingErrorNotification.java
                let _ = fields.int();
                let _ = fields.string();
                let _ = fields.int();
                self.events.push_back(BackendEvent::Output {
                    category: "stderr".into(),
                    text: format!(
                        "{}\n",
                        fields
                            .string()
                            .unwrap_or_else(|| "Malformed Zend parsing error notification".into())
                    ),
                });
            }
            msg::DEBUGGER_ERROR_NOTIFICATION => {
                // PDT DebuggerErrorNotification has NO file or line fields.
                // https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/messages/DebuggerErrorNotification.java
                let _ = fields.int();
                self.events.push_back(BackendEvent::Output {
                    category: "stderr".into(),
                    text: format!(
                        "{}\n",
                        fields
                            .string()
                            .unwrap_or_else(|| "Malformed Zend debugger error notification".into())
                    ),
                });
            }
            msg::START_PROCESS_FILE_NOTIFICATION => {
                if self.continue_process_file().is_err() {
                    self.end();
                }
            }
            msg::SCRIPT_ENDED_NOTIFICATION | msg::CLOSE_SESSION_NOTIFICATION => self.end(),
            _ => {}
        }
    }

    fn end(&mut self) {
        if !self.ended {
            self.ended = true;
            self.paused = false;
            self.invalidate_handles();
            self.events.push_back(BackendEvent::Terminated);
        }
    }
}

impl DebugBackend for ZendBackend {
    fn capabilities(&self) -> super::backend::BackendCapabilities {
        super::backend::BackendCapabilities {
            evaluate_for_hovers: true,
            set_variable: true,
            completions: true,
            conditional_breakpoints: true,
            ..Default::default()
        }
    }
    fn exception_filters(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[BreakpointRequest],
    ) -> Vec<BreakpointResult> {
        let mut retained = Vec::new();
        for id in self.breakpoints.remove(path).unwrap_or_default() {
            let removed = self
                .request(msg::CANCEL_BREAKPOINT_REQUEST, Writer::default().int(id))
                .ok()
                .is_some_and(|(_, payload)| {
                    let mut fields = Reader::new(&payload);
                    fields.int() == Some(0) && fields.0.is_empty()
                });
            if !removed {
                retained.push(id);
            }
        }
        if !retained.is_empty() {
            self.breakpoints.insert(path.to_path_buf(), retained);
            let message = "Zend Debugger did not confirm removal of previous breakpoints; replacement was not installed";
            self.events.push_back(BackendEvent::Output {
                category: "stderr".into(),
                text: format!("{message}\n"),
            });
            return requested
                .iter()
                .map(|request| BreakpointResult {
                    id: 0,
                    verified: false,
                    line: request.line,
                    message: Some(message.into()),
                })
                .collect();
        }
        let remote = super::mapping::uri_to_path(&self.mapper.to_remote(path)).unwrap_or_default();
        let mut ids = Vec::new();
        let results = requested
            .iter()
            .map(|b| {
                let unsupported = if b.hit_condition.is_some() {
                    Some("hit-count breakpoints")
                } else if b.log_message.is_some() {
                    Some("logpoints")
                } else {
                    None
                };
                if let Some(feature) = unsupported {
                    return BreakpointResult {
                        id: 0,
                        verified: false,
                        line: b.line,
                        message: Some(format!(
                            "Zend Debugger does not support {feature}; no breakpoint was installed"
                        )),
                    };
                }
                let fields =
                    match breakpoint_wire::line_fields(&remote, b.line, b.condition.as_deref()) {
                        Ok(fields) => fields,
                        Err(message) => {
                            return BreakpointResult {
                                id: 0,
                                verified: false,
                                line: b.line,
                                message: Some(message),
                            }
                        }
                    };
                // Native static condition (type 3) is evaluated by Zend itself.
                // There is no adapter-side eval, stop filtering or auto-resume.
                let reply = self.request(msg::ADD_BREAKPOINT_REQUEST, fields);
                match reply {
                    Ok((_, payload)) => {
                        let mut fields = Reader::new(&payload);
                        let status = fields.int().unwrap_or(-1);
                        let id = fields.int().unwrap_or(0);
                        let verified = status == 0 && id >= 0;
                        if verified {
                            ids.push(id);
                        }
                        BreakpointResult {
                            id: if verified { i64::from(id) } else { 0 },
                            verified,
                            line: b.line,
                            message: (!verified).then(|| "rejected by the Zend Debugger".into()),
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

    fn set_exception_breakpoints(&mut self, filters: &[String]) -> anyhow::Result<()> {
        anyhow::ensure!(
            filters.is_empty(),
            "Zend Debugger exception filters are not supported by this backend"
        );
        Ok(())
    }

    fn configuration_done(&mut self) -> anyhow::Result<()> {
        self.paused = false;
        self.invalidate_handles();
        self.stepping = Some(Resume::Continue);
        self.request(msg::START_REQUEST, Writer::default())?;
        Ok(())
    }

    fn resume(&mut self, how: Resume) -> anyhow::Result<()> {
        anyhow::ensure!(!self.ended, "the PHP script has finished");
        self.paused = false;
        self.pause_requested = false;
        self.invalidate_handles();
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
        self.pause_requested = true;
        Ok(())
    }

    fn stack(&mut self) -> anyhow::Result<Vec<FrameInfo>> {
        self.require_current_frame(None)?;
        let generation = self.frame_base;
        let (_, payload) = self.request(msg::GET_CALL_STACK_REQUEST, Writer::default())?;
        self.require_current_frame(None)?;
        anyhow::ensure!(
            generation > 0 && generation == self.frame_base,
            "Zend stack stop changed"
        );
        let layers = captured_wire::stack(&payload)?;
        self.captured_frames.clear();
        self.captured_handles.clear();
        self.captured_bytes = payload.len();
        // ContextManager uses READY for the top; caller i describes frame n-i,
        // whose captured values belong to native layer i-1. PDT treats caller
        // lines as zero based, but the real engine (Zend Debugger 9.2.0, PHP
        // 7.2) sends them one based like READY: `$total = add(2, 3);` on line 8
        // arrives as 8. Lines are used as sent.
        // https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/model/ContextManager.java
        let (file, line) = self
            .last_stop
            .as_ref()
            .map(|s| (s.file.as_str(), s.line))
            .unwrap_or((&self.script, 0));
        let mut frames = vec![FrameInfo {
            id: generation,
            name: layers
                .last()
                .filter(|_| layers.len() > 1)
                .map(|l| l.called_function.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "{main}".into()),
            path: self.mapper.to_local(&super::mapping::path_to_uri(file)),
            line,
            code_uri: None,
        }];
        for i in (1..layers.len()).rev() {
            let layer = &layers[i];
            let id = generation + (layers.len() - i) as i64;
            frames.push(FrameInfo {
                id,
                name: if layer.caller_function.is_empty() {
                    "{main}".into()
                } else {
                    layer.caller_function.clone()
                },
                path: self
                    .mapper
                    .to_local(&super::mapping::path_to_uri(&layer.caller_file)),
                line: usize::try_from(layer.caller_line).unwrap_or(0),
                code_uri: None,
            });
            self.captured_frames.insert(
                id,
                CapturedFrame {
                    layer: i - 1,
                    values: layers[i - 1].values.clone(),
                },
            );
        }
        Ok(frames)
    }

    fn scopes(&mut self, frame: i64) -> anyhow::Result<Vec<ScopeInfo>> {
        if frame != self.frame_base {
            self.require_current_frame(None)?;
            anyhow::ensure!(
                frame > self.frame_base && frame < self.frame_base + 4096,
                "stale captured frame"
            );
            if !self.captured_frames.contains_key(&frame) {
                self.stack()?;
            }
            anyhow::ensure!(
                self.captured_frames.contains_key(&frame),
                "unknown captured frame"
            );
            // The outermost frame (`{main}`): the real engine (Zend Debugger
            // 9.2.0) captures no global variables in its stack layers, so its
            // variables are the globals, read through `$GLOBALS` (the same from
            // any frame) and shown read-only.
            if self.captured_frames[&frame].layer == 0
                && self.captured_frames[&frame].values.is_empty()
            {
                return Ok(vec![ScopeInfo {
                    name: "Globals".into(),
                    reference: self.globals_handle()?,
                    expensive: false,
                }]);
            }
            let reference = self.captured_handle(CapturedHandle {
                frame,
                root: String::new(),
                path: Vec::new(),
                value: None,
            })?;
            return Ok(vec![ScopeInfo {
                name: "Captured frame values".into(),
                reference,
                expensive: false,
            }]);
        }
        self.require_current_frame(Some(frame))?;
        let PhpValue::Array(locals) = self.eval_value("get_defined_vars()")? else {
            anyhow::bail!("Zend Debugger returned an invalid local scope");
        };
        self.invalidate_handles();
        self.locals = locals
            .into_iter()
            .map(|(key, value)| (format!("${}", key_text(&key)), value))
            .collect();
        let children = self
            .origin_values(&ContainerOrigin::Locals)?
            .into_iter()
            .map(|(property, _)| property)
            .collect();
        let reference = self.handle(children)?;
        self.origins.insert(reference, ContainerOrigin::Locals);
        Ok(vec![ScopeInfo {
            name: "Locals".into(),
            reference,
            expensive: false,
        }])
    }

    fn variables(&mut self, reference: i64) -> anyhow::Result<Vec<VariableInfo>> {
        self.require_current_frame(None)?;
        if let Some(handle) = self.captured_handles.get(&reference).cloned() {
            return self.captured_variables(reference, handle);
        }
        anyhow::ensure!(
            self.handles.contains_key(&reference),
            "stale variables reference {reference}"
        );
        if let Some(origin) = self.origins.get(&reference).cloned() {
            return self
                .origin_values(&origin)?
                .into_iter()
                .map(|(property, path)| self.variable_with_path(property, path))
                .collect();
        }
        let children = self.handles.get(&reference).cloned().unwrap();
        children.into_iter().map(|p| self.variable(p)).collect()
    }

    fn completions(&mut self, frame: Option<i64>, prefix: &str) -> Vec<String> {
        if self.require_current_frame(frame).is_err()
            || prefix.len() > 512
            || !prefix
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$' | '\\'))
        {
            return Vec::new();
        }
        let variable = prefix.starts_with('$');
        let leading_namespace = prefix.starts_with('\\');
        let query = if variable {
            &prefix[1..]
        } else {
            prefix.trim_start_matches('\\')
        };
        if query.contains('$') {
            return Vec::new();
        }
        let names = if variable {
            "\\array_keys(\\get_defined_vars())"
        } else {
            "\\call_user_func(function ($functions) { return \\array_merge($functions['user'], $functions['internal'], \\get_declared_classes()); }, \\get_defined_functions())"
        };
        let expression = format!("\\call_user_func(function ($names) {{ $matches = array(); foreach ($names as $name) {{ if (\\is_string($name) && \\strlen($name) <= 512 && \\strncasecmp($name, {}, {}) === 0) {{ $matches[] = $name; if (\\count($matches) >= 200) {{ break; }} }} }} return $matches; }}, {names})", quoted_key(query), query.len());
        let Ok(PhpValue::Array(values)) = self.eval_value(&expression) else {
            return Vec::new();
        };
        let mut candidates: Vec<_> = values
            .into_iter()
            .take(200)
            .filter_map(|(_, value)| {
                let PhpValue::String(name) = value else {
                    return None;
                };
                if name.len() > 512
                    || !name
                        .chars()
                        .all(|ch| ch.is_alphanumeric() || ch == '_' || !variable && ch == '\\')
                {
                    return None;
                }
                let name = if variable {
                    format!("${name}")
                } else if leading_namespace {
                    format!("\\{name}")
                } else {
                    name
                };
                (name.to_lowercase().starts_with(&prefix.to_lowercase()) && name != prefix)
                    .then_some(name)
            })
            .collect();
        candidates.sort();
        candidates.dedup();
        candidates
    }

    fn evaluate(
        &mut self,
        expression: &str,
        frame: Option<i64>,
        _context: &str,
    ) -> anyhow::Result<VariableInfo> {
        self.require_current_frame(frame)?;
        let result = self.eval_value(expression);
        // Explicit evaluation may mutate locals. Previously captured writable
        // handles must be recaptured, never reused for an unrelated new value.
        self.invalidate_handles();
        let value = result?;
        let property = value.to_property(expression, expression);
        self.variable(property)
    }

    fn set_variable(
        &mut self,
        reference: i64,
        name: &str,
        value: &str,
    ) -> anyhow::Result<VariableInfo> {
        self.require_current_frame(None)?;
        anyhow::ensure!(
            value.len() <= 64 * 1024 && !value.contains('\0'),
            "Zend value expression exceeds capture limits"
        );
        let origin = self
            .origins
            .get(&reference)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Zend destination is read-only or stale"))?;
        let candidates = self.origin_values(&origin)?;
        anyhow::ensure!(
            candidates
                .iter()
                .filter(|(property, _)| property.name == name)
                .count()
                == 1,
            "Zend destination is absent or ambiguous"
        );
        let (property, path) = candidates
            .into_iter()
            .find(|(property, _)| property.name == name)
            .unwrap();
        let path = path.ok_or_else(|| {
            anyhow::anyhow!("Zend Debugger writes require captured plain locals or array keys")
        })?;
        let expression = path.assignment(value)?;
        self.captured_frames.clear();
        self.captured_handles.clear();
        let assigned = match self.eval_value(&expression) {
            Ok(value) => value,
            Err(error) => {
                self.invalidate_handles();
                return Err(error);
            }
        };
        let assigned = if path.keys.is_empty() {
            assigned
        } else {
            // A structured result reports a changed container without throwing
            // an exception into the debuggee or invoking an application handler.
            let PhpValue::Array(parts) = assigned else {
                self.invalidate_handles();
                anyhow::bail!("Invalid Zend array write response");
            };
            let success = parts
                .iter()
                .find(|(key, _)| *key == PhpValue::Int(0))
                .map(|(_, value)| value);
            let value = parts
                .iter()
                .find(|(key, _)| *key == PhpValue::Int(1))
                .map(|(_, value)| value.clone());
            if success != Some(&PhpValue::Bool(true)) {
                let reason = parts
                    .iter()
                    .find(|(key, _)| *key == PhpValue::Int(2))
                    .and_then(|(_, value)| {
                        if let PhpValue::String(reason) = value {
                            Some(reason.as_str())
                        } else {
                            None
                        }
                    })
                    .filter(|reason| reason.len() <= 1024)
                    .unwrap_or("Captured Zend array destination changed; refresh its variables");
                let reason = reason.to_owned();
                self.invalidate_handles();
                anyhow::bail!(reason);
            }
            if parts.len() != 2 || value.is_none() {
                self.invalidate_handles();
                anyhow::bail!("Invalid Zend array write response");
            }
            value.unwrap()
        };
        // Refresh the captured value/subtree, then retire references at or
        // below that subtree. Their identities must never refer to new values.
        anyhow::ensure!(
            replace_value(&mut self.locals, &path, assigned.clone()).is_some(),
            "Captured Zend destination changed"
        );
        let stale: Vec<_> = self
            .origins
            .iter()
            .filter_map(|(reference, origin)| match origin {
                ContainerOrigin::Array(child) if path.prefix_of(child) => Some(*reference),
                _ => None,
            })
            .collect();
        for reference in stale {
            self.origins.remove(&reference);
            self.handles.remove(&reference);
        }
        let updated = assigned.to_property(&property.name, &path.source());
        self.variable_with_path(updated, Some(path))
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
        fake_engine_scripted(port, script, None, VecDeque::new(), None, 0)
    }
    fn fake_engine_scripted(
        port: u16,
        script: &str,
        recorded: Option<crossbeam_channel::Sender<String>>,
        mut replies: VecDeque<(i32, String)>,
        wire: Option<crossbeam_channel::Sender<(u16, Vec<u8>)>>,
        cancellation_status: i32,
    ) -> std::thread::JoinHandle<Vec<u16>> {
        let script = script.to_string();
        std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let mut seen = Vec::new();
            let mut next_breakpoint = 77;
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
                if let Some(wire) = &wire {
                    wire.send((kind, payload.clone())).unwrap();
                }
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
                        let kind_bits = r.short().unwrap();
                        let lifetime = r.short().unwrap();
                        assert!(kind_bits == 1 || kind_bits == 3);
                        assert_eq!(lifetime, 2);
                        let condition = if kind_bits == 3 {
                            Some(r.string().unwrap())
                        } else {
                            None
                        };
                        assert!(condition.as_ref().is_none_or(|value| !value.is_empty()));
                        let (file, line) = (r.string().unwrap(), r.int().unwrap());
                        assert_eq!(file, script);
                        assert_eq!(line, 4);
                        assert!(r.0.is_empty());
                        let status = if condition.as_deref() == Some("invalid syntax(") {
                            1
                        } else {
                            0
                        };
                        respond(
                            &mut s,
                            kind,
                            id,
                            Writer::default().int(status).int(if status == 0 {
                                next_breakpoint
                            } else {
                                -1
                            }),
                        );
                        if status == 0 {
                            next_breakpoint += 1;
                        }
                    }
                    msg::CANCEL_BREAKPOINT_REQUEST => {
                        assert!(r.int().unwrap() >= 77);
                        respond(&mut s, kind, id, Writer::default().int(cancellation_status));
                    }
                    msg::PAUSE_REQUEST => {
                        s.write_all(
                            &Writer::default()
                                .int(1)
                                .string("native condition diagnostic")
                                .message(msg::DEBUGGER_ERROR_NOTIFICATION),
                        )
                        .unwrap();
                        s.write_all(
                            &Writer::default()
                                .string(&script)
                                .int(4)
                                .int(0)
                                .message(msg::READY_NOTIFICATION),
                        )
                        .unwrap();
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
                                .int(0)
                                .message(msg::READY_NOTIFICATION),
                        )
                        .unwrap();
                    }
                    msg::GET_CALL_STACK_REQUEST => {
                        // Official caller-first fields; captured values belong to
                        // the PREVIOUS layer of the displayed caller frame.
                        let w = Writer::default()
                            .int(3)
                            .string("")
                            .int(0)
                            .string("")
                            .string(&script)
                            .int(0)
                            .string("{main}")
                            .int(1)
                            .string("outer")
                            .string("i:99;")
                            .string(&script)
                            .int(1)
                            .string("")
                            .string(&script)
                            .int(2)
                            .string("middle")
                            .int(1)
                            .string("captured")
                            .string("a:2;")
                            .string(&script)
                            .int(8)
                            .string("")
                            .string(&script)
                            .int(4)
                            .string("add")
                            .int(0);
                        respond(&mut s, kind, id, w);
                    }
                    msg::GET_STACK_VARIABLE_VALUE_REQUEST => {
                        if let Some((status, value)) = replies.pop_front() {
                            respond(
                                &mut s,
                                kind,
                                id,
                                Writer::default().int(status).string(&value),
                            );
                            continue;
                        }
                        assert_eq!(r.int(), Some(1));
                        assert_eq!(r.string().as_deref(), Some("captured"));
                        assert_eq!(r.int(), Some(1));
                        let count = r.int().unwrap();
                        let value = if count == 0 {
                            "a:2:{s:3:\"key\";O:1:\"C\":1;s:4:\"text\";s:5:\"hello\";}"
                        } else {
                            assert_eq!(count, 1);
                            assert_eq!(r.string().as_deref(), Some("key"));
                            "O:1:\"C\":1:{s:7:\"*::prop\";i:7;}"
                        };
                        assert!(r.0.is_empty());
                        respond(&mut s, kind, id, Writer::default().int(0).string(value));
                    }
                    msg::EVAL_REQUEST => {
                        let expr = r.string().unwrap();
                        if let Some(recorded) = &recorded {
                            recorded.send(expr.clone()).unwrap();
                        }
                        if let Some((status, value)) = replies.pop_front() {
                            let as_php = format!("s:{}:\"{}\";", value.len(), value);
                            respond(
                                &mut s,
                                kind,
                                id,
                                Writer::default().int(status).string(&as_php),
                            );
                            continue;
                        }
                        let value = match expr.as_str() {
                            "serialize(get_defined_vars())" => {
                                r#"a:2:{s:1:"a";i:2;s:5:"items";a:1:{i:0;s:1:"x";}}"#
                            }
                            "serialize($a + 1)" => "i:3;",
                            "serialize(($a = (3)))" => "i:3;",
                            value if value.contains("eval(\\base64_decode(") => {
                                "a:2:{i:0;b:1;i:1;i:3;}"
                            }
                            value
                                if value.contains("$matches = array()")
                                    && value.contains("get_defined_vars") =>
                            {
                                r#"a:3:{i:0;s:1:"a";i:1;s:5:"apple";i:2;s:5:"items";}"#
                            }
                            value if value.contains("$matches = array()") => {
                                r#"a:2:{i:0;s:9:"App\Thing";i:1;s:6:"strlen";}"#
                            }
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
                                .int(0)
                                .message(msg::READY_NOTIFICATION),
                        )
                        .unwrap();
                    }
                    msg::STEP_INTO_REQUEST => {
                        // An incomplete READY must remain a visible stop.
                        s.write_all(
                            &Writer::default()
                                .string(&script)
                                .int(6)
                                .message(msg::READY_NOTIFICATION),
                        )
                        .unwrap();
                    }
                    msg::STEP_OUT_REQUEST => {
                        s.write_all(
                            &Writer::default()
                                .int(4)
                                .string(&script)
                                .int(7)
                                .string("native parse diagnostic")
                                .message(msg::PARSING_ERROR_NOTIFICATION),
                        )
                        .unwrap();
                        s.write_all(
                            &Writer::default()
                                .string(&script)
                                .int(7)
                                .int(0)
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

    fn connected_fixture() -> (ZendBackend, std::thread::JoinHandle<Vec<u16>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let engine = fake_engine(listener.local_addr().unwrap().port(), "/fixture/script.php");
        let (stream, _) = listener.accept().unwrap();
        (
            ZendBackend::handshake(stream, PathMapper::default()).unwrap(),
            engine,
        )
    }
    #[test]
    fn captured_outer_values_use_native_owner_layer_and_stay_read_only() {
        let (mut backend, engine, wire) = wire_fixture(0);
        backend.configuration_done().unwrap();
        wait(&mut backend);
        let frames = backend.stack().unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].line, 4); // READY is already one based.
        assert_eq!(frames[1].line, 8); // Caller lines are one based (real engine).
        assert_eq!(frames[2].line, 1);
        let outermost = backend.scopes(frames[2].id).unwrap().remove(0);
        let outermost = backend.variables(outermost.reference).unwrap();
        assert_eq!(
            (outermost[0].name.as_str(), outermost[0].value.as_str()),
            ("$outer", "99")
        );
        let outer = frames[1].id;
        let scope = backend.scopes(outer).unwrap().remove(0);
        assert_eq!(scope.name, "Captured frame values");
        let root = backend.variables(scope.reference).unwrap().remove(0);
        assert_eq!(root.name, "$captured");
        assert_eq!(root.children, 2);
        assert!(root.evaluate_name.is_none());
        assert!(backend.evaluate("1", Some(outer), "watch").is_err());
        assert!(backend.completions(Some(outer), "$cap").is_empty());
        assert!(backend.set_variable(root.reference, "key", "42").is_err());
        let children = backend.variables(root.reference).unwrap();
        assert_eq!(children[0].name, "key");
        assert_eq!(children[1].value, "\"hello\"");
        let object = backend.variables(children[0].reference).unwrap();
        assert_eq!(object[0].name, "*::prop");
        assert_eq!(object[0].value, "7");
        assert!(object[0].evaluate_name.is_none());
        backend.resume(Resume::StepOver).unwrap();
        wait(&mut backend);
        assert!(backend.variables(root.reference).is_err());
        assert!(backend.scopes(outer).is_err());
        backend.resume(Resume::StepInto).unwrap();
        wait(&mut backend);
        let fallback = backend.stack().unwrap();
        assert_eq!(fallback[0].line, 0);
        assert_eq!(
            fallback[0].path.as_deref(),
            Some(Path::new("/fixture/script.php"))
        );
        backend.disconnect(true);
        let requests = engine.join().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|id| **id == msg::GET_STACK_VARIABLE_VALUE_REQUEST)
                .count(),
            2
        );
        assert!(!requests.contains(&msg::EVAL_REQUEST));
        // Requests have exact layer/root/depth/raw path, independently checked
        // by the scripted engine; no selected-frame eval fallback is emitted.
        assert_eq!(
            wire.try_iter()
                .filter(|(id, _)| *id == msg::GET_STACK_VARIABLE_VALUE_REQUEST)
                .count(),
            2
        );
    }

    #[test]
    fn captured_native_failures_never_fall_back_to_frame_evaluation() {
        for reply in [
            (7, "a:2;".to_owned()),
            (0, "a:2:{".to_owned()),
            (0, "O:1:\"C\":2;".to_owned()),
        ] {
            let (mut backend, engine, evals) = scripted_fixture(vec![reply]);
            backend.configuration_done().unwrap();
            wait(&mut backend);
            let frames = backend.stack().unwrap();
            let scope = backend.scopes(frames[1].id).unwrap().remove(0);
            let root = backend.variables(scope.reference).unwrap().remove(0);
            assert!(backend.variables(root.reference).is_err());
            assert!(evals.is_empty());
            backend.disconnect(true);
            let requests = engine.join().unwrap();
            assert_eq!(
                requests
                    .iter()
                    .filter(|kind| **kind == msg::GET_STACK_VARIABLE_VALUE_REQUEST)
                    .count(),
                1
            );
            assert!(!requests.contains(&msg::EVAL_REQUEST));
        }
    }

    fn assignment_statements(expression: &str) -> String {
        let marker = "eval(\\base64_decode('";
        let start = expression.find(marker).unwrap() + marker.len();
        let encoded = &expression[start..start + expression[start..].find('\'').unwrap()];
        String::from_utf8(super::super::dbgp::base64_decode(encoded).unwrap()).unwrap()
    }
    fn scripted_fixture(
        replies: Vec<(i32, String)>,
    ) -> (
        ZendBackend,
        std::thread::JoinHandle<Vec<u16>>,
        crossbeam_channel::Receiver<String>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (send, recorded) = crossbeam_channel::unbounded();
        let engine = fake_engine_scripted(
            listener.local_addr().unwrap().port(),
            "/fixture/script.php",
            Some(send),
            replies.into(),
            None,
            0,
        );
        let (stream, _) = listener.accept().unwrap();
        (
            ZendBackend::handshake(stream, PathMapper::default()).unwrap(),
            engine,
            recorded,
        )
    }
    type WireFixture = (
        ZendBackend,
        std::thread::JoinHandle<Vec<u16>>,
        crossbeam_channel::Receiver<(u16, Vec<u8>)>,
    );
    fn wire_fixture(cancellation_status: i32) -> WireFixture {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (send, wire) = crossbeam_channel::unbounded();
        let engine = fake_engine_scripted(
            listener.local_addr().unwrap().port(),
            "/fixture/script.php",
            None,
            VecDeque::new(),
            Some(send),
            cancellation_status,
        );
        let (stream, _) = listener.accept().unwrap();
        (
            ZendBackend::handshake(stream, PathMapper::default()).unwrap(),
            engine,
            wire,
        )
    }
    #[test]
    fn zend_rejects_unsupported_breakpoint_semantics_before_installation() {
        let (mut backend, engine) = connected_fixture();
        let requests = [
            BreakpointRequest {
                line: 4,
                condition: Some("$a\0bad".into()),
                ..Default::default()
            },
            BreakpointRequest {
                line: 4,
                hit_condition: Some("3".into()),
                ..Default::default()
            },
            BreakpointRequest {
                line: 4,
                log_message: Some("value {$a}".into()),
                ..Default::default()
            },
            BreakpointRequest {
                line: 4,
                log_message: Some(String::new()),
                ..Default::default()
            },
            BreakpointRequest {
                line: usize::MAX,
                ..Default::default()
            },
        ];
        let results = backend.set_breakpoints(Path::new("/fixture/script.php"), &requests);
        assert_eq!(results.len(), requests.len());
        assert!(results.iter().all(|result| !result.verified
            && result
                .message
                .as_deref()
                .unwrap()
                .contains("no breakpoint was installed")));
        assert!(backend
            .set_exception_breakpoints(&["Exception".into()])
            .is_err());
        let result = backend.set_breakpoints(
            Path::new("/fixture/script.php"),
            &[BreakpointRequest {
                line: 4,
                ..Default::default()
            }],
        );
        assert!(result[0].verified);
        backend.disconnect(true);
        let messages = engine.join().unwrap();
        assert_eq!(
            messages
                .iter()
                .filter(|message| **message == msg::ADD_BREAKPOINT_REQUEST)
                .count(),
            1
        );
    }
    #[test]
    fn dap_capabilities_and_errors_match_zend_backend_without_hiding_shared_features() {
        let (mut backend, engine) = connected_fixture();
        let mut sources = Vec::new();
        let capabilities = super::super::bridge::handle(
            "initialize",
            &serde_json::json!({}),
            &mut backend,
            "Zend",
            &mut sources,
        )
        .unwrap();
        for name in [
            "supportsHitConditionalBreakpoints",
            "supportsLogPoints",
            "supportsFunctionBreakpoints",
            "supportsExceptionInfoRequest",
        ] {
            assert_eq!(capabilities[name], false, "{name}");
        }
        assert_eq!(capabilities["supportsEvaluateForHovers"], true);
        assert_eq!(capabilities["supportsSetVariable"], true);
        assert_eq!(capabilities["supportsCompletionsRequest"], true);
        assert_eq!(capabilities["supportsConditionalBreakpoints"], true);
        assert!(super::super::bridge::handle(
            "evaluate",
            &serde_json::json!({"expression":"$a", "frameId":2}),
            &mut backend,
            "Zend",
            &mut sources
        )
        .is_err());
        assert!(super::super::bridge::handle(
            "evaluate",
            &serde_json::json!({"expression":"$a", "frameId":"bad"}),
            &mut backend,
            "Zend",
            &mut sources
        )
        .is_err());
        let completion = super::super::bridge::handle(
            "completions",
            &serde_json::json!({"text":"$a"}),
            &mut backend,
            "Zend",
            &mut sources,
        )
        .unwrap();
        assert!(completion["targets"].as_array().unwrap().is_empty());
        backend.disconnect(true);
        assert!(!engine.join().unwrap().contains(&msg::EVAL_REQUEST));
    }
    #[test]
    fn zend_local_writes_use_captured_scope_once_and_stale_or_other_frames_never_evaluate() {
        let (mut backend, engine) = connected_fixture();
        backend.configuration_done().unwrap();
        wait(&mut backend);
        assert!(backend.scopes(i64::MAX).is_err());
        assert!(backend.evaluate("$a", Some(2), "repl").is_err());
        let root = backend.scopes(1).unwrap()[0].reference;
        let variables = backend.variables(root).unwrap();
        let nested = variables
            .iter()
            .find(|variable| variable.name == "$items")
            .unwrap()
            .reference;
        assert_eq!(
            backend.variables(nested).unwrap()[0]
                .evaluate_name
                .as_deref(),
            Some("$items[0]")
        );
        assert_eq!(backend.set_variable(nested, "0", "3").unwrap().value, "3");
        assert_eq!(backend.variables(nested).unwrap()[0].value, "3");
        assert!(backend.set_variable(root, "$not_captured", "3").is_err());
        assert!(backend.variables(i64::MIN).is_err());
        assert_eq!(backend.set_variable(root, "$a", "3").unwrap().value, "3");
        assert_eq!(
            backend
                .variables(root)
                .unwrap()
                .iter()
                .find(|variable| variable.name == "$a")
                .unwrap()
                .value,
            "3"
        );
        backend.resume(Resume::StepOver).unwrap();
        wait(&mut backend);
        assert!(backend.set_variable(root, "$a", "3").is_err());
        let next_frame = backend.stack().unwrap()[0].id;
        assert!(next_frame > 1);
        assert!(backend.evaluate("$a", Some(1), "repl").is_err());
        let next = backend.scopes(next_frame).unwrap()[0].reference;
        assert!(next > root);
        assert!(backend.variables(root).is_err());
        backend.disconnect(true);
        let messages = engine.join().unwrap();
        assert_eq!(
            messages
                .iter()
                .filter(|message| **message == msg::EVAL_REQUEST)
                .count(),
            4
        );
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

    /// The session-started message carries the request query; the IDE reads
    /// the `debug_session_id` / `original_url` its web trigger put there.
    #[test]
    fn handshake_reads_the_web_trigger_from_the_session_query() {
        let listener = ZendListener::bind(0, true).unwrap();
        let port = listener.port();
        let trigger = zend_web::ZendTrigger::new("127.0.0.1", port)
            .unwrap()
            .with_session("4711")
            .with_original_url("http://app.test/index.php?a=1");
        let query = trigger.query();
        // Bounded peer: every socket operation times out and the thread
        // reports through a channel, so a protocol mismatch fails the test
        // instead of hanging it.
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        let engine = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            let start = Writer::default()
                .string("/srv/app/index.php")
                .string("/srv/app/index.php")
                .string(&query)
                .string("")
                .int(PROTOCOL_ID)
                .message(msg::SESSION_STARTED_NOTIFICATION);
            s.write_all(&start).unwrap();
            let (kind, payload) = read_message(&mut s).unwrap();
            assert_eq!(kind, msg::SET_PROTOCOL_REQUEST);
            let id = Reader::new(&payload).int().unwrap();
            let body = Writer::default().int(id).int(PROTOCOL_ID);
            s.write_all(&body.message(kind + msg::RESPONSE_OFFSET))
                .unwrap();
            // The IDE's disconnect sends CLOSE_SESSION (or the read times out).
            let closing = read_message(&mut s).map(|(kind, _)| kind).ok();
            let _ = done_tx.send(closing);
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            if let Some(s) = listener.try_accept() {
                break s;
            }
            assert!(Instant::now() < deadline, "the fake engine never connected");
            std::thread::sleep(Duration::from_millis(10));
        };
        let mut backend = ZendBackend::handshake(stream, PathMapper::default()).unwrap();
        assert_eq!(backend.script, "/srv/app/index.php");
        assert_eq!(backend.session_id(), Some("4711"));
        assert_eq!(
            backend.request.original_url.as_deref(),
            Some("http://app.test/index.php?a=1")
        );
        assert_eq!(backend.request.port, Some(port));
        assert!(backend.request.stop_at_first_line);
        backend.disconnect(true);
        assert_eq!(
            done_rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            Some(msg::CLOSE_SESSION_NOTIFICATION)
        );
        engine.join().unwrap();
    }

    /// The layout captured from Zend Debugger 9.2.0 (PHP 7.2): a leading
    /// integer, then file, URI, query and options.
    #[test]
    fn session_started_reads_the_real_engine_layout() {
        let real = Writer::default()
            .int(2004102501)
            .string("/srv/app/calc.php")
            .string("/calc.php")
            .string("debug_session_id=4713&debug_coverage=0")
            .string("&original_url=http://app.test/calc.php?a=1&b=2")
            .0;
        let (file, uri, query, options) = session_started_fields(&real);
        assert_eq!(file, "/srv/app/calc.php");
        assert_eq!(uri, "/calc.php");
        assert_eq!(query, "debug_session_id=4713&debug_coverage=0");
        assert_eq!(options, "&original_url=http://app.test/calc.php?a=1&b=2");
        // PDT layout (no leading integer) still reads the same fields.
        let pdt = Writer::default()
            .string("/srv/app/calc.php")
            .string("/srv/app/calc.php")
            .string("start_debug=1&debug_session_id=9")
            .string("")
            .int(PROTOCOL_ID)
            .0;
        let (_, uri, query, _) = session_started_fields(&pdt);
        assert_eq!(uri, "/srv/app/calc.php");
        assert_eq!(query, "start_debug=1&debug_session_id=9");
    }

    #[test]
    fn zend_completions_use_current_frame_prefix_and_multiline_dap_position() {
        let (mut backend, engine) = connected_fixture();
        assert!(backend.completions(None, "$a").is_empty());
        backend.configuration_done().unwrap();
        wait(&mut backend);
        assert_eq!(backend.completions(Some(1), "$a"), ["$apple"]);
        assert_eq!(backend.completions(Some(1), "\\App"), ["\\App\\Thing"]);
        assert!(backend.completions(Some(2), "$a").is_empty());
        assert!(backend.completions(Some(1), "$a'); malicious()").is_empty());
        assert!(backend.completions(Some(1), &"a".repeat(513)).is_empty());
        let mut sources = Vec::new();
        let response = super::super::bridge::handle(
            "completions",
            &serde_json::json!({
                "text": "ignored();\n$aTrailing", "line": 2, "column": 3, "frameId": 1,
            }),
            &mut backend,
            "Zend",
            &mut sources,
        )
        .unwrap();
        assert_eq!(response["targets"][0]["label"], "$apple");
        backend
            .queued
            .push_back((msg::READY_NOTIFICATION, Vec::new()));
        assert!(backend.completions(Some(1), "$a").is_empty());
        backend.disconnect(true);
        let requests = engine.join().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|kind| **kind == msg::EVAL_REQUEST)
                .count(),
            3
        );
    }

    #[test]
    fn zend_array_writes_keep_typed_keys_evaluate_rhs_once_and_refresh_subtrees() {
        let key = "a'\\b";
        let locals = format!("a:2:{{s:5:\"items\";a:1:{{s:{}:\"{}\";a:1:{{i:-2;i:7;}}}}s:3:\"box\";O:8:\"stdClass\":1:{{s:5:\"child\";a:1:{{i:0;i:1;}}}}}}", key.len(), key);
        let replacement = "a:1:{s:3:\"new\";a:1:{i:0;i:11;}}".to_owned();
        let (mut backend, engine, expressions) = scripted_fixture(vec![
            (0, locals.clone()),
            (0, "a:2:{i:0;b:1;i:1;i:9;}".into()),
            (
                0,
                "O:8:\"stdClass\":1:{s:5:\"child\";a:1:{i:0;i:1;}}".into(),
            ),
            (0, locals),
            (0, replacement),
        ]);
        backend.configuration_done().unwrap();
        wait(&mut backend);
        let root = backend.scopes(1).unwrap()[0].reference;
        let object_reference = backend
            .variables(root)
            .unwrap()
            .into_iter()
            .find(|v| v.name == "$box")
            .unwrap()
            .reference;
        let object_array = backend.variables(object_reference).unwrap()[0].reference;
        assert!(backend
            .set_variable(object_array, "0", "unexpected()")
            .is_err());
        let items = backend
            .variables(root)
            .unwrap()
            .into_iter()
            .find(|v| v.name == "$items")
            .unwrap()
            .reference;
        let nested = backend.variables(items).unwrap()[0].reference;
        assert_eq!(backend.variables(nested).unwrap()[0].name, "-2");
        assert!(backend
            .set_variable(nested, "-2", &"1".repeat(64 * 1024 + 1))
            .is_err());
        assert_eq!(
            backend
                .set_variable(nested, "-2", "$count++")
                .unwrap()
                .value,
            "9"
        );
        assert_eq!(backend.variables(nested).unwrap()[0].value, "9");
        let object = backend
            .evaluate("$box", Some(1), "watch")
            .unwrap()
            .reference;
        let readonly_array = backend.variables(object).unwrap()[0].reference;
        assert!(backend
            .set_variable(readonly_array, "0", "unexpected()")
            .is_err());
        assert!(backend
            .set_variable(root, "$items", "unexpected()")
            .is_err());
        let root = backend.scopes(1).unwrap()[0].reference;
        let old_items = backend
            .variables(root)
            .unwrap()
            .into_iter()
            .find(|v| v.name == "$items")
            .unwrap()
            .reference;
        let assigned = backend
            .set_variable(root, "$items", "array('new' => array(11))")
            .unwrap();
        assert!(backend.variables(old_items).is_err());
        let fresh = backend.variables(assigned.reference).unwrap();
        assert_eq!(fresh[0].name, "new");
        assert_eq!(
            backend.variables(fresh[0].reference).unwrap()[0].value,
            "11"
        );
        backend.resume(Resume::StepOver).unwrap();
        wait(&mut backend);
        assert!(backend
            .set_variable(fresh[0].reference, "0", "unexpected()")
            .is_err());
        backend.disconnect(true);
        engine.join().unwrap();
        let expressions: Vec<_> = expressions.try_iter().collect();
        assert_eq!(expressions.len(), 5);
        let nested_write = assignment_statements(&expressions[1]);
        assert_eq!(nested_write.matches("$count++").count(), 1);
        assert!(nested_write.contains("\\is_array($items)"));
        assert!(nested_write.contains("\\array_key_exists(-2,"));
        assert!(!nested_write.contains("use (&$items)"));
        assert!(
            nested_write.find(" = ($count++);").unwrap()
                < nested_write.rfind("\\is_array($items)").unwrap()
        );
        assert!(expressions
            .iter()
            .all(|expression| !expression.contains("unexpected()")));
    }

    #[test]
    fn changed_array_container_error_retires_writable_provenance() {
        let (mut backend, engine, expressions) = scripted_fixture(vec![
            (0, "a:1:{s:5:\"items\";a:1:{i:0;i:1;}}".into()),
            (0, "a:2:{i:0;b:0;i:1;N;}".into()),
        ]);
        backend.configuration_done().unwrap();
        wait(&mut backend);
        let root = backend.scopes(1).unwrap()[0].reference;
        let items = backend.variables(root).unwrap()[0].reference;
        assert!(backend
            .set_variable(items, "0", "change_container_once()")
            .is_err());
        assert!(backend.set_variable(items, "0", "must_not_run()").is_err());
        backend.disconnect(true);
        engine.join().unwrap();
        let expressions: Vec<_> = expressions.try_iter().collect();
        assert_eq!(expressions.len(), 2);
        let code = assignment_statements(&expressions[1]);
        assert_eq!(code.matches("change_container_once()").count(), 1);
        assert!(code.contains("return array(false, null)"));
        assert!(expressions
            .iter()
            .all(|expression| !expression.contains("must_not_run")));
    }

    #[test]
    fn serialized_capture_rejects_trailing_invalid_or_unbounded_key_data() {
        assert!(unserialize("i:1;trailing").is_none());
        let depth = format!("{}i:1;{}", "a:1:{i:0;".repeat(65), "}".repeat(65));
        assert!(unserialize(&depth).is_none());
        let mut parser = Unserializer {
            bytes: b"s:1:\"\xff\";",
            at: 0,
            remaining: 100,
            depth: 0,
        };
        assert!(parser.value().is_none());
    }
    #[test]
    fn typed_array_paths_escape_binary_and_quoted_keys_without_expression_parsing() {
        let key = ArrayKey::String("a'\\b\0tail".into());
        assert!(!key.source().contains('\0'));
        assert!(key.source().starts_with("\\base64_decode("));
        let path = ArrayPath {
            root: "$items".into(),
            keys: vec![key, ArrayKey::Integer(-7)],
        };
        let expression = path.assignment("side_effect_once()").unwrap();
        let code = assignment_statements(&expression);
        assert_eq!(code.matches("side_effect_once()").count(), 1);
        assert!(!code.contains("use (&$items)"));
        assert!(code.contains("\\array_key_exists(-7,"));
    }
    #[test]
    fn zend_completion_response_is_bounded_even_if_engine_ignores_its_limit() {
        let values = (0..240)
            .map(|i| {
                let name = format!("prefix_{i}");
                format!("i:{i};s:{}:\"{name}\";", name.len())
            })
            .collect::<String>();
        let (mut backend, engine, expressions) =
            scripted_fixture(vec![(0, format!("a:240:{{{values}}}"))]);
        backend.configuration_done().unwrap();
        wait(&mut backend);
        let candidates = backend.completions(Some(1), "prefix_");
        assert_eq!(candidates.len(), 200);
        assert!(candidates
            .iter()
            .all(|candidate| candidate.starts_with("prefix_")));
        backend.disconnect(true);
        engine.join().unwrap();
        let expressions: Vec<_> = expressions.try_iter().collect();
        assert_eq!(expressions.len(), 1);
        assert!(expressions[0].contains("count($matches) >= 200"));
    }
    #[test]
    fn zend_transport_uses_statement_scope_for_unset_and_rebound_array_roots() {
        for (rhs, response, success) in [
            (
                "eval('unset($items); return 9;')",
                "a:2:{i:0;b:0;i:1;N;}",
                false,
            ),
            (
                "eval('$items =& $other; return 9;')",
                "a:2:{i:0;b:1;i:1;i:9;}",
                true,
            ),
        ] {
            let (mut backend, engine, expressions) = scripted_fixture(vec![
                (0, "a:1:{s:5:\"items\";a:1:{s:1:\"k\";i:1;}}".into()),
                (0, response.into()),
            ]);
            backend.configuration_done().unwrap();
            wait(&mut backend);
            let root = backend.scopes(1).unwrap()[0].reference;
            let items = backend.variables(root).unwrap()[0].reference;
            assert_eq!(backend.set_variable(items, "k", rhs).is_ok(), success);
            backend.disconnect(true);
            engine.join().unwrap();
            let requests: Vec<_> = expressions.try_iter().collect();
            assert_eq!(requests.len(), 2);
            let code = assignment_statements(&requests[1]);
            let rhs_end = code.find(&format!(" = ({rhs});")).unwrap();
            assert!(code.rfind("\\is_array($items)").unwrap() > rhs_end);
            assert!(!code.contains("use (&$items)"));
            assert!(code.contains("finally { unset("));
        }
    }

    /// Executes only this generated debugger expression, with PHP configuration
    /// disabled and no project files. Deferred to the final verification stage.
    #[test]
    #[ignore = "requires real PHP CLI; deferred generated-expression semantics verification"]
    fn generated_zend_array_assignment_looks_up_live_php_bindings_and_cleans_scratch() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let php = which::which("php").expect("PHP CLI required for this explicit external fixture");
        let path = ArrayPath {
            root: "$items".into(),
            keys: vec![ArrayKey::String("k".into())],
        };
        let scratch = "$__rustphp_zend_fixture_value";
        let scratch_name = scratch.trim_start_matches('$');
        let cases = [
            (
                "unset",
                "",
                "eval('$count++; unset($items); return 9;')",
                "",
            ),
            (
                "rebind",
                "",
                "eval('$count++; $items =& $other; return 9;')",
                "",
            ),
            (
                "recreate",
                "",
                "eval('$count++; unset($items); $items = array(\"k\" => 20); return 9;')",
                "",
            ),
            (
                "scalar",
                "$other = 42;",
                "eval('$count++; $items =& $other; return 9;')",
                "",
            ),
            (
                "object",
                "$other = new ZendArrayAccessProbe;",
                "eval('$count++; $items =& $other; return 9;')",
                "",
            ),
            ("missing", "unset($items['k']);", "++$count", ""),
            (
                "collision",
                "$existing = array('kept' => 77); $__rustphp_zend_fixture_value =& $existing;",
                "++$count",
                "$existing['kept'] = 88;",
            ),
            (
                "null_collision",
                "$__rustphp_zend_fixture_value = null;",
                "++$count",
                "",
            ),
            (
                "throw",
                "",
                "eval('$count++; throw new \\Exception(\"fixture\");')",
                "",
            ),
        ];
        let mut script = String::from(
            r#"<?php
class ZendArrayAccessProbe implements ArrayAccess {
    public $touches = 0;
    #[\ReturnTypeWillChange]
    public function offsetExists($offset) { $this->touches++; return true; }
    #[\ReturnTypeWillChange]
    public function offsetGet($offset) { $this->touches++; return 1; }
    #[\ReturnTypeWillChange]
    public function offsetSet($offset, $value) { $this->touches++; }
    #[\ReturnTypeWillChange]
    public function offsetUnset($offset) { $this->touches++; }
}
"#,
        );
        for (name, setup, rhs, after) in cases {
            let expression = path.assignment_using(rhs, scratch);
            script.push_str(&format!("function zend_case_{name}() {{ $items = array('k' => 1); $original =& $items; $other = array('k' => 2); $count = 0; $caught = false; {setup} try {{ $response = {expression}; }} catch (\\Exception $error) {{ $caught = true; $response = null; }} {after} return array('result' => $response, 'items_exists' => \\array_key_exists('items', \\get_defined_vars()), 'items' => isset($items) ? $items : null, 'original' => $original, 'other' => $other, 'count' => $count, 'caught' => $caught, 'scratch_exists' => \\array_key_exists('{scratch_name}', \\get_defined_vars()), 'scratch' => isset({scratch}) ? {scratch} : null); }}\n"));
        }
        script.push_str("echo json_encode(array(");
        for (name, _, _, _) in cases {
            script.push_str(&format!("'{name}' => zend_case_{name}(),"));
        }
        script.push_str("));");
        struct OwnedPhp(Option<std::process::Child>);
        impl Drop for OwnedPhp {
            fn drop(&mut self) {
                if let Some(child) = &mut self.0 {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let mut child = OwnedPhp(Some(
            Command::new(php)
                .args(["-n", "-d", "display_errors=stderr"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        ));
        child
            .0
            .as_mut()
            .unwrap()
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.0.as_mut().unwrap().try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "generated PHP fixture timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.0.take().unwrap().wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                panic!(
                    "{error}: stdout={} stderr={}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            });
        assert_eq!(result["unset"]["result"][0], false);
        assert_eq!(result["unset"]["items_exists"], false);
        assert_eq!(result["unset"]["original"]["k"], 1);
        for name in ["rebind", "recreate"] {
            assert_eq!(result[name]["result"], serde_json::json!([true, 9]));
            assert_eq!(result[name]["items"]["k"], 9);
            assert_eq!(result[name]["original"]["k"], 1);
        }
        assert_eq!(result["rebind"]["other"]["k"], 9);
        assert_eq!(result["scalar"]["result"][0], false);
        assert_eq!(result["scalar"]["items"], 42);
        assert_eq!(result["scalar"]["original"]["k"], 1);
        assert_eq!(result["object"]["result"][0], false);
        assert_eq!(result["object"]["other"]["touches"], 0);
        assert_eq!(result["missing"]["result"][0], false);
        assert_eq!(result["missing"]["count"], 0);
        for name in ["collision", "null_collision"] {
            assert_eq!(result[name]["result"][0], false);
            assert_eq!(result[name]["count"], 0);
            assert_eq!(result[name]["scratch_exists"], true);
        }
        assert_eq!(result["collision"]["scratch"]["kept"], 88);
        assert_eq!(result["null_collision"]["scratch"], serde_json::Value::Null);
        assert_eq!(result["throw"]["caught"], true);
        for name in ["unset", "rebind", "recreate", "scalar", "object", "throw"] {
            assert_eq!(result[name]["count"], 1);
            assert_eq!(result[name]["scratch_exists"], false);
        }
    }
    #[test]
    fn native_conditions_use_pdt_wire_once_and_replace_only_acknowledged_breakpoints() {
        let (mut backend, engine, wire) = wire_fixture(0);
        let path = Path::new("/fixture/script.php");
        let condition = "$seen++ > 1";
        let installed = backend.set_breakpoints(
            path,
            &[BreakpointRequest {
                line: 4,
                condition: Some(condition.into()),
                ..Default::default()
            }],
        );
        assert!(installed[0].verified);
        assert_eq!(installed[0].id, 77);
        let replaced = backend.set_breakpoints(
            path,
            &[BreakpointRequest {
                line: 4,
                ..Default::default()
            }],
        );
        assert!(replaced[0].verified);
        assert_eq!(replaced[0].id, 78);
        backend.set_breakpoints(path, &[]);
        backend.disconnect(true);
        engine.join().unwrap();
        let wire: Vec<_> = wire.try_iter().collect();
        let requests: Vec<_> = wire
            .iter()
            .filter(|(kind, _)| {
                matches!(
                    *kind,
                    msg::ADD_BREAKPOINT_REQUEST | msg::CANCEL_BREAKPOINT_REQUEST
                )
            })
            .collect();
        assert_eq!(
            requests.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            [21, 22, 21, 22]
        );
        let mut first = Reader::new(&requests[0].1);
        assert!(first.int().unwrap() > 0);
        assert_eq!(first.short(), Some(3));
        assert_eq!(first.short(), Some(2));
        assert_eq!(first.string().as_deref(), Some(condition));
        assert_eq!(first.string().as_deref(), Some("/fixture/script.php"));
        assert_eq!(first.int(), Some(4));
        assert!(first.0.is_empty());
        let mut plain = Reader::new(&requests[2].1);
        plain.int();
        assert_eq!(plain.short(), Some(1));
        assert_eq!(plain.short(), Some(2));
        assert_eq!(plain.string().as_deref(), Some("/fixture/script.php"));
        assert_eq!(plain.int(), Some(4));
        assert!(plain.0.is_empty());
        assert!(wire
            .iter()
            .all(|(kind, _)| *kind != msg::EVAL_REQUEST && *kind != msg::GO_REQUEST));
    }

    #[test]
    fn native_condition_replacement_does_not_hide_failed_cancellation_or_engine_rejection() {
        let (mut backend, engine, wire) = wire_fixture(1);
        let path = Path::new("/fixture/script.php");
        assert!(
            backend.set_breakpoints(
                path,
                &[BreakpointRequest {
                    line: 4,
                    condition: Some("$a > 1".into()),
                    ..Default::default()
                }]
            )[0]
            .verified
        );
        let replacement = backend.set_breakpoints(
            path,
            &[BreakpointRequest {
                line: 4,
                condition: Some("$a > 2".into()),
                ..Default::default()
            }],
        );
        assert!(!replacement[0].verified);
        assert!(replacement[0]
            .message
            .as_deref()
            .unwrap()
            .contains("did not confirm removal"));
        assert_eq!(backend.breakpoints[path], [77]);
        backend.disconnect(true);
        engine.join().unwrap();
        assert_eq!(
            wire.try_iter()
                .filter(|(kind, _)| *kind == msg::ADD_BREAKPOINT_REQUEST)
                .count(),
            1
        );
        let (mut backend, engine, wire) = wire_fixture(0);
        let rejected = backend.set_breakpoints(
            path,
            &[BreakpointRequest {
                line: 4,
                condition: Some("invalid syntax(".into()),
                ..Default::default()
            }],
        );
        assert!(!rejected[0].verified);
        assert_eq!(rejected[0].id, 0);
        backend.disconnect(true);
        engine.join().unwrap();
        assert_eq!(
            wire.try_iter()
                .filter(|(kind, _)| *kind == msg::ADD_BREAKPOINT_REQUEST)
                .count(),
            1
        );
    }

    #[test]
    fn native_conditions_preserve_step_pause_errors_and_malformed_ready_without_auto_continue() {
        let (mut backend, engine, wire) = wire_fixture(0);
        backend.set_breakpoints(
            Path::new("/fixture/script.php"),
            &[BreakpointRequest {
                line: 4,
                condition: Some("$a > 1".into()),
                ..Default::default()
            }],
        );
        backend.configuration_done().unwrap();
        let initial = wait(&mut backend);
        assert!(initial.iter().any(|event| matches!(event, BackendEvent::Stopped { reason, description: Some(location), .. } if reason == "breakpoint" && location == "/fixture/script.php:4")));
        backend.resume(Resume::StepOver).unwrap();
        assert!(wait(&mut backend).iter().any(
            |event| matches!(event, BackendEvent::Stopped { reason, .. } if reason == "step")
        ));
        backend.pause().unwrap();
        let paused = wait(&mut backend);
        assert!(paused.iter().any(
            |event| matches!(event, BackendEvent::Stopped { reason, .. } if reason == "pause")
        ));
        assert!(paused.iter().any(|event| matches!(event, BackendEvent::Output { category, text } if category == "stderr" && text.contains("native condition diagnostic"))));
        backend.resume(Resume::StepInto).unwrap();
        assert!(wait(&mut backend).iter().any(|event| matches!(event, BackendEvent::Stopped { reason, description: Some(description), .. } if reason == "step" && description.contains("malformed"))));
        backend.resume(Resume::StepOut).unwrap();
        let parsing = wait(&mut backend);
        assert!(parsing.iter().any(
            |event| matches!(event, BackendEvent::Stopped { reason, .. } if reason == "step")
        ));
        assert!(parsing.iter().any(|event| matches!(event, BackendEvent::Output { category, text } if category == "stderr" && text.contains("native parse diagnostic"))));
        backend.disconnect(true);
        engine.join().unwrap();
        let wire: Vec<_> = wire.try_iter().collect();
        assert!(wire
            .iter()
            .all(|(kind, _)| *kind != msg::GO_REQUEST && *kind != msg::EVAL_REQUEST));
    }
}
