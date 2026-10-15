//! Tools › Deployment: server configuration, upload/download, Sync with
//! Deployed, automatic upload on save and a remote host browser, on top of
//! `rustpy-deploy`. Every transfer runs on a worker thread.
//!
//! FTP passwords live in the password safe (`rustpy-secrets`, key
//! `deployment/ftp://user@host:port`), never in `.rustpy/deployment.json`:
//! the configuration dialog reads them from the safe and stores them on Save
//! ("Save password" off keeps one for the session only), transfers look them
//! up on their worker thread, and passwords that older versions wrote into
//! deployment.json are moved into the safe ([`migrate_plaintext_passwords`]).
//! When the password database is locked, these worker threads ask for the
//! master password and wait for the answer ([`crate::netsec::wait_for_unlock`]);
//! a password the safe does not take is kept for the session and stored once
//! the database is unlocked, never written into deployment.json.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

use egui::{Align2, RichText, Vec2};
use rustpy_deploy::{
    AutoUpload, DeploymentConfig, Mapping, RemoteEntry, Server, ServerKind, SyncAction,
    SyncDirection, SyncItem,
};
use rustpy_secrets::SafeError;

use crate::netsec::{self, SecretOp};
use crate::theme::UiTheme;

pub enum DeployEvent {
    Status(String),
    /// Local files changed (downloads): reload open editors.
    FilesChanged,
}

enum JobResult {
    Message(String, bool),
    Plan(Result<Vec<SyncItem>, String>),
    Listing(String, Result<Vec<RemoteEntry>, String>),
    /// Passwords found in the password safe, by key.
    Passwords(HashMap<String, String>),
    /// Finished without anything to report.
    Done,
}

struct Job {
    label: String,
    rx: Receiver<JobResult>,
}

struct ConfigState {
    config: DeploymentConfig,
    selected: usize,
    errors: Vec<String>,
    /// Passwords read from the password safe (None until the read finished).
    stored: Option<HashMap<String, String>>,
}

/// Password-safe key of an FTP server's password: `deployment/ftp://user@host:port`.
pub fn password_key(server: &Server) -> Option<String> {
    match &server.kind {
        ServerKind::Ftp {
            host, port, user, ..
        } => Some(rustpy_secrets::deployment_key(
            "ftp",
            user.trim(),
            &host.trim().to_ascii_lowercase(),
            *port,
        )),
        _ => None,
    }
}

/// Takes the FTP passwords out of `cfg` (they belong in the password safe):
/// `(key, password, save password)` for every FTP server, `None` for an empty field.
pub fn take_passwords(cfg: &mut DeploymentConfig) -> Vec<(String, Option<String>, bool)> {
    let mut out = Vec::new();
    for server in &mut cfg.servers {
        let Some(key) = password_key(server) else {
            continue;
        };
        if let ServerKind::Ftp {
            password,
            save_password,
            ..
        } = &mut server.kind
        {
            out.push((
                key,
                password.take().filter(|p| !p.is_empty()),
                *save_password,
            ));
        }
    }
    out
}

/// Runs a password-safe operation; when the database is locked, asks for the
/// master password, waits for the answer and tries once more. Blocking
/// (keyring, the user): deployment worker threads only.
fn with_unlock<T>(op: impl Fn() -> Result<T, SafeError>) -> Result<T, SafeError> {
    match op() {
        Err(SafeError::Locked) if netsec::wait_for_unlock(netsec::UNLOCK_WAIT) => op(),
        other => other,
    }
}

/// Appended to transfer errors when the saved password could not be read.
const LOCKED_HINT: &str = "the password database is locked, so the saved FTP password was not used: unlock it under Settings › Appearance & Behavior › System Settings › Passwords";

/// `server` with its FTP password from the password safe when the
/// configuration has none, and whether the safe stayed locked. Blocking
/// (keyring, the master-password prompt): worker threads only.
fn with_stored_password(mut server: Server) -> (Server, bool) {
    let key = password_key(&server);
    let mut locked = false;
    if let (Some(key), ServerKind::Ftp { password, .. }) = (key, &mut server.kind) {
        if password.as_deref().is_none_or(str::is_empty) {
            match with_unlock(|| rustpy_secrets::get(&key)) {
                Ok(found) => *password = found,
                // Not unlocked: try without (e.g. ~/.netrc); a failure then says why.
                Err(SafeError::Locked) => locked = true,
                Err(e) => log::warn!(
                    "deployment: cannot read the password of {} from the password safe: {e}",
                    server.name
                ),
            }
        }
    }
    (server, locked)
}

/// A transport whose errors say that the saved password was not available.
struct WithoutSavedPassword(Box<dyn rustpy_deploy::Transport>);

fn hinted(e: anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!("{e:#} ({LOCKED_HINT})")
}

impl rustpy_deploy::Transport for WithoutSavedPassword {
    fn upload(&self, local: &Path, remote: &str) -> anyhow::Result<()> {
        self.0.upload(local, remote).map_err(hinted)
    }
    fn download(&self, remote: &str, local: &Path) -> anyhow::Result<()> {
        self.0.download(remote, local).map_err(hinted)
    }
    fn list(&self, remote_dir: &str) -> anyhow::Result<Vec<RemoteEntry>> {
        self.0.list(remote_dir).map_err(hinted)
    }
    fn delete(&self, remote: &str) -> anyhow::Result<()> {
        self.0.delete(remote).map_err(hinted)
    }
    fn mkdirs(&self, remote_dir: &str) -> anyhow::Result<()> {
        self.0.mkdirs(remote_dir).map_err(hinted)
    }
    fn test_connection(&self) -> anyhow::Result<String> {
        self.0.test_connection().map_err(hinted)
    }
    fn coarse_times(&self) -> bool {
        self.0.coarse_times()
    }
    fn list_recursive(
        &self,
        remote_dir: &str,
        excluded: &[String],
    ) -> anyhow::Result<Vec<RemoteEntry>> {
        self.0.list_recursive(remote_dir, excluded).map_err(hinted)
    }
    fn creates_parent_dirs(&self) -> bool {
        self.0.creates_parent_dirs()
    }
    fn describe(&self) -> String {
        self.0.describe()
    }
}

