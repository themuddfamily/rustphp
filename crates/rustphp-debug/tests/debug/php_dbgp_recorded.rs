//! Recorded DBGp sessions of a real Xdebug engine, replayed without PHP.
//!
//! `fixtures/dbgp/*.jsonl` holds the packets of one session between the
//! native `DbgpBackend` and Xdebug: the engine's `init`, every IDE command
//! (transaction ids removed) with the engine packets it produced, and the
//! observations the scenario made. The replay test serves those packets from
//! a loopback fake engine and checks that the backend sends only recorded
//! commands and observes the same stops, frames, variables and values.
//!
//! Re-record (needs PHP with Xdebug 3) after changing the scenario or the
//! backend's command sequence:
//!
//! ```text
//! RUSTPHP_RECORD_DBGP=1 cargo test -p rustphp-debug --test debug php_dbgp_recorded::record
//! ```

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustphp_debug::php::backend::{BackendEvent, BreakpointRequest, Resume};
use rustphp_debug::php::connection::DbgpConnection;
use rustphp_debug::php::launch::{
    debug_environment, xdebug_available, xdebug_extension_to_load, DebuggerKind,
};
use rustphp_debug::php::{DbgpBackend, DbgpOptions, DebugBackend, PathMapper, XdebugListener};
use serde_json::{json, Value};

const FIXTURE: &str = "tests/fixtures/dbgp/xdebug3-breakpoints-steps-eval.jsonl";
const ROOT: &str = "{ROOT}";
const SCRIPT: &str = "<?php
class Cart {
    public array $items = ['apple' => 2, 'pear' => 3];
    public function total(int $price): int {
        $sum = 0;
        foreach ($this->items as $name => $count) {
            $sum += $count * $price;
        }
        return $sum;
    }
}
function doubled($input) {
    $answer = $input * 2;
    return $answer;
}
$cart = new Cart();
$value = doubled(21);
$total = $cart->total($value);
echo \"total=$total\\n\";
";

fn wait_stop(backend: &mut DbgpBackend) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        for event in backend.poll_events(Duration::from_millis(50)) {
            match event {
                BackendEvent::Stopped { reason, .. } => return reason,
                BackendEvent::Terminated => return "terminated".into(),
                _ => {}
            }
        }
    }
    panic!("no stop within 10 seconds");
}

fn bp(line: usize) -> BreakpointRequest {
    BreakpointRequest {
        line,
        ..Default::default()
    }
}

