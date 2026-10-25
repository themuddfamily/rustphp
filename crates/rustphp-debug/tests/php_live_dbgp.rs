//! A bounded loopback acceptance fixture against an installed Xdebug engine.
//! Ordinary PHP runs remain unchanged: Xdebug is enabled for this child only.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustphp_debug::php::backend::{BackendEvent, BreakpointRequest, Resume};
use rustphp_debug::php::dbgp::Command as DbgpCommand;
use rustphp_debug::php::launch::{
    debug_environment, xdebug_available, xdebug_extension_to_load, DebuggerKind,
};
use rustphp_debug::php::{DbgpBackend, DbgpOptions, DebugBackend, PathMapper, XdebugListener};

struct OwnedPhp(Child);

impl Drop for OwnedPhp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn stop_within(backend: &mut DbgpBackend, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        for event in backend.poll_events(Duration::from_millis(100)) {
            match event {
                BackendEvent::Stopped { reason, .. } => {
                    assert_eq!(reason, expected);
                    return;
                }
                BackendEvent::Terminated => panic!("PHP exited before {expected}"),
                _ => {}
            }
        }
    }
    panic!("Xdebug did not report {expected} within 8 seconds");
}

#[test]
fn live_xdebug_init_feature_breakpoint_step_stack_and_local_property() {
    let Ok(php) = which::which("php") else {
        eprintln!("SKIP real DBGp: PHP CLI is not installed");
        return;
    };
    if !xdebug_available(&php) {
        eprintln!(
            "SKIP real DBGp: Xdebug is not installed for {}",
            php.display()
        );
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let script = directory.path().join("live.php");
    std::fs::write(
        &script,
        "<?php\nfunction doubled($input) {\n    $answer = $input * 2;\n    return $answer;\n}\n$value = doubled(21);\necho \"answer=$value\\n\";\n",
    )
    .unwrap();
    let listener = XdebugListener::start(&[0], true, 1).unwrap();
    assert!(listener
        .addresses()
        .iter()
        .all(|addr| addr.ip().is_loopback()));
    let environment = debug_environment(
        DebuggerKind::Xdebug3,
        "127.0.0.1",
        listener.port(),
        "RUSTPHP-LIVE-DBGP",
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
    let mut child = OwnedPhp(child);
    let mut connection = listener
        .next_timeout(Duration::from_secs(8))
        .expect("installed Xdebug did not connect to the loopback DBGp listener")
        .connection;
    assert_eq!(connection.init.engine, "Xdebug");
    assert_eq!(connection.init.protocol_version, "1.0");
    assert_eq!(connection.init.idekey.as_deref(), Some("RUSTPHP-LIVE-DBGP"));
    assert!(connection.init.fileuri.ends_with("/live.php"));
    let feature = connection
        .call(
            &DbgpCommand::new("feature_get").arg('n', "language_name"),
            Duration::from_secs(5),
        )
        .unwrap();
    assert!(feature.is_ok(), "{feature:?}");
    assert_eq!(feature.attr("supported"), Some("1"));
    assert_eq!(feature.text.as_deref(), Some("PHP"));

    let mut backend =
        DbgpBackend::new(connection, PathMapper::default(), DbgpOptions::default()).unwrap();
    let breakpoint = backend.set_breakpoints(
        &script,
        &[BreakpointRequest {
            line: 3,
            ..Default::default()
        }],
    );
    assert!(breakpoint[0].verified, "{breakpoint:?}");
    backend.configuration_done().unwrap();
    stop_within(&mut backend, "breakpoint");
    let frames = backend.stack().unwrap();
    assert_eq!(frames[0].name, "doubled");
    assert_eq!(frames[0].line, 3);
    assert_eq!(frames[0].path.as_deref(), Some(script.as_path()));
    assert_eq!(frames[1].name, "{main}");
    let locals = backend.scopes(frames[0].id).unwrap();
    let variables = backend.variables(locals[0].reference).unwrap();
    assert!(
        variables
            .iter()
            .any(|v| v.name == "$input" && v.value == "21"),
        "{variables:?}"
    );

    backend.resume(Resume::StepOver).unwrap();
    stop_within(&mut backend, "step");
    assert_eq!(backend.stack().unwrap()[0].line, 4);
    let locals = backend.scopes(1).unwrap();
    let variables = backend.variables(locals[0].reference).unwrap();
    assert!(
        variables
            .iter()
            .any(|v| v.name == "$answer" && v.value == "42"),
        "{variables:?}"
    );
    backend.resume(Resume::Continue).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut terminated = false;
    while Instant::now() < deadline && !terminated {
        terminated = backend
            .poll_events(Duration::from_millis(100))
            .contains(&BackendEvent::Terminated);
    }
    assert!(terminated, "Xdebug did not terminate after continue");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success(), "PHP exited with {status}");
            break;
        }
        assert!(Instant::now() < deadline, "PHP child did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}
