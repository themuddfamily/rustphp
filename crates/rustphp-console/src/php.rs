//! PHP console backend (roadmap "PHP console (P5, opt)"): a session running
//! `php -a`, PsySH or Laravel Tinker with the project autoloader.
//!
//! Two wire protocols share one event stream:
//!
//! * **Raw** (`php -a`): the interactive shell reads statements line by line
//!   from its pipe. Every evaluation is followed by an `echo` of a sentinel
//!   line (the same `##rustphp-php-console## {"type":"result",…}` line the
//!   helper emits), so the IDE knows when the input finished.
//! * **Helper** (PsySH, Tinker): the embedded [`HELPER_SOURCE`] script is
//!   passed to `php -r` as a base64 argument (no file has to exist on a remote
//!   interpreter), loads `vendor/autoload.php`, PsySH from the project or the
//!   bundled phar and, for Tinker, `bootstrap/app.php`, and answers JSON-line
//!   requests: `exec`, `complete` (PsySH's completion engine), `vars`, `exit`.
//!
//! Program output is streamed unprefixed between the request and its
//! `result` line, so long-running code shows up while it runs.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};

/// The embedded helper (PsySH / Tinker / plain `eval` backends).
pub const HELPER_SOURCE: &str = include_str!("php_console_helper.php");
/// Prefix of protocol lines on the backend's stdout.
pub const PROTOCOL_PREFIX: &str = "##rustphp-php-console## ";
/// File name of the per-project input history (next to `php-interpreters.json`).
pub const HISTORY_FILE: &str = "php-console-history.txt";
/// File name of the per-project console preferences.
pub const PREFS_FILE: &str = "php-console.json";

/// Which REPL runs in the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PhpConsoleBackend {
    /// `php -a`, the interpreter's interactive shell.
    #[default]
    Interactive,
    /// PsySH from `vendor/bin/psysh` (project) or the bundled phar.
    PsySh,
    /// Laravel Tinker: PsySH with the application bootstrapped (`artisan tinker`).
    Tinker,
}

impl PhpConsoleBackend {
    pub const ALL: [PhpConsoleBackend; 3] = [
        PhpConsoleBackend::Interactive,
        PhpConsoleBackend::PsySh,
        PhpConsoleBackend::Tinker,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PhpConsoleBackend::Interactive => "php -a",
            PhpConsoleBackend::PsySh => "PsySH",
            PhpConsoleBackend::Tinker => "Laravel Tinker",
        }
    }

    /// Identifier passed to the helper and stored in the preferences.
    pub fn id(self) -> &'static str {
        match self {
            PhpConsoleBackend::Interactive => "php-a",
            PhpConsoleBackend::PsySh => "psysh",
            PhpConsoleBackend::Tinker => "tinker",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == id)
    }

    /// The backend a project gets by default: Tinker when `artisan` exists,
    /// PsySH when the project or the IDE ships it, otherwise `php -a`.
    pub fn detect(root: &Path, psysh_phar: Option<&Path>) -> Self {
        if root.join("artisan").is_file() {
            PhpConsoleBackend::Tinker
        } else if root.join("vendor/bin/psysh").is_file()
            || psysh_phar.is_some_and(|phar| phar.is_file())
        {
            PhpConsoleBackend::PsySh
        } else {
            PhpConsoleBackend::Interactive
        }
    }

    /// Whether the backend can run for this project (Tinker needs `artisan`).
    pub fn available(self, root: &Path, psysh_phar: Option<&Path>) -> bool {
        match self {
            PhpConsoleBackend::Interactive => true,
            PhpConsoleBackend::PsySh => {
                root.join("vendor/bin/psysh").is_file()
                    || root.join("vendor/psy/psysh").is_dir()
                    || psysh_phar.is_some_and(|phar| phar.is_file())
            }
            PhpConsoleBackend::Tinker => root.join("artisan").is_file(),
        }
    }
}

/// How the IDE talks to the backend process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// `php -a`: statements plus an echoed sentinel line.
    Raw,
    /// The embedded helper's JSON lines.
    Helper,
}

