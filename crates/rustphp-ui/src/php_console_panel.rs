//! PHP Console tool window (roadmap "PHP console (P5, opt)"): a REPL running
//! `php -a`, PsySH or Laravel Tinker through [`rustphp_console::php`] with
//! the project's (local or remote) interpreter.
//!
//! * Enter runs the prompt (Shift+Enter inserts a newline), Up/Down walk the
//!   per-project input history (`.rustphp/php-console-history.txt`).
//! * Tab / Ctrl+Space complete: through PsySH's completion engine when the
//!   backend offers it, otherwise from the fallback the app supplies (the
//!   PHP index: classes, functions, constants, and `$variables` seen in the
//!   session's input).
//! * "Execute Selection in PHP Console" queues editor text; input sent while
//!   the backend is busy runs after the current evaluation.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Vec2};
use rustphp_console::php::{
    completion_prefix, PhpConsoleBackend, PhpConsoleEvent, PhpConsoleLaunch, PhpConsoleSession,
    PhpVar,
};
use rustphp_console::History;

use crate::a11y::AccessibleCombo;
use crate::theme::UiTheme;

const MAX_LINES: usize = 5000;
const MAX_COMPLETIONS_SHOWN: usize = 12;

/// A line of the console transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineKind {
    Input,
    Output,
    Stderr,
    Info,
}

/// What the app must do for the panel after a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhpConsoleRequest {
    /// Start (or restart) the backend with the panel's current choices.
    Start,
    /// Complete `prefix` from the IDE's own symbol knowledge (the backend
    /// has no completion protocol).
    FallbackCompletion { prefix: String, id: u64 },
    /// Persist the backend / interpreter choice.
    SavePrefs,
}

struct Completion {
    id: u64,
    /// The word the candidates replace (end of the input).
    prefix: String,
}

#[derive(Default)]
pub struct PhpConsolePanel {
    pub session: Option<PhpConsoleSession>,
    pub lines: Vec<(LineKind, String)>,
    pub input: String,
    pub history: History,
    /// The chosen backend; `None` = detect per project.
    pub backend: Option<PhpConsoleBackend>,
    /// The backend in use (set when the session starts).
    pub running_backend: Option<PhpConsoleBackend>,
    /// The chosen interpreter name; `None` = the project interpreter.
    pub interpreter: Option<String>,
    /// Interpreter names offered in the toolbar (the project's list).
    pub interpreters: Vec<String>,
    /// Backends available for the project (Tinker needs `artisan`, …).
    pub available: Vec<PhpConsoleBackend>,
    /// Banner shown in the toolbar (backend, version, interpreter).
    pub status: String,
    pub focused: bool,
    want_focus: bool,
    /// Code queued while the backend is busy or starting.
    queue: VecDeque<String>,
    /// Ids of `exec`s the panel waits for (for the "running…" marker).
    busy: bool,
    completion: Option<Completion>,
    completions: Vec<String>,
    completion_selected: usize,
    completion_visible: bool,
    /// `$variables` assigned in this session's input (fallback completion).
    seen_variables: Vec<String>,
    pub vars: Vec<PhpVar>,
    pub show_vars: bool,
    vars_request: Option<u64>,
    /// The backend offers completion (helper `ready`).
    backend_completion: bool,
    requests: Vec<PhpConsoleRequest>,
    /// The project the history and preferences belong to.
    project: Option<PathBuf>,
    scroll_to_end: bool,
    /// Protocol-level `exec` id of the most recent input, for `Result` matching.
    last_exec: Option<u64>,
    /// The last transcript line is output without a line break yet.
    output_open: bool,
}

