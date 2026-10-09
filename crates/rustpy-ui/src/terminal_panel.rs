//! Terminal tool window: renders vt100 screens, forwards keyboard input,
//! manages multiple shell tabs (roadmap §6 "Terminal").

use std::path::{Path, PathBuf};

use egui::{Align2, Color32, EventFilter, Pos2, Rect, Sense, Stroke, Vec2};
use rustpy_terminal::{vt100, Key, Mods, Terminal};

use crate::theme::UiTheme;

pub struct TerminalTab {
    pub terminal: Terminal,
    pub title: String,
    pub id: u64,
    last_generation: u64,
}

pub struct TerminalPanel {
    pub tabs: Vec<TerminalTab>,
    pub active: usize,
    next_id: u64,
    pub focused: bool,
    want_focus: bool,
    auto_shell: bool,
    /// Shell override from settings (None = system default).
    pub shell: Option<String>,
    /// Custom command for the "+" button (None = default shell).
    pub new_tab_command: Option<(String, String, Vec<String>)>,
    /// Multi-line paste waiting for confirmation.
    pending_paste: Option<String>,
}

impl Default for TerminalPanel {
    fn default() -> Self {
        Self { tabs: Vec::new(), active: 0, next_id: 0, focused: false, want_focus: false, auto_shell: true, shell: None, new_tab_command: None, pending_paste: None }
    }
}

const ANSI: [Color32; 16] = [
    Color32::from_rgb(0x00, 0x00, 0x00),
    Color32::from_rgb(0xCD, 0x31, 0x31),
    Color32::from_rgb(0x0D, 0xBC, 0x79),
    Color32::from_rgb(0xE5, 0xE5, 0x10),
    Color32::from_rgb(0x24, 0x72, 0xC8),
    Color32::from_rgb(0xBC, 0x3F, 0xBC),
    Color32::from_rgb(0x11, 0xA8, 0xCD),
    Color32::from_rgb(0xE5, 0xE5, 0xE5),
    Color32::from_rgb(0x66, 0x66, 0x66),
    Color32::from_rgb(0xF1, 0x4C, 0x4C),
    Color32::from_rgb(0x23, 0xD1, 0x8B),
    Color32::from_rgb(0xF5, 0xF5, 0x43),
    Color32::from_rgb(0x3B, 0x8E, 0xEA),
    Color32::from_rgb(0xD6, 0x70, 0xD6),
    Color32::from_rgb(0x29, 0xB8, 0xDB),
    Color32::from_rgb(0xFF, 0xFF, 0xFF),
];

fn color(c: vt100::Color, default: Color32) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) if i < 16 => ANSI[i as usize],
        vt100::Color::Idx(i) if i < 232 => {
            let i = i - 16;
            let (r, g, b) = (i / 36, (i / 6) % 6, i % 6);
            let f = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(f(r), f(g), f(b))
        }
        vt100::Color::Idx(i) => Color32::from_gray(8 + (i - 232) * 10),
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

impl TerminalPanel {
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Opens a new shell tab in `cwd` with extra environment variables.
    pub fn open(&mut self, cwd: &Path, env: &[(String, String)]) -> anyhow::Result<()> {
        let t = Terminal::spawn(self.shell.as_deref().filter(|s| !s.trim().is_empty()), cwd, env, 120, 30)?;
        let title = format!("Local ({})", t.title());
        self.push_tab(t, title);
        Ok(())
    }

    /// Opens a tab running `program args` (used for the Python console).
    pub fn open_command(&mut self, title: &str, program: &str, args: &[String], cwd: &Path, env: &[(String, String)]) -> anyhow::Result<()> {
        let t = Terminal::spawn_command(program, args, cwd, env, 120, 30)?;
        self.push_tab(t, title.to_string());
        Ok(())
    }

    fn push_tab(&mut self, t: Terminal, title: String) {
        self.next_id += 1;
        self.tabs.push(TerminalTab { terminal: t, title, id: self.next_id, last_generation: 0 });
        self.active = self.tabs.len() - 1;
        self.want_focus = true;
    }

    /// Whether the panel auto-opens a plain shell when empty.
    pub fn set_auto_shell(&mut self, auto: bool) {
        self.auto_shell = auto;
    }

