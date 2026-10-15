//! Jupyter notebook editor (`.ipynb`): code/Markdown/raw cells with
//! highlighted editors, outputs (text, images, errors), a kernel per notebook
//! and Jupyter-style keys (Shift+Enter, Ctrl+Enter, Alt+Enter; in command mode
//! A/B insert, D D delete, M/Y change type, J/K or arrows move, Enter edits).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use egui::{Color32, Key, Modifiers, RichText};
use rustpy_highlight::{ColorScheme, HighlightTag};
use rustpy_notebook::{Cell, CellKind, CellRunner, CellStatus, KernelState, Notebook, Output};

use crate::theme::{rgb, UiTheme};

/// One notebook model/kernel authority, independently presented by split editors.
pub struct NotebookTab {
    data: std::sync::Arc<std::sync::Mutex<NotebookData>>,
    presentation: NotebookPresentation,
    view_id: egui::Id,
    seen_revision: u64,
    seen_output_revision: u64,
    pub keys_enabled: bool,
}
#[derive(Default)]
struct NotebookPresentation {
    selected: usize,
    editing: Option<usize>,
    focus_cell: Option<usize>,
    textures: HashMap<(String, usize), egui::TextureHandle>,
    pending_d: bool,
    scroll_to_selected: bool,
}
impl NotebookPresentation {
    fn swap(&mut self, data: &mut NotebookData) {
        std::mem::swap(&mut self.selected, &mut data.selected);
        std::mem::swap(&mut self.editing, &mut data.editing);
        std::mem::swap(&mut self.focus_cell, &mut data.focus_cell);
        std::mem::swap(&mut self.textures, &mut data.textures);
        std::mem::swap(&mut self.pending_d, &mut data.pending_d);
        std::mem::swap(&mut self.scroll_to_selected, &mut data.scroll_to_selected);
    }
}
fn notebook_view_id() -> egui::Id {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    egui::Id::new((
        "notebook_instance",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    ))
}
impl NotebookTab {
    /// Append through the shared notebook authority so every split observes the edit.
    pub fn append_markdown(&mut self, source: String) -> Result<(), String> {
        let mut data = self.data.lock().expect("notebook authority poisoned");
        let index = data.nb.cells.len();
        data.nb.insert_cell(index, Cell::markdown(source));
        data.dirty = true;
        data.revision = data.revision.wrapping_add(1);
        Ok(())
    }
    pub(crate) fn service_snapshot(&self) -> Option<(u64, KernelState)> {
        let data = self.data.lock().expect("notebook authority poisoned");
        Some((data.process_epoch, data.kernel.as_ref()?.state()))
    }
    pub(crate) fn restart_service(&mut self) {
        let mut data = self.data.lock().expect("notebook authority poisoned");
        data.debugger_endpoint = None;
        if let Some(kernel) = &mut data.kernel {
            kernel.restart();
        }
    }
    pub fn from_notebook(nb: Notebook) -> Self {
        Self {
            data: std::sync::Arc::new(std::sync::Mutex::new(NotebookData::from_notebook(nb))),
            presentation: NotebookPresentation::default(),
            view_id: notebook_view_id(),
            seen_revision: 0,
            seen_output_revision: 0,
            keys_enabled: true,
        }
    }
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let data = NotebookData::open(path)?;
        Ok(Self {
            data: std::sync::Arc::new(std::sync::Mutex::new(data)),
            presentation: NotebookPresentation::default(),
            view_id: notebook_view_id(),
            seen_revision: 0,
            seen_output_revision: 0,
            keys_enabled: true,
        })
    }
    pub fn split_view(&self) -> Self {
        Self {
            data: std::sync::Arc::clone(&self.data),
            presentation: NotebookPresentation {
                selected: self.presentation.selected,
                ..Default::default()
            },
            view_id: notebook_view_id(),
            seen_revision: self.seen_revision,
            seen_output_revision: self.seen_output_revision,
            keys_enabled: self.keys_enabled,
        }
    }
    /// Stable per-instance owner of a cell editor, independent of tab indices.
    pub fn cell_editor_id(&self, path: &Path, index: usize) -> egui::Id {
        egui::Id::new(("nb_cell", self.view_id, path, index))
    }
    pub fn shares_authority(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.data, &other.data)
    }
    pub fn authority_id(&self) -> usize {
        std::sync::Arc::as_ptr(&self.data) as usize
    }
    pub fn model(&self) -> Notebook {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .nb
            .clone()
    }
    pub fn text(&self) -> String {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .nb
            .to_string()
    }
    pub fn to_json(&self) -> serde_json::Value {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .nb
            .to_json()
    }
    pub fn is_dirty(&self) -> bool {
        self.data.lock().expect("notebook authority poisoned").dirty
    }
    pub fn set_dirty(&mut self, dirty: bool) {
        self.data.lock().expect("notebook authority poisoned").dirty = dirty;
    }
    pub fn synced_version(&self) -> Option<u64> {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .synced_version
    }
    pub fn set_synced_version(&mut self, version: Option<u64>) {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .synced_version = version;
    }
    pub fn set_cell_source(&mut self, index: usize, source: String) {
        let mut data = self.data.lock().expect("notebook authority poisoned");
        if let Some(cell) = data.nb.cells.get_mut(index) {
            cell.source = source;
            data.dirty = true;
            data.revision = data.revision.wrapping_add(1);
        }
    }
    pub fn selected(&self) -> usize {
        self.presentation.selected
    }
    pub fn select(&mut self, index: usize) {
        self.presentation.selected = index.min(
            self.data
                .lock()
                .expect("notebook authority poisoned")
                .nb
                .cells
                .len()
                .saturating_sub(1),
        );
    }
    pub fn replace_model(&mut self, nb: Notebook) {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .replace_model(nb);
    }
    pub fn is_busy(&self) -> bool {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .is_busy()
    }
    pub(crate) fn take_debugger_endpoint(&mut self) -> Option<Result<(String, u16), String>> {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .debugger_endpoint
            .take()
    }
    pub fn poll(&mut self) -> bool {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .poll()
    }
    pub(crate) fn quit_process_state(&self) -> String {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .quit_process_state()
    }
    pub(crate) fn stop_quit_process(&mut self) {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .stop_quit_process();
    }
    pub(crate) fn owns_quit_process(&self) -> bool {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .owns_quit_process()
    }
    pub fn shutdown(&mut self) {
        self.data
            .lock()
            .expect("notebook authority poisoned")
            .shutdown();
    }
    fn refresh_presentation(&mut self, data: &NotebookData) {
        if self.seen_revision != data.revision {
            self.presentation.editing = None;
            self.presentation.focus_cell = None;
        }
        if self.seen_revision != data.revision || self.seen_output_revision != data.output_revision
        {
            self.presentation.textures.clear();
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        scheme: &ColorScheme,
        mono: egui::FontId,
        interpreter: Option<&Path>,
        cwd: &Path,
        path: &Path,
    ) -> Vec<NotebookEvent> {
        let authority = std::sync::Arc::clone(&self.data);
        let mut data = authority.lock().expect("notebook authority poisoned");
        self.refresh_presentation(&data);
        self.presentation.swap(&mut data);
        data.view_id = self.view_id;
        data.keys_enabled = self.keys_enabled;
        let events = ui
            .push_id(self.view_id, |ui| {
                ui.add_enabled_ui(self.keys_enabled, |ui| {
                    data.ui(ui, theme, scheme, mono, interpreter, cwd, path)
                })
                .inner
            })
            .inner;
        self.seen_revision = data.revision;
        self.seen_output_revision = data.output_revision;
        self.presentation.swap(&mut data);
        events
    }
}

