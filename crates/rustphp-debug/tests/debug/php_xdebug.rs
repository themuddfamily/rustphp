//! End-to-end tests against a real `php` with Xdebug (skipped when either is
//! missing). Xdebug may be installed but disabled: it is loaded with
//! `-dzend_extension=xdebug` only for these runs.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustphp_debug::php::backend::{BackendEvent, BreakpointRequest, Resume};
use rustphp_debug::php::launch::{
    debug_environment, xdebug_available, xdebug_extension_to_load, DebuggerKind,
};
use rustphp_debug::php::{DbgpBackend, DbgpOptions, DebugBackend, PathMapper, XdebugListener};
use rustphp_project::php::remote::PathMapping;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/php_fixtures/app.php")
}

fn php() -> Option<PathBuf> {
    let php = which::which("php").ok()?;
    xdebug_available(&php).then_some(php)
}

struct Run {
    backend: DbgpBackend,
    child: ChildGuard,
    /// The connected engine's version (`<engine version="3.5.3">`).
    engine_version: String,
}

/// Whether an Xdebug `version` ("3.2.0", "3.4.0beta1") is at least `major.minor`.
fn xdebug_at_least(version: &str, major: u32, minor: u32) -> bool {
    let mut parts = version
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse::<u32>().ok());
    let found = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    found >= (major, minor)
}

#[test]
fn xdebug_versions_compare_numerically() {
    assert!(xdebug_at_least("3.3.0", 3, 3));
    assert!(xdebug_at_least("3.10.1", 3, 3));
    assert!(xdebug_at_least("3.4.0beta1", 3, 3));
    assert!(!xdebug_at_least("3.2.0", 3, 3));
    assert!(!xdebug_at_least("", 3, 3));
}

fn start(script: &Path, mapper: PathMapper, options: DbgpOptions) -> Option<Run> {
    let Some(php) = php() else {
        eprintln!("skipped: php with Xdebug not available");
        return None;
    };
    let listener = XdebugListener::start(&[0], true, 4).unwrap();
    let env = debug_environment(
        DebuggerKind::Xdebug3,
        "127.0.0.1",
        listener.port(),
        "RUSTPHP-TEST",
        xdebug_extension_to_load(&php).as_deref(),
    );
    let child = Command::new(&php)
        .args(&env.php_args)
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let incoming = listener
        .next_timeout(Duration::from_secs(20))
        .expect("Xdebug connected");
    assert_eq!(
        incoming.connection.init.idekey.as_deref(),
        Some("RUSTPHP-TEST")
    );
    let engine_version = incoming.connection.init.engine_version.clone();
    let backend = DbgpBackend::new(incoming.connection, mapper, options).unwrap();
    Some(Run {
        backend,
        child: ChildGuard(child),
        engine_version,
    })
}

fn wait_stop(backend: &mut DbgpBackend) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        for event in backend.poll_events(Duration::from_millis(100)) {
            match event {
                BackendEvent::Stopped { reason, .. } => return reason,
                BackendEvent::Terminated => panic!("terminated before stopping"),
                _ => {}
            }
        }
    }
    panic!("no stop");
}

fn top_line(backend: &mut DbgpBackend) -> (String, usize) {
    let frames = backend.stack().unwrap();
    (frames[0].name.clone(), frames[0].line)
}

fn bp(line: usize) -> BreakpointRequest {
    BreakpointRequest {
        line,
        ..Default::default()
    }
}

fn locals(backend: &mut DbgpBackend, frame: i64) -> Vec<rustphp_debug::php::backend::VariableInfo> {
    let scopes = backend.scopes(frame).unwrap();
    assert_eq!(scopes[0].name, "Locals");
    backend.variables(scopes[0].reference).unwrap()
}