/// The bundled PsySH phar (`$RUSTPHP_PSYSH_PHAR`, else
/// `<data dir>/rustphp-tools/psysh/psysh.phar`), when present.
pub fn psysh_phar_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RUSTPHP_PSYSH_PHAR") {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    let path = data.join("rustphp-tools/psysh/psysh.phar");
    path.is_file().then_some(path)
}

/// The version recorded next to the bundled phar (`VERSION`), if any.
pub fn psysh_phar_version(phar: &Path) -> Option<String> {
    let text = std::fs::read_to_string(phar.with_file_name("VERSION")).ok()?;
    let version = text.trim();
    (!version.is_empty()).then(|| version.to_string())
}

/// Backend arguments appended to the interpreter's `php` command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendArguments {
    pub args: Vec<String>,
    pub protocol: Protocol,
}

/// `php` arguments for `backend` in a project whose root is `remote_root`
/// on the interpreter's side (the local root for a local interpreter).
/// `autoload` preloads `vendor/autoload.php` into `php -a`; `psysh_phar` is
/// the phar's path on the interpreter's side.
pub fn backend_arguments(
    backend: PhpConsoleBackend,
    remote_root: &str,
    autoload: bool,
    psysh_phar: Option<&str>,
) -> BackendArguments {
    let root = remote_root.trim_end_matches(['/', '\\']);
    match backend {
        PhpConsoleBackend::Interactive => {
            let mut args = Vec::new();
            if autoload {
                let sep = if root.contains('\\') && !root.contains('/') {
                    '\\'
                } else {
                    '/'
                };
                args.push("-d".into());
                args.push(format!(
                    "auto_prepend_file={root}{sep}vendor{sep}autoload.php"
                ));
            }
            args.push("-a".into());
            BackendArguments {
                args,
                protocol: Protocol::Raw,
            }
        }
        PhpConsoleBackend::PsySh | PhpConsoleBackend::Tinker => BackendArguments {
            args: vec![
                "-r".into(),
                "eval(base64_decode($argv[1]));".into(),
                "--".into(),
                base64_encode(HELPER_SOURCE.as_bytes()),
                backend.id().into(),
                root.to_string(),
                psysh_phar.unwrap_or("").to_string(),
            ],
            protocol: Protocol::Helper,
        },
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Everything needed to spawn the backend process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpConsoleLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub protocol: Protocol,
}

impl PhpConsoleLaunch {
    /// Shell-like rendering for the console header.
    pub fn display(&self) -> String {
        let mut words = vec![self.program.display().to_string()];
        let mut skip_next = false;
        for arg in &self.args {
            if skip_next {
                words.push("<helper>".into());
                skip_next = false;
                continue;
            }
            if arg == "--" {
                skip_next = true;
            }
            words.push(if arg.contains(' ') || arg.contains('$') {
                format!("'{arg}'")
            } else {
                arg.clone()
            });
        }
        words.join(" ")
    }
}

/// A scope variable reported by the backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpVar {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub value: String,
}

/// Events from the backend, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhpConsoleEvent {
    /// The backend is ready (`php -a` prints its banner instead; the session
    /// synthesizes this event after the banner).
    Ready {
        backend: String,
        version: String,
        php: String,
        /// The backend answers `complete` requests.
        completion: bool,
    },
    /// Program output (stdout).
    Output(String),
    /// Diagnostics (stderr).
    Stderr(String),
    /// An `exec` finished.
    Result {
        id: u64,
        ok: bool,
    },
    Completions {
        id: u64,
        items: Vec<String>,
    },
    Vars {
        id: u64,
        items: Vec<PhpVar>,
    },
    /// A helper-level problem (missing autoloader, PsySH unavailable, …).
    Error(String),
    Exited(Option<i32>),
}

#[derive(Deserialize)]
struct WireMessage {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    id: u64,
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    backend: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    php: String,
    #[serde(default)]
    completion: bool,
    #[serde(default)]
    items: serde_json::Value,
    #[serde(default)]
    message: String,
}

