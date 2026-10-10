//! A debug session: launches the debuggee under debugpy and drives the DAP
//! state machine (breakpoints, stepping, frames, variables, watches).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, Sender};
use rustpy_run::{Interpreter, OutputChunk, OutputKind, RunConfig, RunSession};
use serde_json::{json, Value};

use crate::dap::{DapClient, Message};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugState {
    Starting,
    Running,
    Stopped { thread_id: i64, reason: String, description: String },
    Terminated(Option<i32>),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breakpoint {
    pub line: usize,
    pub condition: Option<String>,
    pub log_message: Option<String>,
    pub enabled: bool,
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackFrame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    pub line: usize,
    pub column: usize,
    /// Library / stdlib frame (deemphasized).
    pub is_library: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub name: String,
    pub variables_reference: i64,
    pub expensive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub type_name: String,
    pub variables_reference: i64,
    pub evaluate_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Watch {
    pub expression: String,
    pub result: Option<Variable>,
    pub error: Option<String>,
}

#[derive(Debug)]
enum Pending {
    Initialize,
    Attach,
    SetBreakpoints(PathBuf),
    SetExceptionBreakpoints,
    ConfigurationDone,
    Threads,
    StackTrace,
    Scopes,
    Variables(i64),
    Evaluate(EvalTarget),
    ExceptionInfo,
    Control,
    Disconnect,
}

#[derive(Debug, Clone)]
enum EvalTarget {
    Watch(usize),
    Repl,
    Hover(String),
}

pub struct DebugSession {
    pub id: u64,
    pub name: String,
    pub state: DebugState,
    pub threads: Vec<(i64, String)>,
    pub frames: Vec<StackFrame>,
    pub selected_frame: usize,
    pub scopes: Vec<Scope>,
    pub variables: HashMap<i64, Vec<Variable>>,
    pub watches: Vec<Watch>,
    pub output: Vec<OutputChunk>,
    pub breakpoints: HashMap<PathBuf, Vec<Breakpoint>>,
    pub repl_results: Vec<(String, String)>,
    pub hover_result: Option<(String, Variable)>,
    /// `(exception id, description, details)` of the current exception stop.
    pub exception_info: Option<(String, String, String)>,
    pub exception_breakpoints: Vec<String>,
    pub started: Instant,
    child: Option<Child>,
    client: Option<DapClient>,
    pending: HashMap<u64, Pending>,
    stdio_rx: Receiver<OutputChunk>,
    initialized: bool,
    config_done: bool,
    bp_requests_in_flight: usize,
}

fn free_port() -> anyhow::Result<u16> {
    let l = TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}

/// The debuggee command for `cfg`: `python [opts] script args` becomes
/// `python [opts] -Xfrozen_modules=off -m debugpy --listen 127.0.0.1:PORT
/// --wait-for-client script args` (`-m module` targets stay `-m module`).
/// Interpreter options (`-X dev`, `-O`) go before `-m debugpy`, whose own
/// command line rejects them.
pub fn debug_command(cfg: &RunConfig, interpreter: Option<&Interpreter>, project_root: &Path, port: u16) -> (PathBuf, Vec<String>, PathBuf, std::collections::BTreeMap<String, String>) {
    let (program, args, cwd, env) = RunSession::command_for(cfg, interpreter, project_root);
    let n = RunConfig::split_args(&cfg.interpreter_options).len().min(args.len());
    let (options, target) = args.split_at(n);
    let mut debug_args: Vec<String> = options.to_vec();
    debug_args.extend(["-Xfrozen_modules=off".to_string(), "-m".into(), "debugpy".into(), "--listen".into(), format!("127.0.0.1:{port}"), "--wait-for-client".into()]);
    debug_args.extend(target.iter().cloned());
    (program, debug_args, cwd, env)
}

impl DebugSession {
    /// Launches `cfg` under `python -m debugpy --listen` and connects.
    pub fn launch(id: u64, cfg: &RunConfig, interpreter: Option<&Interpreter>, project_root: &Path, breakpoints: HashMap<PathBuf, Vec<Breakpoint>>, exception_breakpoints: Vec<String>) -> anyhow::Result<DebugSession> {
        let port = free_port()?;
        let (program, debug_args, cwd, env) = debug_command(cfg, interpreter, project_root, port);
        let (tx, rx) = unbounded();
        let mut cmd = Command::new(&program);
        // A "Redirect input from" file replaces the console's input pipe.
        let stdin = rustpy_run::process::config_stdin(cfg, project_root).unwrap_or_else(Stdio::piped);
        cmd.args(&debug_args).current_dir(&cwd).envs(&env).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("Cannot run program \"{}\": {e}", program.display()))?;
        if let Some(out) = child.stdout.take() {
            spawn_reader(out, OutputKind::Stdout, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            spawn_reader(err, OutputKind::Stderr, tx.clone());
        }
        let command_line = std::iter::once(program.to_string_lossy().into_owned()).chain(debug_args.iter().cloned()).collect::<Vec<_>>().join(" ");
        let mut session = DebugSession { id, name: cfg.name.clone(), state: DebugState::Starting, threads: Vec::new(), frames: Vec::new(), selected_frame: 0, scopes: Vec::new(), variables: HashMap::new(), watches: Vec::new(), output: vec![OutputChunk { kind: OutputKind::System, text: format!("{command_line}\n") }], breakpoints, repl_results: Vec::new(), hover_result: None, exception_info: None, exception_breakpoints, started: Instant::now(), child: Some(child), client: None, pending: HashMap::new(), stdio_rx: rx, initialized: false, config_done: false, bp_requests_in_flight: 0 };
        match DapClient::connect(&format!("127.0.0.1:{port}"), Duration::from_secs(20)) {
            Ok(mut client) => {
                let seq = client.request("initialize", json!({ "clientID": "rustpy", "clientName": "RustPy", "adapterID": "debugpy", "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true, "supportsVariableType": true, "supportsVariablePaging": false, "supportsRunInTerminalRequest": false, "locale": "en" }))?;
                session.pending.insert(seq, Pending::Initialize);
                session.client = Some(client);
            }
            Err(e) => {
                session.state = DebugState::Failed(e.to_string());
                session.output.push(OutputChunk { kind: OutputKind::Stderr, text: format!("{e}\nIs debugpy installed for this interpreter? (pip install debugpy)\n") });
            }
        }
        Ok(session)
    }

    fn request(&mut self, command: &str, args: Value, pending: Pending) {
        if std::env::var("RUSTPY_DAP_TRACE").is_ok() {
            eprintln!("DAP -> {command} {args}");
        }
        if let Some(c) = &mut self.client {
            match c.request(command, args) {
                Ok(seq) => {
                    self.pending.insert(seq, pending);
                }
                Err(e) => log::error!("dap request {command} failed: {e}"),
            }
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, DebugState::Terminated(_) | DebugState::Failed(_))
    }

    pub fn is_stopped(&self) -> bool {
        matches!(self.state, DebugState::Stopped { .. })
    }

    fn stopped_thread(&self) -> Option<i64> {
        match &self.state {
            DebugState::Stopped { thread_id, .. } => Some(*thread_id),
            _ => self.threads.first().map(|t| t.0),
        }
    }

    /// Processes incoming messages; returns true if anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(chunk) = self.stdio_rx.try_recv() {
            push_chunk(&mut self.output, chunk);
            changed = true;
        }
        // debugpy ended before the debugger could connect (an option it does not
        // accept, debugpy not installed…): say why now, not when connecting times out.
        if self.state == DebugState::Starting && self.client.as_ref().is_some_and(|c| !c.is_connected()) {
            if let Some(status) = self.child.as_mut().and_then(|c| c.try_wait().ok().flatten()) {
                self.fail_before_connecting(status.code());
                changed = true;
            }
        }
        let messages: Vec<Message> = match &self.client {
            Some(c) => c.incoming.try_iter().collect(),
            None => Vec::new(),
        };
        for m in messages {
            changed = true;
            self.handle(m);
        }
        if let Some(child) = &mut self.child {
            if let Ok(Some(status)) = child.try_wait() {
                if self.is_active() {
                    let code = status.code();
                    self.state = DebugState::Terminated(code);
                    self.output.push(OutputChunk { kind: OutputKind::System, text: format!("\nProcess finished with exit code {}\n", code.unwrap_or(-1)) });
                    changed = true;
                }
            }
        }
        changed
    }

    fn handle(&mut self, m: Message) {
        if std::env::var("RUSTPY_DAP_TRACE").is_ok() {
            eprintln!("DAP <- {m:?}");
        }
        match m {
            Message::Event { event, body } => self.handle_event(&event, body),
            Message::Response { request_seq, command, success, message, body } => {
                let Some(pending) = self.pending.remove(&request_seq) else { return };
                if !success {
                    let msg = message.unwrap_or_else(|| body["error"]["format"].as_str().unwrap_or("request failed").to_string());
                    match pending {
                        Pending::Evaluate(EvalTarget::Watch(i)) => {
                            if let Some(w) = self.watches.get_mut(i) {
                                w.error = Some(msg);
                                w.result = None;
                            }
                        }
                        Pending::Evaluate(EvalTarget::Repl) => self.repl_results.push((command, msg)),
                        Pending::Evaluate(EvalTarget::Hover(_)) => {}
                        Pending::Initialize | Pending::Attach => {
                            self.state = DebugState::Failed(msg.clone());
                            self.output.push(OutputChunk { kind: OutputKind::Stderr, text: format!("{msg}\n") });
                        }
                        _ => self.output.push(OutputChunk { kind: OutputKind::Stderr, text: format!("{command}: {msg}\n") }),
                    }
                    return;
                }
                self.handle_response(pending, body);
            }
            Message::Request { seq, command, .. } => {
                // Reverse requests we don't support.
                if let Some(c) = &mut self.client {
                    let _ = c.respond(seq, &command, false, json!({}));
                }
            }
            Message::ConnectFailed(e) => {
                if self.is_active() {
                    // A debuggee waiting for its debugger would never go on.
                    if let Some(child) = &mut self.child {
                        let _ = child.kill();
                    }
                    self.state = DebugState::Failed(e.clone());
                    self.output.push(OutputChunk { kind: OutputKind::Stderr, text: format!("{e}\nIs debugpy installed for this interpreter? (pip install debugpy)\n") });
                }
            }
        }
    }

    fn handle_event(&mut self, event: &str, body: Value) {
        match event {
            "initialized" => {
                self.initialized = true;
                self.send_all_breakpoints();
                let filters: Vec<String> = self.exception_breakpoints.clone();
                self.request("setExceptionBreakpoints", json!({ "filters": filters }), Pending::SetExceptionBreakpoints);
                self.maybe_configuration_done();
            }
            "stopped" => {
                let thread_id = body["threadId"].as_i64().unwrap_or(0);
                let reason = body["reason"].as_str().unwrap_or("").to_string();
                let description = body["description"].as_str().or_else(|| body["text"].as_str()).unwrap_or("").to_string();
                let is_exception = reason == "exception";
                // debugpy puts the exception class name in `text`; SystemExit and friends never stop.
                let text = body["text"].as_str().unwrap_or("");
                let exc_name = text.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("").rsplit('.').next().unwrap_or("").to_string();
                if is_exception && matches!(exc_name.as_str(), "SystemExit" | "KeyboardInterrupt" | "GeneratorExit") {
                    self.request("continue", json!({ "threadId": thread_id }), Pending::Control);
                    self.state = DebugState::Running;
                    return;
                }
                self.state = DebugState::Stopped { thread_id, reason, description };
                self.frames.clear();
                self.scopes.clear();
                self.variables.clear();
                self.exception_info = None;
                self.selected_frame = 0;
                if is_exception {
                    // Learn the exception type first: SystemExit/KeyboardInterrupt are auto-continued.
                    self.request("exceptionInfo", json!({ "threadId": thread_id }), Pending::ExceptionInfo);
                } else {
                    self.request("threads", json!({}), Pending::Threads);
                    self.request("stackTrace", json!({ "threadId": thread_id, "startFrame": 0, "levels": 100 }), Pending::StackTrace);
                }
            }
            "continued" => {
                if self.is_active() {
                    self.state = DebugState::Running;
                }
            }
            "thread" => {
                let id = body["threadId"].as_i64().unwrap_or(0);
                match body["reason"].as_str() {
                    Some("started") => {
                        if !self.threads.iter().any(|t| t.0 == id) {
                            self.threads.push((id, format!("Thread {id}")));
                        }
                    }
                    Some("exited") => self.threads.retain(|t| t.0 != id),
                    _ => {}
                }
            }
            "output" => {
                let text = body["output"].as_str().unwrap_or("").to_string();
                let kind = match body["category"].as_str() {
                    Some("stderr") => OutputKind::Stderr,
                    Some("console") | Some("important") => OutputKind::System,
                    _ => OutputKind::Stdout,
                };
                // Debuggee stdout/stderr are read from our pipes; only echo adapter messages.
                if kind == OutputKind::System {
                    self.output.push(OutputChunk { kind, text });
                }
            }
            "terminated" => {
                if self.is_active() {
                    self.state = DebugState::Terminated(None);
                }
            }
            "exited" => {
                let code = body["exitCode"].as_i64().map(|c| c as i32);
                self.state = DebugState::Terminated(code);
                self.output.push(OutputChunk { kind: OutputKind::System, text: format!("\nProcess finished with exit code {}\n", code.unwrap_or(-1)) });
            }
            "breakpoint" => {
                let bp = &body["breakpoint"];
                if let (Some(path), Some(line)) = (bp["source"]["path"].as_str(), bp["line"].as_u64()) {
                    if let Some(list) = self.breakpoints.get_mut(Path::new(path)) {
                        if let Some(b) = list.iter_mut().find(|b| b.line == line as usize) {
                            b.verified = bp["verified"].as_bool().unwrap_or(true);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_response(&mut self, pending: Pending, body: Value) {
        match pending {
            Pending::Initialize => {
                self.request("attach", json!({ "justMyCode": false, "redirectOutput": false, "showReturnValue": true, "subProcess": false }), Pending::Attach);
            }
            Pending::Attach => {
                self.state = DebugState::Running;
                self.maybe_configuration_done();
            }
            Pending::SetBreakpoints(path) => {
                self.bp_requests_in_flight = self.bp_requests_in_flight.saturating_sub(1);
                if let (Some(list), Some(result)) = (self.breakpoints.get_mut(&path), body["breakpoints"].as_array()) {
                    for (b, r) in list.iter_mut().filter(|b| b.enabled).zip(result) {
                        b.verified = r["verified"].as_bool().unwrap_or(false);
                        if let Some(l) = r["line"].as_u64() {
                            b.line = l as usize;
                        }
                    }
                }
                self.maybe_configuration_done();
            }
            Pending::SetExceptionBreakpoints => {}
            Pending::ConfigurationDone => {
                if self.state == DebugState::Starting {
                    self.state = DebugState::Running;
                }
            }
            Pending::Threads => {
                if let Some(arr) = body["threads"].as_array() {
                    self.threads = arr.iter().map(|t| (t["id"].as_i64().unwrap_or(0), t["name"].as_str().unwrap_or("Thread").to_string())).collect();
                }
            }
            Pending::StackTrace => {
                if let Some(arr) = body["stackFrames"].as_array() {
                    self.frames = arr
                        .iter()
                        .map(|f| {
                            let path = f["source"]["path"].as_str().map(PathBuf::from);
                            let is_library = f["source"]["presentationHint"].as_str() == Some("deemphasize") || path.as_ref().map(|p| p.to_string_lossy().contains("site-packages") || p.to_string_lossy().contains("/lib/python")).unwrap_or(false);
                            StackFrame { id: f["id"].as_i64().unwrap_or(0), name: f["name"].as_str().unwrap_or("").to_string(), path, line: f["line"].as_u64().unwrap_or(1) as usize, column: f["column"].as_u64().unwrap_or(1) as usize, is_library }
                        })
                        .collect();
                    self.selected_frame = 0;
                    self.request_scopes();
                    self.refresh_watches();
                }
            }
            Pending::Scopes => {
                if let Some(arr) = body["scopes"].as_array() {
                    self.scopes = arr.iter().map(|s| Scope { name: s["name"].as_str().unwrap_or("").to_string(), variables_reference: s["variablesReference"].as_i64().unwrap_or(0), expensive: s["expensive"].as_bool().unwrap_or(false) }).collect();
                    // Expand the first (Locals) scope eagerly.
                    if let Some(first) = self.scopes.first() {
                        let r = first.variables_reference;
                        self.request_variables(r);
                    }
                }
            }
            Pending::Variables(reference) => {
                if let Some(arr) = body["variables"].as_array() {
                    let vars: Vec<Variable> = arr.iter().map(parse_variable).collect();
                    self.variables.insert(reference, vars);
                }
            }
            Pending::Evaluate(target) => {
                let var = Variable { name: String::new(), value: body["result"].as_str().unwrap_or("").to_string(), type_name: body["type"].as_str().unwrap_or("").to_string(), variables_reference: body["variablesReference"].as_i64().unwrap_or(0), evaluate_name: None };
                match target {
                    EvalTarget::Watch(i) => {
                        if let Some(w) = self.watches.get_mut(i) {
                            w.result = Some(Variable { name: w.expression.clone(), ..var });
                            w.error = None;
                        }
                    }
                    EvalTarget::Repl => self.repl_results.push(("result".into(), var.value)),
                    EvalTarget::Hover(expr) => self.hover_result = Some((expr, var)),
                }
            }
            Pending::ExceptionInfo => {
                let raw_id = body["exceptionId"].as_str().or_else(|| body["details"]["typeName"].as_str()).unwrap_or("");
                // debugpy appends a "(note: …)" hint to the class name.
                let id = raw_id.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("").to_string();
                let description = body["description"].as_str().unwrap_or("").to_string();
                let details = body["details"]["stackTrace"].as_str().unwrap_or("").to_string();
                let base = id.rsplit('.').next().unwrap_or(&id).to_string();
                if matches!(base.as_str(), "SystemExit" | "KeyboardInterrupt" | "GeneratorExit") {
                    self.continue_();
                    return;
                }
                self.exception_info = Some((id, description, details));
                if let DebugState::Stopped { thread_id, .. } = self.state {
                    self.request("threads", json!({}), Pending::Threads);
                    self.request("stackTrace", json!({ "threadId": thread_id, "startFrame": 0, "levels": 100 }), Pending::StackTrace);
                }
            }
            Pending::Control | Pending::Disconnect => {}
        }
    }

    fn maybe_configuration_done(&mut self) {
        // The `attach` response only arrives after `configurationDone` (DAP ordering),
        // so do not wait for it here.
        if self.initialized && !self.config_done && self.bp_requests_in_flight == 0 && matches!(self.state, DebugState::Running | DebugState::Starting) {
            self.config_done = true;
            self.request("configurationDone", json!({}), Pending::ConfigurationDone);
        }
    }

    fn send_all_breakpoints(&mut self) {
        let paths: Vec<PathBuf> = self.breakpoints.keys().cloned().collect();
        for p in paths {
            self.send_breakpoints_for(&p);
        }
    }

    fn send_breakpoints_for(&mut self, path: &Path) {
        let list = self.breakpoints.get(path).cloned().unwrap_or_default();
        let bps: Vec<Value> = list
            .iter()
            .filter(|b| b.enabled)
            .map(|b| {
                let mut v = json!({ "line": b.line });
                if let Some(c) = &b.condition {
                    v["condition"] = json!(c);
                }
                if let Some(l) = &b.log_message {
                    v["logMessage"] = json!(l);
                }
                v
            })
            .collect();
        self.bp_requests_in_flight += 1;
        self.request("setBreakpoints", json!({ "source": { "path": path.to_string_lossy() }, "breakpoints": bps }), Pending::SetBreakpoints(path.to_path_buf()));
    }

    /// Replaces the breakpoints of `path` (takes effect immediately when the session is live).
    pub fn set_breakpoints(&mut self, path: &Path, bps: Vec<Breakpoint>) {
        self.breakpoints.insert(path.to_path_buf(), bps);
        if self.initialized {
            self.send_breakpoints_for(path);
        }
    }

    fn request_scopes(&mut self) {
        let Some(frame) = self.frames.get(self.selected_frame) else { return };
        let id = frame.id;
        self.scopes.clear();
        self.request("scopes", json!({ "frameId": id }), Pending::Scopes);
    }

    pub fn request_variables(&mut self, reference: i64) {
        if reference == 0 {
            return;
        }
        self.request("variables", json!({ "variablesReference": reference }), Pending::Variables(reference));
    }

    pub fn select_frame(&mut self, idx: usize) {
        if idx < self.frames.len() {
            self.selected_frame = idx;
            self.variables.clear();
            self.request_scopes();
            self.refresh_watches();
        }
    }

    pub fn current_frame(&self) -> Option<&StackFrame> {
        self.frames.get(self.selected_frame)
    }

    pub fn add_watch(&mut self, expr: &str) {
        self.watches.push(Watch { expression: expr.to_string(), result: None, error: None });
        let i = self.watches.len() - 1;
        self.evaluate_watch(i);
    }

    pub fn remove_watch(&mut self, idx: usize) {
        if idx < self.watches.len() {
            self.watches.remove(idx);
        }
    }

    fn refresh_watches(&mut self) {
        for i in 0..self.watches.len() {
            self.evaluate_watch(i);
        }
    }

    fn evaluate_watch(&mut self, i: usize) {
        let Some(frame) = self.frames.get(self.selected_frame) else { return };
        let (fid, expr) = (frame.id, self.watches[i].expression.clone());
        self.request("evaluate", json!({ "expression": expr, "frameId": fid, "context": "watch" }), Pending::Evaluate(EvalTarget::Watch(i)));
    }

    /// Evaluates in the debug console; the result arrives in `repl_results`.
    pub fn evaluate_repl(&mut self, expr: &str) {
        let fid = self.frames.get(self.selected_frame).map(|f| f.id);
        let mut args = json!({ "expression": expr, "context": "repl" });
        if let Some(f) = fid {
            args["frameId"] = json!(f);
        }
        self.repl_results.push(("input".into(), expr.to_string()));
        self.request("evaluate", args, Pending::Evaluate(EvalTarget::Repl));
    }

    pub fn evaluate_hover(&mut self, expr: &str) {
        let Some(frame) = self.frames.get(self.selected_frame) else { return };
        let fid = frame.id;
        self.request("evaluate", json!({ "expression": expr, "frameId": fid, "context": "hover" }), Pending::Evaluate(EvalTarget::Hover(expr.to_string())));
    }

    pub fn set_variable(&mut self, reference: i64, name: &str, value: &str) {
        self.request("setVariable", json!({ "variablesReference": reference, "name": name, "value": value }), Pending::Control);
        self.request_variables(reference);
    }

    fn control(&mut self, command: &str) {
        let Some(t) = self.stopped_thread() else { return };
        self.request(command, json!({ "threadId": t }), Pending::Control);
        self.state = DebugState::Running;
        self.frames.clear();
    }

    pub fn continue_(&mut self) {
        self.control("continue");
    }
    pub fn step_over(&mut self) {
        self.control("next");
    }
    pub fn step_into(&mut self) {
        self.control("stepIn");
    }
    pub fn step_out(&mut self) {
        self.control("stepOut");
    }
    pub fn pause(&mut self) {
        let t = self.threads.first().map(|t| t.0).unwrap_or(1);
        self.request("pause", json!({ "threadId": t }), Pending::Control);
    }

    /// Terminates the debuggee.
    pub fn stop(&mut self) {
        if self.client.as_ref().is_some_and(|c| !c.is_connected()) {
            // The adapter is not up yet: nothing to tell it, and stop connecting.
            self.client = None;
        } else {
            self.request("disconnect", json!({ "terminateDebuggee": true }), Pending::Disconnect);
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Some(child) = &mut self.child {
            let _ = child.kill();
        }
        if self.is_active() {
            self.state = DebugState::Terminated(None);
        }
    }

    /// Sends `text` to the program's standard input and shows it in the
    /// console, as the Run console does.
    pub fn write_stdin(&mut self, text: &str) {
        use std::io::Write;
        if let Some(child) = &mut self.child {
            if let Some(stdin) = child.stdin.as_mut() {
                let _ = stdin.write_all(text.as_bytes());
                let _ = stdin.flush();
            }
        }
        push_chunk(&mut self.output, OutputChunk { kind: OutputKind::System, text: text.to_string() });
    }

    /// The debuggee exited before the debugger connected: the session failed.
    fn fail_before_connecting(&mut self, code: Option<i32>) {
        // Its last output (the reason) is in the pipes, which close at the exit.
        let deadline = Instant::now() + Duration::from_millis(300);
        while let Ok(chunk) = self.stdio_rx.recv_deadline(deadline) {
            push_chunk(&mut self.output, chunk);
        }
        let (message, hint) = startup_failure(code, &self.output);
        if let Some(hint) = hint {
            self.output.push(OutputChunk { kind: OutputKind::System, text: format!("{hint}\n") });
        }
        self.state = DebugState::Failed(message);
        // No adapter is coming: stop connecting.
        self.client = None;
    }
}

impl Drop for DebugSession {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
        }
    }
}

fn parse_variable(v: &Value) -> Variable {
    Variable { name: v["name"].as_str().unwrap_or("").to_string(), value: v["value"].as_str().unwrap_or("").to_string(), type_name: v["type"].as_str().unwrap_or("").to_string(), variables_reference: v["variablesReference"].as_i64().unwrap_or(0), evaluate_name: v["evaluateName"].as_str().map(str::to_owned) }
}

fn spawn_reader<R: std::io::Read + Send + 'static>(reader: R, kind: OutputKind, tx: Sender<OutputChunk>) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        // Forward what arrives, not whole lines: a prompt such as
        // `input("Name: ")` has no line break and must show while the program
        // waits for the answer.
        let mut pending: Vec<u8> = Vec::new();
        loop {
            let read = match reader.fill_buf() {
                Ok([]) => break,
                Ok(bytes) => {
                    pending.extend_from_slice(bytes);
                    bytes.len()
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            reader.consume(read);
            let text = rustpy_run::process::take_utf8_prefix(&mut pending);
            if !text.is_empty() && tx.send(OutputChunk { kind, text }).is_err() {
                return;
            }
        }
        if !pending.is_empty() {
            let _ = tx.send(OutputChunk { kind, text: String::from_utf8_lossy(&pending).into_owned() });
        }
    });
}

/// Appends program output. Text that continues an unfinished line of the same
/// stream joins it, so a line written in pieces (`print` writes the text and
/// the `\n` separately) stays one chunk.
fn push_chunk(output: &mut Vec<OutputChunk>, chunk: OutputChunk) {
    match output.last_mut() {
        Some(last) if last.kind == chunk.kind && !last.text.ends_with('\n') => last.text.push_str(&chunk.text),
        _ => output.push(chunk),
    }
}

/// Why a debuggee that exited before the debugger connected failed (`code`:
/// its exit code), from the last line it wrote to stderr; and, when debugpy is
/// missing, how to install it.
fn startup_failure(code: Option<i32>, output: &[OutputChunk]) -> (String, Option<&'static str>) {
    let stderr: String = output.iter().filter(|c| c.kind == OutputKind::Stderr).map(|c| c.text.as_str()).collect();
    let mut message = match code {
        Some(code) => format!("debugpy exited with code {code} before the debugger connected"),
        None => "debugpy was terminated before the debugger connected".to_string(),
    };
    if let Some(reason) = stderr.lines().map(str::trim).rfind(|l| !l.is_empty()) {
        message = format!("{message}: {reason}");
    }
    let hint = stderr.contains("No module named debugpy").then_some("Is debugpy installed for this interpreter? (pip install debugpy)");
    (message, hint)
}

#[cfg(test)]
mod console_io_tests {
    use super::*;

    fn chunk(kind: OutputKind, text: &str) -> OutputChunk {
        OutputChunk { kind, text: text.into() }
    }

    #[test]
    fn pieces_of_a_line_join_per_stream() {
        let mut out = vec![chunk(OutputKind::System, "python -m debugpy …\n")];
        for c in [chunk(OutputKind::Stdout, "hello"), chunk(OutputKind::Stdout, "\n"), chunk(OutputKind::Stdout, "Name: "), chunk(OutputKind::System, "Bob\n"), chunk(OutputKind::Stdout, "Hi Bob\n"), chunk(OutputKind::Stderr, "warn"), chunk(OutputKind::Stdout, "x\n")] {
            push_chunk(&mut out, c);
        }
        let texts: Vec<(OutputKind, &str)> = out.iter().map(|c| (c.kind, c.text.as_str())).collect();
        assert_eq!(texts, vec![(OutputKind::System, "python -m debugpy …\n"), (OutputKind::Stdout, "hello\n"), (OutputKind::Stdout, "Name: "), (OutputKind::System, "Bob\n"), (OutputKind::Stdout, "Hi Bob\n"), (OutputKind::Stderr, "warn"), (OutputKind::Stdout, "x\n")]);
    }

    /// A prompt without a line break reaches the console while the program
    /// waits for input, and the answer written to stdin reaches the program.
    #[test]
    fn prompts_arrive_before_the_line_ends() {
        let Ok(py) = which::which("python3") else { return };
        let mut child = Command::new(py)
            .args(["-c", "import sys\nsys.stdout.write('Enter your name: ')\nsys.stdout.flush()\nname = sys.stdin.readline().strip()\nprint(f'Hello, {name}!')\n"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, rx) = unbounded();
        spawn_reader(child.stdout.take().unwrap(), OutputKind::Stdout, tx);
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !out.iter().any(|c: &OutputChunk| c.text.contains("Enter your name: ")) && Instant::now() < deadline {
            if let Ok(c) = rx.recv_timeout(Duration::from_millis(100)) {
                push_chunk(&mut out, c);
            }
        }
        assert_eq!(out.iter().map(|c| c.text.as_str()).collect::<String>(), "Enter your name: ", "the prompt arrives while the program waits");
        assert!(child.try_wait().unwrap().is_none(), "still waiting for input");
        {
            use std::io::Write;
            let stdin = child.stdin.as_mut().unwrap();
            stdin.write_all(b"Bob\n").unwrap();
            stdin.flush().unwrap();
        }
        while let Ok(c) = rx.recv_timeout(Duration::from_secs(20)) {
            push_chunk(&mut out, c);
        }
        assert_eq!(out.iter().map(|c| c.text.as_str()).collect::<String>(), "Enter your name: Hello, Bob!\n");
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn utf8_split_between_reads_is_kept_whole() {
        let Ok(py) = which::which("python3") else { return };
        // `é` is written one byte at a time.
        let mut child = Command::new(py).args(["-c", "import os, time\nfor b in 'é!\\n'.encode():\n    os.write(1, bytes([b]))\n    time.sleep(0.05)\n"]).stdout(Stdio::piped()).spawn().unwrap();
        let (tx, rx) = unbounded();
        spawn_reader(child.stdout.take().unwrap(), OutputKind::Stdout, tx);
        let mut out = Vec::new();
        while let Ok(c) = rx.recv_timeout(Duration::from_secs(20)) {
            push_chunk(&mut out, c);
        }
        assert_eq!(out, vec![chunk(OutputKind::Stdout, "é!\n")]);
        let _ = child.wait();
    }

    #[test]
    fn startup_failures_name_the_reason() {
        let out = [chunk(OutputKind::System, "python3 -m debugpy …\n"), chunk(OutputKind::Stderr, "usage: debugpy …\n"), chunk(OutputKind::Stderr, "Error: unrecognized switch -u\n\n")];
        assert_eq!(startup_failure(Some(2), &out), ("debugpy exited with code 2 before the debugger connected: Error: unrecognized switch -u".to_string(), None));
        let missing = [chunk(OutputKind::Stderr, "/usr/bin/python3: No module named debugpy\n")];
        let (message, hint) = startup_failure(Some(1), &missing);
        assert_eq!(message, "debugpy exited with code 1 before the debugger connected: /usr/bin/python3: No module named debugpy");
        assert!(hint.is_some_and(|h| h.contains("pip install debugpy")));
        assert_eq!(startup_failure(None, &[]).0, "debugpy was terminated before the debugger connected");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_until(s: &mut DebugSession, pred: impl Fn(&DebugSession) -> bool, secs: u64) -> bool {
        let start = Instant::now();
        while start.elapsed().as_secs() < secs {
            s.poll();
            if pred(s) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn breakpoint_stop_variables_and_continue() {
        let Ok(py) = which::which("python3") else { return };
        if Command::new(&py).args(["-c", "import debugpy"]).output().map(|o| !o.status.success()).unwrap_or(true) {
            eprintln!("debugpy not installed; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("prog.py");
        std::fs::write(&script, "import sys\nx = 41\ny = x + 1\nprint('done', y)\nsys.exit(3)\n").unwrap();
        let mut cfg = RunConfig::for_script(&script);
        cfg.interpreter = Some(py);
        let mut bps = HashMap::new();
        bps.insert(script.clone(), vec![Breakpoint { line: 3, condition: None, log_message: None, enabled: true, verified: false }]);
        let mut s = DebugSession::launch(1, &cfg, None, dir.path(), bps, vec!["uncaught".into()]).expect("launch");
        assert!(wait_until(&mut s, |s| s.is_stopped(), 30), "did not stop: state={:?} output={}", s.state, s.output.iter().map(|c| c.text.as_str()).collect::<String>());
        assert!(wait_until(&mut s, |s| !s.frames.is_empty() && !s.scopes.is_empty() && s.variables.values().any(|v| v.iter().any(|x| x.name == "x")), 15), "frames/vars missing");
        let top = &s.frames[0];
        assert_eq!(top.line, 3);
        assert_eq!(top.name, "<module>");
        let locals = s.variables.values().flatten().find(|v| v.name == "x").unwrap().clone();
        assert_eq!(locals.value, "41");
        assert_eq!(locals.type_name, "int");
        s.add_watch("x * 2");
        assert!(wait_until(&mut s, |s| s.watches[0].result.is_some(), 10));
        assert_eq!(s.watches[0].result.as_ref().unwrap().value, "82");
        s.step_over();
        assert!(wait_until(&mut s, |s| s.is_stopped() && s.frames.first().map(|f| f.line == 4).unwrap_or(false), 15), "step over failed: {:?}", s.state);
        s.continue_();
        assert!(wait_until(&mut s, |s| matches!(s.state, DebugState::Terminated(_)), 20), "did not terminate: {:?}", s.state);
        let text: String = s.output.iter().map(|c| c.text.as_str()).collect();
        assert!(text.contains("done 42"), "{text}");
    }

    #[test]
    fn interpreter_options_come_before_debugpy() {
        let root = Path::new("/proj");
        let mut cfg = RunConfig::for_script(Path::new("/proj/app.py"));
        cfg.interpreter = Some(PathBuf::from("/usr/bin/python3"));
        cfg.interpreter_options = "-X dev -O".into();
        cfg.parameters = "--port 80".into();
        let (program, args, _, _) = debug_command(&cfg, None, root, 5678);
        assert_eq!(program, PathBuf::from("/usr/bin/python3"));
        assert_eq!(args, vec!["-X", "dev", "-O", "-Xfrozen_modules=off", "-m", "debugpy", "--listen", "127.0.0.1:5678", "--wait-for-client", "/proj/app.py", "--port", "80"]);
        // A test configuration debugs `-m pytest <node id>`.
        cfg.kind = rustpy_run::RunConfigKind::Pytest { target: "tests/test_a.py::TestK::test_x".into(), keywords: String::new() };
        cfg.interpreter_options.clear();
        cfg.parameters.clear();
        cfg.working_dir = None;
        let (_, args, _, _) = debug_command(&cfg, None, root, 1);
        assert_eq!(args[5..], ["--wait-for-client", "-m", "pytest", "tests/test_a.py::TestK::test_x"]);
    }

    #[test]
    fn debugs_with_interpreter_options_and_redirected_input() {
        let Ok(py) = which::which("python3") else { return };
        if Command::new(&py).args(["-c", "import debugpy"]).output().map(|o| !o.status.success()).unwrap_or(true) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("flags.py");
        std::fs::write(&script, "import sys\nprint('dev', sys.flags.dev_mode, 'input', sys.stdin.read().strip())\n").unwrap();
        std::fs::write(dir.path().join("input.txt"), "from the file\n").unwrap();
        let mut cfg = RunConfig::for_script(&script);
        cfg.interpreter = Some(py);
        cfg.interpreter_options = "-X dev".into();
        cfg.redirect_input = Some(PathBuf::from("input.txt"));
        let mut s = DebugSession::launch(3, &cfg, None, dir.path(), HashMap::new(), vec!["uncaught".into()]).expect("launch");
        let finished = wait_until(&mut s, |s| matches!(s.state, DebugState::Terminated(_) | DebugState::Failed(_)), 30);
        let text: String = s.output.iter().map(|c| c.text.as_str()).collect();
        assert!(finished, "state={:?} output={text}", s.state);
        assert!(text.contains("dev True input from the file"), "{text}");
    }

    #[test]
    fn uncaught_exception_stops_with_info() {
        let Ok(py) = which::which("python3") else { return };
        if Command::new(&py).args(["-c", "import debugpy"]).output().map(|o| !o.status.success()).unwrap_or(true) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("boom.py");
        std::fs::write(&script, "def f():\n    raise ValueError('bad')\nf()\n").unwrap();
        let mut cfg = RunConfig::for_script(&script);
        cfg.interpreter = Some(py);
        let mut s = DebugSession::launch(2, &cfg, None, dir.path(), HashMap::new(), vec!["uncaught".into()]).expect("launch");
        assert!(wait_until(&mut s, |s| s.is_stopped() && s.exception_info.is_some() && !s.frames.is_empty(), 30), "state={:?}", s.state);
        let (id, desc, _) = s.exception_info.clone().unwrap();
        assert!(id.contains("ValueError"), "{id}");
        assert!(desc.contains("bad"), "{desc}");
        assert_eq!(s.frames[0].name, "f");
        s.stop();
        assert!(wait_until(&mut s, |s| !s.is_active(), 10));
    }
}
