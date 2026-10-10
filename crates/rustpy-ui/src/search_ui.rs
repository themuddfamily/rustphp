//! Navigation popups: Find in Files, Go to File, Recent Files, Search
//! Everywhere (roadmap §2.7, §1.4).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use egui::{Align2, Color32, Sense, Vec2};
use rustpy_search::{FileIndex, ProjectScope, SearchMatch, SearchOptions, SearchResults};

use crate::actions::{Action, Keymap};
use crate::theme::UiTheme;

/// What a popup asks the application to do.
pub enum NavEvent {
    OpenFile { path: PathBuf, line: Option<usize>, column: Option<usize> },
    RunAction(Action),
    Status(String),
    /// Files were modified on disk (replace in files).
    FilesChanged,
}

/// Find in Files / Replace in Files state.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SearchScope {
    #[default]
    Project,
    OpenFiles,
    CurrentDirectory,
    Tests,
}

impl SearchScope {
    pub fn label(self) -> &'static str {
        match self {
            SearchScope::Project => "Project Files",
            SearchScope::OpenFiles => "Open Files",
            SearchScope::CurrentDirectory => "Directory of Current File",
            SearchScope::Tests => "Project Test Files",
        }
    }
}

#[derive(Default)]
pub struct FindInFiles {
    pub visible: bool,
    pub replace_mode: bool,
    pub scope: SearchScope,
    pub last_scope: SearchScope,
    /// Open editor paths (for the Open Files scope) and the current file's directory.
    pub open_files: Vec<PathBuf>,
    pub current_dir: Option<PathBuf>,
    pub history: Vec<String>,
    pub query: String,
    pub replacement: String,
    pub options: SearchOptions,
    pub results: SearchResults,
    pub last_query: String,
    pub last_options: SearchOptions,
    pub selected: usize,
    pub focus_query: bool,
    pub error: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    /// Project file index and scope (content roots, excluded folders) searches use.
    index: Option<FileIndex>,
    project_scope: Option<ProjectScope>,
    /// When the query, options or scope last changed: the search starts after a pause.
    pending_since: Option<f64>,
    /// Number of the latest search; replies of older ones are dropped.
    request: u64,
    reply: Option<crossbeam_channel::Receiver<SearchReply>>,
}

/// Typing pause before Find in Files searches again.
const SEARCH_DEBOUNCE_SECS: f64 = 0.15;

/// A finished background search: (request number, result).
type SearchReply = (u64, Result<SearchResults, String>);

/// The files a Find in Files scope covers, and the directory file masks with `/`
/// are relative to. Runs on the search thread: it may walk the disk.
fn search_files(kind: SearchScope, project: &ProjectScope, index: Option<&FileIndex>, open_files: &[PathBuf], current_dir: Option<&Path>) -> (PathBuf, Vec<PathBuf>) {
    let all = || index.and_then(|i| i.files_for(project)).map(|f| f.as_ref().clone()).unwrap_or_else(|| rustpy_search::project_files_in(project));
    match (kind, current_dir) {
        (SearchScope::OpenFiles, _) => (project.root.clone(), open_files.to_vec()),
        (SearchScope::CurrentDirectory, Some(dir)) if project.contains(dir) => (dir.to_path_buf(), all().into_iter().filter(|p| p.starts_with(dir)).collect()),
        // A folder outside the project scope (or an excluded one) is searched as picked.
        (SearchScope::CurrentDirectory, Some(dir)) => (dir.to_path_buf(), rustpy_search::project_files(dir)),
        _ => (project.root.clone(), all()),
    }
}

impl FindInFiles {
    pub fn open(&mut self, replace: bool, seed: Option<String>) {
        self.visible = true;
        self.replace_mode = replace;
        self.focus_query = true;
        if let Some(s) = seed {
            if !s.is_empty() && !s.contains('\n') {
                self.query = s;
            }
        }
        self.last_query.clear();
    }