/// The debugging scenario; returns what it observed (paths relative to the script dir).
fn scenario(backend: &mut DbgpBackend, script: &Path) -> Vec<String> {
    let mut seen = Vec::new();
    let dir = script.parent().unwrap();
    let frame = |f: &rustphp_debug::php::backend::FrameInfo| {
        let path = f
            .path
            .as_deref()
            .and_then(|p| p.strip_prefix(dir).ok())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!("{}@{path}:{}", f.name, f.line)
    };
    let set = backend.set_breakpoints(script, &[bp(13)]);
    seen.push(format!("breakpoint 13 verified={}", set[0].verified));
    backend.configuration_done().unwrap();
    seen.push(format!("stop {}", wait_stop(backend)));
    let frames = backend.stack().unwrap();
    seen.push(format!(
        "stack {}",
        frames.iter().map(frame).collect::<Vec<_>>().join(" < ")
    ));
    let locals = backend.scopes(frames[0].id).unwrap();
    seen.push(format!(
        "scopes {}",
        locals
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(",")
    ));
    let mut variables: Vec<String> = backend
        .variables(locals[0].reference)
        .unwrap()
        .into_iter()
        .map(|v| format!("{}={}:{}", v.name, v.value, v.kind))
        .collect();
    variables.sort();
    seen.push(format!("locals {}", variables.join(" ")));
    let value = backend
        .evaluate("$input * 3", Some(frames[0].id), "watch")
        .unwrap();
    seen.push(format!(
        "eval $input * 3 = {} ({})",
        value.value, value.kind
    ));

    backend.resume(Resume::StepOver).unwrap();
    seen.push(format!("stop {}", wait_stop(backend)));
    let frames = backend.stack().unwrap();
    seen.push(format!("top {}", frame(&frames[0])));
    let locals = backend.scopes(frames[0].id).unwrap();
    let answer = backend
        .variables(locals[0].reference)
        .unwrap()
        .into_iter()
        .find(|v| v.name == "$answer")
        .map(|v| v.value);
    seen.push(format!("$answer = {answer:?}"));

    backend.resume(Resume::StepOut).unwrap();
    seen.push(format!("stop {}", wait_stop(backend)));
    seen.push(format!("top {}", frame(&backend.stack().unwrap()[0])));

    let set = backend.set_breakpoints(script, &[bp(7)]);
    seen.push(format!("breakpoint 7 verified={}", set[0].verified));
    backend.resume(Resume::Continue).unwrap();
    seen.push(format!("stop {}", wait_stop(backend)));
    let frames = backend.stack().unwrap();
    seen.push(format!("top {}", frame(&frames[0])));
    let locals = backend.scopes(frames[0].id).unwrap();
    let variables = backend.variables(locals[0].reference).unwrap();
    let this = variables
        .iter()
        .find(|v| v.name == "$this")
        .expect("$this in Cart::total");
    seen.push(format!("$this {} children={}", this.kind, this.children));
    let mut members: Vec<String> = backend
        .variables(this.reference)
        .unwrap()
        .into_iter()
        .map(|v| format!("{}:{}:{}", v.name, v.kind, v.children))
        .collect();
    members.sort();
    seen.push(format!("$this members {}", members.join(" ")));
    let items = backend
        .evaluate("$this->items['pear']", Some(frames[0].id), "watch")
        .unwrap();
    seen.push(format!("eval items[pear] = {}", items.value));

    backend.set_breakpoints(script, &[]);
    backend.resume(Resume::Continue).unwrap();
    // Xdebug 3.5 may still break once at a breakpoint removed while stopped
    // on it inside a loop: record such stops and continue to the end.
    for _ in 0..4 {
        let reason = wait_stop(backend);
        if reason == "terminated" {
            break;
        }
        seen.push(format!(
            "stop {reason} after removal at {}",
            frame(&backend.stack().unwrap()[0])
        ));
        backend.resume(Resume::Continue).unwrap();
    }
    seen.push("terminated".into());
    seen
}

// --- DBGp framing ---------------------------------------------------------

