//! "Run with PHP debugger" / "Run with the Xdebug profiler" for `.http`
//! requests: listener wiring, cookie injection, the snapshot offer, and a
//! bounded end-to-end check against a loopback `php -S` with real Xdebug.
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

fn app_in(root: &Path) -> IdeApp {
    let mut app = super::super::php_run_ui::tests::app_with_project(root);
    app.settings_ui.php.ensure_loaded(Some(root));
    // An ephemeral loopback port: parallel tests never share 9003.
    app.settings_ui.php.project.debug.xdebug_ports = vec![0];
    app.settings_ui.php.project.debug.accept_external = false;
    app
}

fn status_text(app: &IdeApp) -> String {
    app.status
        .as_ref()
        .map(|(text, _)| text.clone())
        .unwrap_or_default()
}

fn http_request(url: &str, name: &str) -> HttpRequest {
    rustphp_http::parse(&format!("# @name {name}\nGET {url}\nCookie: theme=dark\n"))
        .into_iter()
        .next()
        .expect("one request")
}

/// A one-request loopback HTTP server: returns the request's `Cookie`
/// header through `on_request` and answers `200 ok`.
fn serve_once(on_request: impl FnOnce(String) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/",
        listener.local_addr().unwrap().port()
    );
    std::thread::spawn(move || {
        listener.set_nonblocking(false).expect("blocking accept");
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut cookie = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                break;
            }
            if let Some(value) = line
                .split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
                .map(|(_, value)| value.trim().to_string())
            {
                cookie = value;
            }
        }
        on_request(cookie);
        let mut stream = reader.into_inner();
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        );
        let _ = stream.flush();
    });
    url
}

fn wait_until(
    app: &mut IdeApp,
    ctx: &egui::Context,
    what: &str,
    mut done: impl FnMut(&mut IdeApp) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        app.poll_php_debug(ctx);
        app.poll_http_workspace(ctx);
        if let Some(session) = app.debug.as_mut() {
            session.poll();
        }
        if done(app) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: status {:?}", app.status);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn http_debug_run_starts_the_listener_and_sends_the_session_cookie() {
    let dir = crate::run_context::tests::ScratchDir::new("http-xdebug-debug");
    let mut app = app_in(&dir.0);
    assert!(!app.php_debug.is_listening());
    let (tx, rx) = std::sync::mpsc::channel();
    let url = serve_once(move |cookie| {
        let _ = tx.send(cookie);
    });
    let ctx = egui::Context::default();
    app.handle_http_events(
        vec![HttpEvent::RunWithPhpDebugger(
            Box::new(http_request(&url, "orders")),
            false,
        )],
        &ctx,
    );
    assert!(app.php_debug.is_listening(), "the listener is started");
    assert!(app.php_debug_listening.is_some());
    assert_eq!(app.bottom, Some(BottomTool::HttpClient));
    assert_eq!(app.php_debug.http_runs.len(), 1);
    let id = app.php_debug.http_runs[0].id;
    assert!(
        status_text(&app).contains("XDEBUG_SESSION=RUSTPHP"),
        "{:?}",
        app.status
    );
    let cookie = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the server received the request");
    assert_eq!(cookie, "theme=dark; XDEBUG_SESSION=RUSTPHP");
    wait_until(&mut app, &ctx, "response", |app| {
        app.http_panel.is_finished(id)
    });
    let (request, response) = app.http_panel.execution(id).unwrap();
    assert_eq!(request.headers, vec![("Cookie".to_string(), cookie)]);
    assert_eq!(response.unwrap().status, 200);
    assert!(
        app.php_debug.http_runs.is_empty(),
        "finished runs are retired"
    );
    // No engine connected: the Xdebug hint explains the silent response.
    assert!(
        status_text(&app).contains("without a debug connection"),
        "{:?}",
        app.status
    );
    // The listener stays on, as after the toolbar toggle.
    assert!(app.php_debug.is_listening());
    app.toggle_php_listening();
    assert!(!app.php_debug.is_listening());
}

