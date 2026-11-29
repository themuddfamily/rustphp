//! Real Zend Debugger acceptance (opt-in): `RUSTPHP_ZEND_TESTS=1` and the
//! `rustphp-zend-debugger:7.2` image (php:7.2-cli with Zend's last public
//! standalone ZendDebugger.so, 9.2.0 for PHP 7.1/7.2; override with
//! `RUSTPHP_ZEND_IMAGE`). The engine runs in a container and connects back to
//! the IDE's Zend listener through `host.docker.internal`; the project is
//! copied into the container (`/srv/app`) and mapped to the local copy.
//!
//! * CLI: the IDE's launch environment (`QUERY_STRING` trigger, `allow_hosts`)
//!   starts a session; breakpoints, stack, variables, evaluation, stepping,
//!   output and termination.
//! * Web: `php -S` in the container, the request carrying the IDE's
//!   `start_debug` query (with `debug_session_id` / `original_url`), then the
//!   same parameters as individual cookies instead of the query.
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustphp_debug::php::backend::{BackendEvent, BreakpointRequest, DebugBackend, Resume};
use rustphp_debug::php::launch::{debug_environment, DebuggerKind};
use rustphp_debug::php::zend::{ZendBackend, ZendListener};
use rustphp_debug::php::zend_web::ZendTrigger;
use rustphp_debug::php::PathMapper;
use rustphp_project::php::remote::PathMapping;

const REMOTE_ROOT: &str = "/srv/app";
const TIMEOUT: Duration = Duration::from_secs(60);

const CALC: &str = "<?php\nfunction add($a, $b)\n{\n    $sum = $a + $b;\n    return $sum;\n}\n$items = ['x' => 1, 'y' => [2, 3]];\n$total = add(2, 3);\necho \"total=$total\\n\";\n";
const INDEX: &str = "<?php\n$name = isset($_GET['name']) ? $_GET['name'] : 'web';\n$greeting = \"hello $name\";\necho $greeting;\n";

fn image() -> Option<String> {
    std::env::var_os("RUSTPHP_ZEND_TESTS")?;
    Some(
        std::env::var("RUSTPHP_ZEND_IMAGE")
            .unwrap_or_else(|_| "rustphp-zend-debugger:7.2".to_string()),
    )
}

/// A running container, removed on drop.
struct Container(String);

impl Container {
    fn start(image: &str, project: &Path) -> Container {
        let name = format!(
            "rustphp-zend-acceptance-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos() % 1_000_000
        );
        let status = Command::new("docker")
            .args(["run", "-d", "--rm", "--name", &name])
            .arg("--add-host=host.docker.internal:host-gateway")
            .args([image, "sleep", "600"])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "docker run {image}");
        let container = Container(name);
        // Docker here cannot bind-mount /tmp: copy the project in.
        let status = Command::new("docker")
            .args(["cp", &format!("{}/.", project.display())])
            .arg(format!("{}:{REMOTE_ROOT}", container.0))
            .status()
            .unwrap();
        assert!(status.success(), "docker cp project");
        container
    }

    fn exec(&self, env: &[(String, String)], args: &[&str]) -> Command {
        let mut command = Command::new("docker");
        command.arg("exec");
        for (name, value) in env {
            command.args(["-e", &format!("{name}={value}")]);
        }
        command.arg(&self.0).args(args);
        command
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", &self.0])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("calc.php"), CALC).unwrap();
    std::fs::write(dir.path().join("index.php"), INDEX).unwrap();
    dir
}

fn accept(listener: &ZendListener, child: &mut Child) -> TcpStream {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(stream) = listener.try_accept() {
            return stream;
        }
        if let Some(status) = child.try_wait().unwrap() {
            let mut err = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                use std::io::Read;
                let _ = stderr.read_to_string(&mut err);
            }
            panic!("the engine exited ({status}) without connecting: {err}");
        }
        assert!(Instant::now() < deadline, "the engine never connected");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Events until `done` holds for one of them (or the timeout).
