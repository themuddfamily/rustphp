//! Project tool window: lazy file tree (roadmap §2.7 Project View, §0.3).
//!
//! The tree works from the keyboard once it has the focus (a click on it,
//! Alt+1, Select In): Up/Down, Home/End and Page Up/Page Down move the
//! selection, Right expands a folder or goes to its first child, Left
//! collapses a folder or goes to the parent, Enter opens a file (a folder
//! expands or collapses), F4 opens a file, Delete deletes, and the IDE's
//! Rename, Safe Delete and Copy Path shortcuts act on the selection. Typing
//! starts a speed search over the visible rows (Up/Down go to the other
//! matches; Escape ends it, a second Escape returns to the editor). Screen
//! readers see a tree (AccessKit roles Tree and TreeItem).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{Color32, Key, Pos2, Rect, Sense, Stroke, Vec2};

use crate::actions::Action;
use crate::theme::UiTheme;

const ROW_H: f32 = 22.0;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

pub enum TreeAction {
    OpenFile(PathBuf),
    /// Double-click: open as a regular (non-preview) tab.
    OpenFileDoubleClick(PathBuf),
    SelectDir(PathBuf),
    /// New file in a directory from a file template (empty name: an empty file).
    NewFile(PathBuf, String),
    NewDirectory(PathBuf),
    NewPackage(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    CopyPath(PathBuf),
    Run(PathBuf),
    OpenInTerminal(PathBuf),
    AddToGitignore(PathBuf),
    RevealInFiles(PathBuf),
    MarkSourceRoot(PathBuf),
    MarkExcluded(PathBuf),
    Unmark(PathBuf),
    /// Local History › Show History (a folder lists deleted files too).
    LocalHistory(PathBuf),
    /// Escape: give the keyboard back to the editor.
    FocusEditor,
    /// Find (false) / Replace (true) in Files scoped to a directory.
    FindInDirectory(PathBuf, bool),
    /// "Scratches and Consoles" › New Scratch File.
    NewScratch,
    /// A scratch file's "Change Language": rename it to this extension.
    ChangeScratchLanguage(PathBuf, &'static str),
}

/// A row drawn in the last frame, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleRow {
    pub path: PathBuf,
    pub name: String,
    /// 0 for the project root.
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

/// Keys that move through the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

/// What a [`NavKey`] does: the new selection, or a folder to expand or collapse.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NavOutcome {
    pub select: Option<PathBuf>,
    pub expand: Option<PathBuf>,
    pub collapse: Option<PathBuf>,
}

/// Moves through the visible `rows` from `selected` (`page`: rows per page).
pub fn navigate(rows: &[VisibleRow], selected: Option<&Path>, key: NavKey, page: usize) -> NavOutcome {
    let mut out = NavOutcome::default();
    let Some(last) = rows.len().checked_sub(1) else { return out };
    let pick = |i: usize| Some(rows[i].path.clone());
    let current = selected.and_then(|s| rows.iter().position(|r| r.path == s));
    match (key, current) {
        (NavKey::Home, _) => out.select = pick(0),
        (NavKey::End, _) => out.select = pick(last),
        // No visible selection yet: start at the top.
        (_, None) => out.select = pick(0),
        (NavKey::Up, Some(i)) => out.select = pick(i.saturating_sub(1)),
        (NavKey::Down, Some(i)) => out.select = pick((i + 1).min(last)),
        (NavKey::PageUp, Some(i)) => out.select = pick(i.saturating_sub(page.max(1))),
        (NavKey::PageDown, Some(i)) => out.select = pick((i + page.max(1)).min(last)),
        (NavKey::Right, Some(i)) => {
            let r = &rows[i];
            if r.is_dir && !r.expanded {
                out.expand = Some(r.path.clone());
            } else if r.is_dir && rows.get(i + 1).is_some_and(|c| c.depth > r.depth) {
                out.select = pick(i + 1);
            }
        }
        (NavKey::Left, Some(i)) => {
            let r = &rows[i];
            if r.is_dir && r.expanded {
                out.collapse = Some(r.path.clone());
            } else if let Some(parent) = rows[..i].iter().rposition(|p| p.depth < r.depth) {
                out.select = pick(parent);
            }
        }
    }
    out
}

fn fold_case(s: &str) -> Vec<char> {
    s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

/// Where `query` occurs in `name`, ignoring case (char indices).
fn substring_match(name: &str, query: &str) -> Option<Vec<usize>> {
    let (n, q) = (fold_case(name), fold_case(query));
    if q.is_empty() || q.len() > n.len() {
        return q.is_empty().then(Vec::new);
    }
    let start = (0..=n.len() - q.len()).find(|&s| n[s..s + q.len()] == q[..])?;
    Some((start..start + q.len()).collect())
}

/// The characters of `name` (as char indices) that the speed search `query`
/// matches, ignoring case: a substring if there is one, else the query's
/// characters in order (`mpy` in `main.py`). `None` when it does not match.
pub fn speed_match(name: &str, query: &str) -> Option<Vec<usize>> {
    if let Some(m) = substring_match(name, query) {
        return Some(m);
    }
    let (n, q) = (fold_case(name), fold_case(query));
    let mut out = Vec::with_capacity(q.len());
    for (i, c) in n.iter().enumerate() {
        if out.len() < q.len() && *c == q[out.len()] {
            out.push(i);
        }
    }
    (out.len() == q.len()).then_some(out)
}

/// The rows the speed search `query` selects among, in order: those containing
/// it, or when none does, those matching its characters in order.
pub fn speed_search_rows(rows: &[VisibleRow], query: &str) -> Vec<usize> {
    let substring: Vec<usize> = (0..rows.len()).filter(|&i| substring_match(&rows[i].name, query).is_some()).collect();
    if !substring.is_empty() {
        return substring;
    }
    (0..rows.len()).filter(|&i| speed_match(&rows[i].name, query).is_some()).collect()
}

/// The first matching row from `start` on, wrapping around.
pub fn speed_search_from(rows: &[VisibleRow], query: &str, start: usize) -> Option<usize> {
    let hits = speed_search_rows(rows, query);
    hits.iter().copied().find(|&i| i >= start).or_else(|| hits.first().copied())
}

/// The next (`forward`) or previous match after row `from`, without wrapping.
pub fn speed_search_step(rows: &[VisibleRow], query: &str, from: usize, forward: bool) -> Option<usize> {
    let hits = speed_search_rows(rows, query);
    if forward {
        hits.into_iter().find(|&i| i > from)
    } else {
        hits.into_iter().rev().find(|&i| i < from)
    }
}

/// A key for the tree, read from egui input (or queued by the IDE's shortcut
/// handler: the actions [`ProjectTree::takes_action`] accepts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeKey {
    Nav(NavKey),
    Enter,
    /// F4: Jump to Source.
    JumpToSource,
    Delete,
    Backspace,
    Escape,
    /// Typed text: the speed search query.
    Text(String),
    Action(Action),
}

pub struct ProjectTree {
    pub root: PathBuf,
    pub expanded: HashSet<PathBuf>,
    pub source_roots: HashSet<PathBuf>,
    pub excluded: HashSet<PathBuf>,
    pub selected: Option<PathBuf>,
    pub show_hidden: bool,
    cache: HashMap<PathBuf, Vec<Entry>>,
    /// Path to reveal & select on next render (autoscroll from source).
    reveal: Option<PathBuf>,
    /// VCS status per path (files and propagated directories).
    pub vcs_status: HashMap<PathBuf, rustpy_vcs::FileStatus>,
    /// File templates of the New menu, with the template generation they were loaded at.
    new_menu: Option<(u64, Vec<String>)>,
    /// Rows drawn in the last frame (the keyboard moves through them).
    visible: Vec<VisibleRow>,
    /// Speed search query (empty: no search).
    speed_search: String,
    /// Give the tree the keyboard on the next frame (Alt+1, Select In).
    focus_requested: bool,
    /// Scroll the selection into view on the next frame (keyboard moves).
    scroll_to_selected: bool,
    /// IDE actions aimed at the selection (Rename, Safe Delete, Copy Path).
    queued: Vec<Action>,
    /// Rows that fit into the view (Page Up / Page Down).
    page_rows: usize,
    /// A dialog is open: its keys are not the tree's, even while it keeps the focus.
    dialog_open: bool,
    /// The IDE scratches folder shown as "Scratches and Consoles" (None: hidden).
    pub scratches_dir: Option<PathBuf>,
    /// Rows being drawn belong to the scratches node (scratch context menu).
    in_scratches: bool,
}

const HIDDEN_DIRS: &[&str] = &[".git", "__pycache__", ".mypy_cache", ".pytest_cache", ".ruff_cache", "node_modules", ".rustpy"];

impl ProjectTree {
    pub fn new(root: PathBuf) -> Self {
        let mut t = Self { root: root.clone(), expanded: HashSet::new(), source_roots: HashSet::new(), excluded: HashSet::new(), selected: None, show_hidden: false, cache: HashMap::new(), reveal: None, vcs_status: HashMap::new(), new_menu: None, visible: Vec::new(), speed_search: String::new(), focus_requested: false, scroll_to_selected: false, queued: Vec::new(), page_rows: 20, dialog_open: false, scratches_dir: Some(crate::scratches::scratch_dir()), in_scratches: false };
        t.expanded.insert(root);
        t
    }