    /// The project's file index and scope (set by the application every frame).
    pub fn set_index(&mut self, index: FileIndex, scope: Option<ProjectScope>) {
        self.index = Some(index);
        self.project_scope = scope;
    }

    /// A search waits for the typing pause or is running.
    pub fn is_searching(&self) -> bool {
        self.pending_since.is_some() || self.reply.is_some()
    }

    /// The results answer the current query, options and scope (no search is
    /// pending or running), so Replace All may rewrite the files they list.
    fn results_are_current(&self) -> bool {
        !self.is_searching() && self.query == self.last_query && self.options == self.last_options && self.scope == self.last_scope
    }

    /// Starts the search on a worker thread (cancelling the previous one). The
    /// current results stay until the new ones arrive.
    fn start_search(&mut self, root: &Path) {
        if let Some(c) = self.cancel.take() {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.reply = None;
        self.error = None;
        self.request += 1;
        if self.query.is_empty() {
            self.results = SearchResults::default();
            self.selected = 0;
            return;
        }
        if let Err(e) = rustpy_search::build_regex(&self.query, &self.options) {
            self.error = Some(e);
            self.results = SearchResults::default();
            self.selected = 0;
            return;
        }
        let mut options = self.options.clone();
        if self.scope == SearchScope::Tests && options.file_mask.trim().is_empty() {
            options.file_mask = "test_*.py, *_test.py, tests.py".into();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        let project = self.project_scope.clone().unwrap_or_else(|| ProjectScope::new(root));
        let (index, kind, open_files, current_dir, query, request) = (self.index.clone(), self.scope, self.open_files.clone(), self.current_dir.clone(), self.query.clone(), self.request);
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let (base, files) = search_files(kind, &project, index.as_ref(), &open_files, current_dir.as_deref());
            let res = rustpy_search::find_in_files_among(&base, &files, &query, &options, Some(cancel));
            let _ = tx.send((request, res));
        });
        self.reply = Some(rx);
    }