impl PhpConsolePanel {
    /// Binds the panel to a project: loads its history and preferences.
    pub fn bind_project(&mut self, root: Option<&Path>, psysh_phar: Option<&Path>) {
        if self.project.as_deref() == root && self.project.is_some() {
            return;
        }
        self.project = root.map(Path::to_path_buf);
        match root {
            Some(root) => {
                let dir = root.join(".rustphp");
                self.history = History::load_named(&dir, rustphp_console::php::HISTORY_FILE);
                let prefs = rustphp_console::php::PhpConsolePrefs::load(&dir);
                self.backend = prefs
                    .backend
                    .as_deref()
                    .and_then(PhpConsoleBackend::from_id);
                self.interpreter = prefs.interpreter;
                self.available = PhpConsoleBackend::ALL
                    .into_iter()
                    .filter(|backend| backend.available(root, psysh_phar))
                    .collect();
            }
            None => {
                self.history = History::in_memory();
                self.available = vec![PhpConsoleBackend::Interactive];
            }
        }
    }

    /// The backend to start: the choice, or the project's detected one.
    pub fn effective_backend(&self, root: &Path, psysh_phar: Option<&Path>) -> PhpConsoleBackend {
        self.backend
            .filter(|backend| backend.available(root, psysh_phar))
            .unwrap_or_else(|| PhpConsoleBackend::detect(root, psysh_phar))
    }

    pub fn prefs(&self) -> rustphp_console::php::PhpConsolePrefs {
        rustphp_console::php::PhpConsolePrefs {
            backend: self.backend.map(|backend| backend.id().to_string()),
            interpreter: self.interpreter.clone(),
        }
    }

    /// Requests collected during the last frame.
    pub fn take_requests(&mut self) -> Vec<PhpConsoleRequest> {
        std::mem::take(&mut self.requests)
    }

    pub fn request_start(&mut self) {
        if !self.requests.contains(&PhpConsoleRequest::Start) {
            self.requests.push(PhpConsoleRequest::Start);
        }
    }

    pub fn request_focus(&mut self) {
        self.want_focus = true;
    }