    /// The keyboard focus target of the tree: the `Ui` that holds its rows.
    pub fn focus_id() -> egui::Id {
        egui::Id::new("rustpy.project_tree.rows")
    }

    /// Whether the tree has the keyboard.
    pub fn has_focus(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.has_focus(Self::focus_id()))
    }

    /// Gives the tree the keyboard when it is next drawn (Alt+1, Select In).
    pub fn request_focus(&mut self) {
        self.focus_requested = true;
    }

    /// IDE actions that act on the tree's selection while it has the keyboard.
    pub fn takes_action(action: Action) -> bool {
        matches!(action, Action::Rename | Action::SafeDelete | Action::CopyPath)
    }

    /// Runs `action` (see [`ProjectTree::takes_action`]) on the selection when the tree is next drawn.
    pub fn queue_action(&mut self, action: Action) {
        self.queued.push(action);
    }

    /// Tells the tree whether a dialog is open (set every frame before [`ProjectTree::ui`]).
    pub fn set_dialog_open(&mut self, open: bool) {
        self.dialog_open = open;
    }

    /// The current speed search query (empty: none).
    pub fn speed_search(&self) -> &str {
        &self.speed_search
    }

    pub fn invalidate(&mut self, dir: &Path) {
        self.cache.remove(dir);
    }

    pub fn invalidate_all(&mut self) {
        self.cache.clear();
    }

    pub fn reveal(&mut self, path: &Path) {
        if path.starts_with(&self.root) {
            let mut p = path.parent();
            while let Some(dir) = p {
                self.expanded.insert(dir.to_path_buf());
                if dir == self.root {
                    break;
                }
                p = dir.parent();
            }
            self.selected = Some(path.to_path_buf());
            self.reveal = Some(path.to_path_buf());
        }
    }

    /// File templates offered in the New menu (IDE-level and this project's), reloaded after a change.
    fn new_menu_templates(&mut self) -> Vec<String> {
        let generation = rustpy_templates::file::generation();
        match &self.new_menu {
            Some((g, names)) if *g == generation => names.clone(),
            _ => {
                let names = rustpy_templates::file::load(&rustpy_settings::Settings::config_dir(), Some(&self.root)).new_menu();
                self.new_menu = Some((generation, names.clone()));
                names
            }
        }
    }

