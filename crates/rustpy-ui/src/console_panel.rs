//! Python Console tool window backed by `rustpy-console`: prompt with history and
//! continuation, streamed output, variables pane with lazy expansion, completion.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use egui::{Color32, Sense, Vec2};
use rustpy_console::{Completion, ConsoleEvent, ConsoleSession, History, VarInfo};

use crate::theme::UiTheme;

#[derive(Clone)]
enum Line {
    Input(String),
    Stdout(String),
    Stderr(String),
    Result(String),
    System(String),
}

pub struct PythonConsole {
    session: Option<ConsoleSession>,
    lines: Vec<Line>,
    pub input: String,
    buffer: String,
    continuation: bool,
    history: History,
    vars: Vec<VarInfo>,
    children: HashMap<String, Vec<VarInfo>>,
    expanded: HashSet<String>,
    /// The latest request whose answer is awaited.
    pending_exec: Option<u64>,
    /// Typed input awaiting its answer, oldest first: request id and the code
    /// sent. Only these answers move the prompt (`...`) and add history entries.
    typed: VecDeque<(u64, String)>,
    completions: Vec<Completion>,
    completion_prefix: String,
    completion_selected: usize,
    completion_visible: bool,
    pub show_variables: bool,
    pub focused: bool,
    pub want_focus: bool,
    ready: Option<String>,
    error: Option<String>,
    history_dir: Option<PathBuf>,
    /// A start was attempted: the tool window starts the console only the first
    /// time it is shown, so one that was stopped, exited or could not start
    /// stays that way (no restart on every frame) until Rerun or editor code.
    start_attempted: bool,
    /// Rerun (⟳) was pressed while no console session exists.
    start_requested: bool,
    /// Captured table JSON from "View as table" (consumed by the app).
    pub table_json: Option<(String, String)>,
    pub table_request: Option<String>,
}

impl Default for PythonConsole {
    fn default() -> Self {
        Self { session: None, lines: Vec::new(), input: String::new(), buffer: String::new(), continuation: false, history: History::in_memory(), vars: Vec::new(), children: HashMap::new(), expanded: HashSet::new(), pending_exec: None, typed: VecDeque::new(), completions: Vec::new(), completion_prefix: String::new(), completion_selected: 0, completion_visible: false, show_variables: true, focused: false, want_focus: false, ready: None, error: None, history_dir: None, start_attempted: false, start_requested: false, table_json: None, table_request: None }
    }
}