#[test]
fn http_profiler_run_sends_the_profile_cookie_and_offers_the_snapshot() {
    let dir = crate::run_context::tests::ScratchDir::new("http-xdebug-profile");
    let mut app = app_in(&dir.0);
    let profiles = super::super::php_profiler_ui::snapshot_dir(&dir.0);
    std::fs::create_dir_all(&profiles).unwrap();
    let snapshot = profiles.join("cachegrind.out.http-test");
    let written = snapshot.clone();
    let url = serve_once(move |cookie| {
        assert_eq!(cookie, "theme=dark; XDEBUG_PROFILE=RUSTPHP");
        std::fs::write(
            &written,
            "version: 1\ncreator: xdebug 3.4.0\ncmd: /srv/index.php\npart: 1\npositions: line\n\nevents: Time_(10ns) Memory_(bytes)\n\nfl=(1) /srv/index.php\nfn=(1) {main}\n\n1 120 400\n\nsummary: 120 400\n\n",
        )
        .unwrap();
    });
    let ctx = egui::Context::default();
    app.handle_http_events(
        vec![HttpEvent::RunWithPhpDebugger(
            Box::new(http_request(&url, "profiled")),
            true,
        )],
        &ctx,
    );
    assert!(
        !app.php_debug.is_listening(),
        "profiling does not need the DBGp listener"
    );
    assert!(status_text(&app).contains("XDEBUG_PROFILE=RUSTPHP"));
    let id = app.php_debug.http_runs[0].id;
    wait_until(&mut app, &ctx, "snapshot offer", |app| {
        app.http_panel.xdebug_snapshot.is_some()
    });
    assert_eq!(
        app.http_panel.xdebug_snapshot,
        Some((id, snapshot.clone())),
        "the newest snapshot since the request is offered"
    );
    assert!(app.php_debug.http_runs.is_empty());
    app.handle_http_events(vec![HttpEvent::OpenXdebugSnapshot(snapshot)], &ctx);
    assert_eq!(app.bottom, Some(BottomTool::Profiler), "{:?}", app.status);
}

#[test]
fn http_debug_cookie_uses_the_proxy_idekey_and_trigger_value() {
    let dir = crate::run_context::tests::ScratchDir::new("http-xdebug-trigger");
    let mut app = app_in(&dir.0);
    app.settings_ui.php.project.debug.proxy_idekey = " TEAM ".into();
    app.settings_ui.php.project.debug.trigger_value = "secret".into();
    assert_eq!(app.http_xdebug_idekey(), "TEAM");
    // Nobody accepts: the request only has to be shaped and queued.
    let parked = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/", parked.local_addr().unwrap().port());
    let id = app
        .run_http_with_xdebug(http_request(&url, "guarded"), false)
        .expect("queued");
    let (request, _) = app.http_panel.execution(id).unwrap();
    assert_eq!(
        request.headers,
        vec![(
            "Cookie".to_string(),
            "theme=dark; XDEBUG_SESSION=TEAM; XDEBUG_TRIGGER=secret".to_string()
        )]
    );
    app.http_panel.stop(id);
    app.toggle_php_listening();
}

#[test]
fn http_gutter_debug_and_profile_modes_send_the_cookies() {
    use crate::run_context::RunMode;
    let dir = crate::run_context::tests::ScratchDir::new("http-xdebug-gutter");
    let mut app = app_in(&dir.0);
    let parked = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = parked.local_addr().unwrap().port();
    let file = dir.0.join("api.http");
    std::fs::write(
        &file,
        format!("### first\nGET http://127.0.0.1:{port}/a\n\n### second\nGET http://127.0.0.1:{port}/b\n"),
    )
    .unwrap();
    app.open_file(&file);
    let index = app.active.expect("the .http file is open");
    assert_eq!(app.tabs[index].state.language, Language::Http);
    app.gutter_run(index, 4, RunMode::Debug);
    assert!(app.php_debug.is_listening());
    let debug = app.php_debug.http_runs.last().unwrap().id;
    let (request, _) = app.http_panel.execution(debug).unwrap();
    assert!(request.url.ends_with("/b"), "{request:?}");
    assert_eq!(
        request.headers,
        vec![("Cookie".to_string(), "XDEBUG_SESSION=RUSTPHP".to_string())]
    );
    app.gutter_run(index, 1, RunMode::Profile);
    let profile = app.php_debug.http_runs.last().unwrap().id;
    let (request, _) = app.http_panel.execution(profile).unwrap();
    assert!(request.url.ends_with("/a"), "{request:?}");
    assert_eq!(
        request.headers,
        vec![("Cookie".to_string(), "XDEBUG_PROFILE=RUSTPHP".to_string())]
    );
    app.gutter_run(index, 1, RunMode::Coverage);
    assert!(status_text(&app).contains("not available for HTTP requests"));
    app.http_panel.stop_all();
    app.toggle_php_listening();
}

