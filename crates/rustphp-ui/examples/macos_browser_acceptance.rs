//! macOS acceptance probe for Web Browsers and Preview: the stock browser
//! entries (Safari, Chrome, Firefox, Edge) opened through the real preview
//! host and launch planner, the Open URL action, the WKWebView child view of
//! [`rustphp_ui::web_preview_host::Host`] (`--host-probe`), and the built-in
//! preview of the real IDE (`--gui`). Run on a macOS CI runner by
//! `scripts/qa/macos-pack/accept.sh`; it opens visible browser and IDE windows,
//! so never run it on a desktop somebody is using. Prints JSON.
//!
//! Usage:
//!   macos_browser_acceptance --work <empty dir> [--gui <RustPHP.app/Contents/MacOS/rustphp>]
//!   macos_browser_acceptance --work <empty dir> --host-probe
//!
//! The browser steps use the stock `open -a <App> $URL$` entries unchanged.
//! `open` returns at once and the browser keeps running, so each browser is
//! ended with `killall` after its page reported back.

use rustphp_settings::web_browsers::{Kind, Profile};
use rustphp_ui::web_browser_workspace::{launch, validated_url, Launch};
use rustphp_ui::web_preview_server::Server;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Requests seen by the beacon listener: (request target, User-Agent).
type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// Application name for `open -a` / Finder and process name for `killall`.
fn application(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Chrome => ("Google Chrome", "Google Chrome"),
        Kind::Firefox => ("Firefox", "firefox"),
        Kind::Edge => ("Microsoft Edge", "Microsoft Edge"),
        _ => ("Safari", "Safari"),
    }
}

fn installed(kind: Kind) -> bool {
    std::process::Command::new("open")
        .args(["-Ra", application(kind).0])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn main() {
    let mut work = None;
    let mut gui = None;
    let mut host_probe = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--work" => work = args.next().map(PathBuf::from),
            "--gui" => gui = args.next().map(PathBuf::from),
            "--host-probe" => host_probe = true,
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let Some(work) = work else {
        eprintln!("--work <dir> is required");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&work).expect("work directory");
    let work = std::fs::canonicalize(&work).expect("work directory");
    // The preview host keeps its capability folder under the config dir.
    std::env::set_var("RUSTPHP_CONFIG_DIR", work.join("config"));
    std::env::set_var("RUSTPHP_SYSTEM_DIR", work.join("system"));
    if host_probe {
        let report = host_probe::run(&work);
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        return;
    }

    let seen: Seen = Arc::default();
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("beacon listener");
    let beacon = listener.local_addr().unwrap().port();
    {
        let seen = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let seen = seen.clone();
                std::thread::spawn(move || answer(stream, &seen));
            }
        });
    }

    let project = work.join("web project");
    write_site(&project, beacon);
    let index = project.join("index.html");
    let mut report = serde_json::Map::new();
    report.insert("work".into(), json!(work));
    report.insert("beacon_port".into(), json!(beacon));

    let kinds = [Kind::Safari, Kind::Chrome, Kind::Firefox, Kind::Edge];
    let mut detection = serde_json::Map::new();
    for kind in kinds {
        let profile = Profile::template(kind);
        let plan = match launch(&profile, "http://127.0.0.1/") {
            Ok(Launch::Program { program, args }) => json!({"program": program, "args": args}),
            Ok(Launch::System(url)) => json!({"system": url}),
            Err(e) => json!({"error": e}),
        };
        detection.insert(
            profile.name.clone(),
            json!({
                "enabled": profile.enabled,
                "configured": format!("{} {}", profile.program, profile.arguments),
                "plan": plan,
                "installed": installed(kind),
            }),
        );
    }
    report.insert("detection".into(), Value::Object(detection));
    report.insert(
        "system_plan".into(),
        json!(format!(
            "{:?}",
            launch(&Profile::template(Kind::System), "http://127.0.0.1:1/a b")
        )),
    );
    report.insert(
        "rejected_urls".into(),
        json!([
            "javascript:alert(1)",
            "https://user:secret@example.org/",
            "https://example.org/\n--flag"
        ]
        .iter()
        .map(|u| validated_url(u).is_err())
        .collect::<Vec<_>>()),
    );

    // Open in browser: the real capability preview host serves the project and
    // every installed browser loads it through its stock entry.
    let server = match Server::start(&project, false, Default::default()) {
        Ok(server) => server,
        Err(e) => {
            report.insert("preview_server_error".into(), json!(e));
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            return;
        }
    };
    let page = server.url(&index).expect("preview URL");
    report.insert(
        "preview_url_origin".into(),
        json!(format!("http://{}", server.address)),
    );
    let mut runs = Vec::new();
    for kind in kinds {
        let name = Profile::template(kind).name;
        if !installed(kind) {
            runs.push(json!({"browser": name, "skipped": "not installed"}));
            continue;
        }
        let tag = name.to_ascii_lowercase();
        let url = format!("{page}?kind={tag}");
        let mut run = open_and_quit(kind, &work, &tag, &url, &seen, false, |path| {
            path.starts_with("/beacon?") && path.contains(&format!("kind={tag}&"))
        });
        // The page then follows its own link: navigation inside the preview host.
        let followed = wait_for(&seen, 0, Duration::from_secs(20), |path| {
            path.starts_with("/followed?") && path.contains(&format!("kind={tag}&"))
        });
        run["navigation"] = json!(followed.is_some());
        run["ok"] = json!(run["ok"] == json!(true) && followed.is_some());
        run["quit"] = quit(kind);
        runs.push(run);
    }
    report.insert("open_in_browser".into(), json!(runs));

    // Open URL: an address typed by the user, with an escaped space, an
    // option-like value and quotes, reaches Safari as one argument, unchanged.
    let target = "/open-url?q=a%20b&next=--private&x=%22quoted%22";
    let url = format!("http://127.0.0.1:{beacon}{target}");
    let mut run = open_and_quit(Kind::Safari, &work, "open-url", &url, &seen, true, |path| {
        path == target
    });
    run["expected_target"] = json!(target);
    report.insert("open_url".into(), run);
    drop(server);

    // The IDE's own built-in preview (WKWebView), opened by the real action.
    if let Some(exe) = gui {
        report.insert("embedded".into(), embedded(&exe, &work, beacon, &seen));
    }
    report.insert(
        "beacon_requests".into(),
        json!(seen
            .lock()
            .unwrap()
            .iter()
            .map(|(p, _)| p.clone())
            .collect::<Vec<_>>()),
    );
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}

