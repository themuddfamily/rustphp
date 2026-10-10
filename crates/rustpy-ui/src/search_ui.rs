//! Navigation popups: Find in Files, Go to File, Recent Files, Search
//! Everywhere (roadmap §2.7, §1.4).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use egui::{Align2, Color32, Sense, Vec2};
use rustpy_search::{SearchMatch, SearchOptions, SearchResults};

use crate::actions::{Action, Keymap};
use crate::symbol_index::{FoundSymbol, IndexSnapshot};
use crate::theme::UiTheme;
use rustpy_index::{RootKind, SymbolKind};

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

    fn run(&mut self, root: &Path) {
        if let Some(c) = &self.cancel {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.error = None;
        if self.query.is_empty() {
            self.results = SearchResults::default();
        } else {
            let cancel = Arc::new(AtomicBool::new(false));
            self.cancel = Some(cancel.clone());
            let search_root: PathBuf = match self.scope {
                SearchScope::CurrentDirectory => self.current_dir.clone().unwrap_or_else(|| root.to_path_buf()),
                _ => root.to_path_buf(),
            };
            let mut options = self.options.clone();
            if self.scope == SearchScope::Tests && options.file_mask.trim().is_empty() {
                options.file_mask = "test_*.py, *_test.py, tests.py".into();
            }
            match rustpy_search::find_in_files(&search_root, &self.query, &options, Some(cancel)) {
                Ok(r) => self.results = r,
                Err(e) => {
                    self.error = Some(e);
                    self.results = SearchResults::default();
                }
            }
        }
        self.last_query = self.query.clone();
        self.last_options = self.options.clone();
        self.selected = 0;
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
                    if ui.add_enabled(n > 0, egui::Button::new(format!("Replace All ({n})"))).clicked() {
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
                if self.scope == SearchScope::OpenFiles {
                    let open = self.open_files.clone();
                    self.results.matches.retain(|m| open.iter().any(|p| p == &m.path));
                }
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
            let summary = if self.results.truncated { format!("{}+ matches in {} files (truncated)", self.results.matches.len(), self.results.files_searched) } else { format!("{} matches in {} files", self.results.matches.len(), self.results.files_searched) };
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
    /// Go to Class.
    Classes,
    Files,
    Symbols,
    Actions,
}

impl EverywhereTab {
    /// The action whose shortcut, pressed again while the tab is shown,
    /// toggles "Include non-project items" (as in PyCharm).
    fn action(self) -> Option<Action> {
        match self {
            EverywhereTab::Classes => Some(Action::GoToClass),
            EverywhereTab::Files => Some(Action::GoToFile),
            EverywhereTab::Symbols => Some(Action::GoToSymbol),
            EverywhereTab::All | EverywhereTab::Actions => None,
        }
    }
}

/// One row in Search Everywhere / Go to File / Recent Files.
#[derive(Clone, Debug)]
pub enum NavItem {
    File { path: PathBuf, score: i32 },
    Symbol {
        name: String,
        detail: String,
        path: PathBuf,
        line: usize,
        score: i32,
        /// `None` for symbols found without an index (line scan).
        kind: Option<SymbolKind>,
        /// Enclosing classes (`Outer.Inner`), empty at module level.
        container: String,
        /// Shown on the right instead of the file path (library symbols:
        /// module and library kind).
        location: String,
    },
    Action { action: Action, score: i32 },
}

/// Most symbols listed for one query.
const SYMBOL_LIMIT: usize = 60;

impl NavItem {
    /// A row for an indexed symbol: project symbols rank above library ones
    /// with the same match quality.
    fn from_found(f: FoundSymbol) -> NavItem {
        let h = f.hit;
        let location = if f.library { format!("{} · {}", h.module, library_label(h.root_kind)) } else { String::new() };
        NavItem::Symbol { name: h.name, detail: h.detail, path: h.path, line: h.line as usize, score: h.score + if f.library { 10 } else { 20 }, kind: Some(h.kind), container: h.container, location }
    }
}

fn library_label(kind: RootKind) -> &'static str {
    match kind {
        RootKind::Stdlib => "stdlib",
        RootKind::Site => "site-packages",
        RootKind::Project | RootKind::Other => "library",
    }
}

/// Badge letter and color of a symbol kind (`S` when unknown).
fn symbol_badge(kind: Option<SymbolKind>) -> (&'static str, Color32) {
    match kind {
        Some(SymbolKind::Class) => ("C", Color32::from_rgb(0x59, 0xA8, 0x69)),
        Some(SymbolKind::Function) => ("f", Color32::from_rgb(0xC7, 0x7C, 0x2E)),
        Some(SymbolKind::Method) => ("m", Color32::from_rgb(0xC0, 0x56, 0x56)),
        Some(SymbolKind::Variable | SymbolKind::Constant | SymbolKind::Import) => ("v", Color32::from_rgb(0x8E, 0x6C, 0xC2)),
        None => ("S", Color32::from_rgb(0x59, 0xA8, 0x69)),
    }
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
    /// The project and library symbol indexes (see `crate::symbol_index`).
    pub index: IndexSnapshot,
    /// "Include non-project items": library symbols and files too.
    pub include_non_project: bool,
    last_include: bool,
    last_generation: u64,
}

impl Default for SearchEverywhere {
    fn default() -> Self {
        Self { visible: false, tab: EverywhereTab::All, query: String::new(), selected: 0, items: Vec::new(), last_query: "\u{0}".into(), last_tab: EverywhereTab::All, focus: false, recent_files: Vec::new(), symbols: Vec::new(), symbols_scanned_at: -1000.0, index: IndexSnapshot::default(), include_non_project: false, last_include: false, last_generation: 0 }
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
            // Library files (Go to File with non-project items).
            if self.include_non_project {
                if let Some(library) = &self.index.library {
                    let (name_query, _) = rustpy_search::split_line_suffix(q);
                    let name_query = name_query.trim();
                    if !name_query.is_empty() && !name_query.contains('/') {
                        for (p, s) in library.search_files(&|name: &str| rustpy_search::fuzzy_score(name, name_query), 40) {
                            // Project sources on `sys.path` are found above already.
                            if !self.index.project_files.as_ref().is_some_and(|f| f.contains(&p)) {
                                items.push(NavItem::File { path: p, score: s - 10 });
                            }
                        }
                    }
                }
            }
        }
        if matches!(tab, EverywhereTab::All | EverywhereTab::Classes | EverywhereTab::Symbols) {
            let classes_only = tab == EverywhereTab::Classes;
            if self.index.project.is_some() || (self.include_non_project && self.index.library.is_some()) {
                items.extend(self.index.search(q, classes_only, self.include_non_project, SYMBOL_LIMIT, &rustpy_search::fuzzy_score).into_iter().map(NavItem::from_found));
            }
            // Until the project is indexed: the symbols found by a line scan
            // (classes have no detail there).
            if self.index.project.is_none() {
                for (name, detail, path, line) in &self.symbols {
                    if classes_only && !detail.is_empty() {
                        continue;
                    }
                    if let Some(s) = rustpy_search::fuzzy_score(name, q) {
                        items.push(NavItem::Symbol { name: name.clone(), detail: detail.clone(), path: path.clone(), line: *line, score: s + 20, kind: None, container: String::new(), location: String::new() });
                    }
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
        if self.query != self.last_query || self.tab != self.last_tab || self.include_non_project != self.last_include || self.index.generation != self.last_generation {
            let selected = self.selected;
            let same_query = self.query == self.last_query && self.tab == self.last_tab;
            self.rebuild(root, keymap);
            // New index data for the same query keeps the selected row.
            if same_query {
                self.selected = selected.min(self.items.len().saturating_sub(1));
            }
            self.last_query = self.query.clone();
            self.last_tab = self.tab;
            self.last_include = self.include_non_project;
            self.last_generation = self.index.generation;
            // The popup takes its new size in the next frame.
            ctx.request_repaint();
        }
        let mut close = false;
        let width = 720.0;
        egui::Area::new(egui::Id::new("search_everywhere")).order(egui::Order::Foreground).anchor(Align2::CENTER_TOP, Vec2::new(0.0, 80.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(theme.panel_bg).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(width);
                // Pressing Go to Class / File / Symbol again toggles non-project
                // items (not the press that opened the popup in this frame).
                let again = !self.focus && self.tab.action().is_some_and(|tab_action| {
                    ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } if keymap.lookup_key(*key, *physical_key, *modifiers) == Some(tab_action))))
                });
                if again {
                    self.include_non_project = !self.include_non_project;
                }
                ui.horizontal(|ui| {
                    for (t, label) in [(EverywhereTab::All, "All"), (EverywhereTab::Classes, "Classes"), (EverywhereTab::Files, "Files"), (EverywhereTab::Symbols, "Symbols"), (EverywhereTab::Actions, "Actions")] {
                        if ui.selectable_label(self.tab == t, label).clicked() {
                            self.tab = t;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.tab != EverywhereTab::Actions {
                            let tip = match self.tab.action() {
                                Some(a) => format!("Also search the interpreter's libraries (stdlib, site-packages); press {} again to toggle", keymap.shortcut_text(a)),
                                None => "Also search the interpreter's libraries (stdlib, site-packages)".to_string(),
                            };
                            ui.checkbox(&mut self.include_non_project, "Include non-project items").on_hover_text(tip);
                        }
                        ui.label(egui::RichText::new("Tab to switch · Esc to close").color(theme.text_dim).small());
                    });
                });
                let hint = match self.tab {
                    EverywhereTab::All => "Type to search files, symbols and actions (recent files shown by default)",
                    EverywhereTab::Classes => "Type a class name (Class.member and module.Class work too)",
                    EverywhereTab::Files => "Type a file name, path/part or name:line",
                    EverywhereTab::Symbols => "Type a class, function, method or variable name",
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
                        EverywhereTab::All => EverywhereTab::Classes,
                        EverywhereTab::Classes => EverywhereTab::Files,
                        EverywhereTab::Files => EverywhereTab::Symbols,
                        EverywhereTab::Symbols => EverywhereTab::Actions,
                        EverywhereTab::Actions => EverywhereTab::All,
                    };
                    resp.request_focus();
                }
                if self.include_non_project && self.index.library_pending && self.tab != EverywhereTab::Actions {
                    ui.label(egui::RichText::new("Indexing the interpreter's libraries… non-project results are incomplete").color(theme.text_dim).small());
                }
                ui.separator();
                let mut activate: Option<usize> = None;
                if enter {
                    activate = Some(self.selected);
                }
                // The popup lays out within last frame's size: without a
                // minimum, a list that was short (or empty) could never grow.
                egui::ScrollArea::vertical().max_height(420.0).min_scrolled_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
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
                                // Files outside the project (libraries) show their whole directory.
                                let dir = path.parent().map(|d| d.strip_prefix(root).map(|r| r.display().to_string()).unwrap_or_else(|_| d.display().to_string())).unwrap_or_default();
                                let dir = elide_start(ui, &dir, &egui::FontId::proportional(12.0), rect.width() * 0.6);
                                badge(ui, rect.left() + 12.0, y, "F", Color32::from_rgb(0x3E, 0x7C, 0xB8));
                                ui.painter().text(egui::Pos2::new(rect.left() + 28.0, y), Align2::LEFT_CENTER, name, egui::FontId::proportional(13.5), fg);
                                ui.painter().text(egui::Pos2::new(rect.right() - 8.0, y), Align2::RIGHT_CENTER, dir, egui::FontId::proportional(12.0), dim);
                            }
                            NavItem::Symbol { name, detail, path, kind, container, location, .. } => {
                                let (letter, color) = symbol_badge(*kind);
                                badge(ui, rect.left() + 12.0, y, letter, color);
                                // Right: the file (project) or module and library (non-project).
                                let right = if location.is_empty() { path.strip_prefix(root).unwrap_or(path).display().to_string() } else { location.clone() };
                                let small = egui::FontId::proportional(12.0);
                                let right = elide_start(ui, &right, &small, rect.width() * 0.45);
                                let right = ui.painter().layout_no_wrap(right, small.clone(), dim);
                                let right_x = rect.right() - 8.0 - right.size().x;
                                ui.painter().galley(egui::Pos2::new(right_x, y - right.size().y / 2.0), right, dim);
                                // Left: name, signature and enclosing class, clipped before the right part.
                                let mut job = egui::text::LayoutJob::default();
                                job.append(name, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(13.5), color: fg, ..Default::default() });
                                if !detail.is_empty() {
                                    job.append(detail, 0.0, egui::TextFormat { font_id: small.clone(), color: dim, ..Default::default() });
                                }
                                if !container.is_empty() {
                                    job.append(&format!("  in {container}"), 0.0, egui::TextFormat { font_id: small.clone(), color: dim, ..Default::default() });
                                }
                                let left = ui.painter().layout_job(job);
                                let x = rect.left() + 28.0;
                                let clip = egui::Rect::from_min_max(egui::Pos2::new(x, rect.top()), egui::Pos2::new((right_x - 12.0).max(x + 80.0), rect.bottom()));
                                ui.painter().with_clip_rect(clip).galley(egui::Pos2::new(x, y - left.size().y / 2.0), left, fg);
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
                        let can_widen = !self.include_non_project && !self.query.trim().is_empty() && self.tab != EverywhereTab::Actions && (self.index.library.is_some() || self.index.library_pending);
                        if can_widen {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Nothing found in the project.").color(theme.text_dim));
                                if ui.link("Include non-project items").clicked() {
                                    self.include_non_project = true;
                                }
                            });
                        } else {
                            ui.label(egui::RichText::new("Nothing found").color(theme.text_dim));
                        }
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

/// `text` shortened at its start (`…/lib/python3.12`) to fit `max_width`.
fn elide_start(ui: &egui::Ui, text: &str, font: &egui::FontId, max_width: f32) -> String {
    let width = ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x;
    if width <= max_width || text.is_empty() {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let keep = ((chars.len() as f32 * max_width / width) as usize).saturating_sub(1).max(1).min(chars.len());
    let tail: String = chars[chars.len() - keep..].iter().collect();
    format!("…{tail}")
}

fn badge(ui: &egui::Ui, x: f32, y: f32, text: &str, color: Color32) {
    let r = egui::Rect::from_center_size(egui::Pos2::new(x, y), Vec2::splat(15.0));
    ui.painter().rect_filled(r, 7.5, color);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, egui::FontId::proportional(9.5), Color32::WHITE);
}

/// Collects class/function symbols from project Python files (for Go to Symbol).
pub fn scan_symbols(root: &Path) -> Vec<(String, String, PathBuf, usize)> {
    let mut out = Vec::new();
    for path in rustpy_search::project_files(root) {
        if path.extension().and_then(|e| e.to_str()) != Some("py") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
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
