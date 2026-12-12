//! Real remote and template debugging acceptance (roadmap: PHP Web Page /
//! PHP HTTP Request remote reachability, PHP Remote Debug + DBGp proxy, CLI &
//! test debugging over SSH and Docker Compose, live Blade/Twig breakpoints).
//! Every test is gated and returns early without its environment:
//!
//! * `RUSTPHP_DOCKER_TESTS=1` and the `rustphp-xdebug:8.3` image
//!   (`RUSTPHP_XDEBUG_IMAGE`; `FROM php:8.3-cli` + `pecl install xdebug &&
//!   docker-php-ext-enable xdebug`): Docker `php -S` web debugging and the
//!   Compose interpreter. Projects are created under `RUSTPHP_DOCKER_SCRATCH`
//!   (default `~/.local/share/rustphp-tools/docker-scratch`) because a snap
//!   Docker cannot bind-mount `/tmp`.
//! * `RUSTPHP_DBGP_PROXY=/path/to/dbgpProxy` (xdebug.org/download#dbgpProxy)
//!   and a PHP CLI with Xdebug installed: two IDEs registered with the real
//!   proxy under different IDE keys.
//! * `RUSTPHP_SSH_ACCEPTANCE=1` (see `rustphp_project::php::ssh_acceptance`)
//!   with `RUSTPHP_SSH_ACCEPTANCE_KEY` and
//!   `RUSTPHP_SSH_ACCEPTANCE_SHARED=<local dir>=<remote dir>`, a directory the
//!   sshd host (PHP + Xdebug, `AllowTcpForwarding yes`) sees at `<remote dir>`.
//! * `RUSTPHP_VAGRANT_ACCEPTANCE=1` (see
//!   `rustphp_project::php::vagrant_acceptance`): `vagrant` with the docker
//!   provider and the `rustphp-vagrant-php:8.3` box image (built on demand);
//!   the project is created under `RUSTPHP_DOCKER_SCRATCH`. Under WSL run the
//!   test in a mount namespace that hides the WSL marker of `/proc/version`.
//! * `RUSTPHP_PHPUNIT_FIXTURE`: a directory with `vendor/bin/phpunit`
//!   (PHPUnit 11; default `~/.local/share/rustphp-tools/p3-debug-fixtures/phpunit`).
//! * `RUSTPHP_WSL_ACCEPTANCE=1` on Windows (see
//!   `rustphp_project::php::wsl_acceptance`) with `RUSTPHP_WSL_PHPUNIT_PHAR`
//!   (a `phpunit.phar` on the Windows side): the distribution needs PHP with
//!   Xdebug installed, and Windows must admit the distribution's connection to
//!   the IDE's listener (an inbound firewall rule under NAT networking).
//! * `RUSTPHP_LIVE_TEMPLATE_DEBUG=1` with the Laravel / Symfony skeletons
//!   (`RUSTPHP_LARAVEL_PROJECT`, `RUSTPHP_SYMFONY_PROJECT`, defaults under
//!   `~/.local/share/rustphp-tools`) and a PHP CLI with Xdebug installed.
use super::*;
use rustphp_project::php::{project_store_path, PhpInterpreter, PhpInterpreterList, PhpTarget};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

fn tools_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root"))
        .join(".local/share/rustphp-tools")
}