struct OwnedPhp(std::process::Child);

impl Drop for OwnedPhp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// End to end without the GUI: `php -S` on loopback with Xdebug loaded for
/// that child only (`start_with_request=trigger`), the request sent with the
/// `XDEBUG_SESSION` cookie, the engine's DBGp connection accepted by the
/// IDE listener and shown as a debug session stopped at the breakpoint.
#[test]
fn http_debug_run_with_real_xdebug_opens_a_debug_session() {
    use rustphp_debug::php::launch::{xdebug_available, xdebug_extension_to_load};
    let Ok(php) = which::which("php") else {
        eprintln!("SKIP real Xdebug over HTTP: PHP CLI is not installed");
        return;
    };
    if !xdebug_available(&php) {
        eprintln!(
            "SKIP real Xdebug over HTTP: Xdebug is not installed for {}",
            php.display()
        );
        return;
    }
    let dir = crate::run_context::tests::ScratchDir::new("http-xdebug-live");
    let script = dir.0.join("index.php");
    std::fs::write(
        &script,
        "<?php\n$answer = 21 * 2;\necho \"answer=$answer\\n\";\n",
    )
    .unwrap();
    let mut app = app_in(&dir.0);
    app.breakpoints.toggle(&script, 2);
    let listener_port = app.ensure_php_listening().expect("loopback DBGp listener");
    let web_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut command = std::process::Command::new(&php);
    if let Some(extension) = xdebug_extension_to_load(&php) {
        command.arg(format!("-dzend_extension={extension}"));
    }
    let child = command
        .args([
            "-dxdebug.mode=debug",
            "-dxdebug.start_with_request=trigger",
            "-dxdebug.client_host=127.0.0.1",
            &format!("-dxdebug.client_port={listener_port}"),
            "-S",
            &format!("127.0.0.1:{web_port}"),
            "-t",
        ])
        .arg(&dir.0)
        .env_remove("PHP_IDE_CONFIG")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn php -S");
    let _php = OwnedPhp(child);
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", web_port)).is_err() {
        assert!(Instant::now() < deadline, "php -S did not start listening");
        std::thread::sleep(Duration::from_millis(50));
    }
    // A plain request runs to completion: no cookie, no debug session.
    let plain = {
        let mut stream = TcpStream::connect(("127.0.0.1", web_port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream
            .write_all(b"GET /index.php HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut body = String::new();
        stream.read_to_string(&mut body).unwrap();
        body
    };
    assert!(plain.contains("answer=42"), "{plain}");
    let ctx = egui::Context::default();
    app.poll_php_debug(&ctx);
    assert!(app.debug.is_none());

    let url = format!("http://127.0.0.1:{web_port}/index.php");
    app.handle_http_events(
        vec![HttpEvent::RunWithPhpDebugger(
            Box::new(http_request(&url, "live")),
            false,
        )],
        &ctx,
    );
    let id = app.php_debug.http_runs[0].id;
    wait_until(&mut app, &ctx, "stop at the breakpoint", |app| {
        app.debug
            .as_ref()
            .is_some_and(|session| session.is_stopped() && !session.frames.is_empty())
    });
    assert_eq!(app.bottom, Some(BottomTool::Debug));
    let session = app.debug.as_ref().unwrap();
    assert_eq!(session.frames[0].path.as_deref(), Some(script.as_path()));
    assert_eq!(session.frames[0].line, 2);
    assert!(session.name.contains("index.php"), "{}", session.name);
    assert!(
        !app.http_panel.is_finished(id),
        "the response waits while the script is paused"
    );
    app.debug.as_mut().unwrap().stop();
    wait_until(&mut app, &ctx, "response after stop", |app| {
        app.http_panel.is_finished(id)
    });
    assert!(app.php_debug.http_runs.is_empty());
    assert!(
        !status_text(&app).contains("without a debug connection"),
        "{:?}",
        app.status
    );
    app.toggle_php_listening();
    assert!(!app.php_debug.is_listening());
}
