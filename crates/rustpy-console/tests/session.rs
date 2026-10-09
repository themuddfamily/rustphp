//! End-to-end tests against the system `python3` (skipped when unavailable).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rustpy_console::{ConsoleEvent, ConsoleSession};

fn python() -> Option<PathBuf> {
    which::which("python3").ok()
}

/// Polls until the result for `id` arrives, collecting stdout/stderr on the way.
fn wait_result(s: &mut ConsoleSession, id: u64) -> (Option<String>, Option<String>, bool, String, String) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let (mut out, mut err) = (String::new(), String::new());
    while Instant::now() < deadline {
        for ev in s.poll() {
            match ev {
                ConsoleEvent::Stdout(t) => out.push_str(&t),
                ConsoleEvent::Stderr(t) => err.push_str(&t),
                ConsoleEvent::Result { id: rid, value, error, more } if rid == id => return (value, error, more, out, err),
                ConsoleEvent::Failed(e) => panic!("console failed: {e}"),
                ConsoleEvent::Exited(c) => panic!("console exited early with {c}; stdout={out:?} stderr={err:?}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for result {id}; stdout={out:?} stderr={err:?}");
}

fn wait_event<F: FnMut(&ConsoleEvent) -> bool>(s: &mut ConsoleSession, mut pred: F) -> ConsoleEvent {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        for ev in s.poll() {
            if let ConsoleEvent::Failed(e) = &ev {
                panic!("console failed: {e}");
            }
            if pred(&ev) {
                return ev;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for event");
}

#[test]
fn exec_complete_vars_inspect_roundtrip() {
    let Some(py) = python() else {
        eprintln!("python3 not found; skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut s = ConsoleSession::start(&py, dir.path(), &[("RUSTPY_TEST_VAR".into(), "1".into())], "import os\nSTARTUP_OK = os.environ.get('RUSTPY_TEST_VAR')").unwrap();
    assert!(s.is_running());
    wait_event(&mut s, |e| matches!(e, ConsoleEvent::Ready { .. }));

    // Statements execute silently; a trailing expression yields its repr.
    let id = s.exec("x = 1");
    let (value, error, more, out, _) = wait_result(&mut s, id);
    assert_eq!((value, error, more), (None, None, false));
    assert!(out.is_empty());

    let id = s.exec("x + 1");
    let (value, error, more, _, _) = wait_result(&mut s, id);
    assert_eq!(value.as_deref(), Some("2"));
    assert!(error.is_none() && !more);

    // Startup code ran with the environment applied.
    let id = s.exec("STARTUP_OK");
    let (value, _, _, _, _) = wait_result(&mut s, id);
    assert_eq!(value.as_deref(), Some("'1'"));

    // print() output is streamed on stdout.
    let id = s.exec("print('hello', x)");
    let (value, _, _, out, _) = wait_result(&mut s, id);
    assert!(value.is_none());
    assert_eq!(out, "hello 1\n");

    // Exceptions go to stderr (traceback) and the result's error field; the session survives.
    let id = s.exec("1/0");
    let (value, error, more, _, err) = wait_result(&mut s, id);
    assert!(value.is_none() && !more);
    assert!(err.contains("ZeroDivisionError"), "stderr was {err:?}");
    assert!(error.unwrap_or_default().contains("ZeroDivisionError"));

    // Incomplete input asks for more.
    let id = s.exec("def f():");
    let (_, error, more, _, _) = wait_result(&mut s, id);
    assert!(more, "expected more for an open block");
    assert!(error.is_none());
    let id = s.exec("def f():\n    return x * 10\n");
    let (_, _, more, _, _) = wait_result(&mut s, id);
    assert!(!more);
    let id = s.exec("f()");
    let (value, _, _, _, _) = wait_result(&mut s, id);
    assert_eq!(value.as_deref(), Some("10"));

    // Pasted multi-statement blocks run in one go.
    let id = s.exec("a = [1, 2]\nb = {'k': a, 'n': 3}\nlen(b)");
    let (value, error, _, _, _) = wait_result(&mut s, id);
    assert_eq!(value.as_deref(), Some("2"), "error: {error:?}");

    // Syntax errors are reported without killing the session.
    let id = s.exec("x = = 1");
    let (_, error, more, _, err) = wait_result(&mut s, id);
    assert!(!more);
    assert!(error.is_some() && err.contains("SyntaxError"));

    // Completions.
    let id = s.complete("str.jo", 6);
    let ev = wait_event(&mut s, |e| matches!(e, ConsoleEvent::Completions { id: rid, .. } if *rid == id));
    let ConsoleEvent::Completions { items, prefix, .. } = ev else { unreachable!() };
    assert_eq!(prefix, "jo");
    assert!(items.iter().any(|c| c.name == "join" && c.kind == "method"), "items: {items:?}");
    let id = s.complete("pri", 3);
    let ev = wait_event(&mut s, |e| matches!(e, ConsoleEvent::Completions { id: rid, .. } if *rid == id));
    let ConsoleEvent::Completions { items, .. } = ev else { unreachable!() };
    assert!(items.iter().any(|c| c.name == "print" && c.kind == "function"));

    // Variables snapshot (modules such as `os` are hidden).
    let id = s.request_vars();
    let ev = wait_event(&mut s, |e| matches!(e, ConsoleEvent::Vars { id: rid, .. } if *rid == id));
    let ConsoleEvent::Vars { items, .. } = ev else { unreachable!() };
    let x = items.iter().find(|v| v.name == "x").expect("x in vars");
    assert_eq!(x.type_name, "int");
    assert_eq!(x.value, "1");
    assert!(!items.iter().any(|v| v.name == "os"));
    let b = items.iter().find(|v| v.name == "b").unwrap();
    assert!(b.has_children && b.type_name == "dict");
    assert!(items.iter().any(|v| v.name == "f" && v.is_callable));

    // Inspecting a dict yields its items with evaluable child expressions.
    let id = s.inspect("b");
    let ev = wait_event(&mut s, |e| matches!(e, ConsoleEvent::Children { id: rid, .. } if *rid == id));
    let ConsoleEvent::Children { name, items, error, .. } = ev else { unreachable!() };
    assert_eq!(name, "b");
    assert!(error.is_none());
    let k = items.iter().find(|v| v.name == "'k'").expect("key k");
    assert_eq!(k.type_name, "list");
    assert_eq!(k.expr, "b['k']");
    assert!(k.has_children);
    let id = s.inspect(&k.expr);
    let ev = wait_event(&mut s, |e| matches!(e, ConsoleEvent::Children { id: rid, .. } if *rid == id));
    let ConsoleEvent::Children { items, .. } = ev else { unreachable!() };
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].value, "2");

    // Raw writes to the file descriptor are forwarded as plain stdout.
    let id = s.exec("import os\nos.write(1, b'raw line\\n')");
    let (_, _, _, out, _) = wait_result(&mut s, id);
    assert!(out.contains("raw line"), "out: {out:?}");

    s.stop();
    assert!(!s.is_running());
}

#[test]
fn interrupt_and_restart() {
    let Some(py) = python() else {
        eprintln!("python3 not found; skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut s = ConsoleSession::start(&py, dir.path(), &[], "").unwrap();
    wait_event(&mut s, |e| matches!(e, ConsoleEvent::Ready { .. }));
    let id = s.exec("import time\ntime.sleep(30)");
    std::thread::sleep(Duration::from_millis(400));
    s.interrupt();
    let (_, error, _, _, err) = wait_result(&mut s, id);
    assert!(error.as_deref() == Some("KeyboardInterrupt"), "error: {error:?} stderr: {err:?}");
    assert!(s.is_running());

    let id = s.exec("y = 5");
    wait_result(&mut s, id);
    s.restart();
    wait_event(&mut s, |e| matches!(e, ConsoleEvent::Ready { .. }));
    let id = s.exec("'y' in dir()");
    let (value, _, _, _, _) = wait_result(&mut s, id);
    assert_eq!(value.as_deref(), Some("False"));
    s.stop();
}

#[test]
fn bad_interpreter_fails_to_start() {
    let dir = tempfile::tempdir().unwrap();
    assert!(ConsoleSession::start(&PathBuf::from("/nonexistent/python-xyz"), dir.path(), &[], "").is_err());
}
