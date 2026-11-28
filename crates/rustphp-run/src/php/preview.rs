//! "Open in browser" for PHP files (roadmap §6 PHP preview in browser): the
//! project is served by the PHP built-in web server on loopback through a
//! generated router that injects a live-reload script into HTML responses.
//! Saving a file under the root bumps the revision the pages poll.
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rustphp_project::php::{CommandLine, ComposeMode, PhpInterpreter, PhpTarget};

const ROUTER: &str = r#"<?php
// RustPHP browser preview router (generated). Serves PHP pages with a
// live-reload script; static files are served by the built-in server.
$state = getenv('RUSTPHP_PREVIEW_STATE');
$uri = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
if (!is_string($uri) || $uri === '') { $uri = '/'; }
$revision = trim((string) @file_get_contents($state . '/revision'));
if ($revision === '') { $revision = '0'; }
if ($uri === '/_rustphp/revision') {
    header('Content-Type: text/plain');
    header('Cache-Control: no-store');
    echo $revision;
    return true;
}
$decoded = rawurldecode($uri);
if (strpos($decoded, "\0") !== false) { http_response_code(404); return true; }
$docroot = realpath($_SERVER['DOCUMENT_ROOT']);
$file = realpath($docroot . $decoded);
if ($file === false || ($file !== $docroot && strpos($file, $docroot . DIRECTORY_SEPARATOR) !== 0)) { http_response_code(404); return true; }
if (is_dir($file)) { $file = realpath(rtrim($file, '/') . '/index.php'); if ($file === false || strpos($file, $docroot . DIRECTORY_SEPARATOR) !== 0) { http_response_code(404); return true; } }
if (!is_file($file) || !preg_match('/\.(php|phtml)$/i', $file)) { return false; }
if (getenv('RUSTPHP_PREVIEW_RELOAD') === '1') {
    ob_start(function ($html) use ($revision) {
        if (in_array(http_response_code(), [204, 304], true)) { return $html; }
        $hasLength = false;
        foreach (headers_list() as $header) {
            if (stripos($header, 'content-type:') === 0 && stripos($header, 'text/html') === false) { return $html; }
            if (stripos($header, 'content-encoding:') === 0 && strtolower(trim(substr($header, 17))) !== 'identity') { return $html; }
            if (stripos($header, 'content-disposition:') === 0 && stripos($header, 'attachment') !== false) { return $html; }
            if (stripos($header, 'content-length:') === 0) { $hasLength = true; }
        }
        $script = '<script>(()=>{let r=' . json_encode($revision) . ';setInterval(async()=>{try{const s=await fetch("/_rustphp/revision",{cache:"no-store"});const n=(await s.text()).trim();if(n!==r){r=n;location.reload()}}catch(_){}},500)})();</script>';
        $at = strripos($html, '</body>');
        $result = $at === false ? $html . $script : substr_replace($html, $script, $at, 0);
        if ($hasLength) { header('Content-Length: ' . strlen($result)); }
        return $result;
    });
}
$_SERVER['SCRIPT_FILENAME'] = $file;
$_SERVER['SCRIPT_NAME'] = $_SERVER['PHP_SELF'] = substr($file, strlen($_SERVER['DOCUMENT_ROOT']));
chdir(dirname($file));
require $file;
return true;
"#;

/// Publish a one-shot container's PHP port to host loopback. This is shared
/// with PHP Built-in Web Server runs; Compose Exec cannot publish new ports.
pub(crate) fn publish_port(
    line: &mut CommandLine,
    target: &PhpTarget,
    port: u16,
) -> Result<usize, String> {
    let separator = match target {
        PhpTarget::Docker(docker) => {
            if docker.network.as_deref() == Some("host") {
                return Err("Docker host networking cannot publish a PHP port".into());
            }
            "--entrypoint="
        }
        PhpTarget::Compose(compose) if compose.mode == ComposeMode::Run => "--",
        PhpTarget::Compose(_) => return Err("Docker Compose Exec cannot publish a port".into()),
        _ => return Err("Publishing a PHP port requires Docker or Compose Run".into()),
    };
    if port == 0 {
        return Err("Specify a nonzero PHP server port".into());
    }
    let at = line
        .args
        .iter()
        .position(|arg| arg == separator)
        .ok_or("Cannot locate the PHP container command boundary")?;
    if matches!(target, PhpTarget::Docker(_)) {
        let options = &line.args[..at];
        if options
            .iter()
            .any(|arg| arg == "--network=host" || arg == "--net=host")
            || options
                .windows(2)
                .any(|pair| matches!(pair[0].as_str(), "--network" | "--net") && pair[1] == "host")
        {
            return Err("Docker host networking cannot publish a PHP port".into());
        }
        if options.iter().any(|arg| {
            arg == "-P"
                || arg == "--publish-all"
                || arg == "-p"
                || arg.starts_with("-p=")
                || (arg.starts_with("-p") && arg.len() > 2)
                || arg == "--publish"
                || arg.starts_with("--publish=")
        }) {
            return Err(
                "Remove existing Docker publish options before exposing a PHP port on loopback"
                    .into(),
            );
        }
    }
    line.args
        .splice(at..at, ["-p".into(), format!("127.0.0.1:{port}:{port}")]);
    Ok(at + 2)
}

/// Publish a one-shot container's PHP port to host loopback. Compose `exec`
/// cannot add a port to an already running service and uses the stdio relay below.
fn remote_command(
    interpreter: &PhpInterpreter,
    root: &Path,
    state: &Path,
    port: u16,
    reload: bool,
) -> Result<CommandLine, String> {
    let remote_root = interpreter
        .map_to_remote(root, root)
        .ok_or("The PHP preview root has no container path mapping")?;
    let remote_state = format!("/tmp/rustphp-preview-{}-{port}", std::process::id());
    let remote_router = format!("{remote_state}/router.php");
    let args = vec![
        "-S".into(),
        format!("0.0.0.0:{port}"),
        "-t".into(),
        root.to_string_lossy().into_owned(),
        remote_router.clone(),
    ];
    let mut line = interpreter.command_line_with(root, &args, Some(root), false)?;
    if !line.args.iter().any(|arg| arg == &remote_root) || line.args.last() != Some(&remote_router)
    {
        return Err("The PHP preview paths do not map into the container".into());
    }
    let at = publish_port(&mut line, &interpreter.target, port)?;
    let mount = format!("{}:{remote_state}:ro", state.display());
    let name = format!("rustphp-preview-{}-{port}", std::process::id());
    let mut options = vec!["-v".into(), mount, "--name".into(), name];
    options.extend([
        "-e".into(),
        format!("RUSTPHP_PREVIEW_STATE={remote_state}"),
        "-e".into(),
        format!("RUSTPHP_PREVIEW_RELOAD={}", u8::from(reload)),
    ]);
    line.args.splice(at..at, options);
    Ok(line)
}