fn events_until(
    backend: &mut ZendBackend,
    done: impl Fn(&BackendEvent) -> bool,
) -> Vec<BackendEvent> {
    let deadline = Instant::now() + TIMEOUT;
    let mut all = Vec::new();
    loop {
        let events = backend.poll_events(Duration::from_millis(200));
        let finished = events.iter().any(&done);
        all.extend(events);
        if finished {
            return all;
        }
        assert!(Instant::now() < deadline, "no matching event: {all:?}");
    }
}

fn stopped(event: &BackendEvent) -> bool {
    matches!(event, BackendEvent::Stopped { .. })
}

/// Resumes until the top frame is at `line` of `path` (skipping the first-line
/// stop the `debug_stop` trigger asks for).
fn run_to(backend: &mut ZendBackend, path: &Path, line: usize) {
    for _ in 0..4 {
        let frames = backend.stack().unwrap();
        if frames[0].path.as_deref() == Some(path) && frames[0].line == line {
            return;
        }
        backend.resume(Resume::Continue).unwrap();
        events_until(backend, stopped);
    }
    panic!(
        "never stopped at {}:{line}: {:?}",
        path.display(),
        backend.stack()
    );
}

fn variable(backend: &mut ZendBackend, frame: i64, name: &str) -> String {
    let scopes = backend.scopes(frame).unwrap();
    let vars = backend.variables(scopes[0].reference).unwrap();
    vars.iter()
        .find(|v| v.name == name)
        .map(|v| v.value.clone())
        .unwrap_or_else(|| panic!("{name} not in {vars:?}"))
}

