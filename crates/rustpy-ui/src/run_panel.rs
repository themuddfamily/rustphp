//! Run tool window: process consoles with ANSI colors, file hyperlinks,
//! stdin input and session tabs (roadmap §3.2).

use std::path::{Path, PathBuf};

use egui::{Align2, Color32, Pos2, Rect, Sense, Vec2};
use rustpy_run::ansi::{parse_line, SgrState, StyledSpan};
use rustpy_run::process::file_links;
use rustpy_run::{OutputKind, RunSession, SessionStatus};

use crate::theme::UiTheme;

/// Events the run panel asks the app to perform.
pub enum RunPanelEvent {
    Rerun(u64),
    Stop(u64),
    Close(u64),
    OpenFile(PathBuf, usize),
}

/// Styled console lines for one session: `(session id, output len, lines, kinds)`.
type ConsoleCache = (u64, usize, Vec<Vec<StyledSpan>>, Vec<OutputKind>);

/// State of the run tool window.
pub struct RunPanel {
    pub sessions: Vec<RunSession>,
    pub active: Option<u64>,
    pub scroll_to_end: bool,
    pub soft_wrap: bool,
    input: String,
    /// Cached styled lines per session.
    cache: Option<ConsoleCache>,
    /// Run Anything, the Run…/Debug… choosers and the Stop picker.
    pub launcher: crate::run_anything::Launcher,
}

impl Default for RunPanel {
    fn default() -> Self {
        Self { sessions: Vec::new(), active: None, scroll_to_end: true, soft_wrap: true, input: String::new(), cache: None, launcher: Default::default() }
    }
}

const ANSI_DARK: [Color32; 16] = [
    Color32::from_rgb(0x00, 0x00, 0x00),
    Color32::from_rgb(0xFF, 0x60, 0x60),
    Color32::from_rgb(0x4F, 0xC4, 0x14),
    Color32::from_rgb(0xC8, 0xC0, 0x14),
    Color32::from_rgb(0x35, 0x93, 0xFF),
    Color32::from_rgb(0xC6, 0x4F, 0xC6),
    Color32::from_rgb(0x00, 0xB8, 0xC6),
    Color32::from_rgb(0xBB, 0xBB, 0xBB),
    Color32::from_rgb(0x55, 0x55, 0x55),
    Color32::from_rgb(0xFF, 0x80, 0x80),
    Color32::from_rgb(0x70, 0xE0, 0x50),
    Color32::from_rgb(0xF0, 0xE0, 0x60),
    Color32::from_rgb(0x60, 0xB0, 0xFF),
    Color32::from_rgb(0xE0, 0x70, 0xE0),
    Color32::from_rgb(0x50, 0xD0, 0xE0),
    Color32::from_rgb(0xFF, 0xFF, 0xFF),
];