fn wait_for(
    seen: &Seen,
    from: usize,
    timeout: Duration,
    matches: impl Fn(&str) -> bool,
) -> Option<(String, String)> {
    let deadline = Instant::now() + timeout;
    loop {
        let hit = seen.lock().unwrap()[from..]
            .iter()
            .find(|(path, _)| matches(path))
            .cloned();
        if hit.is_some() || Instant::now() > deadline {
            return hit;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn running(process: &str) -> bool {
    std::process::Command::new("pgrep")
        .args(["-x", process])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn quit(kind: Kind) -> Value {
    let process = application(kind).1;
    let _ = std::process::Command::new("killall").arg(process).output();
    let deadline = Instant::now() + Duration::from_secs(15);
    while running(process) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    if running(process) {
        let _ = std::process::Command::new("killall")
            .args(["-9", process])
            .output();
        std::thread::sleep(Duration::from_secs(1));
    }
    json!({"process": process, "gone": !running(process)})
}

/// Launches `url` with the stock entry of `kind` exactly as the IDE does
/// (launch plan, then a temporary Program run configuration in a launcher
/// `RunSession`) and waits for the page to report back.
fn open_and_quit(
    kind: Kind,
    work: &Path,
    tag: &str,
    url: &str,
    seen: &Seen,
    quit_after: bool,
    matches: impl Fn(&str) -> bool,
) -> Value {
    let profile = Profile::template(kind);
    let mut out = json!({"browser": profile.name, "tag": tag, "url": url});
    let (program, args) = match launch(&profile, url) {
        Ok(Launch::Program { program, args }) => (program, args),
        other => {
            out["ok"] = json!(false);
            out["error"] = json!(format!("{other:?}"));
            return out;
        }
    };
    out["program"] = json!(program);
    out["args"] = json!(args);
    out["url_is_one_argument"] = json!(args.iter().filter(|a| a.as_str() == url).count() == 1);
    let before = seen.lock().unwrap().len();
    let cfg = rustphp_project::RunConfig {
        name: format!("Browser launcher: {}", profile.name),
        kind: rustphp_project::RunConfigKind::Program { program, args },
        working_dir: Some(work.to_path_buf()),
        temporary: true,
        add_content_roots: false,
        add_source_roots: false,
        ..Default::default()
    };
    let started = Instant::now();
    // The IDE starts browsers as launcher sessions (see web_preview_ui.rs).
    let mut session = rustphp_run::RunSession::spawn_launcher(1, &cfg, work);
    let deadline = started + Duration::from_secs(90);
    let hit = loop {
        session.poll();
        let hit = seen.lock().unwrap()[before..]
            .iter()
            .find(|(path, _)| matches(path))
            .cloned();
        if hit.is_some() || Instant::now() > deadline {
            break hit;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    out["load_ms"] = json!(started.elapsed().as_millis());
    out["loaded"] = json!(hit.is_some());
    if let Some((path, agent)) = &hit {
        out["request"] = json!(path);
        out["user_agent"] = json!(agent);
        if path.starts_with("/beacon?") {
            out["javascript"] = json!(path.contains("js=42"));
            out["stylesheet"] = json!(path.contains("css=rgb(1%2C%202%2C%203)"));
        }
    }
    // `open` hands the URL to the application and exits.
    let exit_deadline = Instant::now() + Duration::from_secs(20);
    while session.is_running() && Instant::now() < exit_deadline {
        session.poll();
        std::thread::sleep(Duration::from_millis(50));
    }
    out["launcher_exited"] = json!(!session.is_running());
    out["status"] = json!(format!("{:?}", session.status));
    out["output_tail"] = json!(session
        .text()
        .lines()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>());
    if !session.is_running() {
        // Nothing of the launcher is left to stop.
    } else {
        session.stop();
    }
    let complete = hit.as_ref().is_some_and(|(path, _)| {
        !path.starts_with("/beacon?")
            || (path.contains("js=42") && path.contains("css=rgb(1%2C%202%2C%203)"))
    });
    out["ok"] = json!(complete && out["launcher_exited"] == json!(true));
    if quit_after {
        out["quit"] = quit(kind);
    }
    out
}

fn embedded(exe: &Path, work: &Path, beacon: u16, seen: &Seen) -> Value {
    let project = work.join("gui project");
    write_site(&project, beacon);
    let config = work.join("gui-config");
    let system = work.join("gui-system");
    std::fs::create_dir_all(&config).unwrap();
    let screenshot = work.join("embedded-ide-screenshot.png");
    let screen = work.join("embedded-screen.png");
    let before = seen.lock().unwrap().len();
    let started = Instant::now();
    let mut command = std::process::Command::new(exe);
    command
        .arg(&project)
        .arg("--open-file")
        .arg(project.join("index.html"))
        .arg("--action")
        .arg("WebPreview.Open")
        .arg("--screenshot")
        .arg(&screenshot)
        .env("RUSTPHP_CONFIG_DIR", &config)
        .env("RUSTPHP_SYSTEM_DIR", &system)
        .env("RUSTPHP_TRUST_ALL", "1")
        .env("RUSTPHP_SMOKE_DELAY", "25")
        .env("RUSTPHP_SMOKE_DEADLINE", "60")
        .current_dir(&project);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return json!({"ok": false, "error": format!("cannot start {}: {e}", exe.display())})
        }
    };
    let deadline = started + Duration::from_secs(90);
    let mut exited = None;
    let hit = loop {
        let hit = seen.lock().unwrap()[before..]
            .iter()
            .find(|(path, _)| path.starts_with("/beacon?") && path.contains("kind=embedded&"))
            .cloned();
        if exited.is_none() {
            exited = child.try_wait().ok().flatten();
        }
        if hit.is_some() || exited.is_some() || Instant::now() > deadline {
            break hit;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let load_ms = started.elapsed().as_millis();
    let followed = wait_for(seen, before, Duration::from_secs(15), |path| {
        path.starts_with("/followed?") && path.contains("kind=embedded&")
    });
    // The whole screen while the child view is shown (the IDE's own screenshot
    // is the egui frame only, without the native child view).
    let screen_captured = exited.is_none()
        && std::process::Command::new("screencapture")
            .arg("-x")
            .arg(&screen)
            .status()
            .is_ok_and(|status| status.success());
    // The smoke screenshot closes the IDE by itself; never leave it open.
    let close_deadline = Instant::now() + Duration::from_secs(90);
    while exited.is_none() && Instant::now() < close_deadline {
        exited = child.try_wait().ok().flatten();
        std::thread::sleep(Duration::from_millis(200));
    }
    let killed = if exited.is_none() {
        let _ = child.kill();
        exited = child.wait().ok();
        true
    } else {
        false
    };
    let mut out = json!({
        "loaded": hit.is_some(),
        "navigation": followed.is_some(),
        "load_ms": load_ms,
        "exit": exited.map(|s| format!("{s:?}")),
        "killed_after_timeout": killed,
        "ide_screenshot": screenshot.is_file(),
        "screen_capture": screen_captured && screen.is_file(),
        "log": std::fs::read_to_string(system.join("log").join("rustphp.log"))
            .map(|t| t.lines().rev().take(15).map(str::to_string).collect::<Vec<_>>())
            .unwrap_or_default(),
    });
    if let Some((path, agent)) = &hit {
        out["request"] = json!(path);
        out["user_agent"] = json!(agent);
        out["javascript"] = json!(path.contains("js=42"));
        out["stylesheet"] = json!(path.contains("css=rgb(1%2C%202%2C%203)"));
    }
    out["ok"] = json!(
        hit.is_some()
            && followed.is_some()
            && !killed
            && out["javascript"] == json!(true)
            && out["stylesheet"] == json!(true)
    );
    out
}

fn write_site(project: &Path, beacon: u16) {
    std::fs::create_dir_all(project).unwrap();
    std::fs::write(
        project.join("index.html"),
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>RustPHP macOS browser acceptance</title>\n\
         <link rel=\"stylesheet\" href=\"style.css\"></head>\n\
         <body><h1 id=\"value\">RustPHP preview</h1><a id=\"next\" href=\"next.html\">next</a>\n\
         <script src=\"app.js\"></script></body></html>\n",
    )
    .unwrap();
    std::fs::write(
        project.join("next.html"),
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>RustPHP preview: second page</title>\n\
         <link rel=\"stylesheet\" href=\"style.css\"></head>\n\
         <body><h1 id=\"value\">RustPHP preview, second page</h1><script src=\"next.js\"></script></body></html>\n",
    )
    .unwrap();
    std::fs::write(
        project.join("style.css"),
        "body { background: rgb(255, 244, 200); font-family: sans-serif; }\n#value { color: rgb(1, 2, 3); }\n",
    )
    .unwrap();
    // The beacon proves the page's JavaScript ran and its stylesheet (served
    // by the same host) applied; an image request needs no CORS. The page then
    // follows its own same-origin link, and the second page reports back.
    std::fs::write(
        project.join("app.js"),
        format!(
            "window.addEventListener('load', () => {{\n\
             const kind = new URLSearchParams(location.search).get('kind') || 'embedded';\n\
             const color = getComputedStyle(document.getElementById('value')).color;\n\
             new Image().src = 'http://127.0.0.1:{beacon}/beacon?kind=' + encodeURIComponent(kind) +\n\
             '&js=' + (6 * 7) + '&css=' + encodeURIComponent(color) + '&t=' + Date.now();\n\
             const next = document.getElementById('next');\n\
             next.href = 'next.html?kind=' + encodeURIComponent(kind);\n\
             setTimeout(() => next.click(), 1500);\n\
             }});\n"
        ),
    )
    .unwrap();
    std::fs::write(
        project.join("next.js"),
        format!(
            "window.addEventListener('load', () => {{\n\
             const kind = new URLSearchParams(location.search).get('kind') || 'embedded';\n\
             new Image().src = 'http://127.0.0.1:{beacon}/followed?kind=' + encodeURIComponent(kind) +\n\
             '&t=' + Date.now();\n\
             }});\n"
        ),
    )
    .unwrap();
}

fn answer(mut stream: TcpStream, seen: &Seen) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    while !buffer.windows(4).any(|w| w == b"\r\n\r\n") && buffer.len() < 65536 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    }
    let text = String::from_utf8_lossy(&buffer);
    let mut lines = text.lines();
    let target = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default()
        .to_string();
    let agent = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
        .map(|(_, value)| value.trim().to_string())
        .unwrap_or_default();
    if !target.is_empty() {
        seen.lock().unwrap().push((target, agent));
    }
    let body = "ok";
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
}

/// The actual native child view inside an eframe window: loads a page from a
/// local HTTP server, runs its JavaScript (the title it sets arrives as
/// `Event::Title`), follows a same-origin link (`Event::Navigated`) and refuses
/// a cross-origin navigation (`Event::External`, never requested). The same
/// steps as the Linux WebKitGTK acceptance test in `web_preview_host.rs`.
#[cfg(feature = "native-web-preview")]
mod host_probe {
    use super::*;
    use rustphp_ui::web_preview_host::{Event, Host};

    fn serve() -> (u16, crossbeam_channel::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = crossbeam_channel::unbounded();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let _ = tx.send(path.clone());
                let body = if path.starts_with("/next") {
                    // Another origin (localhost, not 127.0.0.1): refused as External.
                    format!("<html><head><title>next</title></head><body style=\"background:#cde\"><h1>second page</h1><script>document.title='next-'+(6*7);setTimeout(()=>location.href='http://localhost:{port}/blocked',1500)</script></body></html>")
                } else {
                    "<html><head><title>first</title></head><body style=\"background:#fec\"><h1>WKWebView child view</h1><a id=l href=\"/next\">n</a><script>document.title='js-'+(6*7);setTimeout(()=>document.getElementById('l').click(),4000)</script></body></html>".to_string()
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
            }
        });
        (port, rx)
    }

    struct Probe {
        host: Host,
        url: String,
        started: bool,
        captured: bool,
        screen: PathBuf,
        error: Arc<Mutex<Option<String>>>,
        events: (
            crossbeam_channel::Sender<Event>,
            crossbeam_channel::Receiver<Event>,
        ),
        seen: Arc<Mutex<Vec<String>>>,
        finished: Option<Instant>,
        deadline: Instant,
    }

    impl eframe::App for Probe {
        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            let ctx = ui.ctx().clone();
            ui.label("WKWebView acceptance");
            if !self.started {
                if let Some(window) = eframe::native_window::get(&ctx, egui::ViewportId::ROOT) {
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(10., 40.), egui::vec2(600., 400.));
                    let scale = ctx.pixels_per_point();
                    let result = self
                        .host
                        .navigate(
                            window.as_ref(),
                            &self.url,
                            rect,
                            scale,
                            true,
                            self.events.0.clone(),
                        )
                        .and_then(|()| self.host.show(rect, scale, 1.0));
                    if let Err(e) = result {
                        *self.error.lock().unwrap() = Some(e);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    self.started = true;
                }
            }
            self.host.pump();
            let mut seen = self.seen.lock().unwrap();
            while let Ok(event) = self.events.1.try_recv() {
                seen.push(match event {
                    Event::Title(title) => format!("title:{title}"),
                    Event::Navigated(url) => format!("nav:{url}"),
                    Event::External(url) => format!("external:{url}"),
                });
            }
            if !self.captured && seen.iter().any(|e| e == "title:js-42") {
                self.captured = true;
                // The first page stays for four seconds; capture the screen with it.
                let _ = std::process::Command::new("screencapture")
                    .arg("-x")
                    .arg(&self.screen)
                    .spawn();
            }
            if self.finished.is_none() && seen.iter().any(|e| e.starts_with("external:")) {
                self.finished = Some(Instant::now());
            }
            // Leave time for a wrongly allowed cross-origin request to arrive.
            if self
                .finished
                .is_some_and(|at| at.elapsed() > Duration::from_secs(2))
                || Instant::now() > self.deadline
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(20));
        }
    }

    pub fn run(work: &Path) -> Value {
        let (port, requests) = serve();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let error = Arc::new(Mutex::new(None));
        let screen = work.join("host-probe-screen.png");
        let probe = Probe {
            host: Host::default(),
            url: format!("http://127.0.0.1:{port}/"),
            started: false,
            captured: false,
            screen: screen.clone(),
            error: error.clone(),
            events: crossbeam_channel::unbounded(),
            seen: seen.clone(),
            finished: None,
            deadline: Instant::now() + Duration::from_secs(90),
        };
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([640., 480.]),
            ..Default::default()
        };
        let window = eframe::run_native(
            "wkwebview-acceptance",
            options,
            Box::new(|_| Ok(Box::new(probe))),
        )
        .map_err(|e| e.to_string());
        std::thread::sleep(Duration::from_millis(500));
        let seen = seen.lock().unwrap().clone();
        let paths: Vec<String> = requests.try_iter().collect();
        let blocked = format!("external:http://localhost:{port}/blocked");
        let checks = json!({
            "host_available": Host::available(),
            "window": window.is_ok(),
            "javascript_title": seen.iter().any(|e| e == "title:js-42"),
            "link_followed": seen.iter().any(|e| e.starts_with("nav:") && e.ends_with("/next")),
            "second_page_script": seen.iter().any(|e| e == "title:next-42"),
            "cross_origin_reported_external": seen.contains(&blocked),
            "requested_first_and_next": paths.iter().any(|p| p == "/") && paths.iter().any(|p| p == "/next"),
            "cross_origin_never_requested": !paths.iter().any(|p| p == "/blocked"),
            "screen_capture": screen.is_file(),
        });
        let ok = checks
            .as_object()
            .unwrap()
            .iter()
            .all(|(name, value)| name == "screen_capture" || value == &json!(true));
        json!({
            "ok": ok,
            "checks": checks,
            "events": seen,
            "requests": paths,
            "window_error": window.err(),
            "host_error": error.lock().unwrap().clone(),
        })
    }
}

#[cfg(not(feature = "native-web-preview"))]
mod host_probe {
    use super::*;
    pub fn run(_work: &Path) -> Value {
        json!({"ok": false, "error": "built without native-web-preview"})
    }
}