/// Parses one protocol line (without the prefix) into an event.
fn parse_message(json: &str) -> Option<PhpConsoleEvent> {
    let message: WireMessage = serde_json::from_str(json).ok()?;
    Some(match message.kind.as_str() {
        "ready" => PhpConsoleEvent::Ready {
            backend: message.backend,
            version: message.version,
            php: message.php,
            completion: message.completion,
        },
        "result" => PhpConsoleEvent::Result {
            id: message.id,
            ok: message.ok,
        },
        "completions" => PhpConsoleEvent::Completions {
            id: message.id,
            items: serde_json::from_value(message.items).unwrap_or_default(),
        },
        "vars" => PhpConsoleEvent::Vars {
            id: message.id,
            items: serde_json::from_value(message.items).unwrap_or_default(),
        },
        "error" => PhpConsoleEvent::Error(message.message),
        _ => return None,
    })
}

/// Splits backend stdout into output text and protocol events. Protocol
/// lines always start at a line start; a partial tail that could still
/// become a protocol line is held back.
#[derive(Default)]
struct OutputSplitter {
    pending: String,
}

impl OutputSplitter {
    fn push(&mut self, chunk: &str, events: &mut Vec<PhpConsoleEvent>) {
        self.pending.push_str(chunk);
        let mut text = String::new();
        while let Some(newline) = self.pending.find('\n') {
            let line: String = self.pending.drain(..=newline).collect();
            match line.strip_prefix(PROTOCOL_PREFIX) {
                Some(json) => {
                    // The helper writes "\n" + prefix: drop that separator
                    // so the output keeps its own line breaks.
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    if !text.is_empty() {
                        events.push(PhpConsoleEvent::Output(std::mem::take(&mut text)));
                    }
                    if let Some(event) = parse_message(json.trim_end()) {
                        events.push(event);
                    }
                }
                None => text.push_str(&line),
            }
        }
        let tail = self.pending.strip_prefix('\n').unwrap_or(&self.pending);
        let hold = !self.pending.is_empty()
            && (PROTOCOL_PREFIX.starts_with(tail) || tail.starts_with(PROTOCOL_PREFIX));
        if !hold && !self.pending.is_empty() {
            text.push_str(&self.pending);
            self.pending.clear();
        } else if hold && text.ends_with('\n') && !self.pending.starts_with('\n') {
            // The helper's "\n" separator may precede a protocol line that
            // has not fully arrived: decide once the line is complete.
            text.pop();
            self.pending.insert(0, '\n');
        } else if self.pending.is_empty() && text.ends_with('\n') {
            // A trailing "\n" may be the separator of a protocol line that
            // arrives in the next chunk (writes split differently on macOS).
            text.pop();
            self.pending.push('\n');
        }
        if !text.is_empty() {
            events.push(PhpConsoleEvent::Output(text));
        }
    }

    fn flush(&mut self, events: &mut Vec<PhpConsoleEvent>) {
        if !self.pending.is_empty() {
            events.push(PhpConsoleEvent::Output(std::mem::take(&mut self.pending)));
        }
    }
}

/// A running console backend.
pub struct PhpConsoleSession {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<PhpConsoleEvent>,
    protocol: Protocol,
    launch: PhpConsoleLaunch,
    next_id: u64,
    busy: Option<u64>,
    ready: bool,
    exited: Option<Option<i32>>,
    started: Instant,
}

