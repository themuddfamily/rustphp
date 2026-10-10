//! Navigation popups: Find in Files, Go to File, Recent Files, Search
//! Everywhere (roadmap §2.7, §1.4).

use std::path::{Path, PathBuf};

use egui::{Align2, Color32, Sense, Vec2};
use rustpy_core::{ProgressReporter, TaskError, TaskHandle, TaskManager};
use rustpy_search::{SearchMatch, SearchOptions, SearchResults};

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
    /// The search running in the background (results replace `results` when it ends).
    pending: Option<PendingSearch>,
}

/// A Find in Files search running as a background task.
struct PendingSearch {
    /// `Err` for an invalid pattern.
    handle: TaskHandle<Result<SearchResults, String>>,
    /// The Open Files scope keeps only matches in these files.
    only: Option<Vec<PathBuf>>,
}

/// Background task key: a new search cancels the previous one.
pub const FIND_IN_FILES_TASK: &str = "find-in-files";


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

    /// Starts searching for the current query in the background (replacing
    /// a search still running); the results arrive in [`FindInFiles::poll`].
    fn run(&mut self, root: &Path) {
        self.cancel_search();
        self.error = None;
        if self.query.is_empty() {
            self.results = SearchResults::default();
        } else {
            let search_root: PathBuf = match self.scope {
                SearchScope::CurrentDirectory => self.current_dir.clone().unwrap_or_else(|| root.to_path_buf()),
                _ => root.to_path_buf(),
            };
            let mut options = self.options.clone();
            if self.scope == SearchScope::Tests && options.file_mask.trim().is_empty() {
                options.file_mask = "test_*.py, *_test.py, tests.py".into();
            }
            let query = self.query.clone();
            let title = format!("Find in Files: '{}'", crate::progress_ui::ellipsize(&query, 40));
            let handle = TaskManager::global().task(title).exclusive(FIND_IN_FILES_TASK).spawn(move |progress| {
                progress.set_text(format!("Searching for '{query}'"));
                let result = rustpy_search::find_in_files_with_progress(&search_root, &query, &options, progress);
                // A cancelled search returns what it found so far: nobody wants it.
                progress.check()?;
                Ok(result)
            });
            let only = (self.scope == SearchScope::OpenFiles).then(|| self.open_files.clone());
            self.pending = Some(PendingSearch { handle, only });
        }
        self.last_query = self.query.clone();
        self.last_options = self.options.clone();
        self.selected = 0;
    }

    /// Whether a search is running.
    pub fn is_searching(&self) -> bool {
        self.pending.is_some()
    }

    /// Stops the search in flight (its results are dropped).
    pub fn cancel_search(&mut self) {
        if let Some(p) = self.pending.take() {
            p.handle.cancel();
        }
    }

    /// Takes the results of a finished background search; true when they changed.
    pub fn poll(&mut self) -> bool {
        let Some(result) = self.pending.as_mut().and_then(|p| p.handle.try_result()) else { return false };
        let only = self.pending.take().and_then(|p| p.only);
        match result {
            Ok(Ok(mut r)) => {
                if let Some(open) = only {
                    r.matches.retain(|m| open.iter().any(|p| p == &m.path));
                }
                self.results = r;
                self.error = None;
            }
            Ok(Err(e)) => {
                self.error = Some(e);
                self.results = SearchResults::default();
            }
            Err(TaskError::Cancelled) => {}
            Err(TaskError::Failed(e)) => {
                self.error = Some(e);
                self.results = SearchResults::default();
            }
        }
        self.selected = 0;
        true
    }

    pub fn ui(&mut self, ctx: &egui::Context, theme: &UiTheme, root: &Path) -> Vec<NavEvent> {
        let mut events = Vec::new();
        if !self.visible {
            return events;
        }
        if self.poll() {
            ctx.request_repaint();
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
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
                    if ui.add_enabled(n > 0 && self.pending.is_none(), egui::Button::new(format!("Replace All ({n})"))).clicked() {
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
            if self.query != self.last_query || self.options != self.last_options || self.scope != self.last_scope {
                self.run(root);
                self.last_scope = self.scope;
                if !self.query.trim().is_empty() {
                    let q = self.query.clone();
                    self.history.retain(|h| h != &q);
                    self.history.insert(0, q);
                    self.history.truncate(15);
                }
            }
            if let Some(e) = &self.error {
                ui.label(egui::RichText::new(format!("Invalid pattern: {e}")).color(theme.error));
            }
            if let Some(p) = &self.pending {
                // The previous results stay listed until the new ones arrive.
                let (_, details, fraction) = p.handle.progress();
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    let pct = fraction.map(|f| format!(" {:.0}%", f * 100.0)).unwrap_or_default();
                    ui.label(egui::RichText::new(format!("Searching…{pct} {}", crate::progress_ui::ellipsize(&details, 70))).color(theme.text_dim).small());
                });
            } else {
                let summary = if self.results.truncated { format!("{}+ matches in {} files (truncated)", self.results.matches.len(), self.results.files_searched) } else { format!("{} matches in {} files", self.results.matches.len(), self.results.files_searched) };
                ui.label(egui::RichText::new(summary).color(theme.text_dim).small());
            }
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
            // Nobody sees the results of a closed popup.
            self.cancel_search();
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
    /// Project symbols: (name, detail, path, line), shared with the project index.
    pub symbols: std::sync::Arc<Vec<Symbol>>,
    pub symbols_scanned_at: f64,
    /// The project index is being built: symbol results may be incomplete.
    pub indexing: bool,
}

