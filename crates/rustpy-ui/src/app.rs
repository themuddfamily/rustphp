//! The IDE application: window layout, menus, tabs, tool windows, dialogs.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use rustpy_core::{TextRange, TextSize};
use rustpy_run::{Interpreter, RunConfig, RunConfigKind, RunConfigStore, RunSession};
use rustpy_semantic::features::{self, CompletionItem, CompletionKind, HoverInfo, SignatureHelp};
use rustpy_semantic::inspections::{self, InspectionOptions, QuickFix};
use rustpy_semantic::refactor::{self, Refactoring};
use rustpy_syntax::ast::AstNode;
use rustpy_semantic::usages::{self, Usage};
use rustpy_semantic::Analysis;

mod console_exec;
mod editor_actions;
mod local_history;
#[cfg(test)]
mod menu_tests;
mod navigation;
mod project_dialogs;
mod project_open;
mod project_setup;
mod refactor_ui;
mod settings_ui;
mod signature_ui;
mod structural_ui;
mod tasks_ui;
mod textmate_bundles;

use local_history::{DiffDialog, LocalHistoryState, MarkdownMode};
use project_dialogs::{CloneState, FileBrowser, NewProjectState};

use crate::debug_panel::{DebugEvent, DebugPanel};
use crate::hierarchy_panel::{HierarchyEvent, HierarchyKind, HierarchyPanel};
use crate::packages_panel::{PackagesEvent, PackagesPanel};
use crate::coverage_panel::{CoverageEvent, CoveragePanel};
use crate::db_panel::{DbEvent, DbPanel};
use crate::diagram_panel::{DiagramClass, DiagramEvent, DiagramPanel};
use crate::http_panel::{HttpEvent, HttpPanel};
use crate::profiler_panel::{ProfilerEvent, ProfilerPanel};
use crate::services_panel::{ProcessRow, ServicesEvent, ServicesInput, ServicesPanel};
use rustpy_semantic::hierarchy;
use crate::test_panel::{TestPanel, TestPanelEvent};
use crate::git_panel::{GitEvent, GitPanel};
use rustpy_debug::{Breakpoint, DebugSession};
use rustpy_templates::{self as templates, ExpandContext, LiveTemplate, TemplateContext};
use crate::search_ui::{EverywhereTab, FindInFiles, NavEvent, SearchEverywhere};
use crate::run_panel::{RunPanel, RunPanelEvent};
use crate::terminal_panel::TerminalPanel;
use rustpy_vcs::GitRepo;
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
    /// Editor group (0 = left/top, 1 = right/bottom) when the editor is split.
    pub group: u8,
    /// Preview tab (single-click in the project view): replaced by the next preview.
    pub preview: bool,
    /// Non-text viewer: decoded image bytes (texture created lazily) and its texture.
    pub image: Option<ImageTab>,
    /// Jupyter notebook editor (the document holds the `.ipynb` JSON).
    pub notebook: Option<Box<crate::notebook_view::NotebookTab>>,
}

pub struct ImageTab {
    pub rgba: Vec<u8>,
    pub size: [usize; 2],
    pub texture: Option<egui::TextureHandle>,
    pub zoom: f32,
    pub checkerboard: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SplitDir {
    /// Groups side by side ("Split Right").
    Horizontal,
    /// Groups stacked ("Split Down").
    Vertical,
}

pub struct Project {
    pub root: PathBuf,
    pub tree: ProjectTree,
    pub analysis: Arc<Analysis>,
    pub run_configs: RunConfigStore,
    pub interpreters: Vec<Interpreter>,
    pub interpreter: Option<Interpreter>,
    interpreter_rx: Option<crossbeam_channel::Receiver<Vec<Interpreter>>>,
    pub git: Option<GitRepo>,
    /// Last VCS status refresh time and the branch name shown in the status bar.
    pub git_refreshed: f64,
    pub git_branch: Option<String>,
}

/// Code completion popup state.
#[derive(Default)]
struct CompletionPopup {
    visible: bool,
    items: Vec<CompletionItem>,
    /// Parallel to `items`: auto-import `(module, name)` for second-press items.
    imports: Vec<Option<(String, String)>>,
    selected: usize,
    /// Start offset of the identifier being completed.
    prefix_start: TextSize,
    doc_version: u64,
    /// Caret when the lookup was (re)computed: moving it without typing closes the lookup.
    caret: TextSize,
    explicit: bool,
    /// Where the lookup was drawn last frame (a click in it must not close it).
    rect: Option<Rect>,
}

/// `(path, document version, per-line annotations)` for the Annotate gutter.
type BlameCache = (PathBuf, u64, Vec<(String, u8, String)>);

/// Active live-template editing session (tab stops).
struct TemplateSession {
    tab_id: egui::Id,
    /// Variables in tab order with every occurrence range (absolute).
    vars: Vec<(String, Vec<TextRange>)>,
    idx: usize,
    end: TextSize,
    version: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceKind {
    Surround,
    LiveTemplate,
    PasteHistory,
    CopyPath,
    Bookmarks,
    Generate,
    /// Choose the expression to extract.
    Extract(ExtractKind),
    /// Replace this occurrence only / all occurrences of the expression at the range.
    ExtractOccurrences(ExtractKind, TextRange),
    RefactorThis,
    /// Choose among several declarations / implementations.
    Locations,
    /// Show Usages, Go to Test, Go to Type Declaration (rows in `navigation::NavState`).
    Nav,
    QuickList,
    SwitchTask,
    LoadContext,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MemberRefactoring {
    PullUp,
    PushDown,
    ExtractSuperclass,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ExtractKind {
    Variable,
    Constant,
    Field,
    Parameter,
}

impl ChoiceKind {
    fn centered(self) -> bool {
        matches!(self, ChoiceKind::Bookmarks | ChoiceKind::PasteHistory | ChoiceKind::SwitchTask | ChoiceKind::LoadContext | ChoiceKind::QuickList)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Bookmark {
    path: PathBuf,
    /// 1-based line.
    line: usize,
    mnemonic: Option<char>,
    description: String,
}

/// Generic list popup at the caret (Surround With, Insert Live Template).
#[derive(Clone)]
struct ChoicePopup {
    kind: ChoiceKind,
    title: String,
    /// `(key, description)` rows.
    items: Vec<(String, String)>,
    selected: usize,
}

/// Hover documentation state.
#[derive(Default)]
struct HoverState {
    offset: Option<TextSize>,
    since: f64,
    info: Option<HoverInfo>,
    /// Document version the hover was computed for (edits invalidate it).
    version: u64,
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
    Debug,
    Tests,
    Packages,
    Hierarchy,
    Services,
    Coverage,
    Profiler,
    HttpClient,
    Database,
    Diagram,
    Endpoints,
    Problems,
    Todo,
    PythonConsole,
    Git,
    Find,
}

impl BottomTool {
    fn title(self) -> &'static str {
        match self {
            BottomTool::Terminal => "Terminal",
            BottomTool::Run => "Run",
            BottomTool::Problems => "Problems",
            BottomTool::Todo => "TODO",
            BottomTool::PythonConsole => "Python Console",
            BottomTool::Git => "Git",
            BottomTool::Find => "Find",
            BottomTool::Debug => "Debug",
            BottomTool::Tests => "Tests",
            BottomTool::Packages => "Python Packages",
            BottomTool::Hierarchy => "Hierarchy",
            BottomTool::Services => "Services",
            BottomTool::Coverage => "Coverage",
            BottomTool::Profiler => "Profiler",
            BottomTool::HttpClient => "HTTP Client",
            BottomTool::Database => "Database",
            BottomTool::Diagram => "Diagram",
            BottomTool::Endpoints => "Endpoints",
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum LeftTool {
    Project,
    Structure,
    Bookmarks,
}

enum Dialog {
    None,
    GoToLine(String),
    FileStructure { query: String, selected: usize },
    Rename { name: String, error: Option<String> },
    EvaluateExpression(String),
    Breakpoints,
    QuickDefinition { title: String, path: PathBuf, line: usize, text: String },
    ExtractMethod { range: TextRange, name: String, error: Option<String> },
    ChangeSignature(Box<signature_ui::ChangeSignatureState>),
    /// Safe Delete found usages: "Delete Anyway" or cancel.
    SafeDelete(Box<refactor_ui::SafeDeleteState>),
    /// Deleting a module other files import (Project view).
    DeleteModule(Box<refactor_ui::DeleteModuleState>),
    BookmarkDescription { index: usize, text: String },
    RunConfigurations,
    InterpreterPicker,
    Branches,
    ConfirmClose { tab: usize, then_exit: bool },
    NewFile(String),
    /// New file with a template kind in a directory.
    NewFileKind { dir: PathBuf, kind: &'static str, name: String },
    RenamePath { path: PathBuf, name: String },
    ConfirmDelete(PathBuf),
    KeymapReference,
    HelpTopics,
    ExternalChange(PathBuf),
    TrustProject(PathBuf),
    /// Member chooser for Pull Up / Push Down / Extract Superclass.
    Members { kind: MemberRefactoring, class_offset: TextSize, members: Vec<(String, bool)>, bases: Vec<String>, target: String, new_name: String, error: Option<String> },
    MoveSymbolPick(Box<FileBrowser>),
    /// Very large clipboard paste awaiting confirmation.
    ConfirmPaste(String),
    OpenTask(Box<tasks_ui::OpenTaskState>),
    /// File › Manage IDE Settings: 0 = export, 1 = import, 2 = restore defaults.
    ManageSettings { mode: u8, path: String, result: Option<Result<String, String>> },
    SaveContext(String),
    /// SciView data table.
    DataView { title: String, columns: Vec<String>, rows: Vec<Vec<String>>, total: usize, offset: usize, filter: String },
    RemoteInterpreter { kind: String, target: String, python: String, error: Option<String> },
    RenameModule { path: PathBuf, name: String },
    ManageTask(String),
    CheckRegex { pattern: String, flags: String, sample: String, result: Option<rustpy_regex::MatchResult>, error: Option<String>, rx: Option<crossbeam_channel::Receiver<anyhow::Result<rustpy_regex::MatchResult>>> },
    Macros { selected: usize, new_name: String },
    Structural(Box<structural_ui::StructuralState>),
    TipOfTheDay(usize),
    About,
    Settings,
    OpenPath(Box<FileBrowser>),
    NewProject(Box<NewProjectState>),
    CloneRepo(Box<CloneState>),
    /// "This Window / New Window" or "discard unsaved changes" before a project opens.
    OpenProject(Box<project_open::OpenProjectState>),
    /// A message with OK; `then` is the dialog it interrupted.
    Notice { title: String, text: String, then: Option<Box<Dialog>> },
    /// Quick Switch Scheme (Ctrl+`): theme and editor color scheme.
    QuickSwitch(Box<settings_ui::QuickSwitchState>),
    LocalHistory(Box<LocalHistoryState>),
    /// Local History of a folder, including deleted files.
    FolderHistory(Box<local_history::FolderHistoryState>),
    Diff(Box<DiffDialog>),
    ResolveConflict { path: PathBuf, ours: String, theirs: String, base: String, diff: crate::diff_view::SideBySide },
    CompareBranch { branch: String, diffs: Vec<rustpy_vcs::FileDiff>, selected: usize },
    CompareFilePick(Box<FileBrowser>),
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
    completion: CompletionPopup,
    hover: HoverState,
    quick_doc: Option<HoverInfo>,
    run_panel: RunPanel,
    terminal_panel: TerminalPanel,
    git_panel: GitPanel,
    py_console: crate::console_panel::PythonConsole,
    find_in_files: FindInFiles,
    everywhere: SearchEverywhere,
    last_shift_press: f64,
    /// Alt+Enter popup: fixes for the caret position.
    intentions: Option<(Vec<QuickFix>, usize)>,
    /// Editor (view id), document version and caret the open intentions were computed for.
    intentions_at: Option<(egui::Id, u64, TextSize)>,
    /// Ctrl+P parameter info popup.
    param_info: Option<SignatureHelp>,
    param_info_auto: bool,
    /// Find Usages results shown in the Find tool window.
    usages: Vec<Usage>,
    usages_title: String,
    /// Line breakpoints per file (1-based lines).
    breakpoints: std::collections::HashMap<PathBuf, std::collections::BTreeSet<usize>>,
    debug: Option<DebugSession>,
    debug_panel: DebugPanel,
    test_panel: TestPanel,
    packages_panel: PackagesPanel,
    hierarchy_panel: HierarchyPanel,
    services_panel: ServicesPanel,
    coverage_panel: CoveragePanel,
    profiler_panel: ProfilerPanel,
    http_panel: HttpPanel,
    db_panel: DbPanel,
    diagram_panel: DiagramPanel,
    split: Option<SplitDir>,
    settings_ui: settings_ui::SettingsUi,
    shortcuts_applied: bool,
    /// Remembered active tab (view id) per editor group.
    group_active: [Option<egui::Id>; 2],
    /// `(path, 1-based line)` of the current execution point.
    exec_point: Option<(PathBuf, usize)>,
    debug_was_stopped: bool,
    templates: Vec<LiveTemplate>,
    template_session: Option<TemplateSession>,
    choice: Option<ChoicePopup>,
    clipboard_history: Vec<String>,
    pending_copy: Option<String>,
    recent_files: Vec<PathBuf>,
    bookmarks: Vec<Bookmark>,
    /// `(path, offset)` of the last text change.
    last_edit_location: Option<(PathBuf, TextSize)>,
    last_seen_version: u64,
    /// Ctrl+Shift+F7 sticky highlights.
    sticky_highlights: Vec<TextRange>,
    /// Alt+/ hippie completion: (prefix start, candidates, next index, doc version).
    hippie: Option<(TextSize, Vec<String>, usize, u64)>,
    context_info: Option<(String, f64)>,
    /// Expression candidates for the extract popup.
    extract_candidates: Vec<TextRange>,
    location_choices: Vec<features::Location>,
    /// Dialog to open after the current one closes (set from inside a dialog closure).
    pending_dialog: Option<Dialog>,
    /// File-system watcher for the project root.
    fs_watcher: Option<notify::RecommendedWatcher>,
    fs_events: Option<crossbeam_channel::Receiver<notify::Result<notify::Event>>>,
    fs_dirty_since: Option<f64>,
    /// Paths changed on disk that still need a decision (modified in the editor too).
    external_changes: Vec<PathBuf>,
    /// Modification times of open files as last loaded/saved.
    disk_mtimes: std::collections::HashMap<PathBuf, std::time::SystemTime>,
    /// Macro recording: steps collected since Start.
    macro_recording: Option<Vec<String>>,
    window_title: String,
    /// Source file for the Copy File dialog.
    copy_source: Option<PathBuf>,
    /// Tab shown in a separate OS window (Window → Detach Tab).
    detached: Option<usize>,
    /// Safe mode: the project is not trusted, so nothing is executed.
    safe_mode: bool,
    /// Scripted input for headless smoke tests.
    pub input_player: Option<crate::input_script::InputPlayer>,
    /// Help › Learn IDE Features.
    learn: crate::learn_panel::LearnPanel,
    endpoints_panel: crate::endpoints_panel::EndpointsPanel,
    deploy: crate::deploy_ui::DeployUi,
    ai_panel: crate::ai_panel::AiPanel,
    rt_checked: f64,
    rt_mtime: Option<std::time::SystemTime>,
    rt_analysis: usize,
    /// Last time a notebook model was written into its document.
    notebook_synced: f64,
    /// Cached step definitions: (time, definitions).
    step_defs_cache: Option<(f64, Vec<rustpy_gherkin::StepDef>)>,
    /// Active in-place rename: (editor id, original name).
    inplace_rename: Option<(egui::Id, String)>,
    /// How often each completion was accepted (ranks the popup).
    completion_stats: std::collections::HashMap<String, u32>,
    /// Messages from background jobs (shown in the status bar when they finish).
    background_status: Vec<std::sync::mpsc::Receiver<String>>,
    learn_seen_version: Option<u64>,
    /// Tasks & Contexts of the open project (loaded lazily).
    tasks: Option<rustpy_settings::tasks::TaskStore>,
    task_choice_ids: Vec<String>,
    task_time_acc: f64,
    last_task_tick: f64,
    last_user_input: f64,
    /// Bottom tool window shown in its own OS window.
    floating_bottom: bool,
    /// Line counts per open file as of the last frame (marker shifting).
    last_line_counts: std::collections::HashMap<PathBuf, usize>,
    bottom_maximized: bool,
    pending_tool: Option<rustpy_settings::ExternalTool>,
    startup_tasks_done: bool,
    macro_playing: bool,
    /// Blame annotations for the active tab: `(path, doc version, lines)`.
    blame: Option<BlameCache>,
    annotate_enabled: bool,
    /// Action to run on the next frame (from popups that cannot call `handle_action`).
    pending_action: Option<Action>,
    markdown_mode: MarkdownMode,
    /// New Project setup in progress (environment, requirements, Django project).
    pending_venv: Option<Box<project_setup::ProjectSetup>>,
    todo_items: Vec<(PathBuf, usize, String)>,
    todo_refreshed: f64,
    /// Gutter change markers for the active tab: (path, doc version, changes).
    line_changes: Option<(PathBuf, u64, Vec<rustpy_vcs::LineChange>)>,
    next_session_id: u64,
    /// Navigation history, Recent Files / Switcher / Recent Locations popups, Find window results.
    nav: navigation::NavState,
    last_edit_time: f64,
    status: Option<(String, f64)>,
    focus_editor: bool,
    next_tab_id: u64,
    exit_requested: bool,
    /// Headless smoke test: capture a screenshot to this path after a few frames, then exit.
    pub screenshot_path: Option<PathBuf>,
    /// Smoke test: run the opened file on startup.
    pub run_on_start: bool,
    /// Smoke test: open the terminal and type this command.
    pub terminal_on_start: Option<String>,
    /// Smoke test: open this bottom tool window on start ("git", "run", …).
    pub tool_on_start: Option<String>,
    /// Smoke test: move the caret to `line:col` (1-based) on start.
    pub goto_on_start: Option<(usize, usize)>,
    /// Smoke test: run these action ids (in order, one per frame) on start.
    pub actions_on_start: Vec<String>,
    /// Wall-clock time of the first frame (smoke-test scheduling).
    start_time: Option<f64>,
    last_smoke_action: f64,
    screenshot_requested: bool,
    frame_count: u64,
}

impl IdeApp {
    pub fn new(settings: Settings, open: Option<PathBuf>) -> Self {
        let theme = UiTheme::for_name(&settings.appearance.theme);
        let scheme = settings_ui::scheme_by_name(&settings.editor.color_scheme).unwrap_or_else(ColorScheme::darcula);
        let keymap = Keymap::preset(&settings.keymap);
        let mut app = Self { settings, theme, scheme, keymap, project: None, tabs: Vec::new(), active: None, closed_tabs: Vec::new(), zoom: 0.0, find: FindBar::default(), dialog: Dialog::None, bottom: None, left_tool: LeftTool::Project, completion: CompletionPopup::default(), hover: HoverState::default(), quick_doc: None, run_panel: RunPanel::default(), terminal_panel: TerminalPanel::default(), git_panel: GitPanel::default(), py_console: crate::console_panel::PythonConsole::default(), find_in_files: FindInFiles::default(), everywhere: SearchEverywhere::default(), last_shift_press: -10.0, intentions: None, intentions_at: None, param_info: None, param_info_auto: false, usages: Vec::new(), usages_title: String::new(), breakpoints: std::collections::HashMap::new(), debug: None, debug_panel: DebugPanel::default(), test_panel: TestPanel::default(), packages_panel: PackagesPanel::default(), hierarchy_panel: HierarchyPanel::default(), services_panel: ServicesPanel::default(), coverage_panel: CoveragePanel::default(), profiler_panel: ProfilerPanel::default(), http_panel: HttpPanel::default(), db_panel: DbPanel::default(), diagram_panel: DiagramPanel::default(), split: None, group_active: [None, None], settings_ui: settings_ui::SettingsUi::default(), shortcuts_applied: false, exec_point: None, debug_was_stopped: false, templates: load_templates(), template_session: None, choice: None, clipboard_history: Vec::new(), pending_copy: None, recent_files: Vec::new(), bookmarks: Vec::new(), last_edit_location: None, last_seen_version: 0, sticky_highlights: Vec::new(), hippie: None, context_info: None, extract_candidates: Vec::new(), location_choices: Vec::new(), pending_dialog: None, fs_watcher: None, fs_events: None, fs_dirty_since: None, external_changes: Vec::new(), disk_mtimes: std::collections::HashMap::new(), macro_recording: None, macro_playing: false, window_title: String::new(), copy_source: None, detached: None, safe_mode: false, floating_bottom: false, last_line_counts: std::collections::HashMap::new(), bottom_maximized: false, pending_tool: None, startup_tasks_done: false, input_player: None, deploy: Default::default(), ai_panel: Default::default(), endpoints_panel: Default::default(), background_status: Vec::new(), step_defs_cache: None, notebook_synced: 0.0, inplace_rename: None, completion_stats: load_completion_stats(), rt_checked: -10.0, rt_mtime: None, rt_analysis: 0, learn: Default::default(), learn_seen_version: None, tasks: None, task_choice_ids: Vec::new(), task_time_acc: 0.0, last_task_tick: 0.0, last_user_input: 0.0, blame: None, annotate_enabled: false, pending_action: None, pending_venv: None, markdown_mode: MarkdownMode::default(), todo_items: Vec::new(), todo_refreshed: -100.0, line_changes: None, next_session_id: 1, last_edit_time: 0.0, status: None, focus_editor: true, next_tab_id: 1, exit_requested: false, screenshot_path: None, run_on_start: false, terminal_on_start: None, tool_on_start: None, goto_on_start: None, actions_on_start: Vec::new(), start_time: None, last_smoke_action: 0.0, screenshot_requested: false, frame_count: 0, nav: Default::default() };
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
                        if let Some(cwd) = std::env::current_dir().ok().filter(|d| project_dialogs::looks_like_project(d)) {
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
        // Unsaved edits are saved first; edits that cannot be saved stop the switch.
        if !self.save_before_switching(&root) {
            return;
        }
        self.save_workspace();
        self.tabs.clear();
        self.active = None;
        let analysis = Arc::new(Analysis::for_project(&root));
        let run_configs = RunConfigStore::load(&root);
        // Trust lives in the IDE settings only and is decided before anything runs:
        // discovery probes (executes) the project's own venvs only once it is trusted.
        let trusted = rustpy_settings::trust_all_from_env() || self.settings.is_project_trusted(&root);
        let (tx, rx) = crossbeam_channel::unbounded();
        let root_for_thread = root.clone();
        std::thread::spawn(move || {
            let found = rustpy_run::discover_interpreters_with(Some(&root_for_thread), trusted);
            let _ = tx.send(found);
        });
        let git = GitRepo::discover(&root);
        self.project = Some(Project { root: root.clone(), tree: ProjectTree::new(root.clone()), analysis, run_configs, interpreters: Vec::new(), interpreter: None, interpreter_rx: Some(rx), git, git_refreshed: -100.0, git_branch: None });
        self.settings.add_recent_project(&root);
        let _ = self.settings.save();
        self.start_fs_watcher(&root);
        let ws = Workspace::load(&root);
        if let Some(p) = &mut self.project {
            for d in &ws.expanded_dirs {
                p.tree.expanded.insert(d.clone());
            }
            p.tree.expanded.insert(root.clone());
        }
        self.breakpoints = ws.breakpoints.iter().map(|(p, lines)| (p.clone(), lines.iter().copied().collect())).collect();
        self.bookmarks = ws.bookmarks.iter().map(|b| Bookmark { path: b.path.clone(), line: b.line, mnemonic: b.mnemonic, description: b.description.clone() }).collect();
        if let Some(p) = &mut self.project {
            p.tree.source_roots = ws.source_roots.iter().cloned().collect();
            p.tree.excluded = ws.excluded_dirs.iter().cloned().collect();
        }
        self.recent_files = ws.recent_files.clone();
        self.tasks = Some(rustpy_settings::tasks::TaskStore::load(&root));
        self.safe_mode = !trusted;
        self.startup_tasks_done = false;
        if !trusted {
            self.dialog = Dialog::TrustProject(root.clone());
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
        if !ws.recent_files.is_empty() {
            // Reopening the tabs moved each to the front: keep the saved most-recently-used order.
            self.recent_files = ws.recent_files.clone();
        }
        if let Some(active) = ws.active_file {
            if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(active.as_path())) {
                self.active = Some(i);
            }
        }
    }

    fn record_recent(&mut self, path: &Path) {
        if path.starts_with("<typeshed>") {
            return;
        }
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(50);
    }

    /// Closes any project so the Welcome screen shows (smoke tests).
    pub fn show_welcome(&mut self) {
        self.close_project();
    }

    /// Opens `path` in a preview tab: the previous unmodified preview tab is replaced.
    fn open_preview(&mut self, path: &Path) {
        if self.tabs.iter().any(|t| t.state.path.as_deref() == Some(path)) {
            self.open_file(path);
            return;
        }
        if let Some(i) = self.tabs.iter().position(|t| t.preview && !t.state.doc.is_modified()) {
            self.close_tab(i);
        }
        self.open_file(path);
        if let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            t.preview = true;
        }
    }

    pub fn open_file(&mut self, path: &Path) {
        self.record_recent(path);
        self.record_mtime(path);
        if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path)) {
            self.active = Some(i);
            self.focus_editor = true;
            return;
        }
        let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
        if ext == "ipynb" {
            match crate::notebook_view::NotebookTab::open(path) {
                Ok(nb) => {
                    let text = std::fs::read_to_string(path).unwrap_or_default();
                    let mut state = EditorState::from_text(&text, Language::Json);
                    state.path = Some(path.to_path_buf());
                    self.push_tab(state);
                    if let Some(t) = self.tabs.last_mut() {
                        t.notebook = Some(Box::new(nb));
                    }
                    self.record_recent(path);
                    return;
                }
                Err(e) => self.set_status(format!("Cannot open the notebook as a notebook ({e}); showing JSON")),
            }
        }
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tiff" | "tif") {
            match std::fs::read(path).ok().and_then(|b| image::load_from_memory(&b).ok()) {
                Some(img) => {
                    let rgba = img.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let mut state = EditorState::from_text("", Language::Other);
                    state.path = Some(path.to_path_buf());
                    state.doc.set_read_only(true);
                    self.push_tab(state);
                    if let Some(t) = self.tabs.last_mut() {
                        t.image = Some(ImageTab { rgba: rgba.into_raw(), size, texture: None, zoom: 1.0, checkerboard: true });
                    }
                    return;
                }
                None => self.set_status(format!("Cannot decode image {}", path.display())),
            }
        }
        if let Ok(bytes) = std::fs::read(path) {
            let probe = &bytes[..bytes.len().min(8192)];
            if probe.contains(&0u8) && !matches!(ext.as_str(), "py" | "txt" | "md") {
                // Binary file: hex dump viewer (read-only).
                let mut out = String::new();
                for (i, chunk) in bytes.chunks(16).take(4096).enumerate() {
                    let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                    let ascii: String = chunk.iter().map(|b| if b.is_ascii_graphic() || *b == b' ' { *b as char } else { '.' }).collect();
                    out.push_str(&format!("{:08x}  {:<47}  |{}|\n", i * 16, hex.join(" "), ascii));
                }
                if bytes.len() > 4096 * 16 {
                    out.push_str(&format!("… {} more bytes\n", bytes.len() - 4096 * 16));
                }
                let mut state = EditorState::from_text(&out, Language::PlainText);
                state.path = Some(path.to_path_buf());
                state.doc.set_read_only(true);
                self.push_tab(state);
                self.set_status(format!("{} is a binary file (hex view)", path.display()));
                return;
            }
        }
        if path.starts_with("<typeshed>") {
            self.open_virtual(path);
            return;
        }
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) {
            self.active = Some(i);
            self.focus_editor = true;
            return;
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                let doc = Document::from_bytes(&bytes);
                let mut state = EditorState::new(doc, Some(path.clone()));
                self.attach_textmate_grammar(&mut state);
                self.push_tab(state);
            }
            Err(e) => self.set_status(format!("Cannot open {}: {e}", path.display())),
        }
    }

    /// Periodically refreshes VCS status for the project tree and gutter.
    fn refresh_git(&mut self, now: f64) {
        let Some(p) = &mut self.project else { return };
        let Some(git) = &p.git else { return };
        if now - p.git_refreshed > 2.0 {
            p.tree.vcs_status = git.status_map();
            p.git_branch = git.current_branch();
            p.git_refreshed = now;
            self.line_changes = None;
        }
        // Gutter markers for the active tab.
        if let Some(i) = self.active {
            let tab = &self.tabs[i];
            if let Some(path) = &tab.state.path {
                let version = tab.state.doc.version();
                let stale = self.line_changes.as_ref().map(|(p, v, _)| p != path || *v != version).unwrap_or(true);
                if stale {
                    let changes = git.line_changes(path, &tab.state.doc.text());
                    self.line_changes = Some((path.clone(), version, changes));
                }
            }
        }
    }

    /// Reloads editors whose files changed on disk (after rollback/pull/checkout).
    fn reload_changed_files(&mut self) {
        for tab in &mut self.tabs {
            let Some(path) = &tab.state.path else { continue };
            if path.starts_with("<typeshed>") {
                continue;
            }
            if let Ok(bytes) = std::fs::read(path) {
                let on_disk = Document::from_bytes(&bytes).text();
                if on_disk != tab.state.doc.text() && !tab.state.doc.is_modified() {
                    let carets = tab.state.carets.clone();
                    tab.state.doc.reset(&on_disk);
                    tab.state.set_carets(carets);
                }
            }
        }
        if let Some(p) = &mut self.project {
            p.git_refreshed = -100.0;
            p.tree.invalidate_all();
        }
    }

    /// Receives interpreter discovery results and applies the workspace choice.
    fn poll_interpreters(&mut self) {
        let Some(p) = &mut self.project else { return };
        let Some(rx) = &p.interpreter_rx else { return };
        if let Ok(found) = rx.try_recv() {
            p.interpreters = found;
            let ws = Workspace::load(&p.root);
            let preferred = ws.interpreter.and_then(|path| p.interpreters.iter().find(|i| i.path == path).cloned());
            p.interpreter = preferred.or_else(|| p.interpreters.iter().find(|i| i.kind.contains("venv")).cloned()).or_else(|| p.interpreters.first().cloned());
            p.interpreter_rx = None;
            self.apply_interpreter_paths();
        }
    }

    /// Updates module resolution search paths from the selected interpreter.
    fn apply_interpreter_paths(&mut self) {
        let Some(p) = &self.project else { return };
        let Some(i) = &p.interpreter else { return };
        let paths = i.search_paths();
        let mut roots = vec![p.root.clone()];
        roots.extend(p.tree.source_roots.iter().cloned());
        // Stub `sys.version_info` / `sys.platform` branches follow the interpreter.
        let analysis = Analysis::new(rustpy_semantic::module::ModuleResolver::new(roots, paths, i.major_minor()).with_platform(&i.platform));
        // Re-sync open files into the new database.
        let analysis = Arc::new(analysis);
        for tab in &mut self.tabs {
            tab.state.synced_version = None;
            tab.state.semantic_version = None;
        }
        if let Some(p) = &mut self.project {
            p.analysis = analysis;
        }
    }

    fn select_interpreter(&mut self, i: Interpreter) {
        let path = i.path.clone();
        if let Some(p) = &mut self.project {
            p.interpreter = Some(i);
        }
        self.apply_interpreter_paths();
        self.save_workspace();
        self.record_interpreter_choice(&path);
    }

    /// Runs a configuration, opening the Run tool window.
    /// Runs tests through the Test Runner tool window (pytest when available, unittest otherwise).
    fn run_tests(&mut self, targets: Vec<String>, keywords: &str) {
        if self.safe_mode {
            self.set_status("Safe mode: this project is not trusted yet (File → Trust Project to allow running code)");
            return;
        }
        self.save_all();
        let Some(p) = &self.project else { return };
        let Some(interp) = p.interpreter.as_ref().map(|i| i.path.clone()) else {
            self.set_status("No Python interpreter configured");
            return;
        };
        let root = p.root.clone();
        let framework = rustpy_test::detect_framework_for(&root, &targets, Some(&interp));
        let mut args = Vec::new();
        if !keywords.trim().is_empty() && framework == rustpy_test::Framework::Pytest {
            args.push("-k".to_string());
            args.push(keywords.trim().to_string());
        }
        match self.test_panel.start(framework, &interp, &root, targets, args) {
            Ok(()) => self.bottom = Some(BottomTool::Tests),
            Err(e) => {
                self.bottom = Some(BottomTool::Tests);
                self.set_status(e);
            }
        }
    }

    /// PYTHONPATH for runs: project root plus Sources Roots (when the configuration asks for them).
    fn pythonpath_for(&self, cfg: &RunConfig) -> Option<String> {
        let p = self.project.as_ref()?;
        let mut parts: Vec<String> = Vec::new();
        if cfg.add_content_roots {
            parts.push(p.root.display().to_string());
        }
        if cfg.add_source_roots {
            parts.extend(p.tree.source_roots.iter().map(|r| r.display().to_string()));
        }
        if let Ok(existing) = std::env::var("PYTHONPATH") {
            if !existing.is_empty() {
                parts.push(existing);
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(if cfg!(windows) { ";" } else { ":" }))
        }
    }

    fn run_config(&mut self, cfg: RunConfig) {
        if self.safe_mode {
            self.set_status("Safe mode: this project is not trusted yet (File → Trust Project to allow running code)");
            return;
        }
        if self.run_config_in_console(&cfg) {
            return;
        }
        // The computed PYTHONPATH goes to the process only: the stored
        // configuration keeps what the user entered, so 'Add content/source
        // roots' follows later changes (and no absolute paths land in the
        // shareable runConfigurations.json).
        let mut run_cfg = cfg.clone();
        if !run_cfg.env.contains_key("PYTHONPATH") {
            if let Some(pp) = self.pythonpath_for(&run_cfg) {
                run_cfg.env.insert("PYTHONPATH".into(), pp);
            }
        }
        if let rustpy_run::RunConfigKind::Pytest { target, keywords } = &cfg.kind {
            let targets = if target.trim().is_empty() { Vec::new() } else { vec![target.clone()] };
            let keywords = keywords.clone();
            if let Some(p) = &mut self.project {
                p.run_configs.upsert(cfg.clone());
                let _ = p.run_configs.save(&p.root);
            }
            self.run_tests(targets, &keywords);
            return;
        }
        let Some(p) = &mut self.project else { return };
        p.run_configs.upsert(cfg.clone());
        let _ = p.run_configs.save(&p.root);
        self.save_all();
        let Some(p) = &self.project else { return };
        let id = self.next_session_id;
        self.next_session_id += 1;
        let session = if self.settings.collect_runtime_types { rustpy_run::typecollect::spawn_collecting(id, &run_cfg, p.interpreter.as_ref(), &p.root) } else { RunSession::spawn(id, &run_cfg, p.interpreter.as_ref(), &p.root) };
        self.run_panel.add_session(session);
        self.bottom = Some(BottomTool::Run);
    }

    /// Runs the current file (Ctrl+Shift+F10) or the selected configuration (Shift+F10).
    fn run_action(&mut self, context: bool) {
        let current = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()).filter(|p| !p.starts_with("<typeshed>") && p.extension().and_then(|e| e.to_str()) == Some("py"));
        let selected = self.project.as_ref().and_then(|p| p.run_configs.selected_config().cloned());
        let cfg = if let (false, Some(sel)) = (context, selected) {
            sel
        } else {
            match current {
                Some(path) => {
                    let is_test = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("test_") || n.ends_with("_test.py"));
                    if is_test {
                        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                        let rel = path.strip_prefix(&root).map(|p| p.to_path_buf()).unwrap_or(path.clone());
                        // Reuse a configuration for this target; never replace a stored one.
                        match &self.project {
                            Some(p) => p.run_configs.context_config_for_pytest(&rel.to_string_lossy(), None, &root),
                            None => RunConfig::for_pytest(&rel.to_string_lossy(), &root),
                        }
                    } else {
                        self.script_run_config(&path)
                    }
                }
                None => {
                    self.set_status("Nothing to run: open a Python file or create a run configuration");
                    return;
                }
            }
        };
        self.run_config(cfg);
    }

    fn toggle_breakpoint(&mut self, path: &Path, line0: usize) {
        let line = line0 + 1;
        let set = self.breakpoints.entry(path.to_path_buf()).or_default();
        if !set.remove(&line) {
            set.insert(line);
        }
        let bps: Vec<Breakpoint> = set.iter().map(|l| Breakpoint { line: *l, condition: None, log_message: None, enabled: true, verified: false }).collect();
        if let Some(d) = &mut self.debug {
            d.set_breakpoints(path, bps);
        }
        self.save_workspace();
    }

    fn breakpoint_lines(&self, path: Option<&Path>) -> Vec<usize> {
        path.and_then(|p| self.breakpoints.get(p)).map(|s| s.iter().map(|l| l.saturating_sub(1)).collect()).unwrap_or_default()
    }

    /// Shift+F9: debug the selected configuration (or current file).
    fn debug_action(&mut self, context: bool) {
        let current = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()).filter(|p| !p.starts_with("<typeshed>") && p.extension().and_then(|e| e.to_str()) == Some("py"));
        let selected = self.project.as_ref().and_then(|p| p.run_configs.selected_config().cloned());
        let cfg = match (context, selected, current) {
            (false, Some(sel), _) => sel,
            (_, _, Some(path)) => self.script_run_config(&path),
            _ => {
                self.set_status("Nothing to debug: open a Python file or create a run configuration");
                return;
            }
        };
        self.debug_config(cfg);
    }

    /// Starts a debug session for a specific configuration.
    fn debug_config(&mut self, cfg: RunConfig) {
        if self.safe_mode {
            self.set_status("Safe mode: this project is not trusted yet (File → Trust Project to allow running code)");
            return;
        }
        self.save_all();
        let Some(p) = &mut self.project else { return };
        p.run_configs.upsert(cfg.clone());
        let _ = p.run_configs.save(&p.root);
        let root = p.root.clone();
        let interp = p.interpreter.clone();
        let bps: std::collections::HashMap<PathBuf, Vec<Breakpoint>> = self.breakpoints.iter().map(|(p, lines)| (p.clone(), lines.iter().map(|l| Breakpoint { line: *l, condition: None, log_message: None, enabled: true, verified: false }).collect())).collect();
        if let Some(old) = &mut self.debug {
            old.stop();
        }
        let id = self.next_session_id;
        self.next_session_id += 1;
        match DebugSession::launch(id, &cfg, interp.as_ref(), &root, bps, vec!["uncaught".into()]) {
            Ok(mut s) => {
                let ws = Workspace::load(&root);
                for w in ws.watches {
                    s.watches.push(rustpy_debug::session::Watch { expression: w, result: None, error: None });
                }
                self.debug = Some(s);
                self.debug_panel = DebugPanel::default();
                self.bottom = Some(BottomTool::Debug);
            }
            Err(e) => self.set_status(format!("Cannot start debugger: {e}")),
        }
    }

    /// Polls the debug session and moves the editor to the execution point.
    fn poll_debug(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.debug else { return };
        let changed = d.poll();
        if d.is_active() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if !changed {
            return;
        }
        let stopped = d.is_stopped();
        let frame = d.current_frame().cloned();
        if stopped {
            if let Some(f) = frame {
                if let Some(path) = f.path.clone() {
                    let target = Some((path.clone(), f.line));
                    if self.exec_point != target {
                        self.exec_point = target;
                        if path.is_file() {
                            self.open_file(&path);
                            if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                tab.state.go_to_line(f.line, None);
                            }
                        }
                    }
                }
            }
            if !self.debug_was_stopped {
                self.bottom = Some(BottomTool::Debug);
            }
        } else {
            self.exec_point = None;
        }
        self.debug_was_stopped = stopped;
    }

    fn stop_action(&mut self) {
        if let Some(s) = self.run_panel.active_session_mut() {
            if s.is_running() {
                s.stop();
                return;
            }
        }
        for s in self.run_panel.sessions.iter_mut().filter(|s| s.is_running()) {
            s.stop();
        }
    }

    /// Lines of the active editor that show a ▶ gutter icon.
    fn run_lines(&mut self, i: usize) -> Vec<usize> {
        let tab = &mut self.tabs[i];
        if tab.state.language == Language::Http {
            let text = tab.state.doc.text();
            return rustpy_http::parse(&text).iter().map(|r| r.line.saturating_sub(1)).collect();
        }
        if tab.state.language == Language::Gherkin {
            let f = rustpy_gherkin::parse(&tab.state.doc.text());
            let mut lines: Vec<usize> = Vec::new();
            if f.line > 0 {
                lines.push(f.line - 1);
            }
            lines.extend(f.scenarios.iter().map(|s| s.line.saturating_sub(1)));
            return lines;
        }
        if tab.state.language != Language::Python || tab.state.path.as_ref().is_some_and(|p| p.starts_with("<typeshed>")) {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let doc_text = tab.state.doc.text();
        let mut prev_doctest = false;
        for (idx, line) in doc_text.lines().enumerate() {
            let t = line.trim_start();
            let is_doctest = t.starts_with(">>>");
            if is_doctest && !prev_doctest {
                lines.push(idx);
            }
            prev_doctest = is_doctest;
            if t.starts_with("if __name__") && t.contains("__main__") {
                lines.push(idx);
            }
            if t.starts_with("def test_") || t.starts_with("async def test_") || t.starts_with("class Test") {
                lines.push(idx);
            }
        }
        lines.extend(crate::editor::console_code::cell_marker_lines(&doc_text));
        if lines.is_empty() && !doc_text.trim().is_empty() {
            // Script without a main guard: the first statement line.
            if let Some(first) = doc_text.lines().position(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')) {
                lines.push(first);
            }
        }
        lines
    }

    /// Opens a read-only tab for a bundled stub (`<typeshed>/os/path.pyi`).
    fn open_virtual(&mut self, path: &Path) {
        if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path)) {
            self.active = Some(i);
            self.focus_editor = true;
            return;
        }
        let Some(analysis) = self.project.as_ref().map(|p| p.analysis.clone()) else { return };
        let Some(info) = analysis.file_for_path(path) else {
            self.set_status(format!("Cannot open {}", path.display()));
            return;
        };
        let mut doc = Document::new(&info.text);
        doc.set_read_only(true);
        let mut state = EditorState::new(doc, Some(path.to_path_buf()));
        state.language = Language::Python;
        self.push_tab(state);
    }

    /// Pushes open editor contents to the analysis database and refreshes
    /// semantic diagnostics for the active tab (debounced after edits).
    fn sync_analysis(&mut self, now: f64) {
        let Some(analysis) = self.project.as_ref().map(|p| p.analysis.clone()) else { return };
        self.release_closed_editors(&analysis);
        for tab in &mut self.tabs {
            let Some(path) = tab.state.path.clone() else { continue };
            if tab.state.language != Language::Python || path.starts_with("<typeshed>") {
                continue;
            }
            let v = tab.state.doc.version();
            if tab.state.synced_version != Some(v) {
                analysis.set_file_text(&path, &tab.state.doc.text());
                tab.state.synced_version = Some(v);
                self.last_edit_time = now;
            }
        }
        let Some(i) = self.active else { return };
        let grammar_on = self.settings.inspections.grammar;
        let spelling_on = self.settings.inspections.spelling;
        if self.tabs[i].state.language == Language::Gherkin {
            let v = self.tabs[i].state.doc.version();
            if self.tabs[i].state.semantic_version != Some(v) && now - self.last_edit_time > 0.3 {
                self.gherkin_diagnostics(i);
            }
            return;
        }
        let tab = &mut self.tabs[i];
        let Some(path) = tab.state.path.clone() else { return };
        // Prose files: grammar only.
        if matches!(tab.state.language, Language::Markdown | Language::PlainText) && !tab.state.is_large_file() {
            let v = tab.state.doc.version();
            if tab.state.semantic_version != Some(v) && now - self.last_edit_time > 0.3 {
                let text = tab.state.doc.text();
                let issues = if !grammar_on { Vec::new() } else if tab.state.language == Language::Markdown { rustpy_grammar::check_markdown(&text) } else { rustpy_grammar::check_prose(&text) };
                let (mut diags, mut fixes) = grammar_diagnostics(&issues);
                if spelling_on {
                    let typos = rustpy_spell::check_plain_text(&text, &spell_dictionary());
                    let (d, f) = spelling_diagnostics(&typos);
                    diags.extend(d);
                    fixes.extend(f);
                }
                tab.state.extra_diagnostics = diags;
                tab.state.quick_fixes = fixes;
                tab.state.semantic_version = Some(v);
            }
            return;
        }
        if tab.state.language != Language::Python || path.starts_with("<typeshed>") {
            return;
        }
        let v = tab.state.doc.version();
        if tab.state.semantic_version != Some(v) && now - self.last_edit_time > 0.3 {
            if let Some(file) = analysis.file_for_path(&path) {
                let opts = InspectionOptions { max_line_length: self.settings.editor.right_margin, pep8: self.settings.inspections.pep8, unused_imports: self.settings.inspections.unused_imports, unused_variables: self.settings.inspections.unused_variables, type_checker: self.settings.inspections.type_checker, security: self.settings.inspections.security, compatibility: self.settings.inspections.compatibility, code_smells: self.settings.inspections.code_smells, naming: self.settings.inspections.naming, missing_docstrings: self.settings.inspections.missing_docstrings, python_version: self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.major_minor()).unwrap_or((3, 12)), project_symbols: self.everywhere.symbols.iter().filter_map(|(name, _, p, _)| analysis.resolver.module_name_of(p).map(|m| (name.clone(), m))).collect() };
                let problems = inspections::inspect(&analysis, &file, &opts);
                tab.state.quick_fixes = problems.iter().filter(|p| !p.fixes.is_empty()).map(|p| (p.diagnostic.range, p.fixes.clone())).collect();
                tab.state.extra_diagnostics = problems.into_iter().map(|p| p.diagnostic).collect();
                if grammar_on {
                    let (diags, fixes) = grammar_diagnostics(&rustpy_grammar::check_python(&tab.state.doc.text()));
                    tab.state.extra_diagnostics.extend(diags);
                    tab.state.quick_fixes.extend(fixes);
                }
                if spelling_on {
                    let typos = rustpy_spell::check_text(&tab.state.doc.text(), &spell_dictionary(), rustpy_spell::CheckOptions::default());
                    let (diags, fixes) = spelling_diagnostics(&typos);
                    tab.state.extra_diagnostics.extend(diags);
                    tab.state.quick_fixes.extend(fixes);
                }
                // Docstring / signature mismatches (weak warnings).
                for (range, message) in rustpy_semantic::docstrings::docstring_problems(&analysis, &file) {
                    tab.state.extra_diagnostics.push(rustpy_core::Diagnostic { range, severity: rustpy_core::Severity::WeakWarning, message, code: "PyDocstring".into() });
                }
                // Regex injection errors.
                let text = tab.state.doc.text();
                for inj in rustpy_regex::injections(&text, &file.parse) {
                    for e in rustpy_regex::check(&inj.pattern, inj.verbose) {
                        let range = if text[usize::from(inj.string_range.start())..].starts_with(['r', 'R']) { TextRange::new(inj.value_range.start() + e.range.start(), (inj.value_range.start() + e.range.end()).min(inj.value_range.end())) } else { inj.value_range };
                        tab.state.extra_diagnostics.push(rustpy_core::Diagnostic { range, severity: rustpy_core::Severity::Error, message: format!("Regular expression: {}", e.message), code: "PyRegex".into() });
                    }
                }
                let (ph, th) = (self.settings.editor.inlay_parameter_hints, self.settings.editor.inlay_type_hints);
                tab.state.inlay_hints = if ph || th { features::inlay_hints(&analysis, &file, ph, th) } else { Vec::new() };
                tab.state.semantic_version = Some(v);
            }
        }
        // Highlight usages of the identifier under the caret (debounced by caret change).
        if self.settings.editor.highlight_usages_on_caret_move {
            let caret = tab.state.primary().head();
            let key = (v, caret);
            if tab.state.usage_highlight_caret != Some(key) && now - self.last_edit_time > 0.2 {
                tab.state.usage_highlight_caret = Some(key);
                tab.state.usage_highlights = if tab.state.has_selection() {
                    Vec::new()
                } else {
                    analysis.file_for_path(&path).map(|file| usages::usages_in_file(&analysis, &file, caret).into_iter().map(|u| (u.range, u.is_write)).collect()).unwrap_or_default()
                };
            }
        }
    }

    fn start_fs_watcher(&mut self, root: &Path) {
        use notify::Watcher;
        self.fs_watcher = None;
        self.fs_events = None;
        let (tx, rx) = crossbeam_channel::unbounded();
        match notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            let _ = tx.send(ev);
        }) {
            Ok(mut w) => {
                if w.watch(root, notify::RecursiveMode::Recursive).is_ok() {
                    self.fs_watcher = Some(w);
                    self.fs_events = Some(rx);
                } else {
                    log::warn!("cannot watch {}", root.display());
                }
            }
            Err(e) => log::warn!("file watcher unavailable: {e}"),
        }
    }

    fn record_mtime(&mut self, path: &Path) {
        if let Ok(m) = std::fs::metadata(path).and_then(|m| m.modified()) {
            self.disk_mtimes.insert(path.to_path_buf(), m);
        }
    }

    /// Drains file-system events (debounced) and reconciles open editors with the disk.
    fn poll_fs_events(&mut self, now: f64) {
        let mut touched: Vec<PathBuf> = Vec::new();
        if let Some(rx) = &self.fs_events {
            while let Ok(ev) = rx.try_recv() {
                if let Ok(ev) = ev {
                    if matches!(ev.kind, notify::EventKind::Access(_)) {
                        continue;
                    }
                    for p in ev.paths {
                        if p.components().any(|c| matches!(c.as_os_str().to_str(), Some(".git" | "__pycache__" | ".rustpy" | "target" | ".venv" | "venv"))) {
                            continue;
                        }
                        touched.push(p);
                    }
                }
            }
        }
        if !touched.is_empty() {
            self.fs_dirty_since.get_or_insert(now);
            self.invalidate_analysis_paths(&touched);
            for p in touched {
                if self.tabs.iter().any(|t| t.state.path.as_deref() == Some(p.as_path())) && !self.external_changes.contains(&p) {
                    self.external_changes.push(p);
                }
            }
        }
        // Debounce: refresh the tree and reconcile editors 300 ms after the last burst.
        if let Some(since) = self.fs_dirty_since {
            if now - since > 0.3 {
                self.fs_dirty_since = None;
                if let Some(p) = &mut self.project {
                    p.tree.invalidate_all();
                    p.git_refreshed = -100.0;
                }
                self.reconcile_external_changes();
            }
        }
    }

    /// Reloads unmodified editors whose files changed on disk; asks about modified ones.
    fn reconcile_external_changes(&mut self) {
        let paths = std::mem::take(&mut self.external_changes);
        for path in paths {
            let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) else { continue };
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if mtime.is_some() && mtime == self.disk_mtimes.get(&path).copied() {
                continue; // our own save
            }
            let on_disk = match std::fs::read(&path) {
                Ok(b) => Document::from_bytes(&b).text(),
                Err(_) => {
                    self.set_status(format!("{} was deleted on disk", path.display()));
                    continue;
                }
            };
            if on_disk == self.tabs[i].state.doc.text() {
                self.record_mtime(&path);
                continue;
            }
            if self.tabs[i].state.doc.is_modified() {
                if matches!(self.dialog, Dialog::None) {
                    self.dialog = Dialog::ExternalChange(path.clone());
                } else {
                    self.external_changes.push(path.clone());
                }
            } else {
                let carets = self.tabs[i].state.carets.clone();
                self.tabs[i].state.doc.reset(&on_disk);
                self.tabs[i].state.set_carets(carets);
                self.record_mtime(&path);
                self.set_status(format!("Reloaded {} (changed on disk)", path.display()));
            }
        }
    }

    fn reload_tab_from_disk(&mut self, i: usize) {
        let Some(path) = self.tabs.get(i).and_then(|t| t.state.path.clone()) else { return };
        if let Ok(b) = std::fs::read(&path) {
            let on_disk = Document::from_bytes(&b).text();
            let carets = self.tabs[i].state.carets.clone();
            self.tabs[i].state.doc.reset(&on_disk);
            self.tabs[i].state.set_carets(carets);
            self.record_mtime(&path);
            self.set_status(format!("Reloaded {}", path.display()));
        }
    }

    /// Records a macro step while recording (ignores the recording actions themselves).
    fn macro_record_action(&mut self, action: Action) {
        if self.macro_playing {
            return;
        }
        if let Some(steps) = &mut self.macro_recording {
            if !matches!(action, Action::StartStopMacroRecording | Action::PlaybackLastMacro | Action::EditMacros) {
                steps.push(format!("action:{}", action.id()));
            }
        }
    }

    fn macro_record_text(&mut self, text: &str) {
        if self.macro_playing || text.is_empty() {
            return;
        }
        if let Some(steps) = &mut self.macro_recording {
            if let Some(last) = steps.last_mut() {
                if let Some(prev) = last.strip_prefix("text:") {
                    *last = format!("text:{prev}{text}");
                    return;
                }
            }
            steps.push(format!("text:{text}"));
        }
    }

    fn play_macro(&mut self, steps: Vec<String>, ctx: &egui::Context) {
        self.macro_playing = true;
        let opts = self.edit_options();
        for step in steps {
            if let Some(id) = step.strip_prefix("action:") {
                if let Some(a) = Keymap::action_by_id(id) {
                    if !self.dispatch_editor_action(a) {
                        self.handle_action(a, ctx);
                    }
                }
            } else if let Some(text) = step.strip_prefix("text:") {
                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                    tab.state.insert_text(text, &opts);
                }
            }
        }
        self.macro_playing = false;
    }

    /// Runs editor-level actions (caret moves, edits) directly on the active editor state.
    fn dispatch_editor_action(&mut self, action: Action) -> bool {
        let opts = self.edit_options();
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return false };
        crate::editor::view::handle_editor_action(action, &mut tab.state, &opts)
    }

    /// Recomputes blame annotations for the active tab when enabled and stale.
    fn update_blame(&mut self, i: usize) {
        if !self.annotate_enabled {
            self.blame = None;
            return;
        }
        let Some(tab) = self.tabs.get(i) else { return };
        let Some(path) = tab.state.path.clone() else { return };
        let version = tab.state.doc.version();
        if self.blame.as_ref().is_some_and(|(p, v, _)| *p == path && *v == version) {
            return;
        }
        let Some(git) = self.project.as_ref().and_then(|p| p.git.as_ref()) else { return };
        let lines = git.blame(&path).unwrap_or_default();
        let mut bands: std::collections::HashMap<String, u8> = std::collections::HashMap::new();
        let mut out: Vec<(String, u8, String)> = Vec::new();
        for l in lines {
            let band = if l.is_uncommitted { 0 } else {
                let n = bands.len() as u8;
                *bands.entry(l.commit.clone()).or_insert(n % 6)
            };
            let date = chrono::DateTime::from_timestamp(l.time, 0).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
            let text = if l.is_uncommitted { "(uncommitted)".to_string() } else { format!("{date}  {}", l.author) };
            let tip = if l.is_uncommitted { String::new() } else { format!("{} {}\n{}", l.commit, l.author, l.summary) };
            while out.len() + 1 < l.line {
                out.push((String::new(), 0, String::new()));
            }
            out.push((text, band, tip));
        }
        self.blame = Some((path, version, out));
    }

    /// Loads `.rustpy/runtime_types.json` into the analysis when it changes
    /// (or when the analysis database was rebuilt).
    fn sync_runtime_types(&mut self, now: f64) {
        if now - self.rt_checked < 1.0 {
            return;
        }
        self.rt_checked = now;
        let Some(p) = &self.project else { return };
        let path = rustpy_semantic::runtime_types::RuntimeTypes::path_for(&p.root);
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let ptr = Arc::as_ptr(&p.analysis) as usize;
        if mtime == self.rt_mtime && ptr == self.rt_analysis {
            return;
        }
        self.rt_mtime = mtime;
        self.rt_analysis = ptr;
        let rt = rustpy_semantic::runtime_types::RuntimeTypes::load(&p.root);
        let changed = !rt.is_empty() || !p.analysis.runtime_types().is_empty();
        let n = rt.functions.len();
        p.analysis.set_runtime_types(rt);
        if changed {
            for tab in &mut self.tabs {
                tab.state.semantic_version = None;
            }
            log::info!("run-time types: {n} function(s) loaded");
        }
    }

    fn ai_config(&self) -> rustpy_ai::AiConfig {
        let s = &self.settings.ai;
        let mut c = rustpy_ai::AiConfig::default();
        if !s.api_key.trim().is_empty() {
            c.api_key = Some(s.api_key.trim().to_string());
        }
        if !s.model.trim().is_empty() {
            c.model = s.model.trim().to_string();
        }
        if s.max_tokens > 0 {
            c.max_tokens = s.max_tokens;
        }
        if !s.base_url.trim().is_empty() {
            c.base_url = s.base_url.trim().to_string();
        }
        c.refusal_fallback = s.refusal_fallback;
        c
    }

    /// Selected text, else the whole document, with file name and language.
    fn ai_editor_context(&self) -> Option<(String, String, String, bool)> {
        let i = self.active?;
        let st = &self.tabs[i].state;
        let name = st.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| st.title());
        let lang = st.language_label().to_lowercase();
        if st.has_selection() {
            Some((st.doc.slice(st.primary().range()), name, lang, true))
        } else {
            Some((st.doc.text(), name, lang, false))
        }
    }

    /// Source of the function or class enclosing the caret (for docstrings).
    fn enclosing_def_source(&mut self) -> Option<String> {
        let i = self.active?;
        let caret = self.tabs[i].state.primary().head();
        let text = self.tabs[i].state.doc.text();
        let parse = self.tabs[i].state.syntax().clone();
        let node = parse.syntax_node();
        let tok = node.token_at_offset(caret).right_biased()?;
        let def = tok.parent_ancestors().find(|n| matches!(n.kind(), rustpy_syntax::SyntaxKind::FUNC_DEF | rustpy_syntax::SyntaxKind::CLASS_DEF))?;
        let r = def.text_range();
        Some(text[usize::from(r.start())..usize::from(r.end())].to_string())
    }

    fn ai_action(&mut self, action: Action) {
        let cfg = self.ai_config();
        let Some((code, name, lang, selection)) = self.ai_editor_context() else {
            self.set_status("Open a file to use AI actions");
            return;
        };
        let scope = if selection { "selection" } else { "file" };
        let (req, label) = match action {
            Action::AiExplainCode => (rustpy_ai::explain_code(&code, &lang, &name), format!("Explain Code ({name}, {scope})")),
            Action::AiSuggestRefactoring => (rustpy_ai::suggest_refactoring(&code), format!("Suggest Refactoring ({name}, {scope})")),
            Action::AiWriteTests => {
                (rustpy_ai::write_tests(&code, "pytest"), format!("Generate Unit Tests ({name}, {scope})"))
            }
            Action::AiGenerateDocstring => {
                let src = self.enclosing_def_source().unwrap_or(code);
                let style = match self.docstring_format() {
                    rustpy_semantic::docstrings::DocstringFormat::Google => "google",
                    rustpy_semantic::docstrings::DocstringFormat::NumPy => "numpy",
                    _ => "rest",
                };
                (rustpy_ai::generate_docstring(&src, style), format!("Generate Documentation ({name})"))
            }
            Action::AiFixError => {
                let Some(i) = self.active else { return };
                let line = self.tabs[i].state.doc.line_of(self.tabs[i].state.primary().head());
                let diags: Vec<String> = self.tabs[i].state.diagnostics().into_iter().filter(|d| self.tabs[i].state.doc.line_of(d.range.start()) == line && d.severity >= rustpy_core::Severity::Warning).map(|d| format!("line {}: {}", line + 1, d.message)).collect();
                let error = if diags.is_empty() { self.run_panel.last_error_text().unwrap_or_default() } else { diags.join("\n") };
                if error.trim().is_empty() {
                    self.set_status("No error at the caret or in the last run to fix");
                    return;
                }
                (rustpy_ai::fix_error(&code, &error), format!("Fix with AI ({name})"))
            }
            _ => return,
        };
        self.ai_panel.redirect = None;
        self.ai_panel.start(&cfg, req, String::new(), Some(label));
    }

    /// behave / pytest-bdd step definitions of the project (cached for a few seconds).
    fn step_definitions(&mut self) -> Vec<rustpy_gherkin::StepDef> {
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let now = EPOCH.get_or_init(std::time::Instant::now).elapsed().as_secs_f64();
        if let Some((at, defs)) = &self.step_defs_cache {
            if now - at < 5.0 {
                return defs.clone();
            }
        }
        let mut defs = Vec::new();
        for p in self.project_files().into_iter().filter(|p| p.extension().is_some_and(|e| e == "py")).take(5000) {
            let open = self.tabs.iter().find(|t| t.state.path.as_deref() == Some(p.as_path())).map(|t| t.state.doc.text());
            let Some(text) = open.or_else(|| std::fs::read_to_string(&p).ok()) else { continue };
            if rustpy_gherkin::looks_like_step_module(&text) {
                defs.extend(rustpy_gherkin::scan_step_definitions(&text, &p));
            }
        }
        self.step_defs_cache = Some((now, defs.clone()));
        defs
    }

    /// Ctrl+B on a Gherkin step: jump to its step definition.
    fn goto_step_definition(&mut self) -> bool {
        let Some(i) = self.active else { return false };
        if self.tabs[i].state.language != Language::Gherkin {
            return false;
        }
        let text = self.tabs[i].state.doc.text();
        let caret = usize::from(self.tabs[i].state.primary().head());
        let feature = rustpy_gherkin::parse(&text);
        let defs = self.step_definitions();
        let hit = feature.background.iter().flat_map(|b| b.steps.iter().map(move |s| (None, s))).chain(feature.scenarios.iter().flat_map(|sc| sc.steps.iter().map(move |s| (Some(sc), s)))).find(|(_, s)| s.range.start <= caret && caret <= s.range.end);
        let Some((scenario, step)) = hit else {
            self.set_status("Place the caret on a step");
            return true;
        };
        let found: Vec<rustpy_gherkin::StepDef> = match scenario {
            Some(sc) => rustpy_gherkin::definitions_for_step(sc, step, &defs).into_iter().cloned().collect(),
            None => rustpy_gherkin::find_step_definitions(step, &defs).into_iter().cloned().collect(),
        };
        match found.first() {
            Some(d) => {
                let (path, line) = (d.path.clone(), d.line.saturating_sub(1));
                self.goto_file_line(&path, line);
            }
            None => self.set_status(format!("No step definition matches \"{}\" (Alt+Enter creates one)", step.text)),
        }
        true
    }

    /// Undefined steps of a `.feature` file as weak warnings with a create fix.
    fn gherkin_diagnostics(&mut self, i: usize) {
        let text = self.tabs[i].state.doc.text();
        let feature = rustpy_gherkin::parse(&text);
        let defs = self.step_definitions();
        let mut diags = Vec::new();
        let mut fixes = Vec::new();
        for step in rustpy_gherkin::unresolved_steps(&feature, &defs) {
            let range = TextRange::new(TextSize::new(step.text_range.start as u32), TextSize::new(step.text_range.end as u32));
            diags.push(rustpy_core::Diagnostic { range, severity: rustpy_core::Severity::WeakWarning, message: format!("Undefined step reference: {}", step.text), code: "BehaveUndefinedStep".into() });
            fixes.push((range, vec![rustpy_semantic::inspections::QuickFix { title: format!("Create step definition: {} {}", step.keyword, step.text), edits: Vec::new() }]));
        }
        for d in &feature.diagnostics {
            let range = TextRange::new(TextSize::new(d.range.start as u32), TextSize::new(d.range.end as u32));
            diags.push(rustpy_core::Diagnostic { range, severity: rustpy_core::Severity::Error, message: d.message.clone(), code: "GherkinSyntax".into() });
        }
        let st = &mut self.tabs[i].state;
        st.extra_diagnostics = diags;
        st.quick_fixes = fixes;
        st.semantic_version = Some(st.doc.version());
    }

    /// Appends a behave stub for `step_line` ("Given I have 3 apples") to the steps module.
    fn create_step_definition(&mut self, step_line: &str) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let feature = rustpy_gherkin::parse(&format!("Feature: f\n  Scenario: s\n    {step_line}\n"));
        let Some(step) = feature.scenarios.first().and_then(|s| s.steps.first()).cloned() else { return };
        let defs = self.step_definitions();
        let target = defs.first().map(|d| d.path.clone()).unwrap_or_else(|| root.join("features/steps/steps.py"));
        let stub = rustpy_gherkin::step_definition_stub(&step, rustpy_gherkin::Matcher::Parse);
        let existing = std::fs::read_to_string(&target).unwrap_or_default();
        let mut text = if existing.trim().is_empty() { "from behave import given, when, then, step".to_string() } else { existing.trim_end().to_string() };
        // Two blank lines before a top-level definition (PEP 8).
        text.push_str("\n\n\n");
        text.push_str(&stub);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&target, &text) {
            Ok(()) => {
                self.step_defs_cache = None;
                if let Some(t) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(target.as_path())) {
                    self.reload_tab_from_disk(t);
                }
                let line = text.lines().count().saturating_sub(stub.lines().count());
                self.goto_file_line(&target, line);
                self.set_status(format!("Step definition created in {}", target.display()));
            }
            Err(e) => self.set_status(format!("Cannot write {}: {e}", target.display())),
        }
    }

    /// `git push` (setting the upstream on a first push) on a worker thread.
    fn push_in_background(&mut self) {
        let Some((root, args)) = self.project.as_ref().and_then(|p| p.git.as_ref().map(|g| (g.root().to_path_buf(), g.push_args()))) else {
            self.set_status("Not a Git repository");
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let msg = match rustpy_vcs::GitRepo::run_git_in(&root, &args) {
                Ok(o) => format!("Pushed: {}", o.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("done").trim()),
                Err(e) => {
                    let text = e.to_string();
                    if text.contains("could not read Username") || text.contains("Permission denied") || text.contains("Authentication failed") {
                        format!("Push failed: authentication required (configure an SSH key or a credential helper): {}", text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim())
                    } else {
                        format!("Push failed: {}", text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim())
                    }
                }
            };
            let _ = tx.send(msg);
        });
        self.background_status.push(rx);
        self.set_status("Pushing…");
    }

    /// Re-scans the project's Python files for HTTP routes.
    fn scan_endpoints(&mut self) {
        let files: Vec<PathBuf> = self.project_files().into_iter().filter(|p| p.extension().is_some_and(|e| e == "py")).take(5000).collect();
        let sources: Vec<(PathBuf, String)> = files
            .iter()
            .filter_map(|p| {
                let open = self.tabs.iter().find(|t| t.state.path.as_deref() == Some(p.as_path())).map(|t| t.state.doc.text());
                open.or_else(|| std::fs::read_to_string(p).ok()).map(|t| (p.clone(), t))
            })
            .collect();
        self.endpoints_panel.files_scanned = sources.len();
        self.endpoints_panel.endpoints = rustpy_semantic::endpoints::scan_project(&sources);
        self.endpoints_panel.scanned = true;
    }

    /// Opens `path` with the caret at the start of 0-based `line`.
    fn goto_file_line(&mut self, path: &Path, line: usize) {
        self.open_file(path);
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            tab.state.move_primary_to(rustpy_core::Position::new(line as u32, 0));
            tab.state.scroll_to_caret = true;
        }
        self.focus_editor = true;
    }

    /// Project files without folders marked Excluded (Find Usages, Rename, hierarchies, …).
    fn project_files(&self) -> Vec<PathBuf> {
        let Some(p) = &self.project else { return Vec::new() };
        let excluded: Vec<PathBuf> = p.tree.excluded.iter().cloned().collect();
        rustpy_search::project_files_excluding(&p.root, &excluded)
    }

    /// Navigates to a single location, or lists several in the Find tool window.
    fn navigate_locations(&mut self, locs: Vec<features::Location>, empty_msg: &str) {
        match locs.len() {
            0 => self.set_status(empty_msg),
            1 => self.navigate_to(&locs[0].path.clone(), locs[0].range),
            _ => {
                // Lines from the editor or analysis text: stubs are not on disk, unsaved text differs.
                let items: Vec<(String, String)> = locs.iter().map(|l| (l.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), format!("{}:{}", self.display_path(&l.path), self.location_line(&l.path, l.range.start())))).collect();
                self.extract_candidates.clear();
                self.location_choices = locs;
                self.choice = Some(ChoicePopup { kind: ChoiceKind::Locations, title: "Choose Declaration".into(), items, selected: 0 });
            }
        }
    }

    fn show_hierarchy(&mut self, kind: HierarchyKind) {
        let Some(i) = self.active else { return };
        if self.analysis_file(i).is_none() {
            self.set_status("Hierarchies are available for Python files in a project");
            return;
        }
        self.sync_analysis_now();
        let Some((_, file)) = self.analysis_file(i) else { return };
        let caret = self.tabs[i].state.primary().head();
        let files = self.project_files();
        let name = self.tabs[i].state.doc.word_range_at(caret).map(|r| self.tabs[i].state.doc.slice(r)).unwrap_or_default();
        let analysis = self.project.as_ref().map(|p| p.analysis.clone()).unwrap();
        let roots: Vec<hierarchy::HierarchyNode> = match kind {
            HierarchyKind::Supertypes => hierarchy::supertypes(&analysis, &file, caret).into_iter().collect(),
            HierarchyKind::Subtypes => hierarchy::subtypes(&analysis, &file, caret, &files).into_iter().collect(),
            HierarchyKind::Method => hierarchy::method_hierarchy(&analysis, &file, caret, &files).into_iter().collect(),
            HierarchyKind::Callers => {
                let path = file.path.clone();
                vec![hierarchy::HierarchyNode { name: name.clone(), path, range: self.tabs[i].state.doc.word_range_at(caret).unwrap_or(TextRange::empty(caret)), detail: String::new(), children: hierarchy::callers(&analysis, &file, caret, &files) }]
            }
            HierarchyKind::Callees => {
                let path = file.path.clone();
                vec![hierarchy::HierarchyNode { name: name.clone(), path, range: self.tabs[i].state.doc.word_range_at(caret).unwrap_or(TextRange::empty(caret)), detail: String::new(), children: hierarchy::callees(&analysis, &file, caret) }]
            }
        };
        if roots.is_empty() {
            self.set_status(format!("{}: nothing found at the caret", kind.title()));
            return;
        }
        self.hierarchy_panel.set(kind, format!("{} of {name}", kind.title()), roots);
        if let Some(r) = self.hierarchy_panel.roots.first() {
            let key = (r.path.clone(), r.range);
            self.hierarchy_panel.expanded_calls.insert(key);
        }
        self.bottom = Some(BottomTool::Hierarchy);
    }

    fn expand_call_node(&mut self, path: &Path, range: TextRange, kind: HierarchyKind) {
        let Some(analysis) = self.project.as_ref().map(|p| p.analysis.clone()) else { return };
        let file = match analysis.file_for_path(path) {
            Some(f) => f,
            None => {
                let Ok(text) = std::fs::read_to_string(path) else { return };
                analysis.set_file_text(path, &text);
                let Some(f) = analysis.file_for_path(path) else { return };
                f
            }
        };
        let files = self.project_files();
        let children = match kind {
            HierarchyKind::Callers => hierarchy::callers(&analysis, &file, range.start(), &files),
            HierarchyKind::Callees => hierarchy::callees(&analysis, &file, range.start()),
            _ => Vec::new(),
        };
        self.hierarchy_panel.set_children(&path.to_path_buf(), range, children);
    }

    /// Pushes the active document's text into the analysis immediately (for chained refactorings).
    fn sync_analysis_now(&mut self) {
        let Some(analysis) = self.project.as_ref().map(|p| p.analysis.clone()) else { return };
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let Some(path) = tab.state.path.clone() else { return };
        if tab.state.language == Language::Python && !path.starts_with("<typeshed>") {
            analysis.set_file_text(&path, &tab.state.doc.text());
            tab.state.synced_version = Some(tab.state.doc.version());
        }
    }

    fn analysis_file(&self, i: usize) -> Option<(Arc<Analysis>, Arc<rustpy_semantic::FileInfo>)> {
        let analysis = self.project.as_ref()?.analysis.clone();
        let tab = self.tabs.get(i)?;
        let path = tab.state.path.clone()?;
        // The editor can be a keystroke ahead of the analysis copy (it is synced
        // once per frame); features run right after an edit must see the new text.
        if tab.state.language == Language::Python && tab.state.synced_version != Some(tab.state.doc.version()) && !path.starts_with("<typeshed>") {
            let text = tab.state.doc.text();
            if analysis.file_for_path(&path).is_none_or(|f| *f.text != *text) {
                analysis.set_file_text(&path, &text);
            }
        }
        let file = analysis.file_for_path(&path)?;
        Some((analysis, file))
    }

    /// Records the current position and jumps to `path:range`.
    fn navigate_to(&mut self, path: &Path, range: TextRange) {
        self.mark_nav_jump();
        self.open_file(path);
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            let start = tab.state.doc.clamp(range.start());
            let end = tab.state.doc.clamp(range.end());
            tab.state.reveal_offset(start);
            tab.state.set_carets(vec![crate::editor::Caret::new(start, end)]);
            tab.state.last_op = crate::editor::state::LastOp::Other;
        }
        self.focus_editor = true;
    }

    fn go_to_declaration(&mut self, offset: TextSize) {
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let locs = features::definition_at(&analysis, &file, offset);
        // Already on the declaration: "Go to Declaration or Usages" shows its usages.
        if locs.iter().any(|l| l.path == file.path && l.range.contains_inclusive(offset)) {
            self.show_usages_at(offset);
            return;
        }
        self.navigate_locations(locs, "Cannot find declaration to go to");
    }

    fn open_completion(&mut self, explicit: bool) {
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let tab = &self.tabs[i];
        let caret = tab.state.primary().head();
        let text = tab.state.doc.text();
        let off = usize::from(caret).min(text.len());
        let before = &text[..off];
        let prefix_start = before.rfind(|c: char| !rustpy_core::is_ident_continue(c)).map(|i| i + before[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)).unwrap_or(0);
        let mut items = features::complete(&analysis, &file, caret);
        let prefix = &before[prefix_start..];
        // Live and postfix templates only apply in code (not comments, strings or new names).
        if !prefix.is_empty() && features::completion_context(&text, caret).is_code() {
            if prefix_start > 0 && before.as_bytes()[prefix_start - 1] == b'.' {
                if templates::expression_before_dot(&text, prefix_start - 1).is_some() {
                    for t in templates::matching_postfix(prefix) {
                        items.push(CompletionItem { label: t.key.into(), kind: CompletionKind::Postfix, detail: t.description.to_string(), insert: t.key.to_string(), caret_offset: None, priority: 200 });
                    }
                }
            } else {
                let ctx = self.template_context(i);
                for t in self.templates.iter().filter(|t| t.abbreviation.starts_with(prefix) && t.applies_in(ctx) && !t.is_surround()) {
                    items.push(CompletionItem { label: t.abbreviation.clone().into(), kind: CompletionKind::Template, detail: t.description.clone(), insert: t.abbreviation.clone(), caret_offset: None, priority: 150 });
                }
            }
        }
        let prefs = &self.settings.completion;
        let cs = rustpy_semantic::completion2::CompletionSettings { show_as_you_type: prefs.show_as_you_type, case_sensitive: prefs.case_sensitive, match_middle: prefs.match_middle, hide_used: prefs.hide_used };
        let items = if prefix.is_empty() { items } else { rustpy_semantic::completion2::filter_items(items, prefix, &cs) };
        let items = rank_by_usage(items, prefix, &self.completion_stats);
        // Second press of Ctrl+Space: add importable names from the project and the stdlib.
        let mut imports: Vec<Option<(String, String)>> = vec![None; items.len()];
        let mut items = items;
        // (Also when the first press found nothing and the lookup stayed closed.)
        let second_press = self.completion.explicit && (self.completion.visible || (self.completion.doc_version == tab.state.doc.version() && self.completion.caret == caret));
        if explicit && second_press && !prefix.is_empty() {
            let files = self.project_files();
            for ic in rustpy_semantic::completion2::second_press_complete(&analysis, &file, caret, &files) {
                items.push(ic.item);
                imports.push(Some((ic.module, ic.name)));
            }
        }
        if std::env::var("RUSTPY_DEBUG_COMPLETION").is_ok() {
            log::info!("debug-completion: open explicit={explicit} prefix={prefix:?} prefix_start={prefix_start} caret={caret:?} first={:?}", items.iter().take(3).map(|i| (i.label.to_string(), i.insert.clone())).collect::<Vec<_>>());
        }
        self.completion = CompletionPopup { visible: !items.is_empty(), items, imports, selected: 0, prefix_start: TextSize::new(prefix_start as u32), doc_version: tab.state.doc.version(), caret: tab.state.primary().head(), rect: None, explicit };
        if explicit && !self.completion.visible {
            self.set_status("No suggestions");
        }
    }

    /// Whether the lookup may open by itself while typing: Settings › Code
    /// Completion › "Show suggestions as you type" is on and the caret is in
    /// code (not in a comment, string, number or a name being defined).
    fn completion_auto_popup_allowed(&self, i: usize) -> bool {
        let Some(tab) = self.tabs.get(i) else { return false };
        self.settings.completion.show_as_you_type && features::completion_context(&tab.state.doc.text(), tab.state.primary().head()).allows_auto_popup()
    }

    /// Ctrl+Shift+Space: completion ranked by the expected type at the caret.
    fn open_smart_completion(&mut self) {
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let tab = &self.tabs[i];
        let caret = tab.state.primary().head();
        let text = tab.state.doc.text();
        let off = usize::from(caret).min(text.len());
        let before = &text[..off];
        let prefix_start = before.rfind(|c: char| !rustpy_core::is_ident_continue(c)).map(|i| i + before[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)).unwrap_or(0);
        let items = rustpy_semantic::completion2::smart_complete(&analysis, &file, caret);
        let n = items.len();
        self.completion = CompletionPopup { visible: n > 0, items, imports: vec![None; n], selected: 0, prefix_start: TextSize::new(prefix_start as u32), doc_version: tab.state.doc.version(), caret: tab.state.primary().head(), rect: None, explicit: true };
        if n == 0 {
            self.set_status("No smart suggestions here");
        }
    }

    /// Inserts the selected lookup item. `replace` (Tab) also replaces the rest
    /// of the identifier after the caret, as in PyCharm.
    fn accept_completion(&mut self, replace: bool) {
        let Some(item) = self.completion.items.get(self.completion.selected).cloned() else { return };
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let caret = tab.state.primary().head();
        let start = self.completion.prefix_start.min(caret);
        let mut end = caret;
        if replace {
            while let Some(c) = tab.state.doc.char_at(end).filter(|c| rustpy_core::is_ident_continue(*c)) {
                end += TextSize::of(c);
            }
        }
        let range = TextRange::new(start, end);
        // "Insert parentheses when completing callables"; no second `(` before an existing one.
        let (insert, caret_offset) = features::insert_text_for(&item, self.settings.completion.insert_parentheses, tab.state.doc.char_at(end));
        if let Some(Some((module, name))) = self.completion.imports.get(self.completion.selected).cloned() {
            // Auto-import: insert the symbol and the import statement together.
            self.completion.visible = false;
            if let Some(i) = self.active {
                if let Some((_, file)) = self.analysis_file(i) {
                    let (irange, itext) = rustpy_semantic::completion2::import_edit_for(&file, &module, &name);
                    let mut edits = vec![(range, insert.clone())];
                    if !itext.is_empty() {
                        edits.push((irange, itext));
                    }
                    self.tabs[i].state.apply_text_edits(edits, "Complete with import");
                    let label = if name.is_empty() { format!("import {module}") } else { format!("from {module} import {name}") };
                    self.set_status(format!("Added {label}"));
                }
            }
            return;
        }
        if item.kind == CompletionKind::Template {
            self.completion.visible = false;
            if let Some(t) = self.templates.iter().find(|t| t.abbreviation == item.label.as_str()).cloned() {
                self.expand_template(&t, range, None);
            }
            return;
        }
        if item.kind == CompletionKind::Postfix {
            self.completion.visible = false;
            self.apply_postfix(&item.insert, usize::from(start).saturating_sub(1));
            return;
        }
        if std::env::var("RUSTPY_DEBUG_COMPLETION").is_ok() {
            log::info!("debug-completion: accept {:?} insert={:?} range={:?} caret={:?} text_before={:?}", item.label, item.insert, range, caret, tab.state.doc.slice(TextRange::new(TextSize::new(0), caret)));
        }
        *self.completion_stats.entry(item.label.to_string()).or_insert(0) += 1;
        save_completion_stats(&self.completion_stats);
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let new_caret = start + TextSize::new(caret_offset.unwrap_or(insert.len()) as u32);
        tab.state.apply(vec![rustpy_text::Edit::replace(range, insert)], vec![crate::editor::Caret::at(new_caret)], rustpy_text::EditGroup::Separate, Some("Complete"));
        tab.state.last_op = crate::editor::state::LastOp::Other;
        self.completion.visible = false;
    }

    /// Statement context when only whitespace precedes the word at the caret on its line.
    fn template_context(&self, i: usize) -> TemplateContext {
        let tab = &self.tabs[i];
        let caret = tab.state.primary().head();
        let line = tab.state.doc.line_of(caret);
        let lr = tab.state.doc.line_range(line);
        let before = tab.state.doc.slice(TextRange::new(lr.start(), caret.max(lr.start())));
        let head = before.trim_end_matches(|c: char| rustpy_core::is_ident_continue(c));
        if head.trim().is_empty() {
            TemplateContext::Statement
        } else {
            TemplateContext::Expression
        }
    }

    fn expand_context(&mut self, i: usize, at: TextSize, selection: Option<String>) -> ExpandContext {
        let tab = &mut self.tabs[i];
        let line = tab.state.doc.line_of(at);
        let text = tab.state.doc.line_text(line);
        let indent: String = text.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let file_name = tab.state.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "untitled.py".into());
        let (class_name, function_name) = {
            let crumbs = crate::editor::syntax_support::breadcrumbs(tab.state.syntax(), at);
            let class_name = crumbs.iter().rev().find(|(c, _)| !c.ends_with(')')).map(|(c, _)| c.clone());
            let function_name = crumbs.iter().rev().find(|(c, _)| c.ends_with(')')).map(|(c, _)| c.trim_end_matches("()").to_string());
            (class_name, function_name)
        };
        ExpandContext { indent, selection, file_name, class_name, function_name, user: std::env::var("USER").unwrap_or_else(|_| "user".into()), clipboard: None, line_number: line + 1 }
    }

    /// Replaces `replace` with the expanded template and starts a tab-stop session.
    fn expand_template(&mut self, t: &LiveTemplate, replace: TextRange, selection: Option<String>) {
        let Some(i) = self.active else { return };
        let ctx = self.expand_context(i, replace.start(), selection);
        let exp = templates::expand(t, &ctx);
        let base = usize::from(replace.start());
        let tab = &mut self.tabs[i];
        let mut vars: Vec<(String, Vec<TextRange>)> = Vec::new();
        for (s, e, name) in &exp.tab_stops {
            let r = TextRange::new(TextSize::new((base + s) as u32), TextSize::new((base + e) as u32));
            if let Some(v) = vars.iter_mut().find(|(n, _)| n == name) {
                v.1.push(r);
            } else {
                vars.push((name.clone(), vec![r]));
            }
        }
        let end = TextSize::new((base + exp.end_offset.unwrap_or(exp.text.len())) as u32);
        let caret = match vars.first().and_then(|v| v.1.first()) {
            Some(r) => crate::editor::Caret::new(r.start(), r.end()),
            None => crate::editor::Caret::at(end),
        };
        tab.state.apply(vec![rustpy_text::Edit::replace(replace, exp.text.clone())], vec![caret], rustpy_text::EditGroup::Separate, Some("Live template"));
        tab.state.last_op = crate::editor::state::LastOp::Other;
        self.template_session = if vars.is_empty() { None } else { Some(TemplateSession { tab_id: tab.view.id, vars, idx: 0, end, version: tab.state.doc.version() }) };
        self.focus_editor = true;
    }

    fn apply_postfix(&mut self, key: &str, dot_off: usize) {
        let Some(i) = self.active else { return };
        let tab = &mut self.tabs[i];
        let text = tab.state.doc.text();
        let line = tab.state.doc.line_of(TextSize::new(dot_off as u32));
        let lt = tab.state.doc.line_text(line);
        let indent: String = lt.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        if let Some(r) = templates::apply_postfix(&text, dot_off, key, &indent) {
            let caret = r.edit_range.start() + TextSize::new(r.caret as u32);
            tab.state.apply(vec![rustpy_text::Edit::replace(r.edit_range, r.text.clone())], vec![crate::editor::Caret::at(caret)], rustpy_text::EditGroup::Separate, Some("Postfix completion"));
            tab.state.last_op = crate::editor::state::LastOp::Other;
        }
    }

    /// Applies file operations from multi-file refactorings (edits to open tabs or disk, create/move/delete).
    fn apply_file_ops(&mut self, ops: Vec<rustpy_semantic::refactor2::FileOp>, title: &str) {
        use rustpy_semantic::refactor2::FileOp;
        let mut touched = 0;
        let touched_paths = refactor_ui::file_op_paths(&ops);
        let mut failed: Vec<String> = Vec::new();
        for op in ops {
            match op {
                FileOp::Edit(path, edits) => {
                    if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) {
                        self.snapshot(i, &format!("Before {title}"));
                        self.tabs[i].state.apply_text_edits(edits, title);
                    } else {
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            crate::history_store::snapshot_text(&crate::history_store::base_dir(), self.project.as_ref().map(|p| p.root.as_path()), &path, &text, &format!("Before {title}"));
                        }
                        if let Err(e) = refactor_ui::edit_closed_file(&path, &edits) {
                            failed.push(e);
                            continue;
                        }
                    }
                    touched += 1;
                }
                FileOp::Create(path, text) => {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(&path, text);
                    touched += 1;
                }
                FileOp::Move(from, to) => {
                    if let Some(parent) = to.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if std::fs::rename(&from, &to).is_ok() {
                        // Tabs of the moved file, or of files inside a moved package.
                        for t in &mut self.tabs {
                            if let Some(rest) = t.state.path.as_ref().and_then(|p| p.strip_prefix(&from).ok()).map(Path::to_path_buf) {
                                t.state.path = Some(if rest.as_os_str().is_empty() { to.clone() } else { to.join(rest) });
                                t.state.synced_version = None;
                            }
                        }
                        self.nav.history.rename_file(&from, Some(&to));
                        touched += 1;
                    }
                }
                FileOp::Delete(path) => {
                    self.snapshot_before_delete(std::slice::from_ref(&path));
                    let idxs: Vec<usize> = self.tabs.iter().enumerate().filter(|(_, t)| t.state.path.as_ref().is_some_and(|p| p.starts_with(&path))).map(|(i, _)| i).collect();
                    for i in idxs.into_iter().rev() {
                        self.close_tab(i);
                    }
                    let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                    touched += 1;
                }
            }
        }
        if let Some(p) = &mut self.project {
            p.tree.invalidate_all();
        }
        self.invalidate_analysis_paths(&touched_paths);
        self.reload_changed_files();
        self.sync_analysis_now();
        if failed.is_empty() {
            self.set_status(format!("{title}: {touched} file operation(s) applied"));
        } else {
            self.set_status(format!("{title}: {touched} file operation(s) applied; not changed: {}", failed.join("; ")));
        }
    }

    fn apply_multi(&mut self, r: Result<rustpy_semantic::refactor2::MultiFileRefactoring, String>) {
        match r {
            Ok(m) => {
                let ops = m.changes.into_iter().map(|(p, e)| rustpy_semantic::refactor2::FileOp::Edit(p, e)).collect();
                let title = m.title.clone();
                self.apply_file_ops(ops, &title);
            }
            Err(e) => self.set_status(format!("Cannot refactor: {e}")),
        }
    }

    /// Opens the member chooser for Pull Up / Push Down / Extract Superclass.
    fn open_member_refactoring(&mut self, kind: MemberRefactoring) {
        let Some(i) = self.active else { return };
        self.sync_analysis_now();
        let Some((analysis, file)) = self.analysis_file(i) else {
            self.set_status("Refactorings are available for Python files in a project");
            return;
        };
        let caret = self.tabs[i].state.primary().head();
        let Some(class) = hierarchy::class_at(&analysis, &file, caret) else {
            self.set_status("Place the caret inside a class");
            return;
        };
        let inf = rustpy_semantic::infer::Inferer::new(&analysis);
        let members: Vec<(String, bool)> = inf.class_info(&class).map(|info| info.members.keys().filter(|k| !k.starts_with("__") || k.as_str() == "__init__").map(|k| (k.to_string(), false)).collect()).unwrap_or_default();
        let bases: Vec<String> = inf.mro(&class).iter().skip(1).filter(|b| b.name.as_str() != "object").map(|b| b.name.to_string()).collect();
        if members.is_empty() {
            self.set_status("The class has no members to move");
            return;
        }
        let target = bases.first().cloned().unwrap_or_default();
        self.dialog = Dialog::Members { kind, class_offset: class.range.start(), members, bases, target, new_name: "Base".into(), error: None };
    }

    /// Applies a refactoring result: edits, then an in-place rename session on the new name.
    fn apply_refactoring(&mut self, r: Result<Refactoring, String>) {
        match r {
            Ok(r) => {
                let title = r.title.clone();
                if let Some(i) = self.active {
                    self.snapshot(i, &format!("Before {title}"));
                }
                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                    tab.state.apply_text_edits(r.edits.clone(), &title);
                    if !r.rename_ranges.is_empty() {
                        let carets: Vec<crate::editor::Caret> = r.rename_ranges.iter().map(|rr| crate::editor::Caret::new(rr.start(), rr.end())).collect();
                        tab.state.set_carets(carets);
                        tab.state.last_op = crate::editor::state::LastOp::Other;
                        self.set_status(format!("{title}: type to rename `{}` (Esc to finish)", r.name));
                    } else {
                        self.set_status(title);
                    }
                }
                self.focus_editor = true;
            }
            Err(e) => self.set_status(format!("Cannot refactor: {e}")),
        }
    }

    fn run_extract(&mut self, kind: ExtractKind, range: TextRange) {
        // Asks "this occurrence / all occurrences" first when the expression repeats.
        self.run_extract_with(kind, range, None);
    }

    /// Extract Variable/Constant/Field/Parameter: uses the selection, or offers the expressions around the caret.
    fn start_extract(&mut self, kind: ExtractKind) {
        let Some(i) = self.active else { return };
        let Some((_, file)) = self.analysis_file(i) else {
            self.set_status("Refactorings are available for Python files in a project");
            return;
        };
        let k = self.tabs[i].state.primary();
        if k.has_selection() {
            self.run_extract(kind, k.range());
            return;
        }
        let cands = refactor::expression_candidates(&file, k.head());
        match cands.len() {
            0 => self.set_status("Cannot find an expression to extract at the caret"),
            1 => self.run_extract(kind, cands[0]),
            _ => {
                let text = self.tabs[i].state.doc.text();
                let items: Vec<(String, String)> = cands.iter().enumerate().map(|(n, r)| {
                    let mut t = text[usize::from(r.start())..usize::from(r.end())].replace('\n', " ");
                    if t.chars().count() > 70 {
                        t = t.chars().take(67).collect();
                        t.push('…');
                    }
                    (format!("{}", n + 1), t)
                }).collect();
                self.extract_candidates = cands;
                self.choice = Some(ChoicePopup { kind: ChoiceKind::Extract(kind), title: "Select the expression to extract".into(), items, selected: 0 });
            }
        }
    }

    fn open_refactor_this(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else { return };
        let has_sel = tab.state.primary().has_selection();
        let mut items: Vec<(String, String)> = vec![("Rename…".into(), "Shift+F6".into()), ("Extract Variable…".into(), "Ctrl+Alt+V".into()), ("Extract Constant…".into(), "Ctrl+Alt+C".into()), ("Extract Field…".into(), "Ctrl+Alt+F".into()), ("Extract Parameter…".into(), "Ctrl+Alt+P".into())];
        if has_sel {
            items.push(("Extract Method…".into(), "Ctrl+Alt+M".into()));
        }
        items.push(("Inline…".into(), "Ctrl+Alt+N".into()));
        items.push(("Change Signature…".into(), "Ctrl+F6".into()));
        items.push(("Move…".into(), "F6".into()));
        items.push(("Safe Delete…".into(), "Alt+Delete".into()));
        self.choice = Some(ChoicePopup { kind: ChoiceKind::RefactorThis, title: "Refactor This".into(), items, selected: 0 });
    }

    /// Navigate → Show Diagram: UML class diagram of the active file (plus direct bases from other files).
    fn show_diagram(&mut self) {
        let Some(i) = self.active else { return };
        self.sync_analysis_now();
        let Some((analysis, file)) = self.analysis_file(i) else {
            self.set_status("Show Diagram works for Python files in a project");
            return;
        };
        use rustpy_syntax::SyntaxKind;
        let inf = rustpy_semantic::infer::Inferer::new(&analysis);
        let root = file.parse.syntax_node();
        let mut classes: Vec<DiagramClass> = Vec::new();
        let mut queue: Vec<rustpy_semantic::types::ClassRef> = Vec::new();
        for node in root.descendants().filter(|n| n.kind() == SyntaxKind::CLASS_DEF) {
            if let Some(def) = rustpy_syntax::ast::ClassDef::cast(node.clone()) {
                queue.push(rustpy_semantic::types::ClassRef { file: file.id, range: node.text_range(), name: def.name_text().into() });
            }
        }
        let mut seen: Vec<rustpy_semantic::types::ClassRef> = Vec::new();
        while let Some(c) = queue.pop() {
            if seen.contains(&c) || seen.len() > 60 {
                continue;
            }
            seen.push(c.clone());
            let Some(info) = inf.class_info(&c) else { continue };
            let Some(cfile) = analysis.file(c.file) else { continue };
            let mut bases = Vec::new();
            for (bc, _) in inf.mro_with_args(&c, &[]).into_iter().skip(1).take(8) {
                // Direct bases only: those whose MRO is the tail of ours.
                let direct = info.base_exprs.iter().any(|r| cfile.text.get(usize::from(r.start())..usize::from(r.end())).is_some_and(|t| t.trim_end_matches(']').rsplit(['.', '[']).next().is_some_and(|n| n == bc.name.as_str()) || t == bc.name.as_str()));
                if direct && bc.name.as_str() != "object" {
                    bases.push(bc.name.to_string());
                    if cfile.path == file.path || !cfile.path.starts_with("<typeshed>") {
                        queue.push(bc.clone());
                    }
                }
            }
            let mut fields = Vec::new();
            let mut methods = Vec::new();
            for (name, m) in info.members.iter() {
                match m.kind {
                    rustpy_semantic::classes::MemberKind::Method | rustpy_semantic::classes::MemberKind::StaticMethod | rustpy_semantic::classes::MemberKind::ClassMethod => methods.push(name.to_string()),
                    rustpy_semantic::classes::MemberKind::NestedClass => {}
                    _ => fields.push(name.to_string()),
                }
            }
            let name_range = {
                let r = cfile.parse.syntax_node();
                r.covering_element(c.range).into_node().and_then(|n| n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == SyntaxKind::IDENT).map(|t| t.text_range())).unwrap_or(c.range)
            };
            classes.push(DiagramClass { name: c.name.to_string(), path: cfile.path.clone(), range: name_range, bases, fields, methods });
        }
        if classes.is_empty() {
            self.set_status("No classes in this file");
            return;
        }
        let title = format!("Classes in {}", self.tabs[i].state.title());
        self.diagram_panel.set(title, classes);
        self.bottom = Some(BottomTool::Diagram);
    }

    /// Code → Update Copyright: inserts or refreshes the copyright header comment.
    fn update_copyright(&mut self) {
        if !self.settings.copyright.enabled {
            self.set_status("Enable the copyright notice in Settings › Editor › Code Style");
            return;
        }
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let project = self.project.as_ref().map(|p| p.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).unwrap_or_default();
        let file = tab.state.title();
        let now = chrono::Local::now();
        let text = self.settings.copyright.text.replace("$today.year", &now.format("%Y").to_string()).replace("$today.date", &now.format("%Y-%m-%d").to_string()).replace("$project", &project).replace("$user", &std::env::var("USER").unwrap_or_else(|_| "user".into())).replace("$file", &file);
        let header: String = text.lines().map(|l| format!("# {l}")).collect::<Vec<_>>().join("\n") + "\n";
        let doc_text = tab.state.doc.text();
        // Replace an existing header block (leading comment lines containing "Copyright").
        let mut end = 0usize;
        let mut has_old = false;
        for line in doc_text.lines() {
            if line.starts_with('#') {
                if line.contains("Copyright") || line.contains("copyright") {
                    has_old = true;
                }
                end += line.len() + 1;
            } else {
                break;
            }
        }
        let (range, new_text) = if has_old { (TextRange::new(TextSize::new(0), TextSize::new(end.min(doc_text.len()) as u32)), header) } else { (TextRange::new(TextSize::new(0), TextSize::new(0)), format!("{header}\n")) };
        if doc_text.get(usize::from(range.start())..usize::from(range.end())) == Some(new_text.trim_end_matches('\n')) {
            self.set_status("Copyright is up to date");
            return;
        }
        let carets = tab.state.carets.clone();
        tab.state.apply(vec![rustpy_text::Edit::replace(range, new_text)], carets, rustpy_text::EditGroup::Separate, Some("Update copyright"));
        self.set_status("Copyright updated");
    }

    /// Image viewer tab: zoom, checkerboard background, size info.
    fn image_viewer(&mut self, ui: &mut egui::Ui, i: usize) {
        let theme = self.theme.clone();
        let ctx = ui.ctx().clone();
        let Some(img) = self.tabs[i].image.as_mut() else { return };
        if img.texture.is_none() {
            let color = egui::ColorImage::from_rgba_unmultiplied(img.size, &img.rgba);
            img.texture = Some(ctx.load_texture(format!("image-{i}"), color, egui::TextureOptions::LINEAR));
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{} × {} px", img.size[0], img.size[1])).color(theme.text_dim));
            if ui.button("−").clicked() {
                img.zoom = (img.zoom / 1.25).max(0.05);
            }
            ui.label(format!("{:.0}%", img.zoom * 100.0));
            if ui.button("+").clicked() {
                img.zoom = (img.zoom * 1.25).min(32.0);
            }
            if ui.button("1:1").clicked() {
                img.zoom = 1.0;
            }
            if ui.button("Fit").clicked() {
                let avail = ui.available_size();
                let fit = (avail.x.max(1.0) / img.size[0].max(1) as f32).min(600.0 / img.size[1].max(1) as f32);
                img.zoom = fit.clamp(0.05, 8.0);
            }
            ui.checkbox(&mut img.checkerboard, "Chessboard");
        });
        ui.separator();
        let zoom = img.zoom;
        let checker = img.checkerboard;
        let size = egui::Vec2::new(img.size[0] as f32 * zoom, img.size[1] as f32 * zoom);
        let tex = img.texture.clone().unwrap();
        egui::ScrollArea::both().id_salt(("image_view", i)).auto_shrink([false, false]).show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(size.max(ui.available_size()), Sense::hover());
            let img_rect = Rect::from_min_size(rect.min, size);
            if checker {
                let cell = 12.0;
                let painter = ui.painter().with_clip_rect(img_rect);
                let (c1, c2) = (Color32::from_gray(0x66), Color32::from_gray(0x99));
                let mut y = img_rect.top();
                let mut row = 0;
                while y < img_rect.bottom() {
                    let mut x = img_rect.left();
                    let mut col = 0;
                    while x < img_rect.right() {
                        painter.rect_filled(Rect::from_min_size(Pos2::new(x, y), Vec2::splat(cell)), 0.0, if (row + col) % 2 == 0 { c1 } else { c2 });
                        x += cell;
                        col += 1;
                    }
                    y += cell;
                    row += 1;
                }
            }
            ui.painter().image(tex.id(), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        });
        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
        if ui.input(|i| i.modifiers.ctrl) && wheel != 0.0 {
            if let Some(img) = self.tabs[i].image.as_mut() {
                img.zoom = (img.zoom * if wheel > 0.0 { 1.1 } else { 0.9 }).clamp(0.05, 32.0);
            }
        }
    }

    /// Detached editor tab rendered in its own OS window.
    fn detached_window(&mut self, ctx: &egui::Context) {
        let Some(i) = self.detached else { return };
        if i >= self.tabs.len() {
            self.detached = None;
            return;
        }
        let title = format!("{} – RustPy", self.tabs[i].state.title());
        let theme = self.theme.clone();
        let opts = self.edit_options();
        let font_size = self.font_size();
        let keymap = self.keymap.clone();
        let tab_path = self.tabs[i].state.path.clone();
        let bp_lines = self.breakpoint_lines(tab_path.as_deref());
        let bm_lines = self.bookmark_lines(tab_path.as_deref());
        let run_lines = self.run_lines(i);
        let mut reattach = false;
        let vp_id = egui::ViewportId::from_hash_of(("detached", i));
        ctx.show_viewport_immediate(vp_id, egui::ViewportBuilder::default().with_title(title).with_inner_size([900.0, 600.0]), |ctx, _class| {
            if ctx.input(|i| i.viewport().close_requested()) {
                reattach = true;
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(rgb(self.scheme.editor.background))).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tab_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()).color(theme.text_dim).small());
                    if ui.small_button("Reattach").clicked() {
                        reattach = true;
                    }
                });
                let keyboard = self.editor_keyboard();
                let scheme = &self.scheme;
                let settings = &self.settings.editor;
                let tab = &mut self.tabs[i];
                let cfg = ViewConfig { scheme, theme: &theme, settings, opts: &opts, keymap: &keymap, font_size, search_highlights: &[], request_focus: false, run_lines: &run_lines, line_changes: &[], breakpoints: &bp_lines, exec_line: None, bookmarks: &bm_lines, annotations: None, coverage: &[], keyboard };
                let _ = view::show(ui, &mut tab.state, &mut tab.view, &cfg);
            });
        });
        if reattach {
            self.detached = None;
            self.active = Some(i);
            self.focus_editor = true;
        }
    }

    /// Sends the HTTP request whose block contains `line` of tab `i`.
    fn run_http_at(&mut self, i: usize, line: usize) {
        let tab = &self.tabs[i];
        if tab.state.language != Language::Http {
            self.set_status("Run HTTP Request works in .http files");
            return;
        }
        let text = tab.state.doc.text();
        let path = tab.state.path.clone().unwrap_or_else(|| PathBuf::from("untitled.http"));
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        self.http_panel.set_file(&path, &text);
        if self.http_panel.run_at_line(&text, line, &root).is_none() && self.http_panel.is_running() {
            self.bottom = Some(BottomTool::HttpClient);
        } else {
            self.set_status("No request at this line");
        }
    }

    fn docstring_format(&self) -> rustpy_semantic::docstrings::DocstringFormat {
        use rustpy_semantic::docstrings::DocstringFormat as F;
        match self.settings.docstring_format.as_str() {
            "plain" => F::Plain,
            "rest" => F::ReStructuredText,
            "epytext" => F::Epytext,
            "google" => F::Google,
            "numpy" => F::NumPy,
            _ => {
                // Auto-detect from the active file.
                self.active.and_then(|i| self.tabs.get(i)).map(|t| rustpy_semantic::docstrings::detect(&t.state.doc.text())).map(|f| if f == F::Plain { F::ReStructuredText } else { f }).unwrap_or(F::ReStructuredText)
            }
        }
    }

    /// Code → Generate Docstring: inserts a stub for the function at the caret (or completes a missing parameter list).
    fn generate_docstring(&mut self) {
        let Some(i) = self.active else { return };
        self.sync_analysis_now();
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let caret = self.tabs[i].state.primary().head();
        let fmt = self.docstring_format();
        let result = rustpy_semantic::docstrings::generate(&analysis, &file, caret, fmt).or_else(|| rustpy_semantic::docstrings::update(&analysis, &file, caret, fmt));
        match result {
            Some((range, text)) => {
                let start = range.start();
                let tab = &mut self.tabs[i];
                tab.state.apply(vec![rustpy_text::Edit::replace(range, text.clone())], vec![crate::editor::Caret::at(start + TextSize::new(3.min(text.len()) as u32))], rustpy_text::EditGroup::Separate, Some("Generate docstring"));
                tab.state.last_op = crate::editor::state::LastOp::Other;
                self.set_status(format!("Docstring stub inserted ({})", fmt.label()));
            }
            None => self.set_status("Place the caret inside a function without a docstring (or with missing parameters)"),
        }
    }

    /// Expands `$FilePath$`-style macros of External Tools / File Watchers.
    fn expand_macros(&self, text: &str, file: Option<&Path>) -> String {
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let line = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.state.doc.line_of(t.state.primary().head()) + 1).unwrap_or(1);
        let interp_dir = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).and_then(|i| i.path.parent().map(|d| d.display().to_string())).unwrap_or_default();
        let f = file.map(|p| p.to_path_buf()).unwrap_or_default();
        text.replace("$FilePath$", &f.display().to_string())
            .replace("$FileDir$", &f.parent().map(|d| d.display().to_string()).unwrap_or_default())
            .replace("$FileNameWithoutExtension$", &f.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            .replace("$FileName$", &f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            .replace("$ProjectFileDir$", &root.display().to_string())
            .replace("$LineNumber$", &line.to_string())
            .replace("$PyInterpreterDirectory$", &interp_dir)
    }

    /// Runs an external tool (or file watcher command) in the Run tool window via a shell script.
    fn run_external(&mut self, name: &str, program: &str, arguments: &str, working_dir: &str, file: Option<&Path>, show_console: bool) {
        if self.safe_mode {
            self.set_status("Safe mode: external tools are disabled until the project is trusted");
            return;
        }
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let program = self.expand_macros(program, file);
        let args = self.expand_macros(arguments, file);
        let cwd = self.expand_macros(working_dir, file);
        let cwd = if cwd.trim().is_empty() { root.clone() } else { PathBuf::from(cwd.trim()) };
        let dir = Settings::config_dir().join("tools");
        let _ = std::fs::create_dir_all(&dir);
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
        let script = dir.join(format!("{safe}.sh"));
        if std::fs::write(&script, format!("#!/bin/sh\nexec {program} {args}\n")).is_err() {
            self.set_status("Cannot write the tool script");
            return;
        }
        let cfg = RunConfig { name: name.to_string(), kind: rustpy_run::RunConfigKind::ShellScript { script }, working_dir: Some(cwd), temporary: true, ..Default::default() };
        let prev = self.bottom;
        self.run_config(cfg);
        if !show_console {
            self.bottom = prev;
        }
    }

    fn run_file_watchers(&mut self, path: &Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let watchers: Vec<rustpy_settings::FileWatcher> = self.settings.file_watchers.iter().filter(|w| w.enabled && rustpy_settings::editorconfig::glob_match(&w.pattern, &name)).cloned().collect();
        for w in watchers {
            self.run_external(&format!("File watcher: {}", w.name), &w.program, &w.arguments, "", Some(path), false);
        }
    }

    /// Code → Code Cleanup: safe quick fixes, optimize imports, reformat.
    fn code_cleanup(&mut self) {
        let Some(i) = self.active else { return };
        if self.tabs[i].state.language != Language::Python {
            self.set_status("Code Cleanup is available for Python files");
            return;
        }
        self.snapshot(i, "Before Code Cleanup");
        self.sync_analysis_now();
        const SAFE: &[&str] = &["PyUnusedImports", "PyRedundantParentheses", "PyNegatedIn", "PyChainedComparisons", "PyLenZeroCheck", "PyIsLiteral", "PyRaiseNotImplemented", "PyBroadException", "PyAssertTuple", "PyComprehensionInCollectionCall", "PEP8:E711", "PEP8:E712", "PEP8:W291", "PEP8:W293"];
        let mut applied = 0;
        for _round in 0..3 {
            let Some((analysis, file)) = self.analysis_file(i) else { break };
            let opts = InspectionOptions { max_line_length: self.settings.editor.right_margin, ..Default::default() };
            let problems = inspections::inspect(&analysis, &file, &opts);
            let mut edits: Vec<(TextRange, String)> = Vec::new();
            for p in problems {
                let code = p.diagnostic.code.to_string();
                if !SAFE.iter().any(|c| code.starts_with(c)) {
                    continue;
                }
                let Some(fix) = p.fixes.first() else { continue };
                if fix.edits.iter().any(|(r, _)| edits.iter().any(|(e, _)| e.intersect(*r).is_some_and(|x| !x.is_empty()) || e.start() == r.start())) {
                    continue;
                }
                edits.extend(fix.edits.iter().cloned());
            }
            if edits.is_empty() {
                break;
            }
            applied += edits.len();
            self.tabs[i].state.apply_text_edits(edits, "Code Cleanup");
            self.sync_analysis_now();
        }
        if let Some((_, file)) = self.analysis_file(i) {
            let edits = inspections::optimize_imports(&file);
            if !edits.is_empty() {
                applied += edits.len();
                self.tabs[i].state.apply_text_edits(edits, "Optimize imports");
                self.sync_analysis_now();
            }
        }
        self.reformat_code();
        self.set_status(format!("Code Cleanup: {applied} fix(es) applied, imports optimized, code reformatted"));
    }

    /// Edit → Fill Paragraph: re-wraps the comment block or docstring paragraph at the caret.
    fn fill_paragraph(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let margin = self.settings.editor.right_margin.max(40);
        let caret = tab.state.primary().head();
        let line = tab.state.doc.line_of(caret);
        let text_of = |l: usize| tab.state.doc.line_text(l);
        let cur = text_of(line);
        let trimmed = cur.trim_start();
        let indent: String = cur.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let is_comment = trimmed.starts_with('#');
        let prefix = if is_comment { "# " } else { "" };
        let is_para_line = |l: &str| {
            let t = l.trim_start();
            if is_comment { t.starts_with('#') && !t.trim_start_matches('#').trim().is_empty() } else { !t.is_empty() && !t.starts_with('#') && !t.starts_with("\"\"\"") && !t.ends_with("\"\"\"") }
        };
        if !is_para_line(&cur) {
            self.set_status("Place the caret inside a comment block or docstring paragraph");
            return;
        }
        let (mut start, mut end) = (line, line);
        while start > 0 && is_para_line(&text_of(start - 1)) {
            start -= 1;
        }
        let n = tab.state.doc.line_count();
        while end + 1 < n && is_para_line(&text_of(end + 1)) {
            end += 1;
        }
        let mut words: Vec<String> = Vec::new();
        for l in start..=end {
            let t = text_of(l);
            let body = if is_comment { t.trim_start().trim_start_matches('#').trim().to_string() } else { t.trim().to_string() };
            words.extend(body.split_whitespace().map(|w| w.to_string()));
        }
        let width = margin.saturating_sub(indent.len() + prefix.len()).max(20);
        let mut lines: Vec<String> = Vec::new();
        let mut curline = String::new();
        for w in words {
            if !curline.is_empty() && curline.len() + 1 + w.len() > width {
                lines.push(std::mem::take(&mut curline));
            }
            if !curline.is_empty() {
                curline.push(' ');
            }
            curline.push_str(&w);
        }
        if !curline.is_empty() {
            lines.push(curline);
        }
        let new_text = lines.iter().map(|l| format!("{indent}{prefix}{l}")).collect::<Vec<_>>().join("\n");
        let range = TextRange::new(tab.state.doc.line_range(start).start(), tab.state.doc.line_range(end).end());
        let caret_new = range.start();
        tab.state.apply(vec![rustpy_text::Edit::replace(range, new_text)], vec![crate::editor::Caret::at(caret_new)], rustpy_text::EditGroup::Separate, Some("Fill paragraph"));
        tab.state.last_op = crate::editor::state::LastOp::Other;
    }

    /// Ctrl+Alt+L: PEP 8 / Black-style reformat of the selection or the whole file.
    fn reformat_code(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        if tab.state.language != Language::Python {
            self.set_status("Reformat Code is available for Python files only");
            return;
        }
        let text = tab.state.doc.text();
        let cs = self.settings.code_style.clone();
        if cs.formatter != "builtin" {
            let interp = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.path.clone()).unwrap_or_else(|| PathBuf::from("python3"));
            let mut args: Vec<String> = vec!["-m".into(), cs.formatter.clone()];
            match cs.formatter.as_str() {
                "black" => args.extend(["-q".into(), "-".into()]),
                "ruff" => args.extend(["format".into(), "-".into()]),
                "autopep8" => args.push("-".into()),
                "yapf" => {}
                _ => {}
            }
            args.extend(cs.formatter_args.split_whitespace().map(|s| s.to_string()));
            use std::io::Write;
            let mut child = match std::process::Command::new(&interp).args(&args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn() {
                Ok(c) => c,
                Err(e) => {
                    self.set_status(format!("Cannot run {}: {e}", cs.formatter));
                    return;
                }
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            match child.wait_with_output() {
                Ok(out) if out.status.success() => {
                    let formatted = String::from_utf8_lossy(&out.stdout).to_string();
                    if formatted != text && !formatted.is_empty() {
                        let whole = TextRange::new(TextSize::new(0), tab.state.doc.len());
                        let carets = tab.state.carets.clone();
                        tab.state.apply(vec![rustpy_text::Edit::replace(whole, formatted)], carets, rustpy_text::EditGroup::Separate, Some("Reformat Code"));
                        self.set_status(format!("Reformatted with {}", cs.formatter));
                    } else {
                        self.set_status("Already formatted");
                    }
                }
                Ok(out) => self.set_status(format!("{} failed: {}", cs.formatter, String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("error"))),
                Err(e) => self.set_status(format!("{} failed: {e}", cs.formatter)),
            }
            return;
        }
        let mut opts = rustpy_format::FormatOptions::pep8();
        opts.max_line_length = self.settings.editor.right_margin.max(40);
        opts.indent = self.settings.editor.indent_size.max(1);
        opts.quote = match cs.quote_style.as_str() {
            "double" => rustpy_format::QuoteStyle::Double,
            "single" => rustpy_format::QuoteStyle::Single,
            _ => rustpy_format::QuoteStyle::Preserve,
        };
        opts.magic_trailing_comma = cs.magic_trailing_comma;
        opts.blank_lines_top_level = cs.blank_lines_top_level;
        opts.blank_lines_in_class = cs.blank_lines_in_class;
        let k = tab.state.primary();
        let range = if k.has_selection() { k.range() } else { TextRange::new(TextSize::new(0), tab.state.doc.len()) };
        match rustpy_format::format_range(&text, range, &opts) {
            Ok(edits) if edits.is_empty() => self.set_status("Already formatted"),
            Ok(edits) => {
                let n = edits.len();
                tab.state.apply_text_edits(edits, "Reformat Code");
                self.set_status(format!("Reformatted: {n} change(s)"));
            }
            Err(e) => self.set_status(format!("Cannot reformat: {e}")),
        }
    }

    /// Tab with a template abbreviation before the caret → expand it. Returns true when handled.
    /// Tab in HTML / CSS / template files: expand the Emmet abbreviation before the caret.
    fn try_expand_emmet(&mut self) -> bool {
        let Some(i) = self.active else { return false };
        let lang = match self.tabs[i].state.language {
            Language::Html => {
                let xml = self.tabs[i].state.path.as_ref().and_then(|p| p.extension()).is_some_and(|e| e == "xml" || e == "svg");
                if xml { "xml" } else { "html" }
            }
            Language::Css => match self.tabs[i].state.path.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()) {
                Some("scss") => "scss",
                Some("less") => "less",
                Some("sass") => "sass",
                _ => "css",
            },
            Language::Template => "jinja",
            _ => return false,
        };
        let st = &self.tabs[i].state;
        if st.carets.len() != 1 || st.has_selection() {
            return false;
        }
        let caret = usize::from(st.primary().head());
        let text = st.doc.text();
        let indent = if self.settings.editor.use_tab_character { "\t".to_string() } else { " ".repeat(self.settings.editor.indent_size.max(1)) };
        let Some((range, exp)) = rustpy_emmet::expand_at(&text, caret, lang, &indent) else { return false };
        let r = TextRange::new(TextSize::new(range.start as u32), TextSize::new(range.end as u32));
        let new_caret = TextSize::new((range.start + exp.caret) as u32);
        let st = &mut self.tabs[i].state;
        st.last_op = crate::editor::state::LastOp::Other;
        st.apply(vec![rustpy_text::Edit::replace(r, exp.text.clone())], vec![crate::editor::Caret::at(new_caret)], rustpy_text::EditGroup::Separate, Some("Emmet"));
        true
    }

    fn try_expand_abbreviation(&mut self) -> bool {
        let Some(i) = self.active else { return false };
        let tab = &self.tabs[i];
        let k = tab.state.primary();
        if k.has_selection() {
            return false;
        }
        let caret = k.head();
        let line = tab.state.doc.line_of(caret);
        let lr = tab.state.doc.line_range(line);
        let before = tab.state.doc.slice(TextRange::new(lr.start(), caret));
        let word_start = before.rfind(|c: char| !rustpy_core::is_ident_continue(c)).map(|p| p + 1).unwrap_or(0);
        let word = &before[word_start..];
        if word.is_empty() {
            return false;
        }
        let ctx = self.template_context(i);
        let Some(t) = self.templates.iter().find(|t| t.abbreviation == word && t.applies_in(ctx) && !t.is_surround()).cloned() else { return false };
        let range = TextRange::new(lr.start() + TextSize::new(word_start as u32), caret);
        self.expand_template(&t, range, None);
        true
    }

    /// Re-syncs the session's ranges with document edits; drops the session when a stop was destroyed.
    fn sync_template_session(&mut self) {
        let Some(sess) = &mut self.template_session else { return };
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else { self.template_session = None; return };
        if tab.view.id != sess.tab_id {
            self.template_session = None;
            return;
        }
        let Some(changes) = tab.state.doc.changes_since(sess.version) else { self.template_session = None; return };
        for edits in changes {
            let mut ok = true;
            let active_var = sess.idx;
            for (vi, (_, ranges)) in sess.vars.iter_mut().enumerate() {
                for (ri, r) in ranges.iter_mut().enumerate() {
                    match remap_range(*r, edits, vi == active_var && ri == 0) {
                        Some(n) => *r = n,
                        None => ok = false,
                    }
                }
            }
            match remap_range(TextRange::new(sess.end, sess.end), edits, false) {
                Some(n) => sess.end = n.start(),
                None => ok = false,
            }
            if !ok {
                self.template_session = None;
                return;
            }
        }
        sess.version = tab.state.doc.version();
    }

    /// Tab inside a template session: mirror the current variable and move to the next stop.
    /// Whether the caret is inside the live-template variable being edited.
    fn caret_in_template_variable(&self) -> bool {
        let (Some(sess), Some(i)) = (&self.template_session, self.active) else { return false };
        let Some(tab) = self.tabs.get(i).filter(|t| t.view.id == sess.tab_id) else { return false };
        let caret = tab.state.primary().head();
        sess.vars.get(sess.idx).is_some_and(|(_, ranges)| ranges.iter().any(|r| r.contains_inclusive(caret)))
    }

    fn next_template_stop(&mut self) {
        self.sync_template_session();
        let Some(sess) = &mut self.template_session else { return };
        let Some(i) = self.active else { return };
        let tab = &mut self.tabs[i];
        // Mirror the first occurrence's text into the others.
        if let Some((_, ranges)) = sess.vars.get(sess.idx) {
            if ranges.len() > 1 {
                let value = tab.state.doc.slice(ranges[0]);
                let edits: Vec<rustpy_text::Edit> = ranges[1..].iter().filter(|r| tab.state.doc.slice(**r) != value).map(|r| rustpy_text::Edit::replace(*r, value.clone())).collect();
                if !edits.is_empty() {
                    let caret = tab.state.primary();
                    tab.state.apply(edits.clone(), vec![caret], rustpy_text::EditGroup::Separate, Some("Live template"));
                    for (_, rs) in sess.vars.iter_mut() {
                        for r in rs.iter_mut() {
                            if let Some(n) = remap_range(*r, &edits, false) {
                                *r = n;
                            }
                        }
                    }
                    if let Some(n) = remap_range(TextRange::new(sess.end, sess.end), &edits, false) {
                        sess.end = n.start();
                    }
                    sess.version = tab.state.doc.version();
                }
            }
        }
        sess.idx += 1;
        if let Some((_, ranges)) = sess.vars.get(sess.idx) {
            let r = ranges[0];
            tab.state.set_carets(vec![crate::editor::Caret::new(r.start(), r.end())]);
        } else {
            let end = sess.end.min(tab.state.doc.len());
            tab.state.set_carets(vec![crate::editor::Caret::at(end)]);
            self.template_session = None;
        }
    }

    fn open_surround_with(&mut self) {
        let Some(i) = self.active else { return };
        let tab = &mut self.tabs[i];
        let k = tab.state.primary();
        if !k.has_selection() {
            let line = tab.state.doc.line_of(k.head());
            let lr = tab.state.doc.line_range(line);
            let text = tab.state.doc.slice(lr);
            let lead = text.len() - text.trim_start().len();
            tab.state.set_carets(vec![crate::editor::Caret::new(lr.start() + TextSize::new(lead as u32), lr.end())]);
        }
        let items = templates::surround_templates().iter().map(|t| (t.abbreviation.clone(), t.description.clone())).collect();
        self.choice = Some(ChoicePopup { kind: ChoiceKind::Surround, title: "Surround With".into(), items, selected: 0 });
    }

    fn open_insert_live_template(&mut self) {
        let Some(i) = self.active else { return };
        let ctx = self.template_context(i);
        let mut items: Vec<(String, String)> = self.templates.iter().filter(|t| t.applies_in(ctx) && !t.is_surround()).map(|t| (t.abbreviation.clone(), t.description.clone())).collect();
        items.sort();
        self.choice = Some(ChoicePopup { kind: ChoiceKind::LiveTemplate, title: "Insert Live Template".into(), items, selected: 0 });
    }

    fn apply_choice(&mut self, idx: usize) {
        if let Some(kind @ (ChoiceKind::SwitchTask | ChoiceKind::LoadContext)) = self.choice.as_ref().map(|c| c.kind) {
            self.choice = None;
            self.apply_task_choice(kind, idx);
            return;
        }
        let Some(choice) = self.choice.take() else { return };
        let Some((key, _)) = choice.items.get(idx) else { return };
        let Some(i) = self.active else { return };
        match choice.kind {
            ChoiceKind::Surround => {
                let tab = &self.tabs[i];
                let doc = &tab.state.doc;
                let mut range = tab.state.primary().range();
                let mut selection = doc.slice(range);
                // Whole lines: the template starts at the first line's indentation and
                // the lines are passed dedented, so they nest one level deeper
                // instead of keeping (and doubling) their own indentation.
                let first = doc.line_of(range.start());
                let mut last = doc.line_of(range.end());
                if last > first && range.end() == doc.line_range(last).start() {
                    last -= 1;
                }
                let first_text = doc.line_text(first);
                let indent_len = first_text.len() - first_text.trim_start().len();
                let whole_lines = range.start() <= doc.line_range(first).start() + TextSize::new(indent_len as u32) && (range.end() >= doc.line_range(last).end() || last < doc.line_of(range.end()));
                if whole_lines && !first_text.trim().is_empty() {
                    range = TextRange::new(doc.line_range(first).start() + TextSize::new(indent_len as u32), doc.line_range(last).end());
                    selection = (first..=last)
                        .map(|l| {
                            let t = doc.line_text(l);
                            let ws = t.len() - t.trim_start().len();
                            t[ws.min(indent_len)..].to_string()
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                if let Some(t) = templates::surround_templates().into_iter().find(|t| &t.abbreviation == key) {
                    self.expand_template(&t, range, Some(selection));
                }
            }
            ChoiceKind::LiveTemplate => {
                let caret = self.tabs[i].state.primary().head();
                if let Some(t) = self.templates.iter().find(|t| &t.abbreviation == key).cloned() {
                    self.expand_template(&t, TextRange::new(caret, caret), None);
                }
            }
            ChoiceKind::PasteHistory => {
                if let Some(text) = self.clipboard_history.get(idx).cloned() {
                    let opts = self.edit_options();
                    self.tabs[i].state.paste(&text, &opts);
                    // Move the entry to the front like PyCharm.
                    self.clipboard_history.remove(idx);
                    self.clipboard_history.insert(0, text);
                }
            }
            ChoiceKind::CopyPath => {
                let value = choice.items.get(idx).map(|(_, v)| v.clone()).unwrap_or_default();
                self.set_status(format!("Copied: {value}"));
                self.pending_copy = Some(value);
            }
            ChoiceKind::Bookmarks => {
                if let Some(b) = self.bookmarks.get(idx).cloned() {
                    self.mark_nav_jump();
                    self.open_file(&b.path);
                    if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                        tab.state.go_to_line(b.line, None);
                    }
                }
            }
            ChoiceKind::Generate => self.generate_member(key.clone()),
            ChoiceKind::Extract(kind) => {
                if let Some(r) = self.extract_candidates.get(idx).copied() {
                    self.run_extract(kind, r);
                }
            }
            ChoiceKind::ExtractOccurrences(kind, range) => {
                self.sticky_highlights.clear();
                self.run_extract_with(kind, range, Some(idx == 1));
            }
            ChoiceKind::Locations => {
                if let Some(l) = self.location_choices.get(idx).cloned() {
                    self.navigate_to(&l.path, l.range);
                }
            }
            ChoiceKind::Nav => self.apply_nav_choice(idx),
            ChoiceKind::QuickList => {
                if let Some(a) = self.settings.quick_list.get(idx).and_then(|id| Keymap::action_by_id(id)) {
                    self.pending_action = Some(a);
                }
            }
            ChoiceKind::SwitchTask | ChoiceKind::LoadContext => {}
            ChoiceKind::RefactorThis => {
                let action = match key.as_str() {
                    "Rename…" => Action::Rename,
                    "Extract Variable…" => Action::ExtractVariable,
                    "Extract Constant…" => Action::ExtractConstant,
                    "Extract Field…" => Action::ExtractField,
                    "Extract Parameter…" => Action::ExtractParameter,
                    "Extract Method…" => Action::ExtractMethod,
                    "Inline…" => Action::Inline,
                    "Change Signature…" => Action::ChangeSignature,
                    "Move…" => Action::MoveRefactoring,
                    _ => Action::SafeDelete,
                };
                self.pending_action = Some(action);
            }
        }
        self.focus_editor = true;
    }

    fn open_copy_path(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let Some(path) = tab.state.path.clone() else { return };
        let root = self.project.as_ref().map(|p| p.root.clone());
        let line = tab.state.doc.line_of(tab.state.primary().head()) + 1;
        let mut items: Vec<(String, String)> = Vec::new();
        items.push(("Absolute Path".into(), path.display().to_string()));
        if let Some(root) = &root {
            if let Ok(rel) = path.strip_prefix(root) {
                items.push(("Path From Content Root".into(), rel.display().to_string()));
            }
        }
        items.push(("Path With Line Number".into(), format!("{}:{}", path.display(), line)));
        items.push(("File Name".into(), path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        if let Some(root) = &root {
            if let Ok(rel) = path.strip_prefix(root) {
                let module = rel.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join(".");
                let crumbs = tab.state.breadcrumbs();
                let mut reference = module.trim_end_matches(".__init__").to_string();
                for (c, _) in &crumbs {
                    reference.push('.');
                    reference.push_str(c.trim_end_matches("()"));
                }
                items.push(("Reference".into(), reference));
            }
        }
        self.choice = Some(ChoicePopup { kind: ChoiceKind::CopyPath, title: "Copy Path / Reference".into(), items, selected: 0 });
    }


    fn toggle_bookmark(&mut self, mnemonic: Option<char>) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else { return };
        let Some(path) = tab.state.path.clone() else { return };
        let line = tab.state.doc.line_of(tab.state.primary().head()) + 1;
        if let Some(pos) = self.bookmarks.iter().position(|b| b.path == path && b.line == line) {
            self.bookmarks.remove(pos);
            self.set_status("Bookmark removed");
        } else {
            if let Some(m) = mnemonic {
                self.bookmarks.retain(|b| b.mnemonic != Some(m));
            }
            self.bookmarks.push(Bookmark { path, line, mnemonic, description: String::new() });
            self.set_status("Bookmark added (F11 toggles, Shift+F11 lists)");
        }
        self.save_workspace();
    }

    fn bookmark_lines(&self, path: Option<&Path>) -> Vec<(usize, Option<char>)> {
        let Some(path) = path else { return Vec::new() };
        self.bookmarks.iter().filter(|b| b.path == path).map(|b| (b.line.saturating_sub(1), b.mnemonic)).collect()
    }

    fn open_bookmarks_popup(&mut self) {
        if self.bookmarks.is_empty() {
            self.set_status("No bookmarks (F11 toggles a bookmark on the current line)");
            return;
        }
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let items: Vec<(String, String)> = self.bookmarks.iter().map(|b| (b.mnemonic.map(|m| m.to_string()).unwrap_or_else(|| "•".into()), format!("{}:{}  {}", b.path.strip_prefix(&root).unwrap_or(&b.path).display(), b.line, b.description))).collect();
        self.choice = Some(ChoicePopup { kind: ChoiceKind::Bookmarks, title: "Bookmarks".into(), items, selected: 0 });
    }

    fn cycle_bookmark(&mut self, next: bool) {
        if self.bookmarks.is_empty() {
            self.set_status("No bookmarks");
            return;
        }
        let cur = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone().map(|p| (p, t.state.doc.line_of(t.state.primary().head()) + 1)));
        let mut sorted = self.bookmarks.clone();
        sorted.sort_by_key(|b| (b.path.clone(), b.line));
        let idx = match &cur {
            Some((p, l)) => {
                let pos = sorted.iter().position(|b| (&b.path, b.line) > (p, *l)).unwrap_or(0);
                if next { pos } else { sorted.iter().rposition(|b| (&b.path, b.line) < (p, *l)).unwrap_or(sorted.len() - 1) }
            }
            None => 0,
        };
        let b = sorted[idx].clone();
        self.mark_nav_jump();
        self.open_file(&b.path);
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            tab.state.go_to_line(b.line, None);
        }
    }

    fn bookmarks_view(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        if self.bookmarks.is_empty() {
            ui.label(egui::RichText::new("No bookmarks. Press F11 in the editor to bookmark a line, Ctrl+F11 for a mnemonic bookmark.").color(theme.text_dim));
            return;
        }
        let mut open: Option<(PathBuf, usize)> = None;
        let mut remove: Option<usize> = None;
        let mut edit: Option<usize> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut last_path: Option<PathBuf> = None;
            let mut sorted: Vec<(usize, Bookmark)> = self.bookmarks.iter().cloned().enumerate().collect();
            sorted.sort_by_key(|(_, b)| (b.path.clone(), b.line));
            for (i, b) in sorted {
                if last_path.as_ref() != Some(&b.path) {
                    ui.label(egui::RichText::new(b.path.strip_prefix(&root).unwrap_or(&b.path).display().to_string()).color(theme.text_dim).small());
                    last_path = Some(b.path.clone());
                }
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    let tag = b.mnemonic.map(|m| format!("[{m}]")).unwrap_or_else(|| "●".into());
                    ui.label(egui::RichText::new(tag).color(theme.accent));
                    let text = if b.description.is_empty() { format!("line {}", b.line) } else { format!("line {}: {}", b.line, b.description) };
                    if ui.add(egui::Label::new(egui::RichText::new(text).color(theme.text)).sense(Sense::click())).clicked() {
                        open = Some((b.path.clone(), b.line));
                    }
                    if ui.small_button("…").on_hover_text("Edit description").clicked() {
                        edit = Some(i);
                    }
                    if ui.small_button("×").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
        });
        if let Some((p, l)) = open {
            self.mark_nav_jump();
            self.open_file(&p);
            if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                tab.state.go_to_line(l, None);
            }
            self.focus_editor = true;
        }
        if let Some(i) = remove {
            self.bookmarks.remove(i);
            self.save_workspace();
        }
        if let Some(i) = edit {
            let text = self.bookmarks[i].description.clone();
            self.dialog = Dialog::BookmarkDescription { index: i, text };
        }
    }

    /// Ctrl+Shift+Enter: close brackets, add the missing `:` and start the body line.
    fn complete_statement(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let caret = tab.state.primary().head();
        let line = tab.state.doc.line_of(caret);
        let lr = tab.state.doc.line_range(line);
        let text = tab.state.doc.slice(lr);
        let trimmed = text.trim_end();
        let indent: String = text.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let mut suffix = String::new();
        let mut stack: Vec<char> = Vec::new();
        let mut in_str: Option<char> = None;
        for c in trimmed.chars() {
            match in_str {
                Some(q) => {
                    if c == q {
                        in_str = None;
                    }
                }
                None => match c {
                    '\'' | '"' => in_str = Some(c),
                    '(' => stack.push(')'),
                    '[' => stack.push(']'),
                    '{' => stack.push('}'),
                    ')' | ']' | '}' => {
                        stack.pop();
                    }
                    '#' => break,
                    _ => {}
                },
            }
        }
        while let Some(c) = stack.pop() {
            suffix.push(c);
        }
        let first = trimmed.trim_start().split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
        let compound = matches!(first, "if" | "elif" | "else" | "for" | "while" | "def" | "class" | "with" | "try" | "except" | "finally" | "match" | "case" | "async");
        let needs_colon = compound && !trimmed.ends_with(':');
        if needs_colon {
            suffix.push(':');
        }
        let body_indent = if compound { format!("{indent}    ") } else { indent.clone() };
        let insert = format!("{suffix}\n{body_indent}");
        let end = lr.start() + TextSize::new(trimmed.len() as u32);
        let new_caret = end + TextSize::new(insert.len() as u32);
        tab.state.apply(vec![rustpy_text::Edit::replace(TextRange::new(end, lr.end()), insert)], vec![crate::editor::Caret::at(new_caret)], rustpy_text::EditGroup::Separate, Some("Complete statement"));
        tab.state.last_op = crate::editor::state::LastOp::Other;
    }

    /// Ctrl+Shift+Delete: replace the enclosing compound statement with its body.
    fn unwrap_statement(&mut self) {
        use rustpy_syntax::SyntaxKind;
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let caret = tab.state.primary().head();
        let root = tab.state.syntax().syntax_node();
        let Some(tok) = root.token_at_offset(caret).left_biased().or_else(|| root.token_at_offset(caret).right_biased()) else { return };
        let Some(stmt) = tok.parent_ancestors().find(|n| matches!(n.kind(), SyntaxKind::IF_STMT | SyntaxKind::FOR_STMT | SyntaxKind::WHILE_STMT | SyntaxKind::WITH_STMT | SyntaxKind::TRY_STMT)) else {
            self.set_status("No enclosing if/for/while/with/try statement to unwrap");
            return;
        };
        // Pick the block that contains the caret (or the first block).
        let blocks: Vec<_> = stmt.children().filter(|n| n.kind() == SyntaxKind::BLOCK).chain(stmt.children().flat_map(|c| c.children()).filter(|n| n.kind() == SyntaxKind::BLOCK)).collect();
        let Some(block) = blocks.iter().find(|b| b.text_range().contains_inclusive(caret)).or(blocks.first()).cloned() else { return };
        let stmt_line = tab.state.doc.line_of(stmt.text_range().start());
        let stmt_lr = tab.state.doc.line_range(stmt_line);
        let stmt_indent = tab.state.doc.slice(stmt_lr).chars().take_while(|c| *c == ' ' || *c == '\t').count();
        let block_text = tab.state.doc.slice(block.text_range());
        let mut lines: Vec<&str> = block_text.lines().collect();
        while lines.first().is_some_and(|l| l.trim().is_empty()) {
            lines.remove(0);
        }
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        let body_indent = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count()).min().unwrap_or(stmt_indent);
        let shift = body_indent.saturating_sub(stmt_indent);
        let new_text: String = lines.iter().map(|l| if l.trim().is_empty() { String::new() } else { l.chars().skip(shift).collect() }).collect::<Vec<_>>().join("\n");
        let stmt_end_line = tab.state.doc.line_of(stmt.text_range().end().max(stmt.text_range().start()));
        let end_lr = tab.state.doc.line_range(stmt_end_line);
        let range = TextRange::new(stmt_lr.start(), end_lr.end().max(stmt.text_range().end()));
        let new_caret = stmt_lr.start() + TextSize::new(new_text.len().min(usize::from(caret - stmt_lr.start())) as u32);
        tab.state.apply(vec![rustpy_text::Edit::replace(range, new_text)], vec![crate::editor::Caret::at(new_caret)], rustpy_text::EditGroup::Separate, Some("Unwrap"));
        tab.state.last_op = crate::editor::state::LastOp::Other;
    }

    /// Ctrl+Shift+I: source peek of the symbol's definition.
    fn quick_definition(&mut self) {
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let caret = self.tabs[i].state.primary().head();
        let locs = features::definition_at(&analysis, &file, caret);
        let Some(loc) = locs.first() else {
            self.set_status("Cannot find declaration to show");
            return;
        };
        let source = if let Some(t) = self.tabs.iter().find(|t| t.state.path.as_deref() == Some(loc.path.as_path())) {
            t.state.doc.text()
        } else if loc.path.starts_with("<typeshed>") {
            analysis.file_for_path(&loc.path).map(|f| f.text.to_string()).unwrap_or_default()
        } else {
            std::fs::read_to_string(&loc.path).unwrap_or_default()
        };
        let off = usize::from(loc.range.start()).min(source.len());
        let line = source[..off].matches('\n').count();
        let lines: Vec<&str> = source.lines().collect();
        let start_line = line;
        // Include decorators / the whole def until the indentation returns to the def level (max 40 lines).
        let base_indent = lines.get(line).map(|l| l.len() - l.trim_start().len()).unwrap_or(0);
        let mut end_line = line + 1;
        while end_line < lines.len() && end_line - start_line < 40 {
            let l = lines[end_line];
            if !l.trim().is_empty() && l.len() - l.trim_start().len() <= base_indent {
                break;
            }
            end_line += 1;
        }
        let text = lines[start_line..end_line.min(lines.len())].join("\n");
        let title = format!("{}:{}", loc.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), line + 1);
        self.dialog = Dialog::QuickDefinition { title, path: loc.path.clone(), line: line + 1, text };
    }

    fn highlight_usages_sticky(&mut self) {
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let caret = self.tabs[i].state.primary().head();
        let usages = rustpy_semantic::usages::usages_in_file(&analysis, &file, caret);
        if usages.is_empty() {
            self.set_status("No usages found at the caret");
            self.sticky_highlights.clear();
        } else {
            self.set_status(format!("{} usages highlighted (Esc to clear)", usages.len()));
            self.sticky_highlights = usages.into_iter().map(|u| u.range).collect();
        }
    }

    /// Alt+/: cyclic expand word from the document.
    fn hippie_complete(&mut self) {
        let Some(i) = self.active else { return };
        let tab = &mut self.tabs[i];
        let caret = tab.state.primary().head();
        let version = tab.state.doc.version();
        let text = tab.state.doc.text();
        let (start, cands, idx) = match self.hippie.take() {
            Some((start, cands, idx, v)) if v == version && !cands.is_empty() => (start, cands, idx),
            _ => {
                let off = usize::from(caret).min(text.len());
                let before = &text[..off];
                let start = before.rfind(|c: char| !rustpy_core::is_ident_continue(c)).map(|p| p + 1).unwrap_or(0);
                let prefix = before[start..].to_string();
                if prefix.is_empty() {
                    self.set_status("Nothing to expand");
                    return;
                }
                // Candidates: words before the caret (nearest first), then after.
                let mut cands: Vec<String> = Vec::new();
                let word_re = |s: &str| -> Vec<(usize, String)> {
                    let mut out = Vec::new();
                    let mut cur = String::new();
                    let mut cur_start = 0;
                    for (bi, c) in s.char_indices() {
                        if rustpy_core::is_ident_continue(c) {
                            if cur.is_empty() {
                                cur_start = bi;
                            }
                            cur.push(c);
                        } else if !cur.is_empty() {
                            out.push((cur_start, std::mem::take(&mut cur)));
                        }
                    }
                    if !cur.is_empty() {
                        out.push((cur_start, cur));
                    }
                    out
                };
                let words = word_re(&text);
                let mut before_words: Vec<String> = words.iter().filter(|(s, w)| *s + w.len() <= start && w.starts_with(&prefix) && *w != prefix).map(|(_, w)| w.clone()).collect();
                before_words.reverse();
                let after_words: Vec<String> = words.iter().filter(|(s, w)| *s >= off && w.starts_with(&prefix) && *w != prefix).map(|(_, w)| w.clone()).collect();
                for w in before_words.into_iter().chain(after_words) {
                    if !cands.contains(&w) {
                        cands.push(w);
                    }
                }
                cands.push(prefix.clone());
                (TextSize::new(start as u32), cands, 0)
            }
        };
        let word = cands[idx % cands.len()].clone();
        let range = TextRange::new(start, caret);
        let new_caret = start + TextSize::new(word.len() as u32);
        tab.state.apply(vec![rustpy_text::Edit::replace(range, word)], vec![crate::editor::Caret::at(new_caret)], rustpy_text::EditGroup::Separate, Some("Hippie completion"));
        tab.state.last_op = crate::editor::state::LastOp::Other;
        self.hippie = Some((start, cands.clone(), (idx + 1) % cands.len(), tab.state.doc.version()));
    }

    /// Alt+Insert: generate dunder methods / properties for the enclosing class.
    fn open_generate(&mut self) {
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let crumbs = tab.state.breadcrumbs();
        if !crumbs.iter().any(|(c, _)| !c.ends_with(')')) {
            self.set_status("Generate: place the caret inside a class");
            return;
        }
        let items = vec![
            ("__init__".to_string(), "Constructor from annotated class attributes".to_string()),
            ("__repr__".to_string(), "repr() from constructor fields".to_string()),
            ("__str__".to_string(), "str()".to_string()),
            ("__eq__".to_string(), "Equality (and __hash__)".to_string()),
            ("__lt__".to_string(), "Ordering (__lt__, __le__, __gt__, __ge__)".to_string()),
            ("property".to_string(), "Property getter/setter for a field".to_string()),
            ("test".to_string(), "Test method".to_string()),
        ];
        self.choice = Some(ChoicePopup { kind: ChoiceKind::Generate, title: "Generate".into(), items, selected: 0 });
    }

    fn generate_member(&mut self, key: String) {
        use rustpy_syntax::SyntaxKind;
        let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
        let caret = tab.state.primary().head();
        let root = tab.state.syntax().syntax_node();
        let Some(tok) = root.token_at_offset(caret).left_biased().or_else(|| root.token_at_offset(caret).right_biased()) else { return };
        let Some(class) = tok.parent_ancestors().find(|n| n.kind() == SyntaxKind::CLASS_DEF) else { return };
        let class_text = tab.state.doc.slice(class.text_range());
        let class_line = tab.state.doc.line_of(class.text_range().start());
        let class_indent: String = tab.state.doc.line_text(class_line).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let ind = format!("{class_indent}    ");
        // Fields: `self.x = ...` in the class, else annotated class attributes `x: T`.
        let mut fields: Vec<String> = Vec::new();
        for line in class_text.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("self.") {
                if let Some(name) = rest.split(|c: char| !(c.is_alphanumeric() || c == '_')).next() {
                    if rest[name.len()..].trim_start().starts_with('=') && !rest[name.len()..].trim_start().starts_with("==") && !fields.iter().any(|f| f == name) {
                        fields.push(name.to_string());
                    }
                }
            }
        }
        // Annotated class attributes `x: T [= default]`, from the parsed class body
        // (docstring lines such as `Note: ...` are not fields).
        use rustpy_syntax::ast::AstNode;
        let block = class.children().find(|n| n.kind() == SyntaxKind::BLOCK);
        let mut annotated: Vec<(String, String, Option<String>)> = Vec::new();
        for stmt in block.iter().flat_map(|b| b.children()) {
            let Some(a) = rustpy_syntax::ast::AnnAssignStmt::cast(stmt) else { continue };
            let (Some(target), Some(ann)) = (a.target(), a.annotation()) else { continue };
            let name = target.syntax().text().to_string();
            if name.chars().all(rustpy_core::is_ident_continue) {
                annotated.push((name, ann.syntax().text().to_string(), a.value().map(|v| v.syntax().text().to_string())));
            }
        }
        if fields.is_empty() {
            fields = annotated.iter().map(|(n, _, _)| n.clone()).collect();
        }
        let body = match key.as_str() {
            "__init__" => {
                let params: Vec<String> = annotated.iter().map(|(n, t, d)| match d {
                    Some(d) => format!("{n}: {t} = {d}"),
                    None => format!("{n}: {t}"),
                }).collect();
                let assigns: Vec<String> = annotated.iter().map(|(n, _, _)| format!("{ind}    self.{n} = {n}")).collect();
                if annotated.is_empty() {
                    format!("{ind}def __init__(self) -> None:\n{ind}    pass\n")
                } else {
                    format!("{ind}def __init__(self, {}) -> None:\n{}\n", params.join(", "), assigns.join("\n"))
                }
            }
            "__repr__" => {
                let parts: Vec<String> = fields.iter().map(|f| format!("{f}={{self.{f}!r}}")).collect();
                format!("{ind}def __repr__(self) -> str:\n{ind}    return f\"{{type(self).__name__}}({})\"\n", parts.join(", "))
            }
            "__str__" => format!("{ind}def __str__(self) -> str:\n{ind}    return repr(self)\n"),
            "__eq__" => {
                let cmp: Vec<String> = fields.iter().map(|f| format!("self.{f} == other.{f}")).collect();
                let hash: Vec<String> = fields.iter().map(|f| format!("self.{f}")).collect();
                let cmp_expr = if cmp.is_empty() { "True".to_string() } else { cmp.join(" and ") };
                format!("{ind}def __eq__(self, other: object) -> bool:\n{ind}    if not isinstance(other, type(self)):\n{ind}        return NotImplemented\n{ind}    return {cmp_expr}\n\n{ind}def __hash__(self) -> int:\n{ind}    return hash(({}))\n", if hash.is_empty() { "()".to_string() } else { format!("{},", hash.join(", ")) })
            }
            "__lt__" => {
                let key_expr = if fields.is_empty() { "()".to_string() } else { format!("({},)", fields.iter().map(|f| format!("self.{f}")).collect::<Vec<_>>().join(", ")) };
                let other_expr = key_expr.replace("self.", "other.");
                let mut out = String::new();
                for (op, name) in [("<", "__lt__"), ("<=", "__le__"), (">", "__gt__"), (">=", "__ge__")] {
                    out.push_str(&format!("{ind}def {name}(self, other: object) -> bool:\n{ind}    if not isinstance(other, type(self)):\n{ind}        return NotImplemented\n{ind}    return {key_expr} {op} {other_expr}\n\n"));
                }
                out.trim_end_matches('\n').to_string() + "\n"
            }
            "property" => {
                let name = fields.first().cloned().unwrap_or_else(|| "value".into());
                format!("{ind}@property\n{ind}def {name}(self):\n{ind}    return self._{name}\n\n{ind}@{name}.setter\n{ind}def {name}(self, value) -> None:\n{ind}    self._{name} = value\n")
            }
            _ => format!("{ind}def test_something(self) -> None:\n{ind}    self.assertTrue(True)\n"),
        };
        // Insert after the last statement of the class body (the CLASS_DEF node
        // itself runs up to the next statement's indentation).
        let body_end = block.as_ref().and_then(|b| b.children().filter(|n| n.kind().is_statement()).last()).map(|n| n.text_range().end()).unwrap_or(class.text_range().end());
        let end_line = tab.state.doc.line_of(body_end.max(class.text_range().start() + TextSize::new(1)) - TextSize::new(1));
        let insert_at_line = (end_line + 1).max(class_line + 1);
        let at = if insert_at_line < tab.state.doc.line_count() { tab.state.doc.line_range(insert_at_line).start() } else { tab.state.doc.len() };
        let needs_nl = at == tab.state.doc.len() && !tab.state.doc.text().ends_with('\n');
        let text = format!("{}\n{body}", if needs_nl { "\n" } else { "" });
        let new_caret = at + TextSize::new(text.len() as u32);
        tab.state.apply(vec![rustpy_text::Edit::insert(at, text)], vec![crate::editor::Caret::at(new_caret)], rustpy_text::EditGroup::Separate, Some("Generate"));
        tab.state.last_op = crate::editor::state::LastOp::Other;
        self.set_status(format!("Generated {key}"));
    }

    fn draw_choice(&mut self, ui: &mut egui::Ui, caret: Rect) {
        let Some(choice) = self.choice.clone() else { return };
        let theme = self.theme.clone();
        let pos = Pos2::new(caret.left(), caret.bottom() + 2.0);
        let mut clicked: Option<usize> = None;
        let mut area = egui::Area::new(ui.id().with("choice_popup")).order(egui::Order::Foreground);
        if choice.kind.centered() {
            area = area.anchor(Align2::CENTER_TOP, Vec2::new(0.0, 120.0));
        } else {
            area = area.fixed_pos(pos);
        }
        area.show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).fill(theme.panel_bg).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.set_min_width(if choice.kind.centered() { 560.0 } else { 300.0 });
                ui.label(egui::RichText::new(&choice.title).color(theme.text_dim).small());
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (i, (key, desc)) in choice.items.iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(300.0), 22.0), Sense::click());
                        if i == choice.selected {
                            ui.painter().rect_filled(rect, 3.0, theme.selection_bg);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 3.0, theme.hover_bg);
                        }
                        let fg = if i == choice.selected { Color32::WHITE } else { theme.text };
                        if i < 9 {
                            ui.painter().text(Pos2::new(rect.left() + 6.0, rect.center().y), Align2::LEFT_CENTER, format!("{}.", i + 1), egui::FontId::proportional(12.0), theme.text_dim);
                        }
                        let key_w = if choice.kind.centered() { 180.0 } else { 92.0 };
                        let key_galley = ui.fonts_mut(|f| f.layout_no_wrap(key.clone(), egui::FontId::monospace(13.0), fg));
                        let key_x = rect.left() + 28.0;
                        ui.painter().galley(Pos2::new(key_x, rect.center().y - key_galley.size().y / 2.0), key_galley.clone(), fg);
                        let desc_x = key_x + key_galley.size().x.max(key_w - 10.0) + 10.0;
                        ui.painter().text(Pos2::new(desc_x, rect.center().y), Align2::LEFT_CENTER, desc, egui::FontId::proportional(12.0), if i == choice.selected { Color32::WHITE } else { theme.text_dim });
                        if resp.clicked() {
                            clicked = Some(i);
                        }
                    }
                });
            });
        });
        if let Some(i) = clicked {
            self.apply_choice(i);
        }
    }

    /// Alt+Enter: collect quick fixes for problems at the caret (or on its line).
    fn open_intentions(&mut self) {
        let Some(i) = self.active else { return };
        let tab = &self.tabs[i];
        let caret = tab.state.primary().head();
        let line = tab.state.doc.line_of(caret);
        let mut fixes: Vec<QuickFix> = Vec::new();
        // Problems under the caret win; otherwise offer the ones on the caret's line.
        let at_caret = tab.state.quick_fixes.iter().any(|(range, _)| range.contains_inclusive(caret));
        for (range, fx) in &tab.state.quick_fixes {
            let same_line = tab.state.doc.line_of(range.start()) == line;
            if range.contains_inclusive(caret) || (!at_caret && same_line) {
                for f in fx {
                    if !fixes.iter().any(|x| x.title == f.title) {
                        fixes.push(f.clone());
                    }
                }
            }
        }
        if let Some((analysis, file)) = self.analysis_file(i) {
            if rustpy_semantic::docstrings::generate(&analysis, &file, caret, self.docstring_format()).is_some() {
                fixes.push(QuickFix { title: "Insert documentation string stub".into(), edits: Vec::new() });
            }
            for it in rustpy_semantic::intentions::intentions_at(&analysis, &file, caret) {
                if !fixes.iter().any(|f| f.title == it.title) {
                    fixes.push(QuickFix { title: it.title, edits: it.edits });
                }
            }
            let edits = inspections::optimize_imports(&file);
            if !edits.is_empty() && !fixes.iter().any(|f| f.title == "Optimize imports") {
                fixes.push(QuickFix { title: "Optimize imports".into(), edits });
            }
        }
        fixes.retain(|f| !self.settings.disabled_intentions.contains(&f.title));
        if fixes.is_empty() {
            self.set_status("No context actions available at this location");
        } else {
            self.intentions = Some((fixes, 0));
            self.intentions_at = self.active.and_then(|i| self.tabs.get(i)).map(|t| (t.view.id, t.state.doc.version(), t.state.primary().head()));
        }
    }

    fn apply_intention(&mut self, idx: usize) {
        let Some((fixes, _)) = self.intentions.take() else { return };
        // Only for the editor state the fixes were computed for.
        let at = self.intentions_at.take();
        if at.is_none() || at != self.active.and_then(|i| self.tabs.get(i)).map(|t| (t.view.id, t.state.doc.version(), t.state.primary().head())) {
            return;
        }
        let Some(fix) = fixes.get(idx) else { return };
        if let Some(word) = fix.title.strip_prefix("Save '").and_then(|r| r.strip_suffix("' to dictionary")) {
            let word = word.to_string();
            match rustpy_spell::add_user_word(user_dictionary_path(), &word) {
                Ok(_) => {
                    // Rebuild the dictionary with the new word and re-check open files.
                    static_reset_dictionary();
                    for t in &mut self.tabs {
                        t.state.semantic_version = None;
                    }
                    self.set_status(format!("'{word}' added to the dictionary"));
                }
                Err(e) => self.set_status(format!("Cannot update the dictionary: {e}")),
            }
            self.focus_editor = true;
            return;
        }
        if let Some(step) = fix.title.strip_prefix("Create step definition: ") {
            let step = step.to_string();
            self.create_step_definition(&step);
            return;
        }
        if fix.title == "Insert documentation string stub" {
            self.generate_docstring();
            self.focus_editor = true;
            return;
        }
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            tab.state.apply_text_edits(fix.edits.clone(), &fix.title);
        }
        self.set_status(fix.title.clone());
        self.focus_editor = true;
    }

    /// Ctrl+P / auto: parameter info for the call around the caret.
    fn update_param_info(&mut self, explicit: bool) {
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let caret = self.tabs[i].state.primary().head();
        match features::signature_help(&analysis, &file, caret) {
            Some(h) => self.param_info = Some(h),
            None => {
                self.param_info = None;
                if explicit {
                    self.set_status("No parameter info available");
                }
            }
        }
    }

    /// Alt+F7: Find Usages into the Find tool window.
    fn find_usages(&mut self) {
        self.sync_open_tabs_now();
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let caret = self.tabs[i].state.primary().head();
        let name = self.tabs[i].state.doc.word_range_at(caret).map(|r| self.tabs[i].state.doc.slice(r)).unwrap_or_default();
        let files = self.project_files();
        let found = usages::find_usages(&analysis, &file, caret, &files);
        if found.is_empty() {
            self.set_status(format!("No usages found for '{name}'"));
            return;
        }
        self.usages_title = format!("Usages of '{name}' ({})", found.len());
        self.usages = found;
        self.bottom = Some(BottomTool::Find);
    }

    /// Applies rename edits across open tabs and files on disk (closed files
    /// only when they still match what was analysed).
    fn apply_rename(&mut self, new_name: &str) -> Result<usize, String> {
        self.rename_everywhere(new_name)
    }

    fn selected_text_seed(&self) -> Option<String> {
        let tab = self.active.and_then(|i| self.tabs.get(i))?;
        let k = tab.state.primary();
        if k.has_selection() {
            Some(tab.state.doc.slice(k.range()))
        } else {
            tab.state.doc.word_range_at(k.head()).map(|r| tab.state.doc.slice(r))
        }
    }

    fn open_everywhere(&mut self, tab: EverywhereTab) {
        // Wall-clock seconds (an idle UI renders few frames).
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        if let Some(p) = &self.project {
            if matches!(tab, EverywhereTab::All | EverywhereTab::Symbols) {
                if now - self.everywhere.symbols_scanned_at > 5.0 {
                    self.everywhere.symbols = crate::search_ui::scan_symbols(&p.root);
                    self.everywhere.symbols_scanned_at = now;
                }
                // Open editors' current text wins: unsaved functions are found too.
                let root = p.root.clone();
                for t in &self.tabs {
                    let Some(path) = t.state.path.as_ref().filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py") && p.starts_with(&root)) else { continue };
                    if t.state.doc.is_modified() {
                        self.everywhere.symbols.retain(|(_, _, sp, _)| sp != path);
                        self.everywhere.symbols.extend(crate::search_ui::symbols_in_text(path, &t.state.doc.text()));
                    }
                }
            }
        }
        self.everywhere.open(tab);
    }

    fn handle_nav_event(&mut self, ev: NavEvent, ctx: &egui::Context) {
        match ev {
            NavEvent::OpenFile { path, line, column } => {
                if path.is_dir() {
                    return;
                }
                self.mark_nav_jump();
                self.open_file(&path);
                if let (Some(l), Some(tab)) = (line, self.active.and_then(|i| self.tabs.get_mut(i))) {
                    let col = column.unwrap_or(0);
                    let off = tab.state.doc.position_to_offset(rustpy_core::Position::new(l as u32, 0));
                    // `column` is a byte column from search results: convert via the line text.
                    let line_text = tab.state.doc.line_text(l);
                    let char_col = line_text.get(..col.min(line_text.len())).map(|s| s.chars().count()).unwrap_or(0);
                    let target = tab.state.doc.position_to_offset(rustpy_core::Position::new(l as u32, char_col as u32));
                    let _ = off;
                    tab.state.reveal_offset(target);
                    tab.state.set_carets(vec![crate::editor::Caret::at(target)]);
                    tab.state.last_op = crate::editor::state::LastOp::Other;
                }
                self.focus_editor = true;
            }
            NavEvent::RunAction(a) => {
                if view::is_editor_action(a) {
                    let opts = self.edit_options();
                    if let Some(i) = self.active {
                        view::handle_editor_action(a, &mut self.tabs[i].state, &opts);
                    }
                    self.learn_observe(a);
                } else {
                    self.handle_action(a, ctx);
                }
                self.focus_editor = true;
            }
            NavEvent::Status(m) => self.set_status(m),
            NavEvent::FilesChanged => {
                self.reload_changed_files();
                self.reload_analysis_from_disk();
                self.find_in_files.last_query.clear();
            }
            NavEvent::ApplyEdits { edits, label } => self.apply_file_edits(edits, &label),
            NavEvent::ShowInFindWindow { title, matches } => self.pin_find_results(title, matches),
        }
    }

    fn quick_documentation(&mut self) {
        let Some(i) = self.active else { return };
        let Some((analysis, file)) = self.analysis_file(i) else { return };
        let off = self.tabs[i].state.primary().head();
        match features::hover_at(&analysis, &file, off) {
            Some(info) => self.quick_doc = Some(info),
            None => self.set_status("No documentation found"),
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
        if let Some(p) = &state.path {
            self.everywhere.note_recent(p);
        }
        let group = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.group).unwrap_or(0);
        self.tabs.push(Tab { state, view: EditorView::new(id), pinned: false, group, preview: false, image: None, notebook: None });
        self.active = Some(self.tabs.len() - 1);
        self.focus_editor = true;
        if let (Some(p), Some(path)) = (&mut self.project, self.tabs.last().and_then(|t| t.state.path.clone())) {
            p.tree.reveal(&path);
        }
    }

    /// Writes a notebook's model into its document (marks the tab modified).
    fn sync_notebook_doc(tab: &mut Tab) {
        let Some(nb) = tab.notebook.as_mut() else { return };
        if !nb.dirty {
            return;
        }
        nb.dirty = false;
        let text = nb.nb.to_string();
        if text != tab.state.doc.text() {
            let full = TextRange::new(TextSize::new(0), tab.state.doc.len());
            tab.state.apply_text_edits(vec![(full, text)], "Edit notebook");
        }
        let version = tab.state.doc.version();
        if let Some(nb) = tab.notebook.as_mut() {
            nb.synced_version = Some(version);
        }
    }

    fn notebook_area(&mut self, ui: &mut egui::Ui, i: usize) {
        let theme = self.theme.clone();
        let scheme = self.scheme.clone();
        let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
        let interpreter = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.path.clone());
        let path = self.tabs[i].state.path.clone().unwrap_or_default();
        let cwd = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let keys_enabled = matches!(self.dialog, Dialog::None) && self.choice.is_none() && !self.everywhere.visible;
        // Undo/redo (or a reload) changed the notebook's document: show it.
        let version = self.tabs[i].state.doc.version();
        let stale = self.tabs[i].notebook.as_ref().is_some_and(|nb| !nb.dirty && nb.synced_version.is_some_and(|v| v != version));
        if stale {
            match self.tabs[i].state.doc.text().parse::<rustpy_notebook::Notebook>() {
                Ok(model) => {
                    if let Some(nb) = self.tabs[i].notebook.as_mut() {
                        nb.replace_model(model);
                    }
                }
                Err(e) => log::warn!("notebook document no longer parses: {e}"),
            }
        }
        if let Some(nb) = self.tabs[i].notebook.as_mut() {
            nb.synced_version = Some(version);
        }
        let events = match self.tabs[i].notebook.as_mut() {
            Some(nb) => {
                nb.keys_enabled = keys_enabled;
                nb.ui(ui, &theme, &scheme, mono, interpreter.as_deref(), &cwd, &path)
            }
            None => Vec::new(),
        };
        for ev in events {
            match ev {
                crate::notebook_view::NotebookEvent::Status(m) => self.set_status(m),
            }
        }
        let now = ui.input(|inp| inp.time);
        if self.tabs[i].notebook.as_ref().is_some_and(|n| n.dirty) && now - self.notebook_synced > 0.5 {
            self.notebook_synced = now;
            Self::sync_notebook_doc(&mut self.tabs[i]);
        }
    }

    fn save_tab(&mut self, i: usize) -> bool {
        if let Some(tab) = self.tabs.get_mut(i) {
            Self::sync_notebook_doc(tab);
        }
        let Some(tab) = self.tabs.get_mut(i) else { return false };
        let Some(path) = tab.state.path.clone() else { return false };
        if self.settings.editor.ensure_newline_at_eof && !tab.state.doc.is_empty() && !tab.state.doc.text().ends_with('\n') {
            let end = tab.state.doc.len();
            let carets = tab.state.carets.clone();
            tab.state.apply(vec![rustpy_text::Edit::insert(end, "\n")], carets, rustpy_text::EditGroup::Separate, Some("Add newline"));
        }
        if self.settings.code_style.format_on_save && self.tabs[i].state.language == Language::Python && self.active == Some(i) {
            self.reformat_code();
        }
        if self.settings.code_style.optimize_imports_on_save && self.tabs[i].state.language == Language::Python {
            self.sync_analysis_now();
            if let Some((_, file)) = self.analysis_file(i) {
                let edits = inspections::optimize_imports(&file);
                if !edits.is_empty() {
                    self.tabs[i].state.apply_text_edits(edits, "Optimize imports");
                }
            }
        }
        let tab = &mut self.tabs[i];
        let bytes = tab.state.doc.to_bytes();
        self.snapshot(i, "Save");
        let tab = &mut self.tabs[i];
        match std::fs::write(&path, bytes) {
            Ok(()) => {
                tab.state.doc.mark_saved();
                if let Ok(m) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                    self.disk_mtimes.insert(path.clone(), m);
                }
                self.run_file_watchers(&path);
                self.set_status(format!("Saved {}", path.display()));
                if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
                    self.deploy.on_saved(&root, &path, true);
                }
                if let Some(p) = &mut self.project {
                    p.git_refreshed = -100.0;
                }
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
        let group = tab.group;
        if let Some(p) = tab.state.path {
            self.closed_tabs.push(p);
        }
        if self.active == Some(i) {
            // Prefer the neighbouring tab of the same group.
            let same: Vec<usize> = self.tabs.iter().enumerate().filter(|(_, t)| t.group == group).map(|(j, _)| j).collect();
            if let Some(j) = same.iter().copied().filter(|j| *j < i).max().or_else(|| same.first().copied()) {
                self.active = Some(j);
                self.focus_editor = true;
                return;
            }
        }
        self.active = if self.tabs.is_empty() { None } else { Some(i.min(self.tabs.len() - 1).min(self.active.unwrap_or(0).saturating_sub(if self.active.unwrap_or(0) > i { 1 } else { 0 }))) };
        if self.active.is_none() && !self.tabs.is_empty() {
            self.active = Some(0);
        }
        self.focus_editor = true;
    }

    /// Whether the editors may take keyboard input: not while a dialog or a
    /// popup that owns the keyboard is open (typing must not reach the
    /// document behind it).
    fn editor_keyboard(&self) -> bool {
        matches!(self.dialog, Dialog::None) && self.choice.is_none() && !self.everywhere.visible && !self.git_panel.branch_popup
    }

    /// File › Exit: asks about each editor with unsaved changes first.
    fn request_exit(&mut self) {
        match self.tabs.iter().position(|t| t.state.doc.is_modified()) {
            Some(tab) => self.dialog = Dialog::ConfirmClose { tab, then_exit: true },
            None => self.exit_requested = true,
        }
    }

    fn save_workspace(&self) {
        let Some(p) = &self.project else { return };
        let on_disk = Workspace::load(&p.root);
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
            // Keep the recorded choice while discovery runs and in safe mode (which
            // skips the project's own venvs); explicit picks go through select_interpreter.
            interpreter: if self.safe_mode || p.interpreter_rx.is_some() { on_disk.interpreter } else { p.interpreter.as_ref().map(|i| i.path.clone()) },
            breakpoints: self.breakpoints.iter().filter(|(_, l)| !l.is_empty()).map(|(p, l)| (p.clone(), l.iter().copied().collect())).collect(),
            watches: self.debug.as_ref().map(|d| d.watches.iter().map(|w| w.expression.clone()).collect()).unwrap_or_default(),
            bookmarks: self.bookmarks.iter().map(|b| rustpy_settings::BookmarkState { path: b.path.clone(), line: b.line, mnemonic: b.mnemonic, description: b.description.clone() }).collect(),
            source_roots: p.tree.source_roots.iter().cloned().collect(),
            excluded_dirs: p.tree.excluded.iter().cloned().collect(),
            startup_tasks: on_disk.startup_tasks,
            recent_files: self.recent_files.clone(),
            root: None,
        };
        if let Err(e) = ws.save(&p.root) {
            log::warn!("cannot save workspace: {e}");
        }
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), 0.0));
    }

    fn edit_options(&self) -> EditOptions {
        let mut opts = self.base_edit_options();
        if let Some(path) = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()) {
            let ec = rustpy_settings::editorconfig::resolve(&path);
            if let Some(style) = &ec.indent_style {
                opts.use_tabs = style.eq_ignore_ascii_case("tab");
            }
            if let Some(n) = ec.indent_size {
                opts.indent_size = n.clamp(1, 16);
            }
            if let Some(n) = ec.tab_width {
                opts.tab_size = n.clamp(1, 16);
            }
        }
        opts
    }

    fn base_edit_options(&self) -> EditOptions {
        EditOptions::from_settings(&self.settings.editor)
    }

    fn font_size(&self) -> f32 {
        (self.settings.editor.font_size + self.zoom).clamp(6.0, 60.0)
    }

    // ----- actions -----------------------------------------------------------

    fn handle_action(&mut self, action: Action, ctx: &egui::Context) {
        self.learn_observe(action);
        self.macro_record_action(action);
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
            Exit => self.request_exit(),
            Settings => self.dialog = Dialog::Settings,
            About => self.dialog = Dialog::About,
            KeymapReference => self.dialog = Dialog::KeymapReference,
            SearchStructurally => self.dialog = Dialog::Structural(Box::default()),
            ReplaceStructurally => {
                let st = structural_ui::StructuralState { replace_mode: true, ..Default::default() };
                self.dialog = Dialog::Structural(Box::new(st));
            }
            HelpTopics => self.dialog = Dialog::HelpTopics,
            TipOfTheDay => self.dialog = Dialog::TipOfTheDay(0),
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
            FindInFiles => {
                let seed = self.selected_text_seed();
                self.find_in_files.open(false, seed);
            }
            ReplaceInFiles => {
                let seed = self.selected_text_seed();
                self.find_in_files.open(true, seed);
            }
            SearchEverywhere => self.open_everywhere(EverywhereTab::All),
            GoToFile => self.open_everywhere(EverywhereTab::Files),
            GoToClass | GoToSymbol => self.open_everywhere(EverywhereTab::Symbols),
            FindAction => self.open_everywhere(EverywhereTab::Actions),
            Switcher => self.open_switcher_popup(ctx),
            GoToDeclaration if self.goto_step_definition() => {}
            GoToDeclaration => {
                if let Some(off) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.state.primary().head()) {
                    self.go_to_declaration(off);
                }
            }
            GoToTypeDeclaration => self.go_to_type_declaration(),
            GoToTest => self.go_to_test(),
            ShowUsages => self.show_usages_popup(),
            NavigateBack => self.nav_history_step(true),
            NavigateForward => self.nav_history_step(false),
            CodeCompletion => self.open_completion(true),
            SmartTypeCompletion => self.open_smart_completion(),
            GenerateDocstring => self.generate_docstring(),
            QuickDocumentation => self.quick_documentation(),
            ShowIntentionActions => self.open_intentions(),
            ParameterInfo => {
                self.param_info_auto = false;
                self.update_param_info(true);
            }
            FindUsages => self.find_usages(),
            HighlightUsagesInFile => self.highlight_usages_sticky(),
            Rename => {
                self.sync_open_tabs_now();
                let current = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.doc.word_range_at(t.state.primary().head()).map(|r| t.state.doc.slice(r)));
                match current {
                    Some(name) => {
                        // In-place rename when every usage is in this file: multi-caret editing of all occurrences.
                        // Symbols that cannot be renamed go to the dialog, which explains why.
                        let in_place: Option<Vec<TextRange>> = if self.settings.refactoring.rename_in_place {
                            self.active.and_then(|i| self.analysis_file(i).map(|(a, f)| (a, f, self.tabs[i].state.primary().head()))).filter(|(a, f, caret)| usages::check_rename_at(a, f, *caret).is_ok()).and_then(|(a, f, caret)| {
                                let files = self.project_files();
                                let all = usages::find_usages(&a, &f, caret, &files);
                                let local: Vec<TextRange> = all.iter().filter(|u| u.path == f.path).map(|u| u.range).collect();
                                if !all.is_empty() && local.len() == all.len() { Some(local) } else { None }
                            })
                        } else {
                            None
                        };
                        match in_place {
                            Some(ranges) if !ranges.is_empty() => {
                                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                    // Primary caret on the occurrence under the caret.
                                    let head = tab.state.primary().head();
                                    let mut ranges = ranges.clone();
                                    if let Some(k) = ranges.iter().position(|r| r.contains_inclusive(head)) {
                                        let r = ranges.remove(k);
                                        ranges.insert(0, r);
                                    }
                                    let carets: Vec<crate::editor::Caret> = ranges.iter().map(|r| crate::editor::Caret::new(r.start(), r.end())).collect();
                                    tab.state.set_carets(carets);
                                    tab.state.last_op = crate::editor::state::LastOp::Other;
                                    self.inplace_rename = Some((tab.view.id, name.clone()));
                                }
                                self.set_status(format!("Rename in place: type the new name for `{name}` ({} occurrence(s)), Enter or Esc to finish", ranges.len()));
                            }
                            _ => self.dialog = Dialog::Rename { name, error: None },
                        }
                    }
                    None => self.set_status("Place the caret on a symbol to rename"),
                }
            }
            OptimizeImports => {
                if let Some(i) = self.active {
                    if let Some((_, file)) = self.analysis_file(i) {
                        let edits = inspections::optimize_imports(&file);
                        if edits.is_empty() {
                            self.set_status("Imports are already optimized");
                        } else {
                            self.tabs[i].state.apply_text_edits(edits, "Optimize Imports");
                            self.set_status("Imports optimized");
                        }
                    }
                }
            }
            ToggleFindView => self.toggle_bottom(BottomTool::Find),
            SplitVertically => self.split_editor(SplitDir::Horizontal),
            SplitHorizontally => self.split_editor(SplitDir::Vertical),
            Unsplit | UnsplitAll => {
                self.split = None;
                for t in &mut self.tabs {
                    t.group = 0;
                }
            }
            ChangeSplitOrientation => {
                if let Some(d) = self.split {
                    self.split = Some(if d == SplitDir::Horizontal { SplitDir::Vertical } else { SplitDir::Horizontal });
                }
            }
            MoveTabToOppositeGroup => {
                if let Some(i) = self.active {
                    if self.split.is_none() {
                        self.split_editor(SplitDir::Horizontal);
                    } else {
                        self.tabs[i].group ^= 1;
                        self.focus_editor = true;
                    }
                }
            }
            NextSplitter | PrevSplitter => {
                if let Some(i) = self.active {
                    let other = self.tabs[i].group ^ 1;
                    if let Some(j) = self.group_active_tab(other) {
                        self.active = Some(j);
                        self.focus_editor = true;
                    }
                }
            }
            ReformatCode => {
                if let Some(i) = self.active {
                    self.snapshot(i, "Before Reformat");
                }
                self.reformat_code();
            }
            LocalHistory => self.open_local_history(),
            ReloadFromDisk => {
                if let Some(i) = self.active {
                    self.reload_tab_from_disk(i);
                }
            }
            Synchronize => {
                for i in 0..self.tabs.len() {
                    if let Some(p) = self.tabs[i].state.path.clone() {
                        if !self.tabs[i].state.doc.is_modified() {
                            if let Ok(b) = std::fs::read(&p) {
                                let on_disk = Document::from_bytes(&b).text();
                                if on_disk != self.tabs[i].state.doc.text() {
                                    self.reload_tab_from_disk(i);
                                }
                            }
                        } else {
                            self.external_changes.push(p);
                        }
                    }
                }
                self.reconcile_external_changes();
                self.reload_analysis_from_disk();
                if let Some(p) = &mut self.project {
                    p.tree.invalidate_all();
                    p.git_refreshed = -100.0;
                }
                self.set_status("Synchronized with the file system");
            }
            InvalidateCaches => {
                if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
                    if let Some(p) = &mut self.project {
                        p.analysis = Arc::new(Analysis::for_project(&root));
                        p.tree.invalidate_all();
                    }
                    for t in &mut self.tabs {
                        t.state.semantic_version = None;
                        t.state.synced_version = None;
                    }
                    self.apply_interpreter_paths();
                    self.set_status("Caches invalidated: analysis rebuilt");
                }
            }
            StartStopMacroRecording => {
                if let Some(steps) = self.macro_recording.take() {
                    if steps.is_empty() {
                        self.set_status("Macro recording stopped (nothing recorded)");
                    } else {
                        let name = format!("Macro {}", self.settings.macros.len() + 1);
                        self.settings.macros.push((name.clone(), steps));
                        let _ = self.settings.save();
                        self.set_status(format!("Recorded {name} — Edit → Macros → Play Back Last Macro"));
                    }
                } else {
                    self.macro_recording = Some(Vec::new());
                    self.set_status("Macro recording started (Edit → Macros → Start/Stop Macro Recording to finish)");
                }
            }
            PlaybackLastMacro => {
                if let Some((_, steps)) = self.settings.macros.last().cloned() {
                    self.play_macro(steps, ctx);
                } else {
                    self.set_status("No recorded macro");
                }
            }
            EditMacros => self.dialog = Dialog::Macros { selected: 0, new_name: String::new() },
            Cut | Copy | Paste => self.clipboard_action(action, ctx),
            PasteSimple => {
                if let Some(text) = self.clipboard_text() {
                    let opts = self.edit_options();
                    if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                        tab.state.insert_text(&text, &EditOptions { auto_indent: false, auto_close_brackets: false, auto_close_quotes: false, surround_selection: false, ..opts });
                    }
                } else {
                    self.set_status("Clipboard history is empty (copy inside the IDE first)");
                }
            }
            Annotate => {
                self.annotate_enabled = !self.annotate_enabled;
                self.blame = None;
                if self.annotate_enabled && self.project.as_ref().is_some_and(|p| p.git.is_none()) {
                    self.set_status("Not a Git repository");
                    self.annotate_enabled = false;
                }
            }
            ShowFileHistory => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                match (path, self.project.as_ref().and_then(|p| p.git.as_ref())) {
                    (Some(p), Some(git)) => {
                        self.git_panel.show_file_history(git, &p);
                        self.bottom = Some(BottomTool::Git);
                    }
                    _ => self.set_status("Show History needs a file in a Git repository"),
                }
            }
            StashChanges => {
                self.git_panel.tab = crate::git_panel::GitTab::Log;
                self.bottom = Some(BottomTool::Git);
                self.set_status("Use the Stash controls at the top of the Git Log tab");
            }
            AddToGitignore => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                if let (Some(p), Some(root)) = (path, self.project.as_ref().map(|p| p.root.clone())) {
                    let rel = p.strip_prefix(&root).unwrap_or(&p).display().to_string();
                    match rustpy_vcs::add_to_gitignore(&root, &rel) {
                        Ok(()) => self.set_status(format!("Added '{rel}' to .gitignore")),
                        Err(e) => self.set_status(e.to_string()),
                    }
                    if let Some(pr) = &mut self.project {
                        pr.git_refreshed = -100.0;
                    }
                }
            }
            GitBranches => self.dialog = Dialog::Branches,
            CompareWithClipboard => self.compare_with_clipboard(ctx),
            CompareFiles => {
                let start = self.project.as_ref().map(|p| p.root.clone()).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
                self.dialog = Dialog::CompareFilePick(Box::new(FileBrowser::new(start)));
            }
            ToggleMarkdownPreview => {
                self.markdown_mode = match self.markdown_mode {
                    MarkdownMode::EditorOnly => MarkdownMode::Split,
                    MarkdownMode::Split => MarkdownMode::PreviewOnly,
                    MarkdownMode::PreviewOnly => MarkdownMode::EditorOnly,
                };
            }
            OpenTask => self.open_task_dialog(),
            DeploymentConfiguration | DeploymentUpload | DeploymentDownload | DeploymentSync | DeploymentBrowse => {
                let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
                    self.set_status("Open a project first");
                    return;
                };
                let target: Vec<PathBuf> = vec![self.active.and_then(|i| self.tabs[i].state.path.clone()).unwrap_or_else(|| root.clone())];
                let err = match action {
                    DeploymentConfiguration => {
                        self.deploy.open_config(&root);
                        None
                    }
                    DeploymentUpload => {
                        self.save_all();
                        self.deploy.upload(&root, target)
                    }
                    DeploymentDownload => self.deploy.download(&root, target),
                    DeploymentSync => {
                        self.save_all();
                        self.deploy.open_sync(&root)
                    }
                    _ => self.deploy.open_browser(&root),
                };
                if let Some(e) = err {
                    self.set_status(e);
                }
            }
            ToggleAiAssistant => {
                if self.ai_panel.visible {
                    self.ai_panel.visible = false;
                } else {
                    self.ai_panel.focus();
                }
            }
            AiExplainCode | AiSuggestRefactoring | AiWriteTests | AiGenerateDocstring | AiFixError => self.ai_action(action),
            CopyAsRichText | CopyAsPlainText => {
                let Some(i) = self.active else { return };
                let plain = self.tabs[i].state.copy_text();
                if plain.is_empty() {
                    return;
                }
                if action == CopyAsPlainText {
                    ctx.copy_text(plain);
                    self.set_status("Copied as plain text");
                    return;
                }
                let (start, end) = {
                    let st = &self.tabs[i].state;
                    if st.has_selection() {
                        let r = st.primary().range();
                        (usize::from(r.start()), usize::from(r.end()))
                    } else {
                        let lines = st.selected_lines();
                        let first = st.doc.line_range(*lines.first().unwrap_or(&0)).start();
                        let last = st.doc.line_range_with_newline(*lines.last().unwrap_or(&0)).end();
                        (usize::from(first), usize::from(last))
                    }
                };
                let text = self.tabs[i].state.doc.text();
                let spans = self.tabs[i].state.highlight_spans().to_vec();
                let html = crate::editor::rich_copy::to_html(&text, start, end, &spans, &self.scheme, &self.settings.editor.font_family, self.settings.editor.font_size);
                match crate::editor::rich_copy::set_clipboard_html(&html, &text[start..end]) {
                    Ok(()) => self.set_status("Copied as rich text (HTML with syntax colors)"),
                    Err(e) => {
                        ctx.copy_text(plain);
                        self.set_status(format!("Rich text clipboard unavailable ({e}); copied plain text"));
                    }
                }
            }
            LearnIdeFeatures => {
                self.learn.visible = !self.learn.visible;
                if self.learn.completed.is_empty() {
                    self.learn.completed = self.settings.learned_lessons.iter().cloned().collect();
                }
            }
            ExportSettings | ImportSettings | RestoreDefaultSettings => {
                let home = dirs::home_dir().unwrap_or_default();
                let mode = match action {
                    ExportSettings => 0,
                    ImportSettings => 1,
                    _ => 2,
                };
                let path = if mode == 2 { String::new() } else { home.join("rustpy-settings.json").display().to_string() };
                self.dialog = Dialog::ManageSettings { mode, path, result: None };
            }
            SwitchTask => self.open_switch_task_popup(),
            CloseActiveTask => self.close_active_task(),
            SaveContext => self.dialog = Dialog::SaveContext(String::new()),
            LoadContext => self.open_load_context_popup(),
            ClearContext => self.restore_context(rustpy_settings::tasks::EditorContext::default(), true),
            ShowLogInFiles => {
                let dir = rustpy_settings::Settings::config_dir().join("log");
                let opener = if cfg!(target_os = "macos") { "open" } else if cfg!(windows) { "explorer" } else { "xdg-open" };
                match std::process::Command::new(opener).arg(&dir).spawn() {
                    Ok(_) => self.set_status(format!("Opened {}", dir.display())),
                    Err(e) => self.set_status(format!("Log folder: {} ({e})", dir.display())),
                }
            }
            AddRemoteInterpreter => self.dialog = Dialog::RemoteInterpreter { kind: "ssh".into(), target: String::new(), python: "python3".into(), error: None },
            QuickList => {
                let items: Vec<(String, String)> = self.settings.quick_list.iter().filter_map(|id| Keymap::action_by_id(id).map(|a| (a.text().to_string(), self.keymap.shortcut_text(a)))).collect();
                if items.is_empty() {
                    self.set_status("Quick List is empty: add action ids in Settings › Keymap › Quick List");
                } else {
                    self.choice = Some(ChoicePopup { kind: ChoiceKind::QuickList, title: "Quick List".into(), items, selected: 0 });
                }
            }
            TrustProject => self.trust_current_project(),
            ToggleSemanticHighlighting => {
                self.settings.semantic_highlighting = !self.settings.semantic_highlighting;
                let _ = self.settings.save();
            }
            OpenInBrowser => {
                if let Some(p) = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()) {
                    let browser = self.settings.browser.trim().to_string();
                    let cmd = if browser.is_empty() { if cfg!(target_os = "macos") { "open".to_string() } else if cfg!(windows) { "cmd".to_string() } else { "xdg-open".to_string() } } else { browser };
                    let mut command = std::process::Command::new(&cmd);
                    if cfg!(windows) && cmd == "cmd" {
                        command.args(["/C", "start", ""]);
                    }
                    match command.arg(&p).spawn() {
                        Ok(_) => self.set_status(format!("Opened {} in browser", p.display())),
                        Err(e) => self.set_status(format!("Cannot open browser: {e}")),
                    }
                }
            }
            BuildSphinxDocs => {
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                let docs = ["docs", "doc", "."].iter().map(|d| root.join(d)).find(|d| d.join("conf.py").exists());
                match docs {
                    Some(d) => {
                        let rel = d.strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_else(|_| d.display().to_string());
                        let rel = if rel.is_empty() { ".".to_string() } else { rel };
                        let cfg = RunConfig { name: "Sphinx docs".into(), kind: rustpy_run::RunConfigKind::PythonModule { module: "sphinx".into() }, parameters: format!("-M html {rel} {rel}/_build"), working_dir: Some(root.clone()), temporary: true, ..Default::default() };
                        self.run_config(cfg);
                    }
                    None => self.set_status("No Sphinx project found (docs/conf.py). Install sphinx and run sphinx-quickstart."),
                }
            }
            RunManageTask => {
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                if root.join("manage.py").exists() {
                    self.dialog = Dialog::ManageTask(String::new());
                } else {
                    self.set_status("No manage.py in the project root (Django)");
                }
            }
            OpenProject => {
                let start = self.project.as_ref().map(|p| p.root.clone()).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
                self.dialog = Dialog::OpenPath(Box::new(FileBrowser::new(start)));
            }
            NewProject => {
                let start = self.project.as_ref().and_then(|p| p.root.parent().map(Path::to_path_buf)).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
                self.dialog = Dialog::NewProject(Box::new(NewProjectState::new(start)));
            }
            CloseProject => self.close_project(),
            GetFromVcs => {
                let dir = self.project.as_ref().and_then(|p| p.root.parent().map(Path::to_path_buf)).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
                self.dialog = Dialog::CloneRepo(Box::new(CloneState { url: String::new(), dir: dir.display().to_string(), rx: None, log: String::new() }));
            }
            CodeCleanup => self.code_cleanup(),
            CheckRegExp => {
                let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) else { return };
                let caret = tab.state.primary().head();
                let text = tab.state.doc.text();
                let parse = tab.state.syntax().clone();
                let inj = rustpy_regex::injections(&text, &parse).into_iter().find(|j| j.string_range.contains_inclusive(caret));
                match inj {
                    Some(j) => self.dialog = Dialog::CheckRegex { pattern: j.pattern.clone(), flags: if j.verbose { "VERBOSE".into() } else { String::new() }, sample: String::new(), result: None, error: None, rx: None },
                    None => self.set_status("Place the caret inside a regular expression string (re.compile(...), re.match(...), …)"),
                }
            }
            FillParagraph => self.fill_paragraph(),
            RefactorThis => self.open_refactor_this(),
            PullMembersUp => self.open_member_refactoring(MemberRefactoring::PullUp),
            PushMembersDown => self.open_member_refactoring(MemberRefactoring::PushDown),
            ExtractSuperclass => self.open_member_refactoring(MemberRefactoring::ExtractSuperclass),
            MakeAbstract => {
                let Some(i) = self.active else { return };
                self.sync_analysis_now();
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let r = rustpy_semantic::refactor2::make_abstract(&analysis, &file, caret);
                self.apply_refactoring(r);
            }
            ImplementAbstractMethods => {
                let Some(i) = self.active else { return };
                self.sync_analysis_now();
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let r = rustpy_semantic::refactor2::implement_abstract_methods(&analysis, &file, caret);
                self.apply_refactoring(r);
            }
            ConvertToDataclass => {
                let Some(i) = self.active else { return };
                self.sync_analysis_now();
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let r = rustpy_semantic::refactor2::convert_to_dataclass(&analysis, &file, caret);
                self.apply_refactoring(r);
            }
            AddTypeHints => {
                let Some(i) = self.active else { return };
                self.sync_analysis_now();
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let r = rustpy_semantic::refactor2::add_type_hints(&analysis, &file, caret);
                self.apply_refactoring(r);
            }
            IntroduceTypeAlias => {
                let Some(i) = self.active else { return };
                let Some((_, file)) = self.analysis_file(i) else { return };
                let k = self.tabs[i].state.primary();
                if !k.has_selection() {
                    self.set_status("Select a type annotation expression to introduce an alias");
                    return;
                }
                let r = rustpy_semantic::refactor2::introduce_type_alias(&file, k.range(), "Alias");
                self.apply_refactoring(r);
            }
            InlineTypeAlias => {
                let Some(i) = self.active else { return };
                self.sync_analysis_now();
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let r = rustpy_semantic::refactor2::inline_type_alias(&analysis, &file, caret);
                self.apply_refactoring(r);
            }
            ConvertToPackage => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                match path {
                    Some(p) => match rustpy_semantic::refactor2::convert_to_package(&p) {
                        Ok(ops) => self.apply_file_ops(ops, "Convert to package"),
                        Err(e) => self.set_status(e),
                    },
                    None => self.set_status("Open a module file first"),
                }
            }
            ConvertToModule => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                match path.and_then(|p| if p.file_name().and_then(|n| n.to_str()) == Some("__init__.py") { p.parent().map(Path::to_path_buf) } else { None }) {
                    Some(dir) => match rustpy_semantic::refactor2::convert_to_module(&dir) {
                        Ok(ops) => self.apply_file_ops(ops, "Convert to module"),
                        Err(e) => self.set_status(e),
                    },
                    None => self.set_status("Open the package's __init__.py first"),
                }
            }
            MoveSymbol => {
                let Some(i) = self.active else { return };
                if self.analysis_file(i).is_none() {
                    self.set_status("Move works for Python files in a project");
                    return;
                }
                let start = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                self.dialog = Dialog::MoveSymbolPick(Box::new(FileBrowser::new(start)));
            }
            RenameModule => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                match path {
                    Some(p) => {
                        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        self.dialog = Dialog::RenameModule { path: p, name };
                    }
                    None => self.set_status("Open the module to rename first"),
                }
            }
            ExtractVariable => self.start_extract(ExtractKind::Variable),
            ExtractConstant => self.start_extract(ExtractKind::Constant),
            ExtractField => self.start_extract(ExtractKind::Field),
            ExtractParameter => self.start_extract(ExtractKind::Parameter),
            ExtractMethod => {
                if let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) {
                    let k = tab.state.primary();
                    if k.has_selection() {
                        self.dialog = Dialog::ExtractMethod { range: k.range(), name: "extracted".into(), error: None };
                    } else {
                        self.set_status("Select the statements to extract into a method");
                    }
                }
            }
            Inline => {
                let Some(i) = self.active else { return };
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let r = refactor::inline_variable(&analysis, &file, caret);
                self.apply_refactoring(r);
            }
            SafeDelete => self.safe_delete_at_caret(),
            MoveRefactoring => self.move_refactoring(),
            ChangeSignature => self.open_change_signature(),
            RunAllTests => self.run_tests(Vec::new(), ""),
            RunDoctests => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                match path {
                    Some(p) if p.extension().and_then(|e| e.to_str()) == Some("py") => {
                        let mut cfg = RunConfig { name: format!("doctest {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), kind: rustpy_run::RunConfigKind::PythonModule { module: "doctest".into() }, parameters: format!("-v \"{}\"", p.display()), temporary: true, ..Default::default() };
                        cfg.working_dir = p.parent().map(Path::to_path_buf);
                        self.run_config(cfg);
                    }
                    _ => self.set_status("Open a Python file with doctests first"),
                }
            }
            DetachTab => {
                if let Some(i) = self.active {
                    if self.tabs.len() > 1 || self.detached.is_none() {
                        self.detached = Some(i);
                        // Move the active editor to another tab in the main window.
                        if let Some(j) = (0..self.tabs.len()).find(|j| *j != i) {
                            self.active = Some(j);
                        }
                    }
                }
            }
            ReattachTab => {
                if let Some(i) = self.detached.take() {
                    self.active = Some(i.min(self.tabs.len().saturating_sub(1)));
                    self.focus_editor = true;
                }
            }
            RunTestsInFile => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                match path {
                    Some(p) if p.extension().and_then(|e| e.to_str()) == Some("py") => self.run_tests(vec![p.display().to_string()], ""),
                    _ => self.set_status("Open a Python test file first"),
                }
            }
            RerunFailedTests => {
                if let Err(e) = self.test_panel.rerun_failed() {
                    self.set_status(e);
                } else {
                    self.bottom = Some(BottomTool::Tests);
                }
            }
            ToggleTestsView => self.toggle_bottom(BottomTool::Tests),
            TogglePythonPackages => self.toggle_bottom(BottomTool::Packages),
            ToggleHierarchyView => self.toggle_bottom(BottomTool::Hierarchy),
            ToggleServicesView => self.toggle_bottom(BottomTool::Services),
            ToggleCoverageView => self.toggle_bottom(BottomTool::Coverage),
            ToggleHttpClientView => self.toggle_bottom(BottomTool::HttpClient),
            ToggleDatabaseView => self.toggle_bottom(BottomTool::Database),
            ToggleDiagramView => self.toggle_bottom(BottomTool::Diagram),
            ToggleEndpointsView => self.toggle_bottom(BottomTool::Endpoints),
            ShowUmlDiagram => self.show_diagram(),
            UpdateCopyright => self.update_copyright(),
            CopyFile => {
                if let Some(p) = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()) {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let stem = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                    let _ = name;
                    self.dialog = Dialog::NewFileKind { dir: p.parent().map(Path::to_path_buf).unwrap_or_default(), kind: "copy", name: format!("{stem}_copy{ext}") };
                    self.copy_source = Some(p);
                }
            }
            RunHttpRequest => {
                if let Some(i) = self.active {
                    let line = self.tabs[i].state.doc.line_of(self.tabs[i].state.primary().head());
                    self.run_http_at(i, line);
                }
            }
            ToggleProfilerView => self.toggle_bottom(BottomTool::Profiler),
            RunWithCoverage | ProfileRun => {
                let current = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone()).filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py"));
                let selected = self.project.as_ref().and_then(|p| p.run_configs.selected_config().cloned());
                let Some(cfg) = selected.or_else(|| current.map(|p| RunConfig::for_script(&p))) else {
                    self.set_status("Nothing to run: open a Python file or create a run configuration");
                    return;
                };
                self.save_all();
                let Some(p) = &self.project else { return };
                let root = p.root.clone();
                let interp = p.interpreter.clone();
                let id = self.next_session_id;
                self.next_session_id += 1;
                if action == RunWithCoverage {
                    match rustpy_run::coverage::run_with_coverage_opts(id, &cfg, interp.as_ref(), &root, &self.coverage_panel.options()) {
                        Ok(run) => {
                            self.coverage_panel.start(run);
                            self.bottom = Some(BottomTool::Coverage);
                        }
                        Err(e) => self.set_status(format!("Cannot run with coverage: {e}")),
                    }
                } else {
                    match rustpy_run::run_with_profiler(id, &cfg, interp.as_ref(), &root) {
                        Ok(run) => {
                            self.profiler_panel.start(run);
                            self.bottom = Some(BottomTool::Profiler);
                        }
                        Err(e) => self.set_status(format!("Cannot profile: {e}")),
                    }
                }
            }
            TypeHierarchy => self.show_hierarchy(HierarchyKind::Subtypes),
            MethodHierarchy => self.show_hierarchy(HierarchyKind::Method),
            CallHierarchy => self.show_hierarchy(HierarchyKind::Callers),
            GotoImplementation => {
                let Some(i) = self.active else { return };
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let files = self.project_files();
                let locs = hierarchy::implementations(&analysis, &file, caret, &files);
                self.navigate_locations(locs, "No implementations found");
            }
            GotoSuperMethod => {
                let Some(i) = self.active else { return };
                let Some((analysis, file)) = self.analysis_file(i) else { return };
                let caret = self.tabs[i].state.primary().head();
                let locs = hierarchy::super_methods(&analysis, &file, caret);
                self.navigate_locations(locs, "No super method found");
            }
            InstallRequirements => {
                let path = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
                match path {
                    Some(p) if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("requirements")) => {
                        self.packages_panel.interpreter = self.project.as_ref().and_then(|p| p.interpreter.as_ref().map(|i| i.path.clone()));
                        if let Some(e) = self.packages_panel.install_requirements(&p) {
                            self.set_status(e);
                        }
                        self.bottom = Some(BottomTool::Packages);
                    }
                    _ => self.set_status("Open a requirements.txt file first"),
                }
            }
            SurroundWith => self.open_surround_with(),
            InsertLiveTemplate => self.open_insert_live_template(),
            PasteFromHistory => {
                if self.clipboard_history.is_empty() {
                    self.set_status("Clipboard history is empty");
                } else {
                    let items = self.clipboard_history.iter().enumerate().map(|(i, t)| (format!("{}", i + 1), preview_line(t))).collect();
                    self.choice = Some(ChoicePopup { kind: ChoiceKind::PasteHistory, title: "Paste from History".into(), items, selected: 0 });
                }
            }
            CopyPath => self.open_copy_path(),
            CopyReference => self.open_copy_path(),
            CompleteStatement => self.complete_statement(),
            Unwrap => self.unwrap_statement(),
            ContextInfo => {
                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                    let crumbs = tab.state.breadcrumbs();
                    let text = if crumbs.is_empty() { "(top level)".to_string() } else { crumbs.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>().join(" › ") };
                    self.context_info = Some((text, ctx.input(|i| i.time)));
                }
            }
            QuickDefinition => self.quick_definition(),
            HippieCompletion => self.hippie_complete(),
            LastEditLocation => {
                if let Some((path, off)) = self.last_edit_location.clone() {
                    self.navigate_to(&path, TextRange::empty(off));
                }
            }
            RecentFiles => self.open_recent_files_popup(),
            RecentLocations => self.open_recent_locations_popup(),
            ToggleBookmark => self.toggle_bookmark(None),
            ToggleBookmarkWithMnemonic => self.dialog = Dialog::BookmarkDescription { index: usize::MAX, text: String::new() },
            ShowBookmarks => self.open_bookmarks_popup(),
            ToggleBookmarksView => {
                self.left_tool = if self.left_tool == LeftTool::Bookmarks { LeftTool::Project } else { LeftTool::Bookmarks };
                self.settings.appearance.show_tool_window_bars = true;
            }
            NextBookmark | PreviousBookmark => self.cycle_bookmark(action == NextBookmark),
            Generate => self.open_generate(),
            Run => self.run_action(false),
            RunContext => self.run_action(true),
            ExecuteInConsole => self.execute_selection_in_console(),
            RunFileInConsole => self.run_file_in_console(),
            RunCell => self.run_cell_at_caret(false),
            RunCellAndAdvance => self.run_cell_at_caret(true),
            Debug => self.debug_action(false),
            DebugContext => self.debug_action(true),
            Stop => {
                if self.test_panel.is_running() {
                    self.test_panel.stop();
                } else if self.debug.as_ref().is_some_and(|d| d.is_active()) {
                    if let Some(d) = &mut self.debug {
                        d.stop();
                    }
                } else {
                    self.stop_action();
                }
            }
            ToggleDebugView => self.toggle_bottom(BottomTool::Debug),
            ToggleLineBreakpoint => {
                if let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) {
                    if let Some(path) = tab.state.path.clone() {
                        let line = tab.state.doc.line_of(tab.state.primary().head());
                        self.toggle_breakpoint(&path, line);
                    }
                }
            }
            ViewBreakpoints => self.dialog = Dialog::Breakpoints,
            StepOver => {
                if let Some(d) = &mut self.debug {
                    d.step_over();
                }
            }
            StepInto => {
                if let Some(d) = &mut self.debug {
                    d.step_into();
                }
            }
            StepOut => {
                if let Some(d) = &mut self.debug {
                    d.step_out();
                }
            }
            Resume => {
                if let Some(d) = &mut self.debug {
                    d.continue_();
                }
            }
            EvaluateExpression => {
                let seed = self.selected_text_seed().unwrap_or_default();
                self.dialog = Dialog::EvaluateExpression(seed);
            }
            RunToCursor => {
                if let (Some(tab), Some(d)) = (self.active.and_then(|i| self.tabs.get(i)), &mut self.debug) {
                    if let Some(path) = tab.state.path.clone() {
                        let line = tab.state.doc.line_of(tab.state.primary().head()) + 1;
                        let mut bps = self.breakpoints.get(&path).cloned().unwrap_or_default();
                        bps.insert(line);
                        d.set_breakpoints(&path, bps.iter().map(|l| Breakpoint { line: *l, condition: None, log_message: None, enabled: true, verified: false }).collect());
                        d.continue_();
                    }
                }
            }
            ChooseRunConfiguration | EditRunConfigurations => self.dialog = Dialog::RunConfigurations,
            ToggleGitView | VcsPopup => self.toggle_bottom(BottomTool::Git),
            Commit => {
                self.save_all();
                self.bottom = Some(BottomTool::Git);
                self.git_panel.tab = crate::git_panel::GitTab::LocalChanges;
                self.git_panel.focus_message = true;
                if let Some(p) = &self.project {
                    if let Some(g) = &p.git {
                        self.git_panel.refresh(g, 0.0);
                    }
                }
            }
            Push => self.push_in_background(),
            UpdateProject => {
                let msg = self.project.as_ref().and_then(|p| p.git.as_ref().map(|g| (g, &p.root))).map(|(g, root)| {
                    crate::git_panel::snapshot_working_tree(g, root, "Before update", false);
                    match g.run_git(&["pull", "--ff-only"]) {
                        Ok(o) => format!("Updated: {}", o.lines().last().unwrap_or("done")),
                        Err(e) => e.to_string(),
                    }
                });
                if let Some(m) = msg {
                    self.set_status(m);
                    self.reload_changed_files();
                }
            }
            ToggleRunView => self.toggle_bottom(BottomTool::Run),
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
            ToggleTerminal => {
                if self.bottom == Some(BottomTool::Terminal) && self.terminal_panel.focused {
                    self.bottom = None;
                    self.focus_editor = true;
                } else {
                    self.bottom = Some(BottomTool::Terminal);
                    self.terminal_panel.request_focus();
                }
            }
            TogglePythonConsole => {
                self.bottom = Some(BottomTool::PythonConsole);
                self.py_console.request_focus();
            }
            ToggleProblemsView => self.toggle_bottom(BottomTool::Problems),
            ToggleTodoView => self.toggle_bottom(BottomTool::Todo),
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
            ToggleInlayParameterHints | ToggleInlayTypeHints => {
                if action == ToggleInlayParameterHints {
                    self.settings.editor.inlay_parameter_hints = !self.settings.editor.inlay_parameter_hints;
                } else {
                    self.settings.editor.inlay_type_hints = !self.settings.editor.inlay_type_hints;
                }
                let _ = self.settings.save();
                for t in &mut self.tabs {
                    t.state.semantic_version = None;
                }
            }
            ToggleFullScreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            QuickSwitchScheme => self.dialog = Dialog::QuickSwitch(Box::default()),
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

    /// Re-reads settings from disk and re-applies theme, scheme, keymap and templates.
    fn reload_settings(&mut self, ctx: &egui::Context) {
        self.settings = Settings::load();
        self.theme = UiTheme::for_name(&self.settings.appearance.theme);
        self.scheme = settings_ui::scheme_by_name(&self.settings.editor.color_scheme).unwrap_or_else(ColorScheme::darcula);
        self.theme.apply(ctx);
        self.keymap = Keymap::preset(&self.settings.keymap);
        self.shortcuts_applied = false;
        self.templates = load_templates();
    }

    fn toggle_bottom(&mut self, tool: BottomTool) {
        self.bottom = if self.bottom == Some(tool) { None } else { Some(tool) };
    }

    fn cycle_tab(&mut self, delta: i32) {
        if self.tabs.is_empty() {
            return;
        }
        let group = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.group).unwrap_or(0);
        let members: Vec<usize> = self.tabs.iter().enumerate().filter(|(_, t)| t.group == group).map(|(i, _)| i).collect();
        if members.is_empty() {
            return;
        }
        let n = members.len() as i32;
        let cur = self.active.and_then(|a| members.iter().position(|m| *m == a)).unwrap_or(0) as i32;
        self.active = Some(members[(((cur + delta) % n + n) % n) as usize]);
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
        self.find_step_impl(backwards, false);
    }

    fn find_step_impl(&mut self, backwards: bool, incremental: bool) {
        let q = self.find.query.clone();
        let cs = self.find.case_sensitive;
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            let found = if incremental { tab.state.find_incremental(&q, cs) } else { tab.state.find_next(&q, cs, backwards) };
            if !found {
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
        // Template stops must follow the edits of the last frame before keys use them.
        if self.template_session.is_some() {
            self.sync_template_session();
        }
        // Double Shift → Search Everywhere.
        let shift_pressed = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::ShiftLeft | egui::Key::ShiftRight, pressed: true, repeat: false, modifiers, .. } if !modifiers.ctrl && !modifiers.alt)));
        if shift_pressed {
            let now = ui.input(|i| i.time);
            if now - self.last_shift_press < 0.35 && !self.everywhere.visible {
                self.open_everywhere(EverywhereTab::All);
                self.last_shift_press = -10.0;
            } else {
                self.last_shift_press = now;
            }
        }
        if self.everywhere.visible || self.find_in_files.visible {
            // Popups own the keyboard (arrows/enter/escape are handled inside them).
            for key in [egui::Key::ArrowUp, egui::Key::ArrowDown, egui::Key::Enter, egui::Key::Tab] {
                let _ = key;
            }
        }
        if self.completion.visible {
            let n = self.completion.items.len();
            let consume = |ui: &mut egui::Ui, key: egui::Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            if consume(ui, egui::Key::ArrowDown) && n > 0 {
                self.completion.selected = (self.completion.selected + 1) % n;
            }
            if consume(ui, egui::Key::ArrowUp) && n > 0 {
                self.completion.selected = (self.completion.selected + n - 1) % n;
            }
            if consume(ui, egui::Key::PageDown) && n > 0 {
                self.completion.selected = (self.completion.selected + 8).min(n - 1);
            }
            if consume(ui, egui::Key::PageUp) {
                self.completion.selected = self.completion.selected.saturating_sub(8);
            }
            if consume(ui, egui::Key::Enter) {
                self.accept_completion(false);
            } else if consume(ui, egui::Key::Tab) {
                // A typed live-template abbreviation (iter, super, main…) expands on
                // Tab even with the lookup open, as in PyCharm.
                self.completion.visible = false;
                if !self.try_expand_abbreviation() {
                    self.completion.visible = true;
                    self.accept_completion(true);
                }
            }
            if consume(ui, egui::Key::Escape) {
                self.completion.visible = false;
            }
        }
        if self.quick_doc.is_some() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.quick_doc = None;
        }
        if self.choice.is_some() {
            let n = self.choice.as_ref().map(|c| c.items.len()).unwrap_or(0);
            let consume = |ui: &mut egui::Ui, key: egui::Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
            if consume(ui, egui::Key::ArrowDown) && n > 0 {
                if let Some(c) = &mut self.choice {
                    c.selected = (c.selected + 1).min(n - 1);
                }
            }
            if consume(ui, egui::Key::ArrowUp) {
                if let Some(c) = &mut self.choice {
                    c.selected = c.selected.saturating_sub(1);
                }
            }
            if consume(ui, egui::Key::Enter) {
                let s = self.choice.as_ref().map(|c| c.selected).unwrap_or(0);
                self.apply_choice(s);
            } else if consume(ui, egui::Key::Escape) {
                if matches!(self.choice.as_ref().map(|c| c.kind), Some(ChoiceKind::ExtractOccurrences(..))) {
                    self.sticky_highlights.clear();
                }
                self.choice = None;
                self.focus_editor = true;
            } else {
                for (n_key, key) in [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9].into_iter().enumerate() {
                    if consume(ui, key) && n_key < n {
                        ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
                        self.apply_choice(n_key);
                        break;
                    }
                }
            }
        } else if !self.completion.visible && ui.input(|i| i.key_pressed(egui::Key::Tab) && i.modifiers.is_none()) {
            let handled = if self.template_session.is_some() {
                self.next_template_stop();
                self.template_session.is_some() || true
            } else {
                self.try_expand_emmet() || self.try_expand_abbreviation()
            };
            if handled {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
            }
        } else if !self.completion.visible && self.caret_in_template_variable() && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.is_none()) {
            // Enter finishes the variable being edited (like Tab), as in PyCharm.
            self.next_template_stop();
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.template_session = None;
            self.sticky_highlights.clear();
        }
        if self.template_session.is_some() {
            self.sync_template_session();
        }
        if self.intentions.is_some() {
            for key in [egui::Key::ArrowUp, egui::Key::ArrowDown, egui::Key::Enter, egui::Key::Escape] {
                // Peek without consuming: the popup reads key_pressed itself, but keep the editor from acting.
                if ui.input(|i| i.key_pressed(key)) {
                    ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { key: k, pressed: true, .. } if *k == key)));
                    let _ = match key {
                        egui::Key::ArrowUp => self.intentions.as_mut().map(|(_, s)| *s = s.saturating_sub(1)),
                        egui::Key::ArrowDown => self.intentions.as_mut().map(|(f, s)| *s = (*s + 1).min(f.len().saturating_sub(1))),
                        egui::Key::Enter => {
                            let s = self.intentions.as_ref().map(|(_, s)| *s).unwrap_or(0);
                            self.apply_intention(s);
                            Some(())
                        }
                        _ => {
                            self.intentions = None;
                            Some(())
                        }
                    };
                }
            }
        }
        if self.param_info.is_some() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.param_info = None;
        }
        if self.everywhere.visible || self.find_in_files.visible || self.nav.popup_visible() {
            // Let the popup's text field keep focus; the editor must not see these keys.
            let pressed_esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
            if pressed_esc {
                self.focus_editor = true;
            }
            return;
        }
        let pressed: Vec<(egui::Key, Option<egui::Key>, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => Some((*key, *physical_key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        let editor_focused = self.active.and_then(|i| self.tabs.get(i)).map(|t| ui.memory(|m| m.has_focus(t.view.id))).unwrap_or(false);
        let terminal_focused = (self.bottom == Some(BottomTool::Terminal) && self.terminal_panel.focused) || (self.bottom == Some(BottomTool::PythonConsole) && self.py_console.focused);
        for (key, physical_key, mods) in pressed {
            let Some(action) = self.keymap.lookup_key(key, physical_key, mods) else { continue };
            if self.bottom == Some(BottomTool::Run) && self.run_panel.focused && matches!(action, Action::Find | Action::FindNext | Action::FindPrevious) {
                continue; // the Run console has its own find bar
            }
            if terminal_focused && !matches!(action, Action::ToggleTerminal | Action::HideAllToolWindows | Action::ToggleProjectView | Action::Switcher | Action::SearchEverywhere | Action::FindAction | Action::Exit | Action::Settings | Action::Run | Action::Stop | Action::NextTab | Action::PreviousTab) {
                continue; // let the shell see the key (Terminal → "Override IDE shortcuts")
            }
            if view::is_editor_action(action) && editor_focused {
                continue; // the editor handles it
            }
            if matches!(action, Action::Cut | Action::Copy | Action::Paste) && !editor_focused && ui.memory(|m| m.focused().is_some()) {
                // Shift+Insert & co. in a text field: hand it egui's clipboard event.
                Self::forward_clipboard_chord(ui, action, key, mods);
                continue;
            }
            if matches!(action, Action::Escape) && !self.find.visible && !matches!(self.dialog, Dialog::None) {
                self.dialog = Dialog::None;
                // Like Cancel: the editor gets the keyboard back.
                self.focus_editor = true;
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
                item(ui, &mut pending, Action::NewProject);
                item(ui, &mut pending, Action::NewFile);
                item(ui, &mut pending, Action::NewScratchFile);
                item(ui, &mut pending, Action::OpenProject);
                item(ui, &mut pending, Action::GetFromVcs);
                item(ui, &mut pending, Action::CopyFile);
                item(ui, &mut pending, Action::TrustProject);
                item(ui, &mut pending, Action::CloseProject);
                item(ui, &mut pending, Action::InvalidateCaches);
                ui.menu_button("Manage IDE Settings", |ui| {
                    for a in [Action::ExportSettings, Action::ImportSettings, Action::RestoreDefaultSettings] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Recent Projects", |ui| {
                    let recents = self.settings.recent_projects.clone();
                    if recents.is_empty() {
                        ui.label("(none)");
                    }
                    for p in recents {
                        if ui.button(p.display().to_string()).clicked() {
                            self.request_open_project(&p);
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
                ui.menu_button("Macros", |ui| {
                    for a in [Action::StartStopMacroRecording, Action::PlaybackLastMacro, Action::EditMacros] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.separator();
                for a in [Action::Cut, Action::Copy, Action::CopyAsRichText, Action::CopyAsPlainText, Action::Paste, Action::PasteFromHistory, Action::PasteSimple, Action::CopyPath, Action::CompareWithClipboard, Action::CompareFiles, Action::LocalHistory, Action::ReloadFromDisk, Action::Synchronize] {
                    item(ui, &mut pending, a);
                }
                ui.separator();
                ui.menu_button("Find", |ui| {
                    for a in [Action::Find, Action::Replace, Action::FindNext, Action::FindPrevious, Action::FindWordAtCaret, Action::FindInFiles, Action::ReplaceInFiles, Action::SearchStructurally, Action::ReplaceStructurally, Action::FindUsages, Action::ShowUsages] {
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
                ui.menu_button("Lines", |ui| {
                    for a in [Action::SortLines, Action::ReverseLines, Action::RemoveDuplicateLines, Action::TrimTrailingWhitespace, Action::ConvertIndentsToSpaces, Action::ConvertIndentsToTabs] {
                        item(ui, &mut pending, a);
                    }
                });
            });
            ui.menu_button("View", |ui| {
                ui.menu_button("Inlay Hints", |ui| {
                    for a in [Action::ToggleInlayParameterHints, Action::ToggleInlayTypeHints, Action::ToggleMarkdownPreview, Action::ToggleSemanticHighlighting] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Tool Windows", |ui| {
                    for a in [Action::ToggleProjectView, Action::ToggleStructureView, Action::ToggleBookmarksView, Action::ToggleTerminal, Action::TogglePythonConsole, Action::TogglePythonPackages, Action::ToggleRunView, Action::ToggleDebugView, Action::ToggleProblemsView, Action::ToggleTodoView, Action::ToggleGitView, Action::ToggleServicesView, Action::ToggleEndpointsView, Action::ToggleAiAssistant] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Appearance", |ui| {
                    ui.checkbox(&mut self.settings.appearance.show_tool_window_bars, "Tool Window Bars");
                    ui.checkbox(&mut self.settings.appearance.show_status_bar, "Status Bar");
                    ui.add_enabled(false, egui::Checkbox::new(&mut self.settings.appearance.show_navigation_bar, "Navigation Bar")).on_disabled_hover_text("Not supported yet");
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
                for a in [Action::SearchEverywhere, Action::FindAction, Action::GoToClass, Action::GoToFile, Action::GoToSymbol, Action::GoToLine, Action::GoToDeclaration, Action::GotoImplementation, Action::GoToTypeDeclaration, Action::GoToTest, Action::FileStructure, Action::RecentFiles, Action::RecentLocations, Action::Switcher, Action::NavigateBack, Action::NavigateForward, Action::NextError, Action::PreviousError, Action::NextTab, Action::PreviousTab, Action::SelectInProjectView, Action::GotoSuperMethod, Action::TypeHierarchy, Action::MethodHierarchy, Action::CallHierarchy, Action::ShowUmlDiagram] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Code", |ui| {
                for a in [Action::CodeCompletion, Action::SmartTypeCompletion, Action::ParameterInfo, Action::QuickDocumentation, Action::ShowIntentionActions, Action::Generate, Action::SurroundWith, Action::InsertLiveTemplate, Action::CompleteStatement, Action::CommentLine, Action::CommentBlock, Action::ReformatCode, Action::CodeCleanup, Action::FillParagraph, Action::CheckRegExp, Action::GenerateDocstring, Action::UpdateCopyright, Action::OptimizeImports] {
                    item(ui, &mut pending, a);
                }
                ui.menu_button("AI Actions", |ui| {
                    for a in [Action::ToggleAiAssistant, Action::AiExplainCode, Action::AiSuggestRefactoring, Action::AiWriteTests, Action::AiGenerateDocstring, Action::AiFixError] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Folding", |ui| {
                    for a in [Action::ToggleFold, Action::ExpandRegion, Action::CollapseRegion, Action::ExpandAll, Action::CollapseAll] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Move Statement", |ui| {
                    for a in [Action::MoveStatementUp, Action::MoveStatementDown, Action::MoveLineUp, Action::MoveLineDown, Action::MoveElementLeft, Action::MoveElementRight] {
                        item(ui, &mut pending, a);
                    }
                });
            });
            ui.menu_button("Refactor", |ui| {
                for a in [Action::RefactorThis, Action::Rename, Action::ChangeSignature, Action::MoveRefactoring, Action::SafeDelete, Action::Inline] {
                    item(ui, &mut pending, a);
                }
                ui.menu_button("Class", |ui| {
                    for a in [Action::PullMembersUp, Action::PushMembersDown, Action::ExtractSuperclass, Action::MakeAbstract, Action::ImplementAbstractMethods, Action::ConvertToDataclass] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Module", |ui| {
                    for a in [Action::MoveSymbol, Action::RenameModule, Action::ConvertToPackage, Action::ConvertToModule] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Types", |ui| {
                    for a in [Action::AddTypeHints, Action::IntroduceTypeAlias, Action::InlineTypeAlias] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Extract", |ui| {
                    for a in [Action::ExtractVariable, Action::ExtractConstant, Action::ExtractField, Action::ExtractParameter, Action::ExtractMethod] {
                        item(ui, &mut pending, a);
                    }
                });
            });
            ui.menu_button("Run", |ui| {
                for a in [Action::Run, Action::Debug, Action::RunContext, Action::DebugContext, Action::Stop, Action::EditRunConfigurations, Action::ToggleLineBreakpoint, Action::ViewBreakpoints, Action::StepOver, Action::StepInto, Action::StepOut, Action::Resume, Action::EvaluateExpression, Action::RunAllTests, Action::RunTestsInFile, Action::RerunFailedTests, Action::RunDoctests, Action::RunWithCoverage, Action::ProfileRun] {
                    item(ui, &mut pending, a);
                }
                ui.separator();
                for a in [Action::ExecuteInConsole, Action::RunFileInConsole, Action::RunCell, Action::RunCellAndAdvance] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Tools", |ui| {
                for a in [Action::ToggleTerminal, Action::TogglePythonConsole, Action::TogglePythonPackages, Action::ToggleHttpClientView, Action::ToggleDatabaseView, Action::RunHttpRequest] {
                    item(ui, &mut pending, a);
                }
                ui.separator();
                for a in [Action::OpenInBrowser, Action::BuildSphinxDocs, Action::RunManageTask, Action::AddRemoteInterpreter, Action::QuickList] {
                    item(ui, &mut pending, a);
                }
                ui.menu_button("Deployment", |ui| {
                    for a in [Action::DeploymentConfiguration, Action::DeploymentUpload, Action::DeploymentDownload, Action::DeploymentSync, Action::DeploymentBrowse] {
                        item(ui, &mut pending, a);
                    }
                });
                ui.menu_button("Tasks & Contexts", |ui| {
                    for a in [Action::OpenTask, Action::SwitchTask, Action::CloseActiveTask] {
                        item(ui, &mut pending, a);
                    }
                    ui.separator();
                    for a in [Action::SaveContext, Action::LoadContext, Action::ClearContext] {
                        item(ui, &mut pending, a);
                    }
                });
                let tools = self.settings.external_tools.clone();
                if !tools.is_empty() {
                    ui.menu_button("External Tools", |ui| {
                        for t in tools {
                            if ui.button(&t.name).clicked() {
                                self.pending_tool = Some(t.clone());
                                ui.close();
                            }
                        }
                    });
                }
            });
            ui.menu_button("Git", |ui| {
                for a in [Action::Commit, Action::Push, Action::UpdateProject, Action::VcsPopup, Action::GitBranches, Action::ShowDiff, Action::ShowFileHistory, Action::Annotate, Action::StashChanges, Action::AddToGitignore, Action::ToggleGitView] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Window", |ui| {
                for a in [Action::NextTab, Action::PreviousTab, Action::SplitVertically, Action::SplitHorizontally, Action::ChangeSplitOrientation, Action::MoveTabToOppositeGroup, Action::NextSplitter, Action::Unsplit, Action::UnsplitAll, Action::DetachTab, Action::ReattachTab] {
                    item(ui, &mut pending, a);
                }
            });
            ui.menu_button("Help", |ui| {
                for a in [Action::HelpTopics, Action::LearnIdeFeatures, Action::KeymapReference, Action::TipOfTheDay, Action::ShowLogInFiles, Action::About] {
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
                self.learn_observe(a);
                self.macro_record_action(a);
                continue;
            }
            self.handle_action(a, &ctx);
        }
    }

    /// Feeds an executed action to the Features Trainer.
    fn learn_observe(&mut self, a: Action) {
        if self.learn.active.is_some() && self.learn.observe_action(a) {
            self.lesson_completed();
        }
    }

    fn lesson_completed(&mut self) {
        let mut done: Vec<String> = self.learn.completed.iter().cloned().collect();
        done.sort();
        self.settings.learned_lessons = done;
        let _ = self.settings.save();
        self.set_status("Lesson complete!");
    }

    /// Opens lesson `index` in a fresh practice file.
    fn start_lesson(&mut self, index: usize) {
        let Some((id, code, caret)) = self.learn.lessons().get(index).map(|l| (l.id, l.code, l.caret)) else { return };
        let dir = Settings::config_dir().join("learn");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{}.py", id.replace('-', "_")));
        if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) {
            self.close_tab(i);
        }
        if let Err(e) = std::fs::write(&path, code) {
            self.set_status(format!("Cannot create the lesson file: {e}"));
            return;
        }
        self.open_file(&path);
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            tab.state.move_primary_to(rustpy_core::Position::new(caret.0, caret.1));
        }
        self.learn.active = Some(crate::learn_panel::ActiveLesson { index, step: 0, path });
        self.learn_seen_version = None;
        self.focus_editor = true;
    }

    /// Main toolbar: project name, run configuration selector, Run/Debug/Stop.
    fn main_toolbar(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        ui.horizontal(|ui| {
            if let Some(p) = &self.project {
                ui.label(egui::RichText::new(p.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).strong());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let running = self.run_panel.has_running() || self.debug.as_ref().is_some_and(|d| d.is_active()) || self.test_panel.is_running();
                if ui.add_enabled(running, egui::Button::new(egui::RichText::new("■").color(if running { theme.error } else { theme.text_disabled }))).on_hover_text("Stop (Ctrl+F2)").clicked() {
                    let ctx2 = ui.ctx().clone();
                    self.handle_action(Action::Stop, &ctx2);
                }
                if ui.button(egui::RichText::new("🐞").color(theme.success)).on_hover_text("Debug (Shift+F9)").clicked() {
                    self.debug_action(false);
                }
                if ui.button(egui::RichText::new("▶").color(theme.success)).on_hover_text("Run (Shift+F10)").clicked() {
                    self.run_action(false);
                }
                let selected = self.project.as_ref().and_then(|p| p.run_configs.selected_config().map(|c| c.name.clone()));
                let names: Vec<String> = self.project.as_ref().map(|p| p.run_configs.configs.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
                let label = selected.clone().unwrap_or_else(|| "Current File".to_string());
                egui::ComboBox::from_id_salt("run_config_combo").selected_text(label).width(200.0).show_ui(ui, |ui| {
                    for n in &names {
                        if ui.selectable_label(selected.as_deref() == Some(n), n).clicked() {
                            if let Some(p) = &mut self.project {
                                p.run_configs.selected = Some(n.clone());
                            }
                        }
                    }
                    ui.separator();
                    if ui.button("Edit Configurations…").clicked() {
                        self.dialog = Dialog::RunConfigurations;
                    }
                });
            });
        });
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
            let task = self.tasks.as_ref().and_then(|s| s.active_task()).filter(|t| t.id != rustpy_settings::tasks::DEFAULT_TASK_ID).map(|t| format!("Task: {} · {}", t.summary, rustpy_settings::tasks::format_duration(t.time_spent)));
            if let Some(task) = task {
                if ui.add(egui::Label::new(egui::RichText::new(task).color(theme.accent)).sense(Sense::click())).on_hover_text("Switch Task (Alt+Shift+T)").clicked() {
                    self.open_switch_task_popup();
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tab_info = self.active.and_then(|i| self.tabs.get(i)).map(|tab| {
                    let pos = tab.state.primary_position();
                    let sel: usize = tab.state.carets.iter().map(|k| usize::from(k.range().len())).sum();
                    let mut pos_text = pos.to_string();
                    if sel > 0 {
                        pos_text.push_str(&format!(" ({sel} chars)"));
                    }
                    if tab.state.carets.len() > 1 {
                        pos_text.push_str(&format!(" [{} carets]", tab.state.carets.len()));
                    }
                    (pos_text, tab.state.doc.line_ending(), tab.state.doc.encoding().label(), tab.state.doc.is_read_only(), tab.state.language_label(), tab.state.overwrite_mode)
                });
                if let Some((pos_text, le, enc_label, read_only, lang_name, overwrite)) = tab_info {
                    if ui.add(egui::Label::new(egui::RichText::new(pos_text).color(theme.text)).sense(Sense::click())).on_hover_text("Go to Line:Column (Ctrl+G)").clicked() {
                        self.dialog = Dialog::GoToLine(String::new());
                    }
                    ui.menu_button(egui::RichText::new(le.label()).color(theme.text), |ui| {
                        ui.label(egui::RichText::new("Line Separator").color(theme.text_dim).small());
                        for (label, v) in [("LF - Unix and macOS (\\n)", rustpy_text::LineEnding::Lf), ("CRLF - Windows (\\r\\n)", rustpy_text::LineEnding::CrLf), ("CR - Classic Mac OS (\\r)", rustpy_text::LineEnding::Cr)] {
                            if ui.selectable_label(le == v, label).clicked() {
                                if let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                    t.state.doc.set_line_ending(v);
                                }
                                ui.close();
                            }
                        }
                    }).response.on_hover_text("Line separator — click to convert");
                    ui.menu_button(egui::RichText::new(enc_label).color(theme.text), |ui| {
                        ui.label(egui::RichText::new("File Encoding").color(theme.text_dim).small());
                        ui.label("UTF-8 (files are written as UTF-8)");
                        if ui.button("Add encoding cookie (# -*- coding: utf-8 -*-)").clicked() {
                            if let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                let opts = EditOptions { auto_indent: false, ..Default::default() };
                                let carets = t.state.carets.clone();
                                t.state.set_carets(vec![crate::editor::Caret::at(TextSize::new(0))]);
                                t.state.insert_text("# -*- coding: utf-8 -*-\n", &opts);
                                t.state.set_carets(carets);
                            }
                            ui.close();
                        }
                    }).response.on_hover_text("File encoding");
                    let indent = if self.settings.editor.use_tab_character { "Tab".to_string() } else { format!("{} spaces", self.settings.editor.indent_size) };
                    ui.menu_button(egui::RichText::new(indent).color(theme.text), |ui| {
                        ui.label(egui::RichText::new("Indent").color(theme.text_dim).small());
                        for n in [2usize, 4, 8] {
                            if ui.selectable_label(!self.settings.editor.use_tab_character && self.settings.editor.indent_size == n, format!("{n} spaces")).clicked() {
                                self.settings.editor.use_tab_character = false;
                                self.settings.editor.indent_size = n;
                                let _ = self.settings.save();
                                ui.close();
                            }
                        }
                        if ui.selectable_label(self.settings.editor.use_tab_character, "Tab").clicked() {
                            self.settings.editor.use_tab_character = true;
                            let _ = self.settings.save();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Convert indents to spaces").clicked() {
                            if let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                let n = self.settings.editor.indent_size.max(1);
                                let text = t.state.doc.text();
                                let converted: String = text.lines().map(|l| { let lead = l.len() - l.trim_start_matches(['\t', ' ']).len(); let mut col = 0; let mut out = String::new(); for c in l[..lead].chars() { if c == '\t' { let w = n - col % n; out.push_str(&" ".repeat(w)); col += w; } else { out.push(' '); col += 1; } } out + &l[lead..] }).collect::<Vec<_>>().join("\n") + if text.ends_with('\n') { "\n" } else { "" };
                                if converted != text {
                                    let whole = TextRange::new(TextSize::new(0), t.state.doc.len());
                                    let carets = t.state.carets.clone();
                                    t.state.apply(vec![rustpy_text::Edit::replace(whole, converted)], carets, rustpy_text::EditGroup::Separate, Some("Convert indents"));
                                }
                            }
                            ui.close();
                        }
                    }).response.on_hover_text("Indentation — click to change");
                    if read_only {
                        ui.label(egui::RichText::new("read-only").color(theme.warning)).on_hover_text("This file is read-only (library/stub). Copy it into the project to edit.");
                    }
                    ui.label(egui::RichText::new(lang_name).color(theme.text_dim));
                    if overwrite {
                        ui.label(egui::RichText::new("OVR").color(theme.warning));
                    }
                }
                if let Some(branch) = self.project.as_ref().and_then(|p| p.git_branch.clone()) {
                    let resp = ui.add(egui::Label::new(egui::RichText::new(format!("Git: {branch}")).color(theme.text)).sense(Sense::click())).on_hover_text("Git branch — click for branch operations (Alt+`)");
                    if resp.clicked() {
                        self.dialog = Dialog::Branches;
                    }
                }
                let label = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.label()).unwrap_or_else(|| "No interpreter".to_string());
                if ui.add(egui::Label::new(egui::RichText::new(label).color(theme.text)).sense(Sense::click())).on_hover_text("Python interpreter — click to change").clicked() {
                    self.dialog = Dialog::InterpreterPicker;
                }
            });
        });
    }

    /// Active tab of `group`: the remembered one, else its first tab.
    fn group_active_tab(&self, group: u8) -> Option<usize> {
        if let Some(i) = self.active {
            if self.tabs.get(i).is_some_and(|t| t.group == group) {
                return Some(i);
            }
        }
        if let Some(id) = self.group_active[group as usize] {
            if let Some(i) = self.tabs.iter().position(|t| t.group == group && t.view.id == id) {
                return Some(i);
            }
        }
        self.tabs.iter().position(|t| t.group == group)
    }

    /// Split Right / Split Down: moves the active tab into the other group.
    fn split_editor(&mut self, dir: SplitDir) {
        let Some(i) = self.active else { return };
        let group = self.tabs[i].group;
        let others_in_group = self.tabs.iter().enumerate().any(|(j, t)| j != i && t.group == group);
        if self.split.is_none() {
            if !others_in_group {
                self.set_status("Open another file to split the editor (the only tab cannot be moved out of its group)");
                return;
            }
            self.split = Some(dir);
            self.tabs[i].group = group ^ 1;
        } else {
            self.split = Some(dir);
            if others_in_group {
                self.tabs[i].group = group ^ 1;
            }
        }
        self.group_active[self.tabs[i].group as usize] = Some(self.tabs[i].view.id);
        self.focus_editor = true;
    }

    /// Keeps the split state consistent: remembers active tabs and removes empty groups.
    fn sync_groups(&mut self) {
        if let Some(i) = self.active {
            if let Some(t) = self.tabs.get(i) {
                self.group_active[t.group as usize] = Some(t.view.id);
            }
        }
        if self.split.is_some() {
            let has0 = self.tabs.iter().any(|t| t.group == 0);
            let has1 = self.tabs.iter().any(|t| t.group == 1);
            if !has0 || !has1 {
                self.split = None;
                for t in &mut self.tabs {
                    t.group = 0;
                }
            }
        } else {
            for t in &mut self.tabs {
                t.group = 0;
            }
        }
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui, group: u8) {
        let group_active = self.group_active_tab(group);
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
            if tab.group != group {
                continue;
            }
            let title = tab.state.title();
            let modified = tab.state.doc.is_modified();
            let label = if modified && self.settings.editor.mark_modified_tabs_with_asterisk { format!("*{title}") } else { title };
            let is_preview = tab.preview && !modified;
            let text_w = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), theme.text)).size().x;
            let w = text_w + 40.0 + if tab.pinned { 12.0 } else { 0.0 };
            let rect = Rect::from_min_size(Pos2::new(x, bar_rect.top()), Vec2::new(w, bar_h));
            let resp = ui.interact(rect, ui.id().with(("tab", i)), Sense::click());
            let active = group_active == Some(i);
            let bg = if active { theme.tab_active_bg } else if resp.hovered() { theme.tab_hover_bg } else { theme.tab_bar_bg };
            ui.painter().rect_filled(rect, 0.0, bg);
            if active {
                ui.painter().rect_filled(Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 2.0), rect.right_bottom()), 0.0, theme.tab_underline);
            }
            let color = if modified { theme.modified } else { theme.text };
            if is_preview {
                let galley = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), color));
                let mut job = egui::text::LayoutJob::default();
                job.append(&label, 0.0, egui::text::TextFormat { font_id: font.clone(), color, italics: true, ..Default::default() });
                let g = ui.fonts_mut(|f| f.layout_job(job));
                ui.painter().galley(Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), g, color);
            } else {
                ui.painter().text(Pos2::new(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, &label, font.clone(), color);
            }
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
        let mut incremental = false;
        let mut close = false;
        let theme = self.theme.clone();
        egui::Frame::new().fill(theme.panel_bg).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(egui::TextEdit::singleline(&mut self.find.query).desired_width(280.0).hint_text("Search"));
                if self.find.focus_query {
                    resp.request_focus();
                    crate::theme::select_all_text(ui, &resp, &self.find.query);
                    self.find.focus_query = false;
                }
                if resp.changed() {
                    incremental = true;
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
            self.find_step_impl(backwards, incremental);
        }
        if close {
            self.find.visible = false;
            self.find.matches.clear();
            self.focus_editor = true;
        }
    }

    fn editor_area(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        if self.project.is_none() && self.tabs.is_empty() {
            self.welcome_screen(ui);
            return;
        }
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
        self.sync_groups();
        match self.split {
            Some(SplitDir::Horizontal) => {
                let avail = ui.available_width();
                egui::Panel::left("editor_split_right").resizable(true).default_size(avail / 2.0).min_size(120.0).max_size((avail - 120.0).max(120.0)).show(ui, |ui| self.group_area(ui, 0));
                self.group_area(ui, 1);
            }
            Some(SplitDir::Vertical) => {
                let avail = ui.available_height();
                egui::Panel::top("editor_split_down").resizable(true).default_size(avail / 2.0).min_size(80.0).max_size((avail - 80.0).max(80.0)).show(ui, |ui| self.group_area(ui, 0));
                self.group_area(ui, 1);
            }
            None => self.group_area(ui, 0),
        }
    }

    /// One editor group: its tab strip plus the editor of its active tab.
    fn group_area(&mut self, ui: &mut egui::Ui, group: u8) {
        let theme = self.theme.clone();
        self.tab_bar(ui, group);
        let Some(i) = self.group_active_tab(group) else {
            let rect = ui.available_rect_before_wrap();
            ui.painter().rect_filled(rect, 0.0, rgb(self.scheme.editor.background));
            return;
        };
        if self.active != Some(i) {
            // Inactive group: draw its editor without keyboard focus; clicking it activates the group.
            let opts = self.edit_options();
            let font_size = self.font_size();
            let keymap = self.keymap.clone();
            let tab_path = self.tabs[i].state.path.clone();
            let bp_lines = self.breakpoint_lines(tab_path.as_deref());
            let bm_lines = self.bookmark_lines(tab_path.as_deref());
            let exec_line = self.exec_point.as_ref().filter(|(p, _)| tab_path.as_deref() == Some(p.as_path())).map(|(_, l)| l.saturating_sub(1));
            let run_lines = self.run_lines(i);
            let line_changes: Vec<rustpy_vcs::LineChange> = self.line_changes.as_ref().filter(|(p, _, _)| tab_path.as_deref() == Some(p.as_path())).map(|(_, _, c)| c.clone()).unwrap_or_default();
            let focused_now;
            let keyboard = self.editor_keyboard();
            {
                let scheme = &self.scheme;
                let settings = &self.settings.editor;
                let tab = &mut self.tabs[i];
                let cfg = ViewConfig { scheme, theme: &theme, settings, opts: &opts, keymap: &keymap, font_size, search_highlights: &[], request_focus: false, run_lines: &run_lines, line_changes: &line_changes, breakpoints: &bp_lines, exec_line, bookmarks: &bm_lines, annotations: None, coverage: &[], keyboard };
                let _ = view::show(ui, &mut tab.state, &mut tab.view, &cfg);
                focused_now = tab.view.focused;
            }
            if focused_now {
                self.active = Some(i);
                self.group_active[group as usize] = Some(self.tabs[i].view.id);
            }
            return;
        }
        if self.find.visible {
            self.find_bar(ui);
        }
        if self.tabs[i].image.is_some() {
            self.image_viewer(ui, i);
            return;
        }
        if self.tabs[i].notebook.is_some() {
            self.notebook_area(ui, i);
            return;
        }
        if matches!(self.tabs[i].state.language, Language::Markdown | Language::Rst) && self.markdown_preview(ui, i) {
            return;
        }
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
        // In-place rename: Enter/Escape finish it (instead of typing a newline at
        // every occurrence); clicking away (one caret left) ends it as well.
        if let Some((tab_id, old_name)) = self.inplace_rename.clone() {
            let tab = &self.tabs[i];
            if tab.view.id != tab_id || tab.state.carets.len() < 2 {
                self.inplace_rename = None;
            } else if ui.input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || inp.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                let tab = &mut self.tabs[i];
                let head = tab.state.primary().head();
                let new_name = tab.state.doc.word_range_at(head).map(|r| tab.state.doc.slice(r)).unwrap_or_default();
                tab.state.set_carets(vec![crate::editor::Caret::at(head)]);
                self.inplace_rename = None;
                if new_name.is_empty() || new_name == old_name {
                    self.set_status("Rename finished");
                } else {
                    self.set_status(format!("Renamed `{old_name}` to `{new_name}`"));
                }
            }
        }
        let opts = self.edit_options();
        let font_size = self.font_size();
        let keymap = self.keymap.clone();
        let request_focus = std::mem::take(&mut self.focus_editor) && !self.find.visible;
        let run_lines = self.run_lines(i);
        let tab_path = self.tabs[i].state.path.clone();
        let bp_lines = self.breakpoint_lines(tab_path.as_deref());
        let bm_lines = self.bookmark_lines(tab_path.as_deref());
        self.update_blame(i);
        let annotations: Option<Vec<(String, u8, String)>> = self.blame.as_ref().filter(|(p, _, _)| tab_path.as_deref() == Some(p.as_path())).map(|(_, _, l)| l.clone());
        let coverage: Vec<(usize, u8)> = tab_path.as_deref().map(|p| self.coverage_panel.lines_for(p)).unwrap_or_default().into_iter().map(|(l, s)| (l, match s { rustpy_run::LineCoverage::Covered => 0u8, rustpy_run::LineCoverage::Missed => 1, rustpy_run::LineCoverage::Excluded => 2, rustpy_run::LineCoverage::Partial => 3 })).collect();
        let exec_line = self.exec_point.as_ref().filter(|(p, _)| tab_path.as_deref() == Some(p.as_path())).map(|(_, l)| l.saturating_sub(1));
        let events;
        let keyboard = self.editor_keyboard();
        {
            let scheme = &self.scheme;
            let settings = &self.settings.editor;
            let mut search_highlights = if self.find.visible { self.find.matches.clone() } else { Vec::new() };
            search_highlights.extend(self.sticky_highlights.iter().copied());
            let tab = &mut self.tabs[i];
            let line_changes: Vec<rustpy_vcs::LineChange> = self.line_changes.as_ref().filter(|(p, _, _)| tab.state.path.as_deref() == Some(p.as_path())).map(|(_, _, c)| c.clone()).unwrap_or_default();
            let bp_lines = bp_lines.clone();
            let cfg = ViewConfig { scheme, theme: &theme, settings, opts: &opts, keymap: &keymap, font_size, search_highlights: &search_highlights, request_focus, run_lines: &run_lines, line_changes: &line_changes, breakpoints: &bp_lines, exec_line, bookmarks: &bm_lines, annotations: annotations.as_deref(), coverage: &coverage, keyboard };
            events = view::show(ui, &mut tab.state, &mut tab.view, &cfg);
        }
        let ctx = ui.ctx().clone();
        for ev in events {
            match ev {
                ViewEvent::Action(a) => self.handle_action(a, &ctx),
                ViewEvent::Zoom(d) => self.zoom += d,
                ViewEvent::LargePaste(text) => self.dialog = Dialog::ConfirmPaste(text),
                ViewEvent::Performed(a) => self.editor_action_performed(i, a),
                ViewEvent::Copied(text) => self.remember_copied(text),
                ViewEvent::GutterClick(line) => {
                    if let Some(path) = self.tabs[i].state.path.clone() {
                        if !path.starts_with("<typeshed>") {
                            self.toggle_breakpoint(&path, line);
                        }
                    }
                }
                ViewEvent::GutterRun(line) if self.tabs[i].state.language == Language::Http => {
                    self.run_http_at(i, line);
                }
                ViewEvent::GutterRun(line) if crate::editor::console_code::is_cell_marker(&self.tabs[i].state.doc.line_text(line)) => self.run_cell(i, line, false),
                ViewEvent::GutterRun(line) => {
                    let path = self.tabs[i].state.path.clone();
                    let line_text = self.tabs[i].state.doc.line_text(line);
                    if let Some(path) = path {
                        let t = line_text.trim_start();
                        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                        if self.tabs[i].state.language == Language::Gherkin {
                            // behave: whole feature from its Feature line, else feature:LINE for one scenario.
                            let rel = path.strip_prefix(&root).map(|p| p.to_path_buf()).unwrap_or(path.clone()).to_string_lossy().into_owned();
                            let is_feature = rustpy_gherkin::parse(&self.tabs[i].state.doc.text()).line == line + 1;
                            let target = if is_feature { rel } else { format!("{rel}:{}", line + 1) };
                            self.run_tests(vec![target], "");
                        } else if t.starts_with(">>>") {
                            let ctx2 = ctx.clone();
                            self.handle_action(Action::RunDoctests, &ctx2);
                        } else if t.starts_with("def test_") || t.starts_with("async def test_") || t.starts_with("class Test") {
                            let name = t.trim_start_matches("async ").trim_start_matches("def ").trim_start_matches("class ").split(['(', ':']).next().unwrap_or("").to_string();
                            let rel = path.strip_prefix(&root).map(|p| p.to_path_buf()).unwrap_or(path.clone());
                            let target = format!("{}::{}", rel.to_string_lossy(), name);
                            let label = format!("pytest {name}");
                            let cfg = match &self.project {
                                Some(p) => p.run_configs.context_config_for_pytest(&target, Some(&label), &root),
                                None => RunConfig::for_pytest(&target, &root),
                            };
                            self.run_config(cfg);
                        } else {
                            self.run_config(self.script_run_config(&path));
                        }
                    }
                }
            }
        }
        self.after_editor(ui, i);
    }

    /// Semantic interactions after the editor was drawn: Ctrl+click navigation,
    /// completion auto-popup and rendering, hover documentation, quick doc.
    fn after_editor(&mut self, ui: &mut egui::Ui, i: usize) {
        let now = ui.input(|inp| inp.time);
        let (ctrl_click, typed, caret_rect, hovered, focused, version, caret) = {
            let t = &self.tabs[i];
            (t.view.ctrl_click, t.view.typed.clone(), t.view.caret_screen_rect, t.view.hovered_offset, t.view.focused, t.state.doc.version(), t.state.primary().head())
        };
        // Macros record typing in every file type (Enter etc. arrive as performed actions).
        if !typed.is_empty() {
            self.macro_record_text(&typed);
        }
        if let Some(off) = ctrl_click {
            self.go_to_declaration(off);
            return;
        }
        if self.tabs[i].state.language != Language::Python || self.project.is_none() {
            return;
        }
        // Completion: auto-popup after `.` or identifier characters; refresh while typing.
        if !typed.is_empty() {
            let last = typed.chars().last().unwrap();
            if last == '.' || rustpy_core::is_ident_continue(last) {
                // An open lookup keeps filtering; a closed one opens by itself only in code.
                if self.completion.visible || self.completion_auto_popup_allowed(i) {
                    self.open_completion(false);
                }
            } else {
                self.completion.visible = false;
            }
        } else if self.completion.visible && self.completion.doc_version != version {
            // Backspace or other edits: refresh or close.
            if caret >= self.completion.prefix_start {
                let explicit = self.completion.explicit;
                self.open_completion(explicit);
            } else {
                self.completion.visible = false;
            }
        }
        // The caret moved without typing (click, End, arrows), or what lies between
        // the prefix start and the caret is no longer one identifier: close, so
        // Enter cannot replace that text.
        if self.completion.visible && self.completion.doc_version == version && caret != self.completion.caret {
            self.completion.visible = false;
        }
        // Pressing the mouse on the lookup takes focus from the editor: keep the
        // lookup until the click on an item lands.
        let on_lookup = self.completion.rect.is_some_and(|r| ui.input(|inp| inp.pointer.interact_pos().is_some_and(|p| r.contains(p))));
        if self.completion.visible && ((!focused && !on_lookup) || caret < self.completion.prefix_start || !self.tabs[i].state.doc.slice(TextRange::new(self.completion.prefix_start, caret)).chars().all(rustpy_core::is_ident_continue)) {
            self.completion.visible = false;
        }
        if self.completion.visible {
            if let Some(rect) = caret_rect {
                self.draw_completion(ui, rect);
            }
        }
        // Parameter info: auto-show after typing '(' or ','; hide when leaving the call.
        if typed.ends_with('(') || typed.ends_with(',') {
            self.param_info_auto = true;
            self.update_param_info(false);
        } else if self.param_info.is_some() && (!typed.is_empty() || version != self.completion.doc_version) && self.param_info_auto {
            self.update_param_info(false);
        }
        if let Some(h) = self.param_info.clone() {
            if let Some(rect) = caret_rect {
                self.draw_param_info(ui, rect, &h);
            }
        }
        // Fixes hold absolute offsets: typing, moving the caret or switching
        // editors makes them stale, so the popup closes.
        if self.intentions.is_some() && self.intentions_at != Some((self.tabs[i].view.id, self.tabs[i].state.doc.version(), self.tabs[i].state.primary().head())) {
            self.intentions = None;
        }
        if let Some((fixes, selected)) = self.intentions.clone() {
            if let Some(rect) = caret_rect {
                self.draw_intentions(ui, rect, &fixes, selected);
            }
        }
        if self.choice.is_some() {
            let rect = caret_rect.unwrap_or_else(|| Rect::from_min_size(ui.max_rect().left_top() + Vec2::new(40.0, 40.0), Vec2::new(2.0, 18.0)));
            self.draw_choice(ui, rect);
        }
        if let Some((text, since)) = self.context_info.clone() {
            if now - since < 3.0 {
                let theme = self.theme.clone();
                egui::Area::new(ui.id().with("context_info")).order(egui::Order::Foreground).anchor(Align2::CENTER_TOP, Vec2::new(0.0, 8.0)).show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).fill(theme.panel_bg).show(ui, |ui| {
                        ui.label(egui::RichText::new(text).color(theme.text).monospace());
                    });
                });
            } else {
                self.context_info = None;
            }
        }
        // Hover documentation after the pointer rests on an identifier (not while a menu is open).
        let hovered = if egui::Popup::is_any_open(ui.ctx()) { None } else { hovered };
        if self.hover.version != self.tabs[i].state.doc.version() {
            self.hover.info = None;
            self.hover.version = self.tabs[i].state.doc.version();
            self.hover.since = now;
        }
        if hovered != self.hover.offset {
            self.hover = HoverState { offset: hovered, since: now, info: None, version: self.tabs[i].state.doc.version() };
        } else if let Some(off) = hovered {
            if now - self.hover.since > 0.6 {
                if self.hover.info.is_none() {
                    if let Some((analysis, file)) = self.analysis_file(i) {
                        self.hover.info = features::hover_at(&analysis, &file, off);
                        if self.hover.info.is_none() {
                            self.hover.info = Some(HoverInfo::default());
                        }
                    }
                }
                if let Some(info) = self.hover.info.clone().filter(|h| !h.signature.is_empty()) {
                    let theme = self.theme.clone();
                    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), ui.id().with("hover_doc"), egui::PopupAnchor::Pointer).show(|ui| {
                        ui.set_max_width(520.0);
                        doc_ui(ui, &info, &theme);
                    });
                }
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        // Quick documentation popup (Ctrl+Q).
        if let Some(info) = self.quick_doc.clone() {
            let theme = self.theme.clone();
            let anchor = caret_rect.map(|r| r.left_bottom() + Vec2::new(0.0, 4.0)).unwrap_or(Pos2::new(200.0, 200.0));
            let mut close = false;
            egui::Area::new(ui.id().with("quick_doc")).order(egui::Order::Foreground).fixed_pos(anchor).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).fill(theme.panel_bg).show(ui, |ui| {
                    ui.set_max_width(560.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Documentation").strong().color(theme.text_dim));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.separator();
                    doc_ui(ui, &info, &theme);
                });
            });
            if close {
                self.quick_doc = None;
            }
        }
    }

    fn draw_param_info(&mut self, ui: &mut egui::Ui, caret: Rect, h: &SignatureHelp) {
        let theme = self.theme.clone();
        let pos = Pos2::new(caret.left() - 8.0, caret.top() - 30.0);
        egui::Area::new(ui.id().with("param_info")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).fill(theme.panel_bg).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                let mut job = egui::text::LayoutJob::default();
                let font = egui::FontId::new(13.0, crate::theme::mono_family(false, false));
                let bold = egui::FontId::new(13.0, crate::theme::mono_family(true, false));
                let mut pos = 0usize;
                let active = h.active.and_then(|a| h.params.get(a).copied());
                if let Some((s, e)) = active {
                    job.append(&h.label[..s], 0.0, egui::text::TextFormat { font_id: font.clone(), color: theme.text, ..Default::default() });
                    job.append(&h.label[s..e], 0.0, egui::text::TextFormat { font_id: bold, color: theme.accent, background: theme.hover_bg, ..Default::default() });
                    pos = e;
                }
                job.append(&h.label[pos..], 0.0, egui::text::TextFormat { font_id: font, color: theme.text, ..Default::default() });
                ui.label(job);
                if let Some(d) = &h.docstring {
                    ui.label(egui::RichText::new(d).color(theme.text_dim).small());
                }
                if h.overloads > 1 {
                    ui.label(egui::RichText::new(format!("+{} overloads", h.overloads - 1)).color(theme.text_dim).small());
                }
            });
        });
    }

    fn draw_intentions(&mut self, ui: &mut egui::Ui, caret: Rect, fixes: &[QuickFix], selected: usize) {
        let theme = self.theme.clone();
        let pos = Pos2::new(caret.left(), caret.bottom() + 2.0);
        let mut clicked: Option<usize> = None;
        let mut close = false;
        egui::Area::new(ui.id().with("intentions")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).fill(theme.panel_bg).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.set_min_width(260.0);
                for (i, f) in fixes.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(260.0), 22.0), Sense::click());
                    if i == selected {
                        ui.painter().rect_filled(rect, 3.0, theme.selection_bg);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 3.0, theme.hover_bg);
                    }
                    ui.painter().text(Pos2::new(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, "💡", egui::FontId::proportional(12.0), theme.warning);
                    ui.painter().text(Pos2::new(rect.left() + 28.0, rect.center().y), Align2::LEFT_CENTER, &f.title, egui::FontId::proportional(13.0), if i == selected { Color32::WHITE } else { theme.text });
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
        let (up, down, enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if let Some(i) = clicked {
            self.apply_intention(i);
            return;
        }
        if let Some((_, sel)) = &mut self.intentions {
            if down && *sel + 1 < fixes.len() {
                *sel += 1;
            }
            if up && *sel > 0 {
                *sel -= 1;
            }
            if enter {
                let s = *sel;
                self.apply_intention(s);
                return;
            }
            if esc {
                close = true;
            }
        }
        if close {
            self.intentions = None;
            self.focus_editor = true;
        }
    }

    fn draw_completion(&mut self, ui: &mut egui::Ui, caret: Rect) {
        let theme = self.theme.clone();
        let items = &self.completion.items;
        let selected = self.completion.selected;
        let row_h = 22.0;
        let visible_rows = items.len().min(10);
        let height = visible_rows as f32 * row_h + 8.0;
        let width = 460.0;
        let screen = ui.ctx().content_rect();
        let mut pos = Pos2::new(caret.left() - 24.0, caret.bottom() + 2.0);
        if pos.y + height > screen.bottom() {
            pos.y = (caret.top() - height - 2.0).max(screen.top());
        }
        pos.x = pos.x.min(screen.right() - width - 4.0).max(screen.left());
        let mut clicked: Option<usize> = None;
        let mut hovered_item: Option<usize> = None;
        let area = egui::Area::new(ui.id().with("completion_popup")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).fill(theme.panel_bg).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.set_width(width);
                // Always as tall as the rows shown (a remembered smaller size must not clip the list).
                egui::ScrollArea::vertical().max_height(visible_rows as f32 * row_h).min_scrolled_height(visible_rows as f32 * row_h).auto_shrink([false, true]).show(ui, |ui| {
                    for (idx, item) in items.iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                        if idx == selected {
                            ui.painter().rect_filled(rect, 3.0, theme.selection_bg);
                            resp.scroll_to_me(None);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 3.0, theme.hover_bg);
                        }
                        let (badge, color) = completion_badge(item.kind);
                        let icon = Rect::from_center_size(Pos2::new(rect.left() + 12.0, rect.center().y), Vec2::splat(14.0));
                        ui.painter().rect_filled(icon, 7.0, color);
                        ui.painter().text(icon.center(), Align2::CENTER_CENTER, badge, egui::FontId::proportional(9.0), Color32::WHITE);
                        let text_color = if idx == selected { Color32::WHITE } else { theme.text };
                        ui.painter().text(Pos2::new(rect.left() + 26.0, rect.center().y), Align2::LEFT_CENTER, &item.label, egui::FontId::proportional(13.5), text_color);
                        if !item.detail.is_empty() {
                            let mut detail = item.detail.clone();
                            if detail.chars().count() > 48 {
                                detail = detail.chars().take(45).collect();
                                detail.push('…');
                            }
                            ui.painter().text(Pos2::new(rect.right() - 6.0, rect.center().y), Align2::RIGHT_CENTER, detail, egui::FontId::proportional(12.0), if idx == selected { Color32::from_gray(220) } else { theme.text_dim });
                        }
                        if resp.clicked() {
                            clicked = Some(idx);
                        }
                        if resp.hovered() {
                            hovered_item = Some(idx);
                        }
                    }
                });
            });
        });
        self.completion.rect = Some(area.response.rect);
        if let Some(idx) = clicked {
            self.completion.selected = idx;
            self.accept_completion(false);
            self.focus_editor = true;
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
            self.mark_nav_jump();
            let tab = &mut self.tabs[i];
            tab.state.reveal_offset(r.start());
            tab.state.set_carets(vec![crate::editor::Caret::new(r.start(), r.end())]);
            self.focus_editor = true;
        }
    }

    /// Find tool window: usages results.
    fn usages_view(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        if self.usages.is_empty() {
            ui.label(egui::RichText::new("No usages searched yet. Use Find Usages (Alt+F7) on a symbol.").color(theme.text_dim));
            return;
        }
        ui.label(egui::RichText::new(&self.usages_title).strong());
        ui.separator();
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let mut open: Option<(PathBuf, TextRange)> = None;
        egui::ScrollArea::vertical().id_salt("usages").auto_shrink([false, false]).show(ui, |ui| {
            let mut last: Option<&Path> = None;
            for u in &self.usages {
                if last != Some(u.path.as_path()) {
                    ui.label(egui::RichText::new(u.path.strip_prefix(&root).unwrap_or(&u.path).display().to_string()).strong().color(theme.text));
                    last = Some(u.path.as_path());
                }
                let kind = if u.is_definition { "def " } else if u.is_write { "write " } else { "read " };
                let resp = ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new(format!("{:>4}", u.line + 1)).monospace().color(theme.text_dim));
                    ui.label(egui::RichText::new(kind).color(if u.is_write { theme.warning } else { theme.text_dim }).small());
                    ui.add(egui::Label::new(egui::RichText::new(u.line_text.trim()).monospace().color(theme.text)).sense(Sense::click()))
                });
                if resp.inner.clicked() {
                    open = Some((u.path.clone(), u.range));
                }
            }
        });
        if let Some((p, r)) = open {
            self.navigate_to(&p, r);
        }
    }

    /// Problems tool window: diagnostics of the current file.
    fn problems_view(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let Some(i) = self.active else {
            ui.label(egui::RichText::new("No file open").color(theme.text_dim));
            return;
        };
        let diags = self.tabs[i].state.diagnostics();
        let title = self.tabs[i].state.title();
        let errors = diags.iter().filter(|d| d.severity == rustpy_core::Severity::Error).count();
        let warnings = diags.len() - errors;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{title}: {errors} error(s), {warnings} warning(s)")).color(theme.text_dim));
        });
        ui.separator();
        let mut jump: Option<TextRange> = None;
        egui::ScrollArea::vertical().id_salt("problems").auto_shrink([false, false]).show(ui, |ui| {
            if diags.is_empty() {
                ui.label(egui::RichText::new("✔ No problems found").color(theme.success));
            }
            for d in &diags {
                let pos = self.tabs[i].state.doc.offset_to_position(d.range.start());
                let color = match d.severity {
                    rustpy_core::Severity::Error => theme.error,
                    rustpy_core::Severity::Warning => theme.warning,
                    _ => theme.text_dim,
                };
                let resp = ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(if d.severity == rustpy_core::Severity::Error { "●" } else { "▲" }).color(color));
                    ui.add(egui::Label::new(egui::RichText::new(&d.message).color(theme.text)).sense(Sense::click()))
                        .on_hover_text(d.code.as_str())
                        .union(ui.add(egui::Label::new(egui::RichText::new(format!("{title}:{}", pos)).color(theme.text_dim)).sense(Sense::click())))
                });
                if resp.inner.clicked() {
                    jump = Some(d.range);
                }
            }
        });
        if let Some(r) = jump {
            let tab = &mut self.tabs[i];
            tab.state.reveal_offset(r.start());
            tab.state.set_carets(vec![crate::editor::Caret::at(r.start())]);
            self.focus_editor = true;
        }
    }

    /// TODO tool window: `TODO`/`FIXME` comments across the project.
    fn todo_view(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let now = ui.input(|i| i.time);
        if now - self.todo_refreshed > 15.0 {
            self.todo_items = scan_todos(self.project.as_ref().map(|p| p.root.clone()));
            self.todo_refreshed = now;
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{} TODO item(s) in project", self.todo_items.len())).color(theme.text_dim));
            if ui.small_button("⟳").clicked() {
                self.todo_refreshed = -100.0;
            }
        });
        ui.separator();
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let mut open: Option<(PathBuf, usize)> = None;
        egui::ScrollArea::vertical().id_salt("todo_list").auto_shrink([false, false]).show(ui, |ui| {
            let mut last_file: Option<&Path> = None;
            for (path, line, text) in &self.todo_items {
                if last_file != Some(path.as_path()) {
                    ui.label(egui::RichText::new(path.strip_prefix(&root).unwrap_or(path).display().to_string()).strong().color(theme.text));
                    last_file = Some(path.as_path());
                }
                let resp = ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.add(egui::Label::new(egui::RichText::new(format!("({}) {}", line + 1, text)).color(Color32::from_rgb(0xA8, 0xC0, 0x23)).italics()).sense(Sense::click()))
                });
                if resp.inner.clicked() {
                    open = Some((path.clone(), *line));
                }
            }
        });
        if let Some((p, line)) = open {
            self.open_file(&p);
            if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                tab.state.go_to_line(line + 1, None);
            }
        }
    }

    fn bottom_panel(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self.bottom else { return };
        let theme = self.theme.clone();
        ui.horizontal(|ui| {
            for tool in [BottomTool::Terminal, BottomTool::PythonConsole, BottomTool::Run, BottomTool::Debug, BottomTool::Tests, BottomTool::Packages, BottomTool::Services, BottomTool::Git, BottomTool::Find, BottomTool::Problems, BottomTool::Todo, BottomTool::Endpoints] {
                if ui.selectable_label(current == tool, tool.title()).clicked() {
                    self.bottom = Some(tool);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("—").on_hover_text("Hide (Shift+Escape)").clicked() {
                    self.bottom = None;
                }
                if ui.selectable_label(self.floating_bottom, "⧉").on_hover_text(if self.floating_bottom { "Dock the tool window" } else { "Float the tool window in its own window" }).clicked() {
                    self.floating_bottom = !self.floating_bottom;
                }
                if ui.selectable_label(self.bottom_maximized, "▭").on_hover_text("Maximize / restore the tool window").clicked() {
                    self.bottom_maximized = !self.bottom_maximized;
                }
            });
        });
        ui.separator();
        match current {
            BottomTool::Run => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let events = self.run_panel.ui(ui, &theme, mono);
                for ev in events {
                    match ev {
                        RunPanelEvent::Rerun(id) => {
                            let name = self.run_panel.sessions.iter().find(|s| s.id == id).map(|s| s.name.clone());
                            let cfg = name.and_then(|n| self.project.as_ref().and_then(|p| p.run_configs.configs.iter().find(|c| c.name == n).cloned()));
                            if let Some(cfg) = cfg {
                                self.run_config(cfg);
                            }
                        }
                        RunPanelEvent::Stop(id) => {
                            if let Some(s) = self.run_panel.sessions.iter_mut().find(|s| s.id == id) {
                                s.stop();
                            }
                        }
                        RunPanelEvent::Close(id) => {
                            if let Some(s) = self.run_panel.sessions.iter_mut().find(|s| s.id == id) {
                                s.stop();
                            }
                            self.run_panel.sessions.retain(|s| s.id != id);
                            self.run_panel.active = self.run_panel.sessions.last().map(|s| s.id);
                        }
                        RunPanelEvent::OpenFile(path, line) => {
                            let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                            let full = crate::run_panel::resolve_output_path(&root, &path);
                            if full.is_file() {
                                self.open_file(&full);
                                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                    tab.state.go_to_line(line, None);
                                }
                            }
                        }
                    }
                }
            }
            BottomTool::Git => {
                let now = ui.input(|i| i.time);
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                let events = {
                    let git = self.project.as_ref().and_then(|p| p.git.as_ref());
                    self.git_panel.check_grammar = self.settings.inspections.grammar;
                    self.git_panel.ui(ui, &theme, git, &root, now)
                };
                let mut refresh = false;
                for ev in events {
                    match ev {
                        GitEvent::OpenFile(p) => self.open_file(&p),
                        GitEvent::ShowCommit(id) => {
                            self.git_panel.tab = crate::git_panel::GitTab::Log;
                            self.git_panel.selected_commit = Some(id);
                        }
                        GitEvent::ResolveConflict(p) => {
                            if let Some(git) = self.project.as_ref().and_then(|p| p.git.as_ref()) {
                                match git.conflict_sides(&p) {
                                    Ok((base, ours, theirs)) => {
                                        let diff = crate::diff_view::SideBySide::new(&ours, &theirs);
                                        self.dialog = Dialog::ResolveConflict { path: p, ours, theirs, base, diff };
                                    }
                                    Err(e) => self.set_status(e.to_string()),
                                }
                            }
                        }
                        GitEvent::Status(m) => {
                            self.set_status(m);
                            refresh = true;
                        }
                        GitEvent::FilesChanged => {
                            self.reload_changed_files();
                            self.reload_analysis_from_disk();
                            refresh = true;
                        }
                        GitEvent::Push => self.push_in_background(),
                        GitEvent::GenerateCommitMessage => {
                            let (diff, recent) = {
                                let git = self.project.as_ref().and_then(|p| p.git.as_ref());
                                let mut paths: Vec<PathBuf> = self.git_panel.checked.iter().cloned().collect();
                                paths.sort();
                                let diff: String = git.map(|g| paths.iter().filter_map(|p| g.diff_file_to_head(p).ok().map(|d| format!("--- {}\n{d}", p.display()))).collect::<Vec<_>>().join("\n")).unwrap_or_default();
                                let recent: Vec<String> = git.and_then(|g| g.log(10).ok()).map(|l| l.into_iter().map(|c| c.summary).collect()).unwrap_or_default();
                                (diff, recent)
                            };
                            if diff.trim().is_empty() {
                                self.set_status("Check the files to commit first");
                            } else {
                                let cfg = self.ai_config();
                                self.ai_panel.redirect = Some(crate::ai_panel::Redirect::CommitMessage);
                                self.ai_panel.start(&cfg, rustpy_ai::commit_message(&diff, &recent), String::new(), None);
                                self.ai_panel.visible = false;
                                self.set_status("Generating a commit message…");
                            }
                        }
                    }
                }
                if refresh {
                    if let Some(p) = &mut self.project {
                        if p.git.is_none() {
                            p.git = GitRepo::discover(&p.root);
                        }
                        p.git_refreshed = -100.0;
                    }
                }
            }
            BottomTool::Debug => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let events = self.debug_panel.ui(ui, &theme, self.debug.as_mut(), mono);
                for ev in events {
                    match ev {
                        DebugEvent::Navigate(path, line) => {
                            if path.is_file() {
                                self.exec_point = Some((path.clone(), line));
                                self.open_file(&path);
                                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                    tab.state.go_to_line(line, None);
                                }
                            }
                        }
                        DebugEvent::Status(m) => self.set_status(m),
                    }
                }
            }
            BottomTool::HttpClient => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                if let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) {
                    if tab.state.language == Language::Http {
                        if let Some(p) = tab.state.path.clone() {
                            if self.http_panel.requests_path.as_deref() != Some(p.as_path()) || self.http_panel.requests.is_empty() {
                                let text = tab.state.doc.text();
                                self.http_panel.set_file(&p, &text);
                            }
                        }
                    }
                }
                let events = self.http_panel.ui(ui, &theme, mono, &root);
                for ev in events {
                    match ev {
                        HttpEvent::Status(m) => self.set_status(m),
                        HttpEvent::Navigate(p, line) => {
                            self.open_file(&p);
                            if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                tab.state.go_to_line(line, None);
                            }
                        }
                    }
                }
            }
            BottomTool::Endpoints => {
                use crate::endpoints_panel::EndpointsEvent;
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                let events = self.endpoints_panel.ui(ui, &theme, &root);
                for ev in events {
                    match ev {
                        EndpointsEvent::Refresh => self.scan_endpoints(),
                        EndpointsEvent::Navigate(p, line) => self.goto_file_line(&p, line),
                        EndpointsEvent::GenerateRequest(e) => {
                            let req = rustpy_semantic::endpoints::http_request(&e, crate::endpoints_panel::base_url(e.framework));
                            let path = Settings::config_dir().join("scratches").join("generated-requests.http");
                            let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
                            // Already open: append to the editor buffer, keeping unsaved edits (and undo).
                            if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) {
                                self.open_file(&path);
                                let tab = &mut self.tabs[i];
                                let end = tab.state.doc.len();
                                let doc_text = tab.state.doc.text();
                                let sep = if doc_text.is_empty() || doc_text.ends_with("\n\n") { "" } else if doc_text.ends_with('\n') { "\n" } else { "\n\n" };
                                tab.state.apply_text_edits(vec![(TextRange::empty(end), format!("{sep}{req}"))], "Generate HTTP Request");
                                let last = tab.state.doc.line_count().saturating_sub(1);
                                tab.state.move_primary_to(rustpy_core::Position::new(last as u32, 0));
                                continue;
                            }
                            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
                            if !text.is_empty() && !text.ends_with("\n\n") {
                                text.push('\n');
                            }
                            text.push_str(&req);
                            match std::fs::write(&path, &text) {
                                Ok(()) => {
                                    if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) {
                                        self.close_tab(i);
                                    }
                                    self.open_file(&path);
                                    let last = self.active.map(|i| self.tabs[i].state.doc.line_count().saturating_sub(1)).unwrap_or(0);
                                    if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                        tab.state.move_primary_to(rustpy_core::Position::new(last as u32, 0));
                                    }
                                }
                                Err(e) => self.set_status(format!("Cannot write {}: {e}", path.display())),
                            }
                        }
                        EndpointsEvent::OpenInBrowser(e) => {
                            let url = format!("{}{}", crate::endpoints_panel::base_url(e.framework), e.path);
                            let opener = if cfg!(target_os = "macos") { "open" } else if cfg!(windows) { "explorer" } else { "xdg-open" };
                            match std::process::Command::new(opener).arg(&url).spawn() {
                                Ok(_) => self.set_status(format!("Opened {url}")),
                                Err(err) => self.set_status(format!("Cannot open a browser: {err}")),
                            }
                        }
                        EndpointsEvent::CopyUrl(e) => {
                            let url = format!("{}{}", crate::endpoints_panel::base_url(e.framework), e.path);
                            ui.ctx().copy_text(url.clone());
                            self.set_status(format!("Copied {url}"));
                        }
                    }
                }
            }
            BottomTool::Diagram => {
                let events = self.diagram_panel.ui(ui, &theme);
                for ev in events {
                    match ev {
                        DiagramEvent::Navigate(p, r) => self.navigate_to(&p, r),
                    }
                }
            }
            BottomTool::Database => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                let events = self.db_panel.ui(ui, &theme, mono, &root);
                for ev in events {
                    match ev {
                        DbEvent::Status(m) => self.set_status(m),
                    }
                }
            }
            BottomTool::Coverage => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                self.coverage_panel.python = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.path.clone());
                let events = self.coverage_panel.ui(ui, &theme, mono, &root);
                for ev in events {
                    match ev {
                        CoverageEvent::OpenFile(p) => self.open_file(&p),
                        CoverageEvent::Status(m) => self.set_status(m),
                    }
                }
            }
            BottomTool::Profiler => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                let events = self.profiler_panel.ui(ui, &theme, mono, &root);
                for ev in events {
                    match ev {
                        ProfilerEvent::Navigate(path, line) => {
                            if path.is_file() {
                                self.open_file(&path);
                                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                    tab.state.go_to_line(line, None);
                                }
                                self.focus_editor = true;
                            }
                        }
                    }
                }
            }
            BottomTool::Services => {
                let configs: Vec<RunConfig> = self.project.as_ref().map(|p| p.run_configs.configs.clone()).unwrap_or_default();
                let selected = self.project.as_ref().and_then(|p| p.run_configs.selected.clone());
                let processes: Vec<ProcessRow> = self.run_panel.sessions.iter().map(|s| ProcessRow { id: s.id, name: s.name.clone(), status: s.status.clone(), elapsed: s.elapsed() }).collect();
                let debug_state = self.debug.as_ref().filter(|d| d.is_active()).map(|d| if d.is_stopped() { "suspended".to_string() } else { "running".to_string() });
                let tests_running = self.test_panel.is_running();
                let tests_summary = if self.test_panel.has_run() && !tests_running { Some("finished".to_string()) } else { None };
                let terminals = self.terminal_panel.tab_count();
                let input = ServicesInput { configs: &configs, selected: selected.as_deref(), processes, debug_state, tests_running, tests_summary, terminals };
                self.services_panel.docker.program = self.settings.docker_path.clone();
                let events = self.services_panel.ui(ui, &theme, input);
                for ev in events {
                    match ev {
                        ServicesEvent::Docker(args) => {
                            let program = if self.settings.docker_path.is_empty() { "docker".to_string() } else { self.settings.docker_path.clone() };
                            let label = args.join(" ");
                            let (tx, rx) = std::sync::mpsc::channel();
                            std::thread::spawn(move || {
                                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                                let msg = match rustpy_docker::run(&program, &refs, std::time::Duration::from_secs(120)) {
                                    Ok(_) => format!("docker {label}: done"),
                                    Err(e) => format!("docker {label}: {e}"),
                                };
                                let _ = tx.send(msg);
                            });
                            self.background_status.push(rx);
                            self.set_status("Running docker command…");
                        }
                        ServicesEvent::DockerTerminal(title, args) => {
                            let program = if self.settings.docker_path.is_empty() { "docker".to_string() } else { self.settings.docker_path.clone() };
                            let cwd = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                            if let Err(e) = self.terminal_panel.open_command(&title, &program, &args, &cwd, &[]) {
                                self.set_status(format!("Cannot start docker: {e}"));
                            } else {
                                self.bottom = Some(BottomTool::Terminal);
                            }
                            self.services_panel.docker.force_refresh = true;
                        }
                        ServicesEvent::Run(cfg) => self.run_config(cfg),
                        ServicesEvent::Debug(cfg) => self.debug_config(cfg),
                        ServicesEvent::Edit(cfg) => {
                            if let Some(p) = &mut self.project {
                                p.run_configs.selected = Some(cfg.name.clone());
                            }
                            self.dialog = Dialog::RunConfigurations;
                        }
                        ServicesEvent::Delete(name) => {
                            if let Some(p) = &mut self.project {
                                p.run_configs.configs.retain(|c| c.name != name);
                                if p.run_configs.selected.as_deref() == Some(name.as_str()) {
                                    p.run_configs.selected = None;
                                }
                                let _ = p.run_configs.save(&p.root);
                            }
                        }
                        ServicesEvent::StopSession(id) => {
                            if let Some(s) = self.run_panel.sessions.iter_mut().find(|s| s.id == id) {
                                s.stop();
                            }
                        }
                        ServicesEvent::ShowSession(id) => {
                            self.run_panel.active = Some(id);
                            self.bottom = Some(BottomTool::Run);
                        }
                        ServicesEvent::StopDebug => {
                            if let Some(d) = &mut self.debug {
                                d.stop();
                            }
                        }
                        ServicesEvent::ShowDebug => self.bottom = Some(BottomTool::Debug),
                        ServicesEvent::StopTests => self.test_panel.stop(),
                        ServicesEvent::ShowTests => self.bottom = Some(BottomTool::Tests),
                        ServicesEvent::ShowTerminal => self.bottom = Some(BottomTool::Terminal),
                    }
                }
            }
            BottomTool::Hierarchy => {
                let events = self.hierarchy_panel.ui(ui, &theme);
                for ev in events {
                    match ev {
                        HierarchyEvent::Navigate(path, range) => self.navigate_to(&path, range),
                        HierarchyEvent::Expand(path, range, kind) => self.expand_call_node(&path, range, kind),
                        HierarchyEvent::SwitchKind(kind) => self.show_hierarchy(kind),
                    }
                }
            }
            BottomTool::Packages => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                self.packages_panel.interpreter = self.project.as_ref().and_then(|p| p.interpreter.as_ref().map(|i| i.path.clone()));
                let events = self.packages_panel.ui(ui, &theme, mono);
                for ev in events {
                    match ev {
                        PackagesEvent::Status(m) => self.set_status(m),
                    }
                }
            }
            BottomTool::Tests => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let events = self.test_panel.ui(ui, &theme, mono);
                for ev in events {
                    match ev {
                        TestPanelEvent::Navigate(path, line) => {
                            if path.is_file() {
                                self.open_file(&path);
                                if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                                    tab.state.go_to_line(line, None);
                                }
                                self.focus_editor = true;
                            }
                        }
                        TestPanelEvent::Status(m) => self.set_status(m),
                    }
                }
            }
            BottomTool::Find => self.find_tool_view(ui),
            BottomTool::Problems => self.problems_view(ui),
            BottomTool::Todo => self.todo_view(ui),
            BottomTool::PythonConsole => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                // The first start waits for interpreter discovery, so the console
                // runs the project's Python rather than the fallback.
                let discovering = self.project.as_ref().is_some_and(|p| p.interpreter_rx.is_some());
                if !self.safe_mode && !discovering && self.py_console.take_start_request() && self.ensure_py_console() {
                    self.py_console.request_focus();
                }
                if self.safe_mode && !self.py_console.is_running() {
                    ui.label(egui::RichText::new("Safe mode: trust the project (File → Trust Project) to start the Python console.").color(theme.warning));
                }
                self.py_console.ui(ui, &theme, mono);
            }
            BottomTool::Terminal => {
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let cwd = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                let env = crate::terminal_panel::terminal_env(self.settings.terminal.activate_virtualenv, self.project.as_ref().and_then(|p| p.interpreter.as_ref()));
                self.terminal_panel.ui(ui, &theme, mono, &cwd, &env);
            }
        }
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
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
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
                    self.mark_nav_jump();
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
                    self.mark_nav_jump();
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
            Dialog::EvaluateExpression(mut expr) => {
                let mut open = true;
                let mut evaluate = false;
                let theme = self.theme.clone();
                let results: Vec<(String, String)> = self.debug.as_ref().map(|d| d.repl_results.clone()).unwrap_or_default();
                egui::Window::new("Evaluate Expression").collapsible(false).resizable(true).default_width(520.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut expr).desired_width(f32::INFINITY).hint_text("Expression"));
                    r.request_focus();
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        evaluate = true;
                    }
                    let stopped = self.debug.as_ref().is_some_and(|d| d.is_stopped());
                    ui.horizontal(|ui| {
                        if ui.add_enabled(stopped, egui::Button::new("Evaluate")).clicked() {
                            evaluate = true;
                        }
                        if !stopped {
                            ui.label(egui::RichText::new("Program must be suspended at a breakpoint").color(theme.text_dim));
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for (kind, text) in results.iter().rev().take(20).collect::<Vec<_>>().into_iter().rev() {
                            let (prefix, color) = if kind == "input" { ("> ", theme.accent) } else { ("", theme.text) };
                            ui.label(egui::RichText::new(format!("{prefix}{text}")).monospace().color(color));
                        }
                    });
                });
                if evaluate && !expr.trim().is_empty() {
                    if let Some(d) = &mut self.debug {
                        d.evaluate_repl(expr.trim());
                    }
                }
                if open {
                    self.dialog = Dialog::EvaluateExpression(expr);
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::Breakpoints => {
                let mut open = true;
                let theme = self.theme.clone();
                let mut remove: Option<(PathBuf, usize)> = None;
                let mut jump: Option<(PathBuf, usize)> = None;
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                egui::Window::new("Breakpoints").collapsible(false).resizable(true).default_width(520.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    let mut any = false;
                    for (path, lines) in &self.breakpoints {
                        for l in lines {
                            any = true;
                            ui.horizontal(|ui| {
                                if ui.small_button("×").clicked() {
                                    remove = Some((path.clone(), *l));
                                }
                                let rel = path.strip_prefix(&root).unwrap_or(path).display().to_string();
                                if ui.add(egui::Label::new(egui::RichText::new(format!("● {rel}:{l}")).color(theme.text)).sense(Sense::click())).clicked() {
                                    jump = Some((path.clone(), *l));
                                }
                            });
                        }
                    }
                    if !any {
                        ui.label(egui::RichText::new("No breakpoints. Click the gutter or press Ctrl+F8 to add one.").color(theme.text_dim));
                    }
                });
                if let Some((p, l)) = remove {
                    self.toggle_breakpoint(&p, l - 1);
                }
                if let Some((p, l)) = jump {
                    self.open_file(&p);
                    if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                        tab.state.go_to_line(l, None);
                    }
                    self.focus_editor = true;
                } else if open {
                    self.dialog = Dialog::Breakpoints;
                }
            }
            Dialog::QuickDefinition { title, path, line, text } => {
                let mut open = true;
                let mut go = false;
                let mut esc = false;
                let theme = self.theme.clone();
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                egui::Window::new(format!("Quick Definition — {title}")).collapsible(false).resizable(true).default_width(640.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    egui::ScrollArea::both().max_height(360.0).show(ui, |ui| {
                        egui::Frame::new().fill(rgb(self.scheme.editor.background)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                            for (i, l) in text.lines().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(format!("{:>4}", line + i)).font(mono.clone()).color(theme.text_dim));
                                    ui.label(egui::RichText::new(l).font(mono.clone()).color(rgb(self.scheme.editor.foreground)));
                                });
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Edit Source (F4)").clicked() || ui.input(|i| i.key_pressed(egui::Key::F4)) {
                            go = true;
                        }
                        ui.label(egui::RichText::new(path.display().to_string()).color(theme.text_dim).small());
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        go = false;
                        esc = true;
                    }
                });
                if esc {
                    open = false;
                }
                if go {
                    self.open_file(&path);
                    if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                        tab.state.go_to_line(line, None);
                    }
                    self.focus_editor = true;
                } else if open {
                    self.dialog = Dialog::QuickDefinition { title, path, line, text };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::ExtractMethod { range, mut name, error } => {
                let mut open = true;
                let mut go = false;
                let mut esc = false;
                let theme = self.theme.clone();
                egui::Window::new("Extract Method").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label("Name:");
                    let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(320.0));
                    r.request_focus();
                    if let Some(e) = &error {
                        ui.colored_label(theme.error, e);
                    }
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        go = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Refactor").clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            esc = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        esc = true;
                    }
                });
                if esc {
                    open = false;
                }
                if go && open {
                    let Some(i) = self.active else { return };
                    match self.analysis_file(i) {
                        Some((analysis, file)) => match refactor::extract_method(&analysis, &file, range, name.trim()) {
                            Ok(r) => {
                                self.apply_refactoring(Ok(r));
                                open = false;
                            }
                            Err(e) => self.dialog = Dialog::ExtractMethod { range, name, error: Some(e) },
                        },
                        None => open = false,
                    }
                    if !open {
                        self.focus_editor = true;
                    }
                    return;
                }
                if open {
                    self.dialog = Dialog::ExtractMethod { range, name, error };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::ChangeSignature(st) => self.draw_change_signature(ctx, st),
            Dialog::SafeDelete(st) => self.draw_safe_delete(ctx, st),
            Dialog::DeleteModule(st) => self.draw_delete_module(ctx, st),
            Dialog::BookmarkDescription { index, mut text } => {
                let mut open = true;
                let mut done = false;
                let mut esc = false;
                let is_new = index == usize::MAX;
                egui::Window::new(if is_new { "Add Mnemonic Bookmark" } else { "Bookmark Description" }).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    if is_new {
                        ui.label("Type a digit or letter for the mnemonic bookmark:");
                    } else {
                        ui.label("Description:");
                    }
                    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(360.0));
                    r.request_focus();
                    if is_new && !text.is_empty() {
                        done = true;
                    }
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        done = true;
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        esc = true;
                    }
                });
                if esc {
                    open = false;
                }
                if done {
                    if is_new {
                        let m = text.chars().next().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase());
                        self.toggle_bookmark(m);
                    } else if let Some(b) = self.bookmarks.get_mut(index) {
                        b.description = text.trim().to_string();
                        self.save_workspace();
                    }
                    self.focus_editor = true;
                } else if open {
                    self.dialog = Dialog::BookmarkDescription { index, text };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::Rename { mut name, error } => {
                let mut open = true;
                let mut do_rename = false;
                let mut cancel = false;
                let theme = self.theme.clone();
                egui::Window::new("Rename").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label("Rename symbol and its usages to:");
                    let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(280.0));
                    r.request_focus();
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        do_rename = true;
                    }
                    if let Some(e) = &error {
                        ui.label(egui::RichText::new(e).color(theme.error));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Refactor").clicked() {
                            do_rename = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
                if do_rename {
                    match self.apply_rename(name.trim()) {
                        Ok(n) => {
                            self.set_status(format!("Renamed {n} occurrence(s) to '{}'", name.trim()));
                            self.focus_editor = true;
                        }
                        Err(e) => self.dialog = Dialog::Rename { name, error: Some(e) },
                    }
                } else if open && !cancel {
                    self.dialog = Dialog::Rename { name, error };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::RunConfigurations => {
                let mut open = true;
                let theme = self.theme.clone();
                let mut to_run: Option<RunConfig> = None;
                let mut changed = false;
                let project_root = self.project.as_ref().map(|p| p.root.clone());
                egui::Window::new("Run/Debug Configurations").collapsible(false).default_size([640.0, 420.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    let Some(p) = &mut self.project else { return };
                    ui.horizontal(|ui| {
                        if ui.button("+ Python").clicked() {
                            let n = p.run_configs.configs.len() + 1;
                            p.run_configs.upsert(RunConfig { name: format!("Python {n}"), temporary: false, working_dir: Some(p.root.clone()), ..Default::default() });
                            changed = true;
                        }
                        if ui.button("+ pytest").clicked() {
                            let mut c = RunConfig::for_pytest("", &p.root);
                            c.temporary = false;
                            p.run_configs.upsert(c);
                            changed = true;
                        }
                        let can_remove = p.run_configs.selected.is_some();
                        if ui.add_enabled(can_remove, egui::Button::new("− Remove")).clicked() {
                            if let Some(sel) = p.run_configs.selected.clone() {
                                p.run_configs.configs.retain(|c| c.name != sel);
                                p.run_configs.selected = p.run_configs.configs.first().map(|c| c.name.clone());
                                changed = true;
                            }
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(180.0);
                            let names: Vec<(String, bool)> = p.run_configs.configs.iter().map(|c| (c.name.clone(), c.temporary)).collect();
                            for (n, temp) in names {
                                let sel = p.run_configs.selected.as_deref() == Some(n.as_str());
                                let text = egui::RichText::new(&n).color(if temp { theme.text_dim } else { theme.text });
                                if ui.selectable_label(sel, text).clicked() {
                                    p.run_configs.selected = Some(n.clone());
                                }
                            }
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            let Some(sel) = p.run_configs.selected.clone() else {
                                ui.label(egui::RichText::new("Select or add a configuration").color(theme.text_dim));
                                return;
                            };
                            let Some(cfg) = p.run_configs.configs.iter_mut().find(|c| c.name == sel) else { return };
                            egui::Grid::new("run_cfg_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                                ui.label("Name:");
                                let mut name = cfg.name.clone();
                                if ui.add(egui::TextEdit::singleline(&mut name).desired_width(360.0)).changed() && !name.trim().is_empty() {
                                    cfg.name = name.clone();
                                    p.run_configs.selected = Some(name);
                                    changed = true;
                                }
                                ui.end_row();
                                match &mut cfg.kind {
                                    RunConfigKind::Python { script } => {
                                        ui.label("Script path:");
                                        let mut sp = script.to_string_lossy().into_owned();
                                        if ui.add(egui::TextEdit::singleline(&mut sp).desired_width(360.0)).changed() {
                                            *script = PathBuf::from(sp);
                                            changed = true;
                                        }
                                        ui.end_row();
                                    }
                                    RunConfigKind::PythonModule { module } => {
                                        ui.label("Module name:");
                                        changed |= ui.add(egui::TextEdit::singleline(module).desired_width(360.0)).changed();
                                        ui.end_row();
                                    }
                                    RunConfigKind::Pytest { target, keywords } => {
                                        ui.label("Target (file/dir/::test):");
                                        changed |= ui.add(egui::TextEdit::singleline(target).desired_width(360.0)).changed();
                                        ui.end_row();
                                        ui.label("Keywords (-k):");
                                        changed |= ui.add(egui::TextEdit::singleline(keywords).desired_width(360.0)).changed();
                                        ui.end_row();
                                    }
                                    RunConfigKind::Unittest { target } => {
                                        ui.label("Target:");
                                        changed |= ui.add(egui::TextEdit::singleline(target).desired_width(360.0)).changed();
                                        ui.end_row();
                                    }
                                    RunConfigKind::ShellScript { script } => {
                                        ui.label("Script:");
                                        let mut sp = script.to_string_lossy().into_owned();
                                        if ui.add(egui::TextEdit::singleline(&mut sp).desired_width(360.0)).changed() {
                                            *script = PathBuf::from(sp);
                                            changed = true;
                                        }
                                        ui.end_row();
                                    }
                                }
                                ui.label("Parameters:");
                                changed |= ui.add(egui::TextEdit::singleline(&mut cfg.parameters).desired_width(360.0)).changed();
                                ui.end_row();
                                ui.label("Working directory:");
                                let mut wd = cfg.working_dir.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                                if ui.add(egui::TextEdit::singleline(&mut wd).desired_width(360.0)).changed() {
                                    cfg.working_dir = if wd.trim().is_empty() { None } else { Some(PathBuf::from(wd)) };
                                    changed = true;
                                }
                                ui.end_row();
                                ui.label("Interpreter options:");
                                changed |= ui.add(egui::TextEdit::singleline(&mut cfg.interpreter_options).desired_width(360.0)).changed();
                                ui.end_row();
                                ui.label("Environment (K=V;…):");
                                let mut env = cfg.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(";");
                                if ui.add(egui::TextEdit::singleline(&mut env).desired_width(360.0)).changed() {
                                    cfg.env = env.split(';').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
                                    changed = true;
                                }
                                ui.end_row();
                                ui.label("");
                                ui.horizontal(|ui| {
                                    changed |= ui.checkbox(&mut cfg.add_content_roots, "Add content roots to PYTHONPATH").changed();
                                    if matches!(cfg.kind, RunConfigKind::Python { .. }) {
                                        changed |= ui.checkbox(&mut cfg.run_with_console, "Run with Python Console").on_hover_text("Run the script in the Python Console (runfile) so its variables stay available").changed();
                                    }
                                    let mut keep = !cfg.temporary;
                                    if ui.checkbox(&mut keep, "Store permanently").changed() {
                                        cfg.temporary = !keep;
                                        changed = true;
                                    }
                                });
                                ui.end_row();
                            });
                            ui.separator();
                            if ui.button("▶ Run").clicked() {
                                to_run = Some(cfg.clone());
                            }
                        });
                    });
                });
                if changed {
                    if let (Some(p), Some(root)) = (&self.project, &project_root) {
                        let _ = p.run_configs.save(root);
                    }
                }
                if let Some(cfg) = to_run {
                    self.run_config(cfg);
                } else if open {
                    self.dialog = Dialog::RunConfigurations;
                }
            }
            Dialog::Branches => {
                let mut open = true;
                let theme = self.theme.clone();
                let mut msg: Option<String> = None;
                let mut files_changed = false;
                // Checkout and merge rewrite files: copy the changed ones to Local History first.
                let hist_root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                let before = |git: &GitRepo, label: &str| crate::git_panel::snapshot_working_tree(git, &hist_root, label, false);
                egui::Window::new("Git Branches").collapsible(false).resizable(true).default_width(360.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    let Some(git) = self.project.as_ref().and_then(|p| p.git.as_ref()) else {
                        ui.label("Not a Git repository");
                        return;
                    };
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.git_panel.new_branch_name).hint_text("New branch name").desired_width(220.0));
                        if ui.add_enabled(!self.git_panel.new_branch_name.trim().is_empty(), egui::Button::new("Create & Checkout")).clicked() {
                            let name = self.git_panel.new_branch_name.trim().to_string();
                            msg = Some(match git.create_branch(&name, true) {
                                Ok(()) => format!("Switched to new branch '{name}'"),
                                Err(e) => e.to_string(),
                            });
                            self.git_panel.new_branch_name.clear();
                        }
                    });
                    ui.separator();
                    let branches = git.branches();
                    let (local, remote): (Vec<_>, Vec<_>) = branches.into_iter().partition(|b| !b.is_remote);
                    ui.label(egui::RichText::new("Local Branches").strong().color(theme.text_dim));
                    let mut compare: Option<(String, Vec<rustpy_vcs::FileDiff>)> = None;
                    for b in &local {
                        let text = if b.is_current { format!("● {}", b.name) } else { format!("   {}", b.name) };
                        let resp = ui.selectable_label(b.is_current, egui::RichText::new(text).color(theme.text));
                        if resp.clicked() && !b.is_current {
                            before(git, "Before checkout");
                            msg = Some(match git.checkout_branch(&b.name) {
                                Ok(()) => format!("Checked out '{}'", b.name),
                                Err(e) => e.to_string(),
                            });
                            files_changed = true;
                        }
                        resp.context_menu(|ui| {
                            if !b.is_current {
                                if ui.button(format!("Merge '{}' into current", b.name)).clicked() {
                                    before(git, "Before merge");
                                    msg = Some(match git.merge_branch(&b.name) {
                                        Ok(o) if o.up_to_date => "Already up to date".into(),
                                        Ok(o) if !o.conflicts.is_empty() => format!("Merge has {} conflict(s): resolve them in the Git tool window", o.conflicts.len()),
                                        Ok(o) if o.fast_forward => format!("Fast-forwarded to '{}'", b.name),
                                        Ok(_) => format!("Merged '{}'", b.name),
                                        Err(e) => e.to_string(),
                                    });
                                    files_changed = true;
                                    ui.close();
                                }
                                if ui.button("Compare with current").clicked() {
                                    compare = Some((b.name.clone(), git.compare_with_branch(&b.name).unwrap_or_default()));
                                    ui.close();
                                }
                                if ui.button("Delete").clicked() {
                                    msg = Some(match git.delete_branch(&b.name, false) {
                                        Ok(()) => format!("Deleted branch '{}'", b.name),
                                        Err(e) => e.to_string(),
                                    });
                                    ui.close();
                                }
                            }
                            if ui.button("Rename to the name typed above").clicked() {
                                let new = self.git_panel.new_branch_name.trim().to_string();
                                if new.is_empty() {
                                    msg = Some("Type the new name in the field above first".into());
                                } else {
                                    msg = Some(match git.rename_branch(&b.name, &new) {
                                        Ok(()) => format!("Renamed '{}' to '{new}'", b.name),
                                        Err(e) => e.to_string(),
                                    });
                                    self.git_panel.new_branch_name.clear();
                                }
                                ui.close();
                            }
                        });
                    }
                    let tags = git.tags().unwrap_or_default();
                    if !tags.is_empty() {
                        ui.label(egui::RichText::new("Tags").strong().color(theme.text_dim));
                        for (name, target) in &tags {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("   {name}")).color(theme.text));
                                ui.label(egui::RichText::new(target).color(theme.text_dim).small());
                                if ui.small_button("×").on_hover_text("Delete tag").clicked() {
                                    msg = Some(match git.delete_tag(name) { Ok(()) => format!("Deleted tag {name}"), Err(e) => e.to_string() });
                                }
                            });
                        }
                    }
                    if let Some((branch, diffs)) = compare {
                        self.pending_dialog = Some(Dialog::CompareBranch { branch, diffs, selected: 0 });
                    }
                    if !remote.is_empty() {
                        ui.label(egui::RichText::new("Remote Branches").strong().color(theme.text_dim));
                        for b in &remote {
                            if ui.selectable_label(false, egui::RichText::new(format!("   {}", b.name)).color(theme.text_dim)).clicked() {
                                before(git, "Before checkout");
                                msg = Some(match git.checkout_branch(&b.name) {
                                    Ok(()) => format!("Checked out '{}' (detached)", b.name),
                                    Err(e) => e.to_string(),
                                });
                                files_changed = true;
                            }
                        }
                    }
                });
                if let Some(d) = self.pending_dialog.take() {
                    self.dialog = d;
                } else if let Some(m) = msg {
                    self.set_status(m);
                    if let Some(p) = &mut self.project {
                        p.git_refreshed = -100.0;
                    }
                    self.git_panel.last_refresh = -100.0;
                    if files_changed {
                        self.reload_changed_files();
                    }
                } else if open {
                    self.dialog = Dialog::Branches;
                }
            }
            Dialog::InterpreterPicker => {
                let mut open = true;
                let theme = self.theme.clone();
                let mut pick: Option<Interpreter> = None;
                let interpreters = self.project.as_ref().map(|p| p.interpreters.clone()).unwrap_or_default();
                let current = self.project.as_ref().and_then(|p| p.interpreter.clone());
                let discovering = self.project.as_ref().is_some_and(|p| p.interpreter_rx.is_some());
                egui::Window::new("Python Interpreter").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    if discovering {
                        ui.label("Discovering interpreters…");
                    } else if interpreters.is_empty() {
                        ui.label(egui::RichText::new("No Python interpreters found on this machine.").color(theme.warning));
                    }
                    for i in &interpreters {
                        let sel = current.as_ref().map(|c| c.path == i.path).unwrap_or(false);
                        let text = format!("{}    {}", i.label(), i.path.display());
                        if ui.selectable_label(sel, text).clicked() {
                            pick = Some(i.clone());
                        }
                    }
                });
                if let Some(i) = pick {
                    self.select_interpreter(i);
                    self.set_status("Interpreter changed");
                } else if open {
                    self.dialog = Dialog::InterpreterPicker;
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
                            if then_exit {
                                // Next modified editor, or exit.
                                self.request_exit();
                            }
                        }
                    }
                    Some("discard") => {
                        if let Some(t) = self.tabs.get_mut(tab) {
                            t.state.doc.mark_saved();
                        }
                        self.close_tab(tab);
                        if then_exit {
                            self.request_exit();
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
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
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
            Dialog::NewFileKind { dir, kind, mut name } => {
                let mut open = true;
                let mut create = false;
                let mut cancel = false;
                let theme = self.theme.clone();
                let title = match kind {
                    "directory" => "New Directory",
                    "package" => "New Python Package",
                    _ => "New File",
                };
                egui::Window::new(title).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label(egui::RichText::new(format!("in {}", dir.display())).color(theme.text_dim).small());
                    let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(320.0));
                    if r.gained_focus() {
                        // Typing replaces the suggested name (the extension stays for files).
                        let stem = match kind {
                            "directory" | "package" => name.chars().count(),
                            _ => name.rfind('.').filter(|&i| i > 0).map(|i| name[..i].chars().count()).unwrap_or(name.chars().count()),
                        };
                        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem))));
                            state.store(ui.ctx(), r.id);
                        }
                    }
                    r.request_focus();
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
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
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if create && !name.trim().is_empty() {
                    let name = name.trim().to_string();
                    let result = match kind {
                        "copy" => {
                            let target = dir.join(&name);
                            match self.copy_source.clone() {
                                Some(src) if !target.exists() => std::fs::copy(&src, &target).map(|_| Some(target)),
                                Some(_) => Ok(Some(target)),
                                None => Ok(None),
                            }
                        }
                        "directory" => std::fs::create_dir_all(dir.join(&name)).map(|_| None),
                        "package" => {
                            let p = dir.join(&name);
                            std::fs::create_dir_all(&p).and_then(|_| std::fs::write(p.join("__init__.py"), "")).map(|_| Some(p.join("__init__.py")))
                        }
                        _ => {
                            let file_name = ensure_extension(&name, kind);
                            let path = dir.join(&file_name);
                            if path.exists() {
                                Ok(Some(path))
                            } else {
                                std::fs::write(&path, file_template(kind, &file_name)).map(|_| Some(path))
                            }
                        }
                    };
                    match result {
                        Ok(open_path) => {
                            if let Some(p) = &mut self.project {
                                p.tree.invalidate_all();
                                p.tree.expanded.insert(dir.clone());
                            }
                            if let Some(p) = open_path {
                                self.open_file(&p);
                            }
                        }
                        Err(e) => self.set_status(format!("Cannot create: {e}")),
                    }
                    self.focus_editor = true;
                } else if open && !cancel {
                    self.dialog = Dialog::NewFileKind { dir, kind, name };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::RenamePath { path, mut name } => {
                let mut open = true;
                let mut go = false;
                let mut cancel = false;
                egui::Window::new("Rename").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label(format!("Rename {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                    let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(320.0));
                    r.request_focus();
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        go = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Rename").clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if go && !name.trim().is_empty() {
                    let new_path = path.with_file_name(name.trim());
                    match std::fs::rename(&path, &new_path) {
                        Ok(()) => {
                            for t in &mut self.tabs {
                                if let Some(rest) = t.state.path.as_ref().and_then(|p| p.strip_prefix(&path).ok()).map(Path::to_path_buf) {
                                    t.state.path = Some(if rest.as_os_str().is_empty() { new_path.clone() } else { new_path.join(rest) });
                                    t.state.synced_version = None;
                                }
                            }
                            self.invalidate_analysis_paths(&[path.clone(), new_path.clone()]);
                            self.nav.history.rename_file(&path, Some(&new_path));
                            if let Some(p) = &mut self.project {
                                p.tree.invalidate_all();
                            }
                            self.set_status(format!("Renamed to {}", new_path.display()));
                        }
                        Err(e) => self.set_status(format!("Cannot rename: {e}")),
                    }
                    self.focus_editor = true;
                } else if open && !cancel {
                    self.dialog = Dialog::RenamePath { path, name };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::ConfirmDelete(path) => {
                let mut open = true;
                let mut go = false;
                let mut cancel = false;
                egui::Window::new("Delete").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label(format!("Delete {}?", path.display()));
                    let note = if path.is_file() && !crate::history_store::can_snapshot(&path) {
                        "This file is binary or larger than 2 MB, so Local History cannot keep a copy."
                    } else {
                        "A copy of its text files is kept in Local History (Local History › Show History on the parent folder)."
                    };
                    ui.label(egui::RichText::new(note).small());
                    ui.horizontal(|ui| {
                        if ui.button("Delete").clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if go {
                    self.snapshot_before_delete(std::slice::from_ref(&path));
                    let res = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                    match res {
                        Ok(()) => {
                            let idxs: Vec<usize> = self.tabs.iter().enumerate().filter(|(_, t)| t.state.path.as_ref().is_some_and(|p| p.starts_with(&path))).map(|(i, _)| i).collect();
                            for i in idxs.into_iter().rev() {
                                self.close_tab(i);
                            }
                            self.invalidate_analysis_paths(std::slice::from_ref(&path));
                            self.nav.history.rename_file(&path, None);
                            if let Some(p) = &mut self.project {
                                p.tree.invalidate_all();
                            }
                            self.set_status(format!("Deleted {}", path.display()));
                        }
                        Err(e) => self.set_status(format!("Cannot delete: {e}")),
                    }
                    self.focus_editor = true;
                } else if open && !cancel {
                    self.dialog = Dialog::ConfirmDelete(path);
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::ExternalChange(path) => {
                let mut open = true;
                let mut reload = false;
                let mut keep = false;
                egui::Window::new("File Changed on Disk").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label(format!("{} was changed on disk and in the editor.", path.display()));
                    ui.horizontal(|ui| {
                        if ui.button("Reload from disk (lose editor changes)").clicked() {
                            reload = true;
                        }
                        if ui.button("Keep editor version").clicked() {
                            keep = true;
                        }
                    });
                });
                if reload {
                    if let Some(i) = self.tabs.iter().position(|t| t.state.path.as_deref() == Some(path.as_path())) {
                        self.snapshot(i, "Before reload from disk");
                        self.reload_tab_from_disk(i);
                    }
                } else if keep {
                    self.record_mtime(&path);
                } else if open {
                    self.dialog = Dialog::ExternalChange(path);
                }
                if !matches!(self.dialog, Dialog::ExternalChange(_)) && !self.external_changes.is_empty() {
                    self.reconcile_external_changes();
                }
            }
            Dialog::Macros { mut selected, mut new_name } => {
                let mut open = true;
                let theme = self.theme.clone();
                let mut play: Option<Vec<String>> = None;
                let mut delete: Option<usize> = None;
                let mut rename = false;
                egui::Window::new("Edit Macros").collapsible(false).resizable(true).default_size([560.0, 400.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    if self.settings.macros.is_empty() {
                        ui.label(egui::RichText::new("No macros recorded. Use Edit → Macros → Start/Stop Macro Recording.").color(theme.text_dim));
                    }
                    egui::Panel::left("macros_list").resizable(true).default_size(200.0).show(ui, |ui| {
                        for (i, (name, _)) in self.settings.macros.iter().enumerate() {
                            if ui.selectable_label(selected == i, name).clicked() {
                                selected = i;
                            }
                        }
                    });
                    if let Some((name, steps)) = self.settings.macros.get(selected).cloned() {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&name).strong());
                            if ui.button("Play").clicked() {
                                play = Some(steps.clone());
                            }
                            if ui.button("Delete").clicked() {
                                delete = Some(selected);
                            }
                            ui.add(egui::TextEdit::singleline(&mut new_name).hint_text("New name").desired_width(140.0));
                            if ui.button("Rename").clicked() && !new_name.trim().is_empty() {
                                rename = true;
                            }
                        });
                        ui.separator();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for s in &steps {
                                ui.label(egui::RichText::new(s).monospace().color(theme.text));
                            }
                        });
                    }
                });
                if rename {
                    if let Some(m) = self.settings.macros.get_mut(selected) {
                        m.0 = new_name.trim().to_string();
                        new_name.clear();
                        let _ = self.settings.save();
                    }
                }
                if let Some(i) = delete {
                    self.settings.macros.remove(i);
                    let _ = self.settings.save();
                    selected = 0;
                }
                if let Some(steps) = play {
                    self.play_macro(steps, ctx);
                    self.focus_editor = true;
                } else if open && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.dialog = Dialog::Macros { selected, new_name };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::CheckRegex { mut pattern, mut flags, mut sample, mut result, mut error, mut rx } => {
                let theme = self.theme.clone();
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let mut open = true;
                let mut esc = false;
                let mut run = false;
                if let Some(r) = &rx {
                    match r.try_recv() {
                        Ok(Ok(m)) => {
                            error = m.error.clone();
                            result = Some(m);
                            rx = None;
                        }
                        Ok(Err(e)) => {
                            error = Some(e.to_string());
                            rx = None;
                        }
                        Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                    }
                }
                egui::Window::new("Check RegExp").collapsible(false).resizable(true).default_size([640.0, 420.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label("Pattern:");
                    ui.add(egui::TextEdit::singleline(&mut pattern).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                    let errors = rustpy_regex::check(&pattern, flags.contains("VERBOSE") || flags.contains('X'));
                    if let Some(e) = errors.first() {
                        ui.colored_label(theme.error, format!("{} (at {})", e.message, usize::from(e.range.start())));
                    }
                    ui.horizontal(|ui| {
                        ui.label("Flags:");
                        ui.add(egui::TextEdit::singleline(&mut flags).hint_text("IGNORECASE|MULTILINE|VERBOSE").desired_width(260.0));
                        if ui.button("Test").clicked() {
                            run = true;
                        }
                    });
                    ui.label("Sample text:");
                    ui.add(egui::TextEdit::multiline(&mut sample).font(egui::TextStyle::Monospace).desired_rows(5).desired_width(f32::INFINITY));
                    ui.separator();
                    if rx.is_some() {
                        ui.label(egui::RichText::new("Running…").color(theme.text_dim));
                    }
                    if let Some(e) = &error {
                        ui.colored_label(theme.error, e);
                    }
                    if let Some(m) = &result {
                        if m.matched {
                            ui.label(egui::RichText::new(format!("Matches: {}", m.spans.len())).color(theme.success).strong());
                            let mut job = egui::text::LayoutJob::default();
                            let mut pos = 0usize;
                            for (s, e) in &m.spans {
                                let (s, e) = ((*s).min(sample.len()), (*e).min(sample.len()));
                                if s > pos {
                                    job.append(&sample[pos..s], 0.0, egui::text::TextFormat { font_id: mono.clone(), color: theme.text, ..Default::default() });
                                }
                                if e > s {
                                    job.append(&sample[s..e], 0.0, egui::text::TextFormat { font_id: mono.clone(), color: Color32::BLACK, background: Color32::from_rgb(0xF0, 0xD0, 0x50), ..Default::default() });
                                }
                                pos = e.max(pos);
                            }
                            if pos < sample.len() {
                                job.append(&sample[pos..], 0.0, egui::text::TextFormat { font_id: mono.clone(), color: theme.text, ..Default::default() });
                            }
                            ui.label(job);
                            if !m.groups.is_empty() {
                                egui::Grid::new("regex_groups").striped(true).show(ui, |ui| {
                                    for (name, value) in &m.groups {
                                        ui.label(egui::RichText::new(name).color(theme.accent));
                                        ui.label(egui::RichText::new(value.clone().unwrap_or_else(|| "None".into())).font(mono.clone()));
                                        ui.end_row();
                                    }
                                });
                            }
                        } else if error.is_none() {
                            ui.label(egui::RichText::new("No match").color(theme.warning).strong());
                        }
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        esc = true;
                    }
                });
                if run {
                    let interp = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.path.clone()).unwrap_or_else(|| PathBuf::from("python3"));
                    let (tx, r) = crossbeam_channel::unbounded();
                    let (p, f, s) = (pattern.clone(), flags.clone(), sample.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(rustpy_regex::test_match(&interp, &p, &f, &s));
                    });
                    rx = Some(r);
                    result = None;
                    error = None;
                }
                if open && !esc {
                    self.dialog = Dialog::CheckRegex { pattern, flags, sample, result, error, rx };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::Members { kind, class_offset, mut members, bases, mut target, mut new_name, error } => {
                let theme = self.theme.clone();
                let mut open = true;
                let mut go = false;
                let mut cancel = false;
                let title = match kind {
                    MemberRefactoring::PullUp => "Pull Members Up",
                    MemberRefactoring::PushDown => "Push Members Down",
                    MemberRefactoring::ExtractSuperclass => "Extract Superclass",
                };
                egui::Window::new(title).collapsible(false).resizable(true).default_width(460.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    match kind {
                        MemberRefactoring::PullUp => {
                            ui.horizontal(|ui| {
                                ui.label("Pull up to:");
                                egui::ComboBox::from_id_salt("pullup_base").selected_text(&target).show_ui(ui, |ui| {
                                    for b in &bases {
                                        if ui.selectable_label(&target == b, b).clicked() {
                                            target = b.clone();
                                        }
                                    }
                                });
                            });
                        }
                        MemberRefactoring::ExtractSuperclass => {
                            ui.horizontal(|ui| {
                                ui.label("Superclass name:");
                                ui.add(egui::TextEdit::singleline(&mut new_name).desired_width(200.0));
                            });
                        }
                        MemberRefactoring::PushDown => {
                            ui.label(egui::RichText::new("Members are copied into every direct subclass in the project and removed here.").color(theme.text_dim).small());
                        }
                    }
                    ui.separator();
                    ui.label(egui::RichText::new("Members to move").strong());
                    for (name, on) in members.iter_mut() {
                        ui.checkbox(on, name.as_str());
                    }
                    if let Some(e) = &error {
                        ui.colored_label(theme.error, e);
                    }
                    ui.horizontal(|ui| {
                        let any = members.iter().any(|(_, on)| *on);
                        if ui.add_enabled(any, egui::Button::new("Refactor")).clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if go {
                    let selected: Vec<String> = members.iter().filter(|(_, on)| *on).map(|(n, _)| n.clone()).collect();
                    let Some(i) = self.active else { return };
                    if let Some((analysis, file)) = self.analysis_file(i) {
                        match kind {
                            MemberRefactoring::PullUp => {
                                let r = rustpy_semantic::refactor2::pull_members_up(&analysis, &file, class_offset, &selected, &target);
                                match r {
                                    Err(e) => self.dialog = Dialog::Members { kind, class_offset, members, bases, target, new_name, error: Some(e) },
                                    ok => self.apply_multi(ok),
                                }
                            }
                            MemberRefactoring::PushDown => {
                                let files = self.project_files();
                                let r = rustpy_semantic::refactor2::push_members_down(&analysis, &file, class_offset, &selected, &files);
                                match r {
                                    Err(e) => self.dialog = Dialog::Members { kind, class_offset, members, bases, target, new_name, error: Some(e) },
                                    ok => self.apply_multi(ok),
                                }
                            }
                            MemberRefactoring::ExtractSuperclass => {
                                let r = rustpy_semantic::refactor2::extract_superclass(&analysis, &file, class_offset, new_name.trim(), &selected);
                                match r {
                                    Err(e) => self.dialog = Dialog::Members { kind, class_offset, members, bases, target, new_name, error: Some(e) },
                                    ok => self.apply_refactoring(ok),
                                }
                            }
                        }
                    }
                    if !matches!(self.dialog, Dialog::Members { .. }) {
                        self.focus_editor = true;
                    }
                } else if open && !cancel {
                    self.dialog = Dialog::Members { kind, class_offset, members, bases, target, new_name, error };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::MoveSymbolPick(mut b) => {
                let theme = self.theme.clone();
                let mut open = true;
                let mut chosen: Option<PathBuf> = None;
                let mut cancel = false;
                egui::Window::new("Move Symbol to Module").collapsible(false).resizable(true).default_size([640.0, 460.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label(egui::RichText::new("Choose the target module (.py); double-click a file, or type a new path and press Enter.").color(theme.text_dim));
                    if let Some(p) = b.ui(ui, &theme, true, 340.0) {
                        chosen = Some(p);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Move").clicked() {
                            chosen = b.selected.clone().or_else(|| Some(PathBuf::from(b.path_input.trim())).filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py")));
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if let Some(target) = chosen {
                    let Some(i) = self.active else { return };
                    self.sync_analysis_now();
                    if let Some((analysis, file)) = self.analysis_file(i) {
                        let caret = self.tabs[i].state.primary().head();
                        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                        let files = self.project_files();
                        match rustpy_semantic::refactor2::move_symbol(&analysis, &file, caret, &target, &root, &files) {
                            Ok(ops) => self.apply_file_ops(ops, "Move symbol"),
                            Err(e) => self.set_status(format!("Cannot move: {e}")),
                        }
                    }
                    self.focus_editor = true;
                } else if open && !cancel {
                    self.dialog = Dialog::MoveSymbolPick(b);
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::RenameModule { path, mut name } => {
                let mut open = true;
                let mut go = false;
                let mut cancel = false;
                egui::Window::new("Rename Module").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label(format!("Rename {} and update imports across the project", path.display()));
                    let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(300.0));
                    r.request_focus();
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        go = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Rename").clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if go && !name.trim().is_empty() {
                    if let Err(e) = self.rename_module_from_dialog(&path, &name) {
                        self.set_status(format!("Cannot rename: {e}"));
                    }
                    self.focus_editor = true;
                } else if open && !cancel {
                    self.dialog = Dialog::RenameModule { path, name };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::OpenTask(st) => self.draw_open_task(ctx, st),
            Dialog::ManageSettings { mode, mut path, mut result } => {
                let theme = self.theme.clone();
                let title = ["Export Settings", "Import Settings", "Restore Default Settings"][mode.min(2) as usize];
                let mut open = true;
                let mut close = false;
                let mut reload = false;
                egui::Window::new(title).collapsible(false).resizable(false).default_width(560.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    let config = Settings::config_dir();
                    if mode == 2 {
                        ui.label("Settings, keymap overrides and user live templates are moved to a backup folder and defaults are restored.");
                    } else {
                        ui.label(if mode == 0 { "Export the IDE configuration (settings, color schemes, templates, macros) to a file:" } else { "Import an exported settings bundle (current files are backed up first):" });
                        ui.add(egui::TextEdit::singleline(&mut path).desired_width(f32::INFINITY));
                    }
                    ui.label(egui::RichText::new(format!("Configuration directory: {}", config.display())).color(theme.text_dim).small());
                    match &result {
                        Some(Ok(m)) => {
                            ui.colored_label(theme.success, m);
                        }
                        Some(Err(e)) => {
                            ui.colored_label(theme.error, e);
                        }
                        None => {}
                    }
                    ui.horizontal(|ui| {
                        let label = ["Export", "Import", "Restore Defaults"][mode.min(2) as usize];
                        if result.as_ref().is_none_or(|r| r.is_err()) && ui.button(label).clicked() {
                            let p = PathBuf::from(path.trim());
                            result = Some(match mode {
                                0 => rustpy_settings::bundle::export_bundle(&config, &p).map(|f| format!("Exported {} file(s) to {}", f.len(), p.display())).map_err(|e| e.to_string()),
                                1 => rustpy_settings::bundle::import_bundle(&config, &p).map(|f| format!("Imported {} file(s); settings reloaded", f.len())).map_err(|e| e.to_string()),
                                _ => rustpy_settings::bundle::reset_to_defaults(&config).map(|b| format!("Defaults restored (previous files in {})", b.display())).map_err(|e| e.to_string()),
                            });
                            reload = mode != 0 && result.as_ref().is_some_and(|r| r.is_ok());
                        }
                        if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            close = true;
                        }
                    });
                });
                if reload {
                    self.reload_settings(ctx);
                }
                if open && !close {
                    self.dialog = Dialog::ManageSettings { mode, path, result };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::SaveContext(mut name) => {
                let mut done: Option<bool> = None;
                egui::Window::new("Save Context").collapsible(false).resizable(false).anchor(Align2::CENTER_TOP, Vec2::new(0.0, 120.0)).show(ctx, |ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text("Context name").desired_width(320.0));
                    r.request_focus();
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            done = Some(true);
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            done = Some(false);
                        }
                    });
                });
                match done {
                    Some(true) if !name.trim().is_empty() => {
                        let c = self.current_context();
                        let n = c.open_files.len();
                        if let Some(s) = self.task_store() {
                            s.save_context(name.trim(), c);
                        }
                        self.save_tasks();
                        self.set_status(format!("Context '{}' saved ({n} file(s))", name.trim()));
                        self.focus_editor = true;
                    }
                    Some(_) => self.focus_editor = true,
                    None => self.dialog = Dialog::SaveContext(name),
                }
            }
            Dialog::ConfirmPaste(text) => {
                let mut choice: Option<bool> = None;
                egui::Window::new("Paste Large Text").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
                    let lines = text.lines().count();
                    ui.label(format!("The clipboard holds {:.1} MB ({lines} lines). Pasting it may make the editor slow.", text.len() as f64 / (1024.0 * 1024.0)));
                    ui.horizontal(|ui| {
                        if ui.button("Paste").clicked() {
                            choice = Some(true);
                        }
                        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            choice = Some(false);
                        }
                    });
                });
                match choice {
                    Some(true) => {
                        let opts = self.edit_options();
                        if let Some(i) = self.active {
                            self.tabs[i].state.paste(&text, &opts);
                        }
                        self.focus_editor = true;
                    }
                    Some(false) => self.focus_editor = true,
                    None => self.dialog = Dialog::ConfirmPaste(text),
                }
            }
            Dialog::DataView { title, columns, rows, total, mut offset, mut filter } => {
                let theme = self.theme.clone();
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let mut open = true;
                let mut esc = false;
                const PAGE: usize = 200;
                egui::Window::new(format!("Data: {title}")).collapsible(false).resizable(true).default_size([900.0, 560.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{} row(s) × {} column(s){}", total, columns.len(), if rows.len() < total { " (first 1000 loaded)" } else { "" })).color(theme.text_dim));
                        ui.add(egui::TextEdit::singleline(&mut filter).hint_text("Filter rows").desired_width(160.0));
                        if ui.add_enabled(offset > 0, egui::Button::new("◀")).clicked() {
                            offset = offset.saturating_sub(PAGE);
                        }
                        if ui.add_enabled(offset + PAGE < rows.len(), egui::Button::new("▶")).clicked() {
                            offset += PAGE;
                        }
                        if ui.button("Copy as CSV").clicked() {
                            let mut csv = columns.join(",") + "\n";
                            for r in &rows {
                                csv.push_str(&r.iter().map(|c| if c.contains(',') || c.contains('"') { format!("\"{}\"", c.replace('"', "\"\"")) } else { c.clone() }).collect::<Vec<_>>().join(","));
                                csv.push('\n');
                            }
                            ui.ctx().copy_text(csv);
                        }
                    });
                    ui.separator();
                    let f = filter.trim().to_lowercase();
                    let visible: Vec<&Vec<String>> = rows.iter().filter(|r| f.is_empty() || r.iter().any(|c| c.to_lowercase().contains(&f))).skip(offset).take(PAGE).collect();
                    egui::ScrollArea::both().id_salt("dataview").auto_shrink([false, false]).show(ui, |ui| {
                        egui::Grid::new("dataview_grid").striped(true).spacing([14.0, 2.0]).show(ui, |ui| {
                            ui.label(egui::RichText::new("#").strong());
                            for c in &columns {
                                ui.label(egui::RichText::new(c).strong());
                            }
                            ui.end_row();
                            for (i, r) in visible.iter().enumerate() {
                                ui.label(egui::RichText::new((offset + i).to_string()).color(theme.text_dim));
                                for c in r.iter() {
                                    let shown: String = c.chars().take(80).collect();
                                    ui.label(egui::RichText::new(shown).font(mono.clone()));
                                }
                                ui.end_row();
                            }
                        });
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        esc = true;
                    }
                });
                if open && !esc {
                    self.dialog = Dialog::DataView { title, columns, rows, total, offset, filter };
                }
            }
            Dialog::RemoteInterpreter { mut kind, mut target, mut python, error } => {
                let theme = self.theme.clone();
                let mut open = true;
                let mut go = false;
                let mut cancel = false;
                egui::Window::new("Add Remote Interpreter").collapsible(false).resizable(false).default_width(520.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        for (label, k) in [("SSH", "ssh"), ("Docker", "docker"), ("WSL", "wsl")] {
                            if ui.selectable_label(kind == k, label).clicked() {
                                kind = k.into();
                            }
                        }
                    });
                    let hint = match kind.as_str() { "ssh" => "user@host", "docker" => "image:tag (the project is mounted at /work)", _ => "distribution name (optional)" };
                    ui.horizontal(|ui| {
                        ui.label(match kind.as_str() { "ssh" => "Host:", "docker" => "Image:", _ => "Distro:" });
                        ui.add(egui::TextEdit::singleline(&mut target).hint_text(hint).desired_width(320.0));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Python:");
                        ui.add(egui::TextEdit::singleline(&mut python).hint_text("python3").desired_width(320.0));
                    });
                    ui.label(egui::RichText::new("A wrapper script forwards `python` invocations (run, console, tests) through ssh / docker run / wsl.exe; debugging needs the remote debugpy port and is not forwarded.").color(theme.text_dim).small());
                    if let Some(e) = &error {
                        ui.colored_label(theme.error, e);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Add").clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if go {
                    let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                    let py = if python.trim().is_empty() { "python3".to_string() } else { python.trim().to_string() };
                    let script = match kind.as_str() {
                        "ssh" => format!("#!/bin/sh\nexec ssh -o BatchMode=yes {} {} \"$@\"\n", target.trim(), py),
                        "docker" => format!("#!/bin/sh\nexec docker run --rm -i -v {}:/work -w /work {} {} \"$@\"\n", root.display(), target.trim(), py),
                        _ => format!("#!/bin/sh\nexec wsl.exe {} {} \"$@\"\n", if target.trim().is_empty() { String::new() } else { format!("-d {}", target.trim()) }, py),
                    };
                    let dir = Settings::config_dir().join("interpreters");
                    let _ = std::fs::create_dir_all(&dir);
                    let safe: String = target.trim().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
                    let path = dir.join(format!("{kind}-{safe}.sh"));
                    let _ = std::fs::write(&path, script);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
                    }
                    match rustpy_run::interpreter::probe(&path, &kind) {
                        Some(i) => {
                            if let Some(p) = &mut self.project {
                                p.interpreters.retain(|x| x.path != i.path);
                                p.interpreters.insert(0, i.clone());
                            }
                            self.select_interpreter(i);
                            self.set_status(format!("Remote interpreter added ({kind})"));
                            self.focus_editor = true;
                        }
                        None => self.dialog = Dialog::RemoteInterpreter { kind, target, python, error: Some("The remote interpreter did not respond (check the host/image and that the tool is installed)".into()) },
                    }
                } else if open && !cancel {
                    self.dialog = Dialog::RemoteInterpreter { kind, target, python, error };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::TrustProject(root) => {
                let mut open = true;
                let mut decided = false;
                let mut trust = false;
                let theme = self.theme.clone();
                egui::Window::new("Trust and Open Project?").collapsible(false).resizable(false).default_width(520.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label(format!("{}", root.display()));
                    ui.label(egui::RichText::new("Safe mode runs nothing from the project: no run configurations, tests, console, startup tasks, file watchers or external tools, and not the Python of its own virtual environment. Trust the project if you know its source.").color(theme.text_dim));
                    ui.horizontal(|ui| {
                        if ui.button("Trust Project").clicked() {
                            trust = true;
                            decided = true;
                        }
                        if ui.button("Preview in Safe Mode").clicked() {
                            self.safe_mode = true;
                            decided = true;
                        }
                    });
                });
                if trust {
                    self.trust_project_at(&root);
                    self.focus_editor = true;
                } else if decided || !open {
                    self.save_workspace();
                    self.focus_editor = true;
                } else {
                    self.dialog = Dialog::TrustProject(root);
                }
            }
            Dialog::ManageTask(mut task) => {
                let mut open = true;
                let mut go = false;
                let mut cancel = false;
                egui::Window::new("Run manage.py Task").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.label("Task (e.g. runserver, migrate, makemigrations, shell, test):");
                    let r = ui.add(egui::TextEdit::singleline(&mut task).desired_width(360.0).hint_text("runserver 0.0.0.0:8000"));
                    r.request_focus();
                    if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        go = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Run").clicked() {
                            go = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if go && !task.trim().is_empty() {
                    let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                    let cfg = RunConfig { name: format!("manage.py {}", task.trim()), kind: rustpy_run::RunConfigKind::Python { script: root.join("manage.py") }, parameters: task.trim().to_string(), working_dir: Some(root), temporary: true, ..Default::default() };
                    self.run_config(cfg);
                    self.focus_editor = true;
                } else if open && !cancel {
                    self.dialog = Dialog::ManageTask(task);
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::KeymapReference => {
                let mut open = true;
                let theme = self.theme.clone();
                egui::Window::new("Keyboard Shortcuts").collapsible(false).resizable(true).default_size([720.0, 560.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        egui::Grid::new("keymap_ref").num_columns(2).striped(true).spacing([24.0, 4.0]).show(ui, |ui| {
                            for &a in Action::ALL {
                                let sc = self.keymap.shortcut_text(a);
                                if sc.is_empty() {
                                    continue;
                                }
                                ui.label(egui::RichText::new(sc).monospace().color(theme.accent));
                                ui.label(a.text());
                                ui.end_row();
                            }
                        });
                    });
                });
                if open && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.dialog = Dialog::KeymapReference;
                }
            }
            Dialog::HelpTopics => {
                let mut open = true;
                let theme = self.theme.clone();
                egui::Window::new("Help").collapsible(false).resizable(true).default_size([760.0, 560.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        crate::markdown_view::render_markdown(ui, &theme, HELP_TEXT, 14.0);
                    });
                });
                if open && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.dialog = Dialog::HelpTopics;
                }
            }
            Dialog::TipOfTheDay(mut idx) => {
                let mut open = true;
                let theme = self.theme.clone();
                let tips = TIPS;
                idx %= tips.len();
                egui::Window::new("Tip of the Day").collapsible(false).resizable(false).default_width(520.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    crate::markdown_view::render_markdown(ui, &theme, tips[idx], 14.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.settings.show_tips_on_startup, "Show tips on startup");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Next Tip").clicked() {
                                idx = (idx + 1) % tips.len();
                            }
                            if ui.button("Previous Tip").clicked() {
                                idx = (idx + tips.len() - 1) % tips.len();
                            }
                        });
                    });
                });
                if open && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.dialog = Dialog::TipOfTheDay(idx);
                } else {
                    let _ = self.settings.save();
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
                self.settings_window(ctx);
            }
            Dialog::OpenPath(b) => self.open_path_dialog(ctx, b),
            Dialog::LocalHistory(st) => self.local_history_dialog(ctx, st),
            Dialog::FolderHistory(st) => self.folder_history_dialog(ctx, st),
            Dialog::Structural(st) => self.structural_dialog(ctx, st),
            Dialog::ResolveConflict { path, ours, theirs, base, diff } => {
                let theme = self.theme.clone();
                let mono = egui::FontId::new(self.settings.editor.font_size.max(10.0), crate::theme::mono_family(false, false));
                let mut open = true;
                let mut resolve: Option<String> = None;
                let mut esc = false;
                let title = format!("Resolve Conflict — {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                egui::Window::new(title).collapsible(false).resizable(true).default_size([1000.0, 620.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Accept Yours (left)").clicked() {
                            resolve = Some(ours.clone());
                        }
                        if ui.button("Accept Theirs (right)").clicked() {
                            resolve = Some(theirs.clone());
                        }
                        if ui.button("Accept Base").clicked() {
                            resolve = Some(base.clone());
                        }
                        if ui.button("Keep file with markers and edit").clicked() {
                            resolve = Some(std::fs::read_to_string(&path).unwrap_or_default());
                        }
                        ui.label(egui::RichText::new(format!("{} changed line(s) between yours and theirs", diff.changes)).color(theme.text_dim));
                    });
                    ui.separator();
                    diff.ui(ui, &theme, mono.clone(), "Yours (HEAD)", "Theirs (incoming)");
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        esc = true;
                    }
                });
                if let Some(content) = resolve {
                    if let Some((git, root)) = self.project.as_ref().and_then(|p| p.git.as_ref().map(|g| (g, &p.root))) {
                        crate::history_store::snapshot_paths(&crate::history_store::base_dir(), Some(root), std::slice::from_ref(&path), "Before resolve", false);
                        match git.resolve_conflict(&path, &content) {
                            Ok(()) => self.set_status(format!("Resolved {}", path.display())),
                            Err(e) => self.set_status(e.to_string()),
                        }
                    }
                    self.reload_changed_files();
                    if let Some(p) = &mut self.project {
                        p.git_refreshed = -100.0;
                    }
                    self.git_panel.last_refresh = -100.0;
                    self.focus_editor = true;
                } else if open && !esc {
                    self.dialog = Dialog::ResolveConflict { path, ours, theirs, base, diff };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::CompareBranch { branch, diffs, mut selected } => {
                let theme = self.theme.clone();
                let mut open = true;
                let mut esc = false;
                let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                egui::Window::new(format!("Compare with Branch '{branch}'")).collapsible(false).resizable(true).default_size([1000.0, 600.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    egui::Panel::left("cmp_branch_files").resizable(true).default_size(320.0).show(ui, |ui| {
                        egui::ScrollArea::vertical().id_salt("cmp_branch_list").auto_shrink([false, false]).show(ui, |ui| {
                            if diffs.is_empty() {
                                ui.label(egui::RichText::new("No differences").color(theme.text_dim));
                            }
                            for (i, d) in diffs.iter().enumerate() {
                                let rel = d.path.strip_prefix(&root).unwrap_or(&d.path).display().to_string();
                                let color = crate::git_panel::status_color(d.status, &theme).unwrap_or(theme.text);
                                if ui.selectable_label(i == selected, egui::RichText::new(format!("{rel}  +{} −{}", d.additions, d.deletions)).color(color)).clicked() {
                                    selected = i;
                                }
                            }
                        });
                    });
                    egui::ScrollArea::both().id_salt("cmp_branch_patch").auto_shrink([false, false]).show(ui, |ui| {
                        if let Some(d) = diffs.get(selected) {
                            crate::git_panel::diff_text_ui(ui, &theme, &d.patch);
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        esc = true;
                    }
                });
                if open && !esc {
                    self.dialog = Dialog::CompareBranch { branch, diffs, selected };
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::Diff(st) => self.diff_dialog(ctx, st),
            Dialog::CompareFilePick(mut b) => {
                let theme = self.theme.clone();
                let mut open = true;
                let mut chosen: Option<PathBuf> = None;
                let mut cancel = false;
                egui::Window::new("Compare File with…").collapsible(false).resizable(true).default_size([640.0, 460.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                    if let Some(p) = b.ui(ui, &theme, true, 360.0) {
                        chosen = Some(p);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Compare").clicked() {
                            chosen = b.selected.clone().filter(|p| p.is_file());
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
                if let Some(p) = chosen {
                    self.compare_files(&p);
                } else if open && !cancel {
                    self.dialog = Dialog::CompareFilePick(b);
                } else {
                    self.focus_editor = true;
                }
            }
            Dialog::NewProject(st) => self.new_project_dialog(ctx, st),
            Dialog::CloneRepo(st) => self.clone_dialog(ctx, st),
            Dialog::OpenProject(st) => self.open_project_dialog(ctx, st),
            Dialog::Notice { title, text, then } => self.notice_dialog(ctx, title, text, then),
            Dialog::QuickSwitch(st) => self.quick_switch_dialog(ctx, st),
        }
    }
}

impl eframe::App for IdeApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Smoke tests: replay scripted input only after startup settled.
        if self.frame_count < 10 {
            if self.input_player.is_some() {
                ctx.request_repaint();
            }
            return;
        }
        if let Some(p) = &mut self.input_player {
            if !p.feed(raw_input) {
                log::info!("smoke: input script finished");
                self.input_player = None;
            }
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        {
            let project = self.project.as_ref().map(|p| p.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            let file = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.state.title());
            let title = match (project, file) {
                (Some(p), Some(f)) => format!("{p} – {f} – RustPy"),
                (Some(p), None) => format!("{p} – RustPy"),
                _ => "RustPy".to_string(),
            };
            if self.window_title != title {
                self.window_title = title.clone();
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Title(title));
            }
        }
        if !self.shortcuts_applied {
            self.shortcuts_applied = true;
            self.apply_custom_shortcuts();
            self.apply_ui_font_size(ui.ctx());
            self.terminal_panel.shell = Some(self.settings.terminal.shell.clone()).filter(|s| !s.trim().is_empty());
            self.startup_notices();
        }
        let ctx = ui.ctx().clone();
        // Settings closed some other way (Escape, a dialog taking its place): that is Cancel.
        if self.settings_ui.snapshot.is_some() && !matches!(self.dialog, Dialog::Settings) {
            self.restore_settings_snapshot(&ctx);
        }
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
                self.request_open_project(&p);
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
        let now = ctx.input(|i| i.time);
        self.poll_interpreters();
        self.poll_debug(&ctx);
        if self.packages_panel.poll() {
            ctx.request_repaint();
        }
        {
            let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
            if self.http_panel.poll(&root) {
                ctx.request_repaint();
            }
        }
        if self.py_console.poll() {
            ctx.request_repaint();
        }
        if let Some((name, json)) = self.py_console.table_json.take() {
            match serde_json::from_str::<serde_json::Value>(&json) {
                Ok(v) => {
                    let columns: Vec<String> = v["columns"].as_array().map(|a| a.iter().map(|c| c.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default();
                    let rows: Vec<Vec<String>> = v["rows"].as_array().map(|a| a.iter().map(|r| r.as_array().map(|c| c.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default()).collect()).unwrap_or_default();
                    let total = v["total"].as_u64().unwrap_or(rows.len() as u64) as usize;
                    self.dialog = Dialog::DataView { title: name, columns, rows, total, offset: 0, filter: String::new() };
                }
                Err(e) => self.set_status(format!("Cannot view as table: {e}")),
            }
        }
        if self.coverage_panel.poll() || self.profiler_panel.poll() || self.coverage_panel.is_running() || self.profiler_panel.is_running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        if self.test_panel.poll() || self.test_panel.is_running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        if let Some(text) = self.pending_copy.take() {
            ctx.copy_text(text);
        }
        if let Some(a) = self.pending_action.take() {
            self.handle_action(a, &ctx);
        }
        if let Some(t) = self.pending_tool.take() {
            let file = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.clone());
            self.run_external(&t.name, &t.program, &t.arguments, &t.working_dir, file.as_deref(), t.show_console);
        }
        self.detached_window(&ctx);
        self.poll_pending_venv(&ctx);
        self.tasks_tick(&ctx);
        self.sync_textmate_bundles(&ctx);
        {
            let theme = self.theme.clone();
            let root = self.project.as_ref().map(|p| p.root.clone());
            for ev in self.deploy.ui(&ctx, &theme, root.as_deref()) {
                match ev {
                    crate::deploy_ui::DeployEvent::Status(m) => self.set_status(m),
                    crate::deploy_ui::DeployEvent::FilesChanged => self.reload_changed_files(),
                }
            }
        }
        let mut nb_busy = false;
        for t in &mut self.tabs {
            if let Some(nb) = t.notebook.as_mut() {
                nb.poll();
                nb_busy |= nb.is_busy();
            }
        }
        if nb_busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if !self.background_status.is_empty() {
            let mut done = Vec::new();
            self.background_status.retain(|rx| match rx.try_recv() {
                Ok(m) => {
                    done.push(m);
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(_) => false,
            });
            if !done.is_empty() {
                self.services_panel.docker.force_refresh = true;
                if let Some(p) = &mut self.project {
                    p.git_refreshed = -100.0;
                }
            }
            for m in done {
                self.set_status(m);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        {
            let on = self.settings.semantic_highlighting;
            let rb = self.settings.editor.rainbow_brackets;
            for t in &mut self.tabs {
                if t.state.semantic_highlighting != on || t.state.rainbow_brackets != rb {
                    t.state.semantic_highlighting = on;
                    t.state.rainbow_brackets = rb;
                    t.state.invalidate_highlight();
                }
            }
        }
        // Startup tasks wait for interpreter discovery, so they run with the project's Python.
        if !self.startup_tasks_done && !self.safe_mode && self.project.as_ref().is_some_and(|p| p.interpreter_rx.is_none()) && self.frame_count > 5 {
            self.startup_tasks_done = true;
            let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
            let tasks = Workspace::load(&root).startup_tasks;
            let cfgs: Vec<RunConfig> = self.project.as_ref().map(|p| p.run_configs.configs.iter().filter(|c| tasks.contains(&c.name)).cloned().collect()).unwrap_or_default();
            for cfg in cfgs {
                self.run_config(cfg);
            }
        }
        let now_t = ctx.input(|i| i.time);
        self.poll_fs_events(now_t);
        if self.fs_dirty_since.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) {
            let v = tab.state.doc.version();
            if v != self.last_seen_version {
                // Shift line markers (breakpoints, bookmarks) past edited regions.
                if let Some(path) = tab.state.path.clone() {
                    let new_lines = tab.state.doc.line_count();
                    let old_lines = self.last_line_counts.get(&path).copied().unwrap_or(new_lines);
                    let delta = new_lines as i64 - old_lines as i64;
                    if delta != 0 {
                        let first_edit_line = tab.state.doc.changes_since(self.last_seen_version).and_then(|chs| chs.iter().flat_map(|e| e.iter()).map(|e| e.range.start()).min()).map(|off| tab.state.doc.line_of(tab.state.doc.clamp(off)) + 1).unwrap_or(1);
                        let shift = |line: usize| -> Option<usize> {
                            if line > first_edit_line {
                                let n = line as i64 + delta;
                                if n >= first_edit_line as i64 && n >= 1 { Some(n as usize) } else { None }
                            } else {
                                Some(line)
                            }
                        };
                        if let Some(set) = self.breakpoints.get_mut(&path) {
                            let moved: std::collections::BTreeSet<usize> = set.iter().filter_map(|l| shift(*l)).collect();
                            if moved != *set {
                                *set = moved;
                                if let Some(d) = &mut self.debug {
                                    d.set_breakpoints(&path, set.iter().map(|l| Breakpoint { line: *l, condition: None, log_message: None, enabled: true, verified: false }).collect());
                                }
                            }
                        }
                        for b in self.bookmarks.iter_mut().filter(|b| b.path == path) {
                            if let Some(n) = shift(b.line) {
                                b.line = n;
                            }
                        }
                        self.nav.history.shift_lines(&path, first_edit_line.saturating_sub(1), delta);
                    }
                    self.last_line_counts.insert(path, new_lines);
                }
                self.last_seen_version = v;
                if tab.state.doc.is_modified() {
                    if let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                        t.preview = false;
                    }
                    let tab = &self.tabs[self.active.unwrap()];
                    if let Some(p) = &tab.state.path {
                        self.last_edit_location = Some((p.clone(), tab.state.primary().head()));
                    }
                }
            }
        }
        self.observe_navigation();
        self.refresh_git(now);
        if self.run_panel.poll() || self.run_panel.has_running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if self.terminal_panel.poll() {
            ctx.request_repaint();
        } else if matches!(self.bottom, Some(BottomTool::Terminal | BottomTool::PythonConsole)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        self.sync_runtime_types(now);
        self.sync_analysis(now);

        egui::Panel::top("menu_bar").show(ui, |ui| self.menu_bar(ui));
        if self.settings.appearance.show_main_toolbar && self.project.is_some() {
            egui::Panel::top("main_toolbar").show(ui, |ui| self.main_toolbar(ui));
        }
        if self.settings.appearance.show_status_bar {
            egui::Panel::bottom("status_bar").show(ui, |ui| self.status_bar(ui));
        }
        if let Some((crate::ai_panel::Redirect::CommitMessage, text)) = self.ai_panel.poll(ui.ctx()) {
            self.git_panel.message = text;
            self.set_status("Commit message generated");
        }
        if self.ai_panel.visible {
            let theme = self.theme.clone();
            let cfg = self.ai_config();
            let has_key = cfg.resolved_key().is_some();
            let events = egui::Panel::right("ai_panel").resizable(true).default_size(380.0).min_size(260.0).show(ui, |ui| self.ai_panel.ui(ui, &theme, &cfg, has_key)).inner;
            for ev in events {
                match ev {
                    crate::ai_panel::AiPanelEvent::Send(text) => {
                        let context = if self.ai_panel.include_context {
                            self.ai_editor_context().map(|(code, file, language, _)| rustpy_ai::ContextSnippet { file, selection: code, language })
                        } else {
                            None
                        };
                        let history = self.ai_panel.history();
                        let req = rustpy_ai::chat(&history, &text, context);
                        self.ai_panel.redirect = None;
                        self.ai_panel.start(&cfg, req, text, None);
                    }
                    crate::ai_panel::AiPanelEvent::InsertAtCaret(code) => {
                        if let Some(i) = self.active {
                            let opts = self.edit_options();
                            self.tabs[i].state.paste(&code, &opts);
                            self.focus_editor = true;
                        }
                    }
                    crate::ai_panel::AiPanelEvent::ReplaceSelection(code) => {
                        if let Some(i) = self.active {
                            let st = &mut self.tabs[i].state;
                            let r = st.primary().range();
                            st.apply_text_edits(vec![(r, code)], "AI: replace selection");
                            self.focus_editor = true;
                        }
                    }
                    crate::ai_panel::AiPanelEvent::OpenSettings => {
                        self.settings_ui.page = settings_ui::SettingsPage::AiAssistant;
                        self.dialog = Dialog::Settings;
                    }
                }
            }
        }
        if self.learn.visible {
            let theme = self.theme.clone();
            let keymap = self.keymap.clone();
            let ev = egui::Panel::right("learn_panel").resizable(true).default_size(340.0).min_size(240.0).show(ui, |ui| self.learn.ui(ui, &theme, &keymap)).inner;
            match ev {
                Some(crate::learn_panel::LearnEvent::Start(i)) => self.start_lesson(i),
                Some(crate::learn_panel::LearnEvent::Close) => self.learn.visible = false,
                None => {}
            }
            // Document-state expectations of the active lesson.
            if let Some(i) = self.active {
                let tab = &self.tabs[i];
                if tab.state.path.as_deref().is_some_and(|p| self.learn.is_lesson_file(p)) && self.learn_seen_version != Some(tab.state.doc.version()) {
                    self.learn_seen_version = Some(tab.state.doc.version());
                    let text = tab.state.doc.text();
                    if self.learn.observe_text(&text) {
                        self.lesson_completed();
                    }
                }
            }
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
                    if ui.selectable_label(self.left_tool == LeftTool::Bookmarks, egui::RichText::new("Bookmarks").strong()).clicked() {
                        self.left_tool = LeftTool::Bookmarks;
                    }
                });
                if self.left_tool == LeftTool::Project {
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        if ui.small_button("⟳").on_hover_text("Refresh").clicked() {
                            if let Some(p) = &mut self.project {
                                p.tree.invalidate_all();
                            }
                        }
                        if ui.small_button("⊙").on_hover_text("Select Opened File").clicked() {
                            let ctx2 = ui.ctx().clone();
                            self.handle_action(Action::SelectInProjectView, &ctx2);
                        }
                        if ui.small_button("⊟").on_hover_text("Collapse All").clicked() {
                            if let Some(p) = &mut self.project {
                                let root = p.root.clone();
                                p.tree.expanded.clear();
                                p.tree.expanded.insert(root);
                            }
                        }
                    });
                }
                ui.separator();
                if self.left_tool == LeftTool::Structure {
                    self.structure_view(ui);
                    return;
                }
                if self.left_tool == LeftTool::Bookmarks {
                    self.bookmarks_view(ui);
                    return;
                }
                let mut action = None;
                if let Some(p) = &mut self.project {
                    action = p.tree.ui(ui, &theme);
                }
                match action {
                    Some(TreeAction::OpenFile(path)) => {
                        if self.settings.editor.open_in_preview_tab {
                            self.open_preview(&path);
                        } else {
                            self.open_file(&path);
                        }
                    }
                    Some(TreeAction::OpenFileDoubleClick(path)) => {
                        self.open_file(&path);
                        if let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                            t.preview = false;
                        }
                    }
                    Some(TreeAction::NewFile(dir, kind)) => self.dialog = Dialog::NewFileKind { dir, kind, name: default_name_for(kind).into() },
                    Some(TreeAction::NewDirectory(dir)) => self.dialog = Dialog::NewFileKind { dir, kind: "directory", name: "new_dir".into() },
                    Some(TreeAction::NewPackage(dir)) => self.dialog = Dialog::NewFileKind { dir, kind: "package", name: "new_package".into() },
                    Some(TreeAction::Rename(path)) => self.open_tree_rename(path),
                    Some(TreeAction::Delete(path)) => self.open_tree_delete(path),
                    Some(TreeAction::LocalHistory(path)) => self.open_path_history(&path),
                    Some(TreeAction::CopyPath(path)) => {
                        self.pending_copy = Some(path.display().to_string());
                        self.set_status(format!("Copied {}", path.display()));
                    }
                    Some(TreeAction::Run(path)) => self.run_config(self.script_run_config(&path)),
                    Some(TreeAction::OpenInTerminal(dir)) => {
                        self.bottom = Some(BottomTool::Terminal);
                        let env = crate::terminal_panel::terminal_env(self.settings.terminal.activate_virtualenv, self.project.as_ref().and_then(|p| p.interpreter.as_ref()));
                        if let Err(e) = self.terminal_panel.open(&dir, &env) {
                            self.set_status(format!("Cannot open terminal: {e}"));
                        }
                    }
                    Some(TreeAction::AddToGitignore(path)) => {
                        if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
                            let rel = path.strip_prefix(&root).unwrap_or(&path).display().to_string();
                            match rustpy_vcs::add_to_gitignore(&root, &rel) {
                                Ok(()) => self.set_status(format!("Added '{rel}' to .gitignore")),
                                Err(e) => self.set_status(e.to_string()),
                            }
                            if let Some(p) = &mut self.project {
                                p.git_refreshed = -100.0;
                            }
                        }
                    }
                    Some(TreeAction::MarkSourceRoot(path)) => {
                        if let Some(p) = &mut self.project {
                            p.tree.excluded.remove(&path);
                            p.tree.source_roots.insert(path.clone());
                        }
                        self.save_workspace();
                        self.apply_interpreter_paths();
                        self.set_status(format!("Marked {} as Sources Root", path.display()));
                    }
                    Some(TreeAction::MarkExcluded(path)) => {
                        if let Some(p) = &mut self.project {
                            p.tree.source_roots.remove(&path);
                            p.tree.excluded.insert(path.clone());
                        }
                        self.save_workspace();
                        self.set_status(format!("Excluded {}", path.display()));
                    }
                    Some(TreeAction::Unmark(path)) => {
                        if let Some(p) = &mut self.project {
                            p.tree.source_roots.remove(&path);
                            p.tree.excluded.remove(&path);
                        }
                        self.save_workspace();
                        self.apply_interpreter_paths();
                    }
                    Some(TreeAction::RevealInFiles(path)) => {
                        let dir = if path.is_dir() { path.clone() } else { path.parent().map(Path::to_path_buf).unwrap_or(path.clone()) };
                        let opener = if cfg!(target_os = "macos") { "open" } else if cfg!(windows) { "explorer" } else { "xdg-open" };
                        match std::process::Command::new(opener).arg(&dir).spawn() {
                            Ok(_) => self.set_status(format!("Opened {}", dir.display())),
                            Err(e) => self.set_status(format!("Cannot open file manager: {e}")),
                        }
                    }
                    Some(TreeAction::FindInDirectory(dir, replace)) => {
                        let seed = self.selected_text_seed();
                        self.find_in_files.open_in_directory(dir, replace, seed);
                    }
                    Some(TreeAction::SelectDir(_)) | None => {}
                }
            });
        }
        if self.bottom.is_some() {
            if self.floating_bottom {
                let title = self.bottom.map(|t| t.title().to_string()).unwrap_or_default();
                let mut dock = false;
                let vp_id = egui::ViewportId::from_hash_of("floating_tool_window");
                ui.ctx().show_viewport_immediate(vp_id, egui::ViewportBuilder::default().with_title(format!("{title} – RustPy")).with_inner_size([1000.0, 420.0]), |ctx, _class| {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        dock = true;
                    }
                    let theme = self.theme.clone();
                    egui::CentralPanel::default().frame(egui::Frame::new().fill(theme.panel_bg)).show(ctx, |ui| self.bottom_panel(ui));
                });
                if dock {
                    self.floating_bottom = false;
                }
            } else if self.bottom_maximized {
                let h = ui.available_height() - 120.0;
                egui::Panel::bottom("bottom_tools").resizable(true).default_size(h.max(120.0)).min_size(80.0).show(ui, |ui| self.bottom_panel(ui));
            } else {
                egui::Panel::bottom("bottom_tools").resizable(true).default_size(300.0).min_size(80.0).show(ui, |ui| self.bottom_panel(ui));
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(rgb(self.scheme.editor.background))).show(ui, |ui| self.editor_area(ui));
        self.dialogs(&ctx);
        {
            let theme = self.theme.clone();
            let keymap = self.keymap.clone();
            let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            self.find_in_files.open_files = self.tabs.iter().filter_map(|t| t.state.path.clone()).collect();
            self.find_in_files.current_dir = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.state.path.as_ref()).and_then(|p| p.parent().map(Path::to_path_buf));
            self.find_in_files.excluded = self.project.as_ref().map(|p| p.tree.excluded.iter().cloned().collect()).unwrap_or_default();
            let tabs = &self.tabs;
            let buffer_text = |p: &Path| Self::buffer_text(tabs, p);
            let evs: Vec<NavEvent> = self.everywhere.ui(&ctx, &theme, &root, &keymap).into_iter().chain(self.find_in_files.ui(&ctx, &theme, &root, &buffer_text)).collect();
            for ev in evs {
                self.handle_nav_event(ev, &ctx);
            }
        }
        self.nav_popups(&ctx);
        self.frame_count += 1;
        if self.run_on_start && self.frame_count == 3 {
            self.run_on_start = false;
            self.run_action(true);
        }
        if let Some((line, col)) = self.goto_on_start.take() {
            if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
                tab.state.go_to_line(line, Some(col));
            }
        }
        let elapsed = {
            let start = *self.start_time.get_or_insert(now);
            now - start
        };
        let debugger_busy = self.debug.as_ref().is_some_and(|d| d.is_active() && !d.is_stopped());
        if !self.actions_on_start.is_empty() && elapsed > 1.2 && now - self.last_smoke_action > 0.25 && !debugger_busy {
            self.last_smoke_action = now;
            let id = self.actions_on_start.remove(0);
            if let Some(a) = Action::ALL.iter().find(|a| a.id() == id).copied() {
                if view::is_editor_action(a) {
                    let opts = self.edit_options();
                    if let Some(i) = self.active {
                        view::handle_editor_action(a, &mut self.tabs[i].state, &opts);
                    }
                } else {
                    self.handle_action(a, &ctx);
                }
            } else {
                log::error!("smoke: unknown action id {id}");
            }
        }
        if let Some(tool) = self.tool_on_start.take() {
            if let Some(page) = tool.strip_prefix("settings:") {
                self.settings_ui.page = match page {
                    "keymap" => settings_ui::SettingsPage::Keymap,
                    "font" => settings_ui::SettingsPage::EditorFont,
                    "scheme" => settings_ui::SettingsPage::ColorScheme,
                    "templates" => settings_ui::SettingsPage::LiveTemplates,
                    "interpreter" => settings_ui::SettingsPage::Interpreter,
                    "inspections" => settings_ui::SettingsPage::Inspections,
                    _ => settings_ui::SettingsPage::Appearance,
                };
                self.dialog = Dialog::Settings;
            }
            if let Some(pat) = tool.strip_prefix("ssr:") {
                let mut st = structural_ui::StructuralState::default();
                if !pat.is_empty() {
                    st.pattern = pat.to_string();
                }
                self.structural_search_now(&mut st);
                self.dialog = Dialog::Structural(Box::new(st));
            }
            if let Some(code) = tool.strip_prefix("pyconsole:") {
                self.bottom = Some(BottomTool::PythonConsole);
                let cwd = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                let python = self.project.as_ref().and_then(|p| p.interpreter.as_ref()).map(|i| i.path.clone()).unwrap_or_else(|| PathBuf::from("python3"));
                self.py_console.start(&python, &cwd, &[], &cwd);
                for stmt in code.split(";;") {
                    if let Some(expr) = stmt.trim().strip_prefix("table:") {
                        self.py_console.request_table(expr);
                    } else {
                        self.py_console.execute(stmt.trim());
                    }
                }
            }
            if let Some(abbr) = tool.strip_prefix("expand:") {
                if let Some(i) = self.active {
                    let caret = self.tabs[i].state.primary().head();
                    let abbr = abbr.to_string();
                    self.tabs[i].state.apply(vec![rustpy_text::Edit::insert(caret, abbr.clone())], vec![crate::editor::Caret::at(caret + TextSize::new(abbr.len() as u32))], rustpy_text::EditGroup::Separate, Some("type"));
                    let ok = self.try_expand_abbreviation();
                    log::info!("smoke: expand {abbr}: {ok}");
                }
            }
            if let Some(spec) = tool.strip_prefix("breakpoint:") {
                if let Some((f, l)) = spec.rsplit_once(':') {
                    if let Ok(line) = l.parse::<usize>() {
                        self.breakpoints.entry(PathBuf::from(f)).or_default().insert(line);
                    }
                }
            }
            if let Some(q) = tool.strip_prefix("find:") {
                self.find_in_files.open(false, Some(q.to_string()));
            } else if let Some(q) = tool.strip_prefix("everywhere:") {
                self.open_everywhere(EverywhereTab::All);
                self.everywhere.query = q.to_string();
            }
            self.bottom = match tool.as_str() {
                "git" => Some(BottomTool::Git),
                "run" => Some(BottomTool::Run),
                "terminal" => Some(BottomTool::Terminal),
                "problems" => Some(BottomTool::Problems),
                "debug" => Some(BottomTool::Debug),
                "tests" => Some(BottomTool::Tests),
                "packages" => Some(BottomTool::Packages),
                "hierarchy" => Some(BottomTool::Hierarchy),
                "services" => Some(BottomTool::Services),
                "coverage" => Some(BottomTool::Coverage),
                "http" => Some(BottomTool::HttpClient),
                "database" => Some(BottomTool::Database),
                "diagram" => Some(BottomTool::Diagram),
                "endpoints" => Some(BottomTool::Endpoints),
                "packages-vuln" => {
                    self.packages_panel.vuln_check_pending = true;
                    Some(BottomTool::Packages)
                }
                "profiler" => Some(BottomTool::Profiler),
                "gitlog" => {
                    self.git_panel.tab = crate::git_panel::GitTab::Log;
                    Some(BottomTool::Git)
                }
                t if t.starts_with("pyconsole:") => Some(BottomTool::PythonConsole),
                "todo" => Some(BottomTool::Todo),
                "console" => Some(BottomTool::PythonConsole),
                _ => None,
            };
        }
        if let Some(cmd) = self.terminal_on_start.clone() {
            let console = self.bottom == Some(BottomTool::PythonConsole);
            if self.frame_count == 3 && !console {
                self.bottom = Some(BottomTool::Terminal);
                let cwd = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
                let _ = self.terminal_panel.open(&cwd, &[]);
            }
            if elapsed > 1.0 {
                let _ = console;
                let panel = &mut self.terminal_panel;
                if let Some(t) = panel.tabs.first_mut() {
                    t.terminal.write(format!("{cmd}\n").as_bytes());
                }
                self.terminal_on_start = None;
            }
        }
        if let Some(path) = self.screenshot_path.clone() {
            ctx.request_repaint();
            // Capture once the UI has settled (semantic analysis is debounced).
            if elapsed > std::env::var("RUSTPY_SMOKE_DELAY").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(2.5) && self.actions_on_start.is_empty() && self.frame_count % 7 == 0 && !self.screenshot_requested {
                self.screenshot_requested = true;
                if self.find_in_files.visible {
                    log::info!("smoke: find query = {:?} ({} matches)", self.find_in_files.query, self.find_in_files.results.matches.len());
                }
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
            if elapsed > 20.0 {
                log::error!("screenshot timed out");
                self.exit_requested = true;
            }
        }
        if self.exit_requested {
            self.save_workspace();
            let _ = self.settings_to_persist().save();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.save_workspace();
        let _ = self.settings_to_persist().save();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_workspace();
        let _ = self.settings_to_persist().save();
    }
}

/// Collects TODO/FIXME comments from project text files (respects .gitignore).
/// Byte offset of the first TODO marker in `line` that stands as a word
/// (case-insensitive): not inside `Mastodon`, `debug` or `HackerNews`.
fn todo_marker(line: &str) -> Option<usize> {
    let upper = line.to_ascii_uppercase();
    let b = upper.as_bytes();
    ["TODO", "FIXME", "XXX", "HACK"]
        .iter()
        .filter_map(|m| {
            upper.match_indices(m).map(|(p, _)| p).find(|&p| (p == 0 || !b[p - 1].is_ascii_alphanumeric()) && b.get(p + m.len()).is_none_or(|c| !c.is_ascii_alphanumeric()))
        })
        .min()
}

fn scan_todos(root: Option<PathBuf>) -> Vec<(PathBuf, usize, String)> {
    let Some(root) = root else { return Vec::new() };
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(&root).hidden(true).git_ignore(true).max_depth(Some(12)).build();
    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "py" | "pyi" | "md" | "txt" | "rst" | "toml" | "cfg" | "ini" | "yaml" | "yml" | "sh" | "js" | "ts" | "html" | "css") {
            continue;
        }
        if path.components().any(|c| matches!(c.as_os_str().to_str(), Some("venv" | ".venv" | "node_modules" | "__pycache__" | "target"))) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        for (i, line) in text.lines().enumerate() {
            if let Some(pos) = todo_marker(line) {
                let before = &line[..pos];
                if before.contains('#') || before.contains("//") || before.contains("<!--") || ext != "py" {
                    out.push((path.to_path_buf(), i, line[pos..].trim().to_string()));
                }
            }
        }
        if out.len() > 5000 {
            break;
        }
    }
    out.sort();
    out
}

fn default_name_for(kind: &str) -> &'static str {
    match kind {
        "python" => "script.py",
        "unittest" => "test_something.py",
        "pytest" => "test_something.py",
        "stub" => "module.pyi",
        "markdown" => "README.md",
        "json" => "data.json",
        "requirements" => "requirements.txt",
        _ => "file.txt",
    }
}

fn ensure_extension(name: &str, kind: &str) -> String {
    let ext = match kind {
        "python" | "unittest" | "pytest" => ".py",
        "stub" => ".pyi",
        "markdown" => ".md",
        "json" => ".json",
        _ => "",
    };
    if ext.is_empty() || name.contains('.') {
        name.to_string()
    } else {
        format!("{name}{ext}")
    }
}

/// File and Code Templates (Settings › Editor › File and Code Templates equivalent).
fn file_template(kind: &str, file_name: &str) -> String {
    let stem = Path::new(file_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let class_name: String = stem.split(['_', '-']).map(|p| { let mut c = p.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }).collect();
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    match kind {
        "python" => format!("\"\"\"{stem}.\n\nCreated on {date}.\n\"\"\"\n\n\ndef main() -> None:\n    pass\n\n\nif __name__ == \"__main__\":\n    main()\n"),
        "unittest" => format!("import unittest\n\n\nclass {class_name}(unittest.TestCase):\n    def test_something(self) -> None:\n        self.assertEqual(True, True)  # add assertion here\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n"),
        "pytest" => "import pytest\n\n\ndef test_something() -> None:\n    assert True\n".to_string(),
        "stub" => "from typing import Any\n\ndef function(arg: Any) -> Any: ...\n".to_string(),
        "markdown" => format!("# {stem}\n\n"),
        "json" => "{\n}\n".to_string(),
        "requirements" => "# Project dependencies (pip install -r requirements.txt)\n".to_string(),
        _ => String::new(),
    }
}

const HELP_TEXT: &str = r#"# RustPy Help

RustPy is a PyCharm-style IDE written in Rust. The workspace is organized as in PyCharm:

- **Project tool window** (left): files, Structure, Bookmarks. Right-click a file or folder for New / Run / Rename / Delete.
- **Editor** (center): syntax highlighting, completion (`Ctrl+Space`), parameter info (`Ctrl+P`), quick documentation (`Ctrl+Q`), intentions and quick fixes (`Alt+Enter`), refactorings (`Ctrl+Alt+Shift+T`), live templates (`Tab`), inlay hints, sticky lines, soft wrap, splits.
- **Tool windows** (bottom): Terminal, Python Console, Run, Debug, Tests, Python Packages, Services, Git, Find, Problems, TODO, Hierarchy.

## Running and debugging

- `Shift+F10` runs the selected configuration, `Shift+F9` debugs it; `Ctrl+Shift+F10` runs the current file.
- Click the gutter to toggle a breakpoint (`Ctrl+F8`). Step with `F7`/`F8`/`Shift+F8`, resume with `F9`, evaluate with `Alt+F8`.
- Tests: Run → Run All Tests, or the gutter ▶ next to a test.

## Navigation

- `Shift Shift` Search Everywhere, `Ctrl+Shift+N` Go to File, `Ctrl+N` Go to Class, `Ctrl+Alt+Shift+N` Go to Symbol.
- `Ctrl+B` Go to Declaration (on a declaration it shows the usages, like `Ctrl+Alt+F7` Show Usages), `Ctrl+Shift+B` Type Declaration, `Ctrl+Shift+T` Go to Test, `Ctrl+Alt+B` Implementations, `Ctrl+U` Super Method, `Ctrl+H` Type Hierarchy, `Ctrl+Alt+H` Call Hierarchy.
- `Ctrl+E` Recent Files, `Ctrl+Tab` Switcher, `Ctrl+Shift+E` Recent Locations, `Ctrl+Alt+←/→` Back/Forward, `F11` Bookmarks.

## Settings

`Ctrl+Alt+S` opens Settings: Appearance, Keymap, Editor (General, Font, Color Scheme, Code Style, Inlay Hints, Inspections, Live Templates), Python Interpreter, Terminal, Git, Plugins.

See `roadmap.md` in the repository for the complete feature list and status.
"#;

const TIPS: &[&str] = &[
    "**Search Everywhere**: press `Shift` twice to find files, classes, symbols, actions and settings from one popup.",
    "**Alt+Enter** shows intentions and quick fixes for the problem at the caret — including *Create function*, *Add import* and *Convert to f-string*.",
    "**Live templates**: type `main` or `iter` and press `Tab`. Surround a selection with `Ctrl+Alt+T`.",
    "**Postfix completion**: type `expr.if`, `expr.return`, `expr.not` or `expr.for` and press `Tab` or `Enter`.",
    "**Extract Variable** (`Ctrl+Alt+V`) replaces an expression with a variable and lets you rename it in place.",
    "**Annotate with Git Blame** from the Git menu shows who changed each line, with color bands per commit.",
    "**Local History** keeps snapshots of every save, reformat and refactoring — Edit → Show Local History to revert.",
    "**Split the editor** from the Window menu, then move tabs between groups and navigate with *Goto Next Splitter*.",
    "**Run with Coverage / Profile**: use the Run menu to see line coverage in the gutter or a cProfile table.",
    "**Inlay hints** show parameter names and inferred variable types; toggle them in View → Inlay Hints.",
];

fn preview_line(t: &str) -> String {
    let first = t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    let n = t.lines().count();
    let mut p: String = first.chars().take(80).collect();
    if n > 1 {
        p.push_str(&format!("  … ({n} lines)"));
    }
    p
}

/// Exact prefix matches first, then names accepted more often (stable otherwise).
fn rank_by_usage(items: Vec<CompletionItem>, prefix: &str, stats: &std::collections::HashMap<String, u32>) -> Vec<CompletionItem> {
    if stats.is_empty() || items.len() < 2 {
        return items;
    }
    let mut keyed: Vec<(bool, u32, usize, CompletionItem)> = items
        .into_iter()
        .enumerate()
        .map(|(k, it)| {
            let exact = !prefix.is_empty() && it.label.as_str() == prefix;
            let uses = if it.label.starts_with(prefix) { stats.get(it.label.as_str()).copied().unwrap_or(0) } else { 0 };
            (!exact, u32::MAX - uses, k, it)
        })
        .collect();
    keyed.sort_by_key(|(e, u, k, _)| (*e, *u, *k));
    keyed.into_iter().map(|(_, _, _, it)| it).collect()
}

fn completion_stats_path() -> PathBuf {
    Settings::config_dir().join("completion_stats.json")
}

fn load_completion_stats() -> std::collections::HashMap<String, u32> {
    std::fs::read_to_string(completion_stats_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_completion_stats(stats: &std::collections::HashMap<String, u32>) {
    // Keep the file small: the 2000 most used names.
    let mut v: Vec<(&String, &u32)> = stats.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1));
    v.truncate(2000);
    let map: std::collections::HashMap<&String, &u32> = v.into_iter().collect();
    if let Ok(t) = serde_json::to_string(&map) {
        let _ = std::fs::write(completion_stats_path(), t);
    }
}

/// The spelling dictionary: bundled words plus `<config>/dictionary.txt` (loaded once).
fn spell_dictionary() -> std::sync::Arc<rustpy_spell::Dictionary> {
    static DICT: std::sync::OnceLock<std::sync::RwLock<Option<std::sync::Arc<rustpy_spell::Dictionary>>>> = std::sync::OnceLock::new();
    let cell = DICT.get_or_init(Default::default);
    if !reload_marker().load(std::sync::atomic::Ordering::Relaxed) {
        if let Some(d) = cell.read().ok().and_then(|g| g.clone()) {
            return d;
        }
    }
    let words = rustpy_spell::load_user_words(user_dictionary_path()).unwrap_or_default();
    let d = std::sync::Arc::new(rustpy_spell::Dictionary::bundled().with_user_words(&words));
    if let Ok(mut g) = cell.write() {
        *g = Some(d.clone());
    }
    reload_marker().store(false, std::sync::atomic::Ordering::Relaxed);
    d
}

/// Drops the cached dictionary so the next check reloads the user words.
fn static_reset_dictionary() {
    reload_marker().store(true, std::sync::atomic::Ordering::Relaxed);
}

fn reload_marker() -> &'static std::sync::atomic::AtomicBool {
    static M: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    &M
}

fn user_dictionary_path() -> PathBuf {
    Settings::config_dir().join("dictionary.txt")
}

/// Typos as diagnostics with "Change to …" and "Save '…' to dictionary" fixes.
fn spelling_diagnostics(typos: &[rustpy_spell::Typo]) -> (Vec<rustpy_core::Diagnostic>, QuickFixes) {
    let mut diags = Vec::new();
    let mut fixes = Vec::new();
    for t in typos {
        diags.push(rustpy_core::Diagnostic { range: t.range, severity: rustpy_core::Severity::Typo, message: format!("Typo: In word '{}'", t.word), code: "SpellCheckingInspection".into() });
        let mut fx: Vec<rustpy_semantic::inspections::QuickFix> = t.suggestions.iter().take(5).map(|s| rustpy_semantic::inspections::QuickFix { title: format!("Change to '{s}'"), edits: vec![(t.range, s.clone())] }).collect();
        fx.push(rustpy_semantic::inspections::QuickFix { title: format!("Save '{}' to dictionary", t.word.to_lowercase()), edits: Vec::new() });
        fixes.push((t.range, fx));
    }
    (diags, fixes)
}

/// Grammar issues as typo-style diagnostics plus "Replace with" quick fixes.
type QuickFixes = Vec<(TextRange, Vec<rustpy_semantic::inspections::QuickFix>)>;

fn grammar_diagnostics(issues: &[rustpy_grammar::Issue]) -> (Vec<rustpy_core::Diagnostic>, QuickFixes) {
    let mut diags = Vec::new();
    let mut fixes = Vec::new();
    for i in issues {
        let range = TextRange::new(TextSize::new(i.range.start as u32), TextSize::new(i.range.end as u32));
        diags.push(rustpy_core::Diagnostic { range, severity: rustpy_core::Severity::Typo, message: format!("Grammar: {}", i.message), code: "Grammar".into() });
        if !i.replacements.is_empty() {
            fixes.push((range, i.replacements.iter().map(|r| rustpy_semantic::inspections::QuickFix { title: format!("Replace with '{r}'"), edits: vec![(range, r.clone())] }).collect()));
        }
    }
    (diags, fixes)
}

fn load_templates() -> Vec<LiveTemplate> {
    let mut all = templates::builtin_templates();
    let user = templates::load_user_templates(&Settings::config_dir().join("live_templates.json"));
    for t in user {
        all.retain(|b| b.abbreviation != t.abbreviation);
        all.push(t);
    }
    all
}

/// Shifts `range` through `edits` (applied together, sorted by position). `active` extends on insertion at its end.
fn remap_range(range: TextRange, edits: &[rustpy_text::Edit], active: bool) -> Option<TextRange> {
    let mut start = usize::from(range.start()) as i64;
    let mut end = usize::from(range.end()) as i64;
    let mut sorted: Vec<&rustpy_text::Edit> = edits.iter().collect();
    sorted.sort_by_key(|e| e.range.start());
    let mut acc = 0i64;
    for e in sorted {
        let es = usize::from(e.range.start()) as i64 + acc;
        let ee = usize::from(e.range.end()) as i64 + acc;
        let delta = e.text.len() as i64 - (ee - es);
        if ee <= start && !(es == start && ee == start && es == end) {
            if ee == start && es == ee && active {
                // Insertion right at the start of an empty/active stop: it becomes part of the stop.
                end += delta;
            } else {
                start += delta;
                end += delta;
            }
        } else if es >= end {
            if es == end && ee == es && active {
                end += delta;
            }
        } else if es >= start && ee <= end {
            end += delta;
        } else {
            return None;
        }
        acc += delta;
    }
    if start < 0 || end < start {
        return None;
    }
    Some(TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32)))
}

fn completion_badge(kind: CompletionKind) -> (&'static str, Color32) {
    match kind {
        CompletionKind::Template => ("T", Color32::from_rgb(0xC8, 0x8F, 0xD6)),
        CompletionKind::Postfix => ("⇢", Color32::from_rgb(0x9E, 0x9E, 0x9E)),
        CompletionKind::Keyword => ("k", Color32::from_rgb(0xCC, 0x78, 0x32)),
        CompletionKind::Variable => ("v", Color32::from_rgb(0x6E, 0x9E, 0xD8)),
        CompletionKind::Parameter => ("p", Color32::from_rgb(0x8A, 0x6E, 0xC4)),
        CompletionKind::Function => ("f", Color32::from_rgb(0x59, 0xA8, 0x69)),
        CompletionKind::Method => ("m", Color32::from_rgb(0x59, 0xA8, 0x69)),
        CompletionKind::Class => ("C", Color32::from_rgb(0x4A, 0x88, 0xC7)),
        CompletionKind::Module => ("M", Color32::from_rgb(0x9E, 0x88, 0x0D)),
        CompletionKind::Attribute => ("a", Color32::from_rgb(0x6E, 0x9E, 0xD8)),
        CompletionKind::Property => ("P", Color32::from_rgb(0xB0, 0x8A, 0x2E)),
        CompletionKind::Constant => ("c", Color32::from_rgb(0xB0, 0x8A, 0x2E)),
    }
}

/// Renders hover / quick documentation content.
fn doc_ui(ui: &mut egui::Ui, info: &HoverInfo, theme: &UiTheme) {
    ui.label(egui::RichText::new(&info.signature).monospace().color(theme.text));
    if let Some(origin) = &info.origin {
        ui.label(egui::RichText::new(origin).small().color(theme.text_dim));
    }
    if let Some(doc) = &info.docstring {
        ui.separator();
        let text = textwrap_docstring(doc);
        let md = rustpy_semantic::docstrings::render_markdown(&text, rustpy_semantic::docstrings::DocstringFormat::Plain);
        crate::markdown_view::render_markdown(ui, theme, &md, 13.0);
    }
}

/// Dedents a docstring and trims blank edges for display.
fn textwrap_docstring(doc: &str) -> String {
    let lines: Vec<&str> = doc.lines().collect();
    let indent = lines.iter().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    let mut out: Vec<String> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if i == 0 {
            out.push(l.trim().to_string());
        } else {
            out.push(l.get(indent.min(l.len())..).unwrap_or("").trim_end().to_string());
        }
    }
    let joined = out.join("\n");
    let trimmed = joined.trim();
    if trimmed.len() > 2000 { format!("{}…", &trimmed[..2000]) } else { trimmed.to_string() }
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

#[cfg(test)]
mod usage_rank_tests {
    use super::*;

    fn item(label: &str) -> CompletionItem {
        CompletionItem { label: label.into(), kind: CompletionKind::Variable, detail: String::new(), insert: label.into(), caret_offset: None, priority: 100 }
    }

    #[test]
    fn exact_first_then_most_used_prefix_matches() {
        let items = vec![item("pardir"), item("path"), item("pathsep"), item("pa")];
        let mut stats = std::collections::HashMap::new();
        stats.insert("path".to_string(), 5);
        stats.insert("pathsep".to_string(), 1);
        let ranked: Vec<String> = rank_by_usage(items, "pa", &stats).into_iter().map(|i| i.label.to_string()).collect();
        assert_eq!(ranked, vec!["pa", "path", "pathsep", "pardir"]);
    }
}
