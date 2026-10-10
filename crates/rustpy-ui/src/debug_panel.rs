//! Debug tool window: frames, variables, watches, console (roadmap §3.3).

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Color32, Sense, Vec2};
use rustpy_debug::{DebugSession, DebugState, Variable};
use rustpy_run::OutputKind;

use crate::theme::UiTheme;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum DebugTab {
    Debugger,
    Console,
}

pub enum DebugEvent {
    Navigate(PathBuf, usize),
    Status(String),
}

pub struct DebugPanel {
    pub tab: DebugTab,
    pub expanded: HashSet<i64>,
    pub watch_input: String,
    pub repl_input: String,
    pub show_library_frames: bool,
    pub frames_width: f32,
}

impl Default for DebugPanel {
    fn default() -> Self {
        Self { tab: DebugTab::Debugger, expanded: HashSet::new(), watch_input: String::new(), repl_input: String::new(), show_library_frames: false, frames_width: 340.0 }
    }
}

impl DebugPanel {
    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, session: Option<&mut DebugSession>, mono: egui::FontId) -> Vec<DebugEvent> {
        let mut events = Vec::new();
        let Some(session) = session else {
            ui.label(egui::RichText::new("No debug session. Use Debug 🐞 (Shift+F9) with a breakpoint set (Ctrl+F8).").color(theme.text_dim));
            return events;
        };
        // Toolbar.
        ui.horizontal(|ui| {
            let stopped = session.is_stopped();
            let active = session.is_active();
            if ui.add_enabled(stopped, egui::Button::new("▶ Resume")).on_hover_text("Resume Program (F9)").clicked() {
                session.continue_();
            }
            if ui.add_enabled(active && !stopped, egui::Button::new("❚❚ Pause")).on_hover_text("Pause").clicked() {
                session.pause();
            }
            if ui.add_enabled(active, egui::Button::new(egui::RichText::new("■ Stop").color(theme.error))).on_hover_text("Stop (Ctrl+F2)").clicked() {
                session.stop();
            }
            ui.separator();
            if ui.add_enabled(stopped, egui::Button::new("⤵ Step Over")).on_hover_text("Step Over (F8)").clicked() {
                session.step_over();
            }
            if ui.add_enabled(stopped, egui::Button::new("⤓ Step Into")).on_hover_text("Step Into (F7)").clicked() {
                session.step_into();
            }
            if ui.add_enabled(stopped, egui::Button::new("⤒ Step Out")).on_hover_text("Step Out (Shift+F8)").clicked() {
                session.step_out();
            }
            ui.separator();
            if ui.selectable_label(self.tab == DebugTab::Debugger, "Debugger").clicked() {
                self.tab = DebugTab::Debugger;
            }
            if ui.selectable_label(self.tab == DebugTab::Console, "Console").clicked() {
                self.tab = DebugTab::Console;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let status = match &session.state {
                    DebugState::Starting => "Connecting to debugger…".to_string(),
                    DebugState::Running => "Running".to_string(),
                    DebugState::Stopped { reason, description, .. } => {
                        if let Some((id, desc, _)) = &session.exception_info {
                            format!("Stopped: {id}: {desc}")
                        } else if description.is_empty() {
                            format!("Stopped ({reason})")
                        } else {
                            format!("Stopped ({reason}): {description}")
                        }
                    }
                    DebugState::Terminated(code) => format!("Finished (exit code {})", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())),
                    DebugState::Failed(e) => format!("Failed: {e}"),
                };
                let color = match &session.state {
                    DebugState::Stopped { .. } => theme.warning,
                    DebugState::Failed(_) => theme.error,
                    _ => theme.text_dim,
                };
                ui.label(egui::RichText::new(status).color(color));
            });
        });
        ui.separator();
        match self.tab {
            DebugTab::Debugger => self.debugger_tab(ui, theme, session, &mut events),
            DebugTab::Console => self.console_tab(ui, theme, session, mono),
        }
        events
    }

    fn debugger_tab(&mut self, ui: &mut egui::Ui, theme: &UiTheme, session: &mut DebugSession, events: &mut Vec<DebugEvent>) {
        egui::Panel::left("debug_frames").resizable(true).default_size(self.frames_width).min_size(200.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Frames").strong());
                let thread_name = session.threads.iter().find(|t| Some(t.0) == match &session.state { DebugState::Stopped { thread_id, .. } => Some(*thread_id), _ => None }).map(|t| t.1.clone()).unwrap_or_else(|| "—".into());
                ui.label(egui::RichText::new(thread_name).color(theme.text_dim));
                ui.checkbox(&mut self.show_library_frames, "Library frames");
            });
            ui.separator();
            let mut select: Option<usize> = None;
            egui::ScrollArea::vertical().id_salt("debug_frames_list").auto_shrink([false, false]).show(ui, |ui| {
                for (i, f) in session.frames.iter().enumerate() {
                    if f.is_library && !self.show_library_frames && i != session.selected_frame {
                        continue;
                    }
                    let file = f.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let text = format!("{}, {}:{}", f.name, file, f.line);
                    let color = if f.is_library { theme.text_dim } else { theme.text };
                    let resp = ui.selectable_label(i == session.selected_frame, egui::RichText::new(text).color(color));
                    if resp.clicked() {
                        select = Some(i);
                    }
                }
                if session.frames.is_empty() {
                    ui.label(egui::RichText::new(if session.is_stopped() { "Loading frames…" } else { "Frames are available when the program is suspended" }).color(theme.text_dim));
                }
            });
            if let Some(i) = select {
                session.select_frame(i);
                if let Some(f) = session.frames.get(i) {
                    if let Some(p) = &f.path {
                        events.push(DebugEvent::Navigate(p.clone(), f.line));
                    }
                }
            }
        });
        // Variables + watches.
        egui::ScrollArea::vertical().id_salt("debug_vars").auto_shrink([false, false]).show(ui, |ui| {
            ui.label(egui::RichText::new("Variables").strong());
            if session.scopes.is_empty() {
                ui.label(egui::RichText::new(if session.is_stopped() { "Loading…" } else { "No variables (program is running)" }).color(theme.text_dim));
            }
            let scopes = session.scopes.clone();
            for scope in &scopes {
                let header = format!("{}{}", scope.name, if scope.expensive { " (expensive)" } else { "" });
                let open_default = scope.name.starts_with("Local");
                let id = ui.make_persistent_id(("scope", scope.variables_reference));
                egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open_default).show_header(ui, |ui| {
                    ui.label(egui::RichText::new(header).color(theme.text));
                }).body(|ui| {
                    if !session.variables.contains_key(&scope.variables_reference) {
                        session.request_variables(scope.variables_reference);
                    }
                    self.variables_tree(ui, theme, session, scope.variables_reference, 0);
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Watches").strong());
                let resp = ui.add(egui::TextEdit::singleline(&mut self.watch_input).hint_text("Add watch expression…").desired_width(220.0));
                if ((resp.lost_focus() || resp.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) || ui.small_button("+").clicked()) && !self.watch_input.trim().is_empty() {
                    let expr = self.watch_input.trim().to_string();
                    session.add_watch(&expr);
                    self.watch_input.clear();
                }
            });
            let mut remove: Option<usize> = None;
            for (i, w) in session.watches.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("×").clicked() {
                        remove = Some(i);
                    }
                    match (&w.result, &w.error) {
                        (Some(v), _) => {
                            ui.label(egui::RichText::new(format!("{} = ", w.expression)).color(theme.text));
                            ui.label(egui::RichText::new(&v.value).color(theme.accent));
                            ui.label(egui::RichText::new(format!("{{{}}}", v.type_name)).color(theme.text_dim).small());
                        }
                        (None, Some(e)) => {
                            ui.label(egui::RichText::new(format!("{} = ", w.expression)).color(theme.text));
                            ui.label(egui::RichText::new(e).color(theme.error));
                        }
                        _ => {
                            ui.label(egui::RichText::new(format!("{} = …", w.expression)).color(theme.text_dim));
                        }
                    }
                });
            }
            if let Some(i) = remove {
                session.remove_watch(i);
            }
        });
    }

    fn variables_tree(&mut self, ui: &mut egui::Ui, theme: &UiTheme, session: &mut DebugSession, reference: i64, depth: usize) {
        let Some(vars) = session.variables.get(&reference).cloned() else {
            ui.label(egui::RichText::new("…").color(theme.text_dim));
            return;
        };
        if vars.is_empty() {
            ui.label(egui::RichText::new("(empty)").color(theme.text_dim));
        }
        for v in vars {
            self.variable_row(ui, theme, session, &v, depth);
        }
    }

    fn variable_row(&mut self, ui: &mut egui::Ui, theme: &UiTheme, session: &mut DebugSession, v: &Variable, depth: usize) {
        let expandable = v.variables_reference != 0 && depth < 8;
        let expanded = expandable && self.expanded.contains(&v.variables_reference);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
        }
        let x = rect.left() + 6.0 + depth as f32 * 14.0;
        let y = rect.center().y;
        if expandable {
            ui.painter().text(egui::Pos2::new(x, y), egui::Align2::LEFT_CENTER, if expanded { "▼" } else { "▶" }, egui::FontId::proportional(9.0), theme.text_dim);
        }
        let name_color = if v.name.starts_with("__") { theme.text_dim } else { Color32::from_rgb(0xC8, 0x8F, 0xD6) };
        let name_galley = ui.fonts_mut(|f| f.layout_no_wrap(v.name.clone(), egui::FontId::proportional(13.0), name_color));
        ui.painter().galley(egui::Pos2::new(x + 14.0, y - name_galley.size().y / 2.0), name_galley.clone(), name_color);
        let mut value = v.value.clone();
        if value.chars().count() > 160 {
            value = value.chars().take(157).collect();
            value.push('…');
        }
        let value = value.replace('\n', "⏎");
        let text = format!(" = {}", value);
        let g = ui.fonts_mut(|f| f.layout_no_wrap(text, egui::FontId::proportional(13.0), theme.text));
        let vx = x + 14.0 + name_galley.size().x;
        ui.painter().galley(egui::Pos2::new(vx, y - g.size().y / 2.0), g.clone(), theme.text);
        if !v.type_name.is_empty() {
            ui.painter().text(egui::Pos2::new(vx + g.size().x + 8.0, y), egui::Align2::LEFT_CENTER, format!("{{{}}}", v.type_name), egui::FontId::proportional(11.0), theme.text_dim);
        }
        if resp.clicked() && expandable {
            if expanded {
                self.expanded.remove(&v.variables_reference);
            } else {
                self.expanded.insert(v.variables_reference);
                session.request_variables(v.variables_reference);
            }
        }
        resp.on_hover_text(&v.value);
        if expanded {
            self.variables_tree(ui, theme, session, v.variables_reference, depth + 1);
        }
    }

    fn console_tab(&mut self, ui: &mut egui::Ui, theme: &UiTheme, session: &mut DebugSession, mono: egui::FontId) {
        let bottom_h = 30.0;
        let avail = ui.available_height() - bottom_h;
        egui::ScrollArea::vertical().id_salt("debug_console").auto_shrink([false, false]).max_height(avail.max(40.0)).stick_to_bottom(true).show(ui, |ui| {
            for chunk in &session.output {
                let color = match chunk.kind {
                    OutputKind::Stderr => theme.error,
                    OutputKind::System => theme.text_dim,
                    OutputKind::Stdout => theme.text,
                };
                for line in chunk.text.lines() {
                    ui.label(egui::RichText::new(line).font(mono.clone()).color(color));
                }
            }
            for (kind, text) in &session.repl_results {
                let (prefix, color) = if kind == "input" { (">>> ", theme.accent) } else { ("", theme.text) };
                ui.label(egui::RichText::new(format!("{prefix}{text}")).font(mono.clone()).color(color));
            }
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(">>>").color(theme.accent).font(mono.clone()));
            let resp = ui.add_enabled(session.is_stopped(), egui::TextEdit::singleline(&mut self.repl_input).desired_width(f32::INFINITY).font(mono.clone()).hint_text("Evaluate expression in the current frame (program must be suspended)"));
            if (resp.lost_focus() || resp.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !self.repl_input.trim().is_empty() {
                let expr = std::mem::take(&mut self.repl_input);
                session.evaluate_repl(expr.trim());
                resp.request_focus();
            }
        });
    }
}