impl PythonConsole {
    pub fn is_running(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.is_running())
    }

    pub fn request_focus(&mut self) {
        self.want_focus = true;
    }

    /// Whether the tool window should start the console now: the first time
    /// it is shown, or after Rerun (⟳) while no session exists.
    pub fn take_start_request(&mut self) -> bool {
        let wanted = (!self.start_attempted || self.start_requested) && !self.is_running();
        self.start_requested = false;
        wanted
    }

    /// Rerun (⟳): restarts the session, or asks the app to start a new one.
    fn rerun(&mut self) {
        match &mut self.session {
            Some(s) => {
                s.restart();
                self.lines.push(Line::System("Console restarted".into()));
                self.vars.clear();
                self.children.clear();
                self.continuation = false;
                self.buffer.clear();
                self.forget_requests();
            }
            None => self.start_requested = true,
        }
    }

    /// Starts (or restarts) the session with the given interpreter.
    pub fn start(&mut self, interpreter: &Path, cwd: &Path, env: &[(String, String)], project_root: &Path) {
        self.start_attempted = true;
        self.start_requested = false;
        if let Some(s) = &mut self.session {
            s.stop();
        }
        let startup = format!("import sys\nsys.path.insert(0, {:?})\n", project_root.display().to_string());
        self.lines.clear();
        self.vars.clear();
        self.children.clear();
        self.ready = None;
        self.error = None;
        self.continuation = false;
        self.buffer.clear();
        self.forget_requests();
        let hist_dir = project_root.join(".rustpy");
        let _ = std::fs::create_dir_all(&hist_dir);
        self.history = History::load(&hist_dir);
        self.history_dir = Some(hist_dir);
        match ConsoleSession::start(interpreter, cwd, env, &startup) {
            Ok(s) => {
                self.lines.push(Line::System(format!("Python console: {}", interpreter.display())));
                self.session = Some(s);
            }
            Err(e) => self.error = Some(format!("Cannot start the console: {e}")),
        }
    }

    pub fn stop(&mut self) {
        if let Some(s) = &mut self.session {
            s.stop();
        }
        self.session = None;
        self.continuation = false;
        self.buffer.clear();
        self.forget_requests();
    }

    /// Why the last start failed, if it did.
    pub fn start_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Runs `code` sent from the editor (*Execute Selection*, *Run Cell*): it is
    /// echoed like typed input, recorded in the history and executed as one
    /// fragment, so a block ending with `def`/`for` runs without waiting for a
    /// blank line. An unfinished statement typed at the prompt is abandoned.
    /// Returns false when the console is not running.
    pub fn execute_fragment(&mut self, code: &str) -> bool {
        if self.session.is_none() {
            return false;
        }
        self.abandon_unfinished_input();
        let Some(s) = &mut self.session else { return false };
        self.lines.push(Line::Input(code.trim_end().to_string()));
        self.history.push(code);
        self.pending_exec = Some(s.exec_fragment(code));
        true
    }

    /// *Run File in Python Console*: runs the script in the console namespace
    /// and echoes the equivalent `runfile(…)` call (kept in the history).
    pub fn run_file(&mut self, path: &Path, args: &[String], wdir: Option<&Path>, env: &[(String, String)]) -> bool {
        if self.session.is_none() {
            return false;
        }
        self.abandon_unfinished_input();
        let Some(s) = &mut self.session else { return false };
        let wdir_text = wdir.map(|w| w.to_string_lossy().into_owned());
        let command = crate::editor::console_code::runfile_command(&path.to_string_lossy(), args, wdir_text.as_deref());
        self.lines.push(Line::Input(command.clone()));
        self.history.push(&command);
        self.pending_exec = Some(s.run_file(path, args, wdir, env));
        true
    }

    /// Executes `code` as if typed (used by smoke tests and "Execute selection in console").
    pub fn execute(&mut self, code: &str) {
        let Some(s) = &mut self.session else { return };
        let code = code.to_string();
        self.lines.push(Line::Input(code.clone()));
        let full = if self.continuation { format!("{}{}", self.buffer, code) } else { code.clone() };
        let id = s.exec(&full);
        self.pending_exec = Some(id);
        self.typed.push_back((id, full.clone()));
        self.buffer = full;
        self.buffer.push('\n');
    }

    /// Asks the interpreter for a JSON table of `expr` (DataFrame, ndarray, list of rows/dicts, dict).
    pub fn request_table(&mut self, expr: &str) {
        let Some(s) = &mut self.session else { return };
        let code = format!(r###"
def __rustpy_table(obj):
    import json
    cols, rows = [], []
    try:
        import pandas as _pd
        if isinstance(obj, _pd.DataFrame):
            cols = [str(c) for c in obj.columns]
            rows = [[str(v) for v in r] for r in obj.head(1000).itertuples(index=False)]
            return json.dumps({{"columns": cols, "rows": rows, "total": int(len(obj))}})
        if isinstance(obj, _pd.Series):
            return json.dumps({{"columns": ["index", "value"], "rows": [[str(i), str(v)] for i, v in obj.head(1000).items()], "total": int(len(obj))}})
    except Exception:
        pass
    try:
        import numpy as _np
        if isinstance(obj, _np.ndarray):
            a = obj if obj.ndim == 2 else obj.reshape(-1, 1)
            cols = [str(i) for i in range(a.shape[1])]
            rows = [[str(v) for v in r] for r in a[:1000].tolist()]
            return json.dumps({{"columns": cols, "rows": rows, "total": int(a.shape[0])}})
    except Exception:
        pass
    if isinstance(obj, dict):
        return json.dumps({{"columns": ["key", "value"], "rows": [[str(k), repr(v)] for k, v in list(obj.items())[:1000]], "total": len(obj)}})
    seq = list(obj)[:1000] if hasattr(obj, "__iter__") and not isinstance(obj, (str, bytes)) else [obj]
    if seq and all(isinstance(r, dict) for r in seq):
        cols = []
        for r in seq:
            for k in r:
                if str(k) not in cols:
                    cols.append(str(k))
        rows = [[repr(r.get(c, r.get(k, ""))) for c, k in zip(cols, cols)] for r in seq]
        return json.dumps({{"columns": cols, "rows": rows, "total": len(seq)}})
    if seq and all(isinstance(r, (list, tuple)) for r in seq):
        width = max(len(r) for r in seq)
        return json.dumps({{"columns": [str(i) for i in range(width)], "rows": [[repr(v) for v in r] + [""] * (width - len(r)) for r in seq], "total": len(seq)}})
    return json.dumps({{"columns": ["value"], "rows": [[repr(v)] for v in seq], "total": len(seq)}})
print("##rustpy-table##" + __rustpy_table({expr}))
"###);
        self.table_request = Some(expr.to_string());
        // The helper compiles in "single" mode, so ship the multi-statement helper as one exec() line.
        let line = format!("exec({}); del __rustpy_table", serde_json::to_string(&code).unwrap_or_default());
        s.exec(&line);
    }

    /// Drains session events; returns true when something changed.
    pub fn poll(&mut self) -> bool {
        let Some(s) = &mut self.session else { return false };
        let events = s.poll();
        if events.is_empty() {
            return false;
        }
        let mut vars_needed = false;
        for ev in events {
            match ev {
                ConsoleEvent::Stdout(t) if t.contains("##rustpy-table##") => {
                    if let Some(json) = t.split("##rustpy-table##").nth(1) {
                        let name = self.table_request.take().unwrap_or_default();
                        self.table_json = Some((name, json.trim().to_string()));
                    }
                }
                ConsoleEvent::Stdout(t) => self.lines.push(Line::Stdout(t)),
                ConsoleEvent::Stderr(t) => self.lines.push(Line::Stderr(t)),
                ConsoleEvent::Result { id, value, error, more } => {
                    // Code from the editor and internal requests (tables) leave
                    // the input typed at the prompt alone.
                    if let Some(pos) = self.typed.iter().position(|(t, _)| *t == id) {
                        let (_, code) = self.typed.remove(pos).unwrap_or_default();
                        let entry = code.trim_end();
                        if !more && !entry.is_empty() {
                            self.history.push(entry);
                        }
                        // The latest typed input decides the prompt.
                        if self.typed.is_empty() {
                            self.continuation = more;
                            self.buffer = if more { format!("{code}\n") } else { String::new() };
                        }
                    }
                    if !more {
                        vars_needed = true;
                    }
                    if let Some(v) = value {
                        self.lines.push(Line::Result(v));
                    }
                    let _ = error;
                    if self.pending_exec == Some(id) {
                        self.pending_exec = None;
                    }
                }
                ConsoleEvent::Completions { items, prefix, .. } => {
                    self.completions = items;
                    self.completion_prefix = prefix;
                    self.completion_selected = 0;
                    self.completion_visible = !self.completions.is_empty();
                }
                ConsoleEvent::Vars { items, .. } => self.vars = items,
                ConsoleEvent::Children { name, items, .. } => {
                    self.children.insert(name, items);
                }
                ConsoleEvent::Ready { version, executable } => self.ready = Some(format!("Python {version} ({executable})")),
                ConsoleEvent::Exited(code) => {
                    self.lines.push(Line::System(format!("Process finished with exit code {code}")));
                    // No answers will come.
                    self.pending_exec = None;
                    self.typed.clear();
                }
                ConsoleEvent::Failed(e) => {
                    self.error = Some(e);
                    self.pending_exec = None;
                    self.typed.clear();
                }
            }
        }
        if vars_needed {
            s.request_vars();
        }
        true
    }

    /// Abandons a statement left unfinished at the prompt (`...`) when code from
    /// the editor runs; typed input still waiting for its answer is left to it.
    fn abandon_unfinished_input(&mut self) {
        if self.typed.is_empty() {
            self.continuation = false;
            self.buffer.clear();
        }
    }

    /// No answers will come (new or dead process).
    fn forget_requests(&mut self) {
        self.pending_exec = None;
        self.typed.clear();
    }

    fn submit(&mut self) {
        let code = std::mem::take(&mut self.input);
        self.history.reset_cursor();
        self.completion_visible = false;
        self.execute(&code);
    }

    fn accept_completion(&mut self) {
        if let Some(c) = self.completions.get(self.completion_selected) {
            let name = c.name.clone();
            let plen = self.completion_prefix.len();
            if self.input.ends_with(&self.completion_prefix) {
                let cut = self.input.len() - plen;
                self.input.truncate(cut);
            }
            self.input.push_str(&name);
        }
        self.completion_visible = false;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, mono: egui::FontId) {
        let running = self.is_running();
        ui.horizontal(|ui| {
            if ui.button("⟳").on_hover_text("Rerun console (restart the interpreter)").clicked() {
                self.rerun();
            }
            if ui.add_enabled(running, egui::Button::new("Interrupt")).on_hover_text("Send KeyboardInterrupt (Ctrl+C)").clicked() {
                if let Some(s) = &mut self.session {
                    s.interrupt();
                }
            }
            if ui.add_enabled(running, egui::Button::new(egui::RichText::new("■ Stop").color(theme.error))).on_hover_text("Stop the console (Rerun starts it again)").clicked() {
                self.stop();
                self.lines.push(Line::System("Console stopped".into()));
            }
            if ui.button("Clear").clicked() {
                self.lines.clear();
            }
            ui.toggle_value(&mut self.show_variables, "Variables");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let status = match (&self.error, &self.ready, running) {
                    (Some(e), _, _) => (e.clone(), theme.error),
                    (_, Some(r), true) => (r.clone(), theme.text_dim),
                    (_, _, true) => ("Starting…".to_string(), theme.text_dim),
                    _ => ("Not running".to_string(), theme.text_dim),
                };
                ui.label(egui::RichText::new(status.0).color(status.1).small());
            });
        });
        ui.separator();
        if self.show_variables {
            egui::Panel::right("console_vars").resizable(true).default_size(320.0).min_size(160.0).show(ui, |ui| {
                ui.label(egui::RichText::new("Variables").strong());
                egui::ScrollArea::vertical().id_salt("console_vars_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    if self.vars.is_empty() {
                        ui.label(egui::RichText::new("No variables yet").color(theme.text_dim));
                    }
                    let vars = self.vars.clone();
                    let mut to_inspect: Vec<String> = Vec::new();
                    for v in &vars {
                        self.var_row(ui, theme, v, 0, &mut to_inspect);
                    }
                    for expr in to_inspect {
                        if let Some(e) = expr.strip_prefix("##table##") {
                            let e = e.to_string();
                            self.request_table(&e);
                        } else if let Some(s) = &mut self.session {
                            s.inspect(&expr);
                        }
                    }
                });
            });
        }
        // Output + prompt.
        let input_h = 30.0 + 18.0 * (self.input.matches('\n').count() as f32).min(6.0);
        let avail = ui.available_height() - input_h - 8.0;
        egui::ScrollArea::vertical().id_salt("console_output").auto_shrink([false, false]).max_height(avail.max(40.0)).stick_to_bottom(true).show(ui, |ui| {
            for line in &self.lines {
                let (prefix, text, color) = match line {
                    Line::Input(t) => (">>> ", t.as_str(), theme.accent),
                    Line::Stdout(t) => ("", t.as_str(), theme.text),
                    Line::Stderr(t) => ("", t.as_str(), theme.error),
                    Line::Result(t) => ("", t.as_str(), Color32::from_rgb(0x6A, 0xB0, 0xDE)),
                    Line::System(t) => ("", t.as_str(), theme.text_dim),
                };
                for (i, l) in text.lines().enumerate() {
                    let p = if i == 0 { prefix } else if prefix.is_empty() { "" } else { "... " };
                    ui.label(egui::RichText::new(format!("{p}{l}")).font(mono.clone()).color(color));
                }
            }
        });
        // Completion popup.
        if self.completion_visible && !self.completions.is_empty() {
            let mut pick: Option<usize> = None;
            egui::Frame::popup(ui.style()).fill(theme.panel_bg).show(ui, |ui| {
                ui.set_max_height(160.0);
                egui::ScrollArea::vertical().id_salt("console_completion").show(ui, |ui| {
                    for (i, c) in self.completions.iter().enumerate().take(50) {
                        let text = format!("{}  {}", c.name, c.kind);
                        if ui.selectable_label(i == self.completion_selected, egui::RichText::new(text).font(mono.clone())).clicked() {
                            pick = Some(i);
                        }
                    }
                });
            });
            if let Some(i) = pick {
                self.completion_selected = i;
                self.accept_completion();
            }
        }
        ui.horizontal(|ui| {
            let prompt = if self.continuation { "... " } else { ">>> " };
            ui.label(egui::RichText::new(prompt).font(mono.clone()).color(theme.accent));
            let resp = ui.add_enabled(running, egui::TextEdit::multiline(&mut self.input).font(egui::TextStyle::Monospace).desired_rows(1).desired_width(f32::INFINITY).lock_focus(true).hint_text(if running { "Enter runs, Shift+Enter inserts a newline, Up/Down history, Ctrl+Space completes" } else { "Console is not running" }));
            if self.want_focus {
                resp.request_focus();
                self.want_focus = false;
            }
            self.focused = resp.has_focus();
            if resp.has_focus() {
                let (enter, shift, up, down, esc, ctrl_space, tab) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.shift, i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Escape), i.modifiers.ctrl && i.key_pressed(egui::Key::Space), i.key_pressed(egui::Key::Tab)));
                if self.completion_visible {
                    if down {
                        self.completion_selected = (self.completion_selected + 1).min(self.completions.len().saturating_sub(1));
                    } else if up {
                        self.completion_selected = self.completion_selected.saturating_sub(1);
                    } else if enter || tab {
                        self.accept_completion();
                        if self.input.ends_with('\n') {
                            self.input.pop();
                        }
                    } else if esc {
                        self.completion_visible = false;
                    }
                } else if enter && !shift {
                    // The TextEdit already inserted the newline: remove it and run.
                    if self.input.ends_with('\n') {
                        self.input.pop();
                    }
                    self.submit();
                } else if up && !self.input.contains('\n') {
                    if let Some(h) = self.history.prev() {
                        self.input = h.to_string();
                    }
                } else if down && !self.input.contains('\n') {
                    self.input = self.history.next().map(|h| h.to_string()).unwrap_or_default();
                } else if ctrl_space {
                    if let Some(s) = &mut self.session {
                        let cursor = self.input.len();
                        s.complete(&self.input, cursor);
                    }
                } else if resp.changed() {
                    self.history.reset_cursor();
                    if self.input.ends_with('.') {
                        if let Some(s) = &mut self.session {
                            let cursor = self.input.len();
                            s.complete(&self.input, cursor);
                        }
                    }
                }
            }
        });
        if running || self.pending_exec.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
        }
    }

    fn var_row(&mut self, ui: &mut egui::Ui, theme: &UiTheme, v: &VarInfo, depth: usize, to_inspect: &mut Vec<String>) {
        let key = if v.expr.is_empty() { v.name.clone() } else { v.expr.clone() };
        let expanded = self.expanded.contains(&key);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
        }
        let x = rect.left() + 6.0 + depth as f32 * 14.0;
        let y = rect.center().y;
        if v.has_children {
            ui.painter().text(egui::Pos2::new(x, y), egui::Align2::LEFT_CENTER, if expanded { "▼" } else { "▶" }, egui::FontId::proportional(9.0), theme.text_dim);
        }
        let name_color = if v.is_module { theme.text_dim } else { Color32::from_rgb(0xC8, 0x8F, 0xD6) };
        let g = ui.fonts_mut(|f| f.layout_no_wrap(v.name.clone(), egui::FontId::proportional(13.0), name_color));
        ui.painter().galley(egui::Pos2::new(x + 14.0, y - g.size().y / 2.0), g.clone(), name_color);
        let mut value = v.value.clone();
        if value.chars().count() > 120 {
            value = value.chars().take(117).collect();
            value.push('…');
        }
        let text = format!(" = {}", value.replace('\n', "⏎"));
        let g2 = ui.fonts_mut(|f| f.layout_no_wrap(text, egui::FontId::proportional(13.0), theme.text));
        let vx = x + 14.0 + g.size().x;
        ui.painter().galley(egui::Pos2::new(vx, y - g2.size().y / 2.0), g2.clone(), theme.text);
        ui.painter().text(egui::Pos2::new(vx + g2.size().x + 8.0, y), egui::Align2::LEFT_CENTER, format!("{{{}}}", v.type_name), egui::FontId::proportional(11.0), theme.text_dim);
        resp.context_menu(|ui| {
            if ui.button("View as table (SciView)").clicked() {
                to_inspect.push(format!("##table##{key}"));
                ui.close();
            }
            if ui.button("Copy value").clicked() {
                ui.ctx().copy_text(v.value.clone());
                ui.close();
            }
        });
        if resp.clicked() && v.has_children {
            if expanded {
                self.expanded.remove(&key);
            } else {
                self.expanded.insert(key.clone());
                if !self.children.contains_key(&key) {
                    to_inspect.push(key.clone());
                }
            }
        }
        resp.on_hover_text(&v.value);
        if expanded {
            match self.children.get(&key).cloned() {
                Some(children) => {
                    for c in &children {
                        self.var_row(ui, theme, c, depth + 1, to_inspect);
                    }
                }
                None => {
                    ui.label(egui::RichText::new("…").color(theme.text_dim));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Polls until no request is outstanding.
    fn settle(c: &mut PythonConsole) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while c.pending_exec.is_some() && std::time::Instant::now() < deadline {
            c.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(c.pending_exec.is_none(), "console did not answer; lines: {:?}", c.lines.iter().map(line_text).collect::<Vec<_>>());
    }

    fn line_text(l: &Line) -> String {
        match l {
            Line::Input(t) => format!(">>> {t}"),
            Line::Stdout(t) | Line::Stderr(t) | Line::Result(t) | Line::System(t) => t.clone(),
        }
    }

    #[test]
    fn editor_code_is_echoed_and_runs_as_a_fragment() {
        let dir = std::env::temp_dir().join(format!("rustpy-console-panel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("job.py"), "import sys\nanswer = 6 * 7\nprint('job', sys.argv[1:])\n").unwrap();
        let mut c = PythonConsole::default();
        c.start(Path::new("python3"), &dir, &[], &dir);
        if !c.is_running() {
            eprintln!("python3 not available; skipping");
            return;
        }
        // Nothing is sent while the console is stopped.
        let mut stopped = PythonConsole::default();
        assert!(!stopped.execute_fragment("1"));

        // A typed open block leaves the prompt in continuation mode...
        c.execute("def f():");
        settle(&mut c);
        assert!(c.continuation);
        // ...code from the editor abandons it and runs in one go, trailing expression shown.
        assert!(c.execute_fragment("def f():\n    return 41\n\nf() + 1"));
        settle(&mut c);
        assert!(!c.continuation && c.buffer.is_empty());
        let texts: Vec<String> = c.lines.iter().map(line_text).collect();
        assert!(texts.contains(&">>> def f():\n    return 41\n\nf() + 1".to_string()), "{texts:?}");
        assert_eq!(texts.last().map(String::as_str), Some("42"), "{texts:?}");
        assert_eq!(c.history.entries().last().map(String::as_str), Some("def f():\n    return 41\n\nf() + 1"));

        // Run File: echoed as a runfile() call, variables stay in the console.
        assert!(c.run_file(&dir.join("job.py"), &["a".into()], Some(&dir), &[]));
        settle(&mut c);
        let texts: Vec<String> = c.lines.iter().map(line_text).collect();
        let echo = format!(">>> runfile('{}', args=['a'], wdir='{}')", dir.join("job.py").display(), dir.display());
        assert!(texts.contains(&echo), "{texts:?}");
        assert!(texts.contains(&"job ['a']\n".to_string()), "{texts:?}");
        c.execute("answer");
        settle(&mut c);
        assert_eq!(c.lines.last().map(line_text).as_deref(), Some("42"));
        c.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tool_window_starts_the_console_once() {
        let dir = std::env::temp_dir().join(format!("rustpy-console-panel-start-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = PythonConsole::default();
        assert!(c.take_start_request(), "started when the window is first shown");
        // A console that cannot start is not retried on every frame...
        c.start(Path::new("/nonexistent/python-xyz"), &dir, &[], &dir);
        assert!(!c.is_running() && c.start_error().is_some());
        assert!(!c.take_start_request());
        assert!(!c.take_start_request());
        // ...until Rerun asks for one new attempt.
        c.rerun();
        assert!(c.take_start_request());
        assert!(!c.take_start_request());
        // A stopped console stays stopped, with its output.
        c.start(Path::new("python3"), &dir, &[], &dir);
        if c.is_running() {
            c.execute("1 + 1");
            settle(&mut c);
            c.stop();
            assert!(!c.is_running() && !c.take_start_request());
            assert!(c.lines.iter().map(line_text).any(|t| t == "2"), "the output is kept");
            c.rerun();
            assert!(c.take_start_request());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn results_only_affect_the_typed_input_they_answer() {
        let dir = std::env::temp_dir().join(format!("rustpy-console-panel-ids-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = PythonConsole::default();
        c.start(Path::new("python3"), &dir, &[], &dir);
        if !c.is_running() {
            eprintln!("python3 not available; skipping");
            return;
        }
        // A cell sent from the editor is still running when an unfinished block
        // is typed at the prompt: the cell's result must not end that block.
        assert!(c.execute_fragment("import time\ntime.sleep(0.5)\n'slept'"));
        c.execute("def g():");
        settle(&mut c);
        assert!(c.continuation, "the typed block still waits for its body");
        assert_eq!(c.buffer, "def g():\n");
        c.execute("    return 7");
        c.execute("");
        settle(&mut c);
        assert!(!c.continuation && c.buffer.is_empty());
        c.execute("g()");
        settle(&mut c);
        assert_eq!(c.lines.last().map(line_text).as_deref(), Some("7"));
        let history = c.history.entries().to_vec();
        assert!(history.contains(&"def g():\n    return 7".to_string()), "{history:?}");
        assert!(!history.contains(&"def g():".to_string()), "an unfinished block is not a history entry: {history:?}");
        // A table request answered while a block is open does not close it either.
        c.execute("for i in range(2):");
        settle(&mut c);
        assert!(c.continuation);
        c.request_table("[[1, 2]]");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while c.table_json.is_none() && std::time::Instant::now() < deadline {
            c.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(c.table_json.is_some(), "the table arrived");
        c.poll();
        assert!(c.continuation && c.buffer == "for i in range(2):\n", "buffer: {:?}", c.buffer);
        // When the process dies with a request outstanding, nothing is awaited any more.
        c.execute_fragment("import os\nos._exit(3)");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while c.is_running() && std::time::Instant::now() < deadline {
            c.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        c.poll();
        assert!(!c.is_running());
        assert_eq!(c.pending_exec, None);
        c.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