#[test]
fn breakpoint_stack_variables_paging_and_eval() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    let results = b.set_breakpoints(&script, &[bp(14)]);
    assert!(results[0].verified);
    b.configuration_done().unwrap();
    assert_eq!(wait_stop(b), "breakpoint");
    let frames = b.stack().unwrap();
    assert_eq!((frames[0].name.as_str(), frames[0].line), ("compute", 14));
    assert_eq!(frames[0].path.as_deref(), Some(script.as_path()));
    assert_eq!(frames[1].name, "{main}");
    let vars = locals(b, frames[0].id);
    let get = |vars: &[rustphp_debug::php::backend::VariableInfo], name: &str| {
        vars.iter()
            .find(|v| v.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} in {vars:?}"))
    };
    assert_eq!(get(&vars, "$x").value, "21");
    let arr = get(&vars, "$arr");
    assert_eq!(arr.value, "array(3)");
    let children = b.variables(arr.reference).unwrap();
    assert_eq!(get(&children, "s").value, "\"héllo\"");
    let k = get(&children, "k");
    let deep = b.variables(k.reference).unwrap();
    assert_eq!(deep.len(), 3);
    let nested = b.variables(get(&deep, "2").reference).unwrap();
    assert_eq!(get(&nested, "deep").value, "true");
    let object = get(&children, "o");
    assert_eq!(object.kind, "Point");
    let members = b.variables(object.reference).unwrap();
    assert_eq!(get(&members, "x").value, "1");
    assert_eq!(get(&members, "label").value, "\"pt\"");
    assert_eq!(get(&members, "tags").value, "array(2)");
    assert_eq!(get(&members, "next").value, "null");
    // 250 elements arrive over several pages.
    let big = get(&vars, "$big");
    let items = b.variables(big.reference).unwrap();
    assert_eq!(items.len(), 250);
    assert_eq!(items[249].value, "250");
    // Eval and errors.
    assert_eq!(
        b.evaluate("$x + 100", Some(1), "repl").unwrap().value,
        "121"
    );
    assert_eq!(
        b.evaluate("$arr['s']", Some(1), "watch").unwrap().value,
        "\"héllo\""
    );
    let watched = b.evaluate("$arr['o']", Some(1), "watch").unwrap();
    assert!(watched.reference > 0);
    assert!(b.evaluate("nosuchfn()", Some(1), "repl").is_err());
    // Variables of the caller frame.
    let main_vars = locals(b, frames[1].id);
    assert!(main_vars.iter().any(|v| v.name == "$result"));
    // Set a value.
    let scopes = b.scopes(1).unwrap();
    let changed = b.set_variable(scopes[0].reference, "$x", "40").unwrap();
    assert_eq!(changed.value, "40");
    b.resume(Resume::Continue).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ended = false;
    while !ended && Instant::now() < deadline {
        ended = b
            .poll_events(Duration::from_millis(100))
            .contains(&BackendEvent::Terminated);
    }
    assert!(ended);
    let output = run.child.0.wait_with_output_ref();
    // $x was set to 40: inner(40) = 81, + 45.
    assert!(output.contains("result=126"), "{output}");
}

trait WaitOutput {
    fn wait_with_output_ref(&mut self) -> String;
}

impl WaitOutput for Child {
    fn wait_with_output_ref(&mut self) -> String {
        use std::io::Read;
        let mut out = String::new();
        if let Some(stdout) = self.stdout.as_mut() {
            let _ = stdout.read_to_string(&mut out);
        }
        let _ = self.wait();
        out
    }
}

#[test]
fn stepping_over_into_and_out() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.set_breakpoints(&script, &[bp(14)]);
    b.configuration_done().unwrap();
    wait_stop(b);
    b.resume(Resume::StepInto).unwrap();
    assert_eq!(wait_stop(b), "step");
    assert_eq!(top_line(b), ("inner".into(), 6));
    b.resume(Resume::StepOver).unwrap();
    wait_stop(b);
    assert_eq!(top_line(b), ("inner".into(), 7));
    b.resume(Resume::StepOut).unwrap();
    wait_stop(b);
    let (name, line) = top_line(b);
    assert_eq!(name, "compute");
    assert!((14..=15).contains(&line), "{line}");
    b.disconnect(true);
}

#[test]
fn conditional_and_hit_count_breakpoints() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.set_breakpoints(
        &script,
        &[BreakpointRequest {
            line: 17,
            condition: Some("$i == 7".into()),
            ..Default::default()
        }],
    );
    b.configuration_done().unwrap();
    wait_stop(b);
    assert_eq!(b.evaluate("$i", Some(1), "watch").unwrap().value, "7");
    // Replace it with a hit-count breakpoint: the 2nd hit from now.
    b.set_breakpoints(
        &script,
        &[BreakpointRequest {
            line: 17,
            hit_condition: Some("== 2".into()),
            ..Default::default()
        }],
    );
    b.resume(Resume::Continue).unwrap();
    wait_stop(b);
    assert_eq!(b.evaluate("$i", Some(1), "watch").unwrap().value, "9");
    b.disconnect(true);
}