struct NotebookData {
    pub nb: Notebook,
    revision: u64,
    output_revision: u64,
    view_id: egui::Id,
    pub selected: usize,
    /// Cell whose editor has keyboard focus (edit mode); `None` = command mode.
    editing: Option<usize>,
    focus_cell: Option<usize>,
    kernel: Option<CellRunner>,
    process_epoch: u64,
    debugger_endpoint: Option<Result<(String, u16), String>>,
    pub kernel_error: Option<String>,
    /// The model changed since the document text was last synced.
    pub dirty: bool,
    /// Decoded image outputs by (cell id or index, output index).
    textures: HashMap<(String, usize), egui::TextureHandle>,
    pending_d: bool,
    scroll_to_selected: bool,
    /// Set by the app: false while a dialog or popup owns the keyboard.
    pub keys_enabled: bool,
    /// Version of the tab's document the model matches (the app reloads the
    /// model when undo/redo or a reload changes the document).
    pub synced_version: Option<u64>,
}

pub enum NotebookEvent {
    Debugger { host: String, port: u16 },
    Status(String),
}

fn cell_key(cell: &Cell, index: usize) -> String {
    cell.id.clone().unwrap_or_else(|| format!("#{index}"))
}

/// Strips ANSI escape sequences (tracebacks are colored by IPython-style formatters).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Plain text of an HTML snippet (tags removed, common entities decoded).
fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

