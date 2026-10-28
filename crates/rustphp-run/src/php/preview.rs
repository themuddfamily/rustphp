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
$file = $_SERVER['DOCUMENT_ROOT'] . rawurldecode($uri);
if (is_dir($file)) { $file = rtrim($file, '/') . '/index.php'; }
if (!is_file($file) || !preg_match('/\.(php|phtml)$/i', $file)) { return false; }
if (getenv('RUSTPHP_PREVIEW_RELOAD') === '1') {
    ob_start(function ($html) use ($revision) {
        foreach (headers_list() as $header) {
            if (stripos($header, 'content-type:') === 0 && stripos($header, 'text/html') === false) {
                return $html;
            }
        }
        $script = '<script>(()=>{let r=' . json_encode($revision) . ';setInterval(async()=>{try{const s=await fetch("/_rustphp/revision",{cache:"no-store"});const n=(await s.text()).trim();if(n!==r){r=n;location.reload()}}catch(_){}},500)})();</script>';
        $at = strripos($html, '</body>');
        return $at === false ? $html . $script : substr_replace($html, $script, $at, 0);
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
/// cannot add a port to an already running service, so it is not a preview target.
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

/// An owned PHP preview process serving a project through host loopback.
pub struct PreviewServer {
    pub root: PathBuf,
    pub port: u16,
    state: PathBuf,
    revision: u64,
    child: Child,
    /// Exact one-shot container to stop before tearing down its Docker CLI.
    container: Option<(PathBuf, String)>,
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
    }

    /// Run a Docker or Compose Run interpreter in an owned container, with a
    /// host-loopback-only published port and a read-only router/state mount.
    pub fn start_remote(
        interpreter: &PhpInterpreter,
        root: &Path,
        state: &Path,
        reload: bool,
    ) -> Result<Self, String> {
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
    }

    fn start_with(
        root: &Path,
        state: &Path,
        reload: bool,
        build: impl FnOnce(u16, &Path, &Path) -> Result<(Command, Option<(PathBuf, String)>), String>,
    ) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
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
        let child = command
            .env("RUSTPHP_PREVIEW_STATE", state)
            .env("RUSTPHP_PREVIEW_RELOAD", if reload { "1" } else { "0" })
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let child = match child {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_dir_all(state);
                return Err(format!("Cannot start the PHP preview: {error}"));
            }
        };
        let mut server = Self {
            root,
            port,
            state: state.to_path_buf(),
            revision: 1,
            child,
            container,
        };
        if !super::wait_until_listening("127.0.0.1", port, Duration::from_secs(10)) {
            server.stop();
            return Err("The PHP built-in server did not start".into());
        }
        Ok(server)
    }

    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// The URL of `path` (a file under the root).
    pub fn url(&self, path: &Path) -> Result<String, String> {
        let path = path.canonicalize().map_err(|error| error.to_string())?;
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
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if path.starts_with(&self.root) {
            self.revision += 1;
            let _ = std::fs::write(self.state.join("revision"), self.revision.to_string());
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn stop(&mut self) {
        if let Some((docker, name)) = self.container.take() {
            let _ = Command::new(docker)
                .args(["stop", "--time", "1", name.as_str()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for PreviewServer {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.state);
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
    fn compose_run_publishes_preview_but_exec_cannot() {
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
    }
}
