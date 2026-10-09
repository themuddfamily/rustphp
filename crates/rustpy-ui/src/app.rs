//! The IDE application: window layout, menus, tabs, tool windows, dialogs.

use std::path::{Path, PathBuf};

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use rustpy_core::TextRange;
use rustpy_highlight::ColorScheme;
use rustpy_settings::{OpenFileState, Settings, Workspace};
use rustpy_text::Document;

use crate::actions::{Action, KeyChord, Keymap};
use crate::editor::view::{self, EditorView, ViewConfig, ViewEvent};
use crate::editor::{EditOptions, EditorState, Language};
use crate::project_tree::{ProjectTree, TreeAction};
use crate::theme::{rgb, UiTheme};

pub struct Tab {
    pub state: EditorState,
    pub view: EditorView,
    pub pinned: bool,
}

pub struct Project {
    pub root: PathBuf,
    pub tree: ProjectTree,
}

#[derive(Default)]
struct FindBar {
    visible: bool,
    replace_mode: bool,
    query: String,
    replacement: String,
    case_sensitive: bool,
    matches: Vec<TextRange>,
    focus_query: bool,
    message: String,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum BottomTool {
    Terminal,
    Run,
    Problems,
    Todo,
    PythonConsole,
}

impl BottomTool {
    fn title(self) -> &'static str {
        match self {
            BottomTool::Terminal => "Terminal",
            BottomTool::Run => "Run",
            BottomTool::Problems => "Problems",
            BottomTool::Todo => "TODO",
            BottomTool::PythonConsole => "Python Console",
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum LeftTool {
    Project,
    Structure,
}

enum Dialog {
    None,
    GoToLine(String),
    FileStructure { query: String, selected: usize },
    ConfirmClose { tab: usize, then_exit: bool },
    NewFile(String),
    About,
    Settings,
}

pub struct IdeApp {
    settings: Settings,
    theme: UiTheme,
    scheme: ColorScheme,
    keymap: Keymap,
    project: Option<Project>,
    tabs: Vec<Tab>,
    active: Option<usize>,
    closed_tabs: Vec<PathBuf>,
    zoom: f32,
    find: FindBar,
    dialog: Dialog,
    bottom: Option<BottomTool>,
    left_tool: LeftTool,
    status: Option<(String, f64)>,
    focus_editor: bool,
    next_tab_id: u64,
    exit_requested: bool,
    /// Headless smoke test: capture a screenshot to this path after a few frames, then exit.
    pub screenshot_path: Option<PathBuf>,
    frame_count: u64,
}

impl IdeApp {
    pub fn new(settings: Settings, open: Option<PathBuf>) -> Self {
        let theme = UiTheme::for_name(&settings.appearance.theme);
        let scheme = ColorScheme::by_name(&settings.editor.color_scheme).unwrap_or_else(ColorScheme::darcula);
        let mut app = Self { settings, theme, scheme, keymap: Keymap::default_keymap(), project: None, tabs: Vec::new(), active: None, closed_tabs: Vec::new(), zoom: 0.0, find: FindBar::default(), dialog: Dialog::None, bottom: None, left_tool: LeftTool::Project, status: None, focus_editor: true, next_tab_id: 1, exit_requested: false, screenshot_path: None, frame_count: 0 };
        match open {
            Some(p) if p.is_dir() => app.open_project(&p),
            Some(p) if p.is_file() => {
                let root = p.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
                app.open_project(&root);
                app.open_file(&p);
            }
            _ => {
                let last = app.settings.recent_projects.first().cloned();
                match last {
                    Some(p) if app.settings.reopen_last_project && p.is_dir() => app.open_project(&p),
                    _ => {
                        if let Ok(cwd) = std::env::current_dir() {
                            app.open_project(&cwd);
                        }
                    }
                }
            }
        }
        app
    }

    // ----- project & files ---------------------------------------------------

    pub fn open_project(&mut self, root: &Path) {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        self.save_workspace();
        self.tabs.clear();
        self.active = None;
        self.project = Some(Project { root: root.clone(), tree: ProjectTree::new(root.clone()) });
        self.settings.add_recent_project(&root);
        let _ = self.settings.save();
        let ws = Workspace::load(&root);
        if let Some(p) = &mut self.project {
            for d in &ws.expanded_dirs {
                p.tree.expanded.insert(d.clone());
            }
            p.tree.expanded.insert(root.clone());
        }
        for f in &ws.open_files {
            if f.path.is_file() {
                self.open_file(&f.path);
                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                    tab.state.move_primary_to(rustpy_core::Position::new(f.caret_line, f.caret_column));
                    tab.pinned = f.pinned;
                }
            }
        }
        if let Some(active) = ws.active_file {
            if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(active.as_path())) {
                self.active = Some(i);
            }
        }
    }