/// The transport for `server`, with its password from the password safe.
pub(crate) fn transport(server: &Server) -> anyhow::Result<Box<dyn rustpy_deploy::Transport>> {
    let (server, locked) = with_stored_password(server.clone());
    let transport = rustpy_deploy::transport_for(&server)?;
    Ok(if locked {
        Box::new(WithoutSavedPassword(transport))
    } else {
        transport
    })
}

/// Moves FTP passwords that older versions stored in plain text in the
/// project's deployment.json into the password safe and removes them from the
/// file. A password the safe does not take stays in the file (the UI runs this
/// again after the database is unlocked). Blocking (keyring): worker threads
/// only, but it never waits for the master password, as it runs on the
/// password-safe thread. Returns a message when something moved or failed.
pub fn migrate_plaintext_passwords(root: &Path) -> Option<String> {
    let mut cfg = DeploymentConfig::load(root).ok()?;
    if cfg.plaintext_password_servers().is_empty() {
        return None;
    }
    let (mut moved, mut failed) = (Vec::new(), Vec::new());
    for server in &mut cfg.servers {
        let Some(key) = password_key(server) else {
            continue;
        };
        let name = server.name.clone();
        if let ServerKind::Ftp {
            password,
            save_password,
            ..
        } = &mut server.kind
        {
            let Some(secret) = password.clone().filter(|p| !p.is_empty()) else {
                continue;
            };
            let result = if *save_password {
                rustpy_secrets::set(&key, &secret)
            } else {
                rustpy_secrets::set_for_session(&key, &secret)
            };
            match result {
                Ok(()) => {
                    *password = None;
                    moved.push(name);
                }
                Err(e) => failed.push(format!("{name} ({e})")),
            }
        }
    }
    let mut messages = Vec::new();
    if !moved.is_empty() {
        match cfg.save(root) {
            Ok(()) => {
                log::info!(
                    "deployment: moved the FTP password(s) of {} into the password safe",
                    moved.join(", ")
                );
                messages.push(format!("Moved the FTP password of {} from .rustpy/deployment.json into the password safe", moved.join(", ")));
            }
            Err(e) => messages.push(format!("Cannot update .rustpy/deployment.json: {e:#}")),
        }
    }
    if !failed.is_empty() {
        messages.push(format!(
            "FTP passwords stay in plain text in .rustpy/deployment.json: {}",
            failed.join(", ")
        ));
    }
    Some(messages.join(". "))
}

/// Stores the passwords taken out of the configuration on Save. A locked
/// database first asks for the master password; a password the safe still
/// does not take is kept for this session (and, when the database was locked,
/// stored once it is unlocked). Passwords are never written back into
/// deployment.json.
fn store_passwords(
    secrets: Vec<(String, Option<String>, bool)>,
    stored: Option<HashMap<String, String>>,
) -> JobResult {
    let (mut waiting, mut failed) = (0usize, Vec::new());
    for (key, password, save) in secrets {
        let result = match &password {
            Some(p) if save => with_unlock(|| rustpy_secrets::set(&key, p)),
            Some(p) => with_unlock(|| rustpy_secrets::set_for_session(&key, p)),
            // Cleared field: forget the stored password (only one this dialog had read).
            None if save && stored.as_ref().is_some_and(|s| s.contains_key(&key)) => {
                with_unlock(|| rustpy_secrets::delete(&key))
            }
            None if save => Ok(()),
            // "Save password" off before the dialog had read the password: keep a
            // stored one for this session only.
            None => match with_unlock(|| rustpy_secrets::get(&key)) {
                Ok(Some(p)) => with_unlock(|| rustpy_secrets::set_for_session(&key, &p)),
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            },
        };
        match (result, password) {
            (Ok(()), _) => {}
            (Err(e), Some(p)) => {
                rustpy_secrets::keep_for_session(&key, &p);
                if e == SafeError::Locked {
                    waiting += 1;
                    netsec::store_after_unlock(if save {
                        SecretOp::Store { key, secret: p }
                    } else {
                        SecretOp::Session { key, secret: p }
                    });
                } else {
                    failed.push(e.to_string());
                }
            }
            (Err(e), None) => failed.push(e.to_string()),
        }
    }
    let mut messages = Vec::new();
    if waiting > 0 {
        messages.push("The password database is locked: the FTP password is used for this session and saved once you unlock the database".to_string());
    }
    if !failed.is_empty() {
        messages.push(format!("The password safe did not take the FTP password ({}); it is used for this session only", failed.join("; ")));
    }
    if messages.is_empty() {
        JobResult::Done
    } else {
        JobResult::Message(messages.join(". "), false)
    }
}

struct SyncState {
    server: String,
    direction: SyncDirection,
    items: Option<Vec<(SyncItem, bool)>>,
    error: Option<String>,
}

struct BrowseState {
    server: String,
    dir: String,
    entries: Vec<RemoteEntry>,
    error: Option<String>,
}

#[derive(Default)]
pub struct DeployUi {
    config_dialog: Option<ConfigState>,
    sync_dialog: Option<SyncState>,
    browser: Option<BrowseState>,
    jobs: Vec<Job>,
    pub log: Vec<String>,
}

fn kind_name(k: &ServerKind) -> &'static str {
    match k {
        ServerKind::Local { .. } => "Local",
        ServerKind::Sftp { .. } => "SFTP",
        ServerKind::Rsync { .. } => "rsync",
        ServerKind::Ftp { .. } => "FTP",
    }
}

impl DeployUi {
    pub fn is_busy(&self) -> bool {
        !self.jobs.is_empty()
    }