    pub fn is_running(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.is_running())
    }

    /// Replaces the session with a freshly started backend.
    pub fn attach(
        &mut self,
        session: PhpConsoleSession,
        backend: PhpConsoleBackend,
        interpreter_label: &str,
    ) {
        // Input queued before the start (Execute Selection on a stopped
        // console) runs on the new session.
        let queued = std::mem::take(&mut self.queue);
        self.stop();
        self.queue = queued;
        self.push_line(
            LineKind::Info,
            format!("{} — {}", backend.label(), session.launch().display()),
        );
        self.status = format!("{} · {interpreter_label}", backend.label());
        self.running_backend = Some(backend);
        self.backend_completion = false;
        self.busy = false;
        self.session = Some(session);
        self.want_focus = true;
    }

    /// Reports a start failure in the transcript.
    pub fn report_start_error(&mut self, error: &str) {
        self.push_line(LineKind::Stderr, error.to_string());
        self.status = "not running".into();
    }

    pub fn stop(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.stop();
            self.push_line(LineKind::Info, "Console stopped".into());
        }
        self.busy = false;
        self.queue.clear();
        self.running_backend = None;
        self.vars.clear();
    }

    fn push_line(&mut self, kind: LineKind, text: String) {
        if kind == LineKind::Output {
            // Output arrives in chunks: an unterminated chunk continues on
            // the next one.
            let mut rest = text.as_str();
            while !rest.is_empty() {
                let (line, terminated, next) = match rest.find('\n') {
                    Some(i) => (&rest[..i], true, &rest[i + 1..]),
                    None => (rest, false, ""),
                };
                match self.lines.last_mut() {
                    Some((LineKind::Output, last)) if self.output_open => last.push_str(line),
                    _ => self.lines.push((LineKind::Output, line.to_string())),
                }
                self.output_open = !terminated;
                rest = next;
            }
        } else {
            self.output_open = false;
            for line in text.lines() {
                self.lines.push((kind.clone(), line.to_string()));
            }
        }
        if self.lines.len() > MAX_LINES {
            let excess = self.lines.len() - MAX_LINES;
            self.lines.drain(..excess);
        }
        self.scroll_to_end = true;
    }

    /// Submits `code` (from the prompt or the editor); queued while busy.
    pub fn execute(&mut self, code: &str) {
        let code = code.trim_end_matches('\n');
        if code.trim().is_empty() {
            return;
        }
        self.history.push(code);
        self.note_variables(code);
        if self.session.as_ref().is_none_or(|s| !s.is_running()) {
            self.queue.push_back(code.to_string());
            self.request_start();
            return;
        }
        if self.busy {
            self.queue.push_back(code.to_string());
            return;
        }
        self.send(code);
    }

    fn send(&mut self, code: &str) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        for (i, line) in code.lines().enumerate() {
            let prompt = if i == 0 { ">>> " } else { "... " };
            self.lines
                .push((LineKind::Input, format!("{prompt}{line}")));
        }
        self.output_open = false;
        let id = session.exec(code);
        self.last_exec = Some(id);
        self.busy = true;
        self.scroll_to_end = true;
    }

    fn note_variables(&mut self, code: &str) {
        let bytes = code.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'$' {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start && (bytes[start].is_ascii_alphabetic() || bytes[start] == b'_') {
                    let name = &code[start..end];
                    if !self.seen_variables.iter().any(|v| v == name) {
                        self.seen_variables.push(name.to_string());
                    }
                }
                i = end.max(i + 1);
            } else {
                i += 1;
            }
        }
    }

    /// `$variables` typed in this session (fallback completion source).
    pub fn seen_variables(&self) -> &[String] {
        &self.seen_variables
    }

    /// Delivers fallback completion candidates for request `id`.
    pub fn offer_completions(&mut self, id: u64, items: Vec<String>) {
        if self.completion.as_ref().is_some_and(|c| c.id == id) {
            self.show_completions(items);
        }
    }

    fn show_completions(&mut self, items: Vec<String>) {
        let prefix = self
            .completion
            .as_ref()
            .map(|c| c.prefix.clone())
            .unwrap_or_default();
        let mut items: Vec<String> = items.into_iter().filter(|item| !item.is_empty()).collect();
        items.dedup();
        if items.len() == 1 && items[0] == prefix {
            items.clear();
        }
        self.completions = items;
        self.completion_selected = 0;
        self.completion_visible = !self.completions.is_empty();
    }

    fn accept_completion(&mut self, index: usize) {
        let Some(candidate) = self.completions.get(index).cloned() else {
            return;
        };
        let prefix_len = self
            .completion
            .as_ref()
            .map(|c| c.prefix.len())
            .unwrap_or(0);
        let keep = self.input.len().saturating_sub(prefix_len);
        self.input.truncate(keep);
        self.input.push_str(&candidate);
        self.completion_visible = false;
        self.completions.clear();
        self.completion = None;
    }

    pub fn completion_visible(&self) -> bool {
        self.completion_visible && !self.completions.is_empty()
    }

    pub fn completions(&self) -> &[String] {
        &self.completions
    }

    /// Completes the prompt: through the backend, or the fallback request.
    pub fn request_completion(&mut self) {
        let prefix = completion_prefix(&self.input).to_string();
        let cursor = self.input.chars().count();
        let id = match self.session.as_mut() {
            Some(session) if self.backend_completion => session.complete(&self.input, cursor),
            _ => None,
        };
        match id {
            Some(id) => self.completion = Some(Completion { id, prefix }),
            None => {
                // Fallback: an id of our own; the app answers from the index.
                let id = u64::MAX - self.lines.len() as u64;
                self.completion = Some(Completion {
                    id,
                    prefix: prefix.clone(),
                });
                let line = self.input.clone();
                let variable = line
                    .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_')
                    .ends_with('$');
                if variable {
                    let items: Vec<String> = self
                        .seen_variables
                        .iter()
                        .filter(|v| v.starts_with(&prefix))
                        .cloned()
                        .collect();
                    self.show_completions(items);
                } else if !prefix.is_empty() {
                    self.requests
                        .push(PhpConsoleRequest::FallbackCompletion { prefix, id });
                }
            }
        }
    }

    /// Drains backend events into the transcript. Returns true when
    /// something changed (repaint).
    pub fn poll(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        let events = session.poll();
        if events.is_empty() {
            return false;
        }
        for event in events {
            match event {
                PhpConsoleEvent::Ready {
                    backend,
                    version,
                    php,
                    completion,
                } => {
                    self.backend_completion = completion;
                    let label = PhpConsoleBackend::from_id(&backend)
                        .map(PhpConsoleBackend::label)
                        .unwrap_or(backend.as_str())
                        .to_string();
                    self.push_line(
                        LineKind::Info,
                        format!(
                            "{label} {version} (PHP {php}){}",
                            if completion {
                                ", completion through PsySH"
                            } else {
                                ""
                            }
                        ),
                    );
                    if let Some(running) = PhpConsoleBackend::from_id(&backend) {
                        if Some(running) != self.running_backend {
                            // The helper fell back (e.g. Tinker without Laravel).
                            self.running_backend = Some(running);
                        }
                    }
                }
                PhpConsoleEvent::Output(text) => self.push_line(LineKind::Output, text),
                PhpConsoleEvent::Stderr(text) => self.push_line(LineKind::Stderr, text),
                PhpConsoleEvent::Result { id, ok } => {
                    if self.last_exec == Some(id) {
                        self.busy = false;
                        self.output_open = false;
                        if !ok
                            && self
                                .lines
                                .last()
                                .is_some_and(|(k, _)| *k == LineKind::Input)
                        {
                            self.push_line(LineKind::Stderr, "(error)".into());
                        }
                        if self.show_vars {
                            if let Some(session) = self.session.as_mut() {
                                self.vars_request = session.request_vars();
                            }
                        }
                    }
                }
                PhpConsoleEvent::Completions { id, items } => {
                    if self.completion.as_ref().is_some_and(|c| c.id == id) {
                        self.show_completions(items);
                    }
                }
                PhpConsoleEvent::Vars { id, items } => {
                    if self.vars_request == Some(id) {
                        self.vars = items;
                    }
                }
                PhpConsoleEvent::Error(message) => self.push_line(LineKind::Stderr, message),
                PhpConsoleEvent::Exited(code) => {
                    self.busy = false;
                    self.push_line(
                        LineKind::Info,
                        match code {
                            Some(code) => format!("Process finished with exit code {code}"),
                            None => "Process terminated".into(),
                        },
                    );
                    self.status = "not running".into();
                }
            }
        }
        // Run queued input once the backend is idle.
        if !self.busy && self.session.as_ref().is_some_and(|s| s.is_running()) {
            if let Some(code) = self.queue.pop_front() {
                self.send(&code);
            }
        }
        true
    }

    fn submit(&mut self) {
        let code = std::mem::take(&mut self.input);
        self.history.reset_cursor();
        self.completion_visible = false;
        self.execute(&code);
    }

    /// The transcript as plain text (tests, "Copy all").
    pub fn transcript(&self) -> String {
        self.lines
            .iter()
            .map(|(_, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, mono: egui::FontId) {
        let input_id = ui.make_persistent_id("php_console_prompt");
        // Toolbar.
        ui.horizontal(|ui| {
            let current = self.backend;
            egui::ComboBox::from_id_salt("php_console_backend")
                .selected_text(match current {
                    Some(backend) => backend.label(),
                    None => "Auto",
                })
                .show_ui(ui, |ui| {
                    if ui.selectable_label(current.is_none(), "Auto").clicked() {
                        self.backend = None;
                    }
                    for backend in PhpConsoleBackend::ALL {
                        let enabled = self.available.contains(&backend);
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Button::selectable(current == Some(backend), backend.label()),
                            )
                            .clicked()
                        {
                            self.backend = Some(backend);
                        }
                    }
                })
                .combo_named(crate::i18n::tr_static("Console backend"));
            if self.backend != current {
                self.requests.push(PhpConsoleRequest::SavePrefs);
                self.request_start();
            }
            let current_interpreter = self.interpreter.clone();
            egui::ComboBox::from_id_salt("php_console_interpreter")
                .selected_text(
                    current_interpreter
                        .as_deref()
                        .unwrap_or("Project interpreter"),
                )
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(current_interpreter.is_none(), "Project interpreter")
                        .clicked()
                    {
                        self.interpreter = None;
                    }
                    for name in self.interpreters.clone() {
                        if ui
                            .selectable_label(current_interpreter.as_deref() == Some(&name), &name)
                            .clicked()
                        {
                            self.interpreter = Some(name.clone());
                        }
                    }
                })
                .combo_named(crate::i18n::tr_static("Console interpreter"));
            if self.interpreter != current_interpreter {
                self.requests.push(PhpConsoleRequest::SavePrefs);
                self.request_start();
            }
            if ui
                .button(if self.is_running() {
                    "↻ Restart"
                } else {
                    "▶ Start"
                })
                .on_hover_text("Start the console again with the chosen backend and interpreter")
                .clicked()
            {
                self.request_start();
            }
            if ui
                .add_enabled(self.is_running(), egui::Button::new("■ Stop"))
                .clicked()
            {
                self.stop();
            }
            if ui
                .add_enabled(self.busy, egui::Button::new("Interrupt"))
                .on_hover_text("Send SIGINT to the running code")
                .clicked()
            {
                if let Some(session) = self.session.as_mut() {
                    session.interrupt();
                }
            }
            if ui.button("Clear").clicked() {
                self.lines.clear();
            }
            let vars_before = self.show_vars;
            ui.toggle_value(&mut self.show_vars, "Variables");
            if self.show_vars && !vars_before {
                if let Some(session) = self.session.as_mut() {
                    self.vars_request = session.request_vars();
                }
            }
            ui.label(egui::RichText::new(&self.status).color(theme.text_dim));
            if self.busy {
                ui.spinner();
            }
        });
        ui.separator();
        let prompt_height = mono.size * 1.6 + 8.0;
        let available = ui.available_height() - prompt_height;
        ui.horizontal_top(|ui| {
            let transcript_width = if self.show_vars {
                ui.available_width() * 0.65
            } else {
                ui.available_width()
            };
            // Top-down inside the horizontal row: one transcript line per row.
            ui.allocate_ui_with_layout(
                Vec2::new(transcript_width, available.max(40.0)),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let scroll = egui::ScrollArea::vertical()
                        .id_salt("php_console_transcript")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .max_height(available.max(40.0));
                    scroll.show(ui, |ui| {
                        for (kind, line) in &self.lines {
                            let text = line.as_str();
                            let color = match kind {
                                LineKind::Input => theme.accent,
                                LineKind::Output => theme.text,
                                LineKind::Stderr => theme.error,
                                LineKind::Info => theme.text_dim,
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(text).font(mono.clone()).color(color),
                                )
                                .wrap(),
                            );
                        }
                        if self.scroll_to_end {
                            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                            self.scroll_to_end = false;
                        }
                    });
                },
            );
            if self.show_vars {
                ui.separator();
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Variables").strong());
                    egui::ScrollArea::vertical()
                        .id_salt("php_console_vars")
                        .max_height(available.max(40.0) - 20.0)
                        .show(ui, |ui| {
                            if self.vars.is_empty() {
                                ui.label(
                                    egui::RichText::new(if self.backend_completion {
                                        "No variables yet"
                                    } else {
                                        "Variables need PsySH or Tinker"
                                    })
                                    .color(theme.text_dim),
                                );
                            }
                            for var in &self.vars {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "${} = {} ({})",
                                        var.name, var.value, var.type_name
                                    ))
                                    .font(mono.clone()),
                                );
                            }
                        });
                });
            }
        });
        // Prompt.
        let running = self.is_running();
        let popup = self.completion_visible && !self.completions.is_empty();
        let keys = ui.input_mut(|input| {
            if !self.focused {
                return (false, false, false, false, false, false, false);
            }
            let shift = input.modifiers.shift;
            let enter = input.consume_key(Modifiers::NONE, Key::Enter);
            let tab = input.consume_key(Modifiers::NONE, Key::Tab);
            let up = input.consume_key(Modifiers::NONE, Key::ArrowUp);
            let down = input.consume_key(Modifiers::NONE, Key::ArrowDown);
            let escape = input.consume_key(Modifiers::NONE, Key::Escape);
            let ctrl_space = input.consume_key(Modifiers::CTRL, Key::Space);
            (enter, shift, tab, up, down, escape, ctrl_space)
        });
        let (enter, shift, tab, up, down, escape, ctrl_space) = keys;
        let prompt_rect = ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(">>>")
                    .font(mono.clone())
                    .color(theme.accent),
            );
            let filter = egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            let resp = ui.add_enabled(
                running || !self.available.is_empty(),
                egui::TextEdit::multiline(&mut self.input)
                    .id(input_id)
                    .font(mono.clone())
                    .desired_rows(1)
                    .desired_width(f32::INFINITY)
                    .event_filter(filter)
                    .hint_text(if running {
                        "Enter runs, Shift+Enter inserts a newline, Up/Down history, Tab completes"
                    } else {
                        "Enter starts the console and runs the input"
                    }),
            );
            if self.want_focus {
                resp.request_focus();
                self.want_focus = false;
            }
            self.focused = resp.has_focus();
            if popup {
                if down {
                    self.completion_selected = (self.completion_selected + 1).min(
                        self.completions
                            .len()
                            .min(MAX_COMPLETIONS_SHOWN)
                            .saturating_sub(1),
                    );
                } else if up {
                    self.completion_selected = self.completion_selected.saturating_sub(1);
                } else if enter || tab {
                    self.accept_completion(self.completion_selected);
                } else if escape || resp.changed() {
                    self.completion_visible = false;
                }
            } else if self.focused {
                if enter && !shift {
                    self.submit();
                } else if enter && shift {
                    self.input.push('\n');
                } else if up && !self.input.contains('\n') {
                    if let Some(entry) = self.history.prev() {
                        self.input = entry.to_string();
                    }
                } else if down && !self.input.contains('\n') {
                    self.input = self
                        .history
                        .next()
                        .map(|entry| entry.to_string())
                        .unwrap_or_default();
                } else if tab || ctrl_space {
                    self.request_completion();
                } else if resp.changed() {
                    self.history.reset_cursor();
                    if self.backend_completion
                        && (self.input.ends_with("->") || self.input.ends_with("::"))
                    {
                        self.request_completion();
                    }
                }
            }
            resp.rect
        });
        if self.completion_visible && !self.completions.is_empty() {
            let popup_id = input_id.with("completion_popup");
            let mut pick = None;
            egui::Area::new(popup_id)
                .order(egui::Order::Foreground)
                .pivot(egui::Align2::LEFT_BOTTOM)
                .fixed_pos(prompt_rect.inner.left_top() - Vec2::new(0.0, 2.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(theme.panel_bg)
                        .show(ui, |ui| {
                            for (i, item) in self
                                .completions
                                .iter()
                                .take(MAX_COMPLETIONS_SHOWN)
                                .enumerate()
                            {
                                let selected = i == self.completion_selected;
                                if ui
                                    .selectable_label(
                                        selected,
                                        egui::RichText::new(item).font(mono.clone()),
                                    )
                                    .clicked()
                                {
                                    pick = Some(i);
                                }
                            }
                        });
                });
            if let Some(i) = pick {
                self.accept_completion(i);
                self.want_focus = true;
            }
        }
    }
}