    /// Takes a finished search; true when the results changed.
    fn poll_search(&mut self) -> bool {
        let Some(rx) = &self.reply else { return false };
        match rx.try_recv() {
            Ok((request, res)) => {
                self.reply = None;
                if request != self.request {
                    return false;
                }
                match res {
                    Ok(r) => self.results = r,
                    Err(e) => {
                        self.error = Some(e);
                        self.results = SearchResults::default();
                    }
                }
                self.selected = 0;
                true
            }
            Err(crossbeam_channel::TryRecvError::Empty) => false,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                self.reply = None;
                false
            }
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context, theme: &UiTheme, root: &Path) -> Vec<NavEvent> {
        let mut events = Vec::new();
        if !self.visible {
            return events;
        }
        let mut open = true;
        let title = if self.replace_mode { "Replace in Files" } else { "Find in Files" };
        let mut close = false;
        egui::Window::new(title).collapsible(false).resizable(true).default_size([820.0, 520.0]).anchor(Align2::CENTER_TOP, Vec2::new(0.0, 60.0)).open(&mut open).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(420.0).hint_text("Search for…"));
                if self.focus_query {
                    resp.request_focus();
                    crate::theme::select_all_text(ui, &resp, &self.query);
                    self.focus_query = false;
                }
                let enter = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                if resp.has_focus() {
                    let (down, up) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp)));
                    if down && self.selected + 1 < self.results.matches.len() {
                        self.selected += 1;
                    }
                    if up && self.selected > 0 {
                        self.selected -= 1;
                    }
                    if enter {
                        if let Some(m) = self.results.matches.get(self.selected) {
                            events.push(NavEvent::OpenFile { path: m.path.clone(), line: Some(m.line), column: Some(m.start) });
                            close = true;
                        }
                    }
                }
                ui.menu_button("Recent", |ui| {
                    ui.label(egui::RichText::new("Recent searches").color(theme.text_dim).small());
                    if self.history.is_empty() {
                        ui.label(egui::RichText::new("(none)").color(theme.text_dim));
                    }
                    let hist = self.history.clone();
                    for h in hist {
                        if ui.button(&h).clicked() {
                            self.query = h;
                            ui.close();
                        }
                    }
                }).response.on_hover_text("Search history");
                ui.toggle_value(&mut self.options.case_sensitive, "Cc").on_hover_text("Match case");
                ui.toggle_value(&mut self.options.whole_words, "W").on_hover_text("Words");
                ui.toggle_value(&mut self.options.regex, ".*").on_hover_text("Regex");
                ui.label(egui::RichText::new("File mask:").color(theme.text_dim));
                ui.add(egui::TextEdit::singleline(&mut self.options.file_mask).desired_width(120.0).hint_text("*.py"));
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Scope:").color(theme.text_dim));
                for s in [SearchScope::Project, SearchScope::OpenFiles, SearchScope::CurrentDirectory, SearchScope::Tests] {
                    if ui.selectable_label(self.scope == s, s.label()).clicked() {
                        self.scope = s;
                    }
                }
            });
            if self.replace_mode {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.replacement).desired_width(420.0).hint_text("Replace with…"));
                    let n = self.results.matches.len();
                    // Results of an older query (a search is pending or running) must not be rewritten.
                    let current = self.results_are_current();
                    let mut button = ui.add_enabled(n > 0 && current, egui::Button::new(format!("Replace All ({n})")));
                    if !current {
                        button = button.on_disabled_hover_text("Searching…");
                    }
                    if button.clicked() {
                        let mut files: Vec<PathBuf> = self.results.matches.iter().map(|m| m.path.clone()).collect();
                        files.dedup();
                        let mut total = 0;
                        for f in &files {
                            if let Ok(k) = rustpy_search::replace_in_file(f, &self.query, &self.replacement, &self.options) {
                                total += k;
                            }
                        }
                        events.push(NavEvent::Status(format!("Replaced {total} occurrence(s) in {} file(s)", files.len())));
                        events.push(NavEvent::FilesChanged);
                        self.last_query.clear();
                    }
                });
            }
            // Search after a typing pause, on a worker thread; old results stay until new ones arrive.
            let now = ui.input(|i| i.time);
            if self.query != self.last_query || self.options != self.last_options || self.scope != self.last_scope {
                self.last_query = self.query.clone();
                self.last_options = self.options.clone();
                self.last_scope = self.scope;
                self.pending_since = Some(now);
            }
            if let Some(since) = self.pending_since {
                let wait = SEARCH_DEBOUNCE_SECS - (now - since);
                if wait <= 0.0 {
                    self.pending_since = None;
                    self.start_search(root);
                    if !self.query.trim().is_empty() {
                        let q = self.query.clone();
                        self.history.retain(|h| h != &q);
                        self.history.insert(0, q);
                        self.history.truncate(15);
                    }
                } else {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
                }
            }
            self.poll_search();
            if self.reply.is_some() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
            }
            if let Some(e) = &self.error {
                ui.label(egui::RichText::new(format!("Invalid pattern: {e}")).color(theme.error));
            }
            let mut summary = if self.results.truncated { format!("{}+ matches in {} files (truncated)", self.results.matches.len(), self.results.files_searched) } else { format!("{} matches in {} files", self.results.matches.len(), self.results.files_searched) };
            if self.is_searching() {
                summary.push_str(" · searching…");
            }
            ui.label(egui::RichText::new(summary).color(theme.text_dim).small());
            ui.separator();
            let mono = egui::FontId::monospace(12.5);
            let mut clicked: Option<(PathBuf, usize, usize)> = None;
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let mut last_file: Option<&Path> = None;
                for (idx, m) in self.results.matches.iter().enumerate() {
                    if last_file != Some(m.path.as_path()) {
                        let rel = m.path.strip_prefix(root).unwrap_or(&m.path).display().to_string();
                        ui.label(egui::RichText::new(rel).strong().color(theme.text));
                        last_file = Some(m.path.as_path());
                    }
                    let selected = idx == self.selected;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
                    if selected {
                        ui.painter().rect_filled(rect, 2.0, theme.selection_inactive_bg);
                        if ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp)) {
                            resp.scroll_to_me(None);
                        }
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
                    }
                    let line_no = format!("{:>5}  ", m.line + 1);
                    let g = ui.fonts_mut(|f| f.layout_no_wrap(line_no.clone(), mono.clone(), theme.text_dim));
                    let mut x = rect.left() + 18.0;
                    let y = rect.center().y;
                    ui.painter().galley(egui::Pos2::new(x, y - g.size().y / 2.0), g.clone(), theme.text_dim);
                    x += g.size().x;
                    let text = m.line_text.trim_start();
                    let trimmed = m.line_text.len() - text.len();
                    let (s, e) = (m.start.saturating_sub(trimmed), m.end.saturating_sub(trimmed));
                    let parts = [(0, s.min(text.len()), false), (s.min(text.len()), e.min(text.len()), true), (e.min(text.len()), text.len(), false)];
                    for (a, b, hl) in parts {
                        if a >= b {
                            continue;
                        }
                        let piece = &text[a..b];
                        let g = ui.fonts_mut(|f| f.layout_no_wrap(piece.to_string(), mono.clone(), theme.text));
                        if hl {
                            ui.painter().rect_filled(egui::Rect::from_min_size(egui::Pos2::new(x, rect.top() + 2.0), Vec2::new(g.size().x, 16.0)), 2.0, if theme.dark { Color32::from_rgb(0x32, 0x59, 0x3D) } else { Color32::from_rgb(0xE5, 0xF1, 0xE5) });
                        }
                        ui.painter().galley(egui::Pos2::new(x, y - g.size().y / 2.0), g.clone(), theme.text);
                        x += g.size().x;
                    }
                    if resp.clicked() {
                        clicked = Some((m.path.clone(), m.line, m.start));
                    }
                }
            });
            if let Some((p, l, c)) = clicked {
                events.push(NavEvent::OpenFile { path: p, line: Some(l), column: Some(c) });
                close = true;
            }
        });
        if !open || close {
            self.visible = false;
        }
        events
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum EverywhereTab {
    All,
    Files,
    Symbols,
    Actions,
}