// The guardian is a separate target-side owner. Killing the stdio supervisor
// closes its private stdin pipe; this process then retires the exact PHP child.
// A lease also bounds cleanup when the supervisor hangs instead of exiting.
pub(super) const REMOTE_GUARD: &str = r#"
$c = json_decode($argv[1], true, 32, JSON_THROW_ON_ERROR);
$state = $c['state']; $server = null; $closed = false; $pipes = []; $announced = false;
$drain = function () use (&$pipes, $state) { foreach ([1,2] as $index) { if (isset($pipes[$index]) && is_resource($pipes[$index])) { $text = stream_get_contents($pipes[$index], 65536); if ($text !== false && $text !== '') { clearstatcache(true, $state . '/server.log'); if (@filesize($state . '/server.log') > 4194304) { file_put_contents($state . '/server.log', "[Older PHP server output truncated]\n"); } file_put_contents($state . '/server.log', $text, FILE_APPEND); } } } };
$cleanup = function () use (&$server, &$closed, &$pipes, &$announced, $state, $drain) {
    if ($closed) { return; } $closed = true;
    if (is_resource($server)) {
        @proc_terminate($server);
        $until = microtime(true) + 0.5;
        do { $s = proc_get_status($server); if (!$s['running']) { break; } usleep(10000); } while (microtime(true) < $until);
        if ($s['running']) { @proc_terminate($server, 9); }
        $drain(); foreach ($pipes as $pipe) { if (is_resource($pipe)) { @fclose($pipe); } }
        @proc_close($server);
    }
    if ($announced) { clearstatcache(true, $state . '/server.log'); $offset = max(0, (int) @filesize($state . '/server.log') - 65536); $log = @file_get_contents($state . '/server.log', false, null, $offset, 65536); }
    foreach (['router.php', 'revision', 'server.log'] as $name) { @unlink($state . '/' . $name); }
    @rmdir($state);
    // Retire resources before best-effort notification: the owner may be dead.
    if ($announced) { echo json_encode(['ended' => true, 'logs_offset' => $offset, 'logs' => bin2hex($log === false ? '' : $log)]) . "\n"; flush(); }
};
register_shutdown_function($cleanup);
try {
    // Keep the cleanup owner outside SSH/Compose supervisor process-group
    // teardown. Without this capability it is unsafe to start a target child.
    if (!function_exists('posix_getppid') || !isset($c['supervisor_pid']) || posix_getppid() !== $c['supervisor_pid'] || !function_exists('posix_setsid') || @posix_setsid() === -1) { throw new RuntimeException('Target POSIX session ownership is unavailable'); }
    $socket = @stream_socket_server('tcp://127.0.0.1:0', $errno, $error);
    if (!$socket) { throw new RuntimeException('Cannot reserve target loopback port'); }
    $address = stream_socket_get_name($socket, false); fclose($socket);
    $port = (int) substr(strrchr($address, ':'), 1);
    $command = isset($c['server_args']) ? array_merge($c['server_php'], ['-S', '127.0.0.1:' . $port], $c['server_args']) : array_merge($c['server_php'] ?? $c['php'], ['-S', '127.0.0.1:' . $port, '-t', $c['root'], $state . '/router.php']);
    $environment = array_merge(getenv(), $c['environment'] ?? []);
    foreach (['XDEBUG_MODE','XDEBUG_CONFIG','XDEBUG_SESSION','XDEBUG_TRIGGER','QUERY_STRING'] as $key) { if (isset($environment['RUSTPHP_SERVER_' . $key])) { $environment[$key] = $environment['RUSTPHP_SERVER_' . $key]; unset($environment['RUSTPHP_SERVER_' . $key]); } }
    if (isset($c['server_args'])) {
        $debugHost = null;
        if (isset($environment['XDEBUG_CONFIG']) && preg_match('/(?:^| )(?:client_host|remote_host)=([^ ]+)/D', $environment['XDEBUG_CONFIG'], $match)) { $debugHost = $match[1]; }
        if (isset($environment['QUERY_STRING'])) { parse_str($environment['QUERY_STRING'], $query); if (isset($query['debug_host'])) { $debugHost = $query['debug_host']; } }
        if (is_string($debugHost)) { foreach ($command as &$arg) { if (preg_match('/^-d(?:xdebug\.client_host|xdebug\.remote_host)=/', $arg)) { $arg = substr($arg, 0, strpos($arg, '=') + 1) . $debugHost; } elseif (strpos($arg, '-dzend_debugger.allow_hosts=') === 0) { $arg = '-dzend_debugger.allow_hosts=' . (filter_var($debugHost, FILTER_VALIDATE_IP) ? $debugHost : '127.0.0.1/32,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16'); } } unset($arg); }
    }
    if (!empty($c['debug'])) { unset($environment['XDEBUG_SESSION'], $environment['XDEBUG_TRIGGER'], $environment['QUERY_STRING']); if (isset($environment['XDEBUG_CONFIG'])) { $environment['XDEBUG_CONFIG'] = str_replace('remote_autostart=1', 'remote_autostart=0', $environment['XDEBUG_CONFIG']); } }
    $environment['RUSTPHP_PREVIEW_STATE'] = $state;
    $environment['RUSTPHP_PREVIEW_RELOAD'] = $c['reload'] ? '1' : '0';
    $server = @proc_open($command, [0 => ['file', '/dev/null', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']], $pipes, $c['cwd'] ?? $c['root'], $environment);
    if (!is_resource($server)) { throw new RuntimeException('Cannot start target PHP server'); }
    stream_set_blocking($pipes[1], false); stream_set_blocking($pipes[2], false);
    $until = microtime(true) + 5;
    do {
        if (posix_getppid() !== $c['supervisor_pid']) { throw new RuntimeException('Preview supervisor exited'); }
        $drain();
        $ready = @stream_socket_client('tcp://127.0.0.1:' . $port, $errno, $error, 0.1);
        if ($ready) { fclose($ready); break; }
        if (!proc_get_status($server)['running']) { throw new RuntimeException('Target PHP server exited'); }
        usleep(20000);
    } while (microtime(true) < $until);
    if (!$ready) { throw new RuntimeException('Target PHP server did not listen'); }
    $announced = true; echo json_encode(['ready' => $port, 'pid' => proc_get_status($server)['pid'], 'debug_host' => $debugHost ?? null]) . "\n"; flush();
    $lease = microtime(true);
    while (proc_get_status($server)['running']) {
        if (posix_getppid() !== $c['supervisor_pid']) { break; }
        $drain();
        $read = [STDIN]; $write = $except = [];
        $available = @stream_select($read, $write, $except, 0, 200000);
        if ($available === false) { break; }
        if ($available) { $tick = fgets(STDIN, 32); if ($tick === false || trim($tick) === 'stop') { break; } $lease = microtime(true); }
        if (microtime(true) - $lease > 15) { break; }
    }
} catch (Throwable $error) { $drain(); $log = @file_get_contents($state . '/server.log', false, null, 0, 65536); echo json_encode(['error' => 'Target preview guardian failed', 'logs' => bin2hex($log === false ? '' : $log)]) . "\n"; flush(); }
finally { $cleanup(); }
"#;

pub(super) const REMOTE_SUPERVISOR: &str = r#"
$c = json_decode($argv[1], true, 32, JSON_THROW_ON_ERROR);
$root = realpath($c['root']);
if ($root === false || !is_dir($root)) { echo "{\"error\":\"Mapped target preview root does not exist\"}\n"; exit(1); }
$state = rtrim(sys_get_temp_dir(), '/') . '/rustphp-preview-' . bin2hex(random_bytes(16));
if (!mkdir($state, 0700)) { echo "{\"error\":\"Cannot create target preview state\"}\n"; exit(1); }
$guard = null; $pipes = []; $closed = false;
$cleanup = function () use (&$guard, &$pipes, &$closed, $state) {
    if ($closed) { return; } $closed = true;
    // EOF, including supervisor SIGKILL, is the guardian's ownership signal.
    if (isset($pipes[0]) && is_resource($pipes[0])) { @fwrite($pipes[0], "stop\n"); @fclose($pipes[0]); }
    if (isset($pipes[1]) && is_resource($pipes[1])) { @fclose($pipes[1]); }
    if (is_resource($guard)) { @proc_close($guard); }
    foreach (['router.php', 'revision', 'server.log'] as $name) { @unlink($state . '/' . $name); } @rmdir($state);
};
register_shutdown_function($cleanup);
try {
    if ((isset($c['router']) && file_put_contents($state . '/router.php', $c['router']) === false) || file_put_contents($state . '/revision', '1') === false) { throw new RuntimeException(); }
    $c['root'] = $root; $c['state'] = $state; $c['supervisor_pid'] = getmypid();
    $command = array_merge($c['php'], ['-r', $c['guard'], '--', json_encode($c, JSON_THROW_ON_ERROR)]);
    $guard = @proc_open($command, [0 => ['pipe', 'r'], 1 => ['pipe', 'w'], 2 => ['file', $state . '/server.log', 'a']], $pipes, $root);
    if (!is_resource($guard)) { throw new RuntimeException(); }
    $read = [$pipes[1]]; $write = $except = [];
    if (@stream_select($read, $write, $except, 8) !== 1) { throw new RuntimeException(); }
    $ready = json_decode((string) fgets($pipes[1], 4096), true);
    if (!isset($ready['ready'])) { if (isset($ready['logs'])) { echo json_encode($ready) . "\n"; flush(); } throw new RuntimeException(); }
    stream_set_blocking($pipes[1], false); $guardTail = '';
    $logOffset = 0;
    $logs = function () use ($state, &$logOffset) { $f = @fopen($state . '/server.log', 'rb'); if (!$f) { return ''; } if (fstat($f)['size'] < $logOffset) { $logOffset = 0; } fseek($f, $logOffset); $text = (string) fread($f, 65536); $logOffset = ftell($f); fclose($f); return bin2hex($text); };
    $port = (int) $ready['ready']; echo json_encode(['ready' => true, 'state' => $state, 'port' => $port, 'server_pid' => $ready['pid'], 'debug_host' => $ready['debug_host'] ?? null, 'request_timeout' => $c['request_timeout'] ?? 10]) . "\n"; flush();
    while (true) {
        $read = [STDIN]; $write = $except = [];
        // The host relay sends heartbeats while idle. Lost transports retire
        // even when EOF is delayed by the SSH/Vagrant transport stack.
        if (@stream_select($read, $write, $except, 10) !== 1) { break; }
        $line = fgets(STDIN, 33558530);
        if ($line === false || strlen($line) > 33558528 || substr($line, -1) !== "\n") { break; }
        $request = json_decode($line, true, 8, JSON_THROW_ON_ERROR);
        if (($request['kind'] ?? '') === 'stop') { break; }
        $guardTail .= (string) stream_get_contents($pipes[1], 131200);
        if (strlen($guardTail) > 131200) { throw new RuntimeException(); }
        if (strpos($guardTail, "\n") !== false) { $ended = json_decode(strstr($guardTail, "\n", true), true); $skip = max(0, $logOffset - (int) ($ended['logs_offset'] ?? 0)); echo json_encode(['error' => 'Target PHP server exited', 'logs' => substr($ended['logs'] ?? '', $skip * 2)]) . "\n"; flush(); break; }
        if (!proc_get_status($guard)['running'] && $guardTail === '') { break; }
        fwrite($pipes[0], "tick\n"); fflush($pipes[0]);
        file_put_contents($state . '/revision', (string) max(1, (int) ($request['revision'] ?? 1)));
        if (($request['kind'] ?? '') === 'heartbeat') { echo json_encode(['ok' => true, 'logs' => $logs()]) . "\n"; flush(); continue; }
        $wire = @hex2bin($request['data'] ?? '');
        unset($line, $request);
        if ($wire === false || strlen($wire) > 16777216) { break; }
        $http = @stream_socket_client('tcp://127.0.0.1:' . $port, $errno, $error, 2);
        if (!$http) { throw new RuntimeException(); }
        stream_set_timeout($http, 10);
        while ($wire !== '') { $n = fwrite($http, $wire); if ($n === false || $n === 0) { throw new RuntimeException(); } $wire = substr($wire, $n); }
        $response = ''; $deadline = microtime(true) + max(1, min(3600, (int) ($c['request_timeout'] ?? 10)));
        stream_set_blocking($http, false); $lastTick = 0;
        while (!feof($http)) {
            if (microtime(true) >= $deadline) { throw new RuntimeException('HTTP response timed out'); }
            if (microtime(true) - $lastTick > 1) { fwrite($pipes[0], "tick\n"); fflush($pipes[0]); $lastTick = microtime(true); }
            $read = [$http, STDIN]; $write = $except = [];
            if (@stream_select($read, $write, $except, 0, 200000) === false) { throw new RuntimeException(); }
            if (in_array(STDIN, $read, true)) { throw new RuntimeException('Request cancelled'); }
            if (!in_array($http, $read, true)) { continue; }
            $chunk = fread($http, 65536);
            if ($chunk === false) { throw new RuntimeException(); }
            $response .= $chunk;
            if (strlen($response) > 16777216) { throw new RuntimeException(); }
        }
        fclose($http);
        echo json_encode(['data' => bin2hex($response), 'logs' => $logs()], JSON_THROW_ON_ERROR) . "\n"; flush();
        unset($response, $wire);
    }
} catch (Throwable $error) { $logs = @file_get_contents($state . '/server.log', false, null, 0, 65536); echo json_encode(['error' => 'Target PHP transport failed', 'logs' => bin2hex($logs === false ? '' : $logs)]) . "\n"; flush(); $cleanup(); }
finally { $cleanup(); }
"#;

const MAX_WIRE_BYTES: usize = 16 * 1024 * 1024;

fn relayed_command(
    interpreter: &PhpInterpreter,
    root: &Path,
    reload: bool,
) -> Result<CommandLine, String> {
    let remote_root = interpreter
        .map_to_remote(root, root)
        .ok_or("Map the PHP preview root into the selected target before serving it")?;
    if !remote_root.starts_with('/') {
        return Err("PHP preview requires a mapped Unix target root".into());
    }
    let config = serde_json::json!({"root": remote_root, "reload": reload, "php": interpreter.php_prefix(false), "router": ROUTER, "guard": REMOTE_GUARD});
    interpreter.command_line_with(
        root,
        &[
            "-r".into(),
            REMOTE_SUPERVISOR.into(),
            "--".into(),
            config.to_string(),
        ],
        Some(root),
        false,
    )
}

fn wire_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}
fn unwire_hex(text: &str) -> Result<Vec<u8>, String> {
    if text.len() > MAX_WIRE_BYTES * 2 || !text.len().is_multiple_of(2) {
        return Err("Invalid PHP preview response size".into());
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            digit(pair[0])
                .zip(digit(pair[1]))
                .map(|(high, low)| high * 16 + low)
                .ok_or_else(|| "Invalid PHP preview response encoding".to_string())
        })
        .collect()
}

/// Read one bounded HTTP request. One request per connection lets the relay
/// preserve target response bytes/headers without an HTTP parser or rewriting
/// Content-Length/chunked responses. WebSocket upgrades and chunked uploads are
/// explicitly rejected instead of being truncated or ambiguously forwarded.
fn read_http_request(socket: &mut std::net::TcpStream) -> Result<Vec<u8>, String> {
    use std::io::Read;
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let header_end = loop {
        let mut byte = [0];
        socket
            .read_exact(&mut byte)
            .map_err(|_| "Incomplete preview HTTP request".to_string())?;
        bytes.push(byte[0]);
        if bytes.ends_with(b"\r\n\r\n") {
            break bytes.len();
        }
        if bytes.len() >= 65536 {
            return Err("Preview HTTP headers are too large".into());
        }
    };
    let headers =
        std::str::from_utf8(&bytes).map_err(|_| "Invalid preview HTTP headers".to_string())?;
    let mut lines = headers.split("\r\n");
    let first = lines.next().ok_or("Missing preview request line")?;
    let parts = first.split(' ').collect::<Vec<_>>();
    if parts.len() != 3
        || !parts[1].starts_with('/')
        || parts[1].starts_with("//")
        || !matches!(parts[2], "HTTP/1.0" | "HTTP/1.1")
    {
        return Err("Invalid preview HTTP request target".into());
    }
    let mut length = None;
    let mut output = format!("{first}\r\n").into_bytes();
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or("Invalid preview HTTP header")?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || value.bytes().any(|b| b < 32 && b != b'\t')
            || value.contains(char::from(127))
        {
            return Err("Invalid preview HTTP header".into());
        }
        if name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("upgrade")
            || name.eq_ignore_ascii_case("expect")
        {
            return Err("Preview does not support upgraded, chunked or Expect requests".into());
        }
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err("Duplicate preview Content-Length".into());
            }
            length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| "Invalid preview Content-Length")?,
            );
        }
        if !name.eq_ignore_ascii_case("connection")
            && !name.eq_ignore_ascii_case("proxy-connection")
        {
            output.extend_from_slice(line.as_bytes());
            output.extend_from_slice(b"\r\n");
        }
    }
    let length = length.unwrap_or(0);
    if length > MAX_WIRE_BYTES - header_end {
        return Err("Preview HTTP request is too large".into());
    }
    output.extend_from_slice(b"Connection: close\r\n\r\n");
    if length > MAX_WIRE_BYTES - output.len() {
        return Err("Preview HTTP request is too large".into());
    }
    let start = output.len();
    output.resize(start + length, 0);
    socket
        .read_exact(&mut output[start..])
        .map_err(|_| "Incomplete preview HTTP body".to_string())?;
    Ok(output)
}