    pub fn close(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.tabs[idx].terminal.kill();
            self.tabs.remove(idx);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        }
    }

    pub fn request_focus(&mut self) {
        self.want_focus = true;
    }

    /// Whether any terminal produced output since the last frame.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for t in &mut self.tabs {
            let g = t.terminal.generation();
            if g != t.last_generation {
                t.last_generation = g;
                changed = true;
            }
        }
        changed
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, mono: egui::FontId, cwd: &Path, env: &[(String, String)]) {
        // Tabs row.
        let mut close: Option<usize> = None;
        ui.horizontal(|ui| {
            for (i, t) in self.tabs.iter().enumerate() {
                let resp = ui.selectable_label(i == self.active, &t.title);
                if resp.clicked() {
                    self.active = i;
                    self.want_focus = true;
                }
                if resp.middle_clicked() {
                    close = Some(i);
                }
            }
            if ui.button("+").on_hover_text("New session").clicked() {
                let r = match self.new_tab_command.clone() {
                    Some((title, prog, args)) => self.open_command(&title, &prog, &args, cwd, env),
                    None => self.open(cwd, env),
                };
                if let Err(e) = r {
                    log::error!("cannot open terminal: {e}");
                }
            }
            if !self.tabs.is_empty() && ui.button("×").on_hover_text("Close session").clicked() {
                close = Some(self.active);
            }
        });
        if let Some(i) = close {
            self.close(i);
        }
        if self.tabs.is_empty() {
            let r = match self.new_tab_command.clone() {
                Some((title, prog, args)) => self.open_command(&title, &prog, &args, cwd, env),
                None if self.auto_shell => self.open(cwd, env),
                None => {
                    ui.label(egui::RichText::new("No session. Press + to start one.").color(theme.text_dim));
                    return;
                }
            };
            if let Err(e) = r {
                ui.label(egui::RichText::new(format!("Cannot start session: {e}")).color(theme.error));
                return;
            }
        }
        ui.separator();
        let idx = self.active.min(self.tabs.len() - 1);
        if let Some(text) = self.pending_paste.clone() {
            let lines = text.trim_end_matches('\n').lines().count();
            let mut done = false;
            egui::Frame::new().fill(theme.panel_bg_darker).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("Paste {lines} lines? The shell may run each line as a command.")).color(theme.warning));
                    if ui.button("Paste").clicked() {
                        self.tabs[idx].terminal.paste(&text);
                        done = true;
                    }
                    if ui.button("Paste as one line").clicked() {
                        let one = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
                        self.tabs[idx].terminal.paste(&one);
                        done = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        done = true;
                    }
                });
            });
            if done {
                self.pending_paste = None;
                self.want_focus = true;
            }
        }
        let id = ui.id().with(("terminal", self.tabs[idx].id));
        let avail = ui.available_rect_before_wrap();
        let (char_w, row_h) = ui.fonts_mut(|f| (f.glyph_width(&mono, 'M'), f.row_height(&mono) + 1.0));
        let cols = ((avail.width() - 8.0) / char_w).floor().max(10.0) as u16;
        let rows = ((avail.height() - 4.0) / row_h).floor().max(3.0) as u16;
        let tab = &mut self.tabs[idx];
        tab.terminal.resize(cols, rows);
        // Register the area under the focus id so egui keeps keyboard focus on it
        // (focus on an id that no widget uses is dropped after one frame).
        ui.allocate_rect(avail, Sense::hover());
        let resp = ui.interact(avail, id, Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(avail);
        painter.rect_filled(avail, 0.0, if theme.dark { Color32::from_rgb(0x1E, 0x1F, 0x22) } else { Color32::from_rgb(0xFF, 0xFF, 0xFF) });
        if resp.clicked() || self.want_focus {
            ui.memory_mut(|m| m.request_focus(id));
            self.want_focus = false;
        }
        let focused = ui.memory(|m| m.has_focus(id));
        self.focused = focused;
        if focused {
            ui.memory_mut(|m| m.set_focus_lock_filter(id, EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
        }
        let default_fg = if theme.dark { Color32::from_rgb(0xBB, 0xBB, 0xBB) } else { Color32::from_rgb(0x20, 0x20, 0x20) };
        let origin = Pos2::new(avail.left() + 4.0, avail.top() + 2.0);
        // Render the screen.
        let (cursor_pos, hide_cursor) = tab.terminal.with_screen(|screen| {
            for r in 0..rows {
                let y = origin.y + r as f32 * row_h;
                let mut c = 0u16;
                while c < cols {
                    let Some(cell) = screen.cell(r, c) else { break };
                    // Merge a run of cells with identical attributes.
                    let mut run = String::new();
                    let mut end = c;
                    let (fg, bg, bold, italic, underline, inverse) = (cell.fgcolor(), cell.bgcolor(), cell.bold(), cell.italic(), cell.underline(), cell.inverse());
                    while end < cols {
                        let Some(cc) = screen.cell(r, end) else { break };
                        if (cc.fgcolor(), cc.bgcolor(), cc.bold(), cc.italic(), cc.underline(), cc.inverse()) != (fg, bg, bold, italic, underline, inverse) {
                            break;
                        }
                        let text = cc.contents();
                        if cc.is_wide_continuation() {
                            end += 1;
                            continue;
                        }
                        if text.is_empty() {
                            run.push(' ');
                        } else {
                            run.push_str(text);
                        }
                        if cc.is_wide() {
                            run.push(' ');
                            end += 1;
                        }
                        end += 1;
                    }
                    let width = (end - c) as f32 * char_w;
                    let x = origin.x + c as f32 * char_w;
                    let (mut fgc, mut bgc) = (color(fg, default_fg), color(bg, Color32::TRANSPARENT));
                    if inverse {
                        std::mem::swap(&mut fgc, &mut bgc);
                        if bgc == Color32::TRANSPARENT {
                            bgc = default_fg;
                        }
                        if fgc == Color32::TRANSPARENT {
                            fgc = Color32::BLACK;
                        }
                    }
                    if bold && matches!(fg, vt100::Color::Idx(i) if i < 8) {
                        fgc = color(vt100::Color::Idx(if let vt100::Color::Idx(i) = fg { i + 8 } else { 7 }), default_fg);
                    }
                    if bgc != Color32::TRANSPARENT {
                        painter.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, row_h)), 0.0, bgc);
                    }
                    if !run.trim().is_empty() {
                        let font = egui::FontId::new(mono.size, crate::theme::mono_family(bold, italic));
                        let galley = ui.fonts_mut(|f| f.layout_no_wrap(run.trim_end().to_string(), font, fgc));
                        painter.galley(Pos2::new(x, y), galley, fgc);
                    }
                    if underline {
                        painter.line_segment([Pos2::new(x, y + row_h - 2.0), Pos2::new(x + width, y + row_h - 2.0)], Stroke::new(1.0, fgc));
                    }
                    c = end.max(c + 1);
                }
            }
            (screen.cursor_position(), screen.hide_cursor())
        });
        if !hide_cursor {
            let (cr, cc) = cursor_pos;
            let rect = Rect::from_min_size(Pos2::new(origin.x + cc as f32 * char_w, origin.y + cr as f32 * row_h), Vec2::new(char_w, row_h));
            if focused {
                painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(0xBB, 0xBB, 0xBB, 200));
            } else {
                painter.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::from_gray(150)), egui::StrokeKind::Inside);
            }
        }
        // Scrollback indicator.
        let sb = tab.terminal.with_screen(|s| s.scrollback());
        if sb > 0 {
            painter.text(Pos2::new(avail.right() - 8.0, avail.top() + 4.0), Align2::RIGHT_TOP, format!("↑ {sb}"), egui::FontId::proportional(11.0), theme.text_dim);
        }
        // Mouse wheel → scrollback.
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.5 {
                tab.terminal.scroll((scroll / row_h * 3.0) as i32);
            }
        }
        // Keyboard input.
        let mut pending_paste: Option<String> = None;
        if focused {
            let events = ui.input(|i| i.events.clone());
            for ev in events {
                match ev {
                    egui::Event::Text(t) => {
                        tab.terminal.write(t.as_bytes());
                        tab.terminal.scroll_to_bottom();
                    }
                    egui::Event::Paste(t) => {
                        if t.trim_end_matches('\n').contains('\n') && !tab.terminal.bracketed_paste_enabled() {
                            pending_paste = Some(t);
                        } else {
                            tab.terminal.paste(&t);
                        }
                    }
                    egui::Event::Copy => {
                        let text = tab.terminal.contents();
                        ui.ctx().copy_text(text);
                    }
                    egui::Event::Key { key, pressed: true, modifiers, .. } => {
                        let mods = Mods { ctrl: modifiers.ctrl || modifiers.command, alt: modifiers.alt, shift: modifiers.shift };
                        // Ctrl+Shift+V / Ctrl+Shift+C are handled by egui as Paste/Copy events.
                        if mods.ctrl && mods.shift {
                            continue;
                        }
                        let k = match key {
                            egui::Key::Enter => Some(Key::Enter),
                            egui::Key::Backspace => Some(Key::Backspace),
                            egui::Key::Tab => Some(Key::Tab),
                            egui::Key::Escape => Some(Key::Escape),
                            egui::Key::ArrowUp => Some(Key::Up),
                            egui::Key::ArrowDown => Some(Key::Down),
                            egui::Key::ArrowLeft => Some(Key::Left),
                            egui::Key::ArrowRight => Some(Key::Right),
                            egui::Key::Home => Some(Key::Home),
                            egui::Key::End => Some(Key::End),
                            egui::Key::PageUp => Some(Key::PageUp),
                            egui::Key::PageDown => Some(Key::PageDown),
                            egui::Key::Delete => Some(Key::Delete),
                            egui::Key::Insert => Some(Key::Insert),
                            egui::Key::F1 => Some(Key::F(1)),
                            egui::Key::F2 => Some(Key::F(2)),
                            egui::Key::F3 => Some(Key::F(3)),
                            egui::Key::F4 => Some(Key::F(4)),
                            egui::Key::F5 => Some(Key::F(5)),
                            egui::Key::F6 => Some(Key::F(6)),
                            egui::Key::F7 => Some(Key::F(7)),
                            egui::Key::F8 => Some(Key::F(8)),
                            egui::Key::F9 => Some(Key::F(9)),
                            egui::Key::F10 => Some(Key::F(10)),
                            egui::Key::F11 => Some(Key::F(11)),
                            egui::Key::F12 => Some(Key::F(12)),
                            k if mods.ctrl || mods.alt => {
                                // Letters/digits with Ctrl or Alt are not delivered as Text events.
                                let name = k.name();
                                let ch = if name.len() == 1 { name.chars().next() } else { None };
                                ch.map(|c| Key::Char(if mods.shift { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }))
                            }
                            _ => None,
                        };
                        if let Some(k) = k {
                            tab.terminal.send_key(k, mods);
                            tab.terminal.scroll_to_bottom();
                        }
                    }
                    _ => {}
                }
            }
        }
        if !tab.terminal.is_alive() {
            painter.text(avail.center(), Align2::CENTER_CENTER, "[Process exited — press + for a new session]", egui::FontId::proportional(13.0), theme.text_dim);
        }
        if pending_paste.is_some() {
            self.pending_paste = pending_paste;
        }
    }

    /// Smoke tests: simulate a paste into the active session.
    pub fn simulate_paste(&mut self, text: &str) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if text.trim_end_matches('\n').contains('\n') && !tab.terminal.bracketed_paste_enabled() {
                self.pending_paste = Some(text.to_string());
            } else {
                tab.terminal.paste(text);
            }
        }
    }
}

/// Environment that activates the selected interpreter's virtualenv in new shells.
pub fn venv_env(interpreter: Option<&rustpy_run::Interpreter>) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(i) = interpreter {
        if i.is_venv {
            let bin = i.path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
            let path = std::env::var("PATH").unwrap_or_default();
            env.push(("VIRTUAL_ENV".into(), i.prefix.to_string_lossy().into_owned()));
            env.push(("PATH".into(), format!("{}{}{}", bin.display(), if cfg!(windows) { ";" } else { ":" }, path)));
            env.push(("VIRTUAL_ENV_PROMPT".into(), i.prefix.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        }
    }
    env
}