    pub fn open_file(&mut self, path: &Path) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) {
            self.active = Some(i);
            self.focus_editor = true;
            return;
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                let doc = Document::from_bytes(&bytes);
                let state = EditorState::new(doc, Some(path.clone()));
                self.push_tab(state);
            }
            Err(e) => self.set_status(format!("Cannot open {}: {e}", path.display())),
        }
    }

    fn push_tab(&mut self, state: EditorState) {
        let id = egui::Id::new(("editor", self.next_tab_id));
        self.next_tab_id += 1;
        let limit = self.settings.editor.tab_limit.max(1);
        while self.tabs.iter().filter(|t| !t.pinned).count() >= limit {
            if let Some(i) = self.tabs.iter().position(|t| !t.pinned && !t.state.doc.is_modified()) {
                self.tabs.remove(i);
            } else {
                break;
            }
        }
        self.tabs.push(Tab { state, view: EditorView::new(id), pinned: false });
        self.active = Some(self.tabs.len() - 1);
        self.focus_editor = true;
        if let (Some(p), Some(path)) = (&mut self.project, self.tabs.last().and_then(|t| t.state.path.clone())) {
            p.tree.reveal(&path);
        }
    }

    fn save_tab(&mut self, i: usize) -> bool {
        let Some(tab) = self.tabs.get_mut(i) else { return false };
        let Some(path) = tab.state.path.clone() else { return false };
        if self.settings.editor.ensure_newline_at_eof && !tab.state.doc.is_empty() && !tab.state.doc.text().ends_with('\n') {
            let end = tab.state.doc.len();
            let carets = tab.state.carets.clone();
            tab.state.apply(vec![rustpy_text::Edit::insert(end, "\n")], carets, rustpy_text::EditGroup::Separate, Some("Add newline"));
        }
        match std::fs::write(&path, tab.state.doc.to_bytes()) {
            Ok(()) => {
                tab.state.doc.mark_saved();
                self.set_status(format!("Saved {}", path.display()));
                true
            }
            Err(e) => {
                self.set_status(format!("Cannot save {}: {e}", path.display()));
                false
            }
        }
    }

    fn save_all(&mut self) {
        for i in 0..self.tabs.len() {
            if self.tabs[i].state.doc.is_modified() {
                self.save_tab(i);
            }
        }
    }

    fn request_close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if self.tabs[i].state.doc.is_modified() {
            self.dialog = Dialog::ConfirmClose { tab: i, then_exit: false };
        } else {
            self.close_tab(i);
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(i);
        if let Some(p) = tab.state.path {
            self.closed_tabs.push(p);
        }
        self.active = if self.tabs.is_empty() { None } else { Some(i.min(self.tabs.len() - 1).min(self.active.unwrap_or(0).saturating_sub(if self.active.unwrap_or(0) > i { 1 } else { 0 }))) };
        if self.active.is_none() && !self.tabs.is_empty() {
            self.active = Some(0);
        }
        self.focus_editor = true;
    }

    fn save_workspace(&self) {
        let Some(p) = &self.project else { return };
        let ws = Workspace {
            open_files: self
                .tabs
                .iter()
                .filter_map(|t| {
                    let pos = t.state.primary_position();
                    t.state.path.clone().map(|path| OpenFileState { path, caret_line: pos.line, caret_column: pos.column, scroll_line: 0, pinned: t.pinned })
                })
                .collect(),
            active_file: self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()),
            expanded_dirs: p.tree.expanded.iter().cloned().collect(),
            tool_windows: Default::default(),
            interpreter: None,
        };
        if let Err(e) = ws.save(&p.root) {
            log::warn!("cannot save workspace: {e}");
        }
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), 0.0));
    }

    fn edit_options(&self) -> EditOptions {
        let e = &self.settings.editor;
        EditOptions { tab_size: e.tab_size, indent_size: e.indent_size, use_tabs: e.use_tab_character, auto_indent: e.auto_indent, auto_close_brackets: e.auto_close_brackets, auto_close_quotes: e.auto_close_quotes, surround_selection: e.surround_selection_on_typing, smart_home: e.smart_home_end, smart_backspace: e.smart_backspace, camel_humps: e.camel_humps_words, page_lines: 30 }
    }

    fn font_size(&self) -> f32 {
        (self.settings.editor.font_size + self.zoom).clamp(6.0, 60.0)
    }

    // ----- actions -----------------------------------------------------------

    fn handle_action(&mut self, action: Action, ctx: &egui::Context) {
        use Action::*;
        match action {
            Save => {
                if let Some(i) = self.active {
                    self.save_tab(i);
                }
            }
            SaveAll => self.save_all(),
            CloseEditor => {
                if let Some(i) = self.active {
                    self.request_close_tab(i);
                }
            }
            CloseAllEditors => {
                while let Some(i) = self.tabs.iter().position(|t| !t.state.doc.is_modified()) {
                    self.close_tab(i);
                }
                if !self.tabs.is_empty() {
                    self.set_status("Some tabs have unsaved changes");
                }
            }
            CloseOtherEditors => {
                if let Some(a) = self.active {
                    let keep = self.tabs.remove(a);
                    self.tabs.retain(|t| t.state.doc.is_modified());
                    self.tabs.insert(0, keep);
                    self.active = Some(0);
                }
            }
            ReopenClosedTab => {
                if let Some(p) = self.closed_tabs.pop() {
                    self.open_file(&p);
                }
            }
            NewFile => self.dialog = Dialog::NewFile(String::new()),
            NewScratchFile => {
                let mut s = EditorState::from_text("", Language::Python);
                s.language = Language::Python;
                self.push_tab(s);
            }
            Exit => self.exit_requested = true,
            Settings => self.dialog = Dialog::Settings,
            About => self.dialog = Dialog::About,
            Find => {
                self.find.visible = true;
                self.find.replace_mode = false;
                self.find.focus_query = true;
                self.seed_find_query();
            }
            Replace => {
                self.find.visible = true;
                self.find.replace_mode = true;
                self.find.focus_query = true;
                self.seed_find_query();
            }
            FindNext => self.find_step(false),
            FindPrevious => self.find_step(true),
            FindWordAtCaret => {
                self.seed_find_query();
                self.find.visible = true;
                self.find_step(false);
            }
            GoToLine => self.dialog = Dialog::GoToLine(String::new()),
            NextTab => self.cycle_tab(1),
            PreviousTab => self.cycle_tab(-1),
            NextError | PreviousError => {
                let next = action == NextError;
                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                    match tab.state.move_to_error(next) {
                        Some(msg) => self.set_status(msg),
                        None => self.set_status("No errors found"),
                    }
                }
                self.focus_editor = true;
            }
            FileStructure => self.dialog = Dialog::FileStructure { query: String::new(), selected: 0 },
            ToggleStructureView => {
                self.settings.appearance.show_tool_window_bars = true;
                self.left_tool = if self.left_tool == LeftTool::Structure { LeftTool::Project } else { LeftTool::Structure };
            }
            ToggleProjectView => {
                if self.left_tool != LeftTool::Project {
                    self.left_tool = LeftTool::Project;
                    self.settings.appearance.show_tool_window_bars = true;
                } else {
                    let v = &mut self.settings.appearance;
                    v.show_tool_window_bars = !v.show_tool_window_bars;
                }
            }
            ToggleTerminal => self.toggle_bottom(BottomTool::Terminal),
            ToggleRunView => self.toggle_bottom(BottomTool::Run),
            ToggleProblemsView => self.toggle_bottom(BottomTool::Problems),
            ToggleTodoView => self.toggle_bottom(BottomTool::Todo),
            TogglePythonConsole => self.toggle_bottom(BottomTool::PythonConsole),
            HideAllToolWindows => {
                self.bottom = None;
                self.settings.appearance.show_tool_window_bars = false;
            }
            ZoomIn => self.zoom += 1.0,
            ZoomOut => self.zoom -= 1.0,
            ZoomReset => self.zoom = 0.0,
            ToggleLineNumbers => self.settings.editor.show_line_numbers = !self.settings.editor.show_line_numbers,
            ToggleWhitespaces => self.settings.editor.show_whitespaces = !self.settings.editor.show_whitespaces,
            ToggleIndentGuides => self.settings.editor.show_indent_guides = !self.settings.editor.show_indent_guides,
            ToggleSoftWrap => self.settings.editor.soft_wrap = !self.settings.editor.soft_wrap,
            ToggleFullScreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            QuickSwitchScheme => self.toggle_theme(ctx),
            Escape => {
                if self.find.visible {
                    self.find.visible = false;
                    self.focus_editor = true;
                }
            }
            SelectInProjectView => {
                if let Some(path) = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()) {
                    if let Some(p) = &mut self.project {
                        p.tree.reveal(&path);
                    }
                }
            }
            other => {
                let text = other.text().trim_end_matches('…').to_string();
                self.set_status(format!("'{text}' is not implemented yet (see roadmap.md)"));
            }
        }
    }

    fn toggle_theme(&mut self, ctx: &egui::Context) {
        let dark = !self.theme.dark;
        self.theme = if dark { UiTheme::dark() } else { UiTheme::light() };
        self.scheme = if dark { ColorScheme::darcula() } else { ColorScheme::intellij_light() };
        self.settings.appearance.theme = if dark { "Dark" } else { "Light" }.into();
        self.settings.editor.color_scheme = self.scheme.name.clone();
        self.theme.apply(ctx);
        let _ = self.settings.save();
    }

    fn toggle_bottom(&mut self, tool: BottomTool) {
        self.bottom = if self.bottom == Some(tool) { None } else { Some(tool) };
    }

    fn cycle_tab(&mut self, delta: i32) {
        if self.tabs.is_empty() {
            return;
        }
        let n = self.tabs.len() as i32;
        let cur = self.active.unwrap_or(0) as i32;
        self.active = Some(((cur + delta) % n + n) as usize % n as usize);
        self.focus_editor = true;
    }

    fn seed_find_query(&mut self) {
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            let k = tab.state.primary();
            let text = if k.has_selection() { tab.state.doc.slice(k.range()) } else { tab.state.doc.word_range_at(k.head()).map(|r| tab.state.doc.slice(r)).unwrap_or_default() };
            if !text.is_empty() && !text.contains('\n') {
                self.find.query = text;
            }
        }
    }

    fn find_step(&mut self, backwards: bool) {
        let q = self.find.query.clone();
        let cs = self.find.case_sensitive;
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            if !tab.state.find_next(&q, cs, backwards) {
                self.find.message = "No matches".into();
            }
            self.find.matches = tab.state.find_all(&q, cs);
            if !self.find.matches.is_empty() {
                let idx = self.find.matches.iter().position(|m| *m == tab.state.primary().range()).map(|i| i + 1).unwrap_or(0);
                self.find.message = format!("{idx}/{}", self.find.matches.len());
            }
        }
    }

    // ----- UI --------------------------------------------------------------

    fn global_shortcuts(&mut self, ui: &mut egui::Ui) {
        let pressed: Vec<(egui::Key, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        let editor_focused = self.active.and_then(|i| self.tabs.get(i)).map(|t| ui.memory(|m| m.has_focus(t.view.id))).unwrap_or(false);
        for (key, mods) in pressed {
            let chord = KeyChord::new(key, mods);
            let Some(action) = self.keymap.lookup(chord) else { continue };
            if view::is_editor_action(action) && editor_focused {
                continue; // the editor handles it
            }
            if matches!(action, Action::Escape) && !self.find.visible && !matches!(self.dialog, Dialog::None) {
                self.dialog = Dialog::None;
                ui.input_mut(|i| i.consume_key(mods, key));
                continue;
            }
            if view::is_editor_action(action) {
                continue;
            }
            if ui.input_mut(|i| i.consume_key(mods, key)) {
                let ctx = ui.ctx().clone();
                self.handle_action(action, &ctx);
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let mut pending: Vec<Action> = Vec::new();
        let km = self.keymap.clone();
        let item = |ui: &mut egui::Ui, pending: &mut Vec<Action>, a: Action| {
            let shortcut = km.shortcut_text(a);
            let btn = egui::Button::new(a.text()).shortcut_text(shortcut);
            if ui.add(btn).clicked() {
                pending.push(a);
                ui.close();
            }
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                item(ui, &mut pending, Action::NewFile);
                item(ui, &mut pending, Action::NewScratchFile);
                item(ui, &mut pending, Action::OpenProject);
                ui.menu_button("Recent Projects", |ui| {
                    let recents = self.settings.recent_projects.clone();
                    if recents.is_empty() {
                        ui.label("(none)");
                    }
                    for p in recents {
                        if ui.button(p.display().to_string()).clicked() {
                            self.open_project(&p);
                            ui.close();
                        }
                    }
                });
                ui.separator();
                item(ui, &mut pending, Action::Save);
                item(ui, &mut pending, Action::SaveAll);
                ui.separator();
                item(ui, &mut pending, Action::CloseEditor);
                item(ui, &mut pending, Action::CloseAllEditors);
                item(ui, &mut pending, Action::CloseOtherEditors);
                item(ui, &mut pending, Action::ReopenClosedTab);
                ui.separator();
                item(ui, &mut pending, Action::Settings);
                ui.separator();
                item(ui, &mut pending, Action::Exit);
            });
            ui.menu_button("Edit", |ui| {
                for a in [Action::Undo, Action::Redo] {
                    item(ui, &mut pending, a);
                }
                ui.separator();
                for a in [Action::Cut, Action::Copy, Action::Paste, Action::PasteFromHistory, Action::CopyPath] {
                    item(ui, &mut pending, a);
                }
                ui.separator();
                ui.menu_button("Find", |ui| {
                    for a in [Action::Find, Action::Replace, Action::FindNext, Action::FindPrevious, Action::FindWordAtCaret, Action::FindInFiles, Action::ReplaceInFiles, Action::FindUsages] {
                        item(ui, &mut pending, a);
                    }
                });
                for a in [Action::SelectAll, Action::ExtendSelection, Action::ShrinkSelection, Action::AddSelectionForNextOccurrence, Action::SelectAllOccurrences, Action::AddCaretAbove, Action::AddCaretBelow, Action::ToggleColumnSelectionMode] {
                    item(ui, &mut pending, a);
                }
                ui.separator();
                for a in [Action::DuplicateLine, Action::DeleteLine, Action::JoinLines, Action::MoveLineUp, Action::MoveLineDown, Action::ToggleCase, Action::IndentSelection, Action::UnindentSelection] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("View", |ui| {
                ui.menu_button("Tool Windows", |ui| {
                    for a in [Action::ToggleProjectView, Action::ToggleStructureView, Action::ToggleBookmarksView, Action::ToggleTerminal, Action::TogglePythonConsole, Action::TogglePythonPackages, Action::ToggleRunView, Action::ToggleDebugView, Action::ToggleProblemsView, Action::ToggleTodoView, Action::ToggleGitView, Action::ToggleServicesView] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Appearance", |ui| {
                    ui.checkbox(&mut self.settings.appearance.show_tool_window_bars, "Tool Window Bars");
                    ui.checkbox(&mut self.settings.appearance.show_status_bar, "Status Bar");
                    ui.checkbox(&mut self.settings.appearance.show_navigation_bar, "Navigation Bar");
                    ui.separator();
                    for a in [Action::ToggleFullScreen, Action::ToggleDistractionFree, Action::TogglePresentationMode] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Active Editor", |ui| {
                    ui.checkbox(&mut self.settings.editor.show_line_numbers, "Show Line Numbers");
                    ui.checkbox(&mut self.settings.editor.show_whitespaces, "Show Whitespaces");
                    ui.checkbox(&mut self.settings.editor.show_indent_guides, "Show Indent Guides");
                    ui.checkbox(&mut self.settings.editor.show_right_margin, "Show Right Margin");
                    ui.checkbox(&mut self.settings.editor.soft_wrap, "Soft-Wrap");
                });
                for a in [Action::QuickSwitchScheme, Action::RecentFiles, Action::ZoomIn, Action::ZoomOut, Action::ZoomReset, Action::HideAllToolWindows] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Navigate", |ui| {
                for a in [Action::SearchEverywhere, Action::FindAction, Action::GoToClass, Action::GoToFile, Action::GoToSymbol, Action::GoToLine, Action::GoToDeclaration, Action::GoToImplementation, Action::GoToTypeDeclaration, Action::FileStructure, Action::RecentFiles, Action::RecentLocations, Action::NavigateBack, Action::NavigateForward, Action::NextError, Action::PreviousError, Action::NextTab, Action::PreviousTab, Action::SelectInProjectView] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Code", |ui| {
                for a in [Action::CodeCompletion, Action::ParameterInfo, Action::QuickDocumentation, Action::ShowIntentionActions, Action::Generate, Action::SurroundWith, Action::CompleteStatement, Action::CommentLine, Action::ReformatCode, Action::OptimizeImports] {
                    item(ui, &mut pending, a);
                }
                ui.menu_button("Folding", |ui| {
                    for a in [Action::ToggleFold, Action::ExpandRegion, Action::CollapseRegion, Action::ExpandAll, Action::CollapseAll] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Move Statement", |ui| {
                    for a in [Action::MoveStatementUp, Action::MoveStatementDown, Action::MoveLineUp, Action::MoveLineDown] {
                        item(ui, &mut pending, a);
                    }
                });
            });
            ui.menu_button("Refactor", |ui| {
                item(ui, &mut pending, Action::Rename);
            });
            ui.menu_button("Run", |ui| {
                for a in [Action::Run, Action::Debug, Action::RunContext, Action::DebugContext, Action::Stop, Action::EditRunConfigurations, Action::ToggleLineBreakpoint, Action::ViewBreakpoints, Action::StepOver, Action::StepInto, Action::StepOut, Action::Resume, Action::EvaluateExpression] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Tools", |ui| {
                for a in [Action::ToggleTerminal, Action::TogglePythonConsole, Action::TogglePythonPackages] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Git", |ui| {
                for a in [Action::Commit, Action::Push, Action::UpdateProject, Action::VcsPopup, Action::ShowDiff, Action::ToggleGitView] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Window", |ui| {
                for a in [Action::NextTab, Action::PreviousTab, Action::SplitVertically, Action::SplitHorizontally, Action::Unsplit] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Help", |ui| {
                for a in [Action::HelpTopics, Action::KeymapReference, Action::About] {
                    item(ui, &mut pending, a);
                }
            });
        });
        let ctx = ui.ctx().clone();
        let opts = self.edit_options();
        for a in pending {
            if view::is_editor_action(a) {
                if let Some(i) = self.active {
                    view::handle_editor_action(a, &mut self.tabs[i].state, &opts);
                    self.focus_editor = true;
                }
                continue;
            }
            self.handle_action(a, &ctx);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            if let Some((msg, _)) = &self.status {
                ui.label(egui::RichText::new(msg).color(theme.text));
            } else if let Some(p) = &self.project {
                ui.label(egui::RichText::new(p.root.display().to_string()).color(theme.text_dim));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) {
                    let pos = tab.state.primary_position();
                    let sel: usize = tab.state.carets.iter().map(|k| usize::from(k.range().len())).sum();
                    let mut pos_text = pos.to_string();
                    if sel > 0 {
                        pos_text.push_str(&format!(" ({sel} chars)"));
                    }
                    if tab.state.carets.len() > 1 {
                        pos_text.push_str(&format!(" [{} carets]", tab.state.carets.len()));
                    }
                    if ui.add(egui::Label::new(egui::RichText::new(pos_text).color(theme.text)).sense(Sense::click())).on_hover_text("Go to Line:Column (Ctrl+G)").clicked() {
                        self.dialog = Dialog::GoToLine(String::new());
                    }
                    ui.label(egui::RichText::new(tab.state.doc.line_ending().label()).color(theme.text));
                    ui.label(egui::RichText::new(tab.state.doc.encoding().label()).color(theme.text));
                    let indent = if self.settings.editor.use_tab_character { "Tab".to_string() } else { format!("{} spaces", self.settings.editor.indent_size) };
                    ui.label(egui::RichText::new(indent).color(theme.text));
                    ui.label(egui::RichText::new(tab.state.language.display_name()).color(theme.text_dim));
                    if tab.state.overwrite_mode {
                        ui.label(egui::RichText::new("OVR").color(theme.warning));
                    }
                }
                ui.label(egui::RichText::new("No interpreter").color(theme.text_dim)).on_hover_text("Python interpreter (not configured yet)");
            });
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let bar_h = 30.0;
        let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::hover());
        ui.painter().rect_filled(bar_rect, 0.0, theme.tab_bar_bg);
        ui.painter().line_segment([bar_rect.left_bottom(), bar_rect.right_bottom()], Stroke::new(1.0, theme.border));
        let mut x = bar_rect.left();
        let mut to_close = None;
        let mut to_activate = None;
        let font = egui::FontId::proportional(13.0);
        for (i, tab) in self.tabs.iter().enumerate() {
            let title = tab.state.title();
            let modified = tab.state.doc.is_modified();
            let label = if modified && self.settings.editor.mark_modified_tabs_with_asterisk { format!("*{title}") } else { title };
            let text_w = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), theme.text)).size().x;
            let w = text_w + 40.0 + if tab.pinned { 12.0 } else { 0.0 };
            let rect = Rect::from_min_size(Pos2::new(x, bar_rect.top()), Vec2::new(w, bar_h));
            let resp = ui.interact(rect, ui.id().with(("tab", i)), Sense::click());
            let active = self.active == Some(i);
            let bg = if active { theme.tab_active_bg } else if resp.hovered() { theme.tab_hover_bg } else { theme.tab_bar_bg };
            ui.painter().rect_filled(rect, 0.0, bg);
            if active {
                ui.painter().rect_filled(Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), 0.0, theme.tab_underline);
            }
            let color = if modified { theme.modified } else { theme.text };
            ui.painter().text(Pos2::new(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, &label, font.clone(), color);
            // Close button.
            let close_rect = Rect::from_center_size(Pos2::new(rect.right() - 14.0, rect.center().y), Vec2::splat(14.0));
            let close_resp = ui.interact(close_rect, ui.id().with(("tab_close", i)), Sense::click());
            if close_resp.hovered() {
                ui.painter().rect_filled(close_rect, 3.0, theme.hover_bg);
            }
            if active || resp.hovered() || close_resp.hovered() {
                ui.painter().text(close_rect.center(), Align2::CENTER_CENTER, "×", egui::FontId::proportional(15.0), theme.text_dim);
            }
            if close_resp.clicked() || resp.middle_clicked() {
                to_close = Some(i);
            } else if resp.clicked() {
                to_activate = Some(i);
            }
            if let Some(p) = &tab.state.path {
                resp.on_hover_text(p.display().to_string());
            }
            ui.painter().line_segment([rect.right_top(), rect.right_bottom()], Stroke::new(1.0, theme.border));
            x += w;
        }
        if let Some(i) = to_activate {
            self.active = Some(i);
            self.focus_editor = true;
        }
        if let Some(i) = to_close {
            self.request_close_tab(i);
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui) {
        let mut do_find: Option<bool> = None;
        let mut close = false;
        let theme = self.theme.clone();
        egui::Frame::new().fill(theme.panel_bg).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(egui::TextEdit::singleline(&mut self.find.query).desired_width(280.0).hint_text("Search"));
                if self.find.focus_query {
                    resp.request_focus();
                    self.find.focus_query = false;
                }
                if resp.changed() {
                    do_find = Some(false);
                    self.find.message.clear();
                }
                let enter = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter {
                    do_find = Some(ui.input(|i| i.modifiers.shift));
                }
                if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                if ui.checkbox(&mut self.find.case_sensitive, "Match Case").changed() {
                    do_find = Some(false);
                }
                if ui.button("↑").on_hover_text("Previous Occurrence (Shift+F3)").clicked() {
                    do_find = Some(true);
                }
                if ui.button("↓").on_hover_text("Next Occurrence (F3)").clicked() {
                    do_find = Some(false);
                }
                ui.label(egui::RichText::new(&self.find.message).color(if self.find.message == "No matches" { theme.error } else { theme.text_dim }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("×").clicked() {
                        close = true;
                    }
                    if ui.selectable_label(self.find.replace_mode, "Replace").clicked() {
                        self.find.replace_mode = !self.find.replace_mode;
                    }
                });
            });
            if self.find.replace_mode {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.find.replacement).desired_width(280.0).hint_text("Replace"));
                    let q = self.find.query.clone();
                    let r = self.find.replacement.clone();
                    let cs = self.find.case_sensitive;
                    if ui.button("Replace").clicked() {
                        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                            tab.state.replace_current(&q, &r, cs);
                            do_find = Some(false);
                        }
                    }
                    if ui.button("Replace All").clicked() {
                        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                            let n = tab.state.replace_all(&q, &r, cs);
                            self.find.message = format!("{n} replaced");
                            self.find.matches.clear();
                        }
                    }
                    if ui.button("Exclude").clicked() {
                        do_find = Some(false);
                    }
                });
            }
        });
        if let Some(backwards) = do_find {
            self.find_step(backwards);
        }
        if close {
            self.find.visible = false;
            self.find.matches.clear();
            self.focus_editor = true;
        }
    }

    fn editor_area(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        if self.tabs.is_empty() {
            let rect = ui.available_rect_before_wrap();
            ui.painter().rect_filled(rect, 0.0, rgb(self.scheme.editor.background));
            let c = rect.center();
            let dim = theme.text_dim;
            let lines = [("Search Everywhere", "Shift Shift"), ("Go to File", "Ctrl+Shift+N"), ("Recent Files", "Ctrl+E"), ("Navigation Bar", "Alt+Home"), ("Drop files here to open them", "")];
            for (i, (a, b)) in lines.iter().enumerate() {
                let y = c.y - 40.0 + i as f32 * 24.0;
                ui.painter().text(Pos2::new(c.x - 10.0, y), Align2::RIGHT_CENTER, a, egui::FontId::proportional(14.0), dim);
                ui.painter().text(Pos2::new(c.x + 10.0, y), Align2::LEFT_CENTER, b, egui::FontId::proportional(14.0), theme.text);
            }
            return;
        }
        self.tab_bar(ui);
        if self.find.visible {
            self.find_bar(ui);
        }
        let Some(i) = self.active else { return };
        if self.settings.editor.show_breadcrumbs && self.tabs[i].state.language == Language::Python {
            let crumbs = self.tabs[i].state.breadcrumbs();
            let file = self.tabs[i].state.title();
            let mut jump: Option<rustpy_core::TextRange> = None;
            egui::Panel::bottom("breadcrumbs").show_separator_line(false).frame(egui::Frame::new().fill(theme.panel_bg).inner_margin(egui::Margin::symmetric(8, 2))).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(egui::RichText::new(file).color(theme.text_dim).size(12.0));
                    for (name, range) in &crumbs {
                        ui.label(egui::RichText::new("›").color(theme.text_dim).size(12.0));
                        if ui.add(egui::Label::new(egui::RichText::new(name).color(theme.text).size(12.0)).sense(Sense::click())).clicked() {
                            jump = Some(*range);
                        }
                    }
                });
            });
            if let Some(r) = jump {
                self.tabs[i].state.reveal_offset(r.start());
                self.tabs[i].state.set_carets(vec![crate::editor::Caret::at(r.start())]);
                self.focus_editor = true;
            }
        }
        let opts = self.edit_options();
        let font_size = self.font_size();
        let keymap = self.keymap.clone();
        let request_focus = std::mem::take(&mut self.focus_editor) && !self.find.visible;
        let events;
        {
            let scheme = &self.scheme;
            let settings = &self.settings.editor;
            let search_highlights = if self.find.visible { self.find.matches.clone() } else { Vec::new() };
            let tab = &mut self.tabs[i];
            let cfg = ViewConfig { scheme, theme: &theme, settings, opts: &opts, keymap: &keymap, font_size, search_highlights: &search_highlights, request_focus };
            events = view::show(ui, &mut tab.state, &mut tab.view, &cfg);
        }
        let ctx = ui.ctx().clone();
        for ev in events {
            match ev {
                ViewEvent::Action(a) => self.handle_action(a, &ctx),
                ViewEvent::Zoom(d) => self.zoom += d,
            }
        }
    }

    /// Structure tool window: outline of the active file.
    fn structure_view(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let Some(i) = self.active else {
            ui.label(egui::RichText::new("Nothing to show").color(theme.text_dim));
            return;
        };
        let items = self.tabs[i].state.structure();
        let caret = self.tabs[i].state.primary().head();
        let current = items.iter().enumerate().filter(|(_, it)| it.range.contains(caret)).max_by_key(|(_, it)| it.depth).map(|(idx, _)| idx);
        let mut jump = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("structure_view").show(ui, |ui| {
            for (idx, it) in items.iter().enumerate() {
                let row = ui.horizontal(|ui| {
                    ui.add_space(12.0 * it.depth as f32);
                    let (badge, color) = structure_badge(it.kind);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    ui.painter().rect_filled(r, 7.0, color);
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, badge, egui::FontId::proportional(9.0), Color32::WHITE);
                    let text = egui::RichText::new(format!("{}{}", it.name, it.detail)).color(if Some(idx) == current { theme.accent } else { theme.text });
                    ui.add(egui::Label::new(text).sense(Sense::click()).truncate())
                });
                if row.inner.clicked() {
                    jump = Some(it.name_range);
                }
            }
        });
        if let Some(r) = jump {
            let tab = &mut self.tabs[i];
            tab.state.reveal_offset(r.start());
            tab.state.set_carets(vec![crate::editor::Caret::new(r.start(), r.end())]);
            self.focus_editor = true;
        }
    }

    fn bottom_panel(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self.bottom else { return };
        let theme = self.theme.clone();
        ui.horizontal(|ui| {
            for tool in [BottomTool::Terminal, BottomTool::PythonConsole, BottomTool::Run, BottomTool::Problems, BottomTool::Todo] {
                if ui.selectable_label(current == tool, tool.title()).clicked() {
                    self.bottom = Some(tool);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("—").on_hover_text("Hide (Shift+Escape)").clicked() {
                    self.bottom = None;
                }
            });
        });
        ui.separator();
        ui.label(egui::RichText::new(format!("{} tool window — coming soon (roadmap §6)", current.title())).color(theme.text_dim));
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        match dialog {
            Dialog::None => {}
            Dialog::GoToLine(mut text) => {
                let mut open = true;
                let mut go = false;
                let mut cancel = false;
                egui::Window::new("Go to Line:Column").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label("[Line] [:column]");
                    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(200.0));
                    r.request_focus();
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        go = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
                if cancel {
                    open = false;
                }
                if go {
                    let mut parts = text.split(':');
                    let line = parts.next().and_then(|s| s.trim().parse::<usize>().ok());
                    let col = parts.next().and_then(|s| s.trim().parse::<usize>().ok());
                    if let (Some(line), Some(tab)) = (line, self.active.and_then(|i| self.tabs.get_mut(i))) {
                        tab.state.go_to_line(line, col);
                    }
                    self.focus_editor = true;
                } else if open {
                    self.dialog = Dialog::GoToLine(text);
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::FileStructure { mut query, mut selected } => {
                let Some(i) = self.active else { return };
                let items = self.tabs[i].state.structure();
                let q = query.to_lowercase();
                let filtered: Vec<usize> = items.iter().enumerate().filter(|(_, it)| q.is_empty() || it.name.to_lowercase().contains(&q)).map(|(idx, _)| idx).collect();
                let mut open = true;
                let mut jump: Option<rustpy_core::TextRange> = None;
                let mut close = false;
                let theme = self.theme.clone();
                egui::Window::new("File Structure").collapsible(false).resizable(true).default_size([420.0, 480.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut query).hint_text("Type to filter").desired_width(f32::INFINITY));
                    r.request_focus();
                    if r.changed() {
                        selected = 0;
                    }
                    let (up, down, enter, esc) = ui.input(|inp| (inp.key_pressed(egui::Key::ArrowUp), inp.key_pressed(egui::Key::ArrowDown), inp.key_pressed(egui::Key::Enter), inp.key_pressed(egui::Key::Escape)));
                    if down && selected + 1 < filtered.len() {
                        selected += 1;
                    }
                    if up && selected > 0 {
                        selected -= 1;
                    }
                    if esc {
                        close = true;
                    }
                    if enter {
                        if let Some(&idx) = filtered.get(selected) {
                            jump = Some(items[idx].name_range);
                        }
                    }
                    ui.separator();
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        for (pos, &idx) in filtered.iter().enumerate() {
                            let it = &items[idx];
                            let (badge, color) = structure_badge(it.kind);
                            let row = ui.horizontal(|ui| {
                                ui.add_space(12.0 * it.depth as f32);
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                ui.painter().rect_filled(r, 7.0, color);
                                ui.painter().text(r.center(), Align2::CENTER_CENTER, badge, egui::FontId::proportional(9.0), Color32::WHITE);
                                let sel = pos == selected;
                                let resp = ui.selectable_label(sel, egui::RichText::new(format!("{}{}", it.name, it.detail)).color(theme.text));
                                if sel {
                                    resp.scroll_to_me(None);
                                }
                                resp
                            });
                            if row.inner.clicked() {
                                jump = Some(it.name_range);
                            }
                        }
                    });
                });
                if let Some(r) = jump {
                    let tab = &mut self.tabs[i];
                    tab.state.reveal_offset(r.start());
                    tab.state.set_carets(vec![crate::editor::Caret::new(r.start(), r.end())]);
                    self.focus_editor = true;
                } else if open && !close {
                    self.dialog = Dialog::FileStructure { query, selected };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::ConfirmClose { tab, then_exit } => {
                let title = self.tabs.get(tab).map(|t| t.state.title()).unwrap_or_default();
                let mut decision: Option<&str> = None;
                egui::Window::new("Unsaved Changes").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
                    ui.label(format!("Save changes to {title}?"));
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            decision = Some("save");
                        }
                        if ui.button("Don't Save").clicked() {
                            decision = Some("discard");
                        }
                        if ui.button("Cancel").clicked() {
                            decision = Some("cancel");
                        }
                    });
                });
                match decision {
                    Some("save") => {
                        if self.save_tab(tab) {
                            self.close_tab(tab);
                        }
                        if then_exit {
                            self.exit_requested = true;
                        }
                    }
                    Some("discard") => {
                        if let Some(t) = self.tabs.get_mut(tab) {
                            t.state.doc.mark_saved();
                        }
                        self.close_tab(tab);
                        if then_exit {
                            self.exit_requested = true;
                        }
                    }
                    Some(_) => {}
                    None => self.dialog = Dialog::ConfirmClose { tab, then_exit },
                }
            }
            Dialog::NewFile(mut name) => {
                let mut open = true;
                let mut create = false;
                let mut cancel = false;
                egui::Window::new("New File").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label("Name (relative to the selected directory):");
                    let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(300.0).hint_text("main.py"));
                    r.request_focus();
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        create = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() {
                            create = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
                if cancel {
                    open = false;
                }
                if create && !name.trim().is_empty() {
                    let dir = self.project.as_ref().map(|p| p.tree.selected.clone().filter(|s| s.is_dir()).unwrap_or_else(|| p.root.clone())).unwrap_or_else(|| PathBuf::from("."));
                    let path = dir.join(name.trim());
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if !path.exists() {
                        if let Err(e) = std::fs::write(&path, "") {
                            self.set_status(format!("Cannot create file: {e}"));
                        }
                    }
                    if let Some(p) = &mut self.project {
                        p.tree.invalidate_all();
                    }
                    self.open_file(&path);
                } else if open && !create {
                    self.dialog = Dialog::NewFile(name);
                }
            }
            Dialog::About => {
                let mut open = true;
                egui::Window::new("About RustPy").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.heading("RustPy");
                    ui.label(format!("Version {} — a PyCharm-style Python IDE written in Rust", env!("CARGO_PKG_VERSION")));
                    ui.label("Built with egui. Fonts: rustphp Mono (OFL).");
                    ui.label("Progress is tracked in roadmap.md.");
                });
                if open {
                    self.dialog = Dialog::About;
                }
            }
            Dialog::Settings => {
                let mut open = true;
                let mut changed = false;
                egui::Window::new("Settings").collapsible(false).default_size([520.0, 420.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.heading("Editor › General");
                    egui::Grid::new("settings_grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                        let e = &mut self.settings.editor;
                        ui.label("Font size");
                        changed |= ui.add(egui::Slider::new(&mut e.font_size, 8.0..=32.0)).changed();
                        ui.end_row();
                        ui.label("Line spacing");
                        changed |= ui.add(egui::Slider::new(&mut e.line_spacing, 1.0..=2.0)).changed();
                        ui.end_row();
                        ui.label("Tab size");
                        changed |= ui.add(egui::Slider::new(&mut e.tab_size, 1..=8)).changed();
                        ui.end_row();
                        ui.label("Indent size");
                        changed |= ui.add(egui::Slider::new(&mut e.indent_size, 1..=8)).changed();
                        ui.end_row();
                        ui.label("Use tab character");
                        changed |= ui.checkbox(&mut e.use_tab_character, "").changed();
                        ui.end_row();
                        ui.label("Right margin (columns)");
                        changed |= ui.add(egui::Slider::new(&mut e.right_margin, 40..=200)).changed();
                        ui.end_row();
                        for (label, flag) in [("Show line numbers", &mut e.show_line_numbers), ("Show whitespaces", &mut e.show_whitespaces), ("Show indent guides", &mut e.show_indent_guides), ("Highlight current line", &mut e.highlight_current_line), ("Caret blinking", &mut e.caret_blinking), ("Highlight matching brace", &mut e.highlight_matching_brace), ("Auto-indent", &mut e.auto_indent), ("Insert pair brackets", &mut e.auto_close_brackets), ("Insert pair quotes", &mut e.auto_close_quotes), ("Surround selection on typing quote or brace", &mut e.surround_selection_on_typing), ("Smart Home/End", &mut e.smart_home_end), ("Smart backspace", &mut e.smart_backspace), ("Camel humps words", &mut e.camel_humps_words), ("Ensure line feed at file end on save", &mut e.ensure_newline_at_eof), ("Scroll beyond end", &mut e.scroll_beyond_end)] {
                            ui.label(label);
                            changed |= ui.checkbox(flag, "").changed();
                            ui.end_row();
                        }
                    });
                    ui.separator();
                    ui.heading("Appearance");
                    ui.horizontal(|ui| {
                        ui.label("Theme");
                        let dark = self.theme.dark;
                        if ui.selectable_label(dark, "Dark (Darcula)").clicked() && !dark {
                            self.toggle_theme(ctx);
                        }
                        if ui.selectable_label(!dark, "IntelliJ Light").clicked() && dark {
                            self.toggle_theme(ctx);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Keymap");
                        ui.label(&self.keymap.name);
                    });
                });
                if changed {
                    let _ = self.settings.save();
                }
                if open {
                    self.dialog = Dialog::Settings;
                } else {
                    self.focus_editor = true;
                }
            }
        }
    }
}