impl PhpConsoleSession {
    /// Spawns the backend. Nothing is sent before [`Self::exec`].
    pub fn start(launch: PhpConsoleLaunch) -> anyhow::Result<PhpConsoleSession> {
        let mut command = Command::new(&launch.program);
        command
            .args(&launch.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("TERM", "dumb")
            .env("NO_COLOR", "1");
        for (key, value) in &launch.env {
            command.env(key, value);
        }
        if let Some(cwd) = &launch.cwd {
            command.current_dir(cwd);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|error| {
            anyhow::anyhow!("Could not start {}: {error}", launch.program.display())
        })?;
        let (tx, rx) = crossbeam_channel::unbounded();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let raw = launch.protocol == Protocol::Raw;
        std::thread::Builder::new()
            .name("php-console-stdout".into())
            .spawn({
                let tx = tx.clone();
                move || read_stdout(stdout, raw, &tx)
            })
            .map_err(|error| anyhow::anyhow!("console reader: {error}"))?;
        std::thread::Builder::new()
            .name("php-console-stderr".into())
            .spawn(move || read_stderr(stderr, &tx))
            .map_err(|error| anyhow::anyhow!("console reader: {error}"))?;
        Ok(PhpConsoleSession {
            child,
            stdin,
            rx,
            protocol: launch.protocol,
            launch,
            next_id: 0,
            busy: None,
            ready: false,
            exited: None,
            started: Instant::now(),
        })
    }

    pub fn launch(&self) -> &PhpConsoleLaunch {
        &self.launch
    }

    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// The backend announced itself (helper `ready`, or `php -a`'s banner).
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// An `exec` is still running.
    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn is_running(&self) -> bool {
        self.exited.is_none()
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn send_line(&mut self, line: &str) -> bool {
        let Some(stdin) = self.stdin.as_mut() else {
            return false;
        };
        let ok = stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .is_ok();
        if !ok {
            self.stdin = None;
        }
        ok
    }

    /// Evaluates `code`; the returned id is echoed by [`PhpConsoleEvent::Result`].
    pub fn exec(&mut self, code: &str) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.busy = Some(id);
        match self.protocol {
            Protocol::Helper => {
                let request = serde_json::json!({"op": "exec", "id": id, "code": code});
                self.send_line(&request.to_string());
            }
            Protocol::Raw => {
                let code = interactive_statement(code);
                let sentinel = format!(
                    "echo \"\\n\", '{PROTOCOL_PREFIX}{{\"type\":\"result\",\"id\":{id},\"ok\":true}}', \"\\n\";"
                );
                let script = format!("{code}\n{sentinel}");
                self.send_line(&script);
            }
        }
        id
    }

    /// Asks the backend for completions of `line` at `cursor` (chars).
    /// `None` when the backend has no completion protocol (`php -a`).
    pub fn complete(&mut self, line: &str, cursor: usize) -> Option<u64> {
        if self.protocol != Protocol::Helper {
            return None;
        }
        self.next_id += 1;
        let id = self.next_id;
        let request =
            serde_json::json!({"op": "complete", "id": id, "line": line, "cursor": cursor});
        self.send_line(&request.to_string()).then_some(id)
    }

    /// Asks for the scope variables (`None` for `php -a`).
    pub fn request_vars(&mut self) -> Option<u64> {
        if self.protocol != Protocol::Helper {
            return None;
        }
        self.next_id += 1;
        let id = self.next_id;
        let request = serde_json::json!({"op": "vars", "id": id});
        self.send_line(&request.to_string()).then_some(id)
    }

    /// Interrupts running code (SIGINT on Unix; the process is killed elsewhere).
    pub fn interrupt(&mut self) {
        #[cfg(unix)]
        if self.exited.is_none() {
            // SAFETY: a signal to our own child's pid; `kill` has no
            // memory-safety preconditions.
            unsafe {
                libc::kill(self.child.id() as libc::pid_t, libc::SIGINT);
            }
        }
    }

    /// Drains events received so far; notices the process exit.
    pub fn poll(&mut self) -> Vec<PhpConsoleEvent> {
        let mut events: Vec<PhpConsoleEvent> = self.rx.try_iter().collect();
        for event in &events {
            match event {
                PhpConsoleEvent::Ready { .. } => self.ready = true,
                PhpConsoleEvent::Result { id, .. } if self.busy == Some(*id) => self.busy = None,
                PhpConsoleEvent::Output(text)
                    if self.protocol == Protocol::Raw
                        && !self.ready
                        && text.contains("Interactive shell") =>
                {
                    self.ready = true;
                }
                _ => {}
            }
        }
        if self.protocol == Protocol::Raw
            && !self.ready
            && self.started.elapsed() > Duration::from_millis(1500)
        {
            // Without a banner (quiet builds) the shell is still usable.
            self.ready = true;
        }
        if self.exited.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                // Let the reader threads deliver what they already read.
                std::thread::sleep(Duration::from_millis(10));
                events.extend(self.rx.try_iter());
                let code = status.code();
                self.exited = Some(code);
                self.busy = None;
                events.push(PhpConsoleEvent::Exited(code));
            }
        }
        events
    }

    /// Asks the backend to exit and kills it after `grace`.
    pub fn stop(&mut self) {
        if self.exited.is_some() {
            return;
        }
        if self.protocol == Protocol::Helper {
            self.send_line("{\"op\":\"exit\"}");
        }
        self.stdin = None; // EOF ends `php -a` too.
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exited = Some(status.code());
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.exited = Some(None);
    }
}