#[test]
fn zend_cli_session_breakpoints_stack_variables_stepping() {
    let Some(image) = image() else {
        eprintln!("RUSTPHP_ZEND_TESTS unset; skipping the real Zend Debugger acceptance");
        return;
    };
    let local = project();
    let local_root = local.path().canonicalize().unwrap();
    let container = Container::start(&image, &local_root);
    let listener = ZendListener::bind(0, false).unwrap();
    // The IDE's own launch environment for a Docker interpreter.
    let launch = debug_environment(
        DebuggerKind::ZendDebugger,
        "host.docker.internal",
        listener.port(),
        "RUSTPHP",
        None,
    );
    let script = format!("{REMOTE_ROOT}/calc.php");
    let mut args: Vec<&str> = vec!["php"];
    args.extend(launch.php_args.iter().map(String::as_str));
    args.push(&script);
    let mut child = container
        .exec(&launch.env, &args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stream = accept(&listener, &mut child);
    let mapper = PathMapper::new(vec![PathMapping::new(
        local_root.to_str().unwrap(),
        REMOTE_ROOT,
    )]);
    let mut backend = ZendBackend::handshake(stream, mapper).expect("Zend handshake");
    assert_eq!(backend.script, script);
    let calc = local_root.join("calc.php");
    let results = backend.set_breakpoints(
        &calc,
        &[BreakpointRequest {
            line: 4,
            ..Default::default()
        }],
    );
    assert!(results[0].verified, "{results:?}");
    backend.configuration_done().unwrap();
    events_until(&mut backend, stopped);
    run_to(&mut backend, &calc, 4);
    // Stack frames mapped back to the local project.
    let frames = backend.stack().unwrap();
    assert_eq!(frames[0].name, "add", "{frames:?}");
    assert_eq!(frames[0].path.as_deref(), Some(calc.as_path()));
    assert!(frames.len() >= 2, "{frames:?}");
    assert_eq!(frames[1].line, 8, "{frames:?}");
    // Variables and evaluation in the top frame.
    let top = frames[0].id;
    assert_eq!(variable(&mut backend, top, "$a"), "2");
    assert_eq!(variable(&mut backend, top, "$b"), "3");
    assert_eq!(
        backend
            .evaluate("$a * 10 + $b", Some(top), "repl")
            .unwrap()
            .value,
        "23"
    );
    // The caller frame ({main}): the engine captures no globals in its stack
    // layers, so the IDE shows them as a read-only Globals scope.
    let caller = frames[1].id;
    let scopes = backend.scopes(caller).unwrap();
    assert_eq!(scopes.len(), 1, "{scopes:?}");
    assert_eq!(scopes[0].name, "Globals");
    let globals = backend.variables(scopes[0].reference).unwrap();
    let items = globals
        .iter()
        .find(|v| v.name == "$items")
        .unwrap_or_else(|| panic!("$items not in Globals: {globals:?}"));
    assert!(items.reference > 0, "{items:?}");
    assert!(
        globals
            .iter()
            .all(|v| !v.name.starts_with("$_") && v.name != "$GLOBALS"),
        "superglobals are not listed: {globals:?}"
    );
    let children = backend.variables(items.reference).unwrap();
    assert!(
        children
            .iter()
            .any(|v| v.name.contains('x') && v.value == "1"),
        "{children:?}"
    );
    assert!(
        items.evaluate_name.is_none(),
        "globals are read-only (no evaluation path): {items:?}"
    );
    assert_eq!(
        backend
            .evaluate("$GLOBALS['items']['y'][1]", Some(top), "repl")
            .unwrap()
            .value,
        "3"
    );
    // Step over: line 5, `$sum` assigned.
    backend.resume(Resume::StepOver).unwrap();
    events_until(&mut backend, stopped);
    let frames = backend.stack().unwrap();
    assert_eq!(
        (frames[0].name.as_str(), frames[0].line),
        ("add", 5),
        "{frames:?}"
    );
    assert_eq!(variable(&mut backend, frames[0].id, "$sum"), "5");
    // Step out to the caller, then run to the end.
    backend.resume(Resume::StepOut).unwrap();
    events_until(&mut backend, stopped);
    let frames = backend.stack().unwrap();
    assert_eq!(frames[0].path.as_deref(), Some(calc.as_path()));
    assert!(frames[0].line >= 8, "{frames:?}");
    backend.resume(Resume::Continue).unwrap();
    let events = events_until(&mut backend, |e| *e == BackendEvent::Terminated);
    let output = child.wait_with_output().unwrap();
    let printed = String::from_utf8_lossy(&output.stdout).to_string()
        + &events
            .iter()
            .filter_map(|e| match e {
                BackendEvent::Output { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
    assert!(printed.contains("total=5"), "{printed:?} {events:?}");
    backend.disconnect(false);
}

/// The `php -S` process, stopped and reaped on drop.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `php -S` in the container with the debugger allowed to reach the IDE.
fn web_server(container: &Container, port: u16) -> Server {
    let launch = debug_environment(
        DebuggerKind::ZendDebugger,
        "host.docker.internal",
        port,
        "RUSTPHP",
        None,
    );
    let mut args: Vec<&str> = vec!["php"];
    args.extend(launch.php_args.iter().map(String::as_str));
    args.extend(["-S", "127.0.0.1:8080", "-t", REMOTE_ROOT]);
    let server = Server(
        container
            .exec(&[], &args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // Wait until the server accepts connections.
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let ok = container
            .exec(
                &[],
                &[
                    "php",
                    "-r",
                    "$s=@fsockopen('127.0.0.1',8080);echo $s?'up':'';",
                ],
            )
            .output()
            .unwrap();
        if String::from_utf8_lossy(&ok.stdout) == "up" {
            return server;
        }
        assert!(Instant::now() < deadline, "php -S never started");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The `name=value` cookies a start bookmarklet assigns
/// (`document.cookie="name"+'='+"value"+…`), as a `Cookie:` header value.
fn bookmarklet_cookies(script: &str) -> String {
    script
        .split("document.cookie=")
        .skip(1)
        .filter_map(|part| {
            let (name, rest) = part.strip_prefix('"')?.split_once("\"+'='+\"")?;
            let (value, _) = rest.split_once('"')?;
            Some(format!("{name}={value}"))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// A request from inside the container (`url`, optional `Cookie:` header);
/// returns the child producing the response body on stdout.
fn request(container: &Container, url: &str, cookie: Option<&str>) -> Child {
    let header = cookie
        .map(|c| format!("Cookie: {c}\r\n"))
        .unwrap_or_default();
    let code = format!(
        "$c = stream_context_create(['http' => ['header' => {header:?}, 'timeout' => 120]]); echo file_get_contents({url:?}, false, $c);"
    );
    container
        .exec(&[], &["php", "-r", &code])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn web_session(
    listener: &ZendListener,
    child: &mut Child,
    local_root: &Path,
    expected_session: &str,
    expected_original_url: Option<&str>,
) {
    let stream = accept(listener, child);
    let mapper = PathMapper::new(vec![PathMapping::new(
        local_root.to_str().unwrap(),
        REMOTE_ROOT,
    )]);
    let mut backend = ZendBackend::handshake(stream, mapper).expect("Zend handshake");
    assert_eq!(backend.script, format!("{REMOTE_ROOT}/index.php"));
    assert_eq!(
        backend.session_id(),
        Some(expected_session),
        "{:?}",
        backend.query
    );
    if let Some(url) = expected_original_url {
        assert_eq!(
            backend.request.original_url.as_deref(),
            Some(url),
            "{:?}",
            backend.query
        );
    }
    let index = local_root.join("index.php");
    let results = backend.set_breakpoints(
        &index,
        &[BreakpointRequest {
            line: 4,
            ..Default::default()
        }],
    );
    assert!(results[0].verified, "{results:?}");
    backend.configuration_done().unwrap();
    events_until(&mut backend, stopped);
    run_to(&mut backend, &index, 4);
    let frames = backend.stack().unwrap();
    assert_eq!(
        frames[0].path.as_deref(),
        Some(index.as_path()),
        "{frames:?}"
    );
    assert_eq!(variable(&mut backend, frames[0].id, "$name"), "\"zend\"");
    assert_eq!(
        backend
            .evaluate("strtoupper($greeting)", Some(frames[0].id), "repl")
            .unwrap()
            .value,
        "\"HELLO ZEND\""
    );
    backend.resume(Resume::Continue).unwrap();
    events_until(&mut backend, |e| *e == BackendEvent::Terminated);
    backend.disconnect(false);
}

#[test]
fn zend_web_sessions_from_the_query_and_the_toolbar_cookie() {
    let Some(image) = image() else {
        eprintln!("RUSTPHP_ZEND_TESTS unset; skipping the real Zend Debugger acceptance");
        return;
    };
    let local = project();
    let local_root: PathBuf = local.path().canonicalize().unwrap();
    let container = Container::start(&image, &local_root);
    let listener = ZendListener::bind(0, false).unwrap();
    let _server = web_server(&container, listener.port());
    // The IDE's "Start Debugger" URL: start_debug query with session and original URL.
    let original = "http://app.test/index.php?name=zend";
    let trigger = ZendTrigger::new("host.docker.internal", listener.port())
        .unwrap()
        .with_session("4711")
        .with_original_url(original);
    let url = trigger
        .url("http://127.0.0.1:8080/index.php?name=zend")
        .unwrap();
    let mut page = request(&container, &url, None);
    web_session(&listener, &mut page, &local_root, "4711", Some(original));
    let body = page.wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&body.stdout).contains("hello zend"),
        "{body:?}"
    );
    // The cookies the IDE's browser helper sets ("Generate trigger cookies",
    // then its Start bookmarklet), read back from the bookmarklet itself.
    let generated = ZendTrigger::new("host.docker.internal", listener.port())
        .unwrap()
        .with_session("4712")
        .cookie();
    let helper = rustphp_run::php::web::zend_toolbar_helper(&generated).unwrap();
    let cookie = bookmarklet_cookies(&helper.bookmarklets[0].1);
    assert_eq!(cookie, generated);
    let mut page = request(
        &container,
        "http://127.0.0.1:8080/index.php?name=zend",
        Some(&cookie),
    );
    web_session(&listener, &mut page, &local_root, "4712", None);
    let body = page.wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&body.stdout).contains("hello zend"),
        "{body:?}"
    );
}
