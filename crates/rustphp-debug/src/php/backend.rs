//! The debugger backend seam: what the DAP bridge ([`super::bridge`]) needs
//! from a debug engine, and its DBGp (Xdebug) implementation. Another engine
//! (Zend Debugger) plugs in by implementing [`DebugBackend`]; the IDE's
//! debugger UI only ever sees DAP.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::connection::DbgpConnection;
use super::dbgp::{Command, Packet, Property, Response};
use super::mapping::PathMapper;

#[path = "dbgp_evaluate.rs"]
mod frame_evaluation;
#[path = "dbgp_full_value.rs"]
mod full_values;

const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// How execution continues.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Resume {
    Continue,
    StepOver,
    StepInto,
    StepOut,
}

/// A breakpoint as the IDE requests it (DAP `SourceBreakpoint`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BreakpointRequest {
    pub line: usize,
    pub condition: Option<String>,
    /// `5`, `>= 3`, `% 2`.
    pub hit_condition: Option<String>,
    /// Logpoint message with `{expression}` parts; does not suspend.
    pub log_message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BreakpointResult {
    pub id: i64,
    pub verified: bool,
    pub line: usize,
    pub message: Option<String>,
}

/// A DAP data breakpoint, identified by the DBGp property fullname.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataBreakpointRequest {
    pub data_id: String,
    pub access_type: Option<String>,
    pub condition: Option<String>,
    pub hit_condition: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    pub line: usize,
    /// Engine URI of code that is no file (`dbgp://1`: eval'd code).
    pub code_uri: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeInfo {
    pub name: String,
    pub reference: i64,
    pub expensive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableInfo {
    pub name: String,
    pub value: String,
    pub kind: String,
    /// 0 when the value has no children.
    pub reference: i64,
    pub evaluate_name: Option<String>,
    pub children: usize,
}

impl VariableInfo {
    pub fn to_dap(&self) -> Value {
        let mut v = json!({
            "name": self.name,
            "value": self.value,
            "type": self.kind,
            "variablesReference": self.reference,
        });
        if let Some(e) = &self.evaluate_name {
            v["evaluateName"] = json!(e);
        }
        if self.reference != 0 {
            v["namedVariables"] = json!(self.children);
        }
        v
    }
}

/// Something the engine did on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendEvent {
    Stopped {
        /// DAP reason: `breakpoint`, `step`, `entry`, `exception`, `pause`.
        reason: String,
        description: Option<String>,
        text: Option<String>,
    },
    Output {
        category: String,
        text: String,
    },
    BreakpointChanged(BreakpointResult, PathBuf),
    /// The engine finished (or the connection closed).
    Terminated,
}

/// Optional DAP features implemented by this backend, not assumptions shared
/// by every PHP protocol. Data watches retain their negotiated engine hook.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub conditional_breakpoints: bool,
    pub hit_conditions: bool,
    pub logpoints: bool,
    pub evaluate_for_hovers: bool,
    pub set_variable: bool,
    pub exception_info: bool,
    pub function_breakpoints: bool,
    pub completions: bool,
}

/// What the DAP bridge needs from a debug engine.
pub trait DebugBackend: Send {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }
    /// DAP exception breakpoint filters `(filter, label)`.
    fn exception_filters(&self) -> Vec<(String, String)>;
    fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[BreakpointRequest],
    ) -> Vec<BreakpointResult>;
    fn set_exception_breakpoints(&mut self, filters: &[String]) -> anyhow::Result<()>;
    /// Method / function breakpoints: `function`, `Class::method`; a
    /// `:return` suffix breaks when it returns instead of when it is called.
    fn set_function_breakpoints(&mut self, names: &[String]) -> Vec<BreakpointResult> {
        names
            .iter()
            .enumerate()
            .map(|(i, _)| BreakpointResult {
                id: i as i64 + 1,
                verified: false,
                line: 0,
                message: Some("not supported".into()),
            })
            .collect()
    }
    /// Whether this engine advertised DBGp `watch` breakpoint support.
    fn supports_data_breakpoints(&self) -> bool {
        false
    }
    /// Resolve a DAP variable to an engine property fullname, if watchable.
    fn data_breakpoint_info(&mut self, _reference: i64, _name: &str) -> Option<String> {
        None
    }
    /// Replace the session's watch breakpoints, independently of source breaks.
    fn set_data_breakpoints(
        &mut self,
        requests: &[DataBreakpointRequest],
    ) -> Vec<BreakpointResult> {
        requests
            .iter()
            .enumerate()
            .map(|(i, _)| BreakpointResult {
                id: i as i64 + 1,
                verified: false,
                line: 0,
                message: Some("watch breakpoints are not supported by this engine".into()),
            })
            .collect()
    }
    /// Completion candidates for `prefix` in `frame` (debug console).
    fn completions(&mut self, _frame: Option<i64>, _prefix: &str) -> Vec<String> {
        Vec::new()
    }
    /// Breakpoints are set: start (or continue) execution.
    fn configuration_done(&mut self) -> anyhow::Result<()>;
    fn resume(&mut self, how: Resume) -> anyhow::Result<()>;
    fn pause(&mut self) -> anyhow::Result<()>;
    fn stack(&mut self) -> anyhow::Result<Vec<FrameInfo>>;
    fn scopes(&mut self, frame: i64) -> anyhow::Result<Vec<ScopeInfo>>;
    fn variables(&mut self, reference: i64) -> anyhow::Result<Vec<VariableInfo>>;
    fn evaluate(
        &mut self,
        expression: &str,
        frame: Option<i64>,
        context: &str,
    ) -> anyhow::Result<VariableInfo>;
    fn set_variable(
        &mut self,
        reference: i64,
        name: &str,
        value: &str,
    ) -> anyhow::Result<VariableInfo>;
    /// Exception of the current stop: `(id, description)`.
    fn exception_info(&self) -> Option<(String, String)>;
    /// Source text of a file the engine runs (for unmapped files).
    fn full_value(
        &mut self,
        _container: Option<i64>,
        _name: &str,
        _frame: Option<i64>,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::bail!("Full scalar retrieval is unavailable for this debugger backend")
    }
    fn source(&mut self, path: &Path) -> anyhow::Result<String>;
    /// Source of code that is no file (eval'd code) by its engine URI.
    fn source_uri(&mut self, uri: &str) -> anyhow::Result<String> {
        anyhow::bail!("no source for {uri}")
    }
    /// Stops (`terminate`) or detaches from the engine.
    fn disconnect(&mut self, terminate: bool);
    /// Events since the last call; waits up to `timeout` for the first.
    fn poll_events(&mut self, timeout: Duration) -> Vec<BackendEvent>;
}