/// Engine → IDE: `<length>\0<xml>\0`; returns the XML.
fn read_engine_packet(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Option<String> {
    loop {
        if let Some(nul) = buffer.iter().position(|&b| b == 0) {
            let length: usize = std::str::from_utf8(&buffer[..nul]).ok()?.parse().ok()?;
            if buffer.len() > nul + length + 1 {
                let xml = String::from_utf8_lossy(&buffer[nul + 1..nul + 1 + length]).into_owned();
                buffer.drain(..nul + length + 2);
                return Some(xml);
            }
        }
        let mut chunk = [0u8; 65536];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    }
}

/// IDE → engine: `command -i N args\0`.
fn read_ide_command(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Option<String> {
    loop {
        if let Some(nul) = buffer.iter().position(|&b| b == 0) {
            let command = String::from_utf8_lossy(&buffer[..nul]).into_owned();
            buffer.drain(..=nul);
            return Some(command);
        }
        let mut chunk = [0u8; 65536];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    }
}

fn write_engine_packet(stream: &mut TcpStream, xml: &str) {
    let body = format!("<?xml version=\"1.0\" encoding=\"iso-8859-1\"?>\n{xml}");
    let _ = stream.write_all(format!("{}\0{body}\0", body.len()).as_bytes());
}

/// `(transaction id, command without -i)`.
fn split_tid(command: &str) -> (String, String) {
    let mut words = command.split(' ').peekable();
    let mut out = Vec::new();
    let mut tid = String::new();
    while let Some(word) = words.next() {
        if word == "-i" {
            tid = words.next().unwrap_or_default().to_string();
        } else {
            out.push(word);
        }
    }
    (tid, out.join(" "))
}

fn strip_xml_declaration(xml: &str) -> &str {
    match xml.strip_prefix("<?xml") {
        Some(rest) => rest.split_once("?>").map_or(xml, |(_, r)| r.trim_start()),
        None => xml,
    }
}

fn with_tid(xml: &str, tid: &str) -> String {
    match xml.find("transaction_id=\"") {
        Some(start) => {
            let value = start + "transaction_id=\"".len();
            let end = value + xml[value..].find('"').unwrap_or(0);
            format!("{}{tid}{}", &xml[..value], &xml[end..])
        }
        None => xml.to_string(),
    }
}

// --- replay -----------------------------------------------------------------

struct Recording {
    init: String,
    /// Normalized command → queued engine packets for each use.
    exchanges: HashMap<String, VecDeque<Vec<String>>>,
    observations: Vec<String>,
}

fn load_recording(root_uri: &str, root_path: &str) -> Recording {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let fill = |s: &str| {
        s.replace(&format!("file://{ROOT}"), root_uri)
            .replace(ROOT, root_path)
    };
    let mut recording = Recording {
        init: String::new(),
        exchanges: HashMap::new(),
        observations: Vec::new(),
    };
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let record: Value = serde_json::from_str(line).unwrap();
        if let Some(init) = record["init"].as_str() {
            recording.init = fill(init);
        } else if let Some(command) = record["command"].as_str() {
            let packets = record["engine"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| fill(p.as_str().unwrap()))
                .collect();
            recording
                .exchanges
                .entry(fill(command))
                .or_default()
                .push_back(packets);
        } else if let Some(observed) = record["observations"].as_array() {
            recording.observations = observed
                .iter()
                .map(|o| o.as_str().unwrap().to_string())
                .collect();
        }
    }
    assert!(!recording.init.is_empty(), "fixture without init packet");
    recording
}

#[test]
fn recorded_xdebug_session_replays_through_the_native_backend() {
    let dir = tempfile::tempdir().unwrap();
    // Canonical (Windows: long names), in the ordinary `C:\…` spelling.
    let root = rustphp_core::vfs::normalize_path(dir.path());
    let script = root.join("cart.php");
    std::fs::write(&script, SCRIPT).unwrap();
    let root_path = root.display().to_string();
    let root_uri = rustphp_debug::php::mapping::path_to_uri(&root_path);
    let recording = load_recording(&root_uri, &root_path);
    let expected = recording.observations.clone();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let unmatched = Arc::new(Mutex::new(Vec::<String>::new()));
    let engine_unmatched = unmatched.clone();
    let engine = std::thread::spawn(move || {
        let Recording {
            init,
            mut exchanges,
            ..
        } = recording;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        write_engine_packet(&mut stream, &init);
        let mut buffer = Vec::new();
        while let Some(command) = read_ide_command(&mut stream, &mut buffer) {
            let (tid, key) = split_tid(&command);
            match exchanges.get_mut(&key).and_then(VecDeque::pop_front) {
                Some(packets) => {
                    for packet in packets {
                        let xml = if packet.starts_with("<response") {
                            with_tid(&packet, &tid)
                        } else {
                            packet
                        };
                        write_engine_packet(&mut stream, &xml);
                    }
                }
                None => {
                    engine_unmatched.lock().unwrap().push(key.clone());
                    let name = key.split(' ').next().unwrap_or_default();
                    write_engine_packet(
                        &mut stream,
                        &format!("<response xmlns=\"urn:debugger_protocol_v1\" command=\"{name}\" transaction_id=\"{tid}\"><error code=\"999\"><message><![CDATA[not recorded]]></message></error></response>"),
                    );
                }
            }
        }
    });
    let (accepted, _) = listener.accept().unwrap();
    let connection = DbgpConnection::handshake(accepted, Duration::from_secs(5)).unwrap();
    assert_eq!(connection.init.engine, "Xdebug");
    let mut backend =
        DbgpBackend::new(connection, PathMapper::default(), DbgpOptions::default()).unwrap();
    let observed = scenario(&mut backend, &script);
    backend.disconnect(true);
    drop(backend);
    engine.join().unwrap();
    let unmatched = unmatched.lock().unwrap().clone();
    assert!(
        unmatched.is_empty(),
        "commands missing from the recording (re-record with RUSTPHP_RECORD_DBGP=1): {unmatched:#?}"
    );
    assert_eq!(observed, expected);
}

#[test]
fn recorded_packets_are_well_formed_dbgp() {
    let recording = load_recording("file:///project", "/project");
    let mut responses = 0;
    for packets in recording.exchanges.values().flatten() {
        for packet in packets {
            let body = strip_xml_declaration(packet);
            assert!(
                body.starts_with("<response")
                    || body.starts_with("<stream")
                    || body.starts_with("<notify"),
                "{body}"
            );
            assert!(
                body.contains("xmlns=\"urn:debugger_protocol_v1\""),
                "{body}"
            );
            responses += 1;
        }
    }
    assert!(responses >= 20, "a meaningful session: {responses} packets");
    assert!(recording.init.contains("<init") && recording.init.contains("fileuri="));
    assert!(recording
        .exchanges
        .keys()
        .any(|k| k.starts_with("breakpoint_set")));
    assert!(recording.exchanges.keys().any(|k| k.starts_with("eval")));
    assert!(recording
        .exchanges
        .keys()
        .any(|k| k.starts_with("step_over")));
}

// --- recording ---------------------------------------------------------------

struct OwnedPhp(Child);

impl Drop for OwnedPhp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Relays one engine connection to the IDE listener and logs both directions.
fn record_proxy(engine_side: TcpListener, ide_port: u16, log: Arc<Mutex<Vec<(bool, String)>>>) {
    let (mut engine, _) = engine_side.accept().unwrap();
    let mut ide = TcpStream::connect(("127.0.0.1", ide_port)).unwrap();
    let (mut engine_reader, mut ide_writer) =
        (engine.try_clone().unwrap(), ide.try_clone().unwrap());
    let engine_log = log.clone();
    let forward = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        while let Some(xml) = read_engine_packet(&mut engine_reader, &mut buffer) {
            engine_log.lock().unwrap().push((true, xml.clone()));
            let _ = ide_writer.write_all(format!("{}\0{xml}\0", xml.len()).as_bytes());
        }
        let _ = ide_writer.shutdown(std::net::Shutdown::Both);
    });
    let mut buffer = Vec::new();
    while let Some(command) = read_ide_command(&mut ide, &mut buffer) {
        log.lock().unwrap().push((false, command.clone()));
        if engine.write_all(format!("{command}\0").as_bytes()).is_err() {
            break;
        }
    }
    let _ = engine.shutdown(std::net::Shutdown::Both);
    let _ = forward.join();
}