impl Drop for PhpConsoleSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `php -a` input: a bare expression (no `;`/`}` at the end and no `;`
/// inside) is dumped, so `1 + 2` shows `int(3)` like PsySH's `= 3`.
pub fn interactive_statement(code: &str) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let trimmed = trimmed.strip_prefix("<?php").unwrap_or(trimmed).trim();
    if trimmed.ends_with(';') || trimmed.ends_with('}') || trimmed.contains(';') {
        return trimmed.to_string();
    }
    format!("var_dump({trimmed});")
}

fn read_stdout(stdout: std::process::ChildStdout, _raw: bool, tx: &Sender<PhpConsoleEvent>) {
    let mut reader = BufReader::new(stdout);
    let mut splitter = OutputSplitter::default();
    let mut buffer = [0u8; 8192];
    let mut carry: Vec<u8> = Vec::new();
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                carry.extend_from_slice(&buffer[..n]);
                // Decode complete UTF-8; keep an incomplete trailing sequence.
                let valid = match std::str::from_utf8(&carry) {
                    Ok(_) => carry.len(),
                    Err(error) => error.valid_up_to(),
                };
                let (text, rest) = carry.split_at(valid);
                let text = String::from_utf8_lossy(text).into_owned();
                let rest = if rest.len() > 3 {
                    Vec::new()
                } else {
                    rest.to_vec()
                };
                carry = rest;
                let mut events = Vec::new();
                splitter.push(&text, &mut events);
                for event in events {
                    if tx.send(event).is_err() {
                        return;
                    }
                }
            }
        }
    }
    let mut events = Vec::new();
    splitter.flush(&mut events);
    for event in events {
        let _ = tx.send(event);
    }
}

fn read_stderr(stderr: std::process::ChildStderr, tx: &Sender<PhpConsoleEvent>) {
    let reader = BufReader::new(stderr);
    for line in reader.lines().map_while(Result::ok) {
        if tx.send(PhpConsoleEvent::Stderr(line)).is_err() {
            break;
        }
    }
}

/// Per-project console preferences (`.rustphp/php-console.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpConsolePrefs {
    /// [`PhpConsoleBackend::id`] of the chosen backend (`None` = detect).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Name of the chosen interpreter (`None` = the project interpreter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interpreter: Option<String>,
}

impl PhpConsolePrefs {
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(PREFS_FILE))
            .ok()
            .filter(|bytes| bytes.len() < 64 * 1024)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let json = serde_json::to_string_pretty(self).unwrap_or_default();
        std::fs::write(dir.join(PREFS_FILE), json)
    }
}