/// Options of a DBGp session (Settings › PHP › Debug).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbgpOptions {
    pub break_at_first_line: bool,
    /// Children per `property_get` page (`max_children`).
    pub page_size: usize,
    /// Upper bound of children fetched for one variable (pages × page size).
    pub max_children: usize,
    /// Copy the script's output into the debug console (`stdout -c 1`).
    pub redirect_output: bool,
    /// Ask Xdebug to move breakpoints to the next line with code.
    pub resolve_breakpoints: bool,
    /// Step filters: stepping never stops in files under these directories
    /// (`vendor/`) …
    pub skipped_paths: Vec<PathBuf>,
    /// … or in these functions / methods (`Class::method`, `function`).
    pub skipped_functions: Vec<String>,
}

impl Default for DbgpOptions {
    fn default() -> Self {
        DbgpOptions {
            break_at_first_line: false,
            page_size: 100,
            max_children: 1000,
            redirect_output: false,
            resolve_breakpoints: true,
            skipped_paths: Vec::new(),
            skipped_functions: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
enum Handle {
    Context {
        depth: u32,
        context: u32,
    },
    Property {
        depth: u32,
        context: u32,
        fullname: String,
    },
    /// Children already in hand (eval results).
    Inline(Vec<Property>),
}

#[derive(Clone, Debug)]
struct SetBreakpoint {
    engine_id: String,
    line: usize,
    log_message: Option<String>,
}

/// [`DebugBackend`] over a DBGp connection (Xdebug 2/3).
pub struct DbgpBackend {
    connection: DbgpConnection,
    mapper: PathMapper,
    options: DbgpOptions,
    /// Engine breakpoint ids per local file.
    breakpoints: HashMap<PathBuf, Vec<SetBreakpoint>>,
    exception_ids: Vec<String>,
    contexts: Option<Vec<(String, u32)>>,
    handles: HashMap<i64, Handle>,
    next_handle: i64,
    property_contexts: HashMap<(u32, String), u32>,
    scalar_sizes: HashMap<(u32, String), usize>,
    scalar_children: HashMap<(i64, String), (u32, u32, String, usize)>,
    running: Option<(u64, Resume)>,
    first_run: bool,
    /// A pause was requested: the next break is reported as `pause`.
    pause_requested: bool,
    /// Steps repeated because they ended in filtered code.
    filtered_steps: usize,
    function_ids: Vec<String>,
    watch_ids: Vec<String>,
    supports_watch: bool,
    /// Cached function names for completion.
    function_names: Option<Vec<String>>,
    ended: bool,
    exception: Option<(String, String)>,
    events: VecDeque<BackendEvent>,
    next_bp_id: i64,
}

/// Asks Xdebug to pause through its control socket (`xdebug-ctrl.PID`, an
/// abstract Unix socket; Linux only).
#[cfg(target_os = "linux")]
pub fn control_socket_pause(name: &str) -> anyhow::Result<()> {
    use std::io::{Read, Write};
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixStream};
    let address = SocketAddr::from_abstract_name(name.as_bytes())?;
    let mut stream = UnixStream::connect_addr(&address)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(b"pause -i 1\0")?;
    let mut reply = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        reply.extend_from_slice(&buffer[..n]);
        if reply.contains(&0) {
            break;
        }
    }
    let text = String::from_utf8_lossy(&reply);
    anyhow::ensure!(text.contains("success=\"1\""), "pause refused: {text}");
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn control_socket_pause(_name: &str) -> anyhow::Result<()> {
    anyhow::bail!("the Xdebug control socket is only supported on Linux")
}

/// Xdebug hit conditions: `(operator, value)` from `5`, `>= 3`, `% 2`.
pub fn hit_condition(text: &str) -> Option<(&'static str, String)> {
    let text = text.trim();
    let (op, rest) = if let Some(rest) = text.strip_prefix(">=") {
        (">=", rest)
    } else if let Some(rest) = text.strip_prefix("==") {
        ("==", rest)
    } else if let Some(rest) = text.strip_prefix('%') {
        ("%", rest)
    } else if let Some(rest) = text.strip_prefix('>') {
        // `> 3` ≡ `>= 4`.
        let n: u64 = rest.trim().parse().ok()?;
        return Some((">=", (n + 1).to_string()));
    } else {
        (">=", text)
    };
    let n: u64 = rest.trim().parse().ok()?;
    Some((op, n.to_string()))
}

/// Logpoint text: `{expression}` parts replaced by `evaluate(expression)`.
pub fn format_log_message(message: &str, mut evaluate: impl FnMut(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = message;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        match rest[open + 1..].find('}') {
            Some(close) => {
                out.push_str(&evaluate(&rest[open + 1..open + 1 + close]));
                rest = &rest[open + close + 2..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

impl DbgpBackend {
    /// Configures the engine (features, output redirection).
    pub fn new(
        mut connection: DbgpConnection,
        mapper: PathMapper,
        options: DbgpOptions,
    ) -> anyhow::Result<Self> {
        let features = [
            ("max_depth", "1".to_string()),
            ("max_children", options.page_size.to_string()),
            ("max_data", "65536".to_string()),
            ("extended_properties", "1".to_string()),
            ("notify_ok", "1".to_string()),
            ("show_hidden", "1".to_string()),
            (
                "resolved_breakpoints",
                if options.resolve_breakpoints {
                    "1"
                } else {
                    "0"
                }
                .to_string(),
            ),
        ];
        for (name, value) in features {
            // Older engines lack some features; that is not fatal.
            let _ = connection.call(
                &Command::new("feature_set").arg('n', name).arg('v', value),
                CALL_TIMEOUT,
            );
        }
        if options.redirect_output {
            let _ = connection.call(&Command::new("stdout").arg('c', "1"), CALL_TIMEOUT);
            let _ = connection.call(&Command::new("stderr").arg('c', "1"), CALL_TIMEOUT);
        }
        let supports_watch = connection
            .call(
                &Command::new("feature_get").arg('n', "breakpoint_types"),
                CALL_TIMEOUT,
            )
            .ok()
            .is_some_and(|response| {
                response.is_ok()
                    && response.attr("supported") == Some("1")
                    && response
                        .text
                        .as_deref()
                        .is_some_and(|types| types.split_whitespace().any(|kind| kind == "watch"))
            });
        Ok(DbgpBackend {
            connection,
            mapper,
            options,
            breakpoints: HashMap::new(),
            exception_ids: Vec::new(),
            contexts: None,
            handles: HashMap::new(),
            next_handle: 1,
            property_contexts: HashMap::new(),
            scalar_sizes: HashMap::new(),
            scalar_children: HashMap::new(),
            running: None,
            first_run: true,
            pause_requested: false,
            filtered_steps: 0,
            function_ids: Vec::new(),
            watch_ids: Vec::new(),
            supports_watch,
            function_names: None,
            ended: false,
            exception: None,
            events: VecDeque::new(),
            next_bp_id: 1,
        })
    }

    pub fn init(&self) -> &super::dbgp::Init {
        &self.connection.init
    }

    /// `typemap_get`: the engine's language types and their common DBGp
    /// types, as `(language type, common type, schema type)`.
    pub fn typemap(&mut self) -> anyhow::Result<Vec<(String, String, String)>> {
        Ok(self.call(Command::new("typemap_get"))?.typemap)
    }

    fn call(&mut self, command: Command) -> anyhow::Result<Response> {
        let response = self.connection.call(&command, CALL_TIMEOUT)?;
        if let Some((code, message)) = &response.error {
            anyhow::bail!("{message} (DBGp error {code})");
        }
        Ok(response)
    }

    fn handle(&mut self, handle: Handle) -> i64 {
        if self.handles.len() >= 100_000 {
            return 0;
        }
        let Some(next) = self.next_handle.checked_add(1) else {
            return 0;
        };
        let id = self.next_handle;
        self.next_handle = next;
        self.handles.insert(id, handle);
        id
    }

    fn variable(&mut self, property: Property, depth: u32, context: u32) -> VariableInfo {
        if !property.fullname.is_empty() {
            self.property_contexts
                .entry((depth, property.fullname.clone()))
                .and_modify(|c| *c = (*c).min(context))
                .or_insert(context);
        }
        if property.kind == "string" && !property.fullname.is_empty() {
            if let Some(size) = property.size {
                self.scalar_sizes
                    .insert((depth, property.fullname.clone()), size);
            }
        }
        let reference = if property.has_children || property.numchildren > 0 {
            if property.fullname.is_empty() {
                // Expression results: only the children that came with them.
                if property.children.is_empty() {
                    0
                } else {
                    self.handle(Handle::Inline(property.children.clone()))
                }
            } else {
                self.handle(Handle::Property {
                    depth,
                    context,
                    fullname: property.fullname.clone(),
                })
            }
        } else {
            0
        };
        let name = match property.facet.as_deref() {
            Some(facet) if facet.contains("static") => format!("::{}", property.name),
            _ => property.name.clone(),
        };
        VariableInfo {
            name,
            value: if property.kind == "string"
                && property.size.is_some_and(|size| {
                    size > property
                        .received_bytes
                        .unwrap_or_else(|| property.value.as_ref().map_or(0, |v| v.len()))
                }) {
                format!(
                    "{} … [truncated; {} bytes total]",
                    property.display(),
                    property.size.unwrap()
                )
            } else {
                property.display()
            },
            kind: property.type_label(),
            reference,
            evaluate_name: (!property.fullname.is_empty()).then(|| property.fullname.clone()),
            children: property.numchildren,
        }
    }

    /// All children of `fullname`, fetching every page.
    fn property_children(
        &mut self,
        depth: u32,
        context: u32,
        fullname: &str,
    ) -> anyhow::Result<Vec<Property>> {
        let mut children = Vec::new();
        let mut page = 0usize;
        loop {
            let response = self.call(
                Command::new("property_get")
                    .arg('d', depth.to_string())
                    .arg('c', context.to_string())
                    .arg('n', fullname)
                    .arg('p', page.to_string()),
            )?;
            let Some(property) = response.properties.into_iter().next() else {
                break;
            };
            let total = property.numchildren;
            let got = property.children.len();
            children.extend(property.children);
            page += 1;
            if got == 0
                || children.len() >= total
                || children.len() >= self.options.max_children
                || property.pagesize == 0
            {
                break;
            }
        }
        Ok(children)
    }

    fn engine_location(&self, uri: &str) -> Option<PathBuf> {
        self.mapper.to_local(uri)
    }

    /// The function of the top frame (`Class->method` shown as `Class::method`).
    fn top_function(&mut self) -> Option<String> {
        let response = self.call(Command::new("stack_get").arg('d', "0")).ok()?;
        let where_ = response.stack.first()?.where_.clone();
        Some(where_.replace("->", "::"))
    }

    fn logpoint_at(&self, path: &Path, line: usize) -> Option<String> {
        self.breakpoints
            .get(path)?
            .iter()
            .find(|b| b.line == line)
            .and_then(|b| b.log_message.clone())
    }

    fn eval_text(&mut self, expression: &str) -> String {
        match self.call(Command::new("eval").data(expression)) {
            Ok(r) => r
                .properties
                .first()
                .map(|p| match p.kind.as_str() {
                    "string" => p.value.clone().unwrap_or_default(),
                    _ => p.display(),
                })
                .unwrap_or_default(),
            Err(error) => format!("<{error}>"),
        }
    }

    /// The answer to an asynchronous `run` / `step_*`.
    fn continuation_finished(&mut self, response: Response, how: Resume) {
        self.handles.clear();
        self.property_contexts.clear();
        self.scalar_sizes.clear();
        self.scalar_children.clear();
        self.function_names = None;
        match response.status.as_deref() {
            Some("break") => {
                let location = response.location.clone();
                let path_line = location
                    .as_ref()
                    .and_then(|(uri, line)| Some((self.engine_location(uri)?, *line)));
                if let Some((path, line)) = &path_line {
                    if let Some(message) = self.logpoint_at(path, *line) {
                        let text = format_log_message(&message, |e| self.eval_text(e));
                        self.events.push_back(BackendEvent::Output {
                            category: "stdout".into(),
                            text: format!("{text}\n"),
                        });
                        let _ = self.resume(Resume::Continue);
                        return;
                    }
                }
                // Step filters: keep stepping out of skipped code.
                if how != Resume::Continue && !self.pause_requested && self.filtered_steps < 200 {
                    let filtered_path = path_line.as_ref().is_some_and(|(path, _)| {
                        self.options
                            .skipped_paths
                            .iter()
                            .any(|dir| path.starts_with(dir))
                    });
                    let filtered_function = !self.options.skipped_functions.is_empty()
                        && self
                            .top_function()
                            .is_some_and(|f| self.options.skipped_functions.contains(&f));
                    if filtered_path || filtered_function {
                        // Leave the filtered function: its caller is user code.
                        self.filtered_steps += 1;
                        let _ = self.resume(Resume::StepOut);
                        return;
                    }
                }
                self.filtered_steps = 0;
                self.exception = response.exception.clone();
                let paused = std::mem::take(&mut self.pause_requested);
                let reason = if response.exception.is_some() {
                    "exception"
                } else if paused {
                    "pause"
                } else if self.first_run && self.options.break_at_first_line {
                    "entry"
                } else if how == Resume::Continue {
                    "breakpoint"
                } else {
                    "step"
                };
                self.first_run = false;
                self.events.push_back(BackendEvent::Stopped {
                    reason: reason.into(),
                    description: response.exception.as_ref().map(|(_, m)| m.clone()),
                    text: response.exception.as_ref().map(|(e, _)| e.clone()),
                });
            }
            Some("stopping") => {
                // The script ended; let the engine finish.
                let _ = self.connection.send(&Command::new("stop"));
                self.end();
            }
            _ => self.end(),
        }
    }

    fn end(&mut self) {
        if !self.ended {
            self.ended = true;
            self.handles.clear();
            self.property_contexts.clear();
            self.scalar_sizes.clear();
            self.scalar_children.clear();
            self.function_names = None;
            self.events.push_back(BackendEvent::Terminated);
        }
    }

    fn handle_packet(&mut self, packet: Packet) {
        match packet {
            Packet::Response(r) => {
                if let Some((tid, how)) = self.running {
                    if r.transaction_id == tid {
                        self.running = None;
                        if let Some((code, message)) = &r.error {
                            self.events.push_back(BackendEvent::Output {
                                category: "stderr".into(),
                                text: format!("Debugger error {code}: {message}\n"),
                            });
                        }
                        self.continuation_finished(r, how);
                    }
                }
            }
            Packet::Stream { kind, text } => self.events.push_back(BackendEvent::Output {
                category: if kind == "stderr" { "stderr" } else { "stdout" }.into(),
                text,
            }),
            Packet::Notify {
                name,
                breakpoint,
                message,
            } => match (name.as_str(), breakpoint) {
                ("breakpoint_resolved", Some(bp)) => {
                    let local = bp
                        .filename
                        .as_deref()
                        .and_then(|uri| self.engine_location(uri));
                    let known = local.as_ref().and_then(|path| {
                        self.breakpoints.get(path).and_then(|list| {
                            list.iter()
                                .position(|b| b.engine_id == bp.id)
                                .map(|i| (path.clone(), i))
                        })
                    });
                    if let (Some((path, _)), Some(line)) = (known, bp.lineno) {
                        self.events.push_back(BackendEvent::BreakpointChanged(
                            BreakpointResult {
                                id: bp.id.parse().unwrap_or(0),
                                verified: true,
                                line,
                                message: None,
                            },
                            path,
                        ));
                    }
                }
                ("error", _) => {
                    if let Some(message) = message {
                        self.events.push_back(BackendEvent::Output {
                            category: "stderr".into(),
                            text: format!("{message}\n"),
                        });
                    }
                }
                _ => {}
            },
            Packet::Init(_) => {}
        }
    }
}

impl DebugBackend for DbgpBackend {
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            conditional_breakpoints: true,
            hit_conditions: true,
            logpoints: true,
            evaluate_for_hovers: true,
            set_variable: true,
            exception_info: true,
            function_breakpoints: true,
            completions: true,
        }
    }
    fn exception_filters(&self) -> Vec<(String, String)> {
        vec![
            ("Exception".into(), "PHP Exceptions".into()),
            ("Fatal error".into(), "Fatal errors".into()),
            ("Warning".into(), "Warnings".into()),
            ("Notice".into(), "Notices".into()),
            ("Deprecated".into(), "Deprecations".into()),
        ]
    }

    fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[BreakpointRequest],
    ) -> Vec<BreakpointResult> {
        for old in self.breakpoints.remove(path).unwrap_or_default() {
            let _ = self.call(Command::new("breakpoint_remove").arg('d', old.engine_id));
        }
        let template = super::templates::template_kind(path).is_some();
        let mut set = Vec::new();
        let mut results = Vec::new();
        for request in requested {
            // Templates: breakpoints on the matching lines of their compiled PHP.
            let targets: Vec<(String, usize)> = if template {
                super::templates::breakpoint_lines(path, request.line)
                    .into_iter()
                    .map(|(compiled, line)| (self.mapper.to_remote(&compiled), line))
                    .collect()
            } else {
                vec![(self.mapper.to_remote(path), request.line)]
            };
            if targets.is_empty() {
                let id = self.next_bp_id;
                self.next_bp_id += 1;
                results.push(BreakpointResult {
                    id,
                    verified: false,
                    line: request.line,
                    message: Some(
                        "No compiled template for this line yet: render the template once".into(),
                    ),
                });
                continue;
            }
            let mut first: Option<BreakpointResult> = None;
            for (uri, engine_line) in targets {
                let condition = request
                    .condition
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty());
                let mut command = Command::new("breakpoint_set")
                    .arg(
                        't',
                        if condition.is_some() {
                            "conditional"
                        } else {
                            "line"
                        },
                    )
                    .arg('f', uri.clone())
                    .arg('n', engine_line.to_string());
                if let Some((op, value)) = request.hit_condition.as_deref().and_then(hit_condition)
                {
                    command = command.arg('h', value).arg('o', op);
                }
                if let Some(condition) = condition {
                    command = command.data(condition);
                }
                let id = self.next_bp_id;
                self.next_bp_id += 1;
                match self.call(command) {
                    Ok(response) => {
                        let engine_id = response.attr("id").unwrap_or_default().to_string();
                        // `breakpoint_resolved` may arrive before the response.
                        let resolved_line = self
                            .connection
                            .queued()
                            .find_map(|p| match p {
                                Packet::Notify {
                                    breakpoint: Some(bp),
                                    ..
                                } if bp.id == engine_id => bp.lineno,
                                _ => None,
                            })
                            .unwrap_or(engine_line);
                        set.push(SetBreakpoint {
                            engine_id,
                            line: request.line,
                            log_message: request
                                .log_message
                                .clone()
                                .filter(|m| !m.trim().is_empty()),
                        });
                        first.get_or_insert(BreakpointResult {
                            id,
                            verified: true,
                            line: if template {
                                request.line
                            } else {
                                resolved_line
                            },
                            message: None,
                        });
                    }
                    Err(error) => {
                        first.get_or_insert(BreakpointResult {
                            id,
                            verified: false,
                            line: request.line,
                            message: Some(error.to_string()),
                        });
                    }
                }
            }
            if let Some(result) = first {
                results.push(result);
            }
        }
        self.breakpoints.insert(path.to_path_buf(), set);
        results
    }

    fn set_exception_breakpoints(&mut self, filters: &[String]) -> anyhow::Result<()> {
        for id in std::mem::take(&mut self.exception_ids) {
            let _ = self.call(Command::new("breakpoint_remove").arg('d', id));
        }
        let mut names: Vec<&str> = filters
            .iter()
            .map(|filter| match filter.as_str() {
                // The DAP client's generic filters mean "any exception".
                "Exception" | "raised" | "uncaught" => "*",
                other => other,
            })
            .collect();
        names.dedup();
        for name in names {
            let response = self.call(
                Command::new("breakpoint_set")
                    .arg('t', "exception")
                    .arg('x', name),
            )?;
            if let Some(id) = response.attr("id") {
                self.exception_ids.push(id.to_string());
            }
        }
        Ok(())
    }

    fn configuration_done(&mut self) -> anyhow::Result<()> {
        self.resume(if self.options.break_at_first_line {
            Resume::StepInto
        } else {
            Resume::Continue
        })
    }

    fn resume(&mut self, how: Resume) -> anyhow::Result<()> {
        anyhow::ensure!(!self.ended, "the PHP script has finished");
        self.handles.clear();
        self.property_contexts.clear();
        self.scalar_sizes.clear();
        self.scalar_children.clear();
        self.function_names = None;
        self.exception = None;
        let name = match how {
            Resume::Continue => "run",
            Resume::StepOver => "step_over",
            Resume::StepInto => "step_into",
            Resume::StepOut => "step_out",
        };
        let tid = self.connection.send(&Command::new(name))?;
        self.running = Some((tid, how));
        Ok(())
    }

    fn pause(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(self.running.is_some(), "the script is not running");
        self.pause_requested = true;
        // Xdebug 3.3+ pauses a running script through its control socket
        // (`xdebug:ctrl_socket`, an abstract Unix socket on Linux).
        if let Some(name) = self.connection.init.ctrl_socket.clone() {
            match control_socket_pause(&name) {
                Ok(()) => return Ok(()),
                Err(error) => log::debug!("Xdebug control socket {name}: {error}"),
            }
        }
        // Older engines only read `break` at their next statement hook, if at all.
        self.connection.send(&Command::new("break"))?;
        Ok(())
    }

    fn set_function_breakpoints(&mut self, names: &[String]) -> Vec<BreakpointResult> {
        for id in std::mem::take(&mut self.function_ids) {
            let _ = self.call(Command::new("breakpoint_remove").arg('d', id));
        }
        let mut results = Vec::new();
        for name in names {
            let id = self.next_bp_id;
            self.next_bp_id += 1;
            let (name, kind) = match name.trim().strip_suffix(":return") {
                Some(rest) => (rest.trim(), "return"),
                None => (name.trim(), "call"),
            };
            let mut command = Command::new("breakpoint_set").arg('t', kind);
            command = match name.split_once("::") {
                Some((class, method)) => command
                    .arg('a', class.trim_start_matches('\\'))
                    .arg('m', method),
                None => command.arg('m', name.trim_start_matches('\\')),
            };
            match self.call(command) {
                Ok(response) => {
                    if let Some(engine) = response.attr("id") {
                        self.function_ids.push(engine.to_string());
                    }
                    results.push(BreakpointResult {
                        id,
                        verified: true,
                        line: 0,
                        message: None,
                    });
                }
                Err(error) => results.push(BreakpointResult {
                    id,
                    verified: false,
                    line: 0,
                    message: Some(error.to_string()),
                }),
            }
        }
        results
    }

    fn supports_data_breakpoints(&self) -> bool {
        self.supports_watch
    }

    fn data_breakpoint_info(&mut self, reference: i64, name: &str) -> Option<String> {
        if !self.supports_watch {
            return None;
        }
        self.variables(reference)
            .ok()?
            .into_iter()
            .find(|variable| variable.name == name)
            .and_then(|variable| variable.evaluate_name)
    }

    fn set_data_breakpoints(
        &mut self,
        requests: &[DataBreakpointRequest],
    ) -> Vec<BreakpointResult> {
        for id in std::mem::take(&mut self.watch_ids) {
            let _ = self.call(Command::new("breakpoint_remove").arg('d', id));
        }
        requests
            .iter()
            .map(|request| {
                let id = self.next_bp_id;
                self.next_bp_id += 1;
                let unsupported = if !self.supports_watch {
                    Some("the DBGp engine does not advertise watch breakpoints")
                } else if request.data_id.trim().is_empty() {
                    Some("no watchable variable was provided")
                } else if !matches!(request.access_type.as_deref(), None | Some("write")) {
                    Some("DBGp watch breakpoints only support write access")
                } else if request
                    .condition
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    Some("conditional watch breakpoints are not supported")
                } else if request
                    .hit_condition
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty() && hit_condition(s).is_none())
                {
                    Some("invalid hit condition for watch breakpoint")
                } else {
                    None
                };
                if let Some(message) = unsupported {
                    return BreakpointResult {
                        id,
                        verified: false,
                        line: 0,
                        message: Some(message.into()),
                    };
                }
                let mut command = Command::new("breakpoint_set")
                    .arg('t', "watch")
                    .arg('n', &request.data_id);
                if let Some((op, value)) = request.hit_condition.as_deref().and_then(hit_condition)
                {
                    command = command.arg('h', value).arg('o', op);
                }
                match self.call(command) {
                    Ok(response) => match response.attr("id") {
                        Some(engine_id) if !engine_id.is_empty() => {
                            self.watch_ids.push(engine_id.to_string());
                            BreakpointResult {
                                id,
                                verified: true,
                                line: 0,
                                message: None,
                            }
                        }
                        _ => BreakpointResult {
                            id,
                            verified: false,
                            line: 0,
                            message: Some("engine did not return a watch breakpoint id".into()),
                        },
                    },
                    Err(error) => BreakpointResult {
                        id,
                        verified: false,
                        line: 0,
                        message: Some(error.to_string()),
                    },
                }
            })
            .collect()
    }

    fn completions(&mut self, frame: Option<i64>, prefix: &str) -> Vec<String> {
        let Ok(depth) = self.query_depth(frame) else {
            return Vec::new();
        };
        if self.validate_depth(depth).is_err() {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        if prefix.starts_with('$') {
            for context in [0u32, 1] {
                if let Ok(response) = self.call(
                    Command::new("context_get")
                        .arg('d', depth.to_string())
                        .arg('c', context.to_string()),
                ) {
                    out.extend(response.properties.into_iter().map(|p| p.name));
                }
            }
        } else {
            if self.function_names.is_none() {
                let code = "implode(',', array_merge(get_defined_functions()['user'], get_defined_functions()['internal'], get_declared_classes()))";
                self.function_names = Some(
                    self.call(Command::new("eval").data(code))
                        .ok()
                        .and_then(|r| r.properties.into_iter().next())
                        .and_then(|p| p.value)
                        .map(|v| v.split(',').map(str::to_string).collect())
                        .unwrap_or_default(),
                );
            }
            out.extend(self.function_names.clone().unwrap_or_default());
        }
        let lower = prefix.to_ascii_lowercase();
        out.retain(|name| name.to_ascii_lowercase().starts_with(&lower) && name != prefix);
        out.sort();
        out.dedup();
        out.truncate(200);
        out
    }

    fn stack(&mut self) -> anyhow::Result<Vec<FrameInfo>> {
        let response = self.call(Command::new("stack_get"))?;
        Ok(response
            .stack
            .iter()
            .map(|entry| {
                let path = self.engine_location(&entry.filename);
                // A compiled Blade/Twig template shows its template.
                let mapped = path
                    .as_deref()
                    .and_then(|p| super::templates::template_location(p, entry.lineno));
                let (path, line) = match mapped {
                    Some((template, line)) => (Some(template), line),
                    None => (path, entry.lineno),
                };
                FrameInfo {
                    id: i64::from(entry.level) + 1,
                    name: entry.where_.clone(),
                    code_uri: path.is_none().then(|| entry.filename.clone()),
                    path,
                    line,
                }
            })
            .collect())
    }

    fn scopes(&mut self, frame: i64) -> anyhow::Result<Vec<ScopeInfo>> {
        let depth = self.query_depth(Some(frame))?;
        self.validate_depth(depth)?;
        if self.contexts.is_none() {
            let response = self.call(Command::new("context_names").arg('d', depth.to_string()))?;
            self.contexts = Some(response.contexts);
        }
        let contexts = self.contexts.clone().unwrap_or_default();
        Ok(contexts
            .into_iter()
            .map(|(name, id)| ScopeInfo {
                expensive: id != 0,
                reference: self.handle(Handle::Context { depth, context: id }),
                name,
            })
            .collect())
    }

    fn variables(&mut self, reference: i64) -> anyhow::Result<Vec<VariableInfo>> {
        self.query_depth(None)?;
        let handle = self
            .handles
            .get(&reference)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("stale variables reference {reference}"))?;
        let (properties, depth, context) = match handle {
            Handle::Context { depth, context } => {
                let response = self.call(
                    Command::new("context_get")
                        .arg('d', depth.to_string())
                        .arg('c', context.to_string()),
                )?;
                (response.properties, depth, context)
            }
            Handle::Property {
                depth,
                context,
                fullname,
            } => (
                self.property_children(depth, context, &fullname)?,
                depth,
                context,
            ),
            Handle::Inline(children) => return Ok(self.inline_children(children)),
        };
        for property in &properties {
            if self.scalar_children.len() >= 100_000 {
                break;
            }
            if property.kind == "string" && !property.fullname.is_empty() {
                if let Some(size) = property.size {
                    let name = if property
                        .facet
                        .as_deref()
                        .is_some_and(|f| f.contains("static"))
                    {
                        format!("::{}", property.name)
                    } else {
                        property.name.clone()
                    };
                    self.scalar_children.insert(
                        (reference, name),
                        (depth, context, property.fullname.clone(), size),
                    );
                }
            }
        }
        Ok(properties
            .into_iter()
            .map(|p| self.variable(p, depth, context))
            .collect())
    }

    fn evaluate(
        &mut self,
        expression: &str,
        frame: Option<i64>,
        context: &str,
    ) -> anyhow::Result<VariableInfo> {
        self.evaluate_in_frame(expression, frame, context)
    }

    fn set_variable(
        &mut self,
        reference: i64,
        name: &str,
        value: &str,
    ) -> anyhow::Result<VariableInfo> {
        self.query_depth(None)?;
        let handle = self
            .handles
            .get(&reference)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("stale variables reference {reference}"))?;
        let (depth, context, fullname) = match handle {
            Handle::Context { depth, context } => (depth, context, name.to_string()),
            Handle::Property {
                depth,
                context,
                fullname,
            } => {
                let children = self.property_children(depth, context, &fullname)?;
                let child = children
                    .into_iter()
                    .find(|c| c.name == name)
                    .ok_or_else(|| anyhow::anyhow!("no member {name}"))?;
                (depth, context, child.fullname)
            }
            Handle::Inline(_) => anyhow::bail!("cannot set a value of an expression result"),
        };
        let response = self.call(
            Command::new("property_set")
                .arg('d', depth.to_string())
                .arg('c', context.to_string())
                .arg('n', fullname.clone())
                .data(value),
        )?;
        anyhow::ensure!(
            response.attr("success") != Some("0"),
            "cannot set {fullname} to {value}"
        );
        let response = self.call(
            Command::new("property_get")
                .arg('d', depth.to_string())
                .arg('c', context.to_string())
                .arg('n', fullname),
        )?;
        let property = response
            .properties
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("no value"))?;
        Ok(self.variable(property, depth, context))
    }

    fn exception_info(&self) -> Option<(String, String)> {
        self.exception.clone()
    }

    fn full_value(
        &mut self,
        container: Option<i64>,
        name: &str,
        frame: Option<i64>,
    ) -> anyhow::Result<Value> {
        self.retrieve_full_value(container, name, frame)
    }
    fn source_uri(&mut self, uri: &str) -> anyhow::Result<String> {
        let response = self.call(Command::new("source").arg('f', uri))?;
        Ok(response.text.unwrap_or_default())
    }

    fn source(&mut self, path: &Path) -> anyhow::Result<String> {
        let uri = self.mapper.to_remote(path);
        let response = self.call(Command::new("source").arg('f', uri))?;
        Ok(response.text.unwrap_or_default())
    }

    fn disconnect(&mut self, terminate: bool) {
        if !self.ended && !self.connection.is_closed() {
            let command = Command::new(if terminate { "stop" } else { "detach" });
            let _ = self.connection.call(&command, Duration::from_secs(2));
        }
        self.connection.close();
        self.end();
    }

    fn poll_events(&mut self, timeout: Duration) -> Vec<BackendEvent> {
        let mut wait = timeout;
        while self.events.is_empty() {
            match self.connection.poll(wait) {
                Some(Ok(packet)) => self.handle_packet(packet),
                Some(Err(_)) => self.end(),
                None => break,
            }
            wait = Duration::ZERO;
        }
        // Drain whatever else is already there.
        while let Some(Ok(packet)) = self.connection.poll(Duration::ZERO) {
            self.handle_packet(packet);
        }
        if self.connection.is_closed() {
            self.end();
        }
        self.events.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};

    fn fake_engine(types: &str) -> (DbgpBackend, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let types = types.to_string();
        let engine = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            let init = r#"<init fileuri="file:///test.php" language="PHP" protocol_version="1.0"><engine version="3.4">Xdebug</engine></init>"#;
            write!(stream, "{}\0{init}\0", init.len()).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut commands = Vec::new();
            loop {
                let mut bytes = Vec::new();
                if reader.read_until(0, &mut bytes).unwrap() == 0 {
                    break;
                }
                let command = String::from_utf8(bytes[..bytes.len() - 1].to_vec()).unwrap();
                let tid = command
                    .split_whitespace()
                    .skip_while(|word| *word != "-i")
                    .nth(1)
                    .unwrap()
                    .to_string();
                let name = command.split_whitespace().next().unwrap();
                let response = if name == "feature_get" {
                    format!(
                        r#"<response command="feature_get" transaction_id="{tid}" feature_name="breakpoint_types" supported="1">{types}</response>"#
                    )
                } else if name == "breakpoint_set" {
                    format!(
                        r#"<response command="breakpoint_set" transaction_id="{tid}" id="42"/>"#
                    )
                } else {
                    format!(r#"<response command="{name}" transaction_id="{tid}" success="1"/>"#)
                };
                write!(stream, "{}\0{response}\0", response.len()).unwrap();
                commands.push(command);
            }
            commands
        });
        let (stream, _) = listener.accept().unwrap();
        let connection = DbgpConnection::handshake(stream, Duration::from_secs(2)).unwrap();
        let backend =
            DbgpBackend::new(connection, PathMapper::default(), DbgpOptions::default()).unwrap();
        (backend, engine)
    }

    #[test]
    fn watch_breakpoints_are_negotiated_scoped_and_replaced() {
        let (mut supported, engine) = fake_engine("line call watch exception");
        assert!(supported.supports_data_breakpoints());
        let request = DataBreakpointRequest {
            data_id: "$value".into(),
            access_type: Some("write".into()),
            condition: None,
            hit_condition: Some(">= 2".into()),
        };
        assert!(supported.set_data_breakpoints(std::slice::from_ref(&request))[0].verified);
        assert!(
            !supported.set_data_breakpoints(&[DataBreakpointRequest {
                access_type: Some("read".into()),
                ..request.clone()
            }])[0]
                .verified
        );
        assert!(supported.set_data_breakpoints(&[request])[0].verified);
        drop(supported);
        let commands = engine.join().unwrap();
        assert_eq!(
            commands
                .iter()
                .filter(|c| c.contains("breakpoint_set -i") && c.contains("-t watch"))
                .count(),
            2
        );
        assert_eq!(
            commands
                .iter()
                .filter(|c| c.contains("breakpoint_remove -i") && c.contains("-d 42"))
                .count(),
            1
        );
        assert!(commands
            .iter()
            .any(|c| c.contains("-t watch -n $value -h 2 -o >=")));

        let (mut unsupported, engine) = fake_engine("line call exception");
        let capabilities = unsupported.capabilities();
        assert!(
            capabilities.conditional_breakpoints
                && capabilities.hit_conditions
                && capabilities.logpoints
        );
        assert!(
            capabilities.function_breakpoints
                && capabilities.completions
                && capabilities.set_variable
                && capabilities.exception_info
        );

        assert!(!unsupported.supports_data_breakpoints());
        assert!(
            !unsupported.set_data_breakpoints(&[DataBreakpointRequest {
                data_id: "$value".into(),
                access_type: None,
                condition: None,
                hit_condition: None,
            }])[0]
                .verified
        );
        drop(unsupported);
        assert!(!engine
            .join()
            .unwrap()
            .iter()
            .any(|c| c.contains("-t watch")));
    }

    #[test]
    fn hit_conditions_map_to_xdebug_operators() {
        assert_eq!(hit_condition("5"), Some((">=", "5".into())));
        assert_eq!(hit_condition(">= 3"), Some((">=", "3".into())));
        assert_eq!(hit_condition("== 2"), Some(("==", "2".into())));
        assert_eq!(hit_condition("% 2"), Some(("%", "2".into())));
        assert_eq!(hit_condition("> 3"), Some((">=", "4".into())));
        assert_eq!(hit_condition("often"), None);
    }

    #[test]
    fn log_messages_interpolate_expressions() {
        let text = format_log_message("x={$x} y={$y}! {open", |e| format!("<{e}>"));
        assert_eq!(text, "x=<$x> y=<$y>! {open");
    }
}