/// Builds the launch for `backend` on `interpreter` (local or remote): the
/// interpreter's command wrapping maps the project root and the phar.
pub fn build_launch(
    backend: PhpConsoleBackend,
    interpreter: Option<&rustphp_project::php::PhpInterpreter>,
    root: &Path,
    psysh_phar: Option<&Path>,
) -> Result<PhpConsoleLaunch, String> {
    let autoload = root.join("vendor/autoload.php").is_file();
    match interpreter {
        Some(interpreter) => {
            let remote_root = interpreter.map_to_remote(root, root).ok_or_else(|| {
                format!("{} is not mapped on {}", root.display(), interpreter.name)
            })?;
            // A phar outside the project is only reachable locally; remote
            // interpreters use the project's PsySH (vendor) or fall back.
            let phar = if interpreter.target.is_remote() {
                None
            } else {
                psysh_phar.map(|p| p.display().to_string())
            };
            let args = rustphp_console::php::backend_arguments(
                backend,
                &remote_root,
                autoload,
                phar.as_deref(),
            );
            let line = interpreter
                .command_line(root, &args.args, Some(root))
                .map_err(|error| format!("{}: {error}", interpreter.name))?;
            Ok(PhpConsoleLaunch {
                program: line.program,
                args: line.args,
                cwd: line.cwd.or_else(|| Some(root.to_path_buf())),
                env: line.env,
                protocol: args.protocol,
            })
        }
        None => {
            let args = rustphp_console::php::backend_arguments(
                backend,
                &root.display().to_string(),
                autoload,
                psysh_phar.map(|p| p.display().to_string()).as_deref(),
            );
            Ok(PhpConsoleLaunch {
                program: PathBuf::from("php"),
                args: args.args,
                cwd: Some(root.to_path_buf()),
                env: Vec::new(),
                protocol: args.protocol,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execute_queues_until_the_backend_runs_and_records_history() {
        let mut panel = PhpConsolePanel::default();
        panel.execute("$a = 1;\n");
        assert_eq!(panel.history.entries(), ["$a = 1;"]);
        assert_eq!(panel.take_requests(), vec![PhpConsoleRequest::Start]);
        assert_eq!(panel.queue.len(), 1);
        assert_eq!(panel.seen_variables(), ["a"]);
        panel.execute("   ");
        assert_eq!(panel.history.entries().len(), 1);
    }

    /// Input queued on a stopped console (Execute Selection) runs, in
    /// order, once the backend attaches: a fake REPL speaking the helper
    /// protocol, then its PsySH-style completion and history recall.
    #[cfg(unix)]
    #[test]
    fn queued_input_runs_on_the_attached_fake_repl() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-repl.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
printf '\n##rustphp-php-console## {"type":"ready","backend":"psysh","version":"1.0","php":"8.9","completion":true}\n'
while IFS= read -r line; do
  id=${line#*\"id\":}; id=${id%%,*}; id=${id%%\}*}
  case "$line" in
    *'"op":"exit"'*) exit 0 ;;
    *'"op":"exec"'*)
      code=${line#*\"code\":\"}; code=${code%%\"*}
      printf 'ran %s\n' "$code"
      printf '\n##rustphp-php-console## {"type":"result","id":%s,"ok":true}\n' "$id" ;;
    *'"op":"complete"'*)
      printf '\n##rustphp-php-console## {"type":"completions","id":%s,"items":["alpha","alpine"]}\n' "$id" ;;
  esac
done
"#,
        )
        .unwrap();
        let mut panel = PhpConsolePanel::default();
        panel.execute("$a = 1;");
        panel.execute("$a + 2");
        assert_eq!(panel.take_requests(), vec![PhpConsoleRequest::Start]);
        let session = PhpConsoleSession::start(PhpConsoleLaunch {
            program: "sh".into(),
            args: vec![script.display().to_string()],
            cwd: Some(dir.path().into()),
            env: Vec::new(),
            protocol: rustphp_console::php::Protocol::Helper,
        })
        .unwrap();
        panel.attach(session, PhpConsoleBackend::PsySh, "fake");
        let wait = |panel: &mut PhpConsolePanel, what: &dyn Fn(&PhpConsolePanel) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline && !what(panel) {
                panel.poll();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait(&mut panel, &|p| p.transcript().contains("ran $a + 2"));
        let transcript = panel.transcript();
        let first = transcript.find("ran $a = 1;").expect(&transcript);
        let second = transcript.find("ran $a + 2").expect(&transcript);
        assert!(first < second, "{transcript}");
        assert!(transcript.contains(">>> $a + 2"), "{transcript}");
        // Completion goes through the backend once it announced it.
        panel.input = "$al".into();
        panel.request_completion();
        wait(&mut panel, &|p| p.completion_visible());
        assert_eq!(panel.completions(), ["alpha", "alpine"]);
        assert!(panel.take_requests().is_empty());
        panel.stop();
        assert!(!panel.is_running());
    }

    #[test]
    fn fallback_completion_replaces_the_prefix() {
        let mut panel = PhpConsolePanel::default();
        panel.execute("$alpha = 1;");
        panel.input = "count($al".into();
        panel.request_completion();
        assert_eq!(panel.completions, ["alpha"]);
        panel.accept_completion(0);
        assert_eq!(panel.input, "count($alpha");
        panel.input = "str_re".into();
        panel.request_completion();
        let requests = panel.take_requests();
        let id = match requests.as_slice() {
            [PhpConsoleRequest::Start, PhpConsoleRequest::FallbackCompletion { prefix, id }] => {
                assert_eq!(prefix, "str_re");
                *id
            }
            other => panic!("{other:?}"),
        };
        panel.offer_completions(id, vec!["str_replace".into(), "str_repeat".into()]);
        assert!(panel.completion_visible);
        panel.accept_completion(1);
        assert_eq!(panel.input, "str_repeat");
    }

    #[test]
    fn output_chunks_join_into_lines() {
        let mut panel = PhpConsolePanel::default();
        panel.push_line(LineKind::Output, "par".into());
        panel.push_line(LineKind::Output, "tial\nnext\n".into());
        panel.push_line(LineKind::Output, "third".into());
        assert_eq!(panel.transcript(), "partial\nnext\nthird");
    }

    #[test]
    fn launch_for_a_local_and_a_docker_interpreter() {
        use rustphp_project::php::{DockerTarget, PhpInterpreter, PhpTarget};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        std::fs::write(root.join("vendor/autoload.php"), "<?php").unwrap();
        let local = build_launch(PhpConsoleBackend::Interactive, None, root, None).unwrap();
        assert_eq!(local.program, PathBuf::from("php"));
        assert_eq!(
            local.args,
            vec![
                "-d",
                &format!(
                    "auto_prepend_file={}",
                    root.join("vendor").join("autoload.php").display()
                ),
                "-a"
            ]
        );
        let docker = PhpInterpreter::remote(
            "Docker php:8.3-cli",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        let launch = build_launch(
            PhpConsoleBackend::PsySh,
            Some(&docker),
            root,
            Some(Path::new("/tools/psysh.phar")),
        )
        .unwrap();
        assert_eq!(launch.program, PathBuf::from("docker"));
        assert_eq!(launch.protocol, rustphp_console::php::Protocol::Helper);
        let line = launch.args.join(" ");
        assert!(line.starts_with("run --rm -i"), "{line}");
        assert!(
            line.contains("php -r eval(base64_decode($argv[1])); -- "),
            "{line}"
        );
        // The phar outside the project is not passed to the container.
        assert!(line.ends_with(" psysh /opt/project "), "{line}");
    }
}