pub(super) struct RemoteRelay {
    child: Child,
    tree: crate::process_tree::ProcessTree,
    credentials: Option<rustphp_project::php::credentials::SshPasswordBridge>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    revision: std::sync::Arc<std::sync::atomic::AtomicU64>,
    active: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) debug_host: Option<String>,
    worker: Option<std::thread::JoinHandle<()>>,
    reader: Option<std::thread::JoinHandle<()>>,
    stderr_reader: Option<std::thread::JoinHandle<()>>,
    // Read by the Unix-only target supervisor tests.
    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    target: serde_json::Value,
}

impl RemoteRelay {
    #[cfg(test)]
    fn start(line: CommandLine, listener: std::net::TcpListener) -> Result<Self, String> {
        Self::start_owned(line, listener, None, None, None)
    }
    /// `askpass_helper` replaces the IDE executable as the SSH password helper
    /// (embedders and protocol fixtures); `None` is the production path.
    pub(super) fn start_owned(
        line: CommandLine,
        listener: std::net::TcpListener,
        cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        output: Option<crossbeam_channel::Sender<crate::OutputChunk>>,
        askpass_helper: Option<&Path>,
    ) -> Result<Self, String> {
        use std::io::{BufRead, Read, Write};
        use std::sync::{
            atomic::{AtomicBool, AtomicU64, Ordering},
            Arc,
        };
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let mut command = line.to_command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if output.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        let credentials = match askpass_helper {
            Some(helper) => line.prepare_credentials_with_helper(&mut command, helper)?,
            None => line.prepare_credentials(&mut command)?,
        };
        crate::process_tree::ProcessTree::prepare(&mut command);
        let mut child = command
            .spawn()
            .map_err(|_| "Cannot start selected PHP preview transport".to_string())?;
        let tree = match crate::process_tree::ProcessTree::new(&mut child) {
            Ok(tree) => tree,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Cannot own PHP preview transport".into());
            }
        };
        let stderr_reader = child.stderr.take().map(|mut stderr| {
            let output = output.clone();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 8192];
                let mut retained = 0usize;
                loop {
                    match stderr.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if retained < 4 * 1024 * 1024 {
                                let count = count.min(4 * 1024 * 1024 - retained);
                                retained += count;
                                if let Some(output) = &output {
                                    let _ = output.send(crate::OutputChunk {
                                        kind: crate::OutputKind::Stderr,
                                        text: String::from_utf8_lossy(&buffer[..count])
                                            .into_owned(),
                                    });
                                }
                            }
                        }
                    }
                }
            })
        });
        let stdout = child.stdout.take().expect("piped preview stdout");
        let mut input = child.stdin.take().expect("piped preview stdin");
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(stdout);
            loop {
                let mut bytes = Vec::new();
                let read = (&mut reader)
                    .take((MAX_WIRE_BYTES * 2 + 4096) as u64)
                    .read_until(b'\n', &mut bytes);
                if !matches!(read, Ok(n) if n > 0) || !bytes.ends_with(b"\n") {
                    break;
                }
                let value = serde_json::from_slice::<serde_json::Value>(&bytes)
                    .map_err(|_| "Invalid PHP preview transport reply".to_string());
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicBool::new(true));
        let revision = Arc::new(AtomicU64::new(1));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let startup = loop {
            if cancellation
                .as_ref()
                .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Acquire))
            {
                break Err(std::sync::mpsc::RecvTimeoutError::Disconnected);
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if std::time::Instant::now() < deadline =>
                {
                    continue;
                }
                result => break result,
            }
        };
        let _ready = match startup {
            Ok(Ok(ready)) if ready["ready"] == true => ready,
            failure => {
                if let (Some(output), Ok(Ok(reply))) = (&output, &failure) {
                    if let Some(logs) = reply["logs"].as_str() {
                        if let Ok(bytes) = unwire_hex(logs) {
                            let _ = output.send(crate::OutputChunk {
                                kind: crate::OutputKind::Stderr,
                                text: String::from_utf8_lossy(&bytes).into_owned(),
                            });
                        }
                    }
                }
                let _ = input.write_all(b"{\"kind\":\"stop\"}\n");
                let _ = input.flush();
                drop(input);
                // A failure reply can precede target-side finally cleanup.
                // Normal exit is prompt; the margin covers loaded hosts.
                let until = std::time::Instant::now() + Duration::from_secs(5);
                while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(10));
                }
                tree.force(&mut child);
                let _ = child.wait();
                let _ = reader.join();
                if let Some(reader) = stderr_reader {
                    let _ = reader.join();
                }
                return Err("The selected target PHP preview did not start; check its mapped root and target PHP 7.4+ JSON/proc_open/POSIX support".into());
            }
        };
        let request_timeout = Duration::from_secs(
            _ready["request_timeout"]
                .as_u64()
                .unwrap_or(10)
                .clamp(1, 3600)
                + 2,
        );
        let debug_host = _ready["debug_host"]
            .as_str()
            .filter(|host| {
                host.len() <= 256
                    && host
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
            })
            .map(str::to_string);
        let thread_stop = stop.clone();
        let thread_active = active.clone();
        let thread_revision = revision.clone();
        let worker = std::thread::spawn(move || {
            let transact = |input: &mut std::process::ChildStdin,
                            request: serde_json::Value|
             -> Result<serde_json::Value, String> {
                serde_json::to_writer(&mut *input, &request)
                    .map_err(|_| "PHP preview transport write failed")?;
                input
                    .write_all(b"\n")
                    .and_then(|_| input.flush())
                    .map_err(|_| "PHP preview transport write failed")?;
                let deadline = std::time::Instant::now() + request_timeout;
                let reply = loop {
                    if thread_stop.load(Ordering::Acquire) {
                        return Err("PHP relay cancelled".into());
                    }
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                            if std::time::Instant::now() < deadline =>
                        {
                            continue;
                        }
                        result => {
                            break result
                                .map_err(|_| "PHP preview transport timed out".to_string())??;
                        }
                    }
                };
                if let (Some(output), Some(logs)) = (&output, reply["logs"].as_str()) {
                    if let Ok(bytes) = unwire_hex(logs) {
                        let _ = output.send(crate::OutputChunk {
                            kind: crate::OutputKind::Stderr,
                            text: String::from_utf8_lossy(&bytes).into_owned(),
                        });
                    }
                }
                Ok(reply)
            };
            let mut heartbeat = std::time::Instant::now();
            while !thread_stop.load(Ordering::Acquire) {
                if heartbeat.elapsed() > Duration::from_secs(2) {
                    if !matches!(transact(&mut input, serde_json::json!({"kind":"heartbeat","revision":thread_revision.load(Ordering::Acquire)})), Ok(reply) if reply["ok"] == true)
                    {
                        break;
                    }
                    heartbeat = std::time::Instant::now();
                }
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        // Windows sockets inherit the listener's non-blocking mode, which
                        // turned a request still in flight into WouldBlock and a 400.
                        let _ = socket.set_nonblocking(false);
                        let _ = socket.set_write_timeout(Some(Duration::from_secs(2)));
                        let request = match read_http_request(&mut socket) {
                            Ok(request) => request,
                            Err(_) => {
                                let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
                                continue;
                            }
                        };
                        let response = (|| {
                            let reply = transact(
                                &mut input,
                                serde_json::json!({"kind":"request", "revision":thread_revision.load(Ordering::Acquire), "data":wire_hex(&request)}),
                            )?;
                            unwire_hex(
                                reply["data"]
                                    .as_str()
                                    .ok_or("PHP preview target response failed")?,
                            )
                        })();
                        match response {
                            Ok(response) => {
                                let _ = socket.set_write_timeout(Some(Duration::from_secs(2)));
                                let _ = socket.write_all(&response);
                            }
                            Err(_) => {
                                let _ = socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 29\r\n\r\nPHP preview transport failed\n");
                                break;
                            }
                        }
                        heartbeat = std::time::Instant::now();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
                }
            }
            let _ = input.write_all(b"{\"kind\":\"stop\"}\n");
            let _ = input.flush();
            thread_active.store(false, Ordering::Release);
        });
        Ok(Self {
            child,
            tree,
            credentials,
            stop,
            revision,
            active,
            debug_host,
            worker: Some(worker),
            reader: Some(reader),
            stderr_reader,
            #[cfg(test)]
            target: _ready,
        })
    }
    pub(super) fn running(&mut self) -> bool {
        self.active.load(std::sync::atomic::Ordering::Acquire)
            && matches!(self.tree.poll(&mut self.child), Ok(None))
    }
    pub(super) fn stop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < until {
            if matches!(self.tree.poll(&mut self.child), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.tree.force(&mut self.child);
        let _ = self.child.wait();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
        self.credentials.take();
    }
}
impl Drop for RemoteRelay {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An owned PHP preview process serving a project through host loopback.
pub struct PreviewServer {
    pub root: PathBuf,
    pub port: u16,
    state: PathBuf,
    revision: u64,
    child: Option<Child>,
    tree: Option<crate::process_tree::ProcessTree>,
    runtime_key: String,
    reload: bool,
    local_state: bool,
    relay: Option<RemoteRelay>,
    /// Exact one-shot container to stop before tearing down its Docker CLI.
    container: Option<(PathBuf, String)>,
}

/// [`Path::canonicalize`] in the ordinary spelling: Windows' verbatim `\\?\C:\x` is not
/// accepted as a process working directory and differs from editor paths.
fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize()
        .map(rustphp_core::vfs::without_verbatim_prefix)
}
fn local_runtime_key(php: &Path, options: &[String]) -> String {
    serde_json::json!({"php": php, "options": options}).to_string()
}
fn remote_runtime_key(interpreter: &PhpInterpreter) -> String {
    serde_json::to_string(interpreter).expect("PHP interpreter serializes")
}