/// A project directory Docker can bind-mount; removed on drop.
pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    pub(super) fn new(tag: &str) -> Self {
        let base = std::env::var_os("RUSTPHP_DOCKER_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(|| tools_dir().join("docker-scratch"));
        Self::under(&base, tag)
    }
    fn under(base: &Path, tag: &str) -> Self {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = base.join(format!("{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // World-readable for container users other than root.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777));
        }
        Scratch(dir.canonicalize_plain().unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A detached container removed on drop.
struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", &self.0])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// A child process killed on drop.
struct Owned(std::process::Child);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn xdebug_image() -> Option<String> {
    std::env::var_os("RUSTPHP_DOCKER_TESTS")?;
    let image =
        std::env::var("RUSTPHP_XDEBUG_IMAGE").unwrap_or_else(|_| "rustphp-xdebug:8.3".to_string());
    let present = std::process::Command::new("docker")
        .args(["image", "inspect", &image])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !present {
        eprintln!("SKIP: Docker image {image} is not available");
        return None;
    }
    Some(image)
}

fn local_xdebug_php() -> Option<(PathBuf, Option<String>)> {
    let php = which::which("php").ok()?;
    if !rustphp_debug::php::launch::xdebug_available(&php) {
        eprintln!("SKIP: Xdebug is not installed for {}", php.display());
        return None;
    }
    let extension = xdebug_extension_to_load(&php);
    Some((php, extension))
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn wait_for_port(port: u16, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "{what} did not listen on {port}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `GET url` (plain HTTP) aside: the request blocks while a session is paused.
fn get_aside(url: &str) -> std::thread::JoinHandle<String> {
    let rest = url.strip_prefix("http://").expect("an http URL");
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let path = if path.is_empty() { "/" } else { path };
    let path = path.split('#').next().unwrap().to_string();
    let authority = authority.to_string();
    std::thread::spawn(move || {
        let mut stream = TcpStream::connect(authority.as_str()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(180)))
            .unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.0\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut body = String::new();
        let _ = stream.read_to_string(&mut body);
        body
    })
}

fn docker(args: &[&str]) -> std::process::Output {
    std::process::Command::new("docker")
        .args(args)
        .output()
        .expect("docker")
}

fn status_text(app: &IdeApp) -> String {
    app.status
        .as_ref()
        .map(|(text, _)| text.clone())
        .unwrap_or_default()
}

/// Polls everything a debug launch needs until the IDE's debug session is
/// stopped with frames; panics with the state after `secs`.
fn wait_for_stop(app: &mut IdeApp, secs: u64, what: &str) {
    let ctx = egui::Context::default();
    let start = Instant::now();
    loop {
        assert!(
            start.elapsed().as_secs() < secs,
            "{what}: no stop; status {:?}, debug {:?}, incoming {}, run output {:?}, tests {:?}",
            app.status,
            app.debug
                .as_ref()
                .map(|d| (d.name.clone(), d.state.clone())),
            app.php_debug.incoming.len(),
            app.run_panel
                .sessions
                .iter()
                .map(|s| (s.command_line.clone(), s.console.text()))
                .collect::<Vec<_>>(),
            app.test_panel.is_running()
        );
        app.poll_php_debug(&ctx);
        app.poll_http_workspace(&ctx);
        app.test_panel.poll();
        for session in &mut app.run_panel.sessions {
            session.poll();
        }
        if let Some(session) = app.debug.as_mut() {
            session.poll();
            if session.is_stopped() && !session.frames.is_empty() {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The value of `name` in the stopped frame's first scope.
fn variable(app: &mut IdeApp, name: &str) -> String {
    let start = Instant::now();
    let mut requested = None;
    loop {
        assert!(start.elapsed().as_secs() < 30, "no variables for {name}");
        let session = app.debug.as_mut().unwrap();
        session.poll();
        if let Some(scope) = session.scopes.first() {
            let reference = scope.variables_reference;
            if requested != Some(reference) {
                session.request_variables(reference);
                requested = Some(reference);
            }
            if let Some(vars) = session.variables.get(&reference) {
                return vars
                    .iter()
                    .find(|v| v.name == name)
                    .map(|v| v.value.clone())
                    .unwrap_or_else(|| panic!("{name} not in {vars:?}"));
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Resumes the stopped session and keeps polling (resuming any later stop)
/// until the aside request returns its response.
fn resume_until_response(app: &mut IdeApp, response: std::thread::JoinHandle<String>) -> String {
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(120);
    if let Some(session) = app.debug.as_mut() {
        session.continue_();
    }
    while !response.is_finished() {
        assert!(Instant::now() < deadline, "no response after Resume");
        app.poll_php_debug(&ctx);
        if let Some(session) = app.debug.as_mut() {
            session.poll();
            if session.is_stopped() {
                session.continue_();
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    response.join().unwrap()
}

fn debug_app(root: &Path) -> IdeApp {
    let mut app = super::super::php_run_ui::tests::app_with_project(root);
    app.settings_ui.php.ensure_loaded(Some(root));
    app.settings_ui.php.project.debug.xdebug_ports = vec![0];
    app.settings_ui.php.project.debug.zend_port = 0;
    app.settings_ui.php.project.debug.break_at_first_line = false;
    app
}

const WEB_INDEX: &str =
    "<?php\n$greeting = 'docker';\n$answer = strlen($greeting) + 36;\necho \"answer=$answer\\n\";\n";

/// `php -S` with Xdebug (`start_with_request=trigger`) in a container that
/// reaches the IDE's listener through `host.docker.internal`, serving the
/// project mounted at `/var/www/app` on `127.0.0.1:web_port`.
fn docker_web_server(image: &str, root: &Path, web_port: u16, ide_port: u16) -> Container {
    let name = format!("rustphp-p3-web-{}-{web_port}", std::process::id());
    let out = docker(&[
        "run",
        "-d",
        "--rm",
        "--name",
        &name,
        "--add-host=host.docker.internal:host-gateway",
        "-p",
        &format!("127.0.0.1:{web_port}:8080"),
        "-v",
        &format!("{}:/var/www/app", root.display()),
        "-e",
        "XDEBUG_MODE=debug",
        "-e",
        &format!("XDEBUG_CONFIG=client_host=host.docker.internal client_port={ide_port}"),
        image,
        "php",
        "-dxdebug.start_with_request=trigger",
        "-S",
        "0.0.0.0:8080",
        "-t",
        "/var/www/app",
    ]);
    assert!(
        out.status.success(),
        "docker run: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let container = Container(name);
    wait_for_port(web_port, "dockerized php -S");
    // The published port accepts before PHP serves: wait for a real answer.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let body = get_aside(&format!("http://127.0.0.1:{web_port}/index.php"))
            .join()
            .unwrap_or_default();
        if body.contains("answer=42") {
            break;
        }
        assert!(Instant::now() < deadline, "php -S in Docker: {body:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
    container
}

fn docker_web_settings(app: &mut IdeApp, web_port: u16) {
    app.settings_ui.php.project.debug.accept_external = true;
    app.settings_ui.php.project.servers.push(PhpServer {
        name: "docker-web".into(),
        host: "127.0.0.1".into(),
        port: web_port,
        use_path_mappings: true,
        mappings: vec![(
            rustphp_project::php::project_settings::PROJECT_DIR_MACRO.into(),
            "/var/www/app".into(),
        )],
        ..Default::default()
    });
}

/// PHP Web Page › Debug against a dockerized `php -S`: the IDE listens, the
/// browser URL carries `XDEBUG_SESSION_START`, Xdebug in the container
/// reaches the listener through `host.docker.internal`, the request matches
/// the configured server and its mapping turns `/var/www/app` into the
/// project, so the breakpoint stops the request with the local file shown.
#[test]
fn docker_web_page_debug_reaches_the_ide_from_the_container() {
    let Some(image) = xdebug_image() else { return };
    let dir = Scratch::new("p3-web-page");
    let index = dir.0.join("index.php");
    std::fs::write(&index, WEB_INDEX).unwrap();
    let mut app = debug_app(&dir.0);
    let web_port = free_port();
    docker_web_settings(&mut app, web_port);
    app.breakpoints.toggle(&index, 3);
    let mut spec =
        rustphp_project::configuration_types::ConfigurationSpec::new(ConfigurationType::PhpWebPage);
    spec.php.server_name = "docker-web".into();
    spec.target = "index.php".into();
    let cfg = RunConfig {
        name: "Docker page".into(),
        type_options: Some(spec),
        ..Default::default()
    };
    assert!(app.launch_php_configuration(&cfg, crate::run_context::RunMode::Debug));
    let ide_port = app.php_debug_listening.expect("listening");
    let url = app
        .web_preview
        .system_urls
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("no browser URL: {}", status_text(&app)));
    assert!(
        url.starts_with(&format!(
            "http://127.0.0.1:{web_port}/index.php?XDEBUG_SESSION_START="
        )),
        "{url}"
    );
    let _server = docker_web_server(&image, &dir.0, web_port, ide_port);
    let response = get_aside(&url);
    wait_for_stop(&mut app, 120, "web page");
    assert!(variable(&mut app, "$greeting").contains("docker"));
    let session = app.debug.as_mut().unwrap();
    assert_eq!(session.frames[0].path.as_deref(), Some(index.as_path()));
    assert_eq!(session.frames[0].line, 3);
    assert!(session.name.contains("docker-web"), "{}", session.name);
    assert!(
        app.php_debug.incoming.is_empty(),
        "no unknown-server dialog"
    );
    let body = resume_until_response(&mut app, response);
    assert!(body.contains("answer=42"), "{body}");
    app.toggle_php_listening();
}

/// PHP HTTP Request › Debug against the same dockerized server: the request
/// runs through the HTTP Client with the Xdebug session cookie, the engine
/// in the container reaches the IDE and stops at the mapped breakpoint; the
/// response arrives after Resume.
#[test]
fn docker_http_request_debug_reaches_the_ide_from_the_container() {
    let Some(image) = xdebug_image() else { return };
    let dir = Scratch::new("p3-http-request");
    let index = dir.0.join("index.php");
    std::fs::write(&index, WEB_INDEX).unwrap();
    let mut app = debug_app(&dir.0);
    let web_port = free_port();
    docker_web_settings(&mut app, web_port);
    app.breakpoints.toggle(&index, 3);
    let ide_port = app.ensure_php_listening().expect("listening");
    let _server = docker_web_server(&image, &dir.0, web_port, ide_port);
    let mut spec = rustphp_project::configuration_types::ConfigurationSpec::new(
        ConfigurationType::PhpHttpRequest,
    );
    spec.php.server_url = format!("http://127.0.0.1:{web_port}");
    spec.php.method = "GET".into();
    spec.target = "index.php".into();
    spec.php.query = "?from=ide".into();
    let cfg = RunConfig {
        name: "Docker request".into(),
        working_dir: Some(dir.0.clone()),
        type_options: Some(spec),
        ..Default::default()
    };
    assert!(app.launch_php_configuration(&cfg, crate::run_context::RunMode::Debug));
    assert_eq!(app.php_debug_listening, Some(ide_port));
    wait_for_stop(&mut app, 120, "HTTP request");
    let session = app.debug.as_ref().unwrap();
    assert_eq!(session.frames[0].path.as_deref(), Some(index.as_path()));
    assert_eq!(session.frames[0].line, 3);
    assert!(session.name.contains("docker-web"), "{}", session.name);
    assert!(
        app.http_panel.is_running(),
        "the response waits while paused"
    );
    app.debug.as_mut().unwrap().continue_();
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(60);
    while app.http_panel.is_running() {
        assert!(Instant::now() < deadline, "no response after Resume");
        app.poll_php_debug(&ctx);
        app.poll_http_workspace(&ctx);
        if let Some(session) = app.debug.as_mut() {
            session.poll();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    app.toggle_php_listening();
}

fn remote_debug_config(name: &str, key: &str, proxy_port: u16, server: &str) -> RunConfig {
    let mut spec = rustphp_project::configuration_types::ConfigurationSpec::new(
        ConfigurationType::PhpRemoteDebug,
    );
    spec.php.ide_key = key.into();
    spec.php.filter_by_ide_key = true;
    spec.php.server_name = server.into();
    spec.php.proxy_host = "127.0.0.1".into();
    spec.php.proxy_port = proxy_port;
    spec.php.proxy_ide_key = key.into();
    RunConfig {
        name: name.into(),
        type_options: Some(spec),
        ..Default::default()
    }
}

const PROXY_SCRIPT: &str =
    "<?php\n$who = basename(__DIR__);\n$n = strlen($who);\necho \"$who:$n\\n\";\n";

/// PHP Remote Debug through the real DBGp proxy: two IDEs register
/// different IDE keys; an engine with key `team-bob` (local Xdebug) and one
/// with key `team-ada` (Xdebug on a remote host — a container reaching the
/// proxy through `host.docker.internal` — when Docker tests are enabled)
/// each reach the IDE that registered their key, which stops at its own
/// breakpoint with the remote path mapped back through its server.
#[test]
fn remote_debug_through_a_real_dbgp_proxy_routes_each_ide_key_to_its_listener() {
    let Some(proxy_bin) = std::env::var_os("RUSTPHP_DBGP_PROXY").map(PathBuf::from) else {
        return;
    };
    let Some((php, extension)) = local_xdebug_php() else {
        return;
    };
    let image = xdebug_image();
    let base = Scratch::new("p3-dbgp-proxy");
    let (ide_side, engine_side) = (free_port(), free_port());
    let proxy = Owned(
        std::process::Command::new(&proxy_bin)
            .args([
                "-i",
                &format!("127.0.0.1:{ide_side}"),
                "-s",
                &format!("0.0.0.0:{engine_side}"),
            ])
            .current_dir(&base.0)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start dbgpProxy"),
    );
    wait_for_port(ide_side, "dbgpProxy IDE side");
    wait_for_port(engine_side, "dbgpProxy engine side");
    let make = |name: &str| {
        let root = base.0.join(name);
        std::fs::create_dir_all(&root).unwrap();
        let script = root.join("who.php");
        std::fs::write(&script, PROXY_SCRIPT).unwrap();
        (root, script)
    };
    let (ada_root, ada_script) = make("ada");
    let (bob_root, bob_script) = make("bob");
    let mut ada = debug_app(&ada_root);
    ada.settings_ui.php.project.servers.push(PhpServer {
        name: "remote-ada".into(),
        host: "ada.remote.test".into(),
        port: 80,
        use_path_mappings: true,
        mappings: vec![(
            rustphp_project::php::project_settings::PROJECT_DIR_MACRO.into(),
            "/srv/ada".into(),
        )],
        ..Default::default()
    });
    let mut bob = debug_app(&bob_root);
    ada.breakpoints.toggle(&ada_script, 3);
    bob.breakpoints.toggle(&bob_script, 3);
    // Without Docker, Ada's engine runs locally and needs no server mapping.
    let ada_server = if image.is_some() { "remote-ada" } else { "" };
    assert!(ada.launch_php_configuration(
        &remote_debug_config("Ada remote", "team-ada", ide_side, ada_server),
        crate::run_context::RunMode::Debug
    ));
    assert!(bob.launch_php_configuration(
        &remote_debug_config("Bob remote", "team-bob", ide_side, ""),
        crate::run_context::RunMode::Debug
    ));
    for (app, key) in [(&ada, "team-ada"), (&bob, "team-bob")] {
        let status = status_text(app);
        assert!(
            status.contains(&format!("registered IDE key '{key}' with the DBGp proxy")),
            "{status}"
        );
    }
    // A second IDE cannot take a key that is already registered.
    let taken = rustphp_debug::php::proxy::register(
        &format!("127.0.0.1:{ide_side}"),
        free_port(),
        "team-ada",
    )
    .unwrap_err()
    .to_string();
    assert!(taken.contains("already connected"), "{taken}");

    // Bob's engine: the local CLI with Xdebug, connecting to the proxy.
    let mut command = std::process::Command::new(&php);
    if let Some(extension) = &extension {
        command.arg(format!("-dzend_extension={extension}"));
    }
    let bob_engine = Owned(
        command
            .args([
                "-dxdebug.mode=debug",
                "-dxdebug.start_with_request=yes",
                "-dxdebug.client_host=127.0.0.1",
                &format!("-dxdebug.client_port={engine_side}"),
                "-dxdebug.idekey=team-bob",
            ])
            .arg(&bob_script)
            .env_remove("XDEBUG_CONFIG")
            .env_remove("XDEBUG_SESSION")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for_stop(&mut bob, 60, "team-bob through the proxy");
    {
        let ctx = egui::Context::default();
        ada.poll_php_debug(&ctx);
    }
    assert!(ada.debug.is_none(), "team-bob reached only Bob's IDE");
    let session = bob.debug.as_ref().unwrap();
    assert_eq!(
        session.frames[0].path.as_deref(),
        Some(bob_script.as_path())
    );
    assert_eq!(session.frames[0].line, 3);
    assert_eq!(session.name, "Bob remote");
    bob.debug.as_mut().unwrap().continue_();
    let mut bob_engine = bob_engine;
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(60);
    while bob_engine.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "Bob's engine did not finish");
        bob.poll_php_debug(&ctx);
        if let Some(session) = bob.debug.as_mut() {
            session.poll();
            if session.is_stopped() {
                session.continue_();
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut out = String::new();
    bob_engine
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert_eq!(out.trim(), "bob:3");

    // Ada's engine: on a remote host when Docker is available.
    let _ada_engine: Box<dyn std::any::Any> = if let Some(image) = &image {
        let out = docker(&[
            "run",
            "-d",
            "--rm",
            "--name",
            &format!("rustphp-p3-proxy-{}", std::process::id()),
            "--add-host=host.docker.internal:host-gateway",
            "-v",
            &format!("{}:/srv/ada", ada_root.display()),
            image,
            "php",
            "-dxdebug.mode=debug",
            "-dxdebug.start_with_request=yes",
            "-dxdebug.client_host=host.docker.internal",
            &format!("-dxdebug.client_port={engine_side}"),
            "-dxdebug.idekey=team-ada",
            "/srv/ada/who.php",
        ]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Box::new(Container(format!(
            "rustphp-p3-proxy-{}",
            std::process::id()
        )))
    } else {
        eprintln!("Docker tests disabled: team-ada runs locally");
        let mut command = std::process::Command::new(&php);
        if let Some(extension) = &extension {
            command.arg(format!("-dzend_extension={extension}"));
        }
        Box::new(Owned(
            command
                .args([
                    "-dxdebug.mode=debug",
                    "-dxdebug.start_with_request=yes",
                    "-dxdebug.client_host=127.0.0.1",
                    &format!("-dxdebug.client_port={engine_side}"),
                    "-dxdebug.idekey=team-ada",
                ])
                .arg(&ada_script)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        ))
    };
    wait_for_stop(&mut ada, 120, "team-ada through the proxy");
    let session = ada.debug.as_ref().unwrap();
    assert_eq!(
        session.frames[0].path.as_deref(),
        Some(ada_script.as_path())
    );
    assert_eq!(session.frames[0].line, 3);
    assert_eq!(session.name, "Ada remote");
    assert!(variable(&mut ada, "$who").contains("ada"));
    ada.debug.as_mut().unwrap().continue_();
    for key in ["team-ada", "team-bob"] {
        rustphp_debug::php::proxy::unregister(&format!("127.0.0.1:{ide_side}"), key)
            .unwrap_or_else(|error| panic!("proxystop {key}: {error}"));
    }
    ada.toggle_php_listening();
    bob.toggle_php_listening();
    drop(proxy);
}

const CALC: &str = "<?php\nnamespace App;\n\nfinal class Calc\n{\n    public function add(int $a, int $b): int\n    {\n        $sum = $a + $b;\n        return $sum;\n    }\n}\n";
const CALC_TEST: &str = "<?php\nnamespace Tests;\n\nuse App\\Calc;\nuse PHPUnit\\Framework\\TestCase;\n\nrequire_once __DIR__ . '/../src/Calc.php';\n\nfinal class CalcTest extends TestCase\n{\n    public function testAdd(): void\n    {\n        $this->assertSame(5, (new Calc())->add(2, 3));\n    }\n}\n";
const SCRIPT: &str = "<?php\nfunction add($a, $b) {\n    $sum = $a + $b;\n    return $sum;\n}\necho add(2, 3), \"\\n\";\n";

/// A PHPUnit 11 project with a script, a class and its test; `None` (and a
/// skip message) without the PHPUnit fixture.
fn phpunit_project(root: &Path) -> Option<()> {
    let fixture = std::env::var_os("RUSTPHP_PHPUNIT_FIXTURE")
        .map(PathBuf::from)
        .unwrap_or_else(|| tools_dir().join("p3-debug-fixtures/phpunit"));
    if !fixture.join("vendor/bin/phpunit").is_file() {
        eprintln!("SKIP: no PHPUnit fixture at {}", fixture.display());
        return None;
    }
    let copied = std::process::Command::new("cp")
        .arg("-a")
        .arg(fixture.join("vendor"))
        .arg(root.join("vendor"))
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    std::fs::write(root.join("src/Calc.php"), CALC).unwrap();
    std::fs::write(root.join("tests/CalcTest.php"), CALC_TEST).unwrap();
    std::fs::write(root.join("calc.php"), SCRIPT).unwrap();
    std::fs::write(
        root.join("phpunit.xml"),
        "<?xml version=\"1.0\"?>\n<phpunit bootstrap=\"vendor/autoload.php\" cacheResult=\"false\" colors=\"false\">\n  <testsuites><testsuite name=\"unit\"><directory>tests</directory></testsuite></testsuites>\n</phpunit>\n",
    )
    .unwrap();
    Some(())
}

fn save_interpreter(root: &Path, interpreter: PhpInterpreter) -> String {
    let name = interpreter.name.clone();
    PhpInterpreterList {
        interpreters: vec![interpreter],
    }
    .save(&project_store_path(root))
    .unwrap();
    name
}

/// Debug of `calc.php` through the named interpreter stops at `return $sum`
/// with the target path mapped back to the project file and `$sum` = 5.
fn debug_script_through(app: &mut IdeApp, root: &Path, interpreter: &str) {
    let script = root.join("calc.php");
    app.breakpoints.toggle(&script, 4);
    let mut cfg = rustphp_run::php::script_config(&script);
    cfg.type_options.as_mut().unwrap().php.interpreter_id = interpreter.into();
    assert!(app.launch_php_debug(&cfg));
    assert!(app.php_debug.is_listening(), "{:?}", app.status);
    wait_for_stop(app, 180, interpreter);
    assert_eq!(variable(app, "$sum"), "5");
    let session = app.debug.as_mut().unwrap();
    assert_eq!(session.frames[0].name, "add");
    assert_eq!(session.frames[0].line, 4);
    assert_eq!(
        session.frames[0].path.as_deref(),
        Some(script.as_path()),
        "target path mapped back to the project"
    );
    session.continue_();
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        app.poll_php_debug(&ctx);
        for session in &mut app.run_panel.sessions {
            session.poll();
        }
        if let Some(session) = app.debug.as_mut() {
            session.poll();
        }
        if app
            .run_panel
            .sessions
            .iter()
            .any(|s| !s.is_running() && s.console.text().contains('5'))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "script did not finish: {:?}",
            app.run_panel
                .sessions
                .iter()
                .map(|s| s.console.text())
                .collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    app.breakpoints.toggle(&script, 4);
    app.debug = None;
}

/// Debug of the PHPUnit test through the named interpreter stops in the code
/// under test, mapped back to the project; the run then passes.
fn debug_phpunit_through(app: &mut IdeApp, root: &Path, interpreter: &str) {
    let calc = root.join("src/Calc.php");
    app.breakpoints.toggle(&calc, 9);
    let mut cfg = rustphp_project::configuration_types::php_test_config(
        ConfigurationType::PhpUnit,
        root,
        "tests/CalcTest.php",
    );
    cfg.type_options.as_mut().unwrap().php.interpreter_id = interpreter.into();
    assert!(app.launch_php_configuration(&cfg, crate::run_context::RunMode::Debug));
    wait_for_stop(app, 240, "PHPUnit");
    assert_eq!(variable(app, "$sum"), "5");
    let session = app.debug.as_mut().unwrap();
    assert_eq!(session.frames[0].name, "App\\Calc->add");
    assert_eq!(session.frames[0].line, 9);
    assert_eq!(session.frames[0].path.as_deref(), Some(calc.as_path()));
    session.continue_();
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(120);
    while app.test_panel.is_running() {
        assert!(
            Instant::now() < deadline,
            "PHPUnit did not finish: running {:?}",
            app.test_panel.is_running()
        );
        app.poll_php_debug(&ctx);
        app.test_panel.poll();
        if let Some(session) = app.debug.as_mut() {
            session.poll();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    app.test_panel.poll();
    assert_eq!(
        app.test_panel.commit_check_result(),
        Some(Ok(())),
        "{:?}",
        app.test_panel.is_running()
    );
    app.breakpoints.toggle(&calc, 9);
}

/// A PHP script and a PHPUnit test debugged through an SSH interpreter: the
/// SSH process owns a `-R` reverse forward of the IDE's loopback listener,
/// Xdebug on the host connects to its own loopback, and remote paths in the
/// shared directory map back to the project.
#[test]
fn ssh_interpreter_debugs_a_script_and_a_phpunit_test_through_a_reverse_forward() {
    use rustphp_project::php::ssh_acceptance::SshAcceptance;
    let keys = tempfile::tempdir().unwrap();
    let Some(ssh) = SshAcceptance::from_env(&keys.path().join("ssh")) else {
        return;
    };
    let shared = std::env::var("RUSTPHP_SSH_ACCEPTANCE_SHARED")
        .expect("RUSTPHP_SSH_ACCEPTANCE_SHARED=<local dir>=<remote dir>");
    let (local, remote) = shared
        .split_once('=')
        .expect("RUSTPHP_SSH_ACCEPTANCE_SHARED=<local dir>=<remote dir>");
    let dir = Scratch::under(Path::new(local), "p3-ssh-debug");
    if phpunit_project(&dir.0).is_none() {
        return;
    }
    let remote_root = format!(
        "{}/{}",
        remote.trim_end_matches('/'),
        dir.0.file_name().unwrap().to_string_lossy()
    );
    let mut interpreter = ssh.key_interpreter("SSH Xdebug");
    SshAcceptance::map(&mut interpreter, &dir.0, &remote_root);
    let name = save_interpreter(&dir.0, interpreter);
    let mut app = debug_app(&dir.0);
    app.settings_ui.php.project.debug.accept_external = false;
    debug_script_through(&mut app, &dir.0, &name);
    assert!(
        app.run_panel
            .sessions
            .iter()
            .any(|s| s.command_line.contains("-R")
                && s.command_line.contains("ExitOnForwardFailure")),
        "the SSH process owns the reverse forward: {:?}",
        app.run_panel
            .sessions
            .iter()
            .map(|s| s.command_line.clone())
            .collect::<Vec<_>>()
    );
    debug_phpunit_through(&mut app, &dir.0, &name);
    app.toggle_php_listening();
}

/// A PHP script and a PHPUnit test debugged through a Vagrant interpreter (a
/// real `vagrant up --provider=docker` machine whose Vagrantfile directory is
/// the project, synced to `/vagrant`): `vagrant ssh` owns the `-R` reverse
/// forward of the IDE's loopback listener, Xdebug in the guest connects to its
/// own loopback and `/vagrant` paths map back to the project.
#[test]
fn vagrant_interpreter_debugs_a_script_and_a_phpunit_test_through_a_reverse_forward() {
    use rustphp_project::php::vagrant_acceptance::VagrantAcceptance;
    if !VagrantAcceptance::enabled() {
        return;
    }
    let dir = Scratch::new("p3-vagrant-debug");
    if phpunit_project(&dir.0).is_none() {
        return;
    }
    let machine = VagrantAcceptance::up(&dir.0).unwrap();
    let name = save_interpreter(&dir.0, machine.interpreter("Vagrant Xdebug"));
    let mut app = debug_app(&dir.0);
    app.settings_ui.php.project.debug.accept_external = false;
    debug_script_through(&mut app, &dir.0, &name);
    let commands = app
        .run_panel
        .sessions
        .iter()
        .map(|s| s.command_line.clone())
        .collect::<Vec<_>>();
    assert!(
        commands.iter().any(|c| c.contains("vagrant ssh -c")
            && c.contains("-R")
            && c.contains("ExitOnForwardFailure")),
        "vagrant ssh owns the reverse forward: {commands:?}"
    );
    debug_phpunit_through(&mut app, &dir.0, &name);
    app.toggle_php_listening();
    drop(machine);
}

/// A PHP script and a PHPUnit test debugged through a Docker Compose service
/// (Run mode): the project is mounted by the Compose file, the command
/// resolves the IDE host inside the service's network namespace and the
/// compose volume maps container paths back to the project.
#[test]
fn compose_interpreter_debugs_a_script_and_a_phpunit_test() {
    use rustphp_project::php::{ComposeMode, ComposeTarget};
    let Some(image) = xdebug_image() else { return };
    let dir = Scratch::new("p3-compose-debug");
    if phpunit_project(&dir.0).is_none() {
        return;
    }
    let compose = dir.0.join("compose.yaml");
    std::fs::write(
        &compose,
        format!(
            "services:\n  php:\n    image: {image}\n    working_dir: /srv/app\n    volumes:\n      - ./:/srv/app\n    extra_hosts:\n      - \"host.docker.internal:host-gateway\"\n"
        ),
    )
    .unwrap();
    let project = format!("rustphp-p3-compose-{}", std::process::id());
    let name = save_interpreter(
        &dir.0,
        PhpInterpreter::remote(
            "Compose Xdebug",
            PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                compose_files: vec![compose.clone()],
                project_name: Some(project.clone()),
                mode: ComposeMode::Run,
                ..Default::default()
            }),
            "php",
        ),
    );
    let mut app = debug_app(&dir.0);
    app.settings_ui.php.project.debug.accept_external = true;
    debug_script_through(&mut app, &dir.0, &name);
    debug_phpunit_through(&mut app, &dir.0, &name);
    app.toggle_php_listening();
    let _ = std::process::Command::new("docker")
        .args(["compose", "-p", &project, "-f"])
        .arg(&compose)
        .args(["down", "--remove-orphans"])
        .output();
}

/// A PHP script and a PHPUnit test debugged through a WSL interpreter from a
/// Windows IDE: the project lives on the Windows side (`/mnt/<drive>` in the
/// distribution), Xdebug connects from the distribution to the IDE's listener
/// on the Windows host (the NAT gateway, or loopback in mirrored mode / WSL 1)
/// and `/mnt/<drive>` paths map back to the Windows project.
#[test]
fn wsl_interpreter_debugs_a_script_and_a_phpunit_test_from_the_windows_host() {
    use rustphp_project::php::wsl_acceptance::WslAcceptance;
    let Some(wsl) = WslAcceptance::from_env() else {
        return;
    };
    let Some(phar) = std::env::var_os("RUSTPHP_WSL_PHPUNIT_PHAR").map(PathBuf::from) else {
        eprintln!("SKIP: RUSTPHP_WSL_PHPUNIT_PHAR is not set");
        return;
    };
    let dir = Scratch::under(&wsl.scratch, "p3-wsl-debug");
    let root = &dir.0;
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    std::fs::write(root.join("src").join("Calc.php"), CALC).unwrap();
    std::fs::write(root.join("tests").join("CalcTest.php"), CALC_TEST).unwrap();
    std::fs::write(root.join("calc.php"), SCRIPT).unwrap();
    std::fs::copy(&phar, root.join("phpunit.phar")).expect("RUSTPHP_WSL_PHPUNIT_PHAR");
    std::fs::write(
        root.join("phpunit.xml"),
        "<?xml version=\"1.0\"?>\n<phpunit cacheResult=\"false\" colors=\"false\">\n  <testsuites><testsuite name=\"unit\"><directory>tests</directory></testsuite></testsuites>\n</phpunit>\n",
    )
    .unwrap();
    // Xdebug's own log (collected by the acceptance workflow) shows where it connected.
    let mut interpreter = wsl.interpreter("WSL Xdebug");
    interpreter
        .options
        .push(rustphp_project::php::IniDirective::new(
            "xdebug.log",
            "/tmp/rustphp-wsl-xdebug-session.log",
        ));
    let name = save_interpreter(root, interpreter);
    let mut app = debug_app(root);
    app.settings_ui.php.project.debug.accept_external = true;
    debug_script_through(&mut app, root, &name);
    let commands = app
        .run_panel
        .sessions
        .iter()
        .map(|s| s.command_line.clone())
        .collect::<Vec<_>>();
    assert!(
        commands
            .iter()
            .any(|c| c.contains("wsl.exe") && c.contains(&wsl.distribution)),
        "the script runs through wsl.exe in the distribution: {commands:?}"
    );
    eprintln!("WSL debug commands: {commands:?}");
    debug_phpunit_through(&mut app, root, &name);
    app.toggle_php_listening();
}

/// A PHPUnit test debugged through a WSL interpreter in a Windows-side project
/// whose PHPUnit was installed by Composer inside the distribution
/// (`vendor/bin/phpunit` written through `/mnt/<drive>` by Linux Composer): the
/// Windows IDE finds the Composer runner, runs it in the distribution and stops
/// in the code under test.
#[test]
fn wsl_interpreter_debugs_a_composer_installed_phpunit_from_the_windows_host() {
    use rustphp_project::php::wsl_acceptance::WslAcceptance;
    let Some(wsl) = WslAcceptance::from_env() else {
        return;
    };
    if std::env::var_os("RUSTPHP_WSL_COMPOSER_PHPUNIT").is_none() {
        eprintln!("SKIP: RUSTPHP_WSL_COMPOSER_PHPUNIT is not set");
        return;
    }
    let dir = Scratch::under(&wsl.scratch, "p3-wsl-composer-debug");
    let root = &dir.0;
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    std::fs::write(root.join("src").join("Calc.php"), CALC).unwrap();
    std::fs::write(root.join("tests").join("CalcTest.php"), CALC_TEST).unwrap();
    std::fs::write(
        root.join("composer.json"),
        r#"{"name":"acme/calc","require-dev":{"phpunit/phpunit":"^11"},"config":{"sort-packages":true}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("phpunit.xml"),
        "<?xml version=\"1.0\"?>\n<phpunit bootstrap=\"vendor/autoload.php\" cacheResult=\"false\" colors=\"false\">\n  <testsuites><testsuite name=\"unit\"><directory>tests</directory></testsuite></testsuites>\n</phpunit>\n",
    )
    .unwrap();
    let linux_root = rustphp_project::php::remote::wsl_path(&root.to_string_lossy()).unwrap();
    let installed = wsl
        .wsl(&[
            "--cd",
            &linux_root,
            "--exec",
            "composer",
            "install",
            "--no-interaction",
            "--no-progress",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("wsl.exe composer install");
    assert!(
        installed.status.success(),
        "composer install in the distribution: {}{}",
        String::from_utf8_lossy(&installed.stdout),
        String::from_utf8_lossy(&installed.stderr)
    );
    // What the Windows side sees of the Composer bin entry written by Linux.
    let runner = root.join("vendor").join("bin").join("phpunit");
    let listed = wsl
        .wsl(&["--cd", &linux_root, "--exec", "ls", "-l", "vendor/bin"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    eprintln!(
        "WSL Composer runner: Windows is_file {}, symlink_metadata {:?}; in the distribution:\n{}",
        runner.is_file(),
        std::fs::symlink_metadata(&runner).map(|m| m.file_type()),
        String::from_utf8_lossy(&listed.stdout)
    );
    assert_eq!(
        rustphp_test::php::runner_script(
            root,
            rustphp_test::Framework::PhpUnit,
            &Default::default()
        ),
        Some(runner),
        "the Composer runner installed from the distribution is found from Windows"
    );
    let mut interpreter = wsl.interpreter("WSL Xdebug");
    interpreter
        .options
        .push(rustphp_project::php::IniDirective::new(
            "xdebug.log",
            "/tmp/rustphp-wsl-xdebug-composer.log",
        ));
    let name = save_interpreter(root, interpreter);
    let mut app = debug_app(root);
    app.settings_ui.php.project.debug.accept_external = true;
    debug_phpunit_through(&mut app, root, &name);
    app.toggle_php_listening();
}

/// A copy of a framework skeleton (`env` or `~/.local/share/rustphp-tools/<default>`).
fn skeleton_copy(env: &str, default: &str, marker: &str, tag: &str) -> Option<Scratch> {
    std::env::var_os("RUSTPHP_LIVE_TEMPLATE_DEBUG")?;
    let source = std::env::var_os(env)
        .map(PathBuf::from)
        .unwrap_or_else(|| tools_dir().join(default));
    if !source.join(marker).is_file() {
        eprintln!("SKIP: no skeleton at {}", source.display());
        return None;
    }
    let dir = Scratch::new(tag);
    let target = dir.0.join("app");
    let copied = std::process::Command::new("cp")
        .arg("-a")
        .arg(&source)
        .arg(&target)
        .status()
        .unwrap();
    assert!(copied.success());
    Some(dir)
}

/// `php -S` serving `root/public` through its front controller with Xdebug
/// triggered per request and pointed at `ide_port`.
fn serve_with_xdebug(
    php: &Path,
    extension: Option<&str>,
    root: &Path,
    web_port: u16,
    ide_port: u16,
) -> Owned {
    let mut command = std::process::Command::new(php);
    if let Some(extension) = extension {
        command.arg(format!("-dzend_extension={extension}"));
    }
    let child = command
        .args([
            "-dxdebug.mode=debug",
            "-dxdebug.start_with_request=trigger",
            "-dxdebug.client_host=127.0.0.1",
            &format!("-dxdebug.client_port={ide_port}"),
            "-S",
            &format!("127.0.0.1:{web_port}"),
            "-t",
            "public",
            "public/index.php",
        ])
        .current_dir(root)
        .env_remove("PHP_IDE_CONFIG")
        .env_remove("XDEBUG_CONFIG")
        .env_remove("XDEBUG_SESSION")
        .env_remove("XDEBUG_TRIGGER")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("php -S");
    wait_for_port(web_port, "php -S");
    Owned(child)
}

/// Renders `/debug-probe` once (compiling the template), then requests it
/// with the Xdebug trigger and expects the IDE to stop at template line 4.
fn live_template_breakpoint(root: &Path, template: &Path) {
    let Some((php, extension)) = local_xdebug_php() else {
        return;
    };
    let mut app = debug_app(root);
    let ide_port = app.ensure_php_listening().expect("listening");
    let web_port = free_port();
    let _server = serve_with_xdebug(&php, extension.as_deref(), root, web_port, ide_port);
    let plain = get_aside(&format!("http://127.0.0.1:{web_port}/debug-probe"))
        .join()
        .unwrap();
    assert!(plain.contains("Total: 42"), "{plain}");
    let compiled = rustphp_debug::php::templates::breakpoint_lines(template, 4);
    assert!(
        !compiled.is_empty(),
        "the rendered template has a compiled file with code for line 4"
    );
    app.breakpoints.toggle(template, 4);
    let response = get_aside(&format!(
        "http://127.0.0.1:{web_port}/debug-probe?XDEBUG_TRIGGER=1"
    ));
    wait_for_stop(&mut app, 120, "template breakpoint");
    let session = app.debug.as_ref().unwrap();
    assert_eq!(
        session.frames[0].path.as_deref(),
        Some(template),
        "compiled {:?} shown as the template",
        compiled
    );
    assert_eq!(session.frames[0].line, 4);
    let body = resume_until_response(&mut app, response);
    assert!(body.contains("Total: 42"), "{body}");
    app.toggle_php_listening();
}

/// A live Blade breakpoint in the running Laravel skeleton: the template
/// line maps to the compiled view and the stop is shown on the template.
#[test]
fn live_blade_breakpoint_stops_on_the_template_line() {
    let Some(dir) = skeleton_copy(
        "RUSTPHP_LARAVEL_PROJECT",
        "laravel-app",
        "artisan",
        "p3-blade",
    ) else {
        return;
    };
    let root = dir.0.join("app");
    let template = root.join("resources/views/debug-probe.blade.php");
    std::fs::write(
        &template,
        "<html>\n<body>\n@php($total = $count * 2)\n<p>Total: {{ $total }}</p>\n</body>\n</html>\n",
    )
    .unwrap();
    let routes = root.join("routes/web.php");
    let mut web = std::fs::read_to_string(&routes).unwrap();
    web.push_str("\nRoute::get('/debug-probe', fn () => view('debug-probe', ['count' => 21]));\n");
    std::fs::write(&routes, web).unwrap();
    live_template_breakpoint(&root, &template);
}

/// A live Twig breakpoint in the running Symfony skeleton: the template
/// line maps through `getDebugInfo()` of the compiled class.
#[test]
fn live_twig_breakpoint_stops_on_the_template_line() {
    let Some(dir) = skeleton_copy(
        "RUSTPHP_SYMFONY_PROJECT",
        "symfony-app",
        "bin/console",
        "p3-twig",
    ) else {
        return;
    };
    let root = dir.0.join("app");
    std::fs::write(
        root.join("src/Controller/DebugProbeController.php"),
        "<?php\n\nnamespace App\\Controller;\n\nuse Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController;\nuse Symfony\\Component\\HttpFoundation\\Response;\nuse Symfony\\Component\\Routing\\Attribute\\Route;\n\nclass DebugProbeController extends AbstractController\n{\n    #[Route('/debug-probe', name: 'debug_probe')]\n    public function probe(): Response\n    {\n        return $this->render('debug_probe.html.twig', ['count' => 21]);\n    }\n}\n",
    )
    .unwrap();
    let template = root.join("templates/debug_probe.html.twig");
    std::fs::write(
        &template,
        "<html>\n<body>\n{% set total = count * 2 %}\n<p>Total: {{ total }}</p>\n</body>\n</html>\n",
    )
    .unwrap();
    let cleared = std::process::Command::new("php")
        .args(["bin/console", "cache:clear", "--no-interaction"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        cleared.status.success(),
        "{}",
        String::from_utf8_lossy(&cleared.stderr)
    );
    live_template_breakpoint(&root, &template);
}

/// Endpoints tool window on the Laravel and Symfony skeletons: routes are
/// listed with their files and "Generate HTTP Request" appends a runnable
/// request to `generated-requests.http`, opened at the new entry.
#[test]
fn endpoints_window_lists_skeleton_routes_and_generates_http_requests() {
    let laravel = std::env::var_os("RUSTPHP_LARAVEL_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| tools_dir().join("laravel-app"));
    let symfony = std::env::var_os("RUSTPHP_SYMFONY_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| tools_dir().join("symfony-app"));
    let generated = rustphp_settings::Settings::config_dir()
        .join("scratches")
        .join("generated-requests.http");
    for (root, path, request) in [
        (
            &laravel,
            "/users/{user}",
            "GET http://127.0.0.1:8000/users/",
        ),
        (&symfony, "/post/{id}", "GET http://127.0.0.1:8000/post/"),
    ] {
        if !root.join("composer.json").is_file() {
            eprintln!("SKIP: no skeleton at {}", root.display());
            continue;
        }
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        let start = Instant::now();
        loop {
            app.scan_endpoints();
            if app.endpoints_panel.endpoints.iter().any(|e| e.path == path) {
                break;
            }
            assert!(
                start.elapsed().as_secs() < 120,
                "{path} not listed: {:?}",
                app.endpoints_panel
                    .endpoints
                    .iter()
                    .map(|e| e.path.clone())
                    .collect::<Vec<_>>()
            );
            app.poll_symfony();
            std::thread::sleep(Duration::from_millis(50));
        }
        let endpoint = app
            .endpoints_panel
            .endpoints
            .iter()
            .find(|e| e.path == path)
            .cloned()
            .unwrap();
        assert!(endpoint.file.starts_with(root.as_path()), "{endpoint:?}");
        assert!(endpoint.file.is_file());
        app.generate_endpoint_request(&endpoint);
        let tab = app.active.expect("the generated requests are opened");
        assert_eq!(
            app.tabs[tab].state.path.as_deref(),
            Some(generated.as_path())
        );
        let text = std::fs::read_to_string(&generated).unwrap();
        let entry = text
            .rsplit("###")
            .next()
            .expect("a generated entry")
            .to_string();
        assert!(entry.contains(request), "{text}");
        assert!(entry.contains(path), "{text}");
        let parsed = rustphp_http::parse(&text);
        assert!(
            parsed.last().is_some_and(
                |r| r.method == "GET" && r.url.contains(request.trim_start_matches("GET "))
            ),
            "{parsed:?}"
        );
    }
}

#[path = "php_dev_environment_cli_tests.rs"]
mod dev_environment_cli;
