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
    php::bind_interpreter(&mut cfg, &php::PathInterpreter);
    let lowered = cfg
        .type_options
        .as_ref()
        .unwrap()
        .materialize_at(&cfg, dir.path())
        .unwrap();
    let mut session = RunSession::spawn(1, &lowered, None, dir.path());
    wait_exit(&mut session);
    let text = session.text();
    assert!(text.contains(r#"args=["a b","$HOME","tail"]"#), "{text}");
    assert!(text.contains("memory=77M"), "{text}");
    let cwd = dir.path().canonicalize().unwrap();
    assert!(text.contains(&format!("cwd={}", cwd.display())), "{text}");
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