fn highlight_job(
    text: &str,
    scheme: &ColorScheme,
    font: &egui::FontId,
    wrap: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let spans = rustpy_highlight::highlight_python(text);
    let default = egui::TextFormat {
        font_id: font.clone(),
        color: rgb(scheme.editor.foreground),
        ..Default::default()
    };
    let fmt = |tag: HighlightTag| {
        let st = scheme.style(tag);
        egui::TextFormat {
            font_id: font.clone(),
            color: st.fg.map(rgb).unwrap_or(default.color),
            italics: st.italic,
            ..Default::default()
        }
    };
    let mut pos = 0;
    for s in spans {
        let (a, b) = (
            usize::from(s.range.start()).min(text.len()),
            usize::from(s.range.end()).min(text.len()),
        );
        if a < pos || b <= a {
            continue;
        }
        if a > pos {
            job.append(&text[pos..a], 0.0, default.clone());
        }
        job.append(&text[a..b], 0.0, fmt(s.tag));
        pos = b;
    }
    if pos < text.len() {
        job.append(&text[pos..], 0.0, default.clone());
    }
    job.wrap.max_width = wrap;
    job
}

impl NotebookData {
    /// Observational identity of the retained process owner; does not poll it.
    pub(crate) fn quit_process_state(&self) -> String {
        format!(
            "{:?}",
            (
                self.process_epoch,
                self.kernel.as_ref().map(|owner| owner as *const _)
            )
        )
    }
    pub(crate) fn stop_quit_process(&mut self) {
        self.shutdown();
    }
    pub(crate) fn owns_quit_process(&self) -> bool {
        self.kernel.is_some()
    }

    pub fn open(path: &Path) -> anyhow::Result<NotebookData> {
        let mut nb = Notebook::load(path)?;
        if nb.cells.is_empty() {
            nb.insert_cell(0, Cell::code(""));
        }
        Ok(Self::from_notebook(nb))
    }

    /// Replaces the model after the document changed underneath (undo/redo).
    pub fn replace_model(&mut self, nb: Notebook) {
        self.nb = nb;
        self.revision = self.revision.wrapping_add(1);
        self.selected = self.selected.min(self.nb.cells.len().saturating_sub(1));
        self.editing = None;
        self.focus_cell = None;
        self.textures.clear();
    }