impl Default for SearchEverywhere {
    fn default() -> Self {
        Self { visible: false, tab: EverywhereTab::All, query: String::new(), selected: 0, items: Vec::new(), last_query: "\u{0}".into(), last_tab: EverywhereTab::All, focus: false, recent_files: Vec::new(), symbols: Default::default(), symbols_scanned_at: -1000.0, indexing: false }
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

    /// New results of the project index (an open popup lists them at once).
    pub fn set_symbols(&mut self, symbols: std::sync::Arc<Vec<Symbol>>, scanned_at: f64) {
        self.symbols = symbols;
        self.symbols_scanned_at = scanned_at;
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
            for (p, s) in rustpy_search::find_files(root, q, 40) {
                items.push(NavItem::File { path: p, score: s });
            }
        }
        if matches!(tab, EverywhereTab::All | EverywhereTab::Symbols) {
            for (name, detail, path, line) in self.symbols.iter() {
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
        if self.query != self.last_query || self.tab != self.last_tab {
            self.rebuild(root, keymap);
            self.last_query = self.query.clone();
            self.last_tab = self.tab;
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
                    if self.items.is_empty() {
                        ui.label(egui::RichText::new("Nothing found").color(theme.text_dim));
                    }
                    if self.indexing && matches!(self.tab, EverywhereTab::All | EverywhereTab::Symbols) {
                        ui.label(egui::RichText::new("Indexing… symbols are listed once the project index is ready").color(theme.text_dim).small());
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

/// A project symbol for Go to Symbol: `(name, detail, path, 0-based line)`.
pub type Symbol = (String, String, PathBuf, usize);

/// Collects class/function symbols from project Python files (for Go to Symbol).
pub fn scan_symbols(root: &Path) -> Vec<Symbol> {
    scan_symbols_with_progress(root, &ProgressReporter::new())
}

/// [`scan_symbols`] as the project indexing task: reports the files done to
/// `progress` and stops (with what it found so far) once it is cancelled.
pub fn scan_symbols_with_progress(root: &Path, progress: &ProgressReporter) -> Vec<Symbol> {
    let mut out = Vec::new();
    progress.set_details("Scanning files…");
    let files: Vec<PathBuf> = rustpy_search::project_files_with_progress(root, progress).into_iter().filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py")).collect();
    for (done, path) in files.iter().enumerate() {
        if progress.is_cancelled() {
            break;
        }
        if done % 16 == 0 {
            progress.set_step(done, files.len());
            progress.set_details(path.strip_prefix(root).unwrap_or(path).display().to_string());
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