    fn spawn(&mut self, label: impl Into<String>, f: impl FnOnce() -> JobResult + Send + 'static) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        self.jobs.push(Job {
            label: label.into(),
            rx,
        });
    }

    fn server_or_default(
        root: &Path,
        name: Option<&str>,
    ) -> Result<(DeploymentConfig, Server), String> {
        let cfg = DeploymentConfig::load(root).map_err(|e| e.to_string())?;
        let server = match name {
            Some(n) => cfg.server(n).cloned(),
            None => cfg.default_server_entry().cloned(),
        };
        match server {
            Some(s) => Ok((cfg, s)),
            None => Err(
                "No deployment server is configured (Tools › Deployment › Configuration…)".into(),
            ),
        }
    }

    pub fn open_config(&mut self, root: &Path) {
        let config = DeploymentConfig::load_or_default(root);
        // The password fields show what the password safe holds (read off the UI thread).
        let keys: Vec<String> = config.servers.iter().filter_map(password_key).collect();
        self.config_dialog = Some(ConfigState {
            config,
            selected: 0,
            errors: Vec::new(),
            stored: None,
        });
        self.spawn("Reading deployment passwords", move || {
            let mut found = HashMap::new();
            for key in keys {
                match with_unlock(|| rustpy_secrets::get(&key)) {
                    Ok(Some(p)) => {
                        found.insert(key, p);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log::warn!("deployment: cannot read a password from the password safe: {e}")
                    }
                }
            }
            JobResult::Passwords(found)
        });
    }

    /// Uploads `paths` (files or folders) to the default server.
    pub fn upload(&mut self, root: &Path, paths: Vec<PathBuf>) -> Option<String> {
        let (_, server) = match Self::server_or_default(root, None) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        let root = root.to_path_buf();
        let label = format!("Uploading {} item(s) to {}", paths.len(), server.name);
        self.spawn(label.clone(), move || {
            let transport = match transport(&server) {
                Ok(t) => t,
                Err(e) => return JobResult::Message(format!("Upload failed: {e}"), false),
            };
            let results = rustpy_deploy::upload_paths(
                transport.as_ref(),
                &server,
                &root,
                &paths,
                |_, _, _| {},
            );
            let failed: Vec<String> = results
                .iter()
                .filter_map(|(p, r)| r.as_ref().err().map(|e| format!("{}: {e}", p.display())))
                .collect();
            if failed.is_empty() {
                JobResult::Message(
                    format!("Uploaded {} file(s) to {}", results.len(), server.name),
                    false,
                )
            } else {
                JobResult::Message(
                    format!(
                        "Upload to {}: {} failed — {}",
                        server.name,
                        failed.len(),
                        failed.join("; ")
                    ),
                    false,
                )
            }
        });
        None
    }

    /// Downloads `paths` from the default server.
    pub fn download(&mut self, root: &Path, paths: Vec<PathBuf>) -> Option<String> {
        let (cfg, server) = match Self::server_or_default(root, None) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        let root = root.to_path_buf();
        self.spawn(format!("Downloading from {}", server.name), move || {
            let transport = match transport(&server) {
                Ok(t) => t,
                Err(e) => return JobResult::Message(format!("Download failed: {e}"), false),
            };
            let results = rustpy_deploy::download_paths(
                transport.as_ref(),
                &server,
                &root,
                &paths,
                &cfg.excluded,
                |_, _, _| {},
            );
            let failed = results.iter().filter(|(_, r)| r.is_err()).count();
            JobResult::Message(
                format!(
                    "Downloaded {} file(s) from {}{}",
                    results.len() - failed,
                    server.name,
                    if failed > 0 {
                        format!(", {failed} failed")
                    } else {
                        String::new()
                    }
                ),
                true,
            )
        });
        None
    }

    /// Automatic upload after saving (per the configured policy).
    pub fn on_saved(&mut self, root: &Path, file: &Path, explicit: bool) {
        let cfg = DeploymentConfig::load_or_default(root);
        if cfg.servers.is_empty() {
            return;
        }
        if let Some(server) = cfg.auto_upload_target(root, file, explicit).cloned() {
            let root = root.to_path_buf();
            let file = file.to_path_buf();
            self.spawn(format!("Auto-upload {}", file.display()), move || {
                let transport = match transport(&server) {
                    Ok(t) => t,
                    Err(e) => {
                        return JobResult::Message(format!("Automatic upload failed: {e}"), false)
                    }
                };
                let results = rustpy_deploy::upload_paths(
                    transport.as_ref(),
                    &server,
                    &root,
                    &[file],
                    |_, _, _| {},
                );
                match results.iter().find_map(|(_, r)| r.as_ref().err()) {
                    Some(e) => JobResult::Message(
                        format!("Automatic upload to {} failed: {e}", server.name),
                        false,
                    ),
                    None => JobResult::Message(format!("Uploaded to {}", server.name), false),
                }
            });
        }
    }

    pub fn open_sync(&mut self, root: &Path) -> Option<String> {
        let (cfg, server) = match Self::server_or_default(root, None) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        self.sync_dialog = Some(SyncState {
            server: server.name.clone(),
            direction: SyncDirection::Both,
            items: None,
            error: None,
        });
        self.plan(root, server, cfg.excluded, SyncDirection::Both);
        None
    }

    fn plan(
        &mut self,
        root: &Path,
        server: Server,
        excluded: Vec<String>,
        direction: SyncDirection,
    ) {
        let root = root.to_path_buf();
        self.spawn(format!("Comparing with {}", server.name), move || {
            let res = transport(&server).map_err(|e| e.to_string()).and_then(|t| {
                rustpy_deploy::plan_server_sync(t.as_ref(), &server, &root, &excluded, direction)
                    .map_err(|e| e.to_string())
            });
            JobResult::Plan(res)
        });
    }

    pub fn open_browser(&mut self, root: &Path) -> Option<String> {
        let (_, server) = match Self::server_or_default(root, None) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        let dir = server.root_path.clone();
        self.browser = Some(BrowseState {
            server: server.name.clone(),
            dir: dir.clone(),
            entries: Vec::new(),
            error: None,
        });
        self.list(server, dir);
        None
    }

    fn list(&mut self, server: Server, dir: String) {
        self.spawn(format!("Listing {dir}"), move || {
            let res = transport(&server)
                .map_err(|e| e.to_string())
                .and_then(|t| t.list(&dir).map_err(|e| e.to_string()));
            JobResult::Listing(dir, res)
        });
    }

    /// Draws the open dialogs and collects finished jobs.
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        theme: &UiTheme,
        root: Option<&Path>,
    ) -> Vec<DeployEvent> {
        let mut events = Vec::new();
        // Finished jobs.
        let mut finished = Vec::new();
        self.jobs.retain(|j| match j.rx.try_recv() {
            Ok(r) => {
                finished.push((j.label.clone(), r));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
        if !self.jobs.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        for (_, r) in finished {
            match r {
                JobResult::Message(m, changed) => {
                    self.log.push(m.clone());
                    events.push(DeployEvent::Status(m));
                    if changed {
                        events.push(DeployEvent::FilesChanged);
                    }
                }
                JobResult::Plan(res) => {
                    if let Some(s) = &mut self.sync_dialog {
                        match res {
                            Ok(items) => {
                                s.items = Some(
                                    items
                                        .into_iter()
                                        .map(|i| {
                                            let on = matches!(
                                                i.action,
                                                SyncAction::Upload | SyncAction::Download
                                            );
                                            (i, on)
                                        })
                                        .collect(),
                                )
                            }
                            Err(e) => s.error = Some(e),
                        }
                    }
                }
                JobResult::Listing(dir, res) => {
                    if let Some(b) = &mut self.browser {
                        if b.dir == dir {
                            match res {
                                Ok(mut entries) => {
                                    entries.sort_by(|a, b| {
                                        b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name))
                                    });
                                    b.entries = entries;
                                    b.error = None;
                                }
                                Err(e) => b.error = Some(e),
                            }
                        }
                    }
                }
                JobResult::Passwords(found) => {
                    if let Some(st) = &mut self.config_dialog {
                        // Fill the fields the user has not typed into yet.
                        for server in &mut st.config.servers {
                            let key = password_key(server);
                            if let (Some(key), ServerKind::Ftp { password, .. }) =
                                (key, &mut server.kind)
                            {
                                if password.is_none() {
                                    *password = found.get(&key).cloned();
                                }
                            }
                        }
                        st.stored = Some(found);
                    }
                }
                JobResult::Done => {}
            }
        }
        let Some(root) = root else { return events };
        self.config_window(ctx, theme, root, &mut events);
        self.sync_window(ctx, theme, root, &mut events);
        self.browser_window(ctx, theme, root, &mut events);
        events
    }

    fn config_window(
        &mut self,
        ctx: &egui::Context,
        theme: &UiTheme,
        root: &Path,
        events: &mut Vec<DeployEvent>,
    ) {
        let Some(st) = &mut self.config_dialog else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut test: Option<Server> = None;
        egui::Window::new("Deployment Configuration").collapsible(false).resizable(true).default_size([760.0, 460.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (label, kind) in [("+ SFTP", 0), ("+ rsync", 1), ("+ FTP", 2), ("+ Local folder", 3)] {
                    if ui.button(label).clicked() {
                        let n = st.config.servers.len() + 1;
                        let server = match kind {
                            0 => Server::sftp(format!("server{n}"), "example.com", "", "/var/www"),
                            1 => Server::rsync(format!("server{n}"), "example.com", "", "/var/www"),
                            2 => Server::ftp(format!("server{n}"), "ftp.example.com", "", None, "www"),
                            _ => Server::local(format!("server{n}"), root.join("deploy")),
                        };
                        st.config.upsert_server(server);
                        st.selected = st.config.servers.len() - 1;
                    }
                }
                if ui.add_enabled(!st.config.servers.is_empty(), egui::Button::new("Remove")).clicked() && st.selected < st.config.servers.len() {
                    let name = st.config.servers[st.selected].name.clone();
                    st.config.remove_server(&name);
                    st.selected = st.selected.saturating_sub(1);
                }
                ui.separator();
                ui.label("Automatic upload:");
                for a in [AutoUpload::Never, AutoUpload::OnExplicitSave, AutoUpload::Always] {
                    if ui.selectable_label(st.config.auto_upload == a, a.label()).clicked() {
                        st.config.auto_upload = a;
                    }
                }
            });
            ui.separator();
            egui::Panel::left("deploy_servers").resizable(true).default_size(180.0).show(ui, |ui| {
                for (i, s) in st.config.servers.iter().enumerate() {
                    let default = st.config.default_server.as_deref() == Some(s.name.as_str());
                    let label = format!("{}{} ({})", s.name, if default { " ★" } else { "" }, kind_name(&s.kind));
                    if ui.selectable_label(i == st.selected, label).clicked() {
                        st.selected = i;
                    }
                }
                if st.config.servers.is_empty() {
                    ui.label(RichText::new("No servers yet").color(theme.text_dim));
                }
            });
            let selected = st.selected;
            let default_name = st.config.default_server.clone();
            let passwords_read = st.stored.is_some();
            if let Some(s) = st.config.servers.get_mut(selected) {
                egui::Grid::new("deploy_server_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Name:");
                    ui.text_edit_singleline(&mut s.name);
                    ui.end_row();
                    ui.label("Type:");
                    ui.label(s.kind.type_label());
                    ui.end_row();
                    match &mut s.kind {
                        ServerKind::Local { root: folder } => {
                            ui.label("Folder:");
                            let mut t = folder.display().to_string();
                            if ui.text_edit_singleline(&mut t).changed() {
                                *folder = PathBuf::from(t);
                            }
                            ui.end_row();
                        }
                        ServerKind::Sftp { host, port, user, key_file } => {
                            ui.label("Host:");
                            ui.text_edit_singleline(host);
                            ui.end_row();
                            ui.label("Port:");
                            ui.add(egui::DragValue::new(port));
                            ui.end_row();
                            ui.label("User:");
                            ui.text_edit_singleline(user);
                            ui.end_row();
                            ui.label("Key file:");
                            let mut t = key_file.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                            if ui.add(egui::TextEdit::singleline(&mut t).hint_text("ssh-agent / ~/.ssh/config when empty")).changed() {
                                *key_file = if t.trim().is_empty() { None } else { Some(PathBuf::from(t)) };
                            }
                            ui.end_row();
                        }
                        ServerKind::Rsync { host, user, port } => {
                            ui.label("Host:");
                            ui.text_edit_singleline(host);
                            ui.end_row();
                            ui.label("Port:");
                            ui.add(egui::DragValue::new(port));
                            ui.end_row();
                            ui.label("User:");
                            ui.text_edit_singleline(user);
                            ui.end_row();
                        }
                        ServerKind::Ftp { host, port, user, password, save_password } => {
                            ui.label("Host:");
                            ui.text_edit_singleline(host);
                            ui.end_row();
                            ui.label("Port:");
                            ui.add(egui::DragValue::new(port));
                            ui.end_row();
                            ui.label("User:");
                            ui.text_edit_singleline(user);
                            ui.end_row();
                            ui.label("Password:");
                            ui.horizontal(|ui| {
                                let mut t = password.clone().unwrap_or_default();
                                let hint = if passwords_read { "~/.netrc when empty" } else { "reading the password safe…" };
                                if ui.add(egui::TextEdit::singleline(&mut t).password(true).hint_text(hint)).changed() {
                                    *password = if t.is_empty() { None } else { Some(t) };
                                }
                                ui.checkbox(save_password, "Save password").on_hover_text("Keep the password in the password safe (Settings › Appearance & Behavior › System Settings › Passwords). Otherwise it is forgotten when RustPy exits. Passwords are never written to .rustpy/deployment.json.");
                            });
                            ui.end_row();
                        }
                    }
                    ui.label("Root path:");
                    ui.text_edit_singleline(&mut s.root_path);
                    ui.end_row();
                    ui.label("Web URL:");
                    let mut w = s.web_url.clone().unwrap_or_default();
                    if ui.text_edit_singleline(&mut w).changed() {
                        s.web_url = if w.trim().is_empty() { None } else { Some(w) };
                    }
                    ui.end_row();
                });
                if matches!(s.kind, ServerKind::Ftp { .. }) {
                    ui.label(RichText::new("The password is kept in the IDE's password safe, not in .rustpy/deployment.json.").color(theme.text_dim).small());
                }
                ui.add_space(4.0);
                ui.label(RichText::new("Mappings (local path relative to the project → deployment path)").strong());
                let mut remove: Option<usize> = None;
                for (i, m) in s.mappings.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut m.local).hint_text("(project root)").desired_width(200.0));
                        ui.label("→");
                        ui.add(egui::TextEdit::singleline(&mut m.remote).hint_text("(root path)").desired_width(200.0));
                        if ui.small_button("×").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    s.mappings.remove(i);
                }
                if ui.small_button("+ Mapping").clicked() {
                    s.mappings.push(Mapping::new("", ""));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let is_default = default_name.as_deref() == Some(s.name.as_str());
                    if ui.add_enabled(!is_default, egui::Button::new("Use as default")).clicked() {
                        st.config.default_server = Some(s.name.clone());
                    }
                    if ui.button("Test Connection").clicked() {
                        test = Some(s.clone());
                    }
                });
            }
            ui.separator();
            for e in &st.errors {
                ui.colored_label(theme.error, e);
            }
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    save = true;
                }
                ui.label(RichText::new("Saved to .rustpy/deployment.json").color(theme.text_dim).small());
            });
        });
        if let Some(server) = test {
            self.spawn(
                format!("Testing {}", server.name),
                move || match transport(&server).and_then(|t| t.test_connection()) {
                    Ok(m) => {
                        JobResult::Message(format!("{}: connection OK — {m}", server.name), false)
                    }
                    Err(e) => JobResult::Message(
                        format!("{}: connection failed — {e}", server.name),
                        false,
                    ),
                },
            );
        }
        let Some(st) = &mut self.config_dialog else {
            return;
        };
        if save {
            if st.config.default_server.is_none() {
                st.config.default_server = st.config.servers.first().map(|s| s.name.clone());
            }
            st.errors = st.config.validate();
            if st.errors.is_empty() {
                // Passwords go to the password safe, not into the file.
                let mut to_write = st.config.clone();
                let secrets = take_passwords(&mut to_write);
                match to_write.save(root) {
                    Ok(()) => {
                        events.push(DeployEvent::Status("Deployment configuration saved".into()));
                        let stored = st.stored.take();
                        self.config_dialog = None;
                        if !secrets.is_empty() {
                            self.spawn("Storing deployment passwords", move || {
                                store_passwords(secrets, stored)
                            });
                        }
                        return;
                    }
                    Err(e) => st.errors.push(e.to_string()),
                }
            }
        }
        if !open {
            self.config_dialog = None;
        }
    }

    fn sync_window(
        &mut self,
        ctx: &egui::Context,
        theme: &UiTheme,
        root: &Path,
        events: &mut Vec<DeployEvent>,
    ) {
        let Some(st) = &mut self.sync_dialog else {
            return;
        };
        let mut open = true;
        let mut run = false;
        let mut replan: Option<SyncDirection> = None;
        let busy = !self.jobs.is_empty();
        egui::Window::new(format!("Sync with {}", st.server))
            .collapsible(false)
            .resizable(true)
            .default_size([720.0, 440.0])
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (label, d) in [
                        ("Both ways", SyncDirection::Both),
                        ("Upload only", SyncDirection::Upload),
                        ("Download only", SyncDirection::Download),
                    ] {
                        if ui.selectable_label(st.direction == d, label).clicked()
                            && st.direction != d
                        {
                            st.direction = d;
                            replan = Some(d);
                        }
                    }
                });
                ui.separator();
                if let Some(e) = &st.error {
                    ui.colored_label(theme.error, e);
                }
                match &mut st.items {
                    None => {
                        ui.label(
                            RichText::new("Comparing local files with the server…")
                                .color(theme.text_dim),
                        );
                    }
                    Some(items) if items.is_empty() => {
                        ui.label(RichText::new("Everything is in sync.").color(theme.success));
                    }
                    Some(items) => {
                        egui::ScrollArea::vertical()
                            .max_height(320.0)
                            .show(ui, |ui| {
                                egui::Grid::new("sync_grid")
                                    .striped(true)
                                    .spacing([12.0, 3.0])
                                    .show(ui, |ui| {
                                        ui.label("");
                                        ui.label(RichText::new("File").strong());
                                        ui.label(RichText::new("Action").strong());
                                        ui.label(RichText::new("Local / remote size").strong());
                                        ui.end_row();
                                        for (item, on) in items.iter_mut() {
                                            ui.checkbox(on, "");
                                            ui.label(&item.rel_path);
                                            let mut action = item.action;
                                            egui::ComboBox::from_id_salt((
                                                "sync_action",
                                                &item.rel_path,
                                            ))
                                            .selected_text(format!("{action:?}"))
                                            .show_ui(
                                                ui,
                                                |ui| {
                                                    for a in [
                                                        SyncAction::Upload,
                                                        SyncAction::Download,
                                                        SyncAction::Skip,
                                                        SyncAction::DeleteRemote,
                                                    ] {
                                                        let allowed = match a {
                                                            SyncAction::Upload => {
                                                                item.exists_locally()
                                                            }
                                                            SyncAction::Download
                                                            | SyncAction::DeleteRemote => {
                                                                item.exists_remotely()
                                                            }
                                                            _ => true,
                                                        };
                                                        if allowed
                                                            && ui
                                                                .selectable_label(
                                                                    action == a,
                                                                    format!("{a:?}"),
                                                                )
                                                                .clicked()
                                                        {
                                                            action = a;
                                                        }
                                                    }
                                                },
                                            );
                                            if action != item.action {
                                                item.action = action;
                                                *on = matches!(
                                                    action,
                                                    SyncAction::Upload
                                                        | SyncAction::Download
                                                        | SyncAction::DeleteRemote
                                                );
                                            }
                                            let fmt = |s: Option<u64>| {
                                                s.map(|b| format!("{b} B"))
                                                    .unwrap_or_else(|| "—".into())
                                            };
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} / {}",
                                                    fmt(item.local_size),
                                                    fmt(item.remote_size)
                                                ))
                                                .color(theme.text_dim)
                                                .small(),
                                            );
                                            ui.end_row();
                                        }
                                    });
                            });
                        let n = items
                            .iter()
                            .filter(|(i, on)| {
                                *on && matches!(
                                    i.action,
                                    SyncAction::Upload
                                        | SyncAction::Download
                                        | SyncAction::DeleteRemote
                                )
                            })
                            .count();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    n > 0 && !busy,
                                    egui::Button::new(format!("Synchronize {n} item(s)")),
                                )
                                .clicked()
                            {
                                run = true;
                            }
                            if items
                                .iter()
                                .any(|(i, on)| *on && i.action == SyncAction::DeleteRemote)
                            {
                                ui.colored_label(theme.warning, "Remote files will be deleted");
                            }
                        });
                    }
                }
            });
        let server_name = st.server.clone();
        if let Some(d) = replan {
            st.items = None;
            if let Ok((cfg, server)) = Self::server_or_default(root, Some(&server_name)) {
                self.plan(root, server, cfg.excluded, d);
            }
        }
        if run {
            let chosen: Vec<SyncItem> = self
                .sync_dialog
                .as_ref()
                .and_then(|s| s.items.as_ref())
                .map(|items| {
                    items
                        .iter()
                        .filter(|(_, on)| *on)
                        .map(|(i, _)| i.clone())
                        .collect()
                })
                .unwrap_or_default();
            if let Ok((_, server)) = Self::server_or_default(root, Some(&server_name)) {
                let root_c = root.to_path_buf();
                self.spawn(format!("Synchronizing with {}", server.name), move || {
                    let transport = match transport(&server) {
                        Ok(t) => t,
                        Err(e) => return JobResult::Message(format!("Sync failed: {e}"), false),
                    };
                    let results = rustpy_deploy::execute_sync(
                        transport.as_ref(),
                        &server,
                        &root_c,
                        &chosen,
                        |_, _, _| {},
                    );
                    let failed: Vec<String> = results
                        .iter()
                        .filter_map(|(p, r)| {
                            r.as_ref().err().map(|e| format!("{}: {e}", p.display()))
                        })
                        .collect();
                    JobResult::Message(
                        if failed.is_empty() {
                            format!(
                                "Synchronized {} item(s) with {}",
                                results.len(),
                                server.name
                            )
                        } else {
                            format!(
                                "Sync with {}: {} failed — {}",
                                server.name,
                                failed.len(),
                                failed.join("; ")
                            )
                        },
                        true,
                    )
                });
                self.sync_dialog = None;
                events.push(DeployEvent::Status("Synchronizing…".into()));
                return;
            }
        }
        if !open {
            self.sync_dialog = None;
        }
    }

    fn browser_window(
        &mut self,
        ctx: &egui::Context,
        theme: &UiTheme,
        root: &Path,
        events: &mut Vec<DeployEvent>,
    ) {
        let Some(st) = &mut self.browser else { return };
        let mut open = true;
        let mut go: Option<String> = None;
        let mut download: Option<String> = None;
        egui::Window::new(format!("Remote Host: {}", st.server))
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 420.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Up").clicked() {
                        go = Some(
                            rustpy_deploy::remote_parent(&st.dir).unwrap_or_else(|| "/".into()),
                        );
                    }
                    ui.label(RichText::new(&st.dir).monospace());
                    if ui.button("⟳").clicked() {
                        go = Some(st.dir.clone());
                    }
                });
                if let Some(e) = &st.error {
                    ui.colored_label(theme.error, e);
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for e in &st.entries {
                        ui.horizontal(|ui| {
                            if e.is_dir {
                                if ui.link(format!("{}/", e.name)).clicked() {
                                    go = Some(rustpy_deploy::join_remote(&st.dir, &e.name));
                                }
                            } else {
                                ui.label(&e.name);
                                ui.label(
                                    RichText::new(format!("{} B", e.size))
                                        .color(theme.text_dim)
                                        .small(),
                                );
                                if ui.small_button("Download").clicked() {
                                    download = Some(rustpy_deploy::join_remote(&st.dir, &e.name));
                                }
                            }
                        });
                    }
                });
            });
        let server_name = st.server.clone();
        if let Some(dir) = go {
            if let Some(b) = &mut self.browser {
                b.dir = dir.clone();
                b.entries.clear();
            }
            if let Ok((_, server)) = Self::server_or_default(root, Some(&server_name)) {
                self.list(server, dir);
            }
        }
        if let Some(remote) = download {
            if let Ok((_, server)) = Self::server_or_default(root, Some(&server_name)) {
                match rustpy_deploy::local_path(&server, root, &remote) {
                    Some(local) => {
                        let label = format!("Downloading {remote}");
                        self.spawn(label, move || {
                            match transport(&server).and_then(|t| t.download(&remote, &local)) {
                                Ok(()) => JobResult::Message(
                                    format!("Downloaded {}", local.display()),
                                    true,
                                ),
                                Err(e) => {
                                    JobResult::Message(format!("Download failed: {e}"), false)
                                }
                            }
                        });
                    }
                    None => events.push(DeployEvent::Status(format!(
                        "{remote} is outside the deployment mappings"
                    ))),
                }
            }
        }
        if !open {
            self.browser = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustpy_secrets::{
        Backend as _, EncryptedFile, PasswordSettings, PasswordStorage, Safe, SafeConfig,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const KEY: &str = "deployment/ftp://bob@ftp.example.com:21";

    #[test]
    fn passwords_are_taken_out_of_the_configuration() {
        let mut cfg = DeploymentConfig::default();
        cfg.servers.push(Server::ftp(
            "f",
            " FTP.Example.com ",
            "bob",
            Some("pw".into()),
            "/",
        ));
        cfg.servers
            .push(Server::ftp("g", "h", "", Some(String::new()), "/"));
        cfg.servers.push(Server::sftp("s", "h", "me", "/"));
        assert_eq!(
            password_key(&cfg.servers[0]).as_deref(),
            Some(KEY),
            "host case and spaces do not matter"
        );
        assert_eq!(password_key(&cfg.servers[2]), None);
        let taken = take_passwords(&mut cfg);
        assert_eq!(
            taken,
            vec![
                (KEY.to_string(), Some("pw".to_string()), true),
                ("deployment/ftp://@h:21".to_string(), None, true)
            ]
        );
        assert!(cfg.plaintext_password_servers().is_empty());
        assert!(!serde_json::to_string(&cfg).unwrap().contains("\"pw\""));
    }

    #[test]
    fn plaintext_passwords_move_into_the_safe() {
        let _g = crate::netsec::safe_test_lock();
        rustpy_secrets::install(Safe::new(SafeConfig::memory()));
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = DeploymentConfig::default();
        cfg.servers.push(Server::ftp(
            "legacy",
            "ftp.example.com",
            "bob",
            Some("s3cret".into()),
            "/",
        ));
        cfg.servers
            .push(Server::local("folder", dir.path().join("out")));
        cfg.save(dir.path()).unwrap();
        // Older versions kept the password in deployment.json: it moves into the safe.
        let msg = migrate_plaintext_passwords(dir.path()).unwrap();
        assert!(msg.contains("legacy"), "{msg}");
        let text = std::fs::read_to_string(DeploymentConfig::path(dir.path())).unwrap();
        assert!(!text.contains("s3cret"), "{text}");
        assert_eq!(rustpy_secrets::get(KEY).unwrap().as_deref(), Some("s3cret"));
        assert_eq!(
            migrate_plaintext_passwords(dir.path()),
            None,
            "nothing left to move"
        );
        // Transfers find it in the safe.
        let server = DeploymentConfig::load(dir.path()).unwrap().servers[0].clone();
        let (server, locked) = with_stored_password(server);
        let ServerKind::Ftp { password, .. } = server.kind else {
            panic!("ftp")
        };
        assert_eq!((password.as_deref(), locked), (Some("s3cret"), false));
        // "Save password" off: usable this session, gone from storage — also when
        // the dialog had not read the password yet (empty field).
        for typed in [Some("s3cret".to_string()), None] {
            rustpy_secrets::set(KEY, "s3cret").unwrap();
            assert!(matches!(
                store_passwords(vec![(KEY.into(), typed.clone(), false)], None),
                JobResult::Done
            ));
            assert_eq!(rustpy_secrets::safe().get(KEY).unwrap(), None, "{typed:?}");
            assert_eq!(
                rustpy_secrets::peek(KEY).as_deref(),
                Some("s3cret"),
                "{typed:?}"
            );
        }
        // A cleared field forgets the password the dialog had read.
        rustpy_secrets::set(KEY, "s3cret").unwrap();
        let stored = HashMap::from([(KEY.to_string(), "s3cret".to_string())]);
        assert!(matches!(
            store_passwords(vec![(KEY.into(), None, true)], Some(stored)),
            JobResult::Done
        ));
        assert_eq!(rustpy_secrets::get(KEY).unwrap(), None);
        // An empty field the dialog never filled leaves the stored password alone.
        rustpy_secrets::set(KEY, "kept").unwrap();
        assert!(matches!(
            store_passwords(vec![(KEY.into(), None, true)], None),
            JobResult::Done
        ));
        assert_eq!(
            rustpy_secrets::safe().get(KEY).unwrap().as_deref(),
            Some("kept")
        );
        rustpy_secrets::install(Safe::new(SafeConfig::memory()));
    }

    /// Installs a fresh password database `dir/name` holding `entries`,
    /// protected by the master password "master" that was not entered yet.
    fn install_locked_safe(dir: &Path, name: &str, entries: &[(&str, &str)]) -> std::path::PathBuf {
        let db = dir.join(name);
        let file = || {
            EncryptedFile::with_iterations(db.join("passwords.db"), db.join("passwords.key"), 1000)
        };
        let setup = file();
        setup.set("x", "y").unwrap();
        for (k, v) in entries {
            setup.set(k, v).unwrap();
        }
        setup.set_master_password(Some("master")).unwrap();
        // A safe for another configuration first, so that this one is new (no unlocked key, no session values).
        rustpy_secrets::install(Safe::new(SafeConfig::memory()));
        let config = SafeConfig::from_settings(
            &PasswordSettings {
                storage: PasswordStorage::EncryptedFile,
                database: String::new(),
            },
            &db,
        );
        rustpy_secrets::install(Safe::new(config).with_file(file()));
        db
    }

    /// Answers the master-password prompt once, like the UI: `password`
    /// unlocks, `None` is "Not now". Join the thread, then read how often it was asked.
    fn answer_unlock_prompt(
        password: Option<&'static str>,
    ) -> (Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let a = asked.clone();
        netsec::set_unlock_handler(|| {});
        let answering = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline && a.load(Ordering::SeqCst) == 0 {
                if netsec::unlock_wanted() {
                    a.fetch_add(1, Ordering::SeqCst);
                    if let Some(pw) = password {
                        rustpy_secrets::unlock(pw).unwrap();
                    }
                    netsec::unlock_answered();
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        (asked, answering)
    }

    #[test]
    fn a_locked_database_asks_for_the_master_password_and_never_falls_back_to_plain_text() {
        if crate::netsec::isolated_unlock_test("deploy_ui::tests::a_locked_database_asks_for_the_master_password_and_never_falls_back_to_plain_text") { return; }
        let _g = crate::netsec::safe_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = DeploymentConfig::default();
        cfg.servers
            .push(Server::ftp("f", "ftp.example.com", "bob", None, "/"));
        cfg.save(dir.path()).unwrap();
        let file_text = || std::fs::read_to_string(DeploymentConfig::path(dir.path())).unwrap();
        let message = |r: &JobResult| match r {
            JobResult::Message(m, _) => m.clone(),
            _ => String::new(),
        };

        // Save, "Not now": the typed password is used this session and stored after a
        // later unlock, never written into deployment.json.
        install_locked_safe(dir.path(), "a", &[]);
        let (asked, answering) = answer_unlock_prompt(None);
        let result = store_passwords(vec![(KEY.into(), Some("typed-pw".into()), true)], None);
        answering.join().unwrap();
        assert_eq!(
            asked.load(Ordering::SeqCst),
            1,
            "the master password was asked for"
        );
        assert!(
            message(&result).contains("saved once you unlock the database"),
            "{}",
            message(&result)
        );
        assert!(!file_text().contains("typed-pw"), "{}", file_text());
        assert_eq!(
            rustpy_secrets::get(KEY).unwrap().as_deref(),
            Some("typed-pw"),
            "kept for the session"
        );
        assert_eq!(
            netsec::take_stores_after_unlock(),
            vec![SecretOp::Store {
                key: KEY.into(),
                secret: "typed-pw".into()
            }]
        );

        // Save, unlocked when asked: the password lands in the safe.
        let db = install_locked_safe(dir.path(), "b", &[]);
        let (asked, answering) = answer_unlock_prompt(Some("master"));
        assert!(matches!(
            store_passwords(vec![(KEY.into(), Some("typed-pw".into()), true)], None),
            JobResult::Done
        ));
        answering.join().unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(!file_text().contains("typed-pw"));
        let reopened =
            EncryptedFile::with_iterations(db.join("passwords.db"), db.join("passwords.key"), 1000);
        reopened.unlock("master").unwrap();
        assert_eq!(reopened.get(KEY).unwrap().as_deref(), Some("typed-pw"));

        // A transfer, unlocked when asked: it gets the saved password.
        let server = DeploymentConfig::load(dir.path()).unwrap().servers[0].clone();
        install_locked_safe(dir.path(), "c", &[(KEY, "saved-pw")]);
        let (asked, answering) = answer_unlock_prompt(Some("master"));
        let (with, locked) = with_stored_password(server.clone());
        answering.join().unwrap();
        let ServerKind::Ftp { password, .. } = with.kind else {
            panic!("ftp")
        };
        assert_eq!(
            (password.as_deref(), locked, asked.load(Ordering::SeqCst)),
            (Some("saved-pw"), false, 1)
        );

        // A transfer, "Not now": it tries without, and a failure says why.
        install_locked_safe(dir.path(), "d", &[(KEY, "saved-pw")]);
        let (asked, answering) = answer_unlock_prompt(None);
        let (without, locked) = with_stored_password(server);
        answering.join().unwrap();
        let ServerKind::Ftp { password, .. } = &without.kind else {
            panic!("ftp")
        };
        assert_eq!(
            (password, locked, asked.load(Ordering::SeqCst)),
            (&None, true, 1)
        );
        let failing = WithoutSavedPassword(Box::new(Failing));
        let e = rustpy_deploy::Transport::test_connection(&failing)
            .unwrap_err()
            .to_string();
        assert!(
            e.starts_with("530 Login incorrect") && e.contains("password database is locked"),
            "{e}"
        );
        assert_eq!(
            rustpy_deploy::Transport::describe(&failing),
            "ftp://bob@ftp.example.com:21"
        );
        netsec::clear_unlock_handler();
        rustpy_secrets::install(Safe::new(SafeConfig::memory()));
    }

    /// A transport whose every operation fails like an FTP login without password.
    struct Failing;

    impl rustpy_deploy::Transport for Failing {
        fn upload(&self, _: &Path, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("530 Login incorrect")
        }
        fn download(&self, _: &str, _: &Path) -> anyhow::Result<()> {
            anyhow::bail!("530 Login incorrect")
        }
        fn list(&self, _: &str) -> anyhow::Result<Vec<RemoteEntry>> {
            anyhow::bail!("530 Login incorrect")
        }
        fn delete(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("530 Login incorrect")
        }
        fn mkdirs(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("530 Login incorrect")
        }
        fn test_connection(&self) -> anyhow::Result<String> {
            anyhow::bail!("530 Login incorrect")
        }
        fn describe(&self) -> String {
            "ftp://bob@ftp.example.com:21".into()
        }
    }
}