    fn children(&mut self, dir: &Path) -> Vec<Entry> {
        if let Some(c) = self.cache.get(dir) {
            return c.clone();
        }
        let mut entries: Vec<Entry> = match std::fs::read_dir(dir) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false) || (e.file_type().map(|t| t.is_symlink()).unwrap_or(false) && e.path().is_dir());
                    if !self.show_hidden && (HIDDEN_DIRS.contains(&name.as_str()) || (name.starts_with('.') && is_dir && name != ".github")) {
                        return None;
                    }
                    Some(Entry { path: e.path(), name, is_dir })
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        self.cache.insert(dir.to_path_buf(), entries.clone());
        entries
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme) -> Option<TreeAction> {
        let id = Self::focus_id();
        let focused = ui.memory(|m| m.has_focus(id));
        let mut key_action = None;
        // A dialog or a menu (the tree's context menu) gets the keys first.
        if focused && (self.dialog_open || egui::Popup::is_any_open(ui.ctx())) {
            self.queued.clear();
        } else if focused {
            // The tree uses the arrows and Escape itself; Tab still leaves it.
            ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            key_action = self.keyboard(ui);
        } else {
            self.speed_search.clear();
            self.queued.clear();
        }
        let substring_only = focused && !self.speed_search.is_empty() && self.visible.iter().any(|r| substring_match(&r.name, &self.speed_search).is_some());
        let mut paint = RowPaint { focused, clicked: false, selected_id: None, substring_only, action: None };
        let root = self.root.clone();
        let root_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
        let out = egui::ScrollArea::both().auto_shrink([false, false]).id_salt("project_tree").show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            // One focus target for the whole tree, holding the rows (which are not Tab stops).
            ui.scope_builder(egui::UiBuilder::new().id(id).sense(Sense::FOCUSABLE), |ui| {
                self.visible.clear();
                self.row(ui, theme, &Entry { path: root.clone(), name: root_name, is_dir: true }, 0, true, &mut paint);
                if let Some(dir) = self.scratches_dir.clone() {
                    self.in_scratches = true;
                    self.row(ui, theme, &Entry { path: dir, name: "Scratches and Consoles".into(), is_dir: true }, 0, true, &mut paint);
                    self.in_scratches = false;
                }
            })
            .response
        });
        let tree = out.inner;
        // After the tree's own response: a click on a row would otherwise count as a click elsewhere.
        if paint.clicked || std::mem::take(&mut self.focus_requested) {
            tree.request_focus();
        }
        crate::a11y::tree(ui.ctx(), id, "Project", paint.selected_id);
        self.page_rows = ((out.inner_rect.height() / ROW_H).floor() as usize).max(1);
        if focused && !self.speed_search.is_empty() {
            self.paint_speed_search(ui, out.inner_rect, theme);
        }
        self.reveal = None;
        self.scroll_to_selected = false;
        paint.action.or(key_action)
    }

    /// The selected row as drawn last frame (or from the file system when not visible).
    fn selected_row(&self) -> Option<VisibleRow> {
        let path = self.selected.clone()?;
        if let Some(r) = self.visible.iter().find(|r| r.path == path) {
            return Some(r.clone());
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Some(VisibleRow { is_dir: path.is_dir(), expanded: self.expanded.contains(&path), depth: 0, name, path })
    }

    /// The project root or the "Scratches and Consoles" node.
    fn is_top_node(&self, path: &Path) -> bool {
        path == self.root || self.scratches_dir.as_deref() == Some(path)
    }

    fn select(&mut self, path: PathBuf) {
        self.selected = Some(path);
        self.scroll_to_selected = true;
    }

    fn select_speed_match(&mut self) {
        let start = self.selected.as_ref().and_then(|s| self.visible.iter().position(|r| &r.path == s)).unwrap_or(0);
        if let Some(i) = speed_search_from(&self.visible, &self.speed_search, start) {
            self.select(self.visible[i].path.clone());
        }
    }

    /// Applies one key to the tree (selection, folders, speed search) and
    /// returns what the application has to do.
    pub fn handle_key(&mut self, key: TreeKey) -> Option<TreeAction> {
        let searching = !self.speed_search.is_empty();
        let current = self.selected.as_ref().and_then(|s| self.visible.iter().position(|r| &r.path == s));
        match key {
            TreeKey::Text(text) => {
                let text: String = text.chars().filter(|c| !c.is_control()).collect();
                if text.is_empty() || (!searching && text.trim().is_empty()) {
                    return None;
                }
                self.speed_search.push_str(&text);
                self.select_speed_match();
                None
            }
            TreeKey::Backspace if searching => {
                self.speed_search.pop();
                self.select_speed_match();
                None
            }
            TreeKey::Escape if searching => {
                self.speed_search.clear();
                None
            }
            TreeKey::Escape => Some(TreeAction::FocusEditor),
            TreeKey::Nav(nav @ (NavKey::Up | NavKey::Down | NavKey::Home | NavKey::End)) if searching => {
                let q = self.speed_search.clone();
                let found = match (nav, current) {
                    (NavKey::Home, _) | (_, None) => speed_search_from(&self.visible, &q, 0),
                    (NavKey::End, _) => speed_search_rows(&self.visible, &q).last().copied(),
                    (NavKey::Up, Some(i)) => speed_search_step(&self.visible, &q, i, false),
                    (_, Some(i)) => speed_search_step(&self.visible, &q, i, true),
                };
                if let Some(i) = found {
                    self.select(self.visible[i].path.clone());
                }
                None
            }
            TreeKey::Nav(nav) => {
                self.speed_search.clear();
                let out = navigate(&self.visible, self.selected.as_deref(), nav, self.page_rows);
                if let Some(p) = out.expand {
                    self.expanded.insert(p);
                }
                if let Some(p) = out.collapse {
                    self.expanded.remove(&p);
                }
                if let Some(p) = out.select {
                    self.select(p);
                }
                None
            }
            TreeKey::Enter => {
                self.speed_search.clear();
                let row = self.selected_row()?;
                if !row.is_dir {
                    return Some(TreeAction::OpenFileDoubleClick(row.path));
                }
                if !self.expanded.remove(&row.path) {
                    self.expanded.insert(row.path);
                }
                None
            }
            TreeKey::JumpToSource => self.selected_row().filter(|r| !r.is_dir).map(|r| TreeAction::OpenFileDoubleClick(r.path)),
            TreeKey::Backspace => None,
            TreeKey::Delete | TreeKey::Action(Action::SafeDelete) => self.selected.clone().filter(|p| !self.is_top_node(p)).map(TreeAction::Delete),
            TreeKey::Action(Action::Rename) => self.selected.clone().filter(|p| !self.is_top_node(p)).map(TreeAction::Rename),
            TreeKey::Action(Action::CopyPath) => self.selected.clone().map(TreeAction::CopyPath),
            TreeKey::Action(_) => None,
        }
    }

    /// Reads the tree's keys from this frame's input (consuming them) and applies them.
    fn keyboard(&mut self, ui: &mut egui::Ui) -> Option<TreeAction> {
        let mut keys: Vec<TreeKey> = std::mem::take(&mut self.queued).into_iter().map(TreeKey::Action).collect();
        ui.input_mut(|i| {
            let mods = i.modifiers;
            i.events.retain(|e| match e {
                egui::Event::Text(t) if !mods.ctrl && !mods.command && !mods.alt => {
                    keys.push(TreeKey::Text(t.clone()));
                    false
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } if modifiers.is_none() => {
                    let k = match key {
                        Key::ArrowUp => TreeKey::Nav(NavKey::Up),
                        Key::ArrowDown => TreeKey::Nav(NavKey::Down),
                        Key::ArrowLeft => TreeKey::Nav(NavKey::Left),
                        Key::ArrowRight => TreeKey::Nav(NavKey::Right),
                        Key::Home => TreeKey::Nav(NavKey::Home),
                        Key::End => TreeKey::Nav(NavKey::End),
                        Key::PageUp => TreeKey::Nav(NavKey::PageUp),
                        Key::PageDown => TreeKey::Nav(NavKey::PageDown),
                        Key::Enter => TreeKey::Enter,
                        Key::F4 => TreeKey::JumpToSource,
                        Key::Delete => TreeKey::Delete,
                        Key::Backspace => TreeKey::Backspace,
                        Key::Escape => TreeKey::Escape,
                        _ => return true,
                    };
                    keys.push(k);
                    false
                }
                _ => true,
            })
        });
        let mut action = None;
        for k in keys {
            if let Some(a) = self.handle_key(k) {
                action = Some(a);
            }
        }
        action
    }

    /// The speed search query in a box over the top of the tree (red when nothing matches).
    fn paint_speed_search(&self, ui: &egui::Ui, view: Rect, theme: &UiTheme) {
        let any = !speed_search_rows(&self.visible, &self.speed_search).is_empty();
        let font = egui::FontId::proportional(13.0);
        let text = format!("Search for: {}", self.speed_search);
        let galley = ui.painter().layout_no_wrap(text, font, if any { theme.text } else { theme.error });
        // Top right, where it rarely hides a name (they start at the left).
        let size = galley.size() + Vec2::new(12.0, 6.0);
        let rect = Rect::from_min_size(Pos2::new((view.right() - size.x - 4.0).max(view.left() + 4.0), view.top() + 2.0), size);
        let painter = ui.painter().with_clip_rect(view);
        painter.rect_filled(rect, 3.0, theme.panel_bg_darker);
        painter.rect_stroke(rect, 3.0, Stroke::new(1.0, theme.accent), egui::StrokeKind::Inside);
        painter.galley(rect.min + Vec2::new(6.0, 3.0), galley, theme.text);
    }

    /// Context menu of the scratches node and of scratch files.
    fn scratch_menu(ui: &mut egui::Ui, entry: &Entry, is_root: bool, action: &mut Option<TreeAction>) {
        if is_root || entry.is_dir {
            if ui.button("New Scratch File…").clicked() {
                *action = Some(TreeAction::NewScratch);
                ui.close();
            }
        } else {
            if entry.name.ends_with(".py") && ui.button("Run").clicked() {
                *action = Some(TreeAction::Run(entry.path.clone()));
                ui.close();
            }
            if ui.button("Rename…").clicked() {
                *action = Some(TreeAction::Rename(entry.path.clone()));
                ui.close();
            }
            ui.menu_button("Change Language", |ui| {
                let current = entry.path.extension().and_then(|e| e.to_str()).unwrap_or("");
                for (name, ext) in crate::scratches::LANGUAGES {
                    if ui.selectable_label(current == *ext, *name).clicked() {
                        *action = Some(TreeAction::ChangeScratchLanguage(entry.path.clone(), ext));
                        ui.close();
                    }
                }
            });
            if ui.button("Delete…").clicked() {
                *action = Some(TreeAction::Delete(entry.path.clone()));
                ui.close();
            }
            ui.separator();
            if ui.button("Copy Path").clicked() {
                *action = Some(TreeAction::CopyPath(entry.path.clone()));
                ui.close();
            }
        }
        if ui.button("Reveal in File Manager").clicked() {
            *action = Some(TreeAction::RevealInFiles(entry.path.clone()));
            ui.close();
        }
    }

    fn row(&mut self, ui: &mut egui::Ui, theme: &UiTheme, entry: &Entry, depth: usize, is_root: bool, paint: &mut RowPaint) {
        let action = &mut paint.action;
        let row_h = ROW_H;
        let indent = 14.0 * depth as f32 + 6.0;
        // Clicks only: the rows are not Tab stops, the tree is (see `ui`).
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(100.0), row_h), Sense::CLICK);
        let selected = self.selected.as_deref() == Some(entry.path.as_path());
        let expanded = entry.is_dir && self.expanded.contains(&entry.path);
        self.visible.push(VisibleRow { path: entry.path.clone(), name: entry.name.clone(), depth, is_dir: entry.is_dir, expanded });
        crate::a11y::tree_item(&resp, &entry.name, depth + 1, entry.is_dir.then_some(expanded), selected);
        if selected {
            paint.selected_id = Some(resp.id);
            // The selection is strong while the tree has the keyboard, as in PyCharm.
            ui.painter().rect_filled(rect, 0.0, if paint.focused { theme.selection_bg } else { theme.selection_inactive_bg });
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 0.0, theme.hover_bg);
        }
        if self.reveal.as_deref() == Some(entry.path.as_path()) {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
        } else if selected && self.scroll_to_selected {
            ui.scroll_to_rect(rect, None);
        }
        let mut x = rect.left() + indent;
        let cy = rect.center().y;
        if entry.is_dir {
            // Expand/collapse triangle.
            let tri = if expanded { [Pos2::new(x, cy - 2.0), Pos2::new(x + 8.0, cy - 2.0), Pos2::new(x + 4.0, cy + 3.0)] } else { [Pos2::new(x + 1.0, cy - 4.0), Pos2::new(x + 6.0, cy), Pos2::new(x + 1.0, cy + 4.0)] };
            ui.painter().add(egui::Shape::convex_polygon(tri.to_vec(), theme.text_dim, Stroke::NONE));
        }
        x += 14.0;
        // Icon.
        let icon_rect = Rect::from_center_size(Pos2::new(x + 7.0, cy), Vec2::splat(13.0));
        paint_icon(ui.painter(), icon_rect, entry, is_root, theme);
        x += 20.0;
        let mut color = if selected && paint.focused && !theme.dark { Color32::WHITE } else if selected && !theme.dark { Color32::BLACK } else { theme.text };
        if entry.is_dir && self.excluded.contains(&entry.path) {
            color = theme.text_disabled;
        }
        if entry.is_dir && self.source_roots.contains(&entry.path) {
            color = Color32::from_rgb(0x6E, 0xB8, 0x8A);
        }
        if let Some(st) = self.vcs_status.get(&entry.path) {
            if let Some(c) = crate::git_panel::status_color(*st, theme) {
                color = c;
            }
        }
        let font = egui::FontId::proportional(13.0);
        let hit = if paint.substring_only { substring_match(&entry.name, &self.speed_search) } else { speed_match(&entry.name, &self.speed_search) };
        match hit.filter(|m| paint.focused && !m.is_empty()) {
            // Speed search: the matched characters are highlighted.
            Some(matched) => {
                let mut job = egui::text::LayoutJob::default();
                for (i, c) in entry.name.chars().enumerate() {
                    let hit = matched.contains(&i);
                    let background = if hit { theme.warning.gamma_multiply(0.55) } else { Color32::TRANSPARENT };
                    job.append(c.encode_utf8(&mut [0u8; 4]), 0.0, egui::TextFormat { font_id: font.clone(), color, background, ..Default::default() });
                }
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(Pos2::new(x, cy - galley.size().y / 2.0), galley, color);
            }
            None => {
                ui.painter().text(Pos2::new(x, cy), egui::Align2::LEFT_CENTER, &entry.name, font, color);
            }
        }

        if resp.clicked() || resp.secondary_clicked() {
            paint.clicked = true;
        }
        if resp.clicked() {
            self.speed_search.clear();
            self.selected = Some(entry.path.clone());
            if entry.is_dir {
                if expanded {
                    self.expanded.remove(&entry.path);
                } else {
                    self.expanded.insert(entry.path.clone());
                }
                *action = Some(TreeAction::SelectDir(entry.path.clone()));
            } else {
                *action = Some(TreeAction::OpenFile(entry.path.clone()));
            }
        }
        if resp.double_clicked() && !entry.is_dir {
            *action = Some(TreeAction::OpenFileDoubleClick(entry.path.clone()));
        }
        let dir_for_new = if entry.is_dir { entry.path.clone() } else { entry.path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone()) };
        let in_scratches = self.in_scratches;
        resp.context_menu(|ui| {
            self.selected = Some(entry.path.clone());
            if in_scratches {
                Self::scratch_menu(ui, entry, is_root, action);
                return;
            }
            ui.menu_button("New", |ui| {
                // Settings › Editor › File and Code Templates.
                for name in self.new_menu_templates() {
                    if ui.button(&name).clicked() {
                        *action = Some(TreeAction::NewFile(dir_for_new.clone(), name));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("File").clicked() {
                    *action = Some(TreeAction::NewFile(dir_for_new.clone(), String::new()));
                    ui.close();
                }
                if ui.button("Python Package").clicked() {
                    *action = Some(TreeAction::NewPackage(dir_for_new.clone()));
                    ui.close();
                }
                if ui.button("Directory").clicked() {
                    *action = Some(TreeAction::NewDirectory(dir_for_new.clone()));
                    ui.close();
                }
            });
            if !entry.is_dir && entry.name.ends_with(".py") && ui.button("Run").clicked() {
                *action = Some(TreeAction::Run(entry.path.clone()));
                ui.close();
            }
            if ui.button("Open in Terminal").clicked() {
                *action = Some(TreeAction::OpenInTerminal(dir_for_new.clone()));
                ui.close();
            }
            if entry.is_dir {
                ui.separator();
                if ui.button("Find in Files…").clicked() {
                    *action = Some(TreeAction::FindInDirectory(entry.path.clone(), false));
                    ui.close();
                }
                if ui.button("Replace in Files…").clicked() {
                    *action = Some(TreeAction::FindInDirectory(entry.path.clone(), true));
                    ui.close();
                }
            }
            ui.separator();
            if !is_root {
                if ui.button("Rename…").clicked() {
                    *action = Some(TreeAction::Rename(entry.path.clone()));
                    ui.close();
                }
                if ui.button("Delete…").clicked() {
                    *action = Some(TreeAction::Delete(entry.path.clone()));
                    ui.close();
                }
                if ui.button("Add to .gitignore").clicked() {
                    *action = Some(TreeAction::AddToGitignore(entry.path.clone()));
                    ui.close();
                }
            }
            if ui.button("Copy Path").clicked() {
                *action = Some(TreeAction::CopyPath(entry.path.clone()));
                ui.close();
            }
            if ui.button("Reveal in File Manager").clicked() {
                *action = Some(TreeAction::RevealInFiles(entry.path.clone()));
                ui.close();
            }
            crate::external_tools::context_submenu(ui, Some(&entry.path));
            ui.menu_button("Local History", |ui| {
                let hint = if entry.is_dir { "Snapshots of the files in this folder, including deleted ones" } else { "Snapshots of this file" };
                if ui.button("Show History").on_hover_text(hint).clicked() {
                    *action = Some(TreeAction::LocalHistory(entry.path.clone()));
                    ui.close();
                }
            });
            if entry.is_dir && !is_root {
                ui.menu_button("Mark Directory as", |ui| {
                    let is_src = self.source_roots.contains(&entry.path);
                    let is_exc = self.excluded.contains(&entry.path);
                    if ui.selectable_label(is_src, "Sources Root").clicked() {
                        *action = Some(if is_src { TreeAction::Unmark(entry.path.clone()) } else { TreeAction::MarkSourceRoot(entry.path.clone()) });
                        ui.close();
                    }
                    if ui.selectable_label(is_exc, "Excluded").clicked() {
                        *action = Some(if is_exc { TreeAction::Unmark(entry.path.clone()) } else { TreeAction::MarkExcluded(entry.path.clone()) });
                        ui.close();
                    }
                });
            }
        });
        resp.on_hover_text(entry.path.display().to_string());

        if entry.is_dir && expanded {
            let children = self.children(&entry.path);
            for child in &children {
                self.row(ui, theme, child, depth + 1, false, paint);
            }
        }
    }
}

