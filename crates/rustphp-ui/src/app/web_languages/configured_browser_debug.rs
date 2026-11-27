//! Real browser JavaScript debugging of a Laravel + Vite page: the IDE's
//! JavaScript Debug (DAP) configuration starts Microsoft js-debug's standalone
//! TCP server, which launches a headless Chromium on the page `php -S` serves.
//! A breakpoint in the project's `resources/js` source is hit in the bundled,
//! minified Vite build and mapped back through its source map.
//!
//! ```text
//! RUSTPHP_REQUIRE_BROWSER_DAP=1 \
//! RUSTPHP_JS_DAP_NODE=/usr/local/bin/node \
//! RUSTPHP_JS_DAP_SERVER_ENTRY=<js-debug>/src/dapDebugServer.js \
//! RUSTPHP_BROWSER=<chromium>/chrome \
//! RUSTPHP_LARAVEL_VITE_PROJECT=<Laravel skeleton with vendor/ and node_modules/> \
//! cargo test -p rustphp-ui --lib configured_browser_debug -- --ignored --nocapture
//! ```
//! Needs `php` on `PATH`. The fixture is copied (its `node_modules` linked);
//! `RUSTPHP_BROWSER_DAP_KEEP=1` keeps the copy with its stored configuration
//! and breakpoint (the URL names this run's port).
use super::*;
use crate::plain_path::CanonicalizePlain as _;
use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
use std::time::{Duration, Instant};

const PROBE: &str = "export function probeTotal(items) {\n    let total = 0;\n    for (const item of items) {\n        total += item.price * item.quantity;\n    }\n    document.title = `probe total ${total}`;\n    return total;\n}\n";
const PROBE_LINE: usize = 4;

/// A child process killed on drop.
struct Owned(std::process::Child);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn file_env(name: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var_os(name).expect(name));
    assert!(path.is_absolute() && path.exists(), "{name}: {path:?}");
    path
}

/// Copies the fixture (without `node_modules`, which is linked) to `root`.
fn copy_project(fixture: &Path, root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    for entry in std::fs::read_dir(fixture).unwrap().flatten() {
        let name = entry.file_name();
        if name == "node_modules" {
            std::os::unix::fs::symlink(entry.path(), root.join(&name)).unwrap();
            continue;
        }
        if name == "public" {
            // Never reuse a stale build.
            std::fs::create_dir_all(root.join("public")).unwrap();
            for item in std::fs::read_dir(entry.path()).unwrap().flatten() {
                if item.file_name() != "build" && item.file_name() != "hot" {
                    let ok = std::process::Command::new("cp")
                        .arg("-a")
                        .arg(item.path())
                        .arg(root.join("public"))
                        .status()
                        .unwrap();
                    assert!(ok.success());
                }
            }
            continue;
        }
        let ok = std::process::Command::new("cp")
            .arg("-a")
            .arg(entry.path())
            .arg(root)
            .status()
            .unwrap();
        assert!(ok.success());
    }
}

fn tick(app: &mut IdeApp, context: &egui::Context) {
    app.poll_run_workflows(context);
    app.run_panel.poll();
    app.poll_debug(context);
}

fn describe(app: &IdeApp) -> String {
    format!(
        "status={:?}; debug={:?}; frame={:?}; sessions={:?}",
        app.status,
        app.debug.as_ref().map(|debug| &debug.state),
        app.debug
            .as_ref()
            .and_then(|debug| debug.current_frame())
            .map(|frame| (frame.path.clone(), frame.line, frame.name.clone())),
        app.run_panel
            .sessions
            .iter()
            .map(|session| (&session.status, &session.output))
            .collect::<Vec<_>>()
    )
}