impl PreviewServer {
    /// Starts the server for `root` with `php` (and its `-c`/`-d` options),
    /// keeping its router and revision in `state` (removed on drop).
    pub fn start(
        php: &Path,
        options: &[String],
        root: &Path,
        state: &Path,
        reload: bool,
    ) -> Result<Self, String> {
        Self::start_with(root, state, reload, |port, root, state| {
            let mut command = Command::new(php);
            command
                .args(options)
                .arg("-S")
                .arg(format!("127.0.0.1:{port}"))
                .arg("-t")
                .arg(root)
                .arg(state.join("router.php"))
                .current_dir(root);
            Ok((command, None))
        })
        .map(|mut server| {
            server.runtime_key = local_runtime_key(php, options);
            server
        })
    }

    /// Preview with the selected remote interpreter. One-shot containers publish
    /// only host loopback; persistent targets use an owned stdio relay and a
    /// private target-side guardian, without exposing a new remote network port.
    /// Source files must already exist at the configured mapped target root.
    pub fn start_remote(
        interpreter: &PhpInterpreter,
        root: &Path,
        state: &Path,
        reload: bool,
    ) -> Result<Self, String> {
        Self::start_remote_with_askpass_helper(interpreter, root, state, reload, None)
    }

    /// [`Self::start_remote`] with an explicit SSH password helper in place of
    /// the IDE executable (embedders and protocol fixtures).
    pub fn start_remote_with_askpass_helper(
        interpreter: &PhpInterpreter,
        root: &Path,
        state: &Path,
        reload: bool,
        askpass_helper: Option<&Path>,
    ) -> Result<Self, String> {
        if !interpreter.target.is_remote() {
            return Err("Select a remote PHP interpreter for remote preview".into());
        }
        if !match &interpreter.target {
            PhpTarget::Docker(_) => true,
            PhpTarget::Compose(compose) => compose.mode == ComposeMode::Run,
            _ => false,
        } {
            let root = canonical(root).map_err(|e| e.to_string())?;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let line = relayed_command(interpreter, &root, reload)?;
            let relay = RemoteRelay::start_owned(line, listener, None, None, askpass_helper)?;
            return Ok(Self {
                root,
                port,
                state: state.to_path_buf(),
                revision: 1,
                child: None,
                tree: None,
                runtime_key: remote_runtime_key(interpreter),
                reload,
                local_state: false,
                relay: Some(relay),
                container: None,
            });
        }
        Self::start_with(root, state, reload, |port, root, state| {
            let line = remote_command(interpreter, root, state, port, reload)?;
            let mut command = Command::new(&line.program);
            command.args(&line.args);
            if let Some(cwd) = line.cwd {
                command.current_dir(cwd);
            }
            command.envs(line.env);
            Ok((
                command,
                Some((
                    line.program,
                    format!("rustphp-preview-{}-{port}", std::process::id()),
                )),
            ))
        })
        .map(|mut server| {
            server.runtime_key = remote_runtime_key(interpreter);
            server
        })
    }