/// Per-frame drawing state shared by the rows.
struct RowPaint {
    /// The tree has the keyboard.
    focused: bool,
    /// A row was clicked: the tree takes the keyboard.
    clicked: bool,
    /// The selected row's widget (the tree's active descendant for screen readers).
    selected_id: Option<egui::Id>,
    /// Some row contains the speed search query: only those are highlighted.
    substring_only: bool,
    /// What a click or the context menu asked for.
    action: Option<TreeAction>,
}

fn paint_icon(p: &egui::Painter, r: Rect, entry: &Entry, is_root: bool, theme: &UiTheme) {
    if entry.is_dir {
        let color = if is_root { Color32::from_rgb(0x59, 0xA8, 0x69) } else if theme.dark { Color32::from_rgb(0xAF, 0xB1, 0xB3) } else { Color32::from_rgb(0x6E, 0x6E, 0x6E) };
        let body = Rect::from_min_max(Pos2::new(r.left(), r.top() + 3.0), r.max);
        p.rect_filled(body, 1.5, color);
        p.rect_filled(Rect::from_min_max(r.min, Pos2::new(r.left() + 6.0, r.top() + 4.0)), 1.0, color);
        return;
    }
    let ext = entry.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let (bg, label) = match ext.as_str() {
        "py" | "pyw" => (Color32::from_rgb(0x3E, 0x7C, 0xB8), "py"),
        "pyi" => (Color32::from_rgb(0x8A, 0x6E, 0xC4), "pi"),
        "md" => (Color32::from_rgb(0x4A, 0x6F, 0xA5), "M"),
        "json" | "toml" | "yaml" | "yml" | "ini" | "cfg" => (Color32::from_rgb(0xB0, 0x8A, 0x2E), "{}"),
        "txt" | "rst" => (Color32::from_rgb(0x80, 0x80, 0x80), "T"),
        "html" | "htm" => (Color32::from_rgb(0xE3, 0x6F, 0x3B), "<>"),
        "css" | "scss" => (Color32::from_rgb(0x2E, 0x6F, 0xB0), "#"),
        "js" | "ts" => (Color32::from_rgb(0xD8, 0xB2, 0x2A), "js"),
        "sh" => (Color32::from_rgb(0x4E, 0xAA, 0x4E), "$"),
        "lock" => (Color32::from_rgb(0x80, 0x80, 0x80), "L"),
        _ => (if theme.dark { Color32::from_rgb(0x75, 0x75, 0x75) } else { Color32::from_rgb(0x9A, 0x9A, 0x9A) }, ""),
    };
    p.rect_filled(r, 2.0, bg);
    if !label.is_empty() {
        p.text(r.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(8.0), Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, depth: usize, is_dir: bool, expanded: bool) -> VisibleRow {
        let path = PathBuf::from(path);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        VisibleRow { path, name, depth, is_dir, expanded }
    }

    /// /p (root) › pkg (expanded) › {sub (collapsed), a.py}, main.py, test_main.py
    fn rows() -> Vec<VisibleRow> {
        vec![row("/p", 0, true, true), row("/p/pkg", 1, true, true), row("/p/pkg/sub", 2, true, false), row("/p/pkg/a.py", 2, false, false), row("/p/main.py", 1, false, false), row("/p/test_main.py", 1, false, false)]
    }

    fn sel(o: &NavOutcome) -> Option<&str> {
        o.select.as_deref().and_then(Path::to_str)
    }

    #[test]
    fn arrows_home_end_and_pages_move_the_selection() {
        let r = rows();
        let at = |p: &str, k: NavKey| navigate(&r, Some(Path::new(p)), k, 3);
        assert_eq!(sel(&at("/p/pkg", NavKey::Down)), Some("/p/pkg/sub"));
        assert_eq!(sel(&at("/p/pkg", NavKey::Up)), Some("/p"));
        assert_eq!(sel(&at("/p", NavKey::Up)), Some("/p"), "stays at the top");
        assert_eq!(sel(&at("/p/test_main.py", NavKey::Down)), Some("/p/test_main.py"), "stays at the bottom");
        assert_eq!(sel(&at("/p/pkg/a.py", NavKey::Home)), Some("/p"));
        assert_eq!(sel(&at("/p", NavKey::End)), Some("/p/test_main.py"));
        assert_eq!(sel(&at("/p", NavKey::PageDown)), Some("/p/pkg/a.py"));
        assert_eq!(sel(&at("/p/test_main.py", NavKey::PageUp)), Some("/p/pkg/sub"));
        assert_eq!(sel(&at("/p/test_main.py", NavKey::PageDown)), Some("/p/test_main.py"));
        // Nothing selected (or the selection is hidden in a collapsed folder): the first row.
        assert_eq!(sel(&navigate(&r, None, NavKey::Down, 3)), Some("/p"));
        assert_eq!(sel(&navigate(&r, Some(Path::new("/p/pkg/sub/deep.py")), NavKey::Up, 3)), Some("/p"));
        assert_eq!(navigate(&[], None, NavKey::Down, 3), NavOutcome::default());
    }

    #[test]
    fn right_expands_or_enters_and_left_collapses_or_goes_up() {
        let r = rows();
        let at = |p: &str, k: NavKey| navigate(&r, Some(Path::new(p)), k, 3);
        assert_eq!(at("/p/pkg/sub", NavKey::Right), NavOutcome { expand: Some("/p/pkg/sub".into()), ..Default::default() });
        assert_eq!(sel(&at("/p/pkg", NavKey::Right)), Some("/p/pkg/sub"), "an expanded folder: its first child");
        assert_eq!(at("/p/main.py", NavKey::Right), NavOutcome::default(), "a file: nothing");
        assert_eq!(at("/p/pkg", NavKey::Left), NavOutcome { collapse: Some("/p/pkg".into()), ..Default::default() });
        assert_eq!(sel(&at("/p/pkg/a.py", NavKey::Left)), Some("/p/pkg"), "a file: its folder");
        assert_eq!(sel(&at("/p/pkg/sub", NavKey::Left)), Some("/p/pkg"), "a collapsed folder: its parent");
        assert_eq!(at("/p", NavKey::Left), NavOutcome { collapse: Some("/p".into()), ..Default::default() });
    }

    #[test]
    fn speed_search_matches_substrings_then_subsequences() {
        assert_eq!(speed_match("test_main.py", "main"), Some(vec![5, 6, 7, 8]));
        assert_eq!(speed_match("Main.PY", "py"), Some(vec![5, 6]), "case is ignored");
        assert_eq!(speed_match("main.py", "mpy"), Some(vec![0, 5, 6]));
        assert_eq!(speed_match("main.py", "pm"), None);
        assert_eq!(speed_match("a", "ab"), None);
        assert_eq!(speed_match("测试文件.py", "文件"), Some(vec![2, 3]));
        assert_eq!(speed_match("x", ""), Some(vec![]));
        let r = rows();
        assert_eq!(speed_search_from(&r, "main", 0), Some(4));
        assert_eq!(speed_search_from(&r, "main", 5), Some(5), "from the selection on");
        assert_eq!(speed_search_from(&r, "pkg", 2), Some(1), "wraps around");
        assert_eq!(speed_search_from(&r, "zzz", 0), None);
        // Rows containing the query win over rows matching its letters in order.
        assert_eq!(speed_search_rows(&r, "a.p"), vec![3], "a.py, not m(a)in(.p)y");
        assert_eq!(speed_search_rows(&r, "tmn"), vec![5], "no row contains it: letters in order");
        assert_eq!(speed_search_step(&r, "main", 4, true), Some(5));
        assert_eq!(speed_search_step(&r, "main", 5, true), None);
        assert_eq!(speed_search_step(&r, "main", 5, false), Some(4));
    }

    fn tree() -> ProjectTree {
        let mut t = ProjectTree::new(PathBuf::from("/p"));
        t.expanded.insert(PathBuf::from("/p/pkg"));
        t.visible = rows();
        t
    }

    #[test]
    fn keys_open_files_toggle_folders_and_act_on_the_selection() {
        let mut t = tree();
        assert!(t.handle_key(TreeKey::Nav(NavKey::Down)).is_none());
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p")));
        assert!(t.scroll_to_selected);
        t.selected = Some("/p/main.py".into());
        assert!(matches!(t.handle_key(TreeKey::Enter), Some(TreeAction::OpenFileDoubleClick(p)) if p == Path::new("/p/main.py")));
        assert!(matches!(t.handle_key(TreeKey::JumpToSource), Some(TreeAction::OpenFileDoubleClick(_))));
        assert!(matches!(t.handle_key(TreeKey::Delete), Some(TreeAction::Delete(p)) if p == Path::new("/p/main.py")));
        assert!(matches!(t.handle_key(TreeKey::Action(Action::Rename)), Some(TreeAction::Rename(_))));
        assert!(matches!(t.handle_key(TreeKey::Action(Action::SafeDelete)), Some(TreeAction::Delete(_))));
        assert!(matches!(t.handle_key(TreeKey::Action(Action::CopyPath)), Some(TreeAction::CopyPath(_))));
        // Enter on a folder expands or collapses it; F4 does nothing there.
        t.selected = Some("/p/pkg".into());
        assert!(t.handle_key(TreeKey::Enter).is_none());
        assert!(!t.expanded.contains(Path::new("/p/pkg")));
        assert!(t.handle_key(TreeKey::Enter).is_none());
        assert!(t.expanded.contains(Path::new("/p/pkg")));
        assert!(t.handle_key(TreeKey::JumpToSource).is_none());
        // Right on a collapsed folder expands it.
        t.selected = Some("/p/pkg/sub".into());
        t.handle_key(TreeKey::Nav(NavKey::Right));
        assert!(t.expanded.contains(Path::new("/p/pkg/sub")));
        // The project root cannot be renamed or deleted.
        t.selected = Some("/p".into());
        assert!(t.handle_key(TreeKey::Delete).is_none());
        assert!(t.handle_key(TreeKey::Action(Action::Rename)).is_none());
        assert!(matches!(t.handle_key(TreeKey::Escape), Some(TreeAction::FocusEditor)));
        assert!(ProjectTree::takes_action(Action::Rename) && !ProjectTree::takes_action(Action::Save));
    }

    #[test]
    fn typing_runs_a_speed_search() {
        let mut t = tree();
        t.selected = Some("/p".into());
        assert!(t.handle_key(TreeKey::Text(" ".into())).is_none(), "a leading space does not start a search");
        assert_eq!(t.speed_search(), "");
        t.handle_key(TreeKey::Text("m".into()));
        t.handle_key(TreeKey::Text("ain".into()));
        assert_eq!(t.speed_search(), "main");
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p/main.py")));
        // Down/Up go to the other matches; Home/End to the first and last one.
        t.handle_key(TreeKey::Nav(NavKey::Down));
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p/test_main.py")));
        t.handle_key(TreeKey::Nav(NavKey::Down));
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p/test_main.py")), "no further match");
        t.handle_key(TreeKey::Nav(NavKey::Home));
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p/main.py")));
        // No match: the selection stays; Backspace widens the query again.
        t.handle_key(TreeKey::Text("x".into()));
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p/main.py")));
        t.handle_key(TreeKey::Backspace);
        assert_eq!(t.speed_search(), "main");
        // Escape ends the search (a second Escape would leave the tree); Enter opens and ends it.
        assert!(t.handle_key(TreeKey::Escape).is_none());
        assert_eq!(t.speed_search(), "");
        t.handle_key(TreeKey::Text("a.p".into()));
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p/pkg/a.py")));
        assert!(matches!(t.handle_key(TreeKey::Enter), Some(TreeAction::OpenFileDoubleClick(p)) if p == Path::new("/p/pkg/a.py")));
        assert_eq!(t.speed_search(), "");
        // A navigation key that is not a search key ends the search and moves as usual.
        t.handle_key(TreeKey::Text("pkg".into()));
        t.handle_key(TreeKey::Nav(NavKey::Right));
        assert_eq!(t.speed_search(), "");
        assert_eq!(t.selected.as_deref(), Some(Path::new("/p/pkg/sub")));
    }

    /// Runs one frame of the tree in a headless egui context.
    fn frame(ctx: &egui::Context, t: &mut ProjectTree, events: Vec<egui::Event>) -> Option<TreeAction> {
        let mut action = None;
        let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            action = t.ui(ui, &UiTheme::dark());
        });
        out.textures_delta.clear();
        action
    }

    fn key(k: Key) -> egui::Event {
        egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    #[test]
    fn the_tree_takes_the_keyboard_and_keeps_arrows_and_escape() {
        let dir = std::env::temp_dir().join(format!("rustpy-tree-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("pkg")).unwrap();
        std::fs::write(dir.join("pkg").join("a.py"), "").unwrap();
        std::fs::write(dir.join("main.py"), "").unwrap();
        let ctx = egui::Context::default();
        let mut t = ProjectTree::new(dir.clone());
        t.scratches_dir = None;
        frame(&ctx, &mut t, vec![]);
        assert!(!t.has_focus(&ctx));
        t.request_focus();
        frame(&ctx, &mut t, vec![]);
        frame(&ctx, &mut t, vec![]);
        assert!(t.has_focus(&ctx), "Alt+1 gives the tree the keyboard");
        assert_eq!(t.visible.iter().map(|r| r.name.as_str()).collect::<Vec<_>>()[1..], ["pkg", "main.py"]);
        frame(&ctx, &mut t, vec![key(Key::ArrowDown)]);
        assert_eq!(t.selected.as_deref(), Some(dir.as_path()));
        frame(&ctx, &mut t, vec![key(Key::ArrowDown), key(Key::ArrowRight)]);
        frame(&ctx, &mut t, vec![key(Key::ArrowRight)]);
        assert_eq!(t.selected.as_deref(), Some(dir.join("pkg").join("a.py").as_path()), "Right expanded pkg, then entered it");
        assert!(t.has_focus(&ctx), "arrows do not move egui's focus away");
        frame(&ctx, &mut t, vec![egui::Event::Text("mai".into())]);
        assert_eq!(t.selected.as_deref(), Some(dir.join("main.py").as_path()));
        assert_eq!(t.speed_search(), "mai");
        frame(&ctx, &mut t, vec![key(Key::Escape)]);
        assert!(t.has_focus(&ctx), "the first Escape only ends the search");
        assert_eq!(t.speed_search(), "");
        let a = frame(&ctx, &mut t, vec![key(Key::Escape)]);
        assert!(matches!(a, Some(TreeAction::FocusEditor)));
        // While a dialog is open its keys are not the tree's.
        t.set_dialog_open(true);
        assert!(frame(&ctx, &mut t, vec![key(Key::Enter), key(Key::ArrowUp)]).is_none());
        assert_eq!(t.selected.as_deref(), Some(dir.join("main.py").as_path()));
        t.set_dialog_open(false);
        let a = frame(&ctx, &mut t, vec![key(Key::Enter)]);
        assert!(matches!(a, Some(TreeAction::OpenFileDoubleClick(p)) if p == dir.join("main.py")));
        // "Scratches and Consoles" comes after the project; like the root it stays put.
        let scratches = dir.join("scratches");
        std::fs::create_dir_all(&scratches).unwrap();
        t.scratches_dir = Some(scratches.clone());
        frame(&ctx, &mut t, vec![]);
        frame(&ctx, &mut t, vec![key(Key::End)]);
        assert_eq!(t.visible.last().map(|r| r.name.as_str()), Some("Scratches and Consoles"));
        assert_eq!(t.selected.as_deref(), Some(scratches.as_path()), "End: the last row");
        assert!(frame(&ctx, &mut t, vec![key(Key::Delete)]).is_none());
        assert!(t.handle_key(TreeKey::Action(Action::Rename)).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