/// One row in Search Everywhere / Go to File / Recent Files.
#[derive(Clone, Debug)]
pub enum NavItem {
    File { path: PathBuf, score: i32 },
    Symbol { name: String, detail: String, path: PathBuf, line: usize, score: i32 },
    Action { action: Action, score: i32 },
}

impl NavItem {
    fn score(&self) -> i32 {
        match self {
            NavItem::File { score, .. } | NavItem::Symbol { score, .. } | NavItem::Action { score, .. } => *score,
        }
    }
}

/// Search Everywhere popup (also used for Go to File / Go to Symbol / Find Action).
pub struct SearchEverywhere {
    pub visible: bool,
    pub tab: EverywhereTab,
    pub query: String,
    pub selected: usize,
    pub items: Vec<NavItem>,
    last_query: String,
    last_tab: EverywhereTab,
    focus: bool,
    pub recent_files: Vec<PathBuf>,
    /// Project symbols: (name, detail, path, line).
    pub symbols: Vec<(String, String, PathBuf, usize)>,
    pub symbols_scanned_at: f64,
    /// Project file index and scope: file results come from the cached list.
    index: Option<FileIndex>,
    project_scope: Option<ProjectScope>,
    /// Index generation the items were computed with (a finished rebuild refreshes them).
    index_generation: u64,
    /// The file index was not built yet when the items were computed.
    indexing: bool,
}

impl Default for SearchEverywhere {
    fn default() -> Self {
        Self { visible: false, tab: EverywhereTab::All, query: String::new(), selected: 0, items: Vec::new(), last_query: "\u{0}".into(), last_tab: EverywhereTab::All, focus: false, recent_files: Vec::new(), symbols: Vec::new(), symbols_scanned_at: -1000.0, index: None, project_scope: None, index_generation: 0, indexing: false }
    }
}

