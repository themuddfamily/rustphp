//! Single-instance support for the launcher (roadmap §8 "Command-line launcher").
//!
//! The first IDE process for a configuration directory holds an exclusive lock on
//! `<config>/instance.lock` for as long as it runs (`flock` on Unix, an unshared
//! handle on Windows; the OS drops it when the process ends, even after a crash)
//! and listens on a localhost TCP port. The port and a random token are published
//! in `<config>/instance.json`, readable by the user only.
//!
//! A later `rustpy` invocation that finds the lock taken reads that file,
//! connects and sends one JSON line ([`Request`]); the IDE opens the files and
//! answers with one JSON line ([`Response::Ok`]). For `--wait` the connection stays
//! open until the IDE sends [`Response::Closed`] (or exits).
//!
//! A crash leaves `instance.json` behind, but the lock is free again, so the next
//! IDE takes it and rewrites the file; until then a client that reads the stale
//! file cannot connect (or is rejected by an unrelated program on the reused
//! port) and retries until its timeout.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::args::OpenTarget;

pub const LOCK_FILE: &str = "instance.lock";
pub const INFO_FILE: &str = "instance.json";
/// Version of the request/response lines.
pub const PROTOCOL: u32 = 1;
/// Longest request line accepted.
const MAX_REQUEST: u64 = 1 << 20;
/// How long the server waits for the IDE to handle a request.
const UI_TIMEOUT: Duration = Duration::from_secs(30);

/// What `instance.json` holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceInfo {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    #[serde(default)]
    pub version: String,
}

/// One request line from a launcher to the running IDE.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub protocol: u32,
    pub token: String,
    /// Absolute paths (the IDE's working directory is not the launcher's).
    pub targets: Vec<OpenTarget>,
    #[serde(default)]
    pub wait: bool,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub expected_window: Option<crate::window_registry::ExpectedWindow>,
}

/// One response line from the IDE.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    /// The request was handled; `opened` lists the files and folders opened.
    Ok {
        opened: Vec<PathBuf>,
    },
    /// `--wait`: every opened file's tab (or folder's project) is closed now.
    Closed,
    Error {
        message: String,
    },
}

fn lock_path(config_dir: &Path) -> PathBuf {
    config_dir.join(LOCK_FILE)
}

fn info_path(config_dir: &Path) -> PathBuf {
    config_dir.join(INFO_FILE)
}

/// Owns a successfully acquired lease; failed contenders never construct this guard.
/// Deliberately non-cloneable: one owner releases this open file description.
#[derive(Debug)]
pub(crate) struct FileLease {
    _file: File,
}

#[cfg(unix)]
impl Drop for FileLease {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        // Closing alone does not release flock while a forked child still holds
        // the same open file description. Unlock that description before close.
        // SAFETY: this guard owns the live descriptor until Drop returns.
        let _ = unsafe { libc::flock(self._file.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// The lock of the IDE instance for a configuration directory, held until dropped.
#[derive(Debug)]
pub struct InstanceLock {
    _file: FileLease,
    config_dir: PathBuf,
}

impl InstanceLock {
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }
}

/// The state of the instance lock of a configuration directory.
#[derive(Debug)]
pub enum Probe {
    /// No IDE runs for the directory; the caller holds the lock now.
    Free(InstanceLock),
    /// Another process holds the lock: an IDE runs (or is starting).
    Running,
}

/// Tries to take the instance lock of `config_dir` (created if needed).
pub fn probe(config_dir: &Path) -> io::Result<Probe> {
    std::fs::create_dir_all(config_dir)?;
    Ok(match try_lock_file(&lock_path(config_dir))? {
        Some(file) => Probe::Free(InstanceLock {
            _file: file,
            config_dir: config_dir.to_path_buf(),
        }),
        None => Probe::Running,
    })
}

pub(crate) fn try_lock_file(path: &Path) -> io::Result<Option<FileLease>> {
    lock_file(path, true)
}
/// Discovery never creates a lease on behalf of a starting window.
pub(crate) fn try_existing_lock_file(path: &Path) -> io::Result<Option<FileLease>> {
    lock_file(path, false)
}

#[cfg(unix)]
fn lock_file(path: &Path, create: bool) -> io::Result<Option<FileLease>> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "instance lease must be a regular file",
        ));
    }
    // SAFETY: `flock` only reads the descriptor, which `file` keeps open.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(Some(FileLease { _file: file }));
    }
    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(err)
    }
}