#[test]
#[ignore = "requires RUSTPHP_REQUIRE_BROWSER_DAP=1, Node, js-debug's dapDebugServer.js, a Chromium and a Laravel + Vite fixture; run alone"]
fn javascript_debug_configuration_hits_a_vite_source_mapped_breakpoint_in_headless_chromium() {
    assert_eq!(
        std::env::var("RUSTPHP_REQUIRE_BROWSER_DAP").as_deref(),
        Ok("1")
    );
    let node = file_env("RUSTPHP_JS_DAP_NODE");
    let entry = file_env("RUSTPHP_JS_DAP_SERVER_ENTRY");
    assert_eq!(
        entry.file_name().and_then(|name| name.to_str()),
        Some("dapDebugServer.js")
    );
    let browser = file_env("RUSTPHP_BROWSER");
    let fixture = file_env("RUSTPHP_LARAVEL_VITE_PROJECT");
    assert!(fixture.join("artisan").is_file() && fixture.join("node_modules/vite").is_dir());
    let php = which::which("php").expect("php on PATH");

    let directory = tempfile::Builder::new()
        .prefix("browser-dap-")
        .tempdir()
        .unwrap();
    let root = directory.path().join("app");
    copy_project(&fixture, &root);
    let root = root.canonicalize_plain().unwrap();
    let probe = root.join("resources/js/debug-probe.js");
    std::fs::write(&probe, PROBE).unwrap();
    let app_js = root.join("resources/js/app.js");
    let mut text = std::fs::read_to_string(&app_js).unwrap();
    text.push_str(
        "\nimport { probeTotal } from './debug-probe';\n\nwindow.addEventListener('load', () => {\n    const total = probeTotal([{ price: 20, quantity: 2 }, { price: 1, quantity: 2 }]);\n    fetch(`/js-probe-done?total=${total}`);\n});\n",
    );
    std::fs::write(&app_js, text).unwrap();
    std::fs::write(
        root.join("resources/views/js-probe.blade.php"),
        "<!DOCTYPE html>\n<html>\n<head>\n    <title>probe</title>\n    @vite(['resources/js/app.js'])\n</head>\n<body>\n<p>JavaScript probe</p>\n</body>\n</html>\n",
    )
    .unwrap();
    let routes = root.join("routes/web.php");
    let mut web = std::fs::read_to_string(&routes).unwrap();
    web.push_str("\nRoute::get('/js-probe', fn () => view('js-probe'));\nRoute::get('/js-probe-done', function () { file_put_contents(storage_path('js-probe-done.txt'), request('total')); return 'ok'; });\n");
    std::fs::write(&routes, web).unwrap();

    // Production build: minified, hashed bundle with an external source map.
    let build = std::process::Command::new(&node)
        .args(["node_modules/vite/bin/vite.js", "build", "--sourcemap"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "vite build: {}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("public/build/manifest.json")).unwrap())
            .unwrap();
    let bundle = root
        .join("public/build")
        .join(manifest["resources/js/app.js"]["file"].as_str().unwrap());
    let bundled = std::fs::read_to_string(&bundle).unwrap();
    assert!(
        !bundled.contains(PROBE.lines().nth(PROBE_LINE - 1).unwrap().trim()),
        "the served bundle is transformed, so the stop needs the source map"
    );
    assert!(bundled.contains("sourceMappingURL="));

    let web_port = free_port();
    let log = directory.path().join("php-server.log");
    // `php artisan serve`'s router: static files (the Vite build) are served
    // as files, everything else goes to the front controller.
    let _server =
        Owned(
            std::process::Command::new(&php)
                .args(["-S", &format!("127.0.0.1:{web_port}")])
                .arg(root.join(
                    "vendor/laravel/framework/src/Illuminate/Foundation/resources/server.php",
                ))
                .current_dir(root.join("public"))
                .stdin(std::process::Stdio::null())
                .stdout(std::fs::File::create(&log).unwrap())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
    let deadline = Instant::now() + Duration::from_secs(30);
    while std::net::TcpStream::connect(("127.0.0.1", web_port)).is_err() {
        assert!(Instant::now() < deadline, "php -S did not listen");
        std::thread::sleep(Duration::from_millis(50));
    }
    let done = root.join("storage/js-probe-done.txt");
    let server_log = || std::fs::read_to_string(&log).unwrap_or_default();
    let mut app = IdeApp::new(Settings::default(), Some(root.clone()));
    app.settings.trust_project(&root);
    app.safe_mode = false;
    assert!(!app.project_safe_mode());
    app.open_file(&probe);
    assert!(app.breakpoints.toggle(&probe, PROBE_LINE));

    // PHP Web Page + JavaScript Debug compound: the IDE arms its PHP listener
    // and launches one browser session on the Xdebug-triggered page URL, with
    // js-debug's webRoot derived from the served directory (`public/`).
    let mut web = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
    web.php.server_url = format!("http://127.0.0.1:{web_port}");
    web.target = "/js-probe".into();
    let mut spec = ConfigurationSpec::new(ConfigurationType::JavaScriptDebug);
    spec.executable = node.clone();
    spec.adapter_arguments = vec![
        entry.to_string_lossy().into_owned(),
        "$Port$".into(),
        "127.0.0.1".into(),
    ];
    spec.debug_request = "launch".into();
    spec.debug_options = serde_json::json!({
        "type": "pwa-chrome",
        "runtimeExecutable": browser,
        "runtimeArgs": ["--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run"],
        "userDataDir": directory.path().join("browser-profile"),
        "sourceMaps": true,
    });
    let mut compound = ConfigurationSpec::new(ConfigurationType::Compound);
    compound.configurations = vec!["Vite page".into(), "Laravel page".into()];
    let configs = [
        RunConfig {
            name: "Vite page".into(),
            type_options: Some(spec),
            ..Default::default()
        },
        RunConfig {
            name: "Laravel page".into(),
            type_options: Some(web),
            ..Default::default()
        },
        RunConfig {
            name: "Laravel + Vite debug".into(),
            type_options: Some(compound),
            ..Default::default()
        },
    ];
    // Stored like the Run/Debug Configurations dialog does (the compound
    // selected), with the breakpoint in the workspace, so a kept project
    // reopens ready to debug.
    {
        let project = app.project.as_mut().unwrap();
        for cfg in &configs {
            project.run_configs.upsert(cfg.clone());
        }
        project.run_configs.save(&root).unwrap();
    }
    app.save_workspace();
    app.settings_ui.php.ensure_loaded(Some(&root));
    app.settings_ui.php.project.debug.xdebug_ports = vec![0];
    assert!(app.launch_configuration_type(&configs[2], crate::run_context::RunMode::Debug));
    assert!(app.php_debug.is_listening(), "{:?}", app.status);
    let context = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        tick(&mut app, &context);
        if app.debug.as_ref().is_some_and(|debug| {
            debug.is_stopped()
                && debug
                    .current_frame()
                    .is_some_and(|frame| frame.path.as_ref() == Some(&probe))
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no stop in {}: {}; server: {}",
            probe.display(),
            describe(&app),
            server_log()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let debug = app.debug.as_ref().unwrap();
    let frame = debug.current_frame().unwrap();
    assert_eq!(frame.line, PROBE_LINE, "{}", describe(&app));
    // The function name is the minified one (the map carries no names).
    eprintln!(
        "stopped in {} ({}:{})",
        frame.name,
        probe.display(),
        frame.line
    );
    assert_eq!(debug.is_verified(&probe, PROBE_LINE), Some(true));
    let launched = debug.config.type_options.as_ref().unwrap();
    assert_eq!(launched.kind, ConfigurationType::JavaScriptDebug);
    assert_eq!(
        launched.debug_options["webRoot"],
        serde_json::json!(root.join("public"))
    );
    assert!(launched.debug_options["url"]
        .as_str()
        .unwrap()
        .contains("/js-probe?XDEBUG_SESSION_START="));

    // Locals at the source-mapped stop (first iteration).
    let mut requested = std::collections::HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        tick(&mut app, &context);
        let debug = app.debug.as_mut().unwrap();
        let references: Vec<_> = debug
            .scopes
            .iter()
            .filter(|scope| !scope.expensive && !scope.name.to_ascii_lowercase().contains("global"))
            .take(4)
            .map(|scope| scope.variables_reference)
            .collect();
        for reference in references {
            if reference > 0 && requested.insert(reference) {
                debug.request_variables(reference);
            }
        }
        // Source names through the map: `total` is 0, `item` the first item.
        let locals: Vec<_> = debug.variables.values().flatten().collect();
        if locals.iter().any(|v| v.name == "total" && v.value == "0")
            && locals
                .iter()
                .any(|v| v.name == "item" && v.value == "{price: 20, quantity: 2}")
        {
            eprintln!(
                "locals: {:?}",
                locals
                    .iter()
                    .map(|v| (v.name.clone(), v.value.clone()))
                    .collect::<Vec<_>>()
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "source-mapped locals missing: {:?}",
            debug.variables
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // Resume (the loop stops once per item) until the page reports its result.
    let mut stops = 1;
    app.debug.as_mut().unwrap().continue_();
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::fs::read_to_string(&done).ok().as_deref() != Some("42") {
        tick(&mut app, &context);
        if let Some(debug) = app.debug.as_mut() {
            if debug.is_stopped() {
                stops += 1;
                assert!(stops <= 2, "unexpected extra stop: {}", describe(&app));
                debug.continue_();
            }
        }
        assert!(
            Instant::now() < deadline,
            "the page did not finish after Resume: {}; server: {}",
            describe(&app),
            server_log()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(stops, 2, "one stop per loop iteration");

    if app.php_debug.is_listening() {
        app.toggle_php_listening();
    }
    app.cancel_run_workflows();
    if let Some(debug) = &mut app.debug {
        debug.stop();
    }
    for session in &mut app.run_panel.sessions {
        session.stop();
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.run_workflows_pending()
        || app
            .run_panel
            .sessions
            .iter()
            .any(|session| session.owns_process())
    {
        tick(&mut app, &context);
        assert!(
            Instant::now() < deadline,
            "adapter not retired: {}",
            describe(&app)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    if std::env::var_os("RUSTPHP_BROWSER_DAP_KEEP").is_some() {
        // For an Xvfb screenshot: serve the kept `app` on the stored port and
        // start the selected compound with `--action Debug`.
        eprintln!("kept project: {}", directory.keep().display());
    }
}
