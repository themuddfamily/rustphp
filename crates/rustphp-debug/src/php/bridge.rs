//! A Debug Adapter Protocol server in front of a [`DebugBackend`]: the IDE's
//! debugger (breakpoints, frames, variables, watches, stepping, the Debug
//! tool window — all built on [`crate::DebugSession`]'s DAP client) drives
//! PHP engines through it, so no debugger UI is duplicated for PHP.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError};
use serde_json::{json, Value};

use super::backend::{
    BackendEvent, BreakpointRequest, DataBreakpointRequest, DebugBackend, Resume,
};

/// The thread id the bridge reports (PHP requests are single-threaded).
pub const THREAD_ID: i64 = 1;

/// Starts the bridge on an ephemeral loopback port and returns the port.
/// The bridge serves one DAP client and ends with the debug session.
pub fn start_bridge(backend: Box<dyn DebugBackend>, name: String) -> anyhow::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new()
        .name("php-dap-bridge".into())
        .spawn(move || {
            if let Err(error) = serve(listener, backend, &name) {
                log::warn!("PHP debug bridge: {error}");
            }
        })?;
    Ok(port)
}

/// Reads `Content-Length` framed DAP messages.
fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let mut body = vec![0; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn request_error_body(reason: &str) -> Value {
    json!({"error":{"id":1001,"format":"{reason}","variables":{"reason":reason},"showUser":true}})
}

struct Writer {
    stream: TcpStream,
    seq: i64,
}

impl Writer {
    fn send(&mut self, mut message: Value) {
        self.seq += 1;
        message["seq"] = json!(self.seq);
        let body = message.to_string();
        let _ = self
            .stream
            .write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
    }

    fn respond(&mut self, request: &Value, result: anyhow::Result<Value>) {
        let mut response = json!({
            "type": "response",
            "request_seq": request["seq"],
            "command": request["command"],
        });
        match result {
            Ok(body) => {
                response["success"] = json!(true);
                response["body"] = body;
            }
            Err(error) => {
                response["success"] = json!(false);
                response["message"] = json!(error.to_string());
                response["body"] = request_error_body(&error.to_string());
            }
        }
        self.send(response);
    }

    fn event(&mut self, event: &str, body: Value) {
        self.send(json!({"type": "event", "event": event, "body": body}));
    }
}

fn source(path: Option<&PathBuf>, fallback: &str) -> Value {
    match path {
        Some(path) => json!({
            "path": path,
            "name": path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }),
        None => json!({ "name": fallback }),
    }
}

fn serve(
    listener: TcpListener,
    mut backend: Box<dyn DebugBackend>,
    name: &str,
) -> anyhow::Result<()> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    backend.disconnect(false);
                    anyhow::bail!("no DAP client connected");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    };
    stream.set_nonblocking(false)?;
    let _ = stream.set_nodelay(true);
    let mut writer = Writer {
        stream: stream.try_clone()?,
        seq: 0,
    };
    let (tx, requests) = unbounded::<Value>();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        while let Some(message) = read_message(&mut reader) {
            if tx.send(message).is_err() {
                break;
            }
        }
    });
    run_loop(&mut writer, &requests, backend.as_mut(), name);
    Ok(())
}

fn run_loop(
    writer: &mut Writer,
    requests: &Receiver<Value>,
    backend: &mut dyn DebugBackend,
    name: &str,
) {
    let mut terminated = false;
    // Engine URIs of eval'd code, by DAP `sourceReference` (index + 1).
    let mut sources: Vec<String> = Vec::new();
    loop {
        let request = match requests.recv_timeout(Duration::from_millis(15)) {
            Ok(r) => Some(r),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                backend.disconnect(true);
                return;
            }
        };
        if let Some(request) = request {
            if request["type"] == "request" {
                let command = request["command"].as_str().unwrap_or("").to_string();
                let result = handle(&command, &request["arguments"], backend, name, &mut sources);
                let done = matches!(command.as_str(), "disconnect");
                writer.respond(&request, result);
                if command == "initialize" {
                    writer.event("initialized", json!({}));
                }
                if command == "terminate" && !terminated {
                    terminated = true;
                    writer.event("terminated", json!({}));
                }
                if done {
                    return;
                }
            }
        }
        for event in backend.poll_events(Duration::ZERO) {
            match event {
                BackendEvent::Stopped {
                    reason,
                    description,
                    text,
                } => {
                    let mut body = json!({
                        "reason": reason,
                        "threadId": THREAD_ID,
                        "allThreadsStopped": true,
                    });
                    if let Some(d) = description {
                        body["description"] = json!(d);
                    }
                    if let Some(t) = text {
                        body["text"] = json!(t);
                    }
                    writer.event("stopped", body);
                }
                BackendEvent::Output { category, text } => {
                    writer.event("output", json!({"category": category, "output": text}))
                }
                BackendEvent::BreakpointChanged(result, path) => writer.event(
                    "breakpoint",
                    json!({
                        "reason": "changed",
                        "breakpoint": {
                            "id": result.id,
                            "verified": result.verified,
                            "line": result.line,
                            "source": {"path": path},
                        }
                    }),
                ),
                BackendEvent::Terminated => {
                    if !terminated {
                        terminated = true;
                        writer.event("terminated", json!({}));
                    }
                }
            }
        }
    }
}

