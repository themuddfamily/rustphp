//! Tools › Deployment: server configuration, upload/download, Sync with
//! Deployed, automatic upload on save and a remote host browser, on top of
//! `rustpy-deploy`. Every transfer runs on a worker thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

use egui::{Align2, RichText, Vec2};
use rustpy_deploy::{AutoUpload, DeploymentConfig, Mapping, RemoteEntry, Server, ServerKind, SyncAction, SyncDirection, SyncItem};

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
}

struct Job {
    label: String,
    rx: Receiver<JobResult>,
}

struct ConfigState {
    config: DeploymentConfig,
    selected: usize,
    errors: Vec<String>,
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
        self.jobs.push(Job { label: label.into(), rx });
    }

    fn server_or_default(root: &Path, name: Option<&str>) -> Result<(DeploymentConfig, Server), String> {
        let cfg = DeploymentConfig::load(root).map_err(|e| e.to_string())?;
        let server = match name {
            Some(n) => cfg.server(n).cloned(),
            None => cfg.default_server_entry().cloned(),
        };
        match server {
            Some(s) => Ok((cfg, s)),
            None => Err("No deployment server is configured (Tools › Deployment › Configuration…)".into()),
        }
    }

    pub fn open_config(&mut self, root: &Path) {
        let config = DeploymentConfig::load_or_default(root);
        self.config_dialog = Some(ConfigState { config, selected: 0, errors: Vec::new() });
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
            let transport = match rustpy_deploy::transport_for(&server) {
                Ok(t) => t,
                Err(e) => return JobResult::Message(format!("Upload failed: {e}"), false),
            };
            let results = rustpy_deploy::upload_paths(transport.as_ref(), &server, &root, &paths, |_, _, _| {});
            let failed: Vec<String> = results.iter().filter_map(|(p, r)| r.as_ref().err().map(|e| format!("{}: {e}", p.display()))).collect();
            if failed.is_empty() {
                JobResult::Message(format!("Uploaded {} file(s) to {}", results.len(), server.name), false)
            } else {
                JobResult::Message(format!("Upload to {}: {} failed — {}", server.name, failed.len(), failed.join("; ")), false)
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
            let transport = match rustpy_deploy::transport_for(&server) {
                Ok(t) => t,
                Err(e) => return JobResult::Message(format!("Download failed: {e}"), false),
            };
            let results = rustpy_deploy::download_paths(transport.as_ref(), &server, &root, &paths, &cfg.excluded, |_, _, _| {});
            let failed = results.iter().filter(|(_, r)| r.is_err()).count();
            JobResult::Message(format!("Downloaded {} file(s) from {}{}", results.len() - failed, server.name, if failed > 0 { format!(", {failed} failed") } else { String::new() }), true)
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
                let transport = match rustpy_deploy::transport_for(&server) {
                    Ok(t) => t,
                    Err(e) => return JobResult::Message(format!("Automatic upload failed: {e}"), false),
                };
                let results = rustpy_deploy::upload_paths(transport.as_ref(), &server, &root, &[file], |_, _, _| {});
                match results.iter().find_map(|(_, r)| r.as_ref().err()) {
                    Some(e) => JobResult::Message(format!("Automatic upload to {} failed: {e}", server.name), false),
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
        self.sync_dialog = Some(SyncState { server: server.name.clone(), direction: SyncDirection::Both, items: None, error: None });
        self.plan(root, server, cfg.excluded, SyncDirection::Both);
        None
    }

    fn plan(&mut self, root: &Path, server: Server, excluded: Vec<String>, direction: SyncDirection) {
        let root = root.to_path_buf();
        self.spawn(format!("Comparing with {}", server.name), move || {
            let res = rustpy_deploy::transport_for(&server).map_err(|e| e.to_string()).and_then(|t| rustpy_deploy::plan_server_sync(t.as_ref(), &server, &root, &excluded, direction).map_err(|e| e.to_string()));
            JobResult::Plan(res)
        });
    }

    pub fn open_browser(&mut self, root: &Path) -> Option<String> {
        let (_, server) = match Self::server_or_default(root, None) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        let dir = server.root_path.clone();
        self.browser = Some(BrowseState { server: server.name.clone(), dir: dir.clone(), entries: Vec::new(), error: None });
        self.list(server, dir);
        None
    }

    fn list(&mut self, server: Server, dir: String) {
        self.spawn(format!("Listing {dir}"), move || {
            let res = rustpy_deploy::transport_for(&server).map_err(|e| e.to_string()).and_then(|t| t.list(&dir).map_err(|e| e.to_string()));
            JobResult::Listing(dir, res)
        });
    }

    /// Draws the open dialogs and collects finished jobs.
    pub fn ui(&mut self, ctx: &egui::Context, theme: &UiTheme, root: Option<&Path>) -> Vec<DeployEvent> {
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
                            Ok(items) => s.items = Some(items.into_iter().map(|i| { let on = matches!(i.action, SyncAction::Upload | SyncAction::Download); (i, on) }).collect()),
                            Err(e) => s.error = Some(e),
                        }
                    }
                }
                JobResult::Listing(dir, res) => {
                    if let Some(b) = &mut self.browser {
                        if b.dir == dir {
                            match res {
                                Ok(mut entries) => {
                                    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
                                    b.entries = entries;
                                    b.error = None;
                                }
                                Err(e) => b.error = Some(e),
                            }
                        }
                    }
                }
            }
        }
        let Some(root) = root else { return events };
        self.config_window(ctx, theme, root, &mut events);
        self.sync_window(ctx, theme, root, &mut events);
        self.browser_window(ctx, theme, root, &mut events);
        events
    }

    fn config_window(&mut self, ctx: &egui::Context, theme: &UiTheme, root: &Path, events: &mut Vec<DeployEvent>) {
        let Some(st) = &mut self.config_dialog else { return };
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
                        ServerKind::Ftp { host, port, user, password } => {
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
                            let mut t = password.clone().unwrap_or_default();
                            if ui.add(egui::TextEdit::singleline(&mut t).password(true).hint_text("~/.netrc when empty")).changed() {
                                *password = if t.is_empty() { None } else { Some(t) };
                            }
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
                if s.has_plaintext_password() {
                    ui.colored_label(theme.warning, rustpy_deploy::PLAINTEXT_PASSWORD_WARNING);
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
            self.spawn(format!("Testing {}", server.name), move || match rustpy_deploy::transport_for(&server).and_then(|t| t.test_connection()) {
                Ok(m) => JobResult::Message(format!("{}: connection OK — {m}", server.name), false),
                Err(e) => JobResult::Message(format!("{}: connection failed — {e}", server.name), false),
            });
        }
        let Some(st) = &mut self.config_dialog else { return };
        if save {
            if st.config.default_server.is_none() {
                st.config.default_server = st.config.servers.first().map(|s| s.name.clone());
            }
            st.errors = st.config.validate();
            if st.errors.is_empty() {
                match st.config.save(root) {
                    Ok(()) => {
                        events.push(DeployEvent::Status("Deployment configuration saved".into()));
                        self.config_dialog = None;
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

    fn sync_window(&mut self, ctx: &egui::Context, theme: &UiTheme, root: &Path, events: &mut Vec<DeployEvent>) {
        let Some(st) = &mut self.sync_dialog else { return };
        let mut open = true;
        let mut run = false;
        let mut replan: Option<SyncDirection> = None;
        let busy = !self.jobs.is_empty();
        egui::Window::new(format!("Sync with {}", st.server)).collapsible(false).resizable(true).default_size([720.0, 440.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (label, d) in [("Both ways", SyncDirection::Both), ("Upload only", SyncDirection::Upload), ("Download only", SyncDirection::Download)] {
                    if ui.selectable_label(st.direction == d, label).clicked() && st.direction != d {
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
                    ui.label(RichText::new("Comparing local files with the server…").color(theme.text_dim));
                }
                Some(items) if items.is_empty() => {
                    ui.label(RichText::new("Everything is in sync.").color(theme.success));
                }
                Some(items) => {
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        egui::Grid::new("sync_grid").striped(true).spacing([12.0, 3.0]).show(ui, |ui| {
                            ui.label("");
                            ui.label(RichText::new("File").strong());
                            ui.label(RichText::new("Action").strong());
                            ui.label(RichText::new("Local / remote size").strong());
                            ui.end_row();
                            for (item, on) in items.iter_mut() {
                                ui.checkbox(on, "");
                                ui.label(&item.rel_path);
                                let mut action = item.action;
                                egui::ComboBox::from_id_salt(("sync_action", &item.rel_path)).selected_text(format!("{action:?}")).show_ui(ui, |ui| {
                                    for a in [SyncAction::Upload, SyncAction::Download, SyncAction::Skip, SyncAction::DeleteRemote] {
                                        let allowed = match a {
                                            SyncAction::Upload => item.exists_locally(),
                                            SyncAction::Download | SyncAction::DeleteRemote => item.exists_remotely(),
                                            _ => true,
                                        };
                                        if allowed && ui.selectable_label(action == a, format!("{a:?}")).clicked() {
                                            action = a;
                                        }
                                    }
                                });
                                if action != item.action {
                                    item.action = action;
                                    *on = matches!(action, SyncAction::Upload | SyncAction::Download | SyncAction::DeleteRemote);
                                }
                                let fmt = |s: Option<u64>| s.map(|b| format!("{b} B")).unwrap_or_else(|| "—".into());
                                ui.label(RichText::new(format!("{} / {}", fmt(item.local_size), fmt(item.remote_size))).color(theme.text_dim).small());
                                ui.end_row();
                            }
                        });
                    });
                    let n = items.iter().filter(|(i, on)| *on && matches!(i.action, SyncAction::Upload | SyncAction::Download | SyncAction::DeleteRemote)).count();
                    ui.horizontal(|ui| {
                        if ui.add_enabled(n > 0 && !busy, egui::Button::new(format!("Synchronize {n} item(s)"))).clicked() {
                            run = true;
                        }
                        if items.iter().any(|(i, on)| *on && i.action == SyncAction::DeleteRemote) {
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
            let chosen: Vec<SyncItem> = self.sync_dialog.as_ref().and_then(|s| s.items.as_ref()).map(|items| items.iter().filter(|(_, on)| *on).map(|(i, _)| i.clone()).collect()).unwrap_or_default();
            if let Ok((_, server)) = Self::server_or_default(root, Some(&server_name)) {
                let root_c = root.to_path_buf();
                self.spawn(format!("Synchronizing with {}", server.name), move || {
                    let transport = match rustpy_deploy::transport_for(&server) {
                        Ok(t) => t,
                        Err(e) => return JobResult::Message(format!("Sync failed: {e}"), false),
                    };
                    let results = rustpy_deploy::execute_sync(transport.as_ref(), &server, &root_c, &chosen, |_, _, _| {});
                    let failed: Vec<String> = results.iter().filter_map(|(p, r)| r.as_ref().err().map(|e| format!("{}: {e}", p.display()))).collect();
                    JobResult::Message(if failed.is_empty() { format!("Synchronized {} item(s) with {}", results.len(), server.name) } else { format!("Sync with {}: {} failed — {}", server.name, failed.len(), failed.join("; ")) }, true)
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

    fn browser_window(&mut self, ctx: &egui::Context, theme: &UiTheme, root: &Path, events: &mut Vec<DeployEvent>) {
        let Some(st) = &mut self.browser else { return };
        let mut open = true;
        let mut go: Option<String> = None;
        let mut download: Option<String> = None;
        egui::Window::new(format!("Remote Host: {}", st.server)).collapsible(false).resizable(true).default_size([560.0, 420.0]).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Up").clicked() {
                    go = Some(rustpy_deploy::remote_parent(&st.dir).unwrap_or_else(|| "/".into()));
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
                            ui.label(RichText::new(format!("{} B", e.size)).color(theme.text_dim).small());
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
                        self.spawn(label, move || match rustpy_deploy::transport_for(&server).and_then(|t| t.download(&remote, &local)) {
                            Ok(()) => JobResult::Message(format!("Downloaded {}", local.display()), true),
                            Err(e) => JobResult::Message(format!("Download failed: {e}"), false),
                        });
                    }
                    None => events.push(DeployEvent::Status(format!("{remote} is outside the deployment mappings"))),
                }
            }
        }
        if !open {
            self.browser = None;
        }
    }
}
