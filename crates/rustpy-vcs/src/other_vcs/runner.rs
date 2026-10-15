//! Owned, cancellable provider processes. Passwords use stdin or a short-lived
//! private Mercurial config file, never command arguments or persisted settings.
use super::{CommandPlan, Credentials, Operation};
use crate::{provider::Provider, GitEnv};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    time::{Duration, Instant},
};
const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
static NEXT_AUTH: AtomicU64 = AtomicU64::new(1);
pub enum Event {
    Output { stderr: bool, text: String },
    Done(Completed),
}
pub struct Completed {
    pub root: PathBuf,
    pub provider: Provider,
    pub operation: Operation,
    pub success: bool,
    pub cancelled: bool,
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub elapsed: Duration,
}
pub struct ProviderJob {
    pub root: PathBuf,
    pub provider: Provider,
    pub operation: Operation,
    pub started: Instant,
    rx: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    finished: bool,
}
impl ProviderJob {
    pub fn start(
        plan: CommandPlan,
        credentials: Credentials,
        env: GitEnv,
        endpoint: &str,
    ) -> anyhow::Result<Self> {
        Self::start_with_history(plan, credentials, env, endpoint, None)
    }
    pub fn start_with_history(
        plan: CommandPlan,
        credentials: Credentials,
        env: GitEnv,
        endpoint: &str,
        history: Option<(PathBuf, Vec<PathBuf>)>,
    ) -> anyhow::Result<Self> {
        let reservation = crate::RepositoryReservation::try_acquire(
            &plan.root,
            format!("{} {}", plan.provider.label(), plan.operation.label()),
        )?;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(256);
        let (root, provider, operation) = (plan.root.clone(), plan.provider, plan.operation);
        let started = Instant::now();
        let endpoint = endpoint.to_string();
        std::thread::spawn(move || {
            reservation.run(|| {
                if let Some((project, paths)) = history {
                    crate::local_history::snapshot_paths(
                        &crate::local_history::base_dir(),
                        Some(&project),
                        &paths,
                        &format!(
                            "Before {} {}",
                            plan.provider.label(),
                            plan.operation.label()
                        ),
                        true,
                    );
                }
                let result = run(
                    &plan,
                    credentials,
                    &env,
                    &endpoint,
                    &worker_cancel,
                    &tx,
                    started,
                );
                let completed = match result {
                    Ok(completed) => completed,
                    Err(error) => Completed {
                        root: plan.root,
                        provider: plan.provider,
                        operation: plan.operation,
                        success: false,
                        cancelled: worker_cancel.load(Ordering::Relaxed),
                        exit: -1,
                        stdout: String::new(),
                        stderr: error.to_string(),
                        truncated: false,
                        elapsed: started.elapsed(),
                    },
                };
                let _ = tx.send(Event::Done(completed));
            });
        });
        Ok(Self {
            root,
            provider,
            operation,
            started,
            rx,
            cancel,
            finished: false,
        })
    }
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        for _ in 0..256 {
            let Ok(event) = self.rx.try_recv() else { break };
            if matches!(&event, Event::Done(_)) {
                self.finished = true;
            }
            events.push(event);
        }
        events
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.finished
    }
}
impl Drop for ProviderJob {
    fn drop(&mut self) {
        if !self.finished {
            self.stop();
        }
    }
}
struct AuthFile(PathBuf);
impl Drop for AuthFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn hg_auth(credentials: &Credentials, endpoint: &str) -> anyhow::Result<AuthFile> {
    let url = url::Url::parse(endpoint).map_err(|_| {
        anyhow::anyhow!(
            "Enter an explicit HTTPS Mercurial remote before supplying a password or token"
        )
    })?;
    anyhow::ensure!(url.scheme()=="https" && url.host_str().is_some() && url.password().is_none(),"Mercurial password/token authentication requires an explicit HTTPS remote without a password in its URL");
    for value in [&credentials.username, &credentials.password] {
        anyhow::ensure!(
            !value.contains(['\r', '\n', '\0']),
            "Credentials must contain a single line"
        );
    }
    let file = std::env::temp_dir().join(format!(
        "rustpy-vcs-auth-{}-{}.rc",
        std::process::id(),
        NEXT_AUTH.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options.open(&file)?;
    let guard = AuthFile(file);
    // Preserve normal user/system configuration; the session auth group wins.
    let mut text = String::new();
    if let Some(path) = std::env::var_os("HGRCPATH") {
        for path in std::env::split_paths(&path) {
            text.push_str(&format!("%include {}\n", path.display()));
        }
    } else {
        if cfg!(unix) {
            text.push_str("%include /etc/mercurial/hgrc\n%include /etc/mercurial/hgrc.d/*.rc\n");
        }
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            let home = PathBuf::from(home);
            for path in [
                home.join(".hgrc"),
                home.join(".config/hg/hgrc"),
                home.join("Mercurial.ini"),
            ] {
                text.push_str(&format!("%include {}\n", path.display()));
            }
        }
    }
    text.push_str(&format!("\n[auth]\nrustpy.prefix = {}\nrustpy.schemes = https\nrustpy.username = {}\nrustpy.password = {}\n",url.as_str(),credentials.username,credentials.password));
    handle.write_all(text.as_bytes())?;
    handle.flush()?;
    Ok(guard)
}
fn pump(
    mut stream: impl Read + Send + 'static,
    stderr: bool,
    tx: SyncSender<(bool, Vec<u8>)>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut bytes = [0; 8192];
        loop {
            match stream.read(&mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if tx.send((stderr, bytes[..count].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    })
}
fn run(
    plan: &CommandPlan,
    credentials: Credentials,
    env: &GitEnv,
    endpoint: &str,
    cancel: &AtomicBool,
    tx: &SyncSender<Event>,
    started: Instant,
) -> anyhow::Result<Completed> {
    let mut command = Command::new(&plan.executable);
    command
        .current_dir(&plan.root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut arguments = plan.args.clone();
    crate::job::detach(&mut command);
    for (key, value) in &env.vars {
        command.env(key, value);
    }
    let mut input = plan.stdin.clone();
    let mut _auth = None;
    if !credentials.password.is_empty() {
        anyhow::ensure!(
            !credentials.password.contains(['\r', '\n', '\0']),
            "A password or token must contain a single line"
        );
        match plan.provider {
            Provider::Mercurial => {
                let auth = hg_auth(&credentials, endpoint)?;
                command.env("HGRCPATH", &auth.0);
                _auth = Some(auth);
            }
            Provider::Subversion => {
                anyhow::ensure!(
                    input.is_none(),
                    "SVN form input and password input cannot be combined"
                );
                arguments.insert(0, "--password-from-stdin".into());
                input = Some(format!("{}\n", credentials.password));
            }
            Provider::Perforce if plan.operation == Operation::Login => {
                input = Some(format!("{}\n", credentials.password))
            }
            Provider::Perforce => {
                command.env("P4PASSWD", &credentials.password);
            }
            Provider::Git => unreachable!(),
        }
    }
    command.args(arguments).stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("Operation cancelled before starting");
    }
    let mut child = command.spawn()?;
    let (output_tx, output_rx) = mpsc::sync_channel(64);
    let out = child
        .stdout
        .take()
        .map(|stream| pump(stream, false, output_tx.clone()));
    let err = child
        .stderr
        .take()
        .map(|stream| pump(stream, true, output_tx.clone()));
    drop(output_tx);
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        if let Err(error) = stdin.write_all(input.as_bytes()) {
            crate::job::kill_hard(&mut child);
            let _ = child.wait();
            return Err(error.into());
        }
    }
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut truncated = false;
    let mut timed_out = false;
    let mut drain = |is_error: bool, bytes: Vec<u8>| {
        let output = if is_error { &mut stderr } else { &mut stdout };
        let available = OUTPUT_LIMIT.saturating_sub(output.len());
        if available < bytes.len() {
            truncated = true;
        }
        output.extend_from_slice(&bytes[..available.min(bytes.len())]);
        let _ = tx.try_send(Event::Output {
            stderr: is_error,
            text: String::from_utf8_lossy(&bytes).into_owned(),
        });
    };
    let status = loop {
        while let Ok((stderr, bytes)) = output_rx.try_recv() {
            drain(stderr, bytes);
        }
        if cancel.load(Ordering::Relaxed) || started.elapsed() > plan.timeout {
            timed_out = started.elapsed() > plan.timeout;
            crate::job::kill_hard(&mut child);
            break child.wait()?;
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let until = Instant::now() + Duration::from_secs(2);
    let mut stream_incomplete = false;
    loop {
        match output_rx.recv_timeout(Duration::from_millis(20)) {
            Ok((stderr, bytes)) => drain(stderr, bytes),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(_) if Instant::now() >= until => {
                stream_incomplete = true;
                break;
            }
            Err(_) => {}
        }
    }
    drop(drain);
    truncated |= stream_incomplete;
    drop(output_rx);
    drop(out);
    drop(err);
    if timed_out {
        stderr.extend_from_slice(
            b"\nProvider operation timed out; inspect its output before retrying.\n",
        );
    }
    let exit = status.code().unwrap_or(-1);
    let cancelled = cancel.load(Ordering::Relaxed);
    Ok(Completed {
        root: plan.root.clone(),
        provider: plan.provider,
        operation: plan.operation,
        success: plan.success_codes.contains(&exit) && !cancelled && !timed_out,
        cancelled,
        exit,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        truncated,
        elapsed: started.elapsed(),
    })
}