impl SearchEverywhere {
    pub fn open(&mut self, tab: EverywhereTab) {
        self.visible = true;
        self.tab = tab;
        self.query.clear();
        self.last_query = "\u{0}".into();
        self.selected = 0;
        self.focus = true;
    }

    /// The project's file index and scope (set by the application every frame).
    pub fn set_index(&mut self, index: FileIndex, scope: Option<ProjectScope>) {
        self.index = Some(index);
        self.project_scope = scope;
    }

    /// Symbols from a background scan; the list is recomputed with them.
    pub fn set_symbols(&mut self, symbols: Vec<(String, String, PathBuf, usize)>) {
        self.symbols = symbols;
        self.last_query = "\u{0}".into();
    }

    pub fn note_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(50);
    }

    fn rebuild(&mut self, root: &Path, keymap: &Keymap) {
        let q = self.query.trim();
        let mut items: Vec<NavItem> = Vec::new();
        let tab = self.tab;
        self.indexing = false;
        self.index_generation = self.index.as_ref().map(FileIndex::generation).unwrap_or(0);
        if q.is_empty() {
            if matches!(tab, EverywhereTab::All | EverywhereTab::Files) {
                for p in &self.recent_files {
                    if p.exists() {
                        items.push(NavItem::File { path: p.clone(), score: 0 });
                    }
                }
            }
            if tab == EverywhereTab::Actions {
                for a in Action::ALL.iter().take(60) {
                    items.push(NavItem::Action { action: *a, score: 0 });
                }
            }
            self.items = items;
            self.selected = 0;
            return;
        }
        if matches!(tab, EverywhereTab::All | EverywhereTab::Files) {
            // Scored against the cached project list: no disk walk per keystroke.
            let found = match (&self.index, &self.project_scope) {
                (Some(index), Some(scope)) => match index.files_for(scope) {
                    Some(files) => rustpy_search::find_files_among(&scope.root, &files, q, 40),
                    None => {
                        self.indexing = true;
                        Vec::new()
                    }
                },
                _ => rustpy_search::find_files(root, q, 40),
            };
            for (p, s) in found {
                items.push(NavItem::File { path: p, score: s });
            }
        }
        if matches!(tab, EverywhereTab::All | EverywhereTab::Symbols) {
            for (name, detail, path, line) in &self.symbols {
                if let Some(s) = rustpy_search::fuzzy_score(name, q) {
                    items.push(NavItem::Symbol { name: name.clone(), detail: detail.clone(), path: path.clone(), line: *line, score: s + 20 });
                }
            }
        }
        if matches!(tab, EverywhereTab::All | EverywhereTab::Actions) {
            for a in Action::ALL {
                let text = a.text();
                if let Some(s) = rustpy_search::fuzzy_score(text, q) {
                    let _ = keymap;
                    items.push(NavItem::Action { action: *a, score: s - if tab == EverywhereTab::All { 100 } else { 0 } });
                }
            }
        }
        items.sort_by_key(|i| std::cmp::Reverse(i.score()));
        items.truncate(80);
        self.items = items;
        self.selected = 0;
    }

    pub fn ui(&mut self, ctx: &egui::Context, theme: &UiTheme, root: &Path, keymap: &Keymap) -> Vec<NavEvent> {
        let mut events = Vec::new();
        if !self.visible {
            return events;
        }
        let index_changed = self.index.as_ref().is_some_and(|i| i.generation() != self.index_generation);
        if self.query != self.last_query || self.tab != self.last_tab || index_changed {
            self.rebuild(root, keymap);
            self.last_query = self.query.clone();
            self.last_tab = self.tab;
        }
        if self.indexing {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        let mut close = false;
        let width = 720.0;
        egui::Area::new(egui::Id::new("search_everywhere")).order(egui::Order::Foreground).anchor(Align2::CENTER_TOP, Vec2::new(0.0, 80.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(theme.panel_bg).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    for (t, label) in [(EverywhereTab::All, "All"), (EverywhereTab::Files, "Files"), (EverywhereTab::Symbols, "Symbols"), (EverywhereTab::Actions, "Actions")] {
                        if ui.selectable_label(self.tab == t, label).clicked() {
                            self.tab = t;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new("Tab to switch · Esc to close").color(theme.text_dim).small());
                    });
                });
                let hint = match self.tab {
                    EverywhereTab::All => "Type to search files, symbols and actions (recent files shown by default)",
                    EverywhereTab::Files => "Type a file name, path/part or name:line",
                    EverywhereTab::Symbols => "Type a class or function name",
                    EverywhereTab::Actions => "Type an action name",
                };
                let resp = ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(f32::INFINITY).hint_text(hint).font(egui::FontId::proportional(15.0)));
                if self.focus {
                    resp.request_focus();
                    self.focus = false;
                }
                let (up, down, enter, esc, tab) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Tab)));
                if down && self.selected + 1 < self.items.len() {
                    self.selected += 1;
                }
                if up && self.selected > 0 {
                    self.selected -= 1;
                }
                if esc {
                    close = true;
                }
                if tab {
                    self.tab = match self.tab {
                        EverywhereTab::All => EverywhereTab::Files,
                        EverywhereTab::Files => EverywhereTab::Symbols,
                        EverywhereTab::Symbols => EverywhereTab::Actions,
                        EverywhereTab::Actions => EverywhereTab::All,
                    };
                    resp.request_focus();
                }
                ui.separator();
                let mut activate: Option<usize> = None;
                if enter {
                    activate = Some(self.selected);
                }
                egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (idx, item) in self.items.iter().enumerate() {
                        let selected = idx == self.selected;
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
                        if selected {
                            ui.painter().rect_filled(rect, 3.0, theme.selection_bg);
                            if up || down {
                                resp.scroll_to_me(None);
                            }
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 3.0, theme.hover_bg);
                        }
                        let fg = if selected { Color32::WHITE } else { theme.text };
                        let dim = if selected { Color32::from_gray(220) } else { theme.text_dim };
                        let y = rect.center().y;
                        match item {
                            NavItem::File { path, .. } => {
                                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                let dir = path.parent().and_then(|d| d.strip_prefix(root).ok()).map(|d| d.display().to_string()).unwrap_or_default();
                                badge(ui, rect.left() + 12.0, y, "F", Color32::from_rgb(0x3E, 0x7C, 0xB8));
                                ui.painter().text(egui::Pos2::new(rect.left() + 28.0, y), Align2::LEFT_CENTER, name, egui::FontId::proportional(13.5), fg);
                                ui.painter().text(egui::Pos2::new(rect.right() - 8.0, y), Align2::RIGHT_CENTER, dir, egui::FontId::proportional(12.0), dim);
                            }
                            NavItem::Symbol { name, detail, path, .. } => {
                                badge(ui, rect.left() + 12.0, y, "S", Color32::from_rgb(0x59, 0xA8, 0x69));
                                ui.painter().text(egui::Pos2::new(rect.left() + 28.0, y), Align2::LEFT_CENTER, format!("{name}{detail}"), egui::FontId::proportional(13.5), fg);
                                let rel = path.strip_prefix(root).unwrap_or(path).display().to_string();
                                ui.painter().text(egui::Pos2::new(rect.right() - 8.0, y), Align2::RIGHT_CENTER, rel, egui::FontId::proportional(12.0), dim);
                            }
                            NavItem::Action { action, .. } => {
                                badge(ui, rect.left() + 12.0, y, "A", Color32::from_rgb(0x9E, 0x88, 0x0D));
                                ui.painter().text(egui::Pos2::new(rect.left() + 28.0, y), Align2::LEFT_CENTER, action.text(), egui::FontId::proportional(13.5), fg);
                                ui.painter().text(egui::Pos2::new(rect.right() - 8.0, y), Align2::RIGHT_CENTER, keymap.shortcut_text(*action), egui::FontId::proportional(12.0), dim);
                            }
                        }
                        if resp.clicked() {
                            activate = Some(idx);
                        }
                    }
                    if self.indexing {
                        ui.label(egui::RichText::new("Indexing project files…").color(theme.text_dim));
                    } else if self.items.is_empty() {
                        ui.label(egui::RichText::new("Nothing found").color(theme.text_dim));
                    }
                });
                if let Some(idx) = activate {
                    if let Some(item) = self.items.get(idx).cloned() {
                        let (_, suffix) = rustpy_search::split_line_suffix(self.query.trim());
                        match item {
                            NavItem::File { path, .. } => events.push(NavEvent::OpenFile { path, line: suffix.map(|(l, _)| l.saturating_sub(1)), column: suffix.and_then(|(_, c)| c).map(|c| c.saturating_sub(1)) }),
                            NavItem::Symbol { path, line, .. } => events.push(NavEvent::OpenFile { path, line: Some(line), column: None }),
                            NavItem::Action { action, .. } => events.push(NavEvent::RunAction(action)),
                        }
                        close = true;
                    }
                }
            });
        });
        if close {
            self.visible = false;
        }
        events
    }
}