fn ansi_color(idx: u8, dark: bool) -> Color32 {
    if idx < 16 {
        let c = ANSI_DARK[idx as usize];
        if !dark && idx == 7 { Color32::from_gray(80) } else { c }
    } else if idx < 232 {
        let i = idx - 16;
        let (r, g, b) = (i / 36, (i / 6) % 6, i % 6);
        let f = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        Color32::from_rgb(f(r), f(g), f(b))
    } else {
        let v = 8 + (idx - 232) * 10;
        Color32::from_gray(v)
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
        self.cache = None;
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
        let err: String = s.output.iter().filter(|c| c.kind == OutputKind::Stderr).map(|c| c.text.as_str()).collect();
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
                let label = format!("{}{}", if running { "● " } else { "" }, s.name);
                let resp = ui.selectable_label(self.active == Some(s.id), egui::RichText::new(label).color(if running { theme.success } else { theme.text }));
                if resp.clicked() {
                    self.active = Some(s.id);
                    self.cache = None;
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
            if ui.button("Clear").clicked() {
                self.sessions[idx].output.clear();
                self.cache = None;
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
        let s = &self.sessions[idx];
        let output_len = s.output.len();
        let rebuild = self.cache.as_ref().map(|(cid, n, _, _)| *cid != id || *n != output_len).unwrap_or(true);
        if rebuild {
            let mut lines: Vec<Vec<StyledSpan>> = Vec::new();
            let mut kinds: Vec<OutputKind> = Vec::new();
            let mut st = SgrState::default();
            let mut partial: Option<(Vec<StyledSpan>, OutputKind)> = None;
            for chunk in &s.output {
                let mut parts = chunk.text.split('\n').peekable();
                while let Some(part) = parts.next() {
                    let is_last = parts.peek().is_none();
                    let spans = parse_line(part, &mut st);
                    match partial.take() {
                        Some((mut prev, k)) => {
                            prev.extend(spans);
                            if is_last && !chunk.text.ends_with('\n') {
                                partial = Some((prev, k));
                            } else {
                                lines.push(prev);
                                kinds.push(k);
                            }
                        }
                        None => {
                            if is_last && !chunk.text.ends_with('\n') {
                                partial = Some((spans, chunk.kind));
                            } else if !(is_last && part.is_empty()) {
                                lines.push(spans);
                                kinds.push(chunk.kind);
                            }
                        }
                    }
                }
            }
            if let Some((p, k)) = partial {
                lines.push(p);
                kinds.push(k);
            }
            self.cache = Some((id, output_len, lines, kinds));
        }
        let (_, _, lines, kinds) = self.cache.as_ref().unwrap();
        let row_h = ui.fonts_mut(|f| f.row_height(&mono)) + 2.0;
        let scroll_to_end = self.scroll_to_end;
        let mut input_submit = None;
        let bottom_h = 28.0;
        let avail = ui.available_height() - bottom_h;
        egui::ScrollArea::both().id_salt(("run_console", id)).auto_shrink([false, false]).max_height(avail.max(40.0)).stick_to_bottom(scroll_to_end).show_rows(ui, row_h, lines.len(), |ui, range| {
            for i in range {
                let spans = &lines[i];
                let kind = kinds[i];
                let text: String = spans.iter().map(|s| s.text.as_str()).collect();
                let links = file_links(&text);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(800.0), row_h), Sense::hover());
                let mut x = rect.left() + 4.0;
                let y = rect.center().y;
                let base_color = match kind {
                    OutputKind::Stderr => theme.error,
                    OutputKind::System => theme.text_dim,
                    OutputKind::Stdout => theme.text,
                };
                let mut byte_pos = 0usize;
                for span in spans {
                    let mut color = span.fg.map(|c| ansi_color(c, theme.dark)).unwrap_or(base_color);
                    if span.bold && span.fg.map(|c| c < 8).unwrap_or(false) {
                        color = ansi_color(span.fg.unwrap() + 8, theme.dark);
                    }
                    // Split the span further by link ranges.
                    let span_range = byte_pos..byte_pos + span.text.len();
                    let mut cursor = span_range.start;
                    let mut pieces: Vec<(std::ops::Range<usize>, Option<usize>)> = Vec::new();
                    for (li, (r, _, _)) in links.iter().enumerate() {
                        let s0 = r.start.max(span_range.start);
                        let e0 = r.end.min(span_range.end);
                        if s0 < e0 {
                            if cursor < s0 {
                                pieces.push((cursor..s0, None));
                            }
                            pieces.push((s0..e0, Some(li)));
                            cursor = e0;
                        }
                    }
                    if cursor < span_range.end {
                        pieces.push((cursor..span_range.end, None));
                    }
                    for (r, link) in pieces {
                        let piece = &text[r.clone()];
                        let galley = ui.fonts_mut(|f| f.layout_no_wrap(piece.to_string(), mono.clone(), if link.is_some() { theme.accent } else { color }));
                        let w = galley.size().x;
                        let prect = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(w, row_h));
                        if let Some(li) = link {
                            let resp = ui.interact(prect, ui.id().with(("link", id, i, r.start)), Sense::click());
                            ui.painter().line_segment([Pos2::new(x, rect.bottom() - 3.0), Pos2::new(x + w, rect.bottom() - 3.0)], egui::Stroke::new(1.0, theme.accent));
                            if resp.hovered() {
                                ui.output_mut(|o| o.cursor_icon = egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                let (_, path, line) = &links[li];
                                events.push(RunPanelEvent::OpenFile(path.clone(), *line));
                            }
                        }
                        if let Some(bg) = span.bg {
                            ui.painter().rect_filled(prect, 0.0, ansi_color(bg, theme.dark));
                        }
                        ui.painter().galley(Pos2::new(x, y - galley.size().y / 2.0), galley, color);
                        x += w;
                    }
                    byte_pos += span.text.len();
                }
                let _ = Align2::LEFT_CENTER;
            }
        });
        // stdin input line.
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("›").color(theme.text_dim));
            let resp = ui.add_enabled(running, egui::TextEdit::singleline(&mut self.input).desired_width(f32::INFINITY).hint_text("Type input and press Enter to send to the process"));
            if (resp.lost_focus() || resp.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) && running {
                input_submit = Some(std::mem::take(&mut self.input));
                resp.request_focus();
            }
        });
        if let Some(text) = input_submit {
            self.sessions[idx].write_stdin(&format!("{text}\n"));
            self.cache = None;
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