/// The word being completed at the end of `line` (what a candidate replaces):
/// the trailing identifier after `$`, `->`, `::` or `\`.
pub fn completion_prefix(line: &str) -> &str {
    let start = line
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map(|(i, _)| i)
        .unwrap_or(line.len());
    &line[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(
        session: &mut PhpConsoleSession,
        until: impl Fn(&PhpConsoleEvent) -> bool,
        timeout: Duration,
    ) -> Vec<PhpConsoleEvent> {
        let deadline = Instant::now() + timeout;
        let mut all = Vec::new();
        while Instant::now() < deadline {
            let events = session.poll();
            let done = events.iter().any(&until);
            let exited = events
                .iter()
                .any(|e| matches!(e, PhpConsoleEvent::Exited(_)));
            all.extend(events);
            if done || exited {
                return all;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        all
    }

    fn output(events: &[PhpConsoleEvent]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                PhpConsoleEvent::Output(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn splitter_separates_protocol_lines_from_output() {
        let mut splitter = OutputSplitter::default();
        let mut events = Vec::new();
        splitter.push("hi\n", &mut events);
        splitter.push("\n##rustphp-php-", &mut events);
        splitter.push(
            "console## {\"type\":\"result\",\"id\":3,\"ok\":true}\n",
            &mut events,
        );
        assert_eq!(output(&events), "hi\n");
        assert_eq!(
            events.last(),
            Some(&PhpConsoleEvent::Result { id: 3, ok: true })
        );
        events.clear();
        // The separator arrives with the output, the protocol line in a later chunk.
        splitter.push("ran\n\n", &mut events);
        splitter.push(
            "##rustphp-php-console## {\"type\":\"result\",\"id\":5,\"ok\":true}\n",
            &mut events,
        );
        assert_eq!(output(&events), "ran\n");
        assert_eq!(
            events.last(),
            Some(&PhpConsoleEvent::Result { id: 5, ok: true })
        );
        events.clear();
        splitter.push("partial", &mut events);
        assert_eq!(events, vec![PhpConsoleEvent::Output("partial".into())]);
        events.clear();
        splitter.push("\n##rustphp-php-console## {\"type\":\"completions\",\"id\":4,\"items\":[\"a\",\"b\"]}\n", &mut events);
        assert_eq!(
            events,
            vec![PhpConsoleEvent::Completions {
                id: 4,
                items: vec!["a".into(), "b".into()]
            }]
        );
    }

    #[test]
    fn backend_detection_and_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(
            PhpConsoleBackend::detect(root, None),
            PhpConsoleBackend::Interactive
        );
        let phar = root.join("psysh.phar");
        std::fs::write(&phar, "").unwrap();
        assert_eq!(
            PhpConsoleBackend::detect(root, Some(&phar)),
            PhpConsoleBackend::PsySh
        );
        std::fs::write(root.join("artisan"), "").unwrap();
        assert_eq!(
            PhpConsoleBackend::detect(root, Some(&phar)),
            PhpConsoleBackend::Tinker
        );
        assert!(PhpConsoleBackend::Tinker.available(root, None));
        assert!(!PhpConsoleBackend::PsySh.available(root, None));
        assert!(PhpConsoleBackend::PsySh.available(root, Some(&phar)));

        let plain = backend_arguments(PhpConsoleBackend::Interactive, "/opt/project/", true, None);
        assert_eq!(plain.protocol, Protocol::Raw);
        assert_eq!(
            plain.args,
            vec![
                "-d",
                "auto_prepend_file=/opt/project/vendor/autoload.php",
                "-a"
            ]
        );
        let bare = backend_arguments(PhpConsoleBackend::Interactive, "/p", false, None);
        assert_eq!(bare.args, vec!["-a"]);
        let psysh = backend_arguments(
            PhpConsoleBackend::Tinker,
            "/p",
            true,
            Some("/tools/psysh.phar"),
        );
        assert_eq!(psysh.protocol, Protocol::Helper);
        assert_eq!(psysh.args[0], "-r");
        assert_eq!(psysh.args[2], "--");
        assert_eq!(psysh.args[3], base64_encode(HELPER_SOURCE.as_bytes()));
        assert_eq!(&psysh.args[4..], ["tinker", "/p", "/tools/psysh.phar"]);
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b"hi"), "aGk=");
        assert_eq!(base64_encode(b"abc"), "YWJj");
        let launch = PhpConsoleLaunch {
            program: "php".into(),
            args: psysh.args,
            cwd: None,
            env: Vec::new(),
            protocol: Protocol::Helper,
        };
        assert!(
            launch.display().contains("-- <helper> tinker /p"),
            "{}",
            launch.display()
        );
    }

    #[test]
    fn interactive_statement_dumps_bare_expressions() {
        assert_eq!(interactive_statement("1 + 2"), "var_dump(1 + 2);");
        assert_eq!(interactive_statement("$a = 5;"), "$a = 5;");
        assert_eq!(interactive_statement("<?php echo 1;"), "echo 1;");
        assert_eq!(
            interactive_statement("function f() { return 1; }"),
            "function f() { return 1; }"
        );
        assert_eq!(interactive_statement("  "), "");
        assert_eq!(completion_prefix("count($al"), "al");
        assert_eq!(completion_prefix("str_re"), "str_re");
        assert_eq!(completion_prefix("$x->"), "");
        assert_eq!(completion_prefix("App\\Mod"), "Mod");
    }

    #[test]
    fn prefs_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            PhpConsolePrefs::load(dir.path()),
            PhpConsolePrefs::default()
        );
        let prefs = PhpConsolePrefs {
            backend: Some("psysh".into()),
            interpreter: Some("Docker".into()),
        };
        prefs.save(dir.path()).unwrap();
        assert_eq!(PhpConsolePrefs::load(dir.path()), prefs);
        assert_eq!(
            PhpConsoleBackend::from_id("psysh"),
            Some(PhpConsoleBackend::PsySh)
        );
        assert_eq!(PhpConsoleBackend::from_id("nope"), None);
    }

    /// A fake REPL process speaking the helper protocol (a shell script).
    #[cfg(unix)]
    fn fake_repl(dir: &Path) -> PathBuf {
        let script = dir.join("fake-repl.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
printf '\n##rustphp-php-console## {"type":"ready","backend":"fake","version":"1.0","php":"8.9","completion":true}\n'
while IFS= read -r line; do
  id=${line#*\"id\":}; id=${id%%,*}; id=${id%%\}*}
  case "$line" in
    *'"op":"exit"'*) exit 0 ;;
    *'"op":"exec"'*)
      code=${line#*\"code\":\"}; code=${code%%\"*}
      printf 'ran %s\n' "$code"
      printf '\n##rustphp-php-console## {"type":"result","id":%s,"ok":true}\n' "$id" ;;
    *'"op":"complete"'*)
      printf '\n##rustphp-php-console## {"type":"completions","id":%s,"items":["alpha","alpine"]}\n' "$id" ;;
    *'"op":"vars"'*)
      printf '\n##rustphp-php-console## {"type":"vars","id":%s,"items":[{"name":"a","type":"int","value":"1"}]}\n' "$id" ;;
  esac
done
"#,
        )
        .unwrap();
        script
    }

    #[cfg(unix)]
    #[test]
    fn fake_repl_session_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let script = fake_repl(dir.path());
        let mut session = PhpConsoleSession::start(PhpConsoleLaunch {
            program: "sh".into(),
            args: vec![script.display().to_string()],
            cwd: Some(dir.path().into()),
            env: Vec::new(),
            protocol: Protocol::Helper,
        })
        .unwrap();
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Ready { .. }),
            Duration::from_secs(10),
        );
        assert!(session.is_ready(), "{events:?}");
        let id = session.exec("1 + 2");
        assert!(session.is_busy());
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Result { .. }),
            Duration::from_secs(10),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Result { id, ok: true }),
            "{events:?}"
        );
        assert_eq!(output(&events), "ran 1 + 2\n");
        assert!(!session.is_busy());
        let id = session.complete("$al", 3).unwrap();
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Completions { .. }),
            Duration::from_secs(10),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Completions {
                id,
                items: vec!["alpha".into(), "alpine".into()]
            }),
            "{events:?}"
        );
        let id = session.request_vars().unwrap();
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Vars { .. }),
            Duration::from_secs(10),
        );
        assert!(
            matches!(&events[..], [PhpConsoleEvent::Vars { id: got, items }] if *got == id && items[0].name == "a" && items[0].type_name == "int"),
            "{events:?}"
        );
        session.stop();
        assert!(!session.is_running());
    }

    fn php() -> Option<PathBuf> {
        which::which("php").ok()
    }

    /// Real `php -a`: statements keep state, bare expressions are dumped,
    /// the sentinel ends each evaluation.
    #[test]
    fn real_php_interactive_shell() {
        let Some(php) = php() else {
            eprintln!("no php; skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let args = backend_arguments(
            PhpConsoleBackend::Interactive,
            &dir.path().display().to_string(),
            false,
            None,
        );
        let mut session = PhpConsoleSession::start(PhpConsoleLaunch {
            program: php,
            args: args.args,
            cwd: Some(dir.path().into()),
            env: Vec::new(),
            protocol: args.protocol,
        })
        .unwrap();
        let id = session.exec("$a = 5;");
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Result { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Result { id, ok: true }),
            "{events:?}"
        );
        assert!(session.is_ready());
        let id = session.exec("$a * 2");
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Result { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Result { id, ok: true }),
            "{events:?}"
        );
        assert!(output(&events).contains("int(10)"), "{events:?}");
        assert!(session.complete("$a", 2).is_none());
        session.stop();
        assert!(!session.is_running());
    }

    /// Real PsySH (the bundled phar): return values, completion through the
    /// PsySH completion engine, scope variables.
    #[test]
    fn real_psysh_session() {
        let (Some(php), Some(phar)) = (php(), psysh_phar_path()) else {
            eprintln!("no php or PsySH phar; skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display().to_string();
        let args = backend_arguments(
            PhpConsoleBackend::PsySh,
            &root,
            false,
            Some(&phar.display().to_string()),
        );
        let mut session = PhpConsoleSession::start(PhpConsoleLaunch {
            program: php,
            args: args.args,
            cwd: Some(dir.path().into()),
            env: Vec::new(),
            protocol: args.protocol,
        })
        .unwrap();
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Ready { .. }),
            Duration::from_secs(60),
        );
        assert!(
            events.iter().any(|e| matches!(e, PhpConsoleEvent::Ready { backend, completion: true, .. } if backend == "psysh")),
            "{events:?}"
        );
        let id = session.exec("$alpha = [1, 2];");
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Result { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Result { id, ok: true }),
            "{events:?}"
        );
        let id = session.exec("1 + 2");
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Result { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Result { id, ok: true }),
            "{events:?}"
        );
        assert!(output(&events).contains("= 3"), "{events:?}");
        let id = session.complete("count($al", 9).unwrap();
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Completions { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Completions {
                id,
                items: vec!["alpha".into()]
            }),
            "{events:?}"
        );
        let id = session.complete("str_repl", 8).unwrap();
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Completions { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.iter().any(|e| matches!(e, PhpConsoleEvent::Completions { id: got, items } if *got == id && items.iter().any(|i| i == "str_replace"))),
            "{events:?}"
        );
        let id = session.exec("undefined_function_xyz()");
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Result { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.contains(&PhpConsoleEvent::Result { id, ok: false }),
            "{events:?}"
        );
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                PhpConsoleEvent::Output(t) | PhpConsoleEvent::Stderr(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.contains("undefined_function_xyz"), "{events:?}");
        let id = session.request_vars().unwrap();
        let events = collect(
            &mut session,
            |e| matches!(e, PhpConsoleEvent::Vars { .. }),
            Duration::from_secs(30),
        );
        assert!(
            events.iter().any(|e| matches!(e, PhpConsoleEvent::Vars { id: got, items } if *got == id && items.iter().any(|v| v.name == "alpha" && v.type_name == "array(2)"))),
            "{events:?}"
        );
        session.stop();
        assert!(!session.is_running());
    }
}