fn badge(ui: &egui::Ui, x: f32, y: f32, text: &str, color: Color32) {
    let r = egui::Rect::from_center_size(egui::Pos2::new(x, y), Vec2::splat(15.0));
    ui.painter().rect_filled(r, 7.5, color);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, egui::FontId::proportional(9.5), Color32::WHITE);
}

/// Collects class/function symbols from the Python files among `files` (for Go
/// to Symbol); runs on a worker thread.
pub fn scan_symbols(files: &[PathBuf]) -> Vec<(String, String, PathBuf, usize)> {
    let mut out = Vec::new();
    for path in files {
        if path.extension().and_then(|e| e.to_str()) != Some("py") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        if text.len() > 2 * 1024 * 1024 {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            let t = line.trim_start();
            let (kw, rest) = if let Some(r) = t.strip_prefix("def ") {
                ("def", r)
            } else if let Some(r) = t.strip_prefix("async def ") {
                ("def", r)
            } else if let Some(r) = t.strip_prefix("class ") {
                ("class", r)
            } else {
                continue;
            };
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if name.is_empty() {
                continue;
            }
            let detail = if kw == "def" { rest[name.len()..].split(':').next().unwrap_or("").trim().to_string() } else { String::new() };
            out.push((name, detail, path.clone(), i));
        }
        if out.len() > 200_000 {
            break;
        }
    }
    out
}