#[cfg(windows)]
fn lock_file(path: &Path, create: bool) -> io::Result<Option<FileLease>> {
    use std::os::windows::fs::OpenOptionsExt;
    // An unshared handle: other opens fail until this process closes it or ends.
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .share_mode(0)
        .open(path)
    {
        Ok(file) => Ok(Some(FileLease { _file: file })),
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        Err(e) if matches!(e.raw_os_error(), Some(32) | Some(33)) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(not(any(unix, windows)))]
fn lock_file(path: &Path, create: bool) -> io::Result<Option<FileLease>> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)
        .map(|file| Some(FileLease { _file: file }))
}

/// A new random token (64 hex digits).
pub(crate) fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(format!("no random numbers: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Compares secrets without stopping at the first difference.
pub(crate) fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Writes `instance.json` (owner-only on Unix) through a temporary file.
fn write_info(config_dir: &Path, info: &InstanceInfo) -> io::Result<()> {
    let path = info_path(config_dir);
    let tmp = config_dir.join(format!("{INFO_FILE}.{}.tmp", new_token()?));
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(
            serde_json::to_string(info)
                .map_err(io::Error::other)?
                .as_bytes(),
        )?;
        f.sync_all().ok();
    }
    crate::window_registry::replace_file(&tmp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Reads `instance.json` of `config_dir`.
pub fn read_info(config_dir: &Path) -> io::Result<InstanceInfo> {
    let bytes = std::fs::read(info_path(config_dir))?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// A request received by the running IDE. Answer it with [`Incoming::accept`]
/// (or drop it to refuse it).
#[derive(Debug)]
pub struct Incoming {
    pub targets: Vec<OpenTarget>,
    pub wait: bool,
    pub cwd: Option<PathBuf>,
    /// Routed request precondition; validate again at the UI consumption boundary.
    pub expected_project: Option<PathBuf>,
    reply: mpsc::Sender<Vec<PathBuf>>,
    closed: Option<mpsc::Sender<()>>,
}

impl Incoming {
    /// Reports what was opened. For a `--wait` request the returned handle must
    /// be finished once those files' tabs are closed.
    pub fn accept(self, opened: Vec<PathBuf>) -> Option<WaitHandle> {
        let _ = self.reply.send(opened);
        self.closed.map(|tx| WaitHandle { tx })
    }
}

/// A launcher waiting (`--wait`) for its files to be closed.
#[derive(Debug)]
pub struct WaitHandle {
    tx: mpsc::Sender<()>,
}

impl WaitHandle {
    /// Tells the launcher that the files are closed; it then exits.
    pub fn finish(self) {
        let _ = self.tx.send(());
    }
}

type Waker = Arc<Mutex<Option<Box<dyn Fn() + Send>>>>;

/// The listening side, owned by the IDE that holds the instance lock.
pub struct Server {
    rx: mpsc::Receiver<Incoming>,
    waker: Waker,
    port: u16,
    token: String,
    shutdown: Arc<AtomicBool>,
    config_dir: PathBuf,
    _lock: Option<InstanceLock>,
    registration: Arc<Mutex<crate::window_registry::Registration>>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("port", &self.port)
            .field("config_dir", &self.config_dir)
            .finish()
    }
}

impl Server {
    /// Listens on a free localhost port and publishes it with a new token in
    /// `instance.json`. The lock is released again when this fails.
    pub fn start(lock: InstanceLock) -> io::Result<Server> {
        Self::start_window(lock.config_dir.clone(), Some(lock))
    }

    /// Every secondary window owns an endpoint and OS liveness lease too.
    pub fn start_secondary(config_dir: &Path) -> io::Result<Server> {
        Self::start_window(config_dir.to_path_buf(), None)
    }
    fn start_window(config_dir: PathBuf, lock: Option<InstanceLock>) -> io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let token = new_token()?;
        let info = InstanceInfo {
            pid: std::process::id(),
            port,
            token: token.clone(),
            version: crate::help::VERSION.to_string(),
        };
        let registration = Arc::new(Mutex::new(crate::window_registry::Registration::create(
            &config_dir,
            info.clone(),
        )?));
        if lock.is_some() {
            write_info(&config_dir, &info)?;
        }
        let (tx, rx) = mpsc::channel();
        let waker: Waker = Arc::new(Mutex::new(None));
        let shutdown = Arc::new(AtomicBool::new(false));
        {
            let registration = registration.clone();
            let (token, waker, shutdown) = (token.clone(), waker.clone(), shutdown.clone());
            std::thread::Builder::new()
                .name("rustpy-ipc".into())
                .spawn(move || accept_loop(listener, token, tx, waker, shutdown, registration))?;
        }
        log::info!(
            "single instance: listening on 127.0.0.1:{port} for {}",
            config_dir.display()
        );
        Ok(Server {
            rx,
            waker,
            port,
            token,
            shutdown,
            config_dir,
            _lock: lock,
            registration,
        })
    }

    pub fn set_project(&self, project: Option<&Path>) -> io::Result<()> {
        self.registration
            .lock()
            .map_err(|_| io::Error::other("window registry poisoned"))?
            .set_project(project)
    }
    pub fn window_id(&self) -> String {
        self.registration
            .lock()
            .expect("window registry poisoned")
            .info
            .id
            .clone()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Called (from the listener thread) after each request is queued, so an
    /// idle UI wakes up and handles it.
    pub fn set_waker(&self, wake: impl Fn() + Send + 'static) {
        if let Ok(mut w) = self.waker.lock() {
            *w = Some(Box::new(wake));
        }
    }

    /// The next queued request, if any.
    pub fn try_recv(&self) -> Option<Incoming> {
        self.rx.try_recv().ok()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<Incoming> {
        self.rx.recv_timeout(timeout).ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(registration) = self.registration.lock() {
            registration.unregister();
        }
        self.shutdown.store(true, Ordering::SeqCst);
        // Wake the accept loop so its thread ends.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)),
            Duration::from_millis(200),
        );
        // Remove instance.json unless another instance has replaced it.
        if self._lock.is_some()
            && read_info(&self.config_dir)
                .is_ok_and(|i| i.port == self.port && i.token == self.token)
        {
            let _ = std::fs::remove_file(info_path(&self.config_dir));
        }
    }
}

fn accept_loop(
    listener: TcpListener,
    token: String,
    tx: mpsc::Sender<Incoming>,
    waker: Waker,
    shutdown: Arc<AtomicBool>,
    registration: Arc<Mutex<crate::window_registry::Registration>>,
) {
    for stream in listener.incoming() {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else { continue };
        let registration = registration.clone();
        let (token, tx, waker) = (token.clone(), tx.clone(), waker.clone());
        let spawned = std::thread::Builder::new()
            .name("rustpy-ipc-client".into())
            .spawn(move || {
                if let Err(e) = serve(stream, &token, &tx, &waker, &registration) {
                    log::debug!("single instance: request failed: {e}");
                }
            });
        if let Err(e) = spawned {
            log::warn!("single instance: cannot serve a request: {e}");
        }
    }
}

fn write_line(stream: &mut TcpStream, response: &Response) -> io::Result<()> {
    let mut line = serde_json::to_string(response).map_err(io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

fn serve(
    mut stream: TcpStream,
    token: &str,
    tx: &mpsc::Sender<Incoming>,
    waker: &Waker,
    registration: &Arc<Mutex<crate::window_registry::Registration>>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_REQUEST)).read_line(&mut line)?;
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) {
        if let Some(nonce) = value
            .get("window_nonce")
            .and_then(|nonce| nonce.as_str())
            .filter(|nonce| nonce.len() == 64 && nonce.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            let info = &registration
                .lock()
                .map_err(|_| io::Error::other("window registry poisoned"))?
                .info;
            let proof = crate::window_registry::proof(info, nonce.to_string())?;
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&proof).map_err(io::Error::other)?
            )?;
            return stream.flush();
        }
    }
    let request: Request = match serde_json::from_str(line.trim_end()) {
        Ok(r) => r,
        Err(e) => {
            return write_line(
                &mut stream,
                &Response::Error {
                    message: format!("bad request: {e}"),
                },
            )
        }
    };
    if request.protocol != PROTOCOL {
        return write_line(
            &mut stream,
            &Response::Error {
                message: format!(
                    "protocol {} is not supported (this IDE speaks {PROTOCOL})",
                    request.protocol
                ),
            },
        );
    }
    if !same_secret(&request.token, token) {
        return write_line(
            &mut stream,
            &Response::Error {
                message: "invalid token".into(),
            },
        );
    }
    if let Some(expected) = &request.expected_window {
        let registration = registration
            .lock()
            .map_err(|_| io::Error::other("window registry poisoned"))?;
        if expected.id != registration.info.id || expected.project != registration.info.project {
            return write_line(
                &mut stream,
                &Response::Error {
                    message: "the destination window changed project".into(),
                },
            );
        }
    }
    let (reply_tx, reply_rx) = mpsc::channel();
    let (closed_tx, closed_rx) = mpsc::channel();
    let incoming = Incoming {
        targets: request.targets,
        wait: request.wait,
        expected_project: request.expected_window.and_then(|window| window.project),
        cwd: request.cwd,
        reply: reply_tx,
        closed: request.wait.then_some(closed_tx),
    };
    if tx.send(incoming).is_err() {
        return write_line(
            &mut stream,
            &Response::Error {
                message: "the IDE is shutting down".into(),
            },
        );
    }
    if let Ok(w) = waker.lock() {
        if let Some(wake) = w.as_ref() {
            wake();
        }
    }
    let opened = match reply_rx.recv_timeout(UI_TIMEOUT) {
        Ok(o) => o,
        Err(_) => {
            return write_line(
                &mut stream,
                &Response::Error {
                    message: "the IDE did not handle the request".into(),
                },
            )
        }
    };
    write_line(&mut stream, &Response::Ok { opened })?;
    if request.wait {
        // Until the files are closed; an error means the IDE dropped the handle (exit).
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        if closed_rx.recv().is_ok() {
            write_line(&mut stream, &Response::Closed)?;
        }
    }
    Ok(())
}

