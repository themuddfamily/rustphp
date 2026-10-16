//! Real external Chrome against the App's production capability preview host.
//! This does not substitute for native Wry/WebKitGTK engine acceptance.
use super::*;
use std::{
    collections::BTreeMap,
    io::Read,
    path::PathBuf,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(30);
const DRIVER: &str = r#"import json,sys,time,urllib.request,websocket
port,origin,method,params=sys.argv[1:]
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
deadline=time.monotonic()+10
while True:
    with opener.open('http://127.0.0.1:'+port+'/json/list',timeout=10) as response:
        pages=json.load(response)
    all_pages=pages
    pages=[page for page in pages if page.get('type')=='page' and page.get('url','').startswith(origin)]
    if pages or time.monotonic()>=deadline:break
    time.sleep(0.05)
assert len(pages)==1, ('expected exactly one owned preview tab',origin,all_pages)
socket=websocket.create_connection(pages[0]['webSocketDebuggerUrl'],timeout=15,suppress_origin=True,http_no_proxy=['127.0.0.1','localhost'])
try:
    request={'id':1,'method':method,'params':json.loads(params)}
    retryable=request['params'].get('expression','').startswith('(()=>')
    deadline=time.monotonic()+15
    socket.send(json.dumps(request))
    while True:
        result=json.loads(socket.recv())
        if result.get('id')==1:
            error=result.get('error',{}).get('message','')
            if retryable and time.monotonic()<deadline and any(text in error for text in ['Cannot find context','Execution context was destroyed','Inspected target navigated']):
                time.sleep(0.05)
                socket.send(json.dumps(request))
                continue
            assert 'error' not in result, result
            assert 'exceptionDetails' not in result.get('result',{}), result
            print('RUSTPY_REAL_CDP='+json.dumps(result['result']),flush=True)
            break
finally:
    socket.close()
"#;

fn required(name: &str) -> PathBuf {
    let path =
        PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("explicit {name} required")));
    assert!(
        path.is_absolute() && path.is_file(),
        "{name}: actual absolute provider required"
    );
    path
}
fn identity(pid: u32) -> Option<(u32, u32, String)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields = text
        .rsplit_once(") ")?
        .1
        .split_whitespace()
        .collect::<Vec<_>>();
    Some((
        pid,
        fields.get(1)?.parse().ok()?,
        fields.get(19)?.to_string(),
    ))
}
fn descendants(parent: u32) -> BTreeMap<u32, String> {
    let mut owners = BTreeMap::new();
    let (_, _, start) = identity(parent).expect("actual browser identity");
    owners.insert(parent, start);
    let all = std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(identity)
        .collect::<Vec<_>>();
    loop {
        let before = owners.len();
        for (pid, ppid, start) in &all {
            if owners.contains_key(ppid) {
                owners.insert(*pid, start.clone());
            }
        }
        if owners.len() == before {
            return owners;
        }
    }
}
fn finish(session: &mut RunSession) {
    let deadline = Instant::now() + LIMIT;
    while session.owns_process() {
        session.poll();
        assert!(
            Instant::now() < deadline,
            "owned browser/control process failed retirement: {} {}",
            session.lifecycle_stamp(),
            session.text()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    session.poll();
}
fn cdp(python: &Path, root: &Path, port: u16, origin: &str, expression: &str) -> serde_json::Value {
    let args = vec!["-I".into(), "-u".into(), "-c".into(), DRIVER.into(), port.to_string(), origin.into(), "Runtime.evaluate".into(), serde_json::json!({"expression":expression,"awaitPromise":true,"returnByValue":true,"timeout":15000}).to_string()];
    let env = BTreeMap::from([
        ("NO_PROXY".into(), "127.0.0.1,localhost".into()),
        ("no_proxy".into(), "127.0.0.1,localhost".into()),
    ]);
    let mut driver =
        RunSession::spawn_command(9901, "Actual Chrome CDP control", python, &args, root, &env);
    finish(&mut driver);
    assert_eq!(
        driver.status,
        rustpy_run::SessionStatus::Exited(0),
        "{}",
        driver.text()
    );
    let output = driver.text();
    let result: serde_json::Value = serde_json::from_str(
        output
            .lines()
            .find_map(|line| line.strip_prefix("RUSTPY_REAL_CDP="))
            .expect("actual browser protocol response"),
    )
    .unwrap();
    result["result"]["value"].clone()
}
fn rendered(
    python: &Path,
    root: &Path,
    port: u16,
    origin: &str,
    expected: &str,
) -> serde_json::Value {
    let deadline = Instant::now() + LIMIT;
    loop {
        // A save reload destroys the old JS execution context. Observe fresh
        // actual page snapshots instead of holding a promise in that context.
        let value = cdp(python, root, port, origin, "(()=>{const node=document.getElementById('value');return {text:node?.textContent??null,js:window.actualJavaScript??null,color:node?getComputedStyle(node).color:null,url:location.href,title:document.title}})()");
        if value["text"] == expected && value["js"] == 42 {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "actual DOM/reload did not reach {expected}: {value}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
fn html(value: &str) -> String {
    format!("<!doctype html><html><head><meta charset='utf-8'><title>actual π {value}</title><link rel='stylesheet' href='style.css'></head><body><p id='value'>{value}</p><a id='next' href='next%20%CF%80.html'>Next π</a><script src='app.js'></script></body></html>")
}

#[test]
#[ignore = "explicit actual Linux Chrome + selected Python websocket-client SDK; central isolated two-core actor only"]
fn configured_app_chrome_renders_navigates_reloads_saved_source_and_retires_owned_tree() {
    assert_eq!(std::env::var("RUSTPY_BROWSER_ADMITTED").as_deref(), Ok("1"));
    let chrome = required("RUSTPY_BROWSER_CHROME");
    let python = required("RUSTPY_BROWSER_TEST_PYTHON");
    assert!(python
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("pyvenv.cfg")
        .is_file());
    let mut magic = [0; 4];
    std::fs::File::open(&chrome)
        .unwrap()
        .read_exact(&mut magic)
        .unwrap();
    assert_eq!(
        &magic, b"\x7fELF",
        "browser admission requires genuine Linux binary, not a wrapper"
    );
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let affinity = status
        .lines()
        .find(|line| line.starts_with("Cpus_allowed_list:"))
        .unwrap()
        .to_owned();
    let cpus = affinity
        .split_once(':')
        .unwrap()
        .1
        .trim()
        .split(',')
        .flat_map(|part| {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            first.parse::<u32>().unwrap()..=last.parse::<u32>().unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        cpus.len(),
        2,
        "central actor must impose inherited two-core affinity"
    );
    let cores = cpus
        .iter()
        .map(|cpu| {
            let base = format!("/sys/devices/system/cpu/cpu{cpu}/topology");
            (
                std::fs::read_to_string(format!("{base}/physical_package_id")).unwrap(),
                std::fs::read_to_string(format!("{base}/core_id")).unwrap(),
            )
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        cores.len(),
        2,
        "central actor must use distinct physical cores"
    );
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    assert!(
        stat.rsplit_once(") ")
            .unwrap()
            .1
            .split_whitespace()
            .nth(16)
            .unwrap()
            .parse::<i32>()
            .unwrap()
            >= 10
    );
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let path = project.join("index π.html");
    std::fs::write(&path, html("disk π")).unwrap();
    std::fs::write(project.join("next π.html"), html("next π")).unwrap();
    std::fs::write(
        project.join("style.css"),
        "#value { color: rgb(12, 34, 56); }",
    )
    .unwrap();
    std::fs::write(project.join("app.js"), "window.actualJavaScript=6*7;").unwrap();
    let profile = root.path().join("private-chrome-profile");
    std::fs::create_dir(&profile).unwrap();
    let arguments = rustpy_project::configuration_types::quote_arguments(&[
        "--headless=new".into(),
        "--no-sandbox".into(),
        "--disable-gpu".into(),
        "--disable-dev-shm-usage".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-background-networking".into(),
        "--disable-extensions".into(),
        "--disable-component-update".into(),
        "--disable-sync".into(),
        "--disable-breakpad".into(),
        "--disable-crash-reporter".into(),
        "--renderer-process-limit=2".into(),
        "--num-raster-threads=2".into(),
        "--remote-debugging-address=127.0.0.1".into(),
        "--remote-debugging-port=0".into(),
        format!("--user-data-dir={}", profile.display()),
        "$URL$".into(),
    ]);
    let mut settings = Settings::default();
    settings.editor.ensure_newline_at_eof = false;
    settings.editor.strip_trailing_spaces_on_save = rustpy_settings::StripTrailing::None;
    settings.web_browsers.default = DefaultBrowser::Profile("actual-owned-chrome".into());
    settings.web_browsers.reload_on_save = true;
    settings.web_browsers.profiles.push(Profile {
        id: "actual-owned-chrome".into(),
        name: "Actual owned Chrome".into(),
        kind: Kind::Chrome,
        program: chrome.to_string_lossy().into_owned(),
        arguments,
        enabled: true,
    });
    // A welcome App intentionally owns no cwd-discovered project. Admission
    // below therefore exercises trust of this captured preview folder alone.
    let mut app = IdeApp::new_welcome(settings);
    app.open_file(&path);
    app.safe_mode = true;
    app.open_current_web_preview(false);
    assert!(
        app.run_panel.sessions.is_empty() && app.web_preview.server.is_none(),
        "untrusted App cannot launch or serve executable preview"
    );
    assert!(app.settings.trust_project(&project));
    app.safe_mode = false;
    let index = app.active.unwrap();
    app.tabs[index]
        .state
        .doc
        .set_text(&html("unsaved λ"), &[], &[])
        .unwrap();
    app.open_current_web_preview(false);
    assert_eq!(
        app.run_panel.sessions.len(),
        1,
        "actual configured profile must launch"
    );
    let address = app
        .web_preview
        .server
        .as_ref()
        .expect("production capability host")
        .address;
    let url = app.web_preview.server.as_ref().unwrap().url(&path).unwrap();
    let origin = format!("http://{address}/");
    let deadline = Instant::now() + LIMIT;
    let port = loop {
        app.run_panel.poll();
        if let Ok(text) = std::fs::read_to_string(profile.join("DevToolsActivePort")) {
            break text.lines().next().unwrap().parse::<u16>().unwrap();
        }
        assert!(
            app.run_panel.has_running() && Instant::now() < deadline,
            "real Chrome startup: {}",
            app.run_panel.sessions[0].text()
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let pid = app.run_panel.sessions[0].process_id().unwrap();
    assert_eq!(
        std::fs::canonicalize(format!("/proc/{pid}/exe")).unwrap(),
        chrome.canonicalize().unwrap()
    );
    eprintln!(
        "Actual configured browser launch: {}",
        app.run_panel.sessions[0].text()
    );
    let first = std::panic::catch_unwind(|| {
        rendered(&python, root.path(), port, &origin, "unsaved λ")
    });
    let first = match first {
        Ok(value) => value,
        Err(original_panic) => {
            // The App is not drawing frames while the real CDP driver waits.
            // Drain late browser output on failure before unwinding drops its
            // owned process tree; preserve the original assertion and panic.
            let deadline = Instant::now() + Duration::from_millis(250);
            while Instant::now() < deadline {
                app.run_panel.poll();
                std::thread::sleep(Duration::from_millis(10));
            }
            let browser = &app.run_panel.sessions[0];
            let text = browser.text();
            let start = text.len().saturating_sub(32 * 1024);
            let start = (start..=text.len())
                .find(|offset| text.is_char_boundary(*offset))
                .unwrap();
            eprintln!(
                "First actual browser render failed: status={:?}, owns_process={}, lifecycle={}\nBrowser output tail (at most 32 KiB):\n{}",
                browser.status,
                browser.owns_process(),
                browser.lifecycle_stamp(),
                &text[start..]
            );
            if let Some(server) = &app.web_preview.server {
                eprintln!(
                    "Actual preview host: {}, address={}, root={}, revision={}, running={}, cancelling={}",
                    server.stamp(),
                    server.address,
                    server.root.display(),
                    server.revision(),
                    server.running(),
                    server.cancelling()
                );
            }
            std::panic::resume_unwind(original_panic);
        }
    };
    assert_eq!(first["js"], 42);
    assert_eq!(first["color"], "rgb(12, 34, 56)");
    assert_eq!(first["url"], url);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), html("disk π"));
    cdp(
        &python,
        root.path(),
        port,
        &origin,
        "document.getElementById('next').click();true",
    );
    assert_eq!(
        rendered(&python, root.path(), port, &origin, "next π")["text"],
        "next π"
    );
    cdp(&python, root.path(), port, &origin, "history.back();true");
    rendered(&python, root.path(), port, &origin, "unsaved λ");
    app.tabs[index]
        .state
        .doc
        .set_text(&html("saved 🙂"), &[], &[])
        .unwrap();
    assert!(
        app.save_tab(index),
        "actual checked App save must publish reload"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), html("saved 🙂"));
    assert_eq!(
        rendered(&python, root.path(), port, &origin, "saved 🙂")["text"],
        "saved 🙂"
    );
    let owners = descendants(pid);
    assert!(
        owners.len() > 1,
        "genuine multiprocess browser tree required"
    );
    for child in owners.keys() {
        let status = std::fs::read_to_string(format!("/proc/{child}/status")).unwrap();
        assert_eq!(
            status
                .lines()
                .find(|line| line.starts_with("Cpus_allowed_list:"))
                .unwrap(),
            affinity
        );
        let stat = std::fs::read_to_string(format!("/proc/{child}/stat")).unwrap();
        assert!(
            stat.rsplit_once(") ")
                .unwrap()
                .1
                .split_whitespace()
                .nth(16)
                .unwrap()
                .parse::<i32>()
                .unwrap()
                >= 10,
            "browser descendants must retain reduced priority"
        );
    }
    let session = &mut app.run_panel.sessions[0];
    session.stop();
    finish(session);
    for (pid, start) in owners {
        assert!(
            !identity(pid).is_some_and(|(_, _, current)| current == start),
            "owned Chrome process physically survived Stop: {pid}"
        );
    }
    let captured = app.web_preview_stamps();
    let replacement = tempfile::tempdir().unwrap();
    app.preview_server(replacement.path()).unwrap();
    let current = app.web_preview_stamps();
    app.stop_web_preview(&captured);
    assert_eq!(
        app.web_preview_stamps(),
        current,
        "stale Stop cannot cancel replacement source host"
    );
    let server = app.web_preview.server.as_ref().unwrap();
    let revision = server.revision();
    app.web_preview_saved(&path);
    assert_eq!(
        app.web_preview.server.as_ref().unwrap().revision(),
        revision,
        "old source save cannot publish into replacement root"
    );
    app.stop_web_preview(&current);
    let ctx = egui::Context::default();
    let deadline = Instant::now() + LIMIT;
    while app.web_preview_pending() {
        app.web_preview_begin_frame(&ctx);
        assert!(
            Instant::now() < deadline,
            "preview host failed physical retirement"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(std::net::TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_err());
}