#[test]
fn logpoints_print_without_stopping() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.set_breakpoints(
        &script,
        &[BreakpointRequest {
            line: 7,
            log_message: Some("double={$double}".into()),
            ..Default::default()
        }],
    );
    b.configuration_done().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut output = String::new();
    let mut ended = false;
    while !ended && Instant::now() < deadline {
        for event in b.poll_events(Duration::from_millis(100)) {
            match event {
                BackendEvent::Output { text, .. } => output.push_str(&text),
                BackendEvent::Stopped { .. } => panic!("a logpoint stopped"),
                BackendEvent::Terminated => ended = true,
                _ => {}
            }
        }
    }
    assert!(ended);
    assert_eq!(output, "double=42\n");
}

#[test]
fn path_mappings_translate_both_ways() {
    let Some(_) = php() else {
        return;
    };
    // The engine runs the copy under `remote/`; the IDE has it under `local/`.
    let dir = tempfile::tempdir().unwrap();
    let remote = dir.path().join("remote");
    let local = dir.path().join("local");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&local).unwrap();
    std::fs::copy(fixture(), remote.join("app.php")).unwrap();
    std::fs::copy(fixture(), local.join("app.php")).unwrap();
    let mapper = PathMapper::new(vec![PathMapping::new(&local, remote.to_string_lossy())]);
    let Some(mut run) = start(&remote.join("app.php"), mapper, DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    let local_file = local.join("app.php");
    assert!(b.set_breakpoints(&local_file, &[bp(6)])[0].verified);
    b.configuration_done().unwrap();
    wait_stop(b);
    let frames = b.stack().unwrap();
    assert_eq!(frames[0].path.as_deref(), Some(local_file.as_path()));
    assert_eq!(frames[0].line, 6);
    b.disconnect(true);
}

#[test]
fn break_at_first_line_and_stop() {
    let script = fixture();
    let options = DbgpOptions {
        break_at_first_line: true,
        ..Default::default()
    };
    let Some(mut run) = start(&script, PathMapper::default(), options) else {
        return;
    };
    let b = &mut run.backend;
    b.configuration_done().unwrap();
    assert_eq!(wait_stop(b), "entry");
    assert_eq!(top_line(b).0, "{main}");
    // Stop ends the script before it prints anything.
    b.disconnect(true);
    let output = run.child.0.wait_with_output_ref();
    assert!(!output.contains("finished"), "{output}");
}

#[test]
fn exception_breakpoints_stop_on_throw() {
    let Some(_) = php() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("throw.php");
    std::fs::write(
        &script,
        "<?php\nfunction f() {\n    throw new RuntimeException('boom');\n}\ntry { f(); } catch (Exception $e) { echo 'caught'; }\n",
    )
    .unwrap();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.set_exception_breakpoints(&["Exception".into()]).unwrap();
    b.configuration_done().unwrap();
    assert_eq!(wait_stop(b), "exception");
    let (id, description) = b.exception_info().unwrap();
    assert_eq!(id, "RuntimeException");
    assert_eq!(description, "boom");
    assert_eq!(top_line(b), ("f".into(), 3));
    b.disconnect(true);
}