/// Why a request could not be forwarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardError {
    /// Nothing answered before the timeout (no IDE, a stale `instance.json`, a
    /// hung IDE): the last problem seen.
    Unreachable(String),
    /// The IDE answered with an error.
    Rejected(String),
}

impl std::fmt::Display for ForwardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForwardError::Unreachable(m) => write!(f, "the running IDE does not answer ({m})"),
            ForwardError::Rejected(m) => write!(f, "the running IDE refused the request: {m}"),
        }
    }
}

impl std::error::Error for ForwardError {}

/// A request the running IDE accepted.
#[derive(Debug)]
pub struct Forwarded {
    pub opened: Vec<PathBuf>,
    reader: BufReader<TcpStream>,
}

impl Forwarded {
    /// Blocks until the IDE reports the files closed, or the connection ends
    /// (the IDE exited).
    pub fn wait_closed(mut self) -> io::Result<()> {
        self.reader.get_ref().set_read_timeout(None)?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line)? == 0 {
                return Ok(());
            }
            match serde_json::from_str::<Response>(line.trim_end()) {
                Ok(Response::Closed) => return Ok(()),
                Ok(Response::Error { message }) => return Err(io::Error::other(message)),
                _ => {}
            }
        }
    }
}

enum SendError {
    Io(io::Error),
    Rejected(String),
}

