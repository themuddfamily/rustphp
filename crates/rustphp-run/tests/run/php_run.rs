//! PHP launchers end to end: console filters on real PHP 8.4 / PHPUnit /
//! Pest / PHPStan / Psalm output (fixtures captured with `/var/www/app` as the
//! remote root), and real runs of a PHP Script and the PHP built-in server.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustphp_project::configuration_types::{new_config, ConfigurationType};
use rustphp_run::php::{self, PathMapper};
use rustphp_run::process::file_links;
use rustphp_run::RunSession;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/php_console")
            .join(name),
    )
    .unwrap()
}

/// Every link of a captured output, as `(path, line)`.
fn links_of(text: &str) -> Vec<(String, usize)> {
    text.lines()
        .flat_map(file_links)
        .map(|(_, path, line)| (path.to_string_lossy().into_owned(), line))
        .collect()
}

#[test]
fn php_errors_and_stack_frames_link_to_their_lines() {
    let links = links_of(&fixture("php84_errors.txt"));
    let expected: Vec<(String, usize)> = [
        ("/var/www/app/err.php", 4), // Warning: … in … on line 4
        ("/var/www/app/err.php", 5),
        ("/var/www/app/err.php", 2), // Uncaught …: boom 42 in …:2
        ("/var/www/app/err.php", 3), // #0 …(3): inner()
        ("/var/www/app/err.php", 6), // #1 …(6): outer()
        ("/var/www/app/err.php", 2), // thrown in … on line 2
        ("/var/www/app/fatal.php", 2),
        ("/var/www/app/fatal.php", 2),
        ("/var/www/app/fatal.php", 2),
        ("/var/www/app/fatal.php", 2),
        ("/var/www/app/parse.php", 2),
    ]
    .iter()
    .map(|(path, line)| (path.to_string(), *line))
    .collect();
    assert_eq!(links, expected);
    // One link per location: the uncaught exception line links its file once.
    let line = "PHP Fatal error:  Uncaught RuntimeException: boom 42 in /var/www/app/err.php:2";
    let found = file_links(line);
    assert_eq!(found.len(), 1);
    assert_eq!(&line[found[0].0.clone()], "/var/www/app/err.php:2");
    // "in" inside the message is not mistaken for the location.
    assert_eq!(
        links_of("Warning: value in use in /var/www/My App/a.php on line 9"),
        [("/var/www/My App/a.php".to_string(), 9)]
    );
}

#[test]
fn test_and_analysis_tool_locations_link() {
    assert_eq!(
        links_of(&fixture("phpunit.txt")),
        [("/var/www/app/tests/CalcTest.php".to_string(), 5)]
    );
    let pest = links_of(&fixture("pest.txt"));
    assert!(
        pest.contains(&("tests/PestTest.php".to_string(), 3)),
        "{pest:?}"
    );
    assert!(pest.contains(&("/var/www/app/tests/PestTest.php".to_string(), 3)));
    assert_eq!(
        links_of(&fixture("phpstan_raw.txt")),
        [("/var/www/app/src/Calc.php".to_string(), 4)]
    );
    let psalm = links_of(&fixture("psalm.txt"));
    assert!(
        psalm.contains(&("src/Calc.php".to_string(), 4)),
        "{psalm:?}"
    );
    assert!(psalm.contains(&("/var/www/app/src/Calc.php".to_string(), 2)));
    assert!(psalm.iter().all(|(path, _)| path.ends_with("Calc.php")));
}

#[test]
fn remote_paths_map_to_the_project() {
    let mut cfg = new_config(ConfigurationType::PhpScript, Path::new("/home/me/app"), &[]);
    cfg.type_options
        .as_mut()
        .unwrap()
        .path_mappings
        .insert("/home/me/app".into(), "/var/www/app".into());
    let mapper = php::console_mapper(&cfg);
    let mapped: Vec<PathBuf> = fixture("php84_errors.txt")
        .lines()
        .flat_map(file_links)
        .map(|(_, path, _)| mapper.map(&path))
        .collect();
    assert!(
        mapped.iter().all(|path| path.starts_with("/home/me/app")),
        "{mapped:?}"
    );
    assert!(PathMapper::default().is_empty());
}