/// Through the DAP bridge with the IDE's own debugger client.
#[test]
fn debug_session_drives_php_through_the_dap_bridge() {
    let script = fixture();
    let Some(run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let Run {
        backend,
        child: _child,
        ..
    } = run;
    let port = rustphp_debug::php::start_bridge(Box::new(backend), "app.php".into()).unwrap();
    let mut breakpoints = std::collections::HashMap::new();
    breakpoints.insert(script.clone(), vec![rustphp_debug::Breakpoint::new(14)]);
    let mut session = rustphp_debug::DebugSession::attach_adapter(
        "127.0.0.1",
        port,
        Default::default(),
        breakpoints,
        "php",
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut requested = false;
    loop {
        if Instant::now() >= deadline {
            let errors = session.take_errors();
            panic!("state {:?}, errors {errors:?}", session.state);
        }
        session.poll();
        if session.is_stopped() && !session.frames.is_empty() && !session.scopes.is_empty() {
            if !requested {
                let reference = session.scopes[0].variables_reference;
                session.request_variables(reference);
                requested = true;
            }
            let reference = session.scopes[0].variables_reference;
            if let Some(vars) = session.variables.get(&reference) {
                assert!(
                    vars.iter().any(|v| v.name == "$x" && v.value == "21"),
                    "{vars:?}"
                );
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(session.frames[0].name, "compute");
    assert_eq!(session.frames[0].line, 14);
    session.step_over();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        session.poll();
        if session.is_stopped() && session.frames.first().is_some_and(|f| f.line == 15) {
            break;
        }
        assert!(Instant::now() < deadline, "no step: {:?}", session.state);
        std::thread::sleep(Duration::from_millis(20));
    }
    session.stop();
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn extras() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/php_fixtures/extras.php")
}

#[test]
fn method_breakpoints_on_call_and_return() {
    let script = extras();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    let results =
        b.set_function_breakpoints(&["Billing::charge".into(), "vendor_double:return".into()]);
    assert!(results.iter().all(|r| r.verified), "{results:?}");
    b.configuration_done().unwrap();
    wait_stop(b);
    assert_eq!(top_line(b).0, "Billing->charge");
    b.resume(Resume::Continue).unwrap();
    wait_stop(b);
    let (name, _) = top_line(b);
    assert_eq!(name, "vendor_double");
    // Xdebug 3.3+ keeps the returning function's locals visible at a return
    // breakpoint; older engines (Ubuntu 24.04 ships 3.2) report them unset.
    if xdebug_at_least(&run.engine_version, 3, 3) {
        assert_eq!(b.evaluate("$twice", Some(1), "watch").unwrap().value, "10");
    } else {
        eprintln!(
            "Xdebug {} predates locals at return breakpoints (3.3); skipped the value check",
            run.engine_version
        );
    }
    b.disconnect(true);
}

#[test]
fn exception_class_breakpoints_match_subclasses() {
    let script = extras();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    // The parent class matches the thrown subclass.
    b.set_exception_breakpoints(&["RuntimeException".into()])
        .unwrap();
    b.configuration_done().unwrap();
    assert_eq!(wait_stop(b), "exception");
    assert_eq!(b.exception_info().unwrap().0, "PaymentFailed");
    assert_eq!(top_line(b), ("risky".into(), 18));
    b.disconnect(true);
}

#[test]
fn step_filters_skip_vendor_code() {
    let script = extras();
    let vendor = script.parent().unwrap().join("vendor");
    let options = DbgpOptions {
        skipped_paths: vec![vendor],
        ..Default::default()
    };
    let Some(mut run) = start(&script, PathMapper::default(), options) else {
        return;
    };
    let b = &mut run.backend;
    b.set_breakpoints(&script, &[bp(8)]);
    b.configuration_done().unwrap();
    wait_stop(b);
    // Stepping into vendor_double() does not stop inside vendor/.
    b.resume(Resume::StepInto).unwrap();
    wait_stop(b);
    let frames = b.stack().unwrap();
    assert!(
        !frames[0]
            .path
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("/vendor/"),
        "{frames:?}"
    );
    assert_eq!(frames[0].name, "Billing->charge");
    b.disconnect(true);
}

#[test]
fn pause_through_the_control_socket() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let script = extras();
    let Some(php) = php() else {
        return;
    };
    let listener = XdebugListener::start(&[0], true, 4).unwrap();
    let env = debug_environment(
        DebuggerKind::Xdebug3,
        "127.0.0.1",
        listener.port(),
        "RUSTPHP-TEST",
        xdebug_extension_to_load(&php).as_deref(),
    );
    let child = Command::new(&php)
        .args(&env.php_args)
        .arg(&script)
        .env("RUSTPHP_SPIN", "1")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let _guard = ChildGuard(child);
    let incoming = listener.next_timeout(Duration::from_secs(20)).unwrap();
    // The control socket arrived in Xdebug 3.3 (older engines pause with a
    // DBGp `break`, covered by the backend's fallback, not by this test).
    let version = incoming.connection.init.engine_version.clone();
    if !xdebug_at_least(&version, 3, 3) {
        eprintln!("skipped: Xdebug {version} has no control socket (needs 3.3+)");
        return;
    }
    assert!(
        incoming.connection.init.ctrl_socket.is_some(),
        "Xdebug {version} on Linux advertises xdebug:ctrl_socket"
    );
    let mut b = DbgpBackend::new(
        incoming.connection,
        PathMapper::default(),
        DbgpOptions::default(),
    )
    .unwrap();
    b.configuration_done().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    b.pause().unwrap();
    assert_eq!(wait_stop(&mut b), "pause");
    assert_eq!(top_line(&mut b).0, "{main}");
    b.disconnect(true);
}

#[test]
fn console_completion_from_frame_variables_and_functions() {
    let script = extras();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.set_breakpoints(&script, &[bp(9)]);
    b.configuration_done().unwrap();
    wait_stop(b);
    let vars = b.completions(Some(1), "$to");
    assert_eq!(vars, vec!["$total".to_string()]);
    assert!(b.completions(Some(1), "$").contains(&"$amount".to_string()));
    let functions = b.completions(Some(1), "str_rep");
    assert!(
        functions.contains(&"str_repeat".to_string()),
        "{functions:?}"
    );
    assert!(b
        .completions(Some(1), "vendor_d")
        .contains(&"vendor_double".to_string()));
    b.disconnect(true);
}

#[test]
fn evald_code_has_a_source() {
    let Some(_) = php() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("eval.php");
    std::fs::write(
        &script,
        "<?php\neval('$z = 41;' . \"\\n\" . 'xdebug_break();' . \"\\n\" . '$z++;');\n",
    )
    .unwrap();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.configuration_done().unwrap();
    wait_stop(b);
    let frames = b.stack().unwrap();
    let uri = frames[0]
        .code_uri
        .clone()
        .expect("eval'd code has an engine URI");
    assert!(uri.starts_with("dbgp://"), "{uri}");
    assert_eq!(frames[0].path, None);
    let code = b.source_uri(&uri).unwrap();
    assert!(code.contains("xdebug_break()"), "{code}");
    assert_eq!(frames[1].path.as_deref(), Some(script.as_path()));
    b.disconnect(true);
}

/// `typemap_get` lists the engine's types (Xdebug 3: bool, int, float,
/// string, null, array, object, resource).
#[test]
fn typemap_lists_the_engine_types() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let map = run.backend.typemap().unwrap();
    let names: Vec<&str> = map.iter().map(|(name, _, _)| name.as_str()).collect();
    for expected in ["bool", "int", "float", "string", "array", "object"] {
        assert!(names.contains(&expected), "{map:?}");
    }
    assert!(
        map.iter()
            .any(|(name, common, _)| name == "int" && common == "int"),
        "{map:?}"
    );
    run.backend.disconnect(true);
}

/// Xdebug 3 advertises `line conditional call return exception` breakpoint
/// types only: watch breakpoints are reported unsupported instead of being
/// faked, and no variable is offered for a data breakpoint.
#[test]
fn xdebug_reports_watch_breakpoints_unsupported() {
    use rustphp_debug::php::backend::DataBreakpointRequest;
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    assert!(!b.supports_data_breakpoints());
    b.set_breakpoints(&script, &[bp(14)]);
    b.configuration_done().unwrap();
    wait_stop(b);
    let scopes = b.scopes(1).unwrap();
    assert_eq!(b.data_breakpoint_info(scopes[0].reference, "$x"), None);
    let results = b.set_data_breakpoints(&[DataBreakpointRequest {
        data_id: "$x".into(),
        access_type: Some("write".into()),
        condition: None,
        hit_condition: None,
    }]);
    assert!(!results[0].verified, "{results:?}");
    assert!(
        results[0]
            .message
            .as_deref()
            .is_some_and(|m| m.contains("watch")),
        "{results:?}"
    );
    b.disconnect(true);
}

/// Moving a line breakpoint while paused goes through `breakpoint_update`
/// (same file and condition): the engine stops at the new line, the IDE id
/// is retained and the old line no longer breaks.
#[test]
fn breakpoint_update_moves_an_installed_breakpoint() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    let first = b.set_breakpoints(&script, &[bp(17)]);
    b.configuration_done().unwrap();
    assert_eq!(wait_stop(b), "breakpoint");
    assert_eq!(b.evaluate("$i", Some(1), "watch").unwrap().value, "0");
    let moved = b.set_breakpoints(&script, &[bp(19)]);
    assert!(moved[0].verified, "{moved:?}");
    assert_eq!(moved[0].line, 19);
    assert_eq!(moved[0].id, first[0].id, "the IDE id survives the update");
    b.resume(Resume::Continue).unwrap();
    assert_eq!(wait_stop(b), "breakpoint");
    assert_eq!(top_line(b), ("compute".into(), 19));
    assert_eq!(b.evaluate("$total", Some(1), "watch").unwrap().value, "45");
    b.disconnect(true);
}

/// The `Warning` category stops on PHP warnings (an undefined variable
/// here) with the category as the exception id and the message.
#[test]
fn warning_category_breakpoints_stop_on_php_warnings() {
    let Some(_) = php() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("warn.php");
    std::fs::write(
        &script,
        "<?php\nfunction w() {\n    $x = $undefined + 1;\n    return $x;\n}\necho w(), \"\\n\";\n",
    )
    .unwrap();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.set_exception_breakpoints(&["Warning".into()]).unwrap();
    b.configuration_done().unwrap();
    assert_eq!(wait_stop(b), "exception");
    let (id, description) = b.exception_info().unwrap();
    assert_eq!(id, "Warning");
    assert!(description.contains("Undefined variable"), "{description}");
    assert_eq!(top_line(b), ("w".into(), 3));
    b.disconnect(true);
}

/// Script output copied into the debug console (`stdout -c 1`).
#[test]
fn script_output_is_copied_to_the_console() {
    let script = fixture();
    let options = DbgpOptions {
        redirect_output: true,
        ..Default::default()
    };
    let Some(mut run) = start(&script, PathMapper::default(), options) else {
        return;
    };
    let b = &mut run.backend;
    b.configuration_done().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut output = String::new();
    let mut ended = false;
    while !ended && Instant::now() < deadline {
        for event in b.poll_events(Duration::from_millis(100)) {
            match event {
                BackendEvent::Output { text, .. } => output.push_str(&text),
                BackendEvent::Terminated => ended = true,
                _ => {}
            }
        }
    }
    assert!(ended);
    assert!(
        output.contains("result=") && output.contains("finished"),
        "{output:?}"
    );
}

/// "Resolve breakpoints if unavailable on current line": a breakpoint on
/// the `{` line of a function moves to its first statement; without the
/// option the engine never breaks there.
#[test]
fn resolved_breakpoints_move_to_the_next_line_with_code() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    let results = b.set_breakpoints(&script, &[bp(11)]);
    assert!(results[0].verified, "{results:?}");
    b.configuration_done().unwrap();
    assert_eq!(wait_stop(b), "breakpoint");
    assert_eq!(top_line(b), ("compute".into(), 12));
    b.disconnect(true);
    drop(run);

    let options = DbgpOptions {
        resolve_breakpoints: false,
        ..Default::default()
    };
    let Some(mut run) = start(&script, PathMapper::default(), options) else {
        return;
    };
    let b = &mut run.backend;
    b.set_breakpoints(&script, &[bp(11)]);
    b.configuration_done().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ended = false;
    while !ended && Instant::now() < deadline {
        for event in b.poll_events(Duration::from_millis(100)) {
            match event {
                BackendEvent::Stopped { reason, .. } => {
                    panic!("unresolved breakpoint stopped ({reason})")
                }
                BackendEvent::Terminated => ended = true,
                _ => {}
            }
        }
    }
    assert!(ended, "script did not finish");
}

