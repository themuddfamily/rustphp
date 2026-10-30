use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
};
#[derive(Default)]
struct Options {
    update_error: Option<u32>,
    remove_error: bool,
    deny_condition: bool,
    list_error: bool,
    omit_id: bool,
    forget_on_second_list: bool,
    status: Option<&'static str>,
}
#[derive(Clone)]
struct Row {
    id: String,
    kind: String,
    uri: String,
    line: usize,
    expression: Option<String>,
    hit: usize,
    op: String,
}
fn xml(row: &Row) -> String {
    format!(
        r#"<breakpoint id="{}" type="{}" state="enabled" resolved="resolved" filename="{}" lineno="{}" hit_count="7" hit_value="{}" hit_condition="{}">{}</breakpoint>"#,
        row.id,
        row.kind,
        row.uri,
        row.line,
        row.hit,
        row.op.replace('>', "&gt;"),
        row.expression
            .as_ref()
            .map_or(String::new(), |e| format!("<expression>{e}</expression>"))
    )
}
type EngineFixture = (
    DbgpBackend,
    std::thread::JoinHandle<(Vec<String>, HashMap<String, Row>)>,
);
fn engine(mut options: Options) -> EngineFixture {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(address).unwrap();
        let init = r#"<init fileuri="file:///test.php" language="PHP" protocol_version="1.0"><engine version="3.4">Xdebug</engine></init>"#;
        write!(stream, "{}\0{init}\0", init.len()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut commands = Vec::new();
        let mut rows: HashMap<String, Row> = HashMap::new();
        for (id, kind) in [
            ("201", "call"),
            ("202", "watch"),
            ("203", "exception"),
            ("204", "line"),
        ] {
            rows.insert(
                id.into(),
                Row {
                    id: id.into(),
                    kind: kind.into(),
                    uri: "file:///unrelated.php".into(),
                    line: 1,
                    expression: None,
                    hit: 0,
                    op: ">=".into(),
                },
            );
        }
        let mut next = 1000;
        let mut lists = 0;
        let mut state = options.status.unwrap_or("starting");
        loop {
            let mut bytes = Vec::new();
            match reader.read_until(0, &mut bytes) {
                Ok(0) | Err(_) => break,
                _ => (),
            };
            let command = String::from_utf8(bytes[..bytes.len() - 1].to_vec()).unwrap();
            let parts: Vec<_> = command.split_whitespace().collect();
            let arg = |flag: &str| {
                parts
                    .iter()
                    .position(|p| *p == flag)
                    .and_then(|i| parts.get(i + 1).copied())
            };
            let name = parts[0];
            let tid = arg("-i").unwrap();
            let mut attrs = String::new();
            let mut body = String::new();
            let mut error = None;
            match name {
                "status" => attrs = format!(r#" status="{state}" reason="ok""#),
                "breakpoint_list" => {
                    lists += 1;
                    if options.list_error {
                        error = Some(4);
                    } else {
                        if options.forget_on_second_list && lists == 2 {
                            rows.retain(|id, _| id.parse::<usize>().unwrap() < 1000);
                        }
                        body = rows.values().map(xml).collect::<String>();
                    }
                }
                "breakpoint_set" => {
                    let expression = command.split_once(" -- ").map(|(_, data)| {
                        String::from_utf8(super::super::super::dbgp::base64_decode(data).unwrap())
                            .unwrap()
                    });
                    if options.deny_condition && expression.as_deref() == Some("deny") {
                        error = Some(207);
                    } else {
                        let id = next.to_string();
                        next += 1;
                        let row = Row {
                            id: id.clone(),
                            kind: arg("-t").unwrap().into(),
                            uri: arg("-f").unwrap().into(),
                            line: arg("-n").unwrap().parse().unwrap(),
                            expression,
                            hit: arg("-h").and_then(|v| v.parse().ok()).unwrap_or(0),
                            op: arg("-o").unwrap_or(">=").into(),
                        };
                        rows.insert(id.clone(), row);
                        if options.omit_id {
                            options.omit_id = false;
                        } else {
                            attrs = format!(r#" id="{id}" resolved="resolved""#);
                        }
                    }
                }
                "breakpoint_update" => {
                    if let Some(code) = options.update_error {
                        error = Some(code);
                    } else if let Some(row) = rows.get_mut(arg("-d").unwrap()) {
                        row.line = arg("-n").unwrap().parse().unwrap();
                        row.hit = arg("-h").unwrap().parse().unwrap();
                        row.op = arg("-o").unwrap().into();
                        body = xml(row);
                    } else {
                        error = Some(205);
                    }
                }
                "breakpoint_remove" => {
                    if options.remove_error {
                        error = Some(207);
                    } else if rows.remove(arg("-d").unwrap()).is_none() {
                        error = Some(205);
                    }
                }
                "run" | "step_into" => {
                    state = "break";
                    attrs = " status=\"break\" reason=\"ok\"".into();
                }
                _ => (),
            }
            if let Some(code) = error {
                body =
                    format!(r#"<error code="{code}"><message>fixture rejection</message></error>"#);
            }
            let response = format!(
                r#"<response command="{name}" transaction_id="{tid}"{attrs}>{body}</response>"#
            );
            write!(stream, "{}\0{response}\0", response.len()).unwrap();
            commands.push(command);
        }
        (commands, rows)
    });
    let (stream, _) = listener.accept().unwrap();
    let connection = DbgpConnection::handshake(stream, Duration::from_secs(2)).unwrap();
    (
        DbgpBackend::new(connection, PathMapper::default(), DbgpOptions::default()).unwrap(),
        worker,
    )
}
fn request(line: usize, condition: Option<&str>, hit: Option<&str>) -> BreakpointRequest {
    BreakpointRequest {
        line,
        condition: condition.map(str::to_owned),
        hit_condition: hit.map(str::to_owned),
        log_message: None,
    }
}
#[test]
fn real_setter_uses_list_and_update_preserving_ids_and_unrelated_engine_breakpoints() {
    let (mut backend, worker) = engine(Options::default());
    let path = Path::new("/test.php");
    let first = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    assert!(first.verified);
    let second = backend
        .set_breakpoints(path, &[request(12, None, Some("3"))])
        .remove(0);
    assert!(second.verified);
    assert_eq!(first.id, second.id);
    assert_eq!(backend.breakpoints[path][0].engine_id, "1000");
    backend.set_breakpoints(path, &[]);
    drop(backend);
    let (commands, rows) = worker.join().unwrap();
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.starts_with("breakpoint_set"))
            .count(),
        1
    );
    let update = commands
        .iter()
        .find(|c| c.starts_with("breakpoint_update"))
        .unwrap();
    assert!(update.contains("-d 1000"));
    assert!(update.contains("-n 12"));
    assert!(update.contains("-h 3"));
    assert!(!update.contains(" -- "));
    assert_eq!(rows.len(), 4);
    for id in ["201", "202", "203", "204"] {
        assert!(rows.contains_key(id));
    }
}
#[test]
fn changed_conditions_use_acknowledged_replacement_and_restore_the_old_on_rejected_creation() {
    let (mut backend, worker) = engine(Options {
        deny_condition: true,
        ..Options::default()
    });
    let path = Path::new("/test.php");
    let first = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    let failed = backend
        .set_breakpoints(path, &[request(10, Some("deny"), None)])
        .remove(0);
    assert!(!failed.verified);
    assert_eq!(failed.id, first.id);
    assert!(failed.message.unwrap().contains("restored"));
    assert_eq!(backend.breakpoints[path].len(), 1);
    assert_eq!(backend.breakpoints[path][0].condition, None);
    drop(backend);
    let (commands, rows) = worker.join().unwrap();
    assert_eq!(
        rows.values()
            .filter(|r| r.uri == "file:///test.php")
            .count(),
        1
    );
    assert!(!commands.iter().any(|c| c.starts_with("breakpoint_update")));
}
#[test]
fn acknowledged_update_and_remove_failures_retain_installed_ownership_without_retries() {
    let (mut backend, worker) = engine(Options {
        update_error: Some(207),
        remove_error: true,
        ..Options::default()
    });
    let path = Path::new("/test.php");
    let first = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    let failed = backend
        .set_breakpoints(path, &[request(20, None, None)])
        .remove(0);
    assert!(!failed.verified);
    assert_eq!(failed.id, first.id);
    assert_eq!(backend.breakpoints[path][0].engine_line, 10);
    backend.set_breakpoints(path, &[]);
    assert_eq!(backend.breakpoints[path].len(), 1);
    drop(backend);
    let (commands, rows) = worker.join().unwrap();
    assert!(rows.contains_key("1000"));
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.starts_with("breakpoint_set"))
            .count(),
        1
    );
}
#[test]
fn proven_unsupported_update_falls_back_to_replacement_but_preserves_client_id() {
    let (mut backend, worker) = engine(Options {
        update_error: Some(4),
        ..Options::default()
    });
    let path = Path::new("/test.php");
    let first = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    let second = backend
        .set_breakpoints(path, &[request(11, None, None)])
        .remove(0);
    assert!(second.verified);
    assert_eq!(first.id, second.id);
    assert_eq!(backend.breakpoints[path][0].engine_id, "1001");
    drop(backend);
    let (_, rows) = worker.join().unwrap();
    assert!(!rows.contains_key("1000"));
    assert!(rows.contains_key("1001"));
}
#[test]
fn unacknowledged_creation_is_recovered_from_inventory_without_duplicate_installation() {
    let (mut backend, worker) = engine(Options {
        omit_id: true,
        ..Options::default()
    });
    let path = Path::new("/test.php");
    let first = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    assert!(!first.verified);
    assert!(backend.uncertain_creation.is_some());
    let second = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    assert!(second.verified);
    assert_eq!(first.id, second.id);
    drop(backend);
    let (commands, rows) = worker.join().unwrap();
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.starts_with("breakpoint_set"))
            .count(),
        1
    );
    assert_eq!(
        rows.values()
            .filter(|r| r.uri == "file:///test.php")
            .count(),
        1
    );
}
#[test]
fn missing_owned_breakpoint_is_recreated_with_stable_client_id_and_foreign_ids_survive() {
    let (mut backend, worker) = engine(Options {
        forget_on_second_list: true,
        ..Options::default()
    });
    let path = Path::new("/test.php");
    let first = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    let second = backend
        .set_breakpoints(path, &[request(10, None, None)])
        .remove(0);
    assert!(second.verified);
    assert_eq!(first.id, second.id);
    drop(backend);
    let (_, rows) = worker.join().unwrap();
    for id in ["201", "202", "203", "204"] {
        assert!(rows.contains_key(id));
    }
    assert!(rows.contains_key("1001"));
}
#[test]
fn status_starting_never_fabricates_pause_and_no_synchronous_commands_run_during_execution() {
    let (mut backend, worker) = engine(Options::default());
    assert_eq!(backend.engine_status, Some(ExecutionStatus::Starting));
    assert!(backend.events.is_empty());
    backend.resume(Resume::Continue).unwrap();
    assert!(backend.refresh_engine_status().is_err());
    assert!(
        !backend.set_breakpoints(Path::new("/test.php"), &[request(10, None, None)])[0].verified
    );
    // Drain the rejection warning, then the queued continuation reply.
    backend.poll_events(Duration::from_secs(1));
    backend.poll_events(Duration::from_secs(1));
    assert_eq!(backend.engine_status, Some(ExecutionStatus::Break));
    drop(backend);
    let (commands, _) = worker.join().unwrap();
    let run = commands.iter().position(|c| c.starts_with("run ")).unwrap();
    assert!(commands[run + 1..].iter().all(|c| c.starts_with("status ")));
}
#[test]
fn terminal_status_and_inventory_failure_are_explicit_and_never_mutate_breakpoints() {
    for status in ["stopped", "detached"] {
        let (mut backend, worker) = engine(Options {
            status: Some(status),
            ..Options::default()
        });
        assert!(backend.ended);
        assert!(backend
            .events
            .iter()
            .any(|e| matches!(e, BackendEvent::Terminated)));
        assert!(
            !backend.set_breakpoints(Path::new("/test.php"), &[request(1, None, None)])[0].verified
        );
        drop(backend);
        let (commands, _) = worker.join().unwrap();
        assert!(!commands.iter().any(|c| c.starts_with("breakpoint_")));
    }
    let (mut backend, worker) = engine(Options {
        list_error: true,
        ..Options::default()
    });
    assert!(
        !backend.set_breakpoints(Path::new("/test.php"), &[request(1, None, None)])[0].verified
    );
    drop(backend);
    let (commands, _) = worker.join().unwrap();
    assert!(!commands.iter().any(|c| c.starts_with("breakpoint_set")));
}
#[test]
fn notification_uses_stable_client_id_and_resolved_location_for_logpoints() {
    let (mut backend, worker) = engine(Options::default());
    let path = Path::new("/test.php");
    let mut r = request(10, None, None);
    r.log_message = Some("hello".into());
    let first = backend.set_breakpoints(path, &[r]).remove(0);
    backend.handle_packet(Packet::Notify {
        name: "breakpoint_resolved".into(),
        breakpoint: Some(BreakpointInfo {
            id: "1000".into(),
            lineno: Some(14),
            ..Default::default()
        }),
        message: None,
    });
    assert_eq!(backend.logpoint_at(path, 14), Some("hello".into()));
    assert!(backend.events.iter().any(|e|matches!(e,BackendEvent::BreakpointChanged(bp,p) if bp.id==first.id&&bp.line==14&&p==path)));
    drop(backend);
    worker.join().unwrap();
}

#[test]
fn same_conditional_expression_and_log_edits_preserve_the_native_breakpoint() {
    let (mut backend, worker) = engine(Options::default());
    let path = Path::new("/test.php");
    let first = backend
        .set_breakpoints(path, &[request(10, Some("check"), Some("2"))])
        .remove(0);
    let mut r = request(10, Some("check"), Some("2"));
    r.log_message = Some("changed".into());
    assert_eq!(backend.set_breakpoints(path, &[r]).remove(0).id, first.id);
    assert_eq!(backend.logpoint_at(path, 10), Some("changed".into()));
    let last = backend
        .set_breakpoints(path, &[request(10, Some("check"), Some("% 3"))])
        .remove(0);
    assert_eq!(last.id, first.id);
    assert!(last.verified);
    drop(backend);
    let (commands, rows) = worker.join().unwrap();
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.starts_with("breakpoint_set"))
            .count(),
        1
    );
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.starts_with("breakpoint_update"))
            .count(),
        1
    );
    assert_eq!(rows["1000"].expression.as_deref(), Some("check"));
}