fn php_available() -> bool {
    std::process::Command::new("php")
        .arg("-v")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn wait_exit(session: &mut RunSession) {
    let start = Instant::now();
    while session.is_running() && start.elapsed() < Duration::from_secs(30) {
        session.poll();
        std::thread::sleep(Duration::from_millis(20));
    }
    session.poll();
}

#[test]
fn runs_a_php_script_with_directives_and_arguments() {
    if !php_available() {
        eprintln!("php not installed; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("hello world.php");
    std::fs::write(
        &script,
        "<?php\necho 'args=', json_encode(array_slice($argv, 1)), \"\\n\";\necho 'memory=', ini_get('memory_limit'), \"\\n\";\necho 'cwd=', getcwd(), \"\\n\";\n$x = $undefined;\n",
    )
    .unwrap();
    let mut cfg = php::script_config(&script);
    {
        let spec = cfg.type_options.as_mut().unwrap();
        spec.php.directives.push(php::PhpDirective {
            name: "memory_limit".into(),
            value: "77M".into(),
        });
        spec.arguments = vec!["a b".into(), "$HOME".into()];
    }
    cfg.parameters = "tail".into();
    let lowered = cfg
        .type_options
        .as_ref()
        .unwrap()
        .materialize_at(&cfg, dir.path())
        .unwrap();
    let lowered = php::bind_launch(lowered, &php::PathInterpreter, dir.path())
        .unwrap()
        .config;
    let mut session = RunSession::spawn(1, &lowered, None, dir.path());
    wait_exit(&mut session);
    let text = session.text();
    assert!(text.contains(r#"args=["a b","$HOME","tail"]"#), "{text}");
    assert!(text.contains("memory=77M"), "{text}");
    // The working directory as given (an 8.3 short name on Windows CI) or canonical
    // (macOS `/private/var`).
    let cwds = [
        dir.path().to_path_buf(),
        rustphp_core::vfs::normalize_path(dir.path()),
    ];
    assert!(
        cwds.iter()
            .any(|cwd| text.contains(&format!("cwd={}", cwd.display()))),
        "{text}"
    );
    // The warning on stderr links back to the script.
    let warning = text
        .lines()
        .find(|line| line.contains("Undefined variable $undefined"))
        .unwrap_or_else(|| panic!("{text}"));
    let links = file_links(warning);
    assert_eq!(links.len(), 1, "{warning}");
    assert!(
        links[0].1.ends_with("hello world.php") && links[0].2 == 5,
        "{warning}"
    );
}

fn http_get(port: u16, path: &str) -> String {
    let curl = std::process::Command::new("curl")
        .args(["-s", "-i", "--max-time", "10"])
        .arg(format!("http://127.0.0.1:{port}{path}"))
        .output();
    if let Some(output) = curl.ok().filter(|output| output.status.success()) {
        return String::from_utf8_lossy(&output.stdout).into_owned();
    }
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response
}

#[test]
fn starts_queries_and_stops_the_builtin_server() {
    if !php_available() {
        eprintln!("php not installed; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("public")).unwrap();
    std::fs::write(
        root.join("public/index.php"),
        "<?php\necho 'hello from ', PHP_SAPI, ' xdebug.mode=', var_export(ini_get('xdebug.mode'), true), ' ', $_SERVER['REQUEST_URI'];\n",
    )
    .unwrap();
    std::fs::write(
        root.join("router.php"),
        "<?php\nif ($_SERVER['REQUEST_URI'] === '/routed') { echo 'router'; return true; }\nreturn false;\n",
    )
    .unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut cfg = new_config(ConfigurationType::PhpBuiltInServer, root, &[]);
    {
        let spec = cfg.type_options.as_mut().unwrap();
        spec.host = "127.0.0.1".into();
        spec.port = port;
        spec.php.document_root = "public".into();
        spec.php.router_script = "router.php".into();
    }
    let spec = cfg.type_options.clone().unwrap();
    let lowered = spec.materialize_at(&cfg, root).unwrap();
    let mut session = RunSession::spawn(7, &lowered, None, root);
    let ready = php::wait_until_listening("127.0.0.1", port, Duration::from_secs(15));
    session.poll();
    assert!(ready, "server did not start: {}", session.text());
    assert_eq!(
        php::web_page_url(&spec, false).unwrap(),
        format!("http://127.0.0.1:{port}/")
    );
    let page = http_get(port, "/index.php?x=1");
    assert!(page.contains("200 OK"), "{page}");
    assert!(page.contains("hello from cli-server"), "{page}");
    assert!(page.contains("/index.php?x=1"), "{page}");
    assert!(http_get(port, "/routed").contains("router"));
    // The server's access log reaches the console.
    let start = Instant::now();
    while !session.text().contains("/index.php?x=1") && start.elapsed() < Duration::from_secs(10) {
        session.poll();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        session.text().contains("/index.php?x=1"),
        "{}",
        session.text()
    );
    session.stop();
    wait_exit(&mut session);
    assert!(!session.is_running());
    assert!(
        !php::is_listening("127.0.0.1", port, Duration::from_millis(200)),
        "the server stopped"
    );
}

/// The absolute path of `php` on `PATH` (a POSIX shell's `command -v` would give an MSYS
/// path such as `/c/tools/php/php` on Windows).
fn which_php() -> Option<PathBuf> {
    which::which("php").ok()
}

#[test]
fn scratch_runs_with_the_project_interpreter_and_autoloader() {
    let Some(php_path) = which_php() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // Canonical in the ordinary spelling (a verbatim `\\?\C:\` working directory cannot
    // start a Windows process).
    let root = rustphp_core::vfs::normalize_path(dir.path());
    // A Composer-style autoloader for a project class.
    std::fs::create_dir_all(root.join("vendor")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/Greeter.php"),
        "<?php\nnamespace App;\nfinal class Greeter { public static function hi(): string { return 'hi from App\\\\Greeter'; } }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("vendor/autoload.php"),
        "<?php\nspl_autoload_register(function ($c) { $f = __DIR__ . '/../src/' . substr($c, 4) . '.php'; if (is_file($f)) require $f; });\n",
    )
    .unwrap();
    let scratches = root.join("scratches");
    std::fs::create_dir(&scratches).unwrap();
    let scratch = scratches.join("scratch.php");
    std::fs::write(
        &scratch,
        "<?php\necho \\App\\Greeter::hi(), ' memory=', ini_get('memory_limit'), ' cwd=', getcwd(), \"\\n\";\n",
    )
    .unwrap();
    // The project interpreter carries its own -d option.
    let mut interpreter = rustphp_project::php::PhpInterpreter::local("PHP local", &php_path);
    interpreter
        .options
        .push(rustphp_project::php::IniDirective::new(
            "memory_limit",
            "99M",
        ));
    let mut registry = php::PhpInterpreterRegistry::default();
    registry.interpreters.interpreters.push(interpreter);
    registry.project = Some("PHP local".into());
    let cfg = php::scratch_config(&scratch, &root);
    let lowered = cfg
        .type_options
        .as_ref()
        .unwrap()
        .materialize_at(&cfg, &root)
        .unwrap();
    let bound = php::bind_launch(lowered, &registry, &root).unwrap();
    let mut session = RunSession::spawn(3, &bound.config, None, &root);
    wait_exit(&mut session);
    let text = session.text();
    assert!(text.contains("hi from App\\Greeter"), "{text}");
    assert!(text.contains("memory=99M"), "{text}");
    assert!(text.contains(&format!("cwd={}", root.display())), "{text}");
}

#[test]
fn preview_serves_php_pages_and_reloads_on_save() {
    let Some(php_path) = which_php() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("site");
    std::fs::create_dir_all(root.join("sub dir")).unwrap();
    std::fs::write(
        root.join("sub dir/page.php"),
        "<?php $title = 'Preview'; ?><html><body><h1><?= $title ?> <?= basename($_SERVER['SCRIPT_NAME']) ?></h1></body></html>\n",
    )
    .unwrap();
    std::fs::write(root.join("style.css"), "h1{}").unwrap();
    std::fs::write(
        root.join("api.php"),
        "<?php header('Content-Type: application/json'); echo json_encode(['ok' => true]);\n",
    )
    .unwrap();
    let state = dir.path().join("state");
    let mut server =
        php::PreviewServer::start(&php_path, &[], &root, &state, true).expect("server starts");
    let url = server.url(&root.join("sub dir/page.php")).unwrap();
    assert_eq!(
        url,
        format!("http://127.0.0.1:{}/sub%20dir/page.php", server.port)
    );
    let page = http_get(server.port, "/sub%20dir/page.php");
    assert!(page.contains("<h1>Preview page.php</h1>"), "{page}");
    assert!(
        page.contains("_rustphp/revision"),
        "live reload injected: {page}"
    );
    assert!(page.find("<script>").unwrap() < page.find("</body>").unwrap());
    let json = http_get(server.port, "/api.php");
    assert!(
        json.contains("{\"ok\":true}") && !json.contains("<script>"),
        "{json}"
    );
    assert!(http_get(server.port, "/style.css").contains("h1{}"));
    assert!(http_get(server.port, "/_rustphp/revision").ends_with("\r\n\r\n1"));
    server.note_saved(&root.join("sub dir/page.php"));
    assert!(http_get(server.port, "/_rustphp/revision").ends_with("\r\n\r\n2"));
    server.note_saved(Path::new("/elsewhere/x.php"));
    assert_eq!(server.revision(), 2);
    let port = server.port;
    drop(server);
    assert!(!php::is_listening(
        "127.0.0.1",
        port,
        Duration::from_millis(200)
    ));
    assert!(!state.exists(), "state removed with the server");
}

#[test]
fn docker_preview_publishes_and_cleans_up_a_real_container() {
    if std::env::var_os("RUSTPHP_DOCKER_PREVIEW_ACCEPTANCE").is_none() {
        return;
    }
    use rustphp_project::php::{DockerTarget, PhpInterpreter, PhpTarget};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("site");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join("index.php"),
        "<?php echo '<html><body>remote PHP preview</body></html>';",
    )
    .unwrap();
    let interpreter = PhpInterpreter::remote(
        "Docker PHP",
        PhpTarget::Docker(DockerTarget {
            image: "php:8.3-cli".into(),
            ..Default::default()
        }),
        "php",
    );
    let state = dir.path().join("state");
    let mut server = php::PreviewServer::start_remote(&interpreter, &root, &state, true)
        .expect("mapped Docker PHP preview starts");
    let start = Instant::now();
    let page = loop {
        let page = http_get(server.port, "/index.php");
        if page.contains("remote PHP preview") || start.elapsed() >= Duration::from_secs(10) {
            break page;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(page.contains("remote PHP preview"), "{page}");
    assert!(page.contains("/_rustphp/revision"), "{page}");
    assert!(http_get(server.port, "/_rustphp/revision").ends_with("\r\n\r\n1"));
    server.note_saved(&root.join("index.php"));
    assert!(http_get(server.port, "/_rustphp/revision").ends_with("\r\n\r\n2"));
    let port = server.port;
    let name = format!("rustphp-preview-{}-{port}", std::process::id());
    drop(server);
    assert!(!state.exists());
    assert!(!php::is_listening(
        "127.0.0.1",
        port,
        Duration::from_millis(200)
    ));
    let container = std::process::Command::new("docker")
        .args(["inspect", "--type=container", &name])
        .output()
        .unwrap();
    assert!(!container.status.success(), "{name} must be removed");
}

#[test]
fn docker_php_server_publishes_loopback_and_stops_its_owned_container() {
    if std::env::var_os("RUSTPHP_DOCKER_SERVER_ACCEPTANCE").is_none() {
        return;
    }
    use rustphp_project::php::{DockerTarget, PhpInterpreter, PhpTarget};

    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    std::fs::create_dir(root.join("public")).unwrap();
    std::fs::write(
        root.join("public/index.php"),
        "<?php echo 'Docker PHP server';",
    )
    .unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut cfg = new_config(ConfigurationType::PhpBuiltInServer, root, &[]);
    let spec = cfg.type_options.as_mut().unwrap();
    spec.host = "127.0.0.1".into();
    spec.port = port;
    spec.php.document_root = "public".into();
    let lowered = cfg
        .type_options
        .as_ref()
        .unwrap()
        .materialize_at(&cfg, root)
        .unwrap();
    let interpreter = PhpInterpreter::remote(
        "Docker PHP server",
        PhpTarget::Docker(DockerTarget {
            image: "php:8.3-cli".into(),
            run_options: "--cpuset-cpus=0-9".into(),
            ..Default::default()
        }),
        "php",
    );
    let mut registry = php::PhpInterpreterRegistry::default();
    registry.interpreters.interpreters.push(interpreter);
    registry.project = Some("Docker PHP server".into());
    let bound = php::bind_launch(lowered, &registry, root).unwrap();
    let mut session = RunSession::spawn(31, &bound.config, None, root);
    let ready = php::wait_until_listening("127.0.0.1", port, Duration::from_secs(20));
    assert!(
        ready,
        "Docker PHP server did not publish: {}",
        session.text()
    );
    let start = Instant::now();
    let page = loop {
        let response = http_get(port, "/index.php");
        if response.contains("Docker PHP server") || start.elapsed() > Duration::from_secs(10) {
            break response;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(page.contains("Docker PHP server"), "{page}");
    session.stop();
    wait_exit(&mut session);
    assert!(!session.is_running());
    assert!(!php::is_listening(
        "127.0.0.1",
        port,
        Duration::from_millis(200)
    ));
}