/// Set Value on nested data (`property_set` with a property path): array
/// elements and object members, observed again through `eval`.
#[test]
fn set_value_changes_array_elements_and_object_members() {
    let script = fixture();
    let Some(mut run) = start(&script, PathMapper::default(), DbgpOptions::default()) else {
        return;
    };
    let b = &mut run.backend;
    b.set_breakpoints(&script, &[bp(14)]);
    b.configuration_done().unwrap();
    wait_stop(b);
    let vars = locals(b, 1);
    let arr = vars.iter().find(|v| v.name == "$arr").cloned().unwrap();
    let changed = b.set_variable(arr.reference, "s", "\"bye\"").unwrap();
    assert_eq!(changed.value, "\"bye\"");
    let children = b.variables(arr.reference).unwrap();
    let object = children.iter().find(|v| v.name == "o").cloned().unwrap();
    let member = b.set_variable(object.reference, "x", "7").unwrap();
    assert_eq!(member.value, "7");
    assert_eq!(
        b.evaluate("$arr['s']", Some(1), "watch").unwrap().value,
        "\"bye\""
    );
    assert_eq!(
        b.evaluate("$arr['o']->x * 2", Some(1), "repl")
            .unwrap()
            .value,
        "14"
    );
    b.disconnect(true);
}