    pub fn from_notebook(nb: Notebook) -> NotebookData {
        NotebookData {
            nb,
            revision: 0,
            output_revision: 0,
            view_id: egui::Id::new("notebook_unmounted"),
            selected: 0,
            editing: None,
            focus_cell: None,
            kernel: None,
            process_epoch: 0,
            debugger_endpoint: None,
            kernel_error: None,
            dirty: false,
            textures: HashMap::new(),
            pending_d: false,
            scroll_to_selected: false,
            keys_enabled: true,
            synced_version: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.kernel.as_ref().is_some_and(|k| k.is_busy())
    }

    /// Drains kernel events into the model; returns true when cells changed.
    pub fn poll(&mut self) -> bool {
        let Some(k) = &mut self.kernel else {
            return false;
        };
        let changed = k.poll(&mut self.nb);
        for event in k.take_events() {
            if let rustpy_console::ConsoleEvent::Debugger {
                host, port, error, ..
            } = event
            {
                self.debugger_endpoint = Some(match error {
                    Some(error) => Err(error),
                    None => Ok((host, port)),
                });
            }
        }
        self.note_output_changes(&changed)
    }

    fn note_output_changes(&mut self, changed: &[usize]) -> bool {
        if !changed.is_empty() {
            self.dirty = true;
            self.output_revision = self.output_revision.wrapping_add(1);
            for i in changed {
                if let Some(c) = self.nb.cells.get(*i) {
                    let key = cell_key(c, *i);
                    self.textures.retain(|(k, _), _| k != &key);
                }
            }
            return true;
        }
        false
    }

    fn ensure_kernel(&mut self, interpreter: &Path, cwd: &Path) -> bool {
        if self.kernel.is_some() {
            return true;
        }
        match CellRunner::start(interpreter, cwd, &[], "") {
            Ok(k) => {
                self.process_epoch = crate::app::window_lifecycle::next_process_owner();
                self.kernel = Some(k);
                self.kernel_error = None;
                true
            }
            Err(e) => {
                self.kernel_error = Some(format!("Cannot start the kernel: {e}"));
                false
            }
        }
    }

    fn run(&mut self, indices: Vec<usize>, interpreter: &Path, cwd: &Path) {
        if !self.ensure_kernel(interpreter, cwd) {
            return;
        }
        if let Some(k) = &mut self.kernel {
            k.run_cells(&mut self.nb, indices);
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn insert(&mut self, at: usize, kind: CellKind) {
        let at = at.min(self.nb.cells.len());
        self.nb.insert_cell(at, Cell::new(kind, ""));
        self.selected = at;
        self.focus_cell = Some(at);
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        self.scroll_to_selected = true;
    }

    fn delete_selected(&mut self) {
        if self.nb.cells.len() <= 1 {
            self.nb.cells[0] = Cell::code("");
        } else {
            self.nb.delete_cell(self.selected);
            self.selected = self.selected.min(self.nb.cells.len() - 1);
        }
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    fn set_kind(&mut self, kind: CellKind) {
        if let Some(c) = self.nb.cells.get_mut(self.selected) {
            if c.kind != kind {
                let source = std::mem::take(&mut c.source);
                *c = Cell::new(kind, source);
                self.dirty = true;
                self.revision = self.revision.wrapping_add(1);
            }
        }
    }

    fn image_texture(
        &mut self,
        ctx: &egui::Context,
        key: (String, usize),
        b64: &str,
    ) -> Option<egui::TextureHandle> {
        if let Some(t) = self.textures.get(&key) {
            return Some(t.clone());
        }
        let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(clean)
            .ok()?;
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
        let tex = ctx.load_texture(
            format!("nb-img-{}-{}", key.0, key.1),
            color,
            egui::TextureOptions::LINEAR,
        );
        self.textures.insert(key, tex.clone());
        Some(tex)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        scheme: &ColorScheme,
        mono: egui::FontId,
        interpreter: Option<&Path>,
        cwd: &Path,
        path: &Path,
    ) -> Vec<NotebookEvent> {
        let mut events = Vec::new();
        if let Some(endpoint) = self.debugger_endpoint.take() {
            match endpoint {
                Ok((host, port)) => events.push(NotebookEvent::Debugger { host, port }),
                Err(error) => events.push(NotebookEvent::Status(error)),
            }
        }
        let python: PathBuf = interpreter
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "python" } else { "python3" }));
        if self.is_busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        let n = self.nb.cells.len();
        self.selected = self.selected.min(n.saturating_sub(1));

        // ---- keyboard ----------------------------------------------------------
        let run_next =
            self.keys_enabled && ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Enter));
        let run_here =
            self.keys_enabled && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let run_insert =
            self.keys_enabled && ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::Enter));
        if run_next || run_here || run_insert {
            let i = self.selected;
            if self.nb.cells.get(i).is_some_and(|c| c.is_code()) {
                self.run(vec![i], &python, cwd);
            } else {
                self.editing = None;
            }
            if run_insert {
                self.insert(i + 1, CellKind::Code);
            } else if run_next {
                if i + 1 >= self.nb.cells.len() {
                    self.insert(i + 1, CellKind::Code);
                } else {
                    self.selected = i + 1;
                    self.scroll_to_selected = true;
                    if self.editing.is_some() {
                        self.focus_cell = Some(i + 1);
                    }
                }
            }
        }
        // Command-mode keys only when no text field anywhere has the keyboard
        // (another tool window's input or a dialog must keep its typing).
        let any_focus = ui.ctx().memory(|m| m.focused()).is_some();
        if self.keys_enabled
            && self.editing.is_some()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.editing = None;
            if let Some(focused) = ui.ctx().memory(|m| m.focused()) {
                ui.ctx().memory_mut(|m| m.surrender_focus(focused));
            }
        }
        if self.keys_enabled && !any_focus && self.editing.is_none() {
            let pressed = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            if pressed(Key::A) {
                self.insert(self.selected, CellKind::Code);
            } else if pressed(Key::B) {
                self.insert(self.selected + 1, CellKind::Code);
            } else if pressed(Key::M) {
                self.set_kind(CellKind::Markdown);
            } else if pressed(Key::Y) {
                self.set_kind(CellKind::Code);
            } else if pressed(Key::R) {
                self.set_kind(CellKind::Raw);
            } else if pressed(Key::D) {
                if self.pending_d {
                    self.delete_selected();
                    self.pending_d = false;
                } else {
                    self.pending_d = true;
                }
            } else if pressed(Key::J) || pressed(Key::ArrowDown) {
                self.selected = (self.selected + 1).min(self.nb.cells.len() - 1);
                self.scroll_to_selected = true;
            } else if pressed(Key::K) || pressed(Key::ArrowUp) {
                self.selected = self.selected.saturating_sub(1);
                self.scroll_to_selected = true;
            } else if pressed(Key::Enter) {
                self.focus_cell = Some(self.selected);
            }
        }

        // ---- toolbar -----------------------------------------------------------
        let state = self.kernel.as_ref().map(|k| k.state());
        ui.horizontal(|ui| {
            if ui
                .button(RichText::new("▶ Run").color(theme.success))
                .on_hover_text("Run the selected cell (Shift+Enter runs and advances)")
                .clicked()
            {
                let i = self.selected;
                if self.nb.cells.get(i).is_some_and(|c| c.is_code()) {
                    self.run(vec![i], &python, cwd);
                }
            }
            if ui
                .add_enabled(!self.is_busy(), egui::Button::new("Debug Cell"))
                .clicked()
            {
                if self.ensure_kernel(&python, cwd) {
                    if let Some(kernel) = &mut self.kernel {
                        kernel.debug_cell(&mut self.nb, self.selected);
                    }
                }
            }
            if ui.button("Run All").clicked() {
                let all: Vec<usize> = (0..self.nb.cells.len()).collect();
                self.run(all, &python, cwd);
            }
            if ui.button("Run Above").clicked() {
                let above: Vec<usize> = (0..self.selected).collect();
                self.run(above, &python, cwd);
            }
            if ui.button("Run Below").clicked() {
                let below: Vec<usize> = (self.selected..self.nb.cells.len()).collect();
                self.run(below, &python, cwd);
            }
            if ui
                .add_enabled(self.is_busy(), egui::Button::new("Interrupt"))
                .clicked()
            {
                if let Some(k) = &mut self.kernel {
                    k.interrupt();
                }
            }
            if ui
                .button("Restart")
                .on_hover_text("Restart the kernel (variables are lost)")
                .clicked()
            {
                self.debugger_endpoint = None;
                if let Some(k) = &mut self.kernel {
                    k.restart();
                    events.push(NotebookEvent::Status("Kernel restarted".into()));
                }
            }
            if ui.button("Clear Outputs").clicked() {
                self.nb.clear_outputs();
                self.textures.clear();
                self.dirty = true;
                self.revision = self.revision.wrapping_add(1);
            }
            ui.separator();
            if ui.button("+ Code").clicked() {
                self.insert(self.selected + 1, CellKind::Code);
            }
            if ui.button("+ Markdown").clicked() {
                self.insert(self.selected + 1, CellKind::Markdown);
            }
            if ui.button("Delete").clicked() {
                self.delete_selected();
            }
            if ui.button("Up").clicked() && self.selected > 0 {
                self.nb.move_cell(self.selected, self.selected - 1);
                self.selected -= 1;
                self.dirty = true;
                self.revision = self.revision.wrapping_add(1);
            }
            if ui.button("Down").clicked() && self.selected + 1 < self.nb.cells.len() {
                self.nb.move_cell(self.selected, self.selected + 1);
                self.selected += 1;
                self.dirty = true;
                self.revision = self.revision.wrapping_add(1);
            }
            let cur = self
                .nb
                .cells
                .get(self.selected)
                .map(|c| c.kind)
                .unwrap_or(CellKind::Code);
            egui::ComboBox::from_id_salt(("nb_kind", path))
                .selected_text(match cur {
                    CellKind::Code => "Code",
                    CellKind::Markdown => "Markdown",
                    CellKind::Raw => "Raw",
                })
                .show_ui(ui, |ui| {
                    for (label, k) in [
                        ("Code", CellKind::Code),
                        ("Markdown", CellKind::Markdown),
                        ("Raw", CellKind::Raw),
                    ] {
                        if ui.selectable_label(cur == k, label).clicked() {
                            self.set_kind(k);
                        }
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (label, color) = match state {
                    None => ("Kernel: not started".to_string(), theme.text_dim),
                    Some(KernelState::Starting) => ("Kernel: starting…".to_string(), theme.warning),
                    Some(KernelState::Idle) => (
                        format!(
                            "Kernel: idle · {}",
                            self.kernel
                                .as_ref()
                                .and_then(|k| k.kernel_version())
                                .unwrap_or("Python")
                        ),
                        theme.success,
                    ),
                    Some(KernelState::Busy) => ("Kernel: busy".to_string(), theme.warning),
                    Some(KernelState::Dead) => ("Kernel: stopped".to_string(), theme.error),
                };
                ui.label(RichText::new(label).color(color).small());
            });
        });
        if let Some(e) = &self.kernel_error {
            ui.colored_label(theme.error, e);
        }
        ui.separator();

        // ---- cells -------------------------------------------------------------
        let wrap = (ui.available_width() - 90.0).max(200.0);
        let mut select: Option<usize> = None;
        let mut edit_started: Option<usize> = None;
        let mut edited = false;
        egui::ScrollArea::vertical().id_salt(("nb_scroll", path)).auto_shrink([false, false]).show(ui, |ui| {
            for i in 0..self.nb.cells.len() {
                let status = self.kernel.as_ref().map(|k| k.cell_status(&self.nb.cells[i])).unwrap_or(CellStatus::Idle);
                let is_sel = i == self.selected;
                let stroke = if is_sel { egui::Stroke::new(1.5, if self.editing == Some(i) { theme.success } else { theme.accent }) } else { egui::Stroke::new(1.0, theme.border) };
                let frame = egui::Frame::new().stroke(stroke).corner_radius(4.0).inner_margin(egui::Margin::same(6)).fill(if is_sel { theme.panel_bg } else { Color32::TRANSPARENT });
                let resp = frame.show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let cell = &self.nb.cells[i];
                        let prompt = match (cell.kind, status) {
                            (CellKind::Code, CellStatus::Running) => "[*]".to_string(),
                            (CellKind::Code, CellStatus::Queued) => "[…]".to_string(),
                            (CellKind::Code, _) => format!("[{}]", cell.execution_count.map(|n| n.to_string()).unwrap_or_else(|| " ".into())),
                            (CellKind::Markdown, _) => "md".to_string(),
                            (CellKind::Raw, _) => "raw".to_string(),
                        };
                        ui.add_sized([44.0, 18.0], egui::Label::new(RichText::new(prompt).font(mono.clone()).color(if status == CellStatus::Running { theme.warning } else { theme.text_dim })));
                        ui.vertical(|ui| {
                            let kind = self.nb.cells[i].kind;
                            let editing_this = self.editing == Some(i) || self.focus_cell == Some(i);
                            if kind == CellKind::Markdown && !editing_this && !self.nb.cells[i].source.trim().is_empty() {
                                // A clickable response may consume Enter itself. Observe the
                                // still-unclaimed key before registering this cell interaction.
                                let edit_key = self.keys_enabled && ui.input(|input|
                                    input.modifiers.is_none() && input.key_pressed(Key::Enter));
                                // Enter can activate the clickable response and retire its
                                // focus during interaction. Retain the exact owner first.
                                let focus_before_interaction = ui.ctx().memory(|memory| memory.focused());
                                let cell = &self.nb.cells[i];
                                let r = ui.push_id(("notebook-markdown", path, cell_key(cell, i), &cell.source),
                                    |ui| crate::markdown_view::render_markdown(ui, theme, &cell.source, 13.0))
                                    .response.interact(egui::Sense::click());
                                let label = format!("Markdown cell {}. Enter edits. {}", i + 1,
                                    cell.source.chars().take(160).collect::<String>());
                                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button,
                                    self.keys_enabled, &label));
                                let keyboard_edit = edit_key && focus_before_interaction == Some(r.id);
                                if self.keys_enabled && r.clicked() {
                                    select = Some(i);
                                }
                                if (self.keys_enabled && r.double_clicked()) || keyboard_edit {
                                    select = Some(i);
                                    self.focus_cell = Some(i);
                                }
                                if keyboard_edit {
                                    ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
                                }
                            } else {
                                let scheme_c = scheme.clone();
                                let mono_c = mono.clone();
                                let mut layouter = move |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                                    let job = if kind == CellKind::Code {
                                        highlight_job(text.as_str(), &scheme_c, &mono_c, wrap_width)
                                    } else {
                                        let mut j = egui::text::LayoutJob::simple(text.as_str().to_string(), mono_c.clone(), rgb(scheme_c.editor.foreground), wrap_width);
                                        j.wrap.max_width = wrap_width;
                                        j
                                    };
                                    ui.fonts_mut(|f| f.layout_job(job))
                                };
                                let te = egui::TextEdit::multiline(&mut self.nb.cells[i].source).id(egui::Id::new(("nb_cell", self.view_id, path, i))).code_editor().interactive(self.keys_enabled).desired_width(wrap).desired_rows(1).lock_focus(true).layouter(&mut layouter);
                                let r = ui.add_enabled(self.keys_enabled, te);
                                if self.keys_enabled && self.focus_cell == Some(i) {
                                    r.request_focus();
                                    edit_started = Some(i);
                                    self.focus_cell = None;
                                }
                                if r.gained_focus() || r.has_focus() {
                                    edit_started = Some(i);
                                }
                                if r.changed() {
                                    edited = true;
                                }
                            }
                            // Outputs.
                            let outputs = self.nb.cells[i].outputs.clone();
                            let key = cell_key(&self.nb.cells[i], i);
                            for (oi, out) in outputs.iter().enumerate() {
                                match out {
                                    Output::Stream { name, text, .. } => {
                                        let color = if name == "stderr" { theme.error } else { theme.text };
                                        ui.label(RichText::new(strip_ansi(text).trim_end_matches('\n')).font(mono.clone()).color(color));
                                    }
                                    Output::DisplayData { data, .. } | Output::ExecuteResult { data, .. } => {
                                        if let Some(png) = data.get("image/png").or_else(|| data.get("image/jpeg")) {
                                            if let Some(tex) = self.image_texture(ui.ctx(), (key.clone(), oi), png) {
                                                let size = tex.size_vec2();
                                                let scale = (wrap / size.x).min(1.0);
                                                ui.image((tex.id(), size * scale));
                                                continue;
                                            }
                                        }
                                        let text = data.get("text/plain").cloned().or_else(|| data.get("text/markdown").cloned()).or_else(|| data.get("text/html").map(|h| html_to_text(h))).unwrap_or_default();
                                        if let Some(md) = data.get("text/markdown") {
                                            crate::markdown_view::render_markdown(ui, theme, md, 13.0);
                                        } else {
                                            ui.label(RichText::new(text.trim_end_matches('\n')).font(mono.clone()).color(theme.text));
                                        }
                                    }
                                    Output::Error { ename, evalue, traceback, .. } => {
                                        egui::Frame::new().fill(theme.error.gamma_multiply(0.12)).corner_radius(3.0).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                                            ui.label(RichText::new(format!("{ename}: {evalue}")).font(mono.clone()).color(theme.error).strong());
                                            let tb: Vec<String> = traceback.iter().map(|l| strip_ansi(l)).collect();
                                            if !tb.is_empty() {
                                                ui.label(RichText::new(tb.join("\n")).font(mono.clone()).color(theme.text_dim));
                                            }
                                        });
                                    }
                                    Output::Unknown(_) => {
                                        ui.label(RichText::new("(unsupported output)").color(theme.text_dim).small());
                                    }
                                }
                            }
                            if let Some(d) = self.kernel.as_ref().and_then(|k| k.cell_duration(&self.nb.cells[i])) {
                                if self.nb.cells[i].is_code() && status == CellStatus::Idle && self.nb.cells[i].execution_count.is_some() {
                                    ui.label(RichText::new(format!("{:.2} s", d.as_secs_f32())).color(theme.text_dim).small());
                                }
                            }
                        });
                    });
                });
                // Select on a click anywhere in the cell, without a click-sensing
                // widget on top of it (that took the press from the cell's editor
                // and from the Markdown double-click).
                let r = &resp.response;
                if ui.input(|inp| inp.pointer.primary_clicked() && inp.pointer.interact_pos().is_some_and(|p| r.rect.contains(p))) {
                    select = Some(i);
                }
                if is_sel && self.scroll_to_selected {
                    r.scroll_to_me(Some(egui::Align::Center));
                    self.scroll_to_selected = false;
                }
                ui.add_space(6.0);
            }
            // Add-cell affordance at the end.
            ui.horizontal(|ui| {
                ui.add_space(50.0);
                if ui.small_button("+ Code cell").clicked() {
                    self.insert(self.nb.cells.len(), CellKind::Code);
                }
                if ui.small_button("+ Markdown cell").clicked() {
                    self.insert(self.nb.cells.len(), CellKind::Markdown);
                }
            });
        });
        if let Some(i) = edit_started {
            self.editing = Some(i);
            self.selected = i;
        } else if self.editing.is_some() && ui.ctx().memory(|m| m.focused()).is_none() {
            self.editing = None;
        }
        if let Some(i) = select {
            self.selected = i;
            self.pending_d = false;
        }
        if edited {
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
        }
        events
    }

    /// Kernel shutdown when the tab closes.
    pub fn shutdown(&mut self) {
        if let Some(mut k) = self.kernel.take() {
            k.shutdown();
        }
    }
}