impl eframe::App for IdeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            if let Some(i) = self.tabs.iter().position(|t| t.state.doc.is_modified()) {
                if !self.exit_requested {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.dialog = Dialog::ConfirmClose { tab: i, then_exit: true };
                }
            }
        }
        // Apply the theme once per frame start (cheap) so toggles take effect.
        static THEME_APPLIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !THEME_APPLIED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            self.theme.apply(&ctx);
        }
        // Dropped files open as tabs.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for p in dropped {
            if p.is_dir() {
                self.open_project(&p);
            } else {
                self.open_file(&p);
            }
        }
        if let Some((_, t)) = &mut self.status {
            *t += ctx.input(|i| i.stable_dt) as f64;
            if *t > 8.0 {
                self.status = None;
            }
        }

        self.global_shortcuts(ui);

        egui::Panel::top("menu_bar").show(ui, |ui| self.menu_bar(ui));
        if self.settings.appearance.show_status_bar {
            egui::Panel::bottom("status_bar").show(ui, |ui| self.status_bar(ui));
        }
        if self.settings.appearance.show_tool_window_bars && self.project.is_some() {
            let theme = self.theme.clone();
            egui::Panel::left("project_panel").resizable(true).default_size(260.0).min_size(140.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.left_tool == LeftTool::Project, egui::RichText::new("Project").strong()).clicked() {
                        self.left_tool = LeftTool::Project;
                    }
                    if ui.selectable_label(self.left_tool == LeftTool::Structure, egui::RichText::new("Structure").strong()).clicked() {
                        self.left_tool = LeftTool::Structure;
                    }
                    if self.left_tool == LeftTool::Structure {
                        return;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("⟳").on_hover_text("Refresh").clicked() {
                            if let Some(p) = &mut self.project {
                                p.tree.invalidate_all();
                            }
                        }
                        if ui.small_button("⇤").on_hover_text("Select Opened File").clicked() {
                            let ctx2 = ui.ctx().clone();
                            self.handle_action(Action::SelectInProjectView, &ctx2);
                        }
                    });
                });
                ui.separator();
                if self.left_tool == LeftTool::Structure {
                    self.structure_view(ui);
                    return;
                }
                let mut action = None;
                if let Some(p) = &mut self.project {
                    action = p.tree.ui(ui, &theme);
                }
                match action {
                    Some(TreeAction::OpenFile(path)) => self.open_file(&path),
                    Some(TreeAction::SelectDir(_)) | None => {}
                }
            });
        }
        if self.bottom.is_some() {
            egui::Panel::bottom("bottom_tools").resizable(true).default_size(220.0).min_size(80.0).show(ui, |ui| self.bottom_panel(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(rgb(self.scheme.editor.background))).show(ui, |ui| self.editor_area(ui));
        self.dialogs(&ctx);
        self.frame_count += 1;
        if let Some(path) = self.screenshot_path.clone() {
            ctx.request_repaint();
            if self.frame_count == 12 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(img) = shot {
                let [w, h] = img.size;
                let buf: Vec<u8> = img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255u8]).collect();
                match image::RgbaImage::from_raw(w as u32, h as u32, buf) {
                    Some(rgba) => {
                        if let Err(e) = rgba.save(&path) {
                            log::error!("cannot save screenshot: {e}");
                        } else {
                            log::info!("screenshot saved to {}", path.display());
                        }
                    }
                    None => log::error!("screenshot buffer size mismatch"),
                }
                self.exit_requested = true;
            }
            if self.frame_count > 240 {
                log::error!("screenshot timed out");
                self.exit_requested = true;
            }
        }
        if self.exit_requested {
            self.save_workspace();
            let _ = self.settings.save();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.save_workspace();
        let _ = self.settings.save();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_workspace();
        let _ = self.settings.save();
    }
}

fn structure_badge(kind: crate::editor::syntax_support::StructureKind) -> (&'static str, Color32) {
    use crate::editor::syntax_support::StructureKind as K;
    match kind {
        K::Class => ("C", Color32::from_rgb(0x4A, 0x88, 0xC7)),
        K::Function => ("f", Color32::from_rgb(0x59, 0xA8, 0x69)),
        K::Method => ("m", Color32::from_rgb(0x59, 0xA8, 0x69)),
        K::Variable => ("v", Color32::from_rgb(0xB0, 0x8A, 0x2E)),
        K::Import => ("i", Color32::from_rgb(0x80, 0x80, 0x80)),
    }
}
