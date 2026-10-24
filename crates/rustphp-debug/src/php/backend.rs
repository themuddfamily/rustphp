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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    pub line: usize,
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

/// What the DAP bridge needs from a debug engine.
pub trait DebugBackend: Send {
    /// DAP exception breakpoint filters `(filter, label)`.
    fn exception_filters(&self) -> Vec<(String, String)>;
    fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[BreakpointRequest],
    ) -> Vec<BreakpointResult>;
    fn set_exception_breakpoints(&mut self, filters: &[String]) -> anyhow::Result<()>;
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
    fn source(&mut self, path: &Path) -> anyhow::Result<String>;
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
}

impl Default for DbgpOptions {
    fn default() -> Self {
        DbgpOptions {
            break_at_first_line: false,
            page_size: 100,
            max_children: 1000,
            redirect_output: false,
            resolve_breakpoints: true,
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
    handles: Vec<Handle>,
    running: Option<(u64, Resume)>,
    first_run: bool,
    ended: bool,
    exception: Option<(String, String)>,
    events: VecDeque<BackendEvent>,
    next_bp_id: i64,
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
        Ok(DbgpBackend {
            connection,
            mapper,
            options,
            breakpoints: HashMap::new(),
            exception_ids: Vec::new(),
            contexts: None,
            handles: Vec::new(),
            running: None,
            first_run: true,
            ended: false,
            exception: None,
            events: VecDeque::new(),
            next_bp_id: 1,
        })
    }

    pub fn init(&self) -> &super::dbgp::Init {
        &self.connection.init
    }

    fn call(&mut self, command: Command) -> anyhow::Result<Response> {
        let response = self.connection.call(&command, CALL_TIMEOUT)?;
        if let Some((code, message)) = &response.error {
            anyhow::bail!("{message} (DBGp error {code})");
        }
        Ok(response)
    }

    fn handle(&mut self, handle: Handle) -> i64 {
        self.handles.push(handle);
        self.handles.len() as i64
    }

    fn depth_of(frame: Option<i64>) -> u32 {
        frame.map(|f| (f - 1).max(0) as u32).unwrap_or(0)
    }

    fn variable(&mut self, property: Property, depth: u32, context: u32) -> VariableInfo {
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
            value: property.display(),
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
                self.exception = response.exception.clone();
                let reason = if response.exception.is_some() {
                    "exception"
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
        let uri = self.mapper.to_remote(path);
        let mut set = Vec::new();
        let mut results = Vec::new();
        for request in requested {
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
                .arg('n', request.line.to_string());
            if let Some((op, value)) = request.hit_condition.as_deref().and_then(hit_condition) {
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
                        .unwrap_or(request.line);
                    set.push(SetBreakpoint {
                        engine_id,
                        line: request.line,
                        log_message: request.log_message.clone().filter(|m| !m.trim().is_empty()),
                    });
                    results.push(BreakpointResult {
                        id,
                        verified: true,
                        line: resolved_line,
                        message: None,
                    });
                }
                Err(error) => results.push(BreakpointResult {
                    id,
                    verified: false,
                    line: request.line,
                    message: Some(error.to_string()),
                }),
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
        // Xdebug reads `break` while running only through its control socket
        // (Xdebug 3.3+, `xdebug.control_socket`); try the DBGp socket anyway.
        self.connection.send(&Command::new("break"))?;
        Ok(())
    }

    fn stack(&mut self) -> anyhow::Result<Vec<FrameInfo>> {
        let response = self.call(Command::new("stack_get"))?;
        Ok(response
            .stack
            .iter()
            .map(|entry| FrameInfo {
                id: i64::from(entry.level) + 1,
                name: entry.where_.clone(),
                path: self.engine_location(&entry.filename),
                line: entry.lineno,
            })
            .collect())
    }

    fn scopes(&mut self, frame: i64) -> anyhow::Result<Vec<ScopeInfo>> {
        let depth = Self::depth_of(Some(frame));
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
        let handle = usize::try_from(reference - 1)
            .ok()
            .and_then(|i| self.handles.get(i).cloned())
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
            Handle::Inline(children) => (children, 0, 0),
        };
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
        let depth = Self::depth_of(frame);
        let expression = expression.trim();
        // A variable path is read in the selected frame (eval only sees the top one).
        let simple = expression.starts_with('$') && !expression.contains(['(', ';', '=', ' '])
            || context == "hover" && expression.starts_with('$');
        if simple {
            let response = self.call(
                Command::new("property_get")
                    .arg('d', depth.to_string())
                    .arg('n', expression),
            );
            if let Ok(response) = response {
                if let Some(mut property) = response.properties.into_iter().next() {
                    property.name = expression.to_string();
                    return Ok(self.variable(property, depth, 0));
                }
            }
        }
        let response = self.call(Command::new("eval").data(expression))?;
        let mut property = response
            .properties
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("no result"))?;
        property.name = expression.to_string();
        property.fullname.clear();
        let mut info = self.variable(property, depth, 0);
        info.evaluate_name = Some(expression.to_string());
        Ok(info)
    }

    fn set_variable(
        &mut self,
        reference: i64,
        name: &str,
        value: &str,
    ) -> anyhow::Result<VariableInfo> {
        let handle = usize::try_from(reference - 1)
            .ok()
            .and_then(|i| self.handles.get(i).cloned())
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
