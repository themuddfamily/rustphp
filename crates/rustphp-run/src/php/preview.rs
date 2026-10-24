//! "Open in browser" for PHP files (roadmap §6 PHP preview in browser): the
//! project is served by the PHP built-in web server on loopback through a
//! generated router that injects a live-reload script into HTML responses.
//! Saving a file under the root bumps the revision the pages poll.
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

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

/// An owned `php -S 127.0.0.1:<port>` serving a project root.
pub struct PreviewServer {
    pub root: PathBuf,
    pub port: u16,
    state: PathBuf,
    revision: u64,
    child: Child,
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
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        std::fs::create_dir_all(state).map_err(|error| error.to_string())?;
        let router = state.join("router.php");
        std::fs::write(&router, ROUTER).map_err(|error| error.to_string())?;
        std::fs::write(state.join("revision"), "1").map_err(|error| error.to_string())?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map_err(|error| error.to_string())?
            .port();
        let child = Command::new(php)
            .args(options)
            .arg("-S")
            .arg(format!("127.0.0.1:{port}"))
            .arg("-t")
            .arg(&root)
            .arg(&router)
            .current_dir(&root)
            .env("RUSTPHP_PREVIEW_STATE", state)
            .env("RUSTPHP_PREVIEW_RELOAD", if reload { "1" } else { "0" })
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Cannot start {}: {error}", php.display()))?;
        let mut server = Self {
            root,
            port,
            state: state.to_path_buf(),
            revision: 1,
            child,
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