#[test]
fn record() {
    if std::env::var_os("RUSTPHP_RECORD_DBGP").is_none() {
        return;
    }
    let php = which::which("php").expect("php on PATH");
    assert!(
        xdebug_available(&php),
        "Xdebug is not installed for {}",
        php.display()
    );
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let script = root.join("cart.php");
    std::fs::write(&script, SCRIPT).unwrap();

    let listener = XdebugListener::start(&[0], true, 1).unwrap();
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_port = proxy.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let ide_port = listener.port();
    let proxy_log = log.clone();
    let relay = std::thread::spawn(move || record_proxy(proxy, ide_port, proxy_log));
    let environment = debug_environment(
        DebuggerKind::Xdebug3,
        "127.0.0.1",
        proxy_port,
        "RUSTPHP-RECORD",
        xdebug_extension_to_load(&php).as_deref(),
    );
    let child = Command::new(&php)
        .args(&environment.php_args)
        .arg(&script)
        .env_remove("PHP_IDE_CONFIG")
        .envs(environment.env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _child = OwnedPhp(child);
    let connection = listener
        .next_timeout(Duration::from_secs(10))
        .expect("Xdebug did not connect through the recording proxy")
        .connection;
    let mut backend =
        DbgpBackend::new(connection, PathMapper::default(), DbgpOptions::default()).unwrap();
    let observations = scenario(&mut backend, &script);
    backend.disconnect(true);
    drop(backend);
    let _ = relay.join();

    let root_path = root.display().to_string();
    let anonymize = |s: &str| s.replace(&root_path, ROOT);
    let packets = log.lock().unwrap().clone();
    let mut lines = vec![json!({
        "format": "rustphp-dbgp-recording-v1",
        "engine": "Xdebug",
        "script": "cart.php",
        "note": "IDE commands without transaction ids; engine packets without the XML declaration; {ROOT} is the script directory",
    })];
    let mut iter = packets.into_iter().peekable();
    let (is_engine, init) = iter.next().expect("init packet");
    assert!(is_engine);
    lines.push(json!({ "init": anonymize(strip_xml_declaration(&init)) }));
    while let Some((is_engine, text)) = iter.next() {
        if is_engine {
            // Engine packets before any command (none expected after init).
            continue;
        }
        let (_, command) = split_tid(&text);
        let mut engine = Vec::new();
        while let Some((true, _)) = iter.peek() {
            let (_, xml) = iter.next().unwrap();
            engine.push(anonymize(strip_xml_declaration(&xml)));
        }
        lines.push(json!({ "command": anonymize(&command), "engine": engine }));
    }
    lines.push(json!({ "observations": observations }));
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(&out, text).unwrap();
    eprintln!("recorded {}: {observations:#?}", out.display());
}
