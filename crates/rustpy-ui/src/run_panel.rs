//! Run tool window: process consoles with ANSI colors, file hyperlinks,
//! stdin input and session tabs (roadmap §3.2).

use std::path::{Path, PathBuf};

use rustpy_run::{OutputKind, RunSession, SessionStatus};

use crate::console_view::{ConsoleAction, ConsoleView};
use crate::theme::UiTheme;

/// Events the run panel asks the app to perform.
pub enum RunPanelEvent {
    Rerun(u64),
    Stop(u64),
    Close(u64),
    OpenFile(PathBuf, usize),
}

/// State of the run tool window.
pub struct RunPanel {
    pub sessions: Vec<RunSession>,
    pub active: Option<u64>,
    pub scroll_to_end: bool,
    pub soft_wrap: bool,
    input: String,
    /// Console of the active session: wrapped rows, selection, find.
    console: ConsoleView,
    /// Whether the console, its find field or the input line has keyboard
    /// focus (the app then leaves Ctrl+F / F3 to the console).
    pub focused: bool,
    /// Run Anything, the Run…/Debug… choosers and the Stop picker.
    pub launcher: crate::run_anything::Launcher,
}

impl Default for RunPanel {
    fn default() -> Self {
        Self { sessions: Vec::new(), active: None, scroll_to_end: true, soft_wrap: true, input: String::new(), console: ConsoleView::default(), focused: false, launcher: Default::default() }
    }
}

impl RunPanel {
    pub fn add_session(&mut self, s: RunSession) {
        // Replace a finished session with the same name (rerun behavior).
        if let Some(i) = self.sessions.iter().position(|x| x.name == s.name && !x.is_running()) {
            self.sessions.remove(i);
        }
        self.active = Some(s.id);
        self.sessions.push(s);
    }

    pub fn active_session_mut(&mut self) -> Option<&mut RunSession> {
        let id = self.active?;
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// Polls all sessions; returns true if any output changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            changed |= s.poll();
        }
        changed
    }

    /// Error output of the most recent session that failed (for "Fix with AI").
    pub fn last_error_text(&self) -> Option<String> {
        let s = self.sessions.iter().rev().find(|s| matches!(s.status, SessionStatus::Exited(c) if c != 0) || matches!(s.status, SessionStatus::Failed(_)))?;
        let err: String = s.console.lines_from(0).filter(|(_, l)| l.kind == OutputKind::Stderr).map(|(_, l)| format!("{}\n", l.text)).collect();
        let tail: String = err.chars().rev().take(6000).collect::<Vec<_>>().into_iter().rev().collect();
        if tail.trim().is_empty() {
            None
        } else {
            Some(tail)
        }
    }

    pub fn has_running(&self) -> bool {
        self.sessions.iter().any(|s| s.is_running())
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, mono: egui::FontId) -> Vec<RunPanelEvent> {
        let mut events = Vec::new();
        if self.sessions.is_empty() {
            ui.label(egui::RichText::new("Nothing has been run yet. Use Run ▶ (Shift+F10) or the gutter icons.").color(theme.text_dim));
            return events;
        }
        // Session tabs.
        ui.horizontal(|ui| {
            let mut close = None;
            for s in &self.sessions {
                let running = s.is_running();
                let label = format!("{}{}", if running { "▶ " } else { "" }, s.name);
                let resp = ui.selectable_label(self.active == Some(s.id), egui::RichText::new(label).color(if running { theme.success } else { theme.text }));
                if resp.clicked() {
                    self.active = Some(s.id);
                }
                if resp.middle_clicked() {
                    close = Some(s.id);
                }
            }
            if let Some(id) = close {
                events.push(RunPanelEvent::Close(id));
            }
        });
        let Some(id) = self.active else { return events };
        let Some(idx) = self.sessions.iter().position(|s| s.id == id) else { return events };
        let (running, status, elapsed, name) = {
            let s = &self.sessions[idx];
            (s.is_running(), s.status.clone(), s.elapsed(), s.name.clone())
        };
        ui.horizontal(|ui| {
            if ui.add_enabled(!running, egui::Button::new("↻ Rerun")).on_hover_text("Rerun (Ctrl+F5)").clicked() {
                events.push(RunPanelEvent::Rerun(id));
            }
            if ui.add_enabled(running, egui::Button::new("■ Stop")).on_hover_text("Stop (Ctrl+F2)").clicked() {
                events.push(RunPanelEvent::Stop(id));
            }
            if ui.button("Clear").on_hover_text("Clear All").clicked() {
                self.sessions[idx].clear_output();
            }
            ui.checkbox(&mut self.scroll_to_end, "Scroll to end");
            ui.checkbox(&mut self.soft_wrap, "Soft wrap");
            if ui.button("×").on_hover_text("Close tab").clicked() {
                events.push(RunPanelEvent::Close(id));
            }
            let status_text = match &status {
                SessionStatus::Running => format!("{name}: running ({:.1}s)", elapsed.as_secs_f32()),
                SessionStatus::Exited(c) => format!("{name}: exit code {c} ({:.1}s)", elapsed.as_secs_f32()),
                SessionStatus::Killed => format!("{name}: killed"),
                SessionStatus::Failed(_) => format!("{name}: failed to start"),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(status_text).color(theme.text_dim));
            });
        });
        ui.separator();
        // Console.
        let mut input_submit = None;
        let input_h = 28.0;
        let actions = self.console.ui(ui, theme, mono, id, &self.sessions[idx].console, self.soft_wrap, self.scroll_to_end, input_h, self.focused);
        for action in actions {
            match action {
                ConsoleAction::OpenFile(path, line) => events.push(RunPanelEvent::OpenFile(path, line)),
                ConsoleAction::ClearAll => self.sessions[idx].clear_output(),
            }
        }
        // stdin input line.
        let input_focused = ui
            .horizontal(|ui| {
                ui.label(egui::RichText::new("›").color(theme.text_dim));
                let resp = ui.add_enabled(running, egui::TextEdit::singleline(&mut self.input).desired_width(f32::INFINITY).hint_text("Type input and press Enter to send to the process"));
                if (resp.lost_focus() || resp.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) && running {
                    input_submit = Some(std::mem::take(&mut self.input));
                    resp.request_focus();
                }
                resp.has_focus()
            })
            .inner;
        self.focused = self.console.focused || input_focused;
        if let Some(text) = input_submit {
            self.sessions[idx].write_stdin(&format!("{text}\n"));
        }
        events
    }
}

/// Resolves a path from console output relative to the project root.
pub fn resolve_output_path(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}