fn send(info: &InstanceInfo, request: &Request) -> Result<Forwarded, SendError> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, info.port));
    let stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(SendError::Io)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(SendError::Io)?;
    // Longer than the server's own wait for the UI.
    stream
        .set_read_timeout(Some(UI_TIMEOUT + Duration::from_secs(10)))
        .map_err(SendError::Io)?;
    let mut line =
        serde_json::to_string(request).map_err(|e| SendError::Io(io::Error::other(e)))?;
    line.push('\n');
    (&stream)
        .write_all(line.as_bytes())
        .map_err(SendError::Io)?;
    let mut reader = BufReader::new(stream);
    let mut answer = String::new();
    if reader.read_line(&mut answer).map_err(SendError::Io)? == 0 {
        return Err(SendError::Io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the connection was closed",
        )));
    }
    match serde_json::from_str::<Response>(answer.trim_end()) {
        Ok(Response::Ok { opened }) => Ok(Forwarded { opened, reader }),
        Ok(Response::Closed) => Ok(Forwarded {
            opened: Vec::new(),
            reader,
        }),
        Ok(Response::Error { message }) => Err(SendError::Rejected(message)),
        Err(_) => Err(SendError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a RustPy instance",
        ))),
    }
}

/// Forwards only to a previously authenticated window, retaining normal ACK,
/// rejection and --wait behavior. Never falls back to a different project.
pub fn forward_window(
    info: &crate::window_registry::WindowInfo,
    targets: &[OpenTarget],
    wait: bool,
    cwd: Option<&Path>,
) -> Result<Forwarded, ForwardError> {
    let verified = crate::window_registry::verify_endpoint(info)
        .map_err(|error| ForwardError::Unreachable(error.to_string()))?;
    if verified.project != info.project {
        return Err(ForwardError::Rejected(
            "the destination window changed project".into(),
        ));
    }
    let request = Request {
        expected_window: Some(crate::window_registry::ExpectedWindow {
            id: info.id.clone(),
            project: info.project.clone(),
        }),
        protocol: PROTOCOL,
        token: info.endpoint.token.clone(),
        targets: targets.to_vec(),
        wait,
        cwd: cwd.map(Path::to_path_buf),
    };
    send(&info.endpoint, &request).map_err(|error| match error {
        SendError::Io(error) => ForwardError::Unreachable(error.to_string()),
        SendError::Rejected(message) => ForwardError::Rejected(message),
    })
}

