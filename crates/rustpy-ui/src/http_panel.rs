//! HTTP Client tool window: run requests from `.http` files, show responses and history.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::Receiver;
use egui::Sense;
use rustpy_http::{HistoryEntry, HttpRequest, HttpResponse};

use crate::theme::UiTheme;

pub enum HttpEvent {
    Status(String),
    Navigate(PathBuf, usize),
}

#[derive(Default)]
pub struct HttpPanel {
    pub env_name: String,
    pub env_names: Vec<String>,
    pub env_dir: Option<PathBuf>,
    pending: Option<(HttpRequest, Receiver<HttpResponse>)>,
    pub last_request: Option<HttpRequest>,
    pub response: Option<HttpResponse>,
    pub history: Vec<HistoryEntry>,
    pub show_headers: bool,
    pub requests: Vec<HttpRequest>,
    pub requests_path: Option<PathBuf>,
}

impl HttpPanel {
    pub fn is_running(&self) -> bool {
        self.pending.is_some()
    }

    /// Refreshes the request list and environments for a `.http` file.
    pub fn set_file(&mut self, path: &Path, text: &str) {
        self.requests = rustpy_http::parse(text);
        self.requests_path = Some(path.to_path_buf());
        if let Some(dir) = path.parent() {
            self.env_dir = Some(dir.to_path_buf());
            self.env_names = rustpy_http::list_env_names(dir);
            if self.env_name.is_empty() {
                if let Some(first) = self.env_names.first() {
                    self.env_name = first.clone();
                }
            }
        }
    }

    /// Runs the request whose block contains `line` (0-based).
    pub fn run_at_line(&mut self, text: &str, line: usize, project_root: &Path) -> Option<String> {
        let req = self
            .requests
            .iter()
            .find(|r| {
                let start = r.line.saturating_sub(1);
                let end = text[..usize::from(r.range.end()).min(text.len())]
                    .matches('\n')
                    .count();
                line >= start && line <= end
            })
            .cloned()?;
        self.run(req, text, project_root);
        None
    }

    pub fn run(&mut self, req: HttpRequest, text: &str, project_root: &Path) {
        let mut vars: HashMap<String, String> = rustpy_http::file_variables(text);
        if let Some(dir) = &self.env_dir {
            if !self.env_name.is_empty() {
                for (k, v) in rustpy_http::load_env(dir, &self.env_name) {
                    vars.insert(k, v);
                }
            }
        }
        let resolved = rustpy_http::resolve_request(&req, &vars);
        let base = self
            .env_dir
            .clone()
            .unwrap_or_else(|| project_root.to_path_buf());
        let rx = rustpy_http::execute_async(resolved.clone(), base, Duration::from_secs(30));
        self.pending = Some((resolved, rx));
        self.response = None;
    }

    pub fn poll(&mut self, project_root: &Path) -> bool {
        let Some((req, rx)) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Ok(resp) => {
                let req = req.clone();
                let _ = rustpy_http::append_history(project_root, &req, &resp);
                self.history = rustpy_http::load_history(project_root, 50);
                self.last_request = Some(req);
                self.response = Some(resp);
                self.pending = None;
                true
            }
            Err(_) => false,
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        mono: egui::FontId,
        project_root: &Path,
    ) -> Vec<HttpEvent> {
        let mut events = Vec::new();
        if self.history.is_empty() {
            self.history = rustpy_http::load_history(project_root, 50);
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("HTTP Client").strong());
            ui.label("Environment:");
            let current = if self.env_name.is_empty() {
                "<none>".to_string()
            } else {
                self.env_name.clone()
            };
            egui::ComboBox::from_id_salt("http_env")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.env_name.is_empty(), "<none>")
                        .clicked()
                    {
                        self.env_name.clear();
                    }
                    let names = self.env_names.clone();
                    for n in names {
                        if ui.selectable_label(self.env_name == n, &n).clicked() {
                            self.env_name = n;
                        }
                    }
                });
            if self.is_running() {
                ui.label(egui::RichText::new("Sending…").color(theme.warning));
                ui.ctx().request_repaint_after(Duration::from_millis(80));
            }
            ui.toggle_value(&mut self.show_headers, "Headers");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("Click ▶ in the gutter of a .http file to send a request")
                        .color(theme.text_dim)
                        .small(),
                );
            });
        });
        ui.separator();
        egui::Panel::left("http_requests")
            .resizable(true)
            .default_size(320.0)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Requests").strong());
                if self.requests.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "Open a .http file: requests separated by ### appear here.",
                        )
                        .color(theme.text_dim),
                    );
                }
                let reqs = self.requests.clone();
                let path = self.requests_path.clone();
                for r in &reqs {
                    let label = format!("{} {}", r.method, r.url);
                    let resp = ui.add(
                        egui::Label::new(
                            egui::RichText::new(r.name.clone().unwrap_or(label.clone()))
                                .color(theme.text),
                        )
                        .sense(Sense::click()),
                    );
                    if resp.clicked() {
                        if let Some(p) = &path {
                            events.push(HttpEvent::Navigate(p.clone(), r.line));
                        }
                    }
                    resp.on_hover_text(label);
                }
                ui.separator();
                ui.label(egui::RichText::new("History").strong());
                egui::ScrollArea::vertical()
                    .id_salt("http_history")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for h in &self.history {
                            let color = if h.error.is_some() {
                                theme.error
                            } else if (200..300).contains(&h.status) {
                                theme.success
                            } else {
                                theme.warning
                            };
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(h.status.to_string())
                                        .color(color)
                                        .monospace(),
                                );
                                ui.label(
                                    egui::RichText::new(format!("{} {}", h.method, h.url))
                                        .color(theme.text_dim)
                                        .small(),
                                );
                                ui.label(
                                    egui::RichText::new(format!("{} ms", h.elapsed_ms))
                                        .color(theme.text_dim)
                                        .small(),
                                );
                            });
                        }
                    });
            });
        egui::ScrollArea::both()
            .id_salt("http_response")
            .auto_shrink([false, false])
            .show(ui, |ui| match &self.response {
                Some(resp) => {
                    if let Some(req) = &self.last_request {
                        ui.label(
                            egui::RichText::new(format!("{} {}", req.method, req.url))
                                .color(theme.text_dim),
                        );
                    }
                    let color = if resp.error.is_some() {
                        theme.error
                    } else if resp.is_success() {
                        theme.success
                    } else {
                        theme.warning
                    };
                    ui.label(
                        egui::RichText::new(format!(
                            "{}  ·  {} ms  ·  {} bytes  ·  {}",
                            resp.status_line(),
                            resp.elapsed.as_millis(),
                            resp.size,
                            resp.content_type
                        ))
                        .color(color)
                        .strong(),
                    );
                    if let Some(e) = &resp.error {
                        ui.colored_label(theme.error, e);
                    }
                    if self.show_headers {
                        for (k, v) in &resp.headers {
                            ui.label(
                                egui::RichText::new(format!("{k}: {v}"))
                                    .font(mono.clone())
                                    .color(theme.text_dim),
                            );
                        }
                        ui.separator();
                    }
                    ui.label(
                        egui::RichText::new(&resp.body)
                            .font(mono.clone())
                            .color(theme.text),
                    );
                }
                None => {
                    ui.label(
                        egui::RichText::new(if self.is_running() {
                            "Waiting for the response…"
                        } else {
                            "No response yet"
                        })
                        .color(theme.text_dim),
                    );
                }
            });
        if let Some(e) = self.response.as_ref().and_then(|r| r.error.clone()) {
            let _ = e;
        }
        events
    }
}