impl Drop for NotebookData {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_and_html_helpers() {
        assert_eq!(
            strip_ansi("\u{1b}[0;31mValueError\u{1b}[0m: bad"),
            "ValueError: bad"
        );
        assert_eq!(
            html_to_text("<table><tr><td>1 &amp; 2</td></tr></table>"),
            "1 & 2"
        );
    }

    #[test]
    fn cell_operations_mark_dirty() {
        let mut t = NotebookData::from_notebook(rustpy_notebook::new_notebook());
        assert!(!t.dirty);
        t.insert(1, CellKind::Markdown);
        assert_eq!(t.nb.cells.len(), 2);
        assert_eq!(t.selected, 1);
        assert!(t.dirty);
        t.set_kind(CellKind::Code);
        assert!(t.nb.cells[1].is_code());
        t.delete_selected();
        assert_eq!(t.nb.cells.len(), 1);
        t.delete_selected();
        assert_eq!(t.nb.cells.len(), 1, "the last cell is cleared, not removed");
    }
    #[test]
    fn split_notebooks_share_model_but_not_selection_or_view_identity() {
        let mut first = NotebookTab::from_notebook(rustpy_notebook::new_notebook());
        first.data.lock().unwrap().insert(1, CellKind::Markdown);
        first.select(0);
        let mut second = first.split_view();
        second.select(1);
        assert!(first.shares_authority(&second));
        assert_eq!(first.authority_id(), second.authority_id());
        assert_ne!(first.view_id, second.view_id);
        assert_eq!(first.selected(), 0);
        assert_eq!(second.selected(), 1);
        second.set_cell_source(1, "π🙂".into());
        assert_eq!(first.model().cells[1].source, "π🙂");
        assert!(first.is_dirty());
        first.set_synced_version(Some(7));
        assert_eq!(second.synced_version(), Some(7));
        drop(first);
        assert_eq!(second.model().cells[1].source, "π🙂");
    }
    #[test]
    fn shared_kernel_outputs_preserve_other_cell_edit_owner_but_model_replacement_retires_it() {
        let mut first = NotebookTab::from_notebook(rustpy_notebook::new_notebook());
        first.data.lock().unwrap().insert(1, CellKind::Markdown);
        first.seen_revision = first.data.lock().unwrap().revision;
        let mut second = first.split_view();
        second.presentation.editing = Some(1);
        second.presentation.focus_cell = Some(1);
        let authority = std::sync::Arc::clone(&first.data);
        {
            let mut data = authority.lock().unwrap();
            data.nb.cells[0].outputs.push(Output::Stream {
                name: "stdout".into(),
                text: "π🙂\n".into(),
                extra: Default::default(),
            });
            assert!(data.note_output_changes(&[0]));
            second.refresh_presentation(&data);
            assert_eq!(second.presentation.editing, Some(1));
            assert_eq!(second.presentation.focus_cell, Some(1));
            assert_eq!(data.nb.cells[0].outputs.len(), 1);
            data.replace_model(rustpy_notebook::new_notebook());
            second.refresh_presentation(&data);
        }
        assert_eq!(second.presentation.editing, None);
        assert_eq!(second.presentation.focus_cell, None);
    }
}