/// Sends `targets` to the IDE running for `config_dir`, retrying for up to
/// `timeout` while it starts (or replaces a stale `instance.json`).
pub fn forward(
    config_dir: &Path,
    targets: &[OpenTarget],
    wait: bool,
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<Forwarded, ForwardError> {
    let deadline = Instant::now() + timeout;
    loop {
        let last;
        match read_info(config_dir) {
            Ok(info) => {
                let request = Request {
                    expected_window: None,
                    protocol: PROTOCOL,
                    token: info.token.clone(),
                    targets: targets.to_vec(),
                    wait,
                    cwd: cwd.map(Path::to_path_buf),
                };
                match send(&info, &request) {
                    Ok(f) => return Ok(f),
                    // A protocol mismatch will not change; a token mismatch can be a
                    // stale file that is about to be rewritten.
                    Err(SendError::Rejected(m)) if m.starts_with("protocol") => {
                        return Err(ForwardError::Rejected(m))
                    }
                    Err(SendError::Rejected(m)) => last = m,
                    Err(SendError::Io(e)) => last = e.to_string(),
                }
            }
            Err(e) => last = format!("{}: {e}", info_path(config_dir).display()),
        }
        if Instant::now() >= deadline {
            return Err(ForwardError::Unreachable(last));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Makes the targets' paths absolute against `cwd` (and canonical when they exist),
/// so the IDE, whose working directory differs, finds them.
pub fn absolute_targets(targets: &[OpenTarget], cwd: &Path) -> Vec<OpenTarget> {
    targets
        .iter()
        .map(|t| {
            let joined = if t.path.is_absolute() {
                t.path.clone()
            } else {
                cwd.join(&t.path)
            };
            OpenTarget {
                path: joined.canonicalize().unwrap_or(joined),
                line: t.line,
                column: t.column,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(p: &str, line: Option<u32>) -> OpenTarget {
        OpenTarget {
            path: PathBuf::from(p),
            line,
            column: None,
        }
    }

    #[test]
    fn the_lock_is_exclusive_and_released_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let Probe::Free(lock) = probe(dir.path()).unwrap() else {
            panic!("fresh directory")
        };
        assert!(
            matches!(probe(dir.path()).unwrap(), Probe::Running),
            "a second endpoint sees the IDE"
        );
        drop(lock);
        assert!(
            matches!(probe(dir.path()).unwrap(), Probe::Free(_)),
            "free again, as after a crash"
        );
    }

    #[test]
    fn request_round_trip_with_wait() {
        let dir = tempfile::tempdir().unwrap();
        let Probe::Free(lock) = probe(dir.path()).unwrap() else {
            panic!()
        };
        let server = Server::start(lock).unwrap();
        let info = read_info(dir.path()).unwrap();
        assert_eq!(
            (info.port, info.pid, info.token.len()),
            (server.port(), std::process::id(), 64)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(INFO_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "the token is private: {mode:o}");
        }
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let w = woken.clone();
        server.set_waker(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        // The "IDE": opens the files, keeps them open a moment, then closes them.
        let ide = std::thread::spawn(move || {
            let incoming = server
                .recv_timeout(Duration::from_secs(10))
                .expect("a request");
            assert_eq!(
                incoming.targets,
                vec![target("/p/a.py", Some(3)), target("/p", None)]
            );
            assert!(incoming.wait);
            assert_eq!(incoming.cwd.as_deref(), Some(Path::new("/work")));
            let handle = incoming
                .accept(vec![PathBuf::from("/p/a.py"), PathBuf::from("/p")])
                .expect("a wait handle");
            std::thread::sleep(Duration::from_millis(150));
            handle.finish();
            server
        });
        let started = Instant::now();
        let fw = forward(
            dir.path(),
            &[target("/p/a.py", Some(3)), target("/p", None)],
            true,
            Some(Path::new("/work")),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(
            fw.opened,
            vec![PathBuf::from("/p/a.py"), PathBuf::from("/p")]
        );
        fw.wait_closed().unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(150),
            "returned only after the files were closed"
        );
        let server = ide.join().unwrap();
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        // Without --wait the answer comes at once.
        let ide = std::thread::spawn(move || {
            let incoming = server
                .recv_timeout(Duration::from_secs(10))
                .expect("a request");
            assert!(!incoming.wait);
            assert!(incoming.accept(vec![]).is_none());
            server
        });
        let fw = forward(
            dir.path(),
            &[target("/p/b.py", None)],
            false,
            None,
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(fw.opened.is_empty());
        let server = ide.join().unwrap();
        drop(server);
        assert!(
            !dir.path().join(INFO_FILE).exists(),
            "a clean exit removes instance.json"
        );
    }

    #[test]
    fn a_wait_ends_when_the_ide_exits() {
        let dir = tempfile::tempdir().unwrap();
        let Probe::Free(lock) = probe(dir.path()).unwrap() else {
            panic!()
        };
        let server = Server::start(lock).unwrap();
        let ide = std::thread::spawn(move || {
            let incoming = server.recv_timeout(Duration::from_secs(10)).unwrap();
            let handle = incoming.accept(vec![PathBuf::from("/p/a.py")]);
            drop(handle); // the IDE quits without closing the tab
            drop(server);
        });
        let fw = forward(
            dir.path(),
            &[target("/p/a.py", None)],
            true,
            None,
            Duration::from_secs(10),
        )
        .unwrap();
        fw.wait_closed().unwrap();
        ide.join().unwrap();
    }

    #[test]
    fn wrong_tokens_and_garbage_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let Probe::Free(lock) = probe(dir.path()).unwrap() else {
            panic!()
        };
        let server = Server::start(lock).unwrap();
        let info = read_info(dir.path()).unwrap();
        let bad = Request {
            expected_window: None,
            protocol: PROTOCOL,
            token: "0".repeat(64),
            targets: vec![target("/etc/passwd", None)],
            wait: false,
            cwd: None,
        };
        match send(&info, &bad) {
            Err(SendError::Rejected(m)) => assert_eq!(m, "invalid token"),
            _ => panic!("a wrong token must be refused"),
        }
        let mut s = TcpStream::connect(("127.0.0.1", info.port)).unwrap();
        s.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
        let mut answer = String::new();
        BufReader::new(&s).read_line(&mut answer).unwrap();
        assert!(answer.contains("bad request"), "{answer}");
        let old = Request {
            protocol: PROTOCOL + 1,
            ..bad
        };
        let old = Request {
            token: info.token.clone(),
            ..old
        };
        match send(&info, &old) {
            Err(SendError::Rejected(m)) => assert!(m.starts_with("protocol"), "{m}"),
            _ => panic!("another protocol version must be refused"),
        }
        assert!(server.try_recv().is_none(), "nothing reached the IDE");
    }

    #[test]
    fn a_stale_instance_file_after_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        // A crashed IDE: the lock is free but instance.json points at a closed port.
        let closed_port = {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        write_info(
            dir.path(),
            &InstanceInfo {
                pid: 999_999,
                port: closed_port,
                token: "f".repeat(64),
                version: String::new(),
            },
        )
        .unwrap();
        let started = Instant::now();
        let err = forward(
            dir.path(),
            &[target("/p/a.py", None)],
            false,
            None,
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(matches!(err, ForwardError::Unreachable(_)), "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        // The next IDE takes the free lock and replaces the file.
        let Probe::Free(lock) = probe(dir.path()).unwrap() else {
            panic!("a crash leaves no lock behind")
        };
        let server = Server::start(lock).unwrap();
        assert_ne!(read_info(dir.path()).unwrap().token, "f".repeat(64));
        let ide = std::thread::spawn(move || {
            server
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .accept(vec![PathBuf::from("/p/a.py")]);
            server
        });
        let fw = forward(
            dir.path(),
            &[target("/p/a.py", None)],
            false,
            None,
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(fw.opened, vec![PathBuf::from("/p/a.py")]);
        drop(ide.join().unwrap());
    }

    #[test]
    fn a_starting_ide_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let ide = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            let Probe::Free(lock) = probe(&path).unwrap() else {
                panic!()
            };
            let server = Server::start(lock).unwrap();
            server
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .accept(vec![]);
            server
        });
        let fw = forward(
            dir.path(),
            &[target("/p/a.py", None)],
            false,
            None,
            Duration::from_secs(10),
        );
        assert!(fw.is_ok(), "{fw:?}");
        drop(ide.join().unwrap());
    }

    #[test]
    fn targets_become_absolute() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.py"), "").unwrap();
        let t = absolute_targets(
            &[
                target("a.py", Some(2)),
                target("missing.py", None),
                target("/abs/x.py", None),
            ],
            dir.path(),
        );
        assert_eq!(
            t[0],
            OpenTarget {
                path: dir.path().join("a.py").canonicalize().unwrap(),
                line: Some(2),
                column: None
            }
        );
        assert_eq!(t[1].path, dir.path().join("missing.py"));
        assert_eq!(t[2].path, PathBuf::from("/abs/x.py"));
    }

    #[test]
    fn secrets_compare_exactly() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "ab"));
        let t = new_token().unwrap();
        assert_eq!(t.len(), 64);
        assert_ne!(t, new_token().unwrap());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod lock_fork_tests;

#[cfg(all(test, unix))]
mod file_lease_tests;