    pub fn uses_runtime(&self, runtime: &super::PhpRuntime, reload: bool) -> bool {
        let key = match runtime {
            super::PhpRuntime::Interpreter(interpreter) if interpreter.target.is_remote() => {
                remote_runtime_key(interpreter)
            }
            runtime => match super::local_php(runtime) {
                Some((php, options)) => local_runtime_key(&php, &options),
                None => return false,
            },
        };
        self.runtime_key == key && self.reload == reload
    }

    fn start_with(
        root: &Path,
        state: &Path,
        reload: bool,
        build: impl FnOnce(u16, &Path, &Path) -> Result<(Command, Option<(PathBuf, String)>), String>,
    ) -> Result<Self, String> {
        let root = canonical(root).map_err(|error| error.to_string())?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map_err(|error| error.to_string())?
            .port();
        let (mut command, container) = build(port, &root, state)?;
        std::fs::create_dir_all(state).map_err(|error| error.to_string())?;
        let write_state = std::fs::write(state.join("router.php"), ROUTER)
            .and_then(|()| std::fs::write(state.join("revision"), "1"));
        if let Err(error) = write_state {
            let _ = std::fs::remove_dir_all(state);
            return Err(error.to_string());
        }
        crate::process_tree::ProcessTree::prepare(&mut command);
        let child = command
            .env("RUSTPHP_PREVIEW_STATE", state)
            .env("RUSTPHP_PREVIEW_RELOAD", if reload { "1" } else { "0" })
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_dir_all(state);
                return Err(format!("Cannot start the PHP preview: {error}"));
            }
        };
        let tree = match crate::process_tree::ProcessTree::new(&mut child) {
            Ok(tree) => tree,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_dir_all(state);
                return Err("Cannot own the PHP preview process".into());
            }
        };
        let mut server = Self {
            root,
            port,
            state: state.to_path_buf(),
            revision: 1,
            child: Some(child),
            tree: Some(tree),
            runtime_key: String::new(),
            reload,
            local_state: true,
            relay: None,
            container,
        };
        if !super::wait_until_listening("127.0.0.1", port, Duration::from_secs(10)) {
            server.stop();
            return Err("The PHP built-in server did not start".into());
        }
        Ok(server)
    }

    pub fn running(&mut self) -> bool {
        if let Some(relay) = &mut self.relay {
            return relay.running();
        }
        self.child.as_mut().is_some_and(|child| {
            self.tree
                .as_ref()
                .is_some_and(|tree| matches!(tree.poll(child), Ok(None)))
        })
    }

    /// The URL of `path` (a file under the root).
    pub fn url(&self, path: &Path) -> Result<String, String> {
        let path = canonical(path).map_err(|error| error.to_string())?;
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| format!("{} is outside the served root", path.display()))?;
        let mut url = format!("http://127.0.0.1:{}", self.port);
        for part in relative.components() {
            url.push('/');
            url.push_str(&encode(&part.as_os_str().to_string_lossy()));
        }
        if relative.as_os_str().is_empty() {
            url.push('/');
        }
        Ok(url)
    }

    /// A file was saved: pages under the root reload.
    pub fn note_saved(&mut self, path: &Path) {
        let path = canonical(path).unwrap_or_else(|_| path.to_path_buf());
        if path.starts_with(&self.root) {
            self.revision += 1;
            if let Some(relay) = &self.relay {
                relay
                    .revision
                    .store(self.revision, std::sync::atomic::Ordering::Release);
            } else {
                let _ = std::fs::write(self.state.join("revision"), self.revision.to_string());
            }
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn stop(&mut self) {
        if let Some((docker, name)) = self.container.take() {
            let mut command = Command::new(docker);
            command
                .args(["stop", "--time", "1", name.as_str()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            crate::process_tree::ProcessTree::prepare(&mut command);
            if let Ok(mut child) = command.spawn() {
                if let Ok(tree) = crate::process_tree::ProcessTree::new(&mut child) {
                    // Normal exit is prompt; the margin covers loaded hosts.
                    let until = std::time::Instant::now() + Duration::from_secs(5);
                    while std::time::Instant::now() < until
                        && matches!(tree.poll(&mut child), Ok(None))
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    tree.force(&mut child);
                } else {
                    let _ = child.kill();
                }
                let _ = child.wait();
            }
        }
        if let Some(mut relay) = self.relay.take() {
            relay.stop();
        }
        if let Some(mut child) = self.child.take() {
            if let Some(tree) = self.tree.take() {
                tree.force(&mut child);
            } else {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

impl Drop for PreviewServer {
    fn drop(&mut self) {
        self.stop();
        if self.local_state {
            let _ = std::fs::remove_dir_all(&self.state);
        }
    }
}

fn encode(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::php::{ComposeTarget, DockerTarget, PathMapping};

    #[test]
    fn docker_preview_publishes_only_host_loopback_and_mounts_read_only_state() {
        let root = Path::new("/project/php");
        let state = Path::new("/state/preview");
        let interpreter = PhpInterpreter::remote(
            "Docker PHP",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        let line = remote_command(&interpreter, root, state, 43123, true).unwrap();
        assert_eq!(line.program, Path::new("docker"));
        assert!(line
            .args
            .windows(2)
            .any(|part| part == ["-p", "127.0.0.1:43123:43123"]));
        assert!(line.args.iter().any(|arg| arg == "/opt/project"));
        assert!(line.args.windows(2).any(|part| part[0] == "--name"
            && part[1].starts_with("rustphp-preview-")
            && part[1].ends_with("-43123")));
        assert!(line.args.windows(2).any(|part| part[0] == "-v"
            && part[1].starts_with("/state/preview:/tmp/rustphp-preview-")
            && part[1].ends_with("-43123:ro")));
        assert!(line
            .args
            .windows(2)
            .any(|part| part == ["-e", "RUSTPHP_PREVIEW_RELOAD=1"]));
        assert!(line
            .args
            .last()
            .is_some_and(|arg| arg.ends_with("-43123/router.php")));
    }

    #[test]
    fn publisher_rejects_public_or_host_network_options_before_adding_loopback_mapping() {
        let root = Path::new("/project/php");
        let state = Path::new("/state/preview");
        for option in [
            "-P",
            "--publish 0.0.0.0:43123:43123",
            "--network host",
            "--net=host",
        ] {
            let interpreter = PhpInterpreter::remote(
                "Docker PHP",
                PhpTarget::Docker(DockerTarget {
                    image: "php:8.3-cli".into(),
                    run_options: option.into(),
                    ..Default::default()
                }),
                "php",
            );
            assert!(
                remote_command(&interpreter, root, state, 43123, true).is_err(),
                "{option}"
            );
        }
    }

    #[test]
    fn compose_run_publishes_preview_and_exec_uses_stdio_relay() {
        let root = Path::new("/project/php");
        let state = Path::new("/state/preview");
        let mut interpreter = PhpInterpreter::remote(
            "Compose PHP",
            PhpTarget::Compose(ComposeTarget {
                service: "web".into(),
                mode: ComposeMode::Run,
                ..Default::default()
            }),
            "php",
        );
        interpreter
            .path_mappings
            .push(PathMapping::new(root, "/srv/php"));
        let line = remote_command(&interpreter, root, state, 43123, false).unwrap();
        assert_eq!(line.args[0], "compose");
        assert!(line
            .args
            .windows(2)
            .any(|part| part == ["-p", "127.0.0.1:43123:43123"]));
        assert!(line
            .args
            .windows(2)
            .any(|part| part == ["-e", "RUSTPHP_PREVIEW_RELOAD=0"]));
        assert!(line.args.windows(2).any(|part| part == ["--", "web"]));
        assert!(line.args.iter().any(|arg| arg == "/srv/php"));
        interpreter.target = PhpTarget::Compose(ComposeTarget {
            service: "web".into(),
            mode: ComposeMode::Exec,
            ..Default::default()
        });
        assert!(remote_command(&interpreter, root, state, 43123, false)
            .unwrap_err()
            .contains("Exec cannot publish a port"));
        let relay = relayed_command(&interpreter, root, false).unwrap();
        assert!(relay.args.iter().any(|arg| arg == "exec"));
        assert!(!relay.args.iter().any(|arg| arg == "--publish"));
    }

    #[test]
    fn all_persistent_remote_targets_use_selected_interpreter_stdio_and_private_loopback_guardian()
    {
        use rustphp_project::php::{SshAuth, SshTarget, VagrantTarget, WslTarget};
        let root: &Path = &crate::test_paths::abs("/project/app");
        for target in [
            PhpTarget::Compose(ComposeTarget {
                service: "web".into(),
                mode: ComposeMode::Exec,
                ..Default::default()
            }),
            PhpTarget::Ssh(SshTarget {
                host: "preview.invalid".into(),
                user: "dev".into(),
                auth: SshAuth::Password,
                ..Default::default()
            }),
            PhpTarget::Wsl(WslTarget {
                distribution: "SelectedDistro".into(),
                ..Default::default()
            }),
            PhpTarget::Vagrant(VagrantTarget {
                vagrantfile_dir: root.into(),
                machine: Some("selected".into()),
                ..Default::default()
            }),
        ] {
            let mut interpreter =
                PhpInterpreter::remote("selected", target.clone(), "/usr/bin/php");
            interpreter
                .path_mappings
                .push(PathMapping::new(root, "/srv/selected app"));
            let line = relayed_command(&interpreter, root, true).unwrap();
            assert!(!line
                .args
                .iter()
                .any(|a| a == "--publish" || a == "--publish-all" || a == "-L"));
            match target {
                PhpTarget::Compose(_) => {
                    assert_eq!(line.program, Path::new("docker"));
                    assert!(line.args.iter().any(|a| a == "exec"));
                    assert!(line.args.iter().any(|a| a == "/usr/bin/php"));
                }
                PhpTarget::Ssh(_) => {
                    assert_eq!(line.program, Path::new("ssh"));
                    assert!(line.password_key.is_some());
                    assert!(line.args.iter().any(|a| a == "dev@preview.invalid"));
                }
                PhpTarget::Wsl(_) => {
                    assert_eq!(line.program, Path::new("wsl.exe"));
                    assert!(line.args.iter().any(|a| a == "SelectedDistro"));
                }
                PhpTarget::Vagrant(_) => {
                    assert_eq!(line.program, Path::new("vagrant"));
                    assert!(line.args.iter().any(|a| a == "selected"));
                }
                _ => unreachable!(),
            }
            assert!(line.args.iter().any(|a| a.contains("/srv/selected app")));
            assert!(line.args.iter().any(|a| a.contains("127.0.0.1")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn fake_transport_preserves_binary_http_and_revision_then_retires_owned_child() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("transport");
        let response = b"HTTP/1.1 201 Created\r\nContent-Type: application/octet-stream\r\nX-Preview: preserved\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\0\xffAB";
        let line = CommandLine {
            program: "/bin/sh".into(),
            args: vec![concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/php-preview/fake-transport.sh"
            )
            .into()],
            cwd: Some(dir.path().into()),
            env: vec![
                ("PREVIEW_LOG".into(), log.to_string_lossy().into_owned()),
                ("PREVIEW_HTTP_HEX".into(), wire_hex(response)),
            ],
            password_key: None,
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut relay = RemoteRelay::start(line, listener).unwrap();
        relay
            .revision
            .store(7, std::sync::atomic::Ordering::Release);
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .write_all(b"GET /binary.php HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut actual = Vec::new();
        socket.read_to_end(&mut actual).unwrap();
        assert_eq!(actual, response);
        let mut malformed = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        malformed.write_all(b"POST /binary.php HTTP/1.1\r\nHost: localhost\r\nContent-Length: 18446744073709551615\r\n\r\n").unwrap();
        let mut rejected = String::new();
        malformed.read_to_string(&mut rejected).unwrap();
        assert!(rejected.starts_with("HTTP/1.1 400"), "{rejected}");
        assert_eq!(fixture_http(port, "/binary.php"), response);
        assert!(std::fs::read_to_string(&log)
            .unwrap()
            .contains("\"revision\":7"));
        let pid: i32 = std::fs::read_to_string(log.with_extension("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        relay.stop();
        assert!(log.with_extension("stopped").is_file());
        assert!(!relay.running());
        assert_ne!(
            unsafe { libc::kill(pid, 0) },
            0,
            "owned fake child survived shutdown"
        );
    }

    fn local_supervisor_line(
        php: &Path,
        root: &Path,
        temporary: &Path,
        child_php: &Path,
    ) -> CommandLine {
        let prefix = vec![
            php.to_string_lossy().into_owned(),
            "-d".into(),
            format!("sys_temp_dir={}", temporary.display()),
        ];
        let config = serde_json::json!({"root":root,"reload":true,"php":prefix,"server_php":[child_php],"router":ROUTER,"guard":REMOTE_GUARD});
        CommandLine {
            program: php.into(),
            args: vec![
                "-d".into(),
                format!("sys_temp_dir={}", temporary.display()),
                "-r".into(),
                REMOTE_SUPERVISOR.into(),
                "--".into(),
                config.to_string(),
            ],
            cwd: Some(root.into()),
            env: vec![],
            password_key: None,
        }
    }

    fn local_bootstrap_fixture() -> Option<(PathBuf, tempfile::TempDir, PathBuf, PathBuf)> {
        let php = match which::which("php") {
            Ok(php) => php,
            Err(_) => {
                eprintln!("local PHP is unavailable; target bootstrap fixture skipped");
                return None;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let temporary = dir.path().join("state");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&temporary).unwrap();
        std::fs::write(
            root.join("index.php"),
            "<html><body><?= 6 * 7 ?></body></html>",
        )
        .unwrap();
        std::fs::write(root.join("binary.php"), "<?php header('Content-Type: application/octet-stream'); header('X-Test: kept'); echo hex2bin('00ff4142');").unwrap();
        std::fs::write(root.join("length.php"), "<?php $html = '<html><body>length</body></html>'; header('Content-Length: ' . strlen($html)); echo $html;").unwrap();
        Some((php, dir, root, temporary))
    }

    #[cfg(unix)]
    fn fixture_http(port: u16, path: &str) -> Vec<u8> {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        response
    }

    // The target supervisor needs POSIX PHP (`posix_setsid`/`posix_getppid`): remote
    // preview targets are Unix hosts and containers, so a local Windows PHP cannot stand in.
    #[cfg(unix)]
    #[test]
    fn target_bootstrap_injects_html_preserves_binary_revisions_and_removes_state_on_stop() {
        let Some((php, _dir, root, temporary)) = local_bootstrap_fixture() else {
            return;
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host_port = listener.local_addr().unwrap().port();
        let mut relay = RemoteRelay::start(
            local_supervisor_line(&php, &root, &temporary, &php),
            listener,
        )
        .unwrap();
        let state = PathBuf::from(relay.target["state"].as_str().unwrap());
        let target_port = relay.target["port"].as_u64().unwrap() as u16;
        let response = String::from_utf8(fixture_http(host_port, "/index.php")).unwrap();
        assert!(response.contains("<body>42<script>"), "{response}");
        let length_response = String::from_utf8(fixture_http(host_port, "/length.php")).unwrap();
        let (headers, body) = length_response.split_once("\r\n\r\n").unwrap();
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap()
            .parse::<usize>()
            .unwrap();
        assert_eq!(
            length,
            body.len(),
            "injected HTML must update its declared length"
        );
        assert!(body.contains("<script>"));
        let binary = fixture_http(host_port, "/binary.php");
        assert!(binary
            .windows(b"X-Test: kept".len())
            .any(|w| w == b"X-Test: kept"));
        assert!(binary.ends_with(b"\0\xffAB"), "{binary:?}");
        relay
            .revision
            .store(9, std::sync::atomic::Ordering::Release);
        assert!(fixture_http(host_port, "/_rustphp/revision").ends_with(b"9"));
        // A PHP file outside the root must never be included by encoded traversal.
        std::fs::write(
            root.parent().unwrap().join("secret.php"),
            "<?php echo 'outside-secret';",
        )
        .unwrap();
        let traversal = fixture_http(host_port, "/%2e%2e/secret.php");
        assert!(!String::from_utf8_lossy(&traversal).contains("outside-secret"));
        relay.stop();
        assert!(
            !state.exists(),
            "target private state survived stop: {}",
            state.display()
        );
        assert!(std::net::TcpStream::connect(("127.0.0.1", target_port)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn guardian_retires_server_after_abrupt_supervisor_death() {
        let Some((php, _dir, root, temporary)) = local_bootstrap_fixture() else {
            return;
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut relay = RemoteRelay::start(
            local_supervisor_line(&php, &root, &temporary, &php),
            listener,
        )
        .unwrap();
        let state = PathBuf::from(relay.target["state"].as_str().unwrap());
        let target_port = relay.target["port"].as_u64().unwrap() as u16;
        // Kill only the supervisor, leaving the independent guardian alive.
        relay.child.kill().unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(4);
        while state.exists() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !state.exists(),
            "guardian failed to clean after transport/supervisor loss"
        );
        assert!(std::net::TcpStream::connect(("127.0.0.1", target_port)).is_err());
        relay.stop();
    }

    #[test]
    fn failed_target_startup_cleans_private_state_and_never_leaves_listener() {
        let Some((php, _dir, root, temporary)) = local_bootstrap_fixture() else {
            return;
        };
        for guardian_failure in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let socket = listener_socket_identity(&listener);
            let mut line =
                local_supervisor_line(&php, &root, &temporary, Path::new("/missing-preview-php"));
            if guardian_failure {
                let mut config: serde_json::Value =
                    serde_json::from_str(line.args.last().unwrap()).unwrap();
                config["php"][0] = serde_json::json!("/missing-preview-guardian-php");
                *line.args.last_mut().unwrap() = config.to_string();
            }
            let result = RemoteRelay::start(line, listener);
            assert!(result.is_err());
            // The detached target guardian may still be finishing its own
            // cleanup after the supervisor has replied; allow a bounded grace.
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::fs::read_dir(&temporary).unwrap().next().is_some()
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                std::fs::read_dir(&temporary).unwrap().next().is_none(),
                "failed startup leaked target state (guardian failure: {guardian_failure})"
            );
            // Identify the exact socket rather than probing its port: another
            // process may legitimately bind the freed port under load.
            assert_listener_socket_closed(socket);
        }
    }

    /// The kernel identity of a listening socket: its sockfs inode on Linux,
    /// otherwise its port (best effort where /proc is unavailable).
    #[cfg(target_os = "linux")]
    fn listener_socket_identity(listener: &std::net::TcpListener) -> u64 {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(format!("/proc/self/fd/{}", listener.as_raw_fd()))
            .unwrap()
            .ino()
    }

    #[cfg(not(target_os = "linux"))]
    fn listener_socket_identity(listener: &std::net::TcpListener) -> u64 {
        u64::from(listener.local_addr().unwrap().port())
    }

    /// No descriptor in this process refers to the socket and the kernel no
    /// longer lists it (a listener inherited by any process would remain).
    #[cfg(target_os = "linux")]
    fn assert_listener_socket_closed(inode: u64) {
        let link = format!("socket:[{inode}]");
        for entry in std::fs::read_dir("/proc/self/fd").unwrap().flatten() {
            if let Ok(target) = std::fs::read_link(entry.path()) {
                assert_ne!(target.to_string_lossy(), link, "relay kept the listener");
            }
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let table = std::fs::read_to_string("/proc/net/tcp").unwrap();
            let listed = table
                .lines()
                .skip(1)
                .any(|row| row.split_whitespace().nth(9) == Some(inode.to_string().as_str()));
            if !listed {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "listener socket {inode} is still open"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn assert_listener_socket_closed(port: u64) {
        assert!(std::net::TcpStream::connect(("127.0.0.1", port as u16)).is_err());
    }
}