#[allow(dead_code)]
fn _unused(_: &SearchMatch) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temporary directory removed on drop.
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A project with vendored code in an excluded `vendor/` folder.
    fn project() -> (TempDir, ProjectScope) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = TempDir(std::env::temp_dir().join(format!("rustpy-search-ui-{}-{n}", std::process::id())));
        let root = dir.0.clone();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        std::fs::write(root.join("src/app.py"), "def needle():\n    pass\n").unwrap();
        std::fs::write(root.join("vendor/needle_lib.py"), "class Needle:\n    needle = 1\n").unwrap();
        let scope = ProjectScope::new(&root).with_excluded([root.join("vendor")]);
        (dir, scope)
    }

    fn wait_for_results(f: &mut FindInFiles) {
        let start = std::time::Instant::now();
        while !f.poll_search() {
            assert!(start.elapsed().as_secs() < 10, "search did not finish");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn find_in_files_runs_in_the_background_and_skips_excluded_folders() {
        let (_dir, scope) = project();
        let index = FileIndex::new();
        index.rebuild_now(scope.clone());
        let mut f = FindInFiles { query: "needle".into(), ..Default::default() };
        f.set_index(index, Some(scope.clone()));
        f.start_search(&scope.root);
        assert!(f.is_searching(), "the search runs on a worker thread");
        wait_for_results(&mut f);
        assert!(!f.is_searching());
        let files: Vec<&PathBuf> = f.results.matches.iter().map(|m| &m.path).collect();
        assert_eq!(files, vec![&scope.root.join("src/app.py")]);

        // A newer search wins over an older one still running: the older reply,
        // arriving last, is dropped.
        f.query = "pass".into();
        f.start_search(&scope.root);
        let stale = f.reply.take();
        f.query = "needle".into();
        f.start_search(&scope.root);
        wait_for_results(&mut f);
        assert_eq!(f.results.matches.len(), 1);
        let stale = stale.unwrap();
        let reply = stale.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        let (tx, rx) = crossbeam_channel::bounded(1);
        tx.send(reply).unwrap();
        f.reply = Some(rx);
        assert!(!f.poll_search(), "an older search's results are ignored");
        assert_eq!(f.results.matches[0].line_text.trim(), "def needle():");

        // Replace All only works on results of the current query.
        (f.last_query, f.last_options, f.last_scope) = (f.query.clone(), f.options.clone(), f.scope);
        assert!(f.results_are_current());
        f.query = "needles".into();
        assert!(!f.results_are_current(), "typed since the search: the results are stale");
        f.last_query = f.query.clone();
        f.pending_since = Some(0.0);
        assert!(!f.results_are_current(), "a search is pending");
        f.pending_since = None;
        f.query = "needle".into();
        f.last_query = f.query.clone();

        // Invalid patterns are reported at once.
        f.options.regex = true;
        f.query = "(".into();
        f.start_search(&scope.root);
        assert!(f.error.is_some() && !f.is_searching());
    }

    #[test]
    fn search_scopes_pick_their_files() {
        let (_dir, scope) = project();
        let root = scope.root.clone();
        let (_, all) = search_files(SearchScope::Project, &scope, None, &[], None);
        assert_eq!(all, vec![root.join("src/app.py")], "excluded folders are left out without an index too");
        let (base, dir_files) = search_files(SearchScope::CurrentDirectory, &scope, None, &[], Some(root.join("src").as_path()));
        assert_eq!((base, dir_files), (root.join("src"), vec![root.join("src/app.py")]));
        let (_, picked) = search_files(SearchScope::CurrentDirectory, &scope, None, &[], Some(root.join("vendor").as_path()));
        assert_eq!(picked, vec![root.join("vendor/needle_lib.py")], "an excluded folder picked as the directory is searched");
        let open = vec![root.join("vendor/needle_lib.py")];
        let (_, open_files) = search_files(SearchScope::OpenFiles, &scope, None, &open, None);
        assert_eq!(open_files, open);
    }

    #[test]
    fn go_to_file_uses_the_cached_index() {
        let (_dir, scope) = project();
        let index = FileIndex::new();
        let mut se = SearchEverywhere::default();
        se.set_index(index.clone(), Some(scope.clone()));
        se.open(EverywhereTab::Files);
        se.query = "needle".into();
        se.rebuild(&scope.root, &Keymap::default());
        assert!(se.indexing && se.items.is_empty(), "no walk on the UI thread before the index exists");
        index.rebuild_now(ProjectScope::new(&scope.root));
        assert_ne!(index.generation(), se.index_generation, "a finished build refreshes the popup");
        se.rebuild(&scope.root, &Keymap::default());
        assert!(!se.indexing);
        // The index was built before `vendor` was excluded: the popup still leaves it out.
        let paths: Vec<PathBuf> = se.items.iter().filter_map(|i| if let NavItem::File { path, .. } = i { Some(path.clone()) } else { None }).collect();
        assert!(paths.is_empty(), "{paths:?}");
        se.query = "app".into();
        se.rebuild(&scope.root, &Keymap::default());
        assert!(matches!(se.items.first(), Some(NavItem::File { path, .. }) if path.ends_with("src/app.py")));
        se.set_symbols(scan_symbols(&[scope.root.join("src/app.py"), scope.root.join("vendor/needle_lib.py")]));
        assert_eq!(se.symbols.len(), 2);
        assert_eq!(se.last_query, "\u{0}", "new symbols recompute the list");
    }
}