fn spawn_php(php: &Path, port: u16, idekey: &str, script: &Path, arg: &str) -> Child {
    let env = debug_environment(
        DebuggerKind::Xdebug3,
        "127.0.0.1",
        port,
        idekey,
        xdebug_extension_to_load(php).as_deref(),
    );
    Command::new(php)
        .args(&env.php_args)
        .arg(script)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// "Max. simultaneous connections": a second engine is refused (and runs
/// undebugged) while the limit is reached; with room for two, both sessions
/// pause and step independently.
#[test]
fn simultaneous_sessions_are_capped_by_max_connections() {
    let Some(php) = php() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("multi.php");
    std::fs::write(
        &script,
        "<?php\nfunction work($n) {\n    $v = $n * 3;\n    xdebug_break();\n    return $v;\n}\necho work((int) $argv[1]), \"\\n\";\n",
    )
    .unwrap();
    let listener = XdebugListener::start(&[0], true, 1).unwrap();
    let port = listener.port();
    let one = ChildGuard(spawn_php(&php, port, "ONE", &script, "1"));
    let incoming = listener.next_timeout(Duration::from_secs(20)).unwrap();
    let mut first = DbgpBackend::new(
        incoming.connection,
        PathMapper::default(),
        DbgpOptions::default(),
    )
    .unwrap();
    first.configuration_done().unwrap();
    assert_eq!(wait_stop(&mut first), "breakpoint");
    // Refused: the script finishes on its own while the first one is paused.
    let mut two = ChildGuard(spawn_php(&php, port, "TWO", &script, "2"));
    let output = two.0.wait_with_output_ref();
    assert_eq!(output.trim(), "6", "{output:?}");
    assert!(listener.next_timeout(Duration::from_millis(500)).is_none());
    first.disconnect(true);
    drop(one);
    drop(listener);

    let listener = XdebugListener::start(&[0], true, 2).unwrap();
    let port = listener.port();
    let _a = ChildGuard(spawn_php(&php, port, "A", &script, "1"));
    let _b = ChildGuard(spawn_php(&php, port, "B", &script, "2"));
    let mut sessions: Vec<DbgpBackend> = (0..2)
        .map(|_| {
            let incoming = listener.next_timeout(Duration::from_secs(20)).unwrap();
            DbgpBackend::new(
                incoming.connection,
                PathMapper::default(),
                DbgpOptions::default(),
            )
            .unwrap()
        })
        .collect();
    sessions.sort_by_key(|s| s.init().idekey.clone());
    assert_eq!(sessions[0].init().idekey.as_deref(), Some("A"));
    assert_eq!(sessions[1].init().idekey.as_deref(), Some("B"));
    // `xdebug_break()` pauses on the statement after the call.
    for session in &mut sessions {
        session.configuration_done().unwrap();
        assert_eq!(wait_stop(session), "breakpoint");
        assert_eq!(top_line(session), ("work".into(), 5));
    }
    assert_eq!(
        sessions[0].evaluate("$n", Some(1), "watch").unwrap().value,
        "1"
    );
    assert_eq!(
        sessions[1].evaluate("$n", Some(1), "watch").unwrap().value,
        "2"
    );
    // Stepping one session leaves the other paused where it was.
    sessions[0].resume(Resume::StepOver).unwrap();
    assert_eq!(wait_stop(&mut sessions[0]), "step");
    assert_eq!(top_line(&mut sessions[0]).0, "{main}");
    assert_eq!(top_line(&mut sessions[1]), ("work".into(), 5));
    for session in &mut sessions {
        session.resume(Resume::Continue).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut ended = false;
        while !ended && Instant::now() < deadline {
            ended = session
                .poll_events(Duration::from_millis(100))
                .contains(&BackendEvent::Terminated);
        }
        assert!(ended);
    }
}