pub(super) fn handle(
    command: &str,
    args: &Value,
    backend: &mut dyn DebugBackend,
    name: &str,
    sources: &mut Vec<String>,
) -> anyhow::Result<Value> {
    let frame = match args.get("frameId").filter(|value| !value.is_null()) {
        Some(value) => Some(
            value
                .as_i64()
                .filter(|frame| *frame > 0)
                .ok_or_else(|| anyhow::anyhow!("Invalid requested PHP stack frame"))?,
        ),
        None => None,
    };
    let capabilities = backend.capabilities();
    Ok(match command {
        "initialize" => json!({
            "supportsConfigurationDoneRequest": true,
            "supportsConditionalBreakpoints": capabilities.conditional_breakpoints,
            "supportsHitConditionalBreakpoints": capabilities.hit_conditions,
            "supportsLogPoints": capabilities.logpoints,
            "supportsEvaluateForHovers": capabilities.evaluate_for_hovers,
            "supportsSetVariable": capabilities.set_variable,
            "supportsExceptionInfoRequest": capabilities.exception_info,
            "supportsTerminateRequest": true,
            "supportsFunctionBreakpoints": capabilities.function_breakpoints,
            "supportsDataBreakpoints": backend.supports_data_breakpoints(),
            "supportsCompletionsRequest": capabilities.completions,
            "completionTriggerCharacters": ["$", ">", ":"],
            "exceptionBreakpointFilters": backend
                .exception_filters()
                .into_iter()
                .map(|(filter, label)| json!({"filter": filter, "label": label, "default": false}))
                .collect::<Vec<_>>(),
        }),
        "attach" | "launch" => json!({}),
        "threads" => json!({"threads": [{"id": THREAD_ID, "name": name}]}),
        "setBreakpoints" => {
            let path = PathBuf::from(args["source"]["path"].as_str().unwrap_or_default());
            let text = |v: &Value| v.as_str().map(str::to_string);
            let requested: Vec<BreakpointRequest> = args["breakpoints"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|b| BreakpointRequest {
                            line: b["line"].as_u64().unwrap_or(0) as usize,
                            condition: text(&b["condition"]),
                            hit_condition: text(&b["hitCondition"]),
                            log_message: text(&b["logMessage"]),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let results = backend.set_breakpoints(&path, &requested);
            json!({"breakpoints": results.iter().map(|r| {
                let mut v = json!({"id": r.id, "verified": r.verified, "line": r.line, "source": {"path": path}});
                if let Some(m) = &r.message { v["message"] = json!(m); }
                v
            }).collect::<Vec<_>>()})
        }
        "setExceptionBreakpoints" => {
            let mut filters: Vec<String> = args["filters"]
                .as_array()
                .map(|f| {
                    f.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            // Exception classes: `exceptionOptions` paths below the root category.
            for option in args["exceptionOptions"].as_array().into_iter().flatten() {
                let path = option["path"].as_array().cloned().unwrap_or_default();
                for name in path
                    .iter()
                    .skip(1)
                    .flat_map(|p| p["names"].as_array().cloned().unwrap_or_default())
                    .filter_map(|n| n.as_str().map(str::to_string))
                {
                    if !filters.contains(&name) {
                        filters.push(name);
                    }
                }
            }
            backend.set_exception_breakpoints(&filters)?;
            json!({})
        }
        "setFunctionBreakpoints" => {
            let names: Vec<String> = args["breakpoints"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|b| b["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let results = backend.set_function_breakpoints(&names);
            json!({"breakpoints": results.iter().map(|r| {
                let mut v = json!({"id": r.id, "verified": r.verified});
                if let Some(m) = &r.message { v["message"] = json!(m); }
                v
            }).collect::<Vec<_>>()})
        }
        "rustphp/fullValue" => backend.full_value(
            args["container"].as_i64(),
            args["name"].as_str().unwrap_or_default(),
            args["frameId"].as_i64(),
        )?,
        "dataBreakpointInfo" => {
            let name = args["name"].as_str().unwrap_or_default();
            let reference = args["variablesReference"].as_i64().unwrap_or(0);
            let data_id = backend.data_breakpoint_info(reference, name);
            json!({
                "dataId": data_id,
                "description": if data_id.is_some() { name.to_string() } else if !backend.supports_data_breakpoints() {
                    "the DBGp engine does not advertise watch breakpoints".into()
                } else {
                    format!("{name} is not a watchable DBGp property")
                },
                "accessTypes": if data_id.is_some() { vec!["write"] } else { vec![] },
                "canPersist": false,
            })
        }
        "setDataBreakpoints" => {
            let requests: Vec<DataBreakpointRequest> = args["breakpoints"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|item| DataBreakpointRequest {
                            data_id: item["dataId"].as_str().unwrap_or_default().to_string(),
                            access_type: item["accessType"].as_str().map(str::to_string),
                            condition: item["condition"].as_str().map(str::to_string),
                            hit_condition: item["hitCondition"].as_str().map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({"breakpoints": backend.set_data_breakpoints(&requests).iter().map(|result| {
                let mut breakpoint = json!({"id": result.id, "verified": result.verified});
                if let Some(message) = &result.message { breakpoint["message"] = json!(message); }
                breakpoint
            }).collect::<Vec<_>>()})
        }
        "completions" => {
            anyhow::ensure!(
                capabilities.completions,
                "This PHP debugger backend does not support completions"
            );
            let text = args["text"].as_str().unwrap_or_default();
            let line = args["line"].as_u64().unwrap_or(1) as usize;
            let column = args["column"].as_u64().map(|c| c as usize);
            let before = completion_input(text, line, column);
            let (start, prefix) = completion_prefix(&before);
            let member = prefix.contains("->");
            let items = backend.completions(frame, &prefix);
            json!({"targets": items.iter().map(|label| json!({
                "label": label,
                "text": label,
                "start": before[..start].chars().count(),
                "length": before[start..].chars().count(),
                "type": if member { "field" } else if label.starts_with('$') { "variable" } else { "function" },
            })).collect::<Vec<_>>()})
        }
        "configurationDone" => {
            backend.configuration_done()?;
            json!({})
        }
        "continue" => {
            backend.resume(Resume::Continue)?;
            json!({"allThreadsContinued": true})
        }
        "next" => {
            backend.resume(Resume::StepOver)?;
            json!({})
        }
        "stepIn" => {
            backend.resume(Resume::StepInto)?;
            json!({})
        }
        "stepOut" => {
            backend.resume(Resume::StepOut)?;
            json!({})
        }
        "pause" => {
            backend.pause()?;
            json!({})
        }
        "stackTrace" => {
            let frames = backend.stack()?;
            let start = args["startFrame"].as_u64().unwrap_or(0) as usize;
            let levels = args["levels"].as_u64().filter(|l| *l > 0).unwrap_or(10_000) as usize;
            let total = frames.len();
            json!({
                "stackFrames": frames.iter().skip(start).take(levels).map(|f| {
                    let source = match (&f.path, &f.code_uri) {
                        (None, Some(uri)) => {
                            let reference = match sources.iter().position(|s| s == uri) {
                                Some(i) => i + 1,
                                None => {
                                    sources.push(uri.clone());
                                    sources.len()
                                }
                            };
                            json!({"name": format!("eval'd code ({uri})"), "sourceReference": reference})
                        }
                        _ => source(f.path.as_ref(), &f.name),
                    };
                    json!({"id": f.id, "name": f.name, "line": f.line, "column": 1, "source": source})
                }).collect::<Vec<_>>(),
                "totalFrames": total,
            })
        }
        "scopes" => {
            let scopes = backend.scopes(frame.unwrap_or(1))?;
            json!({"scopes": scopes.iter().map(|s| json!({
                "name": s.name,
                "variablesReference": s.reference,
                "expensive": s.expensive,
            })).collect::<Vec<_>>()})
        }
        "variables" => {
            let reference = args["variablesReference"].as_i64().unwrap_or(0);
            let variables = backend.variables(reference)?;
            let start = args["start"].as_u64().unwrap_or(0) as usize;
            let count = args["count"]
                .as_u64()
                .filter(|c| *c > 0)
                .unwrap_or(u64::MAX) as usize;
            json!({"variables": variables.iter().skip(start).take(count).map(|v| v.to_dap()).collect::<Vec<_>>()})
        }
        "evaluate" => {
            let expression = args["expression"].as_str().unwrap_or_default();
            let context = args["context"].as_str().unwrap_or("repl");
            let result = backend.evaluate(expression, frame, context)?;
            json!({
                "result": result.value,
                "type": result.kind,
                "variablesReference": result.reference,
            })
        }
        "setVariable" => {
            let result = backend.set_variable(
                args["variablesReference"].as_i64().unwrap_or(0),
                args["name"].as_str().unwrap_or_default(),
                args["value"].as_str().unwrap_or_default(),
            )?;
            json!({"value": result.value, "type": result.kind, "variablesReference": result.reference})
        }
        "exceptionInfo" => {
            let (id, description) = backend
                .exception_info()
                .ok_or_else(|| anyhow::anyhow!("not stopped on an exception"))?;
            json!({"exceptionId": id, "description": description, "breakMode": "always"})
        }
        "source" => {
            let reference = args["sourceReference"]
                .as_u64()
                .or_else(|| args["source"]["sourceReference"].as_u64())
                .unwrap_or(0) as usize;
            if reference > 0 {
                let uri = sources
                    .get(reference - 1)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("unknown source {reference}"))?;
                json!({"content": backend.source_uri(&uri)?})
            } else {
                let path = PathBuf::from(args["source"]["path"].as_str().unwrap_or_default());
                json!({"content": backend.source(&path)?})
            }
        }
        "disconnect" => {
            // Stop in the IDE ends the PHP request (as in the reference IDE); the
            // DAP client asks to keep attach-mode debuggees running, but a
            // PHP script left without its debugger would only run to its end.
            let _ = args["terminateDebuggee"].as_bool();
            backend.disconnect(true);
            json!({})
        }
        "terminate" => {
            backend.disconnect(true);
            json!({})
        }
        other => anyhow::bail!("{other} is not supported by the PHP debugger"),
    })
}

/// What the backend completes for the text `before` the cursor: the
/// identifier being typed (byte offset `start`), or, after `->`, the whole
/// non-executing property path with the partial member name
/// (`$this->items->co`) so the frame's object members can be listed.
fn completion_prefix(before: &str) -> (usize, String) {
    let after = |i: usize| i + before[i..].chars().next().map_or(1, char::len_utf8);
    let start = before
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '\\'))
        .map_or(0, after);
    let head = before[..start].trim_end();
    if head.ends_with("->") {
        let path_start = head
            .rfind(|c: char| {
                !(c.is_alphanumeric()
                    || matches!(c, '_' | '$' | '-' | '>' | '[' | ']' | '\'' | '"'))
            })
            .map_or(0, |i| {
                i + head[i..].chars().next().map_or(1, char::len_utf8)
            });
        let path = &head[path_start..];
        if path.starts_with('$') {
            return (start, format!("{path}{}", &before[start..]));
        }
    }
    (start, before[start..].to_string())
}

fn completion_input(text: &str, line: usize, column: Option<usize>) -> String {
    let source_line = text.split('\n').nth(line.saturating_sub(1)).unwrap_or("");
    source_line
        .chars()
        .take(
            column
                .unwrap_or(source_line.chars().count() + 1)
                .saturating_sub(1),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_completion_prefix_carries_the_property_path_before_the_arrow() {
        assert_eq!(completion_prefix("echo $th"), (5, "$th".into()));
        assert_eq!(completion_prefix("$this->co"), (7, "$this->co".into()));
        assert_eq!(completion_prefix("1 + $this->"), (11, "$this->".into()));
        assert_eq!(
            completion_prefix("f($order->items['a']->na"),
            (22, "$order->items['a']->na".into())
        );
        // Not a plain variable path: only the identifier is completed.
        assert_eq!(completion_prefix("make()->na"), (8, "na".into()));
        assert_eq!(completion_prefix("App\\Ser"), (0, "App\\Ser".into()));
        assert_eq!(completion_prefix(""), (0, String::new()));
    }

    #[test]
    fn php_console_completion_uses_the_requested_line_and_character_column() {
        let text = "$first = 1;\n$théme + $other";
        assert_eq!(completion_input(text, 2, Some(7)), "$théme");
        assert_eq!(completion_input(text, 2, None), "$théme + $other");
        assert_eq!(completion_input(text, 3, Some(1)), "");
    }

    #[test]
    fn backend_scope_failures_have_client_visible_structured_errors() {
        let body = request_error_body(
            "Zend Debugger cannot evaluate the requested non-current stack frame",
        );
        assert_eq!(body["error"]["showUser"], true);
        assert_eq!(
            body["error"]["variables"]["reason"],
            "Zend Debugger cannot evaluate the requested non-current stack frame"
        );
    }

    #[test]
    fn reads_framed_messages() {
        let body = r#"{"seq":1,"type":"request","command":"threads"}"#;
        let text = format!("Content-Length: {}\r\nX: y\r\n\r\n{body}", body.len());
        let mut reader = BufReader::new(text.as_bytes());
        let message = read_message(&mut reader).unwrap();
        assert_eq!(message["command"], "threads");
        assert!(read_message(&mut reader).is_none());
    }
}
