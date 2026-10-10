//! Background work of the IDE (roadmap §0.1 "background task scheduler",
//! §8 performance).
//!
//! Long operations run as tasks of the shared [`TaskManager`]: the status bar
//! shows the newest one with a progress bar and a cancel button, the
//! Background Tasks popup lists them all, and cancelling one stops it at its
//! next check (a `git` process is killed). This module starts them and picks
//! up their results once per frame:
//!
//! - project indexing: the symbol index behind Go to Symbol and the project
//!   symbols of "Add import" quick fixes ("Indexing" in the status bar);
//! - Find Usages, and the usage search of Rename;
//! - `git push`, `fetch` and `pull`, one at a time per repository (the Git
//!   tool window and the Branches popup wait for them too);
//! - loading a file too large to open directly (large-file mode: a banner
//!   offers "Open in Large-File Mode", very large files open read-only),
//!   and reloading such a file when it changes on disk.
//!
//! It also holds Power Save Mode's gating of background features and shows
//! the UI freeze detector's notice.

use std::collections::HashMap;
use std::sync::Weak;
use std::time::Duration;

use rustpy_core::{ProgressReporter, TaskError, TaskHandle, TaskManager, TaskResult};
use rustpy_text::Document;

use super::analysis_jobs::AnalysisScheduler;
use super::project_problems::ProjectProblems;
use super::*;
use crate::freeze::{Freeze, FreezeDetector};
use crate::search_ui::Symbol;

/// Files larger than this are not loaded when opened: a banner offers to
/// open them in large-file mode.
pub(super) const LARGE_FILE_GATE_BYTES: u64 = 20 * 1024 * 1024;
/// Files larger than this open read-only.
pub(super) const READ_ONLY_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Task keys: a newer task of the same kind replaces the running one.
const INDEX_TASK: &str = "project-index";
const USAGES_TASK: &str = "find-usages";
const RENAME_TASK: &str = "rename";

/// How long the freeze notice stays up (seconds).
const FREEZE_NOTICE_SECS: f64 = 20.0;

/// Background features Power Save Mode turns off (File › Power Save Mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BackgroundFeatures {
    /// Inspections, grammar and spelling checks and inlay hints of the
    /// editor, and the analysis of Gherkin and prose files.
    pub code_analysis: bool,
    /// The completion lookup opening by itself while typing.
    pub completion_popup: bool,
    /// Rainbow (semantic) highlighting of locals and parameters.
    pub semantic_highlighting: bool,
    /// Highlighting the usages of the symbol under the caret.
    pub usage_highlighting: bool,
}

impl BackgroundFeatures {
    pub fn of(settings: &Settings) -> Self {
        let on = !settings.power_save_mode;
        Self { code_analysis: on, completion_popup: on && settings.completion.show_as_you_type, semantic_highlighting: on && settings.semantic_highlighting, usage_highlighting: on && settings.editor.highlight_usages_on_caret_move }
    }
}

/// `git` operations run in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GitOp {
    Push,
    Fetch,
    Pull,
}

impl GitOp {
    fn title(self) -> &'static str {
        match self {
            GitOp::Push => "Push",
            GitOp::Fetch => "Fetch",
            GitOp::Pull => "Pull",
        }
    }

    fn running_text(self) -> &'static str {
        match self {
            GitOp::Push => "Pushing…",
            GitOp::Fetch => "Fetching…",
            GitOp::Pull => "Pulling…",
        }
    }

    /// The status bar message for a finished operation.
    pub fn message(self, result: &TaskResult<String>) -> String {
        let last_line = |s: &str| s.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        match (self, result) {
            (_, Err(TaskError::Cancelled)) => format!("{} cancelled", self.title()),
            (GitOp::Push, Ok(o)) => format!("Pushed: {}", Some(last_line(o)).filter(|l| !l.is_empty()).unwrap_or_else(|| "done".into())),
            (GitOp::Fetch, Ok(_)) => "Fetched".into(),
            (GitOp::Pull, Ok(o)) => format!("Pulled: {}", Some(last_line(o)).filter(|l| !l.is_empty()).unwrap_or_else(|| "done".into())),
            (GitOp::Push, Err(TaskError::Failed(text))) if text.contains("could not read Username") || text.contains("Permission denied") || text.contains("Authentication failed") => {
                format!("Push failed: authentication required (configure an SSH key or a credential helper): {}", last_line(text))
            }
            (op, Err(TaskError::Failed(text))) => format!("{} failed: {}", op.title(), last_line(text)),
        }
    }
}

struct GitJob {
    op: GitOp,
    /// The repository it runs in.
    root: PathBuf,
    handle: TaskHandle<String>,
}

/// What a finished usage search is for.
enum UsagesPurpose {
    /// Find Usages: list them in the Find tool window.
    List,
    /// Rename (Shift+F6): in place when every usage is in this editor, else the dialog.
    RenameChoice { tab: egui::Id, version: u64, caret: TextSize },
}

struct UsagesJob {
    name: String,
    purpose: UsagesPurpose,
    handle: TaskHandle<Vec<Usage>>,
}

struct RenameJob {
    old_name: String,
    new_name: String,
    /// Open editors' document versions when the search started: edits for
    /// an editor that changed since would land in the wrong places.
    versions: Vec<(PathBuf, u64)>,
    analysis: Arc<Analysis>,
    /// `Err` carries a reason to show in the Rename dialog.
    handle: TaskHandle<Result<usages::RenameEdits, String>>,
}

/// The project index: Go to Symbol's symbols and `(name, module)` pairs.
type IndexResult = (Arc<Vec<Symbol>>, Vec<(String, String)>);

struct IndexJob {
    root: PathBuf,
    /// The analysis database the module names are computed with.
    db: Weak<Analysis>,
    handle: TaskHandle<IndexResult>,
}

/// Module names of the symbols for a new analysis database (another interpreter).
struct RemapJob {
    db: Weak<Analysis>,
    handle: TaskHandle<Vec<(String, String)>>,
}

/// A file opened in large-file mode: waiting for "Open", or loading.
pub(super) struct LargeFile {
    pub size: u64,
    load: Option<TaskHandle<Document>>,
}

/// A loaded large file being read again after it changed on disk.
struct Reload {
    /// The editor's document version when the reload started: an edit
    /// since then wins over the disk.
    version: u64,
    handle: TaskHandle<Document>,
}

/// What [`IdeApp::reload_large_file`] does when the editor has unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IfModified {
    /// Ask (the File Changed on Disk dialog).
    Ask,
    /// Keep the editor's text.
    Keep,
    /// Reload anyway: the user chose to lose the changes.
    Discard,
}

/// Background state of the application (one field of `IdeApp`).
pub(super) struct BackgroundState {
    /// The active editor's code analysis.
    pub analysis: AnalysisScheduler,
    /// Project symbol index `(name, module)` for "Add import" fixes.
    pub project_symbols: Arc<Vec<(String, String)>>,
    /// The analysis database `project_symbols`' module names come from.
    symbols_db: Weak<Analysis>,
    /// The Background Tasks popup is open.
    pub tasks_popup: bool,
    index: Option<IndexJob>,
    remap: Option<RemapJob>,
    usages: Option<UsagesJob>,
    rename: Option<RenameJob>,
    git: Vec<GitJob>,
    /// Tabs of files opened in large-file mode that are not loaded yet.
    pub large_files: HashMap<PathBuf, LargeFile>,
    /// Large files being reloaded after they changed on disk.
    reloads: HashMap<PathBuf, Reload>,
    /// Alt+Enter pressed while the editor's analysis was running: the
    /// context actions open once it finishes, if the editor (view, document
    /// version, caret) is still where it was.
    pub intentions_after_analysis: Option<(egui::Id, u64, TextSize)>,
    /// Problems › Project Errors.
    pub problems: ProjectProblems,
    pub freeze: FreezeDetector,
    /// The last freeze, and when it was reported (`ctx` time).
    freeze_notice: Option<(Freeze, f64)>,
    waker_installed: bool,
}

impl Default for BackgroundState {
    fn default() -> Self {
        Self {
            analysis: AnalysisScheduler::default(),
            project_symbols: Arc::default(),
            symbols_db: Weak::new(),
            tasks_popup: false,
            index: None,
            remap: None,
            usages: None,
            rename: None,
            git: Vec::new(),
            large_files: HashMap::new(),
            reloads: HashMap::new(),
            intentions_after_analysis: None,
            problems: ProjectProblems::default(),
            freeze: FreezeDetector::new(FreezeDetector::DEFAULT_THRESHOLD, FreezeDetector::STARTUP_GRACE),
            freeze_notice: None,
            waker_installed: false,
        }
    }
}

/// Seconds since the Unix epoch (Search Everywhere's index age: an idle UI
/// renders few frames, so frame counts are no clock).
pub(super) fn wall_clock_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// `(name, module)` for each symbol whose file has a module name in `db`.
fn module_symbols(db: &Analysis, symbols: &[Symbol], progress: &ProgressReporter) -> Result<Vec<(String, String)>, rustpy_core::Cancelled> {
    let mut modules: HashMap<&Path, Option<String>> = HashMap::new();
    let mut out = Vec::with_capacity(symbols.len());
    for (k, (name, _, path, _)) in symbols.iter().enumerate() {
        if k % 4096 == 0 {
            progress.check()?;
        }
        if let Some(m) = modules.entry(path.as_path()).or_insert_with(|| db.resolver.module_name_of(path)) {
            out.push((name.clone(), m.clone()));
        }
    }
    Ok(out)
}

/// Reads `path` (of `size` bytes) reporting the fraction read; stops when cancelled.
fn read_with_progress(path: &Path, size: u64, progress: &ProgressReporter) -> TaskResult<Vec<u8>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    let mut chunk = vec![0u8; 1 << 20];
    loop {
        progress.check()?;
        let n = file.read(&mut chunk)?;
        if n == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&chunk[..n]);
        progress.set_fraction(bytes.len() as f64 / size.max(1) as f64);
    }
}

/// The first `limit` bytes of `path` and its size: binary detection and hex
/// views read no more than they show.
pub(super) fn read_head(path: &Path, limit: usize) -> Option<(Vec<u8>, u64)> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut head = Vec::with_capacity(limit.min(usize::try_from(size).unwrap_or(limit)));
    file.take(limit as u64).read_to_end(&mut head).ok()?;
    Some((head, size))
}

/// `35.2 MB`.
pub(super) fn format_size(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.1} MB")
    }
}

/// Where an in-place rename of `name` can go: the usage ranges, primary
/// (under the caret) first, when every usage is in `path`.
fn in_place_ranges(all: &[Usage], path: &Path, caret: TextSize) -> Option<Vec<TextRange>> {
    let mut local: Vec<TextRange> = all.iter().filter(|u| u.path == path).map(|u| u.range).collect();
    if all.is_empty() || local.len() != all.len() {
        return None;
    }
    if let Some(k) = local.iter().position(|r| r.contains_inclusive(caret)) {
        let r = local.remove(k);
        local.insert(0, r);
    }
    Some(local)
}

impl IdeApp {
    /// Picks up the results of background work (once per frame, early).
    pub(super) fn poll_background(&mut self, ctx: &egui::Context) {
        if !self.bg.waker_installed {
            self.bg.waker_installed = true;
            let ctx = ctx.clone();
            // A finished task repaints, so its result shows without input.
            TaskManager::global().set_waker(move || ctx.request_repaint());
            self.bg.freeze.start_watchdog();
        }
        if self.poll_analysis() {
            ctx.request_repaint();
        }
        self.poll_deferred_intentions();
        if self.poll_index() {
            // An open Search Everywhere popup grows to the new list next frame.
            ctx.request_repaint();
        }
        self.poll_usages();
        self.poll_rename();
        self.poll_git();
        self.poll_large_files();
        self.poll_reloads();
        self.poll_project_problems();
        self.everywhere.indexing = self.bg.index.is_some();
        self.git_panel.busy = self.git_busy();
        if self.bg.index.is_some() || self.bg.usages.is_some() || self.bg.rename.is_some() || !self.bg.git.is_empty() || self.bg.analysis.has_job() || !self.bg.reloads.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Windows of the background machinery: the Background Tasks popup and
    /// the freeze notice (after the main panels).
    pub(super) fn background_ui(&mut self, ctx: &egui::Context) {
        let theme = self.theme.clone();
        crate::progress_ui::tasks_popup(ctx, &theme, TaskManager::global(), &mut self.bg.tasks_popup);
        let now = ctx.input(|i| i.time);
        if let Some(f) = self.bg.freeze.take_freeze() {
            self.bg.freeze_notice = Some((f, now));
        }
        let Some((freeze, since)) = self.bg.freeze_notice.clone() else { return };
        if now - since > FREEZE_NOTICE_SECS {
            self.bg.freeze_notice = None;
            return;
        }
        let (mut dismiss, mut show_log) = (false, false);
        egui::Window::new("UI Freeze").id(egui::Id::new("freeze_notice")).collapsible(false).resizable(false).default_width(360.0).anchor(Align2::RIGHT_BOTTOM, Vec2::new(-12.0, -36.0)).show(ctx, |ui| {
            ui.label(egui::RichText::new(crate::freeze::notice_text(&freeze)).color(theme.text));
            ui.label(egui::RichText::new("What the IDE was doing was written to the log.").color(theme.text_dim).small());
            ui.horizontal(|ui| {
                show_log = ui.button("Show Log").clicked();
                dismiss = ui.button("Dismiss").clicked();
            });
        });
        ctx.request_repaint_after(Duration::from_secs(1));
        if show_log {
            self.pending_action = Some(Action::ShowLogInFiles);
        }
        if dismiss || show_log {
            self.bg.freeze_notice = None;
        }
    }

    /// The status bar's background part (laid out right to left): the
    /// newest running task with its progress bar and cancel button, and the
    /// Power Save Mode indicator.
    pub(super) fn status_bar_tasks(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        if crate::progress_ui::status_widget(ui, &theme, TaskManager::global()) {
            self.bg.tasks_popup = !self.bg.tasks_popup;
        }
        if self.settings.power_save_mode {
            let resp = ui.add(egui::Label::new(egui::RichText::new("Power Save").color(theme.warning)).sense(Sense::click())).on_hover_text("Power Save Mode is on: no background code analysis, completion popups or semantic highlighting. Click to turn it off.");
            if resp.clicked() {
                self.set_power_save_mode(false);
            }
        }
    }

    // ----- Power Save Mode -------------------------------------------------

    pub(super) fn background_features(&self) -> BackgroundFeatures {
        BackgroundFeatures::of(&self.settings)
    }

    pub(super) fn set_power_save_mode(&mut self, on: bool) {
        if self.settings.power_save_mode == on {
            return;
        }
        self.settings.power_save_mode = on;
        let _ = self.settings.save();
        self.bg.analysis.cancel();
        self.bg.intentions_after_analysis = None;
        for t in &mut self.tabs {
            // Diagnostics fall back to syntax errors; turning the mode off re-analyses.
            // Quick fixes go too: nothing recomputes them while the mode is
            // on, and their ranges would not follow later edits.
            t.state.semantic_version = None;
            t.state.quick_fixes.clear();
            t.state.extra_diagnostics.clear();
            t.state.inlay_hints.clear();
            t.state.usage_highlights.clear();
            t.state.usage_highlight_caret = None;
        }
        self.set_status(if on { "Power Save Mode is on: background code analysis, completion popups while typing and semantic highlighting are off" } else { "Power Save Mode is off" });
    }

    // ----- project index ---------------------------------------------------

    /// (Re)builds the project index in the background ("Indexing" in the
    /// status bar); a build already running for this project is kept.
    pub(super) fn start_indexing(&mut self) {
        let Some(p) = &self.project else { return };
        if self.bg.index.as_ref().is_some_and(|j| j.root == p.root && !j.handle.is_cancelled()) {
            return;
        }
        let (root, analysis) = (p.root.clone(), p.analysis.clone());
        let db = Arc::downgrade(&analysis);
        let scan_root = root.clone();
        let handle = TaskManager::global().task("Indexing").exclusive(INDEX_TASK).spawn(move |progress| {
            progress.set_text("Indexing project files");
            let symbols = crate::search_ui::scan_symbols_with_progress(&scan_root, progress);
            progress.check()?;
            progress.set_indeterminate();
            progress.set_details("Resolving module names…");
            let modules = module_symbols(&analysis, &symbols, progress)?;
            Ok((Arc::new(symbols), modules))
        });
        self.bg.index = Some(IndexJob { root, db, handle });
    }

    /// Rebuilds the project index from scratch (Invalidate Caches).
    pub(super) fn reindex(&mut self) {
        if let Some(job) = self.bg.index.take() {
            job.handle.cancel();
        }
        self.start_indexing();
    }

    /// Folders marked *Excluded* in the Project view: project-wide searches skip them.
    pub(super) fn excluded_dirs(&self) -> Vec<PathBuf> {
        self.project.as_ref().map(|p| p.tree.excluded.iter().cloned().collect()).unwrap_or_default()
    }

    /// Symbols of modified open editors replace their files' indexed ones:
    /// Go to Symbol finds unsaved functions too (the index reads the disk).
    pub(super) fn overlay_editor_symbols(&mut self) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let modified: Vec<(PathBuf, String)> = self
            .tabs
            .iter()
            .filter(|t| t.state.doc.is_modified())
            .filter_map(|t| t.state.path.as_ref().filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py") && p.starts_with(&root)).map(|p| (p.clone(), t.state.doc.text())))
            .collect();
        if modified.is_empty() {
            return;
        }
        let symbols = Arc::make_mut(&mut self.everywhere.symbols);
        for (path, text) in &modified {
            symbols.retain(|(_, _, sp, _)| sp != path);
            symbols.extend(crate::search_ui::symbols_in_text(path, text));
        }
    }

    /// Picks up a finished index; true when the symbols changed.
    fn poll_index(&mut self) -> bool {
        let mut updated = false;
        if let Some(result) = self.bg.index.as_mut().and_then(|j| j.handle.try_result()) {
            let job = self.bg.index.take().expect("polled job");
            match result {
                Ok((symbols, modules)) if self.project.as_ref().is_some_and(|p| p.root == job.root) => {
                    log::info!("project index: {} symbols in {} ms", symbols.len(), job.handle.elapsed().as_millis());
                    self.everywhere.set_symbols(symbols, wall_clock_secs());
                    self.overlay_editor_symbols();
                    self.bg.project_symbols = Arc::new(modules);
                    self.bg.symbols_db = job.db;
                    updated = true;
                }
                Ok(_) | Err(TaskError::Cancelled) => {}
                Err(TaskError::Failed(e)) => self.set_status(format!("Indexing failed: {e}")),
            }
        }
        if let Some(result) = self.bg.remap.as_mut().and_then(|j| j.handle.try_result()) {
            let job = self.bg.remap.take().expect("polled job");
            if let Ok(modules) = result {
                self.bg.project_symbols = Arc::new(modules);
                self.bg.symbols_db = job.db;
            }
        }
        // Another analysis database (interpreter or source roots changed):
        // module names may differ, recompute them from the index.
        let Some(analysis) = self.project.as_ref().map(|p| p.analysis.clone()) else { return updated };
        let current = Arc::downgrade(&analysis);
        if self.bg.index.is_none() && self.bg.remap.is_none() && !self.everywhere.symbols.is_empty() && !Weak::ptr_eq(&self.bg.symbols_db, &current) {
            let symbols = self.everywhere.symbols.clone();
            let handle = TaskManager::global().task("Updating symbol index").hidden().spawn(move |progress| Ok(module_symbols(&analysis, &symbols, progress)?));
            self.bg.remap = Some(RemapJob { db: current, handle });
        }
        updated
    }

    /// Stops the work that belongs to the open project (closing it).
    pub(super) fn cancel_project_tasks(&mut self) {
        for job in [self.bg.index.take().map(|j| j.handle.token().clone()), self.bg.remap.take().map(|j| j.handle.token().clone()), self.bg.usages.take().map(|j| j.handle.token().clone()), self.bg.rename.take().map(|j| j.handle.token().clone())].into_iter().flatten() {
            job.cancel();
        }
        self.bg.analysis.cancel();
        for (_, lf) in self.bg.large_files.drain() {
            if let Some(h) = lf.load {
                h.cancel();
            }
        }
        for (_, r) in self.bg.reloads.drain() {
            r.handle.cancel();
        }
        self.bg.intentions_after_analysis = None;
        self.bg.problems.clear();
        self.bg.project_symbols = Arc::default();
        self.bg.symbols_db = Weak::new();
        self.everywhere.set_symbols(Arc::default(), -1000.0);
    }

    // ----- Find Usages / Rename --------------------------------------------

    /// Starts a usage search for the symbol at the caret of tab `i`; the
    /// project's files are listed (and searched in parallel) on the task's
    /// thread, local symbols skip that.
    fn spawn_usage_search(&mut self, i: usize, name: String, purpose: UsagesPurpose) -> bool {
        let Some((analysis, file)) = self.analysis_file(i) else { return false };
        let caret = self.tabs[i].state.primary().head();
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let excluded = self.excluded_dirs();
        let title = format!("Finding usages of '{}'", crate::progress_ui::ellipsize(&name, 40));
        let handle = TaskManager::global().task(title).exclusive(USAGES_TASK).spawn(move |progress| {
            progress.set_text("Searching for usages");
            let files = if usages::searches_project(&analysis, &file, caret) { rustpy_search::project_files_with_progress(&root, &excluded, progress) } else { Vec::new() };
            Ok(usages::find_usages_with_progress(&analysis, &file, caret, &files, progress)?)
        });
        self.bg.usages = Some(UsagesJob { name, purpose, handle });
        true
    }

    /// Alt+F7: Find Usages into the Find tool window (searched in the background).
    pub(super) fn find_usages(&mut self) {
        self.sync_open_tabs_now();
        let Some(i) = self.active else { return };
        let caret = self.tabs[i].state.primary().head();
        let name = self.tabs[i].state.doc.word_range_at(caret).map(|r| self.tabs[i].state.doc.slice(r)).unwrap_or_default();
        if self.spawn_usage_search(i, name.clone(), UsagesPurpose::List) {
            self.set_status(format!("Finding usages of '{name}'…"));
        }
    }

    /// Shift+F6: renames in place (multi-caret editing of every occurrence)
    /// when all usages are in this file, else opens the Rename dialog. The
    /// usages of a local symbol are found at once; a symbol other files can
    /// use is searched for in the background first.
    pub(super) fn rename_at_caret(&mut self) {
        self.sync_open_tabs_now();
        let Some(i) = self.active else { return };
        let caret = self.tabs[i].state.primary().head();
        let Some(name) = self.tabs[i].state.doc.word_range_at(caret).map(|r| self.tabs[i].state.doc.slice(r)) else {
            self.set_status("Place the caret on a symbol to rename");
            return;
        };
        // Symbols that cannot be renamed go to the dialog, which explains why.
        let target = if self.settings.refactoring.rename_in_place { self.analysis_file(i).filter(|(a, f)| usages::check_rename_at(a, f, caret).is_ok()) } else { None };
        let Some((analysis, file)) = target else {
            self.dialog = Dialog::Rename { name, error: None };
            return;
        };
        if usages::searches_project(&analysis, &file, caret) {
            let purpose = UsagesPurpose::RenameChoice { tab: self.tabs[i].view.id, version: self.tabs[i].state.doc.version(), caret };
            if self.spawn_usage_search(i, name.clone(), purpose) {
                self.set_status(format!("Finding usages of '{name}'…"));
            }
            return;
        }
        let all = usages::find_usages(&analysis, &file, caret, &[]);
        match in_place_ranges(&all, &file.path, caret) {
            Some(ranges) => self.start_inplace_rename(i, name, ranges),
            None => self.dialog = Dialog::Rename { name, error: None },
        }
    }

    fn start_inplace_rename(&mut self, i: usize, name: String, ranges: Vec<TextRange>) {
        let tab = &mut self.tabs[i];
        let carets: Vec<crate::editor::Caret> = ranges.iter().map(|r| crate::editor::Caret::new(r.start(), r.end())).collect();
        tab.state.set_carets(carets);
        tab.state.last_op = crate::editor::state::LastOp::Other;
        self.inplace_rename = Some((tab.view.id, name.clone()));
        self.set_status(format!("Rename in place: type the new name for `{name}` ({} occurrence(s)), Enter or Esc to finish", ranges.len()));
    }

    fn poll_usages(&mut self) {
        let Some(result) = self.bg.usages.as_mut().and_then(|j| j.handle.try_result()) else { return };
        let job = self.bg.usages.take().expect("polled job");
        let name = job.name;
        let found = match result {
            Ok(found) => found,
            Err(TaskError::Cancelled) => {
                self.set_status(format!("Search for usages of '{name}' cancelled"));
                return;
            }
            Err(TaskError::Failed(e)) => {
                self.set_status(format!("Find Usages failed: {e}"));
                return;
            }
        };
        match job.purpose {
            UsagesPurpose::List => {
                if found.is_empty() {
                    self.set_status(format!("No usages found for '{name}'"));
                    return;
                }
                self.set_status(format!("{} usage(s) of '{name}'", found.len()));
                self.usages_title = format!("Usages of '{name}' ({})", found.len());
                self.usages = found;
                self.bottom = Some(BottomTool::Find);
            }
            UsagesPurpose::RenameChoice { tab, version, caret } => {
                // Only if the editor is where it was: the user may have moved on.
                let Some(i) = self.active.filter(|&i| self.tabs.get(i).is_some_and(|t| t.view.id == tab && t.state.doc.version() == version && t.state.primary().head() == caret)) else {
                    self.set_status(format!("Rename of '{name}' cancelled: the editor changed"));
                    return;
                };
                let path = self.tabs[i].state.path.clone().unwrap_or_default();
                match in_place_ranges(&found, &path, caret) {
                    Some(ranges) => self.start_inplace_rename(i, name, ranges),
                    None => {
                        self.status = None;
                        self.dialog = Dialog::Rename { name, error: None };
                    }
                }
            }
        }
    }

    /// The Rename dialog's Refactor button: checks the new name, then
    /// searches for usages in the background; the edits are applied when
    /// the search ends (`poll_rename`). `Err` is shown in the dialog.
    pub(super) fn start_rename(&mut self, new_name: &str) -> Result<(), String> {
        self.sync_open_tabs_now();
        let Some(i) = self.active else { return Err("No editor".into()) };
        let Some((analysis, file)) = self.analysis_file(i) else { return Err("No analysis".into()) };
        let caret = self.tabs[i].state.primary().head();
        if !new_name.chars().next().is_some_and(rustpy_core::is_ident_start) || !new_name.chars().all(rustpy_core::is_ident_continue) {
            return Err(format!("'{new_name}' is not a valid Python identifier"));
        }
        let old_name = usages::symbol_at(&analysis, &file, caret).map(|s| s.name().to_string()).ok_or("Cannot find a symbol to rename")?;
        usages::check_rename_at(&analysis, &file, caret)?;
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let excluded = self.excluded_dirs();
        let versions: Vec<(PathBuf, u64)> = self.tabs.iter().filter_map(|t| t.state.path.clone().map(|p| (p, t.state.doc.version()))).collect();
        let (db, name) = (analysis.clone(), new_name.to_string());
        let title = format!("Renaming '{}' to '{}'", crate::progress_ui::ellipsize(&old_name, 30), crate::progress_ui::ellipsize(new_name, 30));
        let handle = TaskManager::global().task(title).exclusive(RENAME_TASK).spawn(move |progress| {
            progress.set_text("Searching for usages");
            let files = if usages::searches_project(&db, &file, caret) { rustpy_search::project_files_with_progress(&root, &excluded, progress) } else { Vec::new() };
            progress.check()?;
            let edits = usages::rename_with_progress(&db, &file, caret, &name, &files, progress);
            progress.check()?;
            Ok(edits)
        });
        self.set_status(format!("Renaming '{old_name}' to '{new_name}'…"));
        self.bg.rename = Some(RenameJob { old_name, new_name: new_name.to_string(), versions, analysis, handle });
        Ok(())
    }

    fn poll_rename(&mut self) {
        let Some(result) = self.bg.rename.as_mut().and_then(|j| j.handle.try_result()) else { return };
        let job = self.bg.rename.take().expect("polled job");
        let reopen = |app: &mut Self, error: String| {
            if matches!(app.dialog, Dialog::None) {
                app.dialog = Dialog::Rename { name: job.new_name.clone(), error: Some(error) };
            } else {
                app.set_status(format!("Rename failed: {error}"));
            }
        };
        let by_file = match result {
            Ok(Ok(by_file)) => by_file,
            Ok(Err(e)) | Err(TaskError::Failed(e)) => return reopen(self, e),
            Err(TaskError::Cancelled) => return self.set_status(format!("Rename of '{}' cancelled", job.old_name)),
        };
        // An editor with edits that changed meanwhile, or opened meanwhile
        // (its edits were computed from the disk text): nothing is renamed.
        let changed = by_file.iter().find(|(path, _)| self.tab_of(path).is_some_and(|t| job.versions.iter().find(|(p, _)| p == path).is_none_or(|(_, v)| *v != self.tabs[t].state.doc.version())));
        if let Some((path, _)) = changed {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return reopen(self, format!("{name} changed while searching for usages; nothing was renamed. Try again."));
        }
        match self.apply_rename_result(&job.analysis, &job.old_name, by_file) {
            Ok(n) => {
                self.set_status(format!("Renamed {n} occurrence(s) to '{}'", job.new_name));
                self.focus_editor = true;
            }
            Err(e) => reopen(self, e),
        }
    }

    // ----- Git -------------------------------------------------------------

    /// The running background Git operation ("Pulling…"), if any: one runs
    /// at a time, and the Git tool window and the Branches popup wait for it.
    pub(super) fn git_busy(&self) -> Option<&'static str> {
        self.bg.git.first().map(|j| j.op.running_text())
    }

    /// `git push` (setting the upstream on a first push), `fetch` or `pull`
    /// as a cancellable background task; cancelling kills the process. One
    /// Git operation runs at a time per repository: two would race for its
    /// lock files (`index.lock`, "cannot lock ref"), and a pull rewrites the
    /// working tree other operations read.
    pub(super) fn git_in_background(&mut self, op: GitOp) {
        let Some((git_root, push_args)) = self.project.as_ref().and_then(|p| p.git.as_ref().map(|g| (g.root().to_path_buf(), g.push_args()))) else {
            self.set_status("Not a Git repository");
            return;
        };
        if let Some(running) = self.bg.git.iter().find(|j| j.root == git_root).map(|j| j.op) {
            self.set_status(git_refusal(op, running));
            return;
        }
        if op == GitOp::Pull {
            if let Some(p) = &self.project {
                if let Some(g) = &p.git {
                    crate::git_panel::snapshot_working_tree(g, &p.root, "Before update", false);
                }
            }
        }
        let args: Vec<String> = match op {
            GitOp::Push => push_args,
            GitOp::Fetch => ["fetch", "--all", "--prune"].map(String::from).to_vec(),
            GitOp::Pull => ["pull", "--ff-only"].map(String::from).to_vec(),
        };
        let root = git_root.clone();
        let handle = TaskManager::global().task(op.title()).spawn(move |progress| {
            progress.set_text(format!("git {}", args.join(" ")));
            rustpy_vcs::GitRepo::run_git_cancellable(&git_root, &args, progress.token())
        });
        self.bg.git.push(GitJob { op, root, handle });
        self.set_status(op.running_text());
    }

    fn poll_git(&mut self) {
        let mut done = Vec::new();
        self.bg.git.retain_mut(|j| match j.handle.try_result() {
            Some(r) => {
                done.push((j.op, r));
                false
            }
            None => true,
        });
        for (op, result) in done {
            self.set_status(op.message(&result));
            if op == GitOp::Pull {
                self.reload_changed_files();
                self.reload_analysis_from_disk();
            }
            if let Some(p) = &mut self.project {
                p.git_refreshed = -100.0;
            }
        }
    }

    // ----- large-file mode -------------------------------------------------

    /// Opening a file larger than [`LARGE_FILE_GATE_BYTES`]: instead of
    /// loading it, a tab shows a banner offering large-file mode. Returns
    /// false for smaller files and binary files (the hex view reads only the
    /// part it shows).
    pub(super) fn open_large_file(&mut self, path: &Path) -> bool {
        if std::fs::metadata(path).map_or(true, |m| !m.is_file() || m.len() <= LARGE_FILE_GATE_BYTES) {
            return false;
        }
        let Some((head, size)) = read_head(path, 8192) else { return false };
        let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
        if size <= LARGE_FILE_GATE_BYTES || (head.contains(&0) && !matches!(ext.as_str(), "py" | "txt" | "md")) {
            return false;
        }
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Some(i) = self.tab_of(&path) {
            self.active = Some(i);
            self.focus_editor = true;
            return true;
        }
        // A read-only placeholder: nothing is analysed, and Save never writes it.
        let mut state = EditorState::new(Document::new(""), Some(path.clone()));
        state.doc.set_read_only(true);
        self.push_tab(state);
        self.bg.large_files.insert(path, LargeFile { size, load: None });
        true
    }

    /// The banner of a large-file tab not loaded yet; true when tab `i` is one.
    pub(super) fn large_file_banner(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        let Some(path) = self.tabs.get(i).and_then(|t| t.state.path.clone()) else { return false };
        let Some(lf) = self.bg.large_files.get(&path) else { return false };
        let (size, loading) = (lf.size, lf.load.as_ref().map(|h| h.progress().2));
        let theme = self.theme.clone();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (mut open, mut cancel, mut close) = (false, false, false);
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0.0, rgb(self.scheme.editor.background));
        egui::Frame::new().fill(theme.panel_bg).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(format!("⚠ {name} is {}", format_size(size))).strong().color(theme.warning));
            ui.add_space(4.0);
            ui.label(egui::RichText::new(large_file_explanation(size)).color(theme.text));
            ui.add_space(6.0);
            ui.horizontal(|ui| match loading {
                Some(fraction) => {
                    ui.add(egui::Spinner::new().size(14.0));
                    let pct = fraction.map(|f| format!(" {:.0}%", f * 100.0)).unwrap_or_default();
                    ui.label(egui::RichText::new(format!("Loading…{pct}")).color(theme.text_dim));
                    cancel = ui.button("Cancel").clicked();
                }
                None => {
                    open = ui.button("Open in Large-File Mode").clicked();
                    close = ui.button("Close Tab").clicked();
                }
            });
        });
        if open {
            self.load_large_file(&path, size);
        }
        if cancel {
            if let Some(h) = self.bg.large_files.get_mut(&path).and_then(|lf| lf.load.take()) {
                h.cancel();
            }
        }
        if close {
            self.close_tab(i);
        }
        true
    }

    fn load_large_file(&mut self, path: &Path, size: u64) {
        let file = path.to_path_buf();
        let title = format!("Loading {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let handle = TaskManager::global().task(title).spawn(move |progress| {
            progress.set_text(format!("Reading {}", format_size(size)));
            let bytes = read_with_progress(&file, size, progress)?;
            progress.set_indeterminate();
            progress.set_details("Decoding…");
            Ok(Document::from_bytes(&bytes))
        });
        if let Some(lf) = self.bg.large_files.get_mut(path) {
            lf.load = Some(handle);
        }
    }

    fn poll_large_files(&mut self) {
        if self.bg.large_files.is_empty() {
            return;
        }
        // Tabs closed meanwhile: forget them (and stop their loads).
        let tabs: std::collections::HashSet<PathBuf> = self.tabs.iter().filter_map(|t| t.state.path.clone()).collect();
        self.bg.large_files.retain(|p, lf| {
            let keep = tabs.contains(p);
            if let (false, Some(h)) = (keep, &lf.load) {
                h.cancel();
            }
            keep
        });
        let mut loaded = Vec::new();
        for (path, lf) in &mut self.bg.large_files {
            if let Some(result) = lf.load.as_mut().and_then(|h| h.try_result()) {
                lf.load = None;
                loaded.push((path.clone(), lf.size, result));
            }
        }
        for (path, size, result) in loaded {
            match result {
                Ok(doc) => {
                    self.bg.large_files.remove(&path);
                    let Some(i) = self.tab_of(&path) else { continue };
                    let mut state = EditorState::new(doc, Some(path.clone()));
                    let read_only = size > READ_ONLY_FILE_BYTES;
                    state.doc.set_read_only(read_only);
                    self.tabs[i].state = state;
                    // Later changes on disk are told apart from this version.
                    self.record_mtime(&path);
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.set_status(format!("{name} ({}) opened in large-file mode{}", format_size(size), if read_only { ", read-only" } else { "" }));
                }
                Err(TaskError::Cancelled) => {}
                Err(TaskError::Failed(e)) => self.set_status(format!("Cannot open {}: {e}", path.display())),
            }
        }
    }

    /// Whether tab `i` shows a large-file placeholder (the banner; nothing loaded).
    pub(super) fn is_large_file_placeholder(&self, i: usize) -> bool {
        self.tabs.get(i).and_then(|t| t.state.path.as_ref()).is_some_and(|p| self.bg.large_files.contains_key(p))
    }

    /// Reloading tab `i` after its file changed on disk, when the tab is in
    /// large-file mode: true then (false for other tabs, which the callers
    /// reload themselves). The UI thread never reads or decodes such a file.
    /// A placeholder has nothing loaded to reload (opening it reads the
    /// current file). A loaded file is read by a background task and swapped
    /// in when it ends, unless the editor changed meanwhile; with unsaved
    /// changes, `if_modified` decides.
    pub(super) fn reload_large_file(&mut self, i: usize, if_modified: IfModified) -> bool {
        let Some(path) = self.tabs.get(i).and_then(|t| t.state.path.clone()) else { return false };
        if self.bg.large_files.contains_key(&path) {
            return true;
        }
        let Ok(meta) = std::fs::metadata(&path) else { return false };
        let doc = &self.tabs[i].state.doc;
        if meta.len().max(u64::from(u32::from(doc.len()))) <= LARGE_FILE_GATE_BYTES {
            return false;
        }
        if doc.is_modified() {
            match if_modified {
                IfModified::Keep => return true,
                IfModified::Ask => {
                    if matches!(self.dialog, Dialog::None) {
                        self.dialog = Dialog::ExternalChange(path);
                    } else if !self.external_changes.contains(&path) {
                        self.external_changes.push(path);
                    }
                    return true;
                }
                IfModified::Discard => {}
            }
        } else if if_modified != IfModified::Discard && meta.modified().ok().is_some_and(|m| self.disk_mtimes.get(&path) == Some(&m)) {
            // Unchanged since it was loaded.
            return true;
        }
        let version = doc.version();
        let file = path.clone();
        let title = format!("Reloading {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let handle = TaskManager::global().task(title).spawn(move |progress| {
            let size = std::fs::metadata(&file)?.len();
            progress.set_text(format!("Reading {}", format_size(size)));
            let bytes = read_with_progress(&file, size, progress)?;
            progress.set_indeterminate();
            progress.set_details("Decoding…");
            Ok(Document::from_bytes(&bytes))
        });
        // The file changed again: the newer read replaces the older one.
        if let Some(old) = self.bg.reloads.insert(path, Reload { version, handle }) {
            old.handle.cancel();
        }
        true
    }

    /// Swaps in the large files reloaded in the background.
    fn poll_reloads(&mut self) {
        if self.bg.reloads.is_empty() {
            return;
        }
        let tabs: std::collections::HashSet<PathBuf> = self.tabs.iter().filter_map(|t| t.state.path.clone()).collect();
        let mut done = Vec::new();
        self.bg.reloads.retain(|path, r| {
            if !tabs.contains(path) {
                // The tab was closed.
                r.handle.cancel();
                return false;
            }
            match r.handle.try_result() {
                Some(result) => {
                    done.push((path.clone(), r.version, result));
                    false
                }
                None => true,
            }
        });
        for (path, version, result) in done {
            let Some(i) = self.tab_of(&path) else { continue };
            match result {
                Ok(doc) if self.tabs[i].state.doc.version() == version => {
                    self.tabs[i].state.reload_from_document(doc);
                    self.record_mtime(&path);
                    self.set_status(format!("Reloaded {} (changed on disk)", path.display()));
                }
                // Edited while it was read: the editor's text and the disk differ, ask.
                Ok(_) => {
                    if matches!(self.dialog, Dialog::None) {
                        self.dialog = Dialog::ExternalChange(path);
                    } else if !self.external_changes.contains(&path) {
                        self.external_changes.push(path);
                    }
                }
                Err(TaskError::Cancelled) => {}
                Err(TaskError::Failed(e)) => self.set_status(format!("Cannot reload {}: {e}", path.display())),
            }
        }
    }
}

/// Why `op` does not start while `running` runs in the same repository.
fn git_refusal(op: GitOp, running: GitOp) -> String {
    if op == running {
        format!("{} is already running", op.title())
    } else {
        format!("{} is running: wait for it to finish before {}", running.title(), op.running_text().trim_end_matches('…').to_lowercase())
    }
}

/// What large-file mode means for a file of `size` bytes.
pub(super) fn large_file_explanation(size: u64) -> String {
    let limit = format_size(LARGE_FILE_GATE_BYTES);
    let base = format!("Files larger than {limit} are not opened automatically. In large-file mode syntax highlighting, folding and code insight are off");
    if size > READ_ONLY_FILE_BYTES {
        format!("{base}, and files larger than {} are read-only.", format_size(READ_ONLY_FILE_BYTES))
    } else {
        format!("{base}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_save_mode_turns_background_features_off() {
        let mut s = Settings::default();
        s.completion.show_as_you_type = true;
        s.semantic_highlighting = true;
        s.editor.highlight_usages_on_caret_move = true;
        assert_eq!(BackgroundFeatures::of(&s), BackgroundFeatures { code_analysis: true, completion_popup: true, semantic_highlighting: true, usage_highlighting: true });
        // Each feature still follows its own setting.
        s.semantic_highlighting = false;
        s.completion.show_as_you_type = false;
        let f = BackgroundFeatures::of(&s);
        assert!(f.code_analysis && f.usage_highlighting && !f.semantic_highlighting && !f.completion_popup);
        // Power Save Mode wins over every setting.
        s.semantic_highlighting = true;
        s.completion.show_as_you_type = true;
        s.power_save_mode = true;
        assert_eq!(BackgroundFeatures::of(&s), BackgroundFeatures { code_analysis: false, completion_popup: false, semantic_highlighting: false, usage_highlighting: false });
    }

    #[test]
    fn git_messages_name_the_outcome() {
        let ok = |s: &str| -> TaskResult<String> { Ok(s.to_string()) };
        assert_eq!(GitOp::Push.message(&ok("To origin\n   abc..def  main -> main\n")), "Pushed: abc..def  main -> main");
        assert_eq!(GitOp::Push.message(&ok("")), "Pushed: done");
        assert_eq!(GitOp::Fetch.message(&ok("")), "Fetched");
        assert_eq!(GitOp::Pull.message(&ok("Updating 1..2\nFast-forward\n")), "Pulled: Fast-forward");
        assert_eq!(GitOp::Pull.message(&Err(TaskError::Cancelled)), "Pull cancelled");
        let auth = Err(TaskError::Failed("git push failed:\nfatal: could not read Username for 'https://x': terminal prompts disabled\n".into()));
        assert!(GitOp::Push.message(&auth).starts_with("Push failed: authentication required"), "{}", GitOp::Push.message(&auth));
        assert_eq!(GitOp::Fetch.message(&Err(TaskError::Failed("git fetch failed:\nfatal: no remote\n".into()))), "Fetch failed: fatal: no remote");
    }

    #[test]
    fn git_operations_wait_for_the_running_one() {
        assert_eq!(git_refusal(GitOp::Push, GitOp::Push), "Push is already running");
        assert_eq!(git_refusal(GitOp::Pull, GitOp::Fetch), "Fetch is running: wait for it to finish before pulling");
        assert_eq!(git_refusal(GitOp::Fetch, GitOp::Pull), "Pull is running: wait for it to finish before fetching");
    }

    #[test]
    fn in_place_rename_needs_every_usage_in_the_file() {
        let usage = |path: &str, start: u32| Usage { path: PathBuf::from(path), range: TextRange::new(TextSize::new(start), TextSize::new(start + 3)), line: 0, line_text: String::new(), is_write: false, is_definition: false };
        let here = [usage("/p/a.py", 0), usage("/p/a.py", 10), usage("/p/a.py", 20)];
        // The occurrence under the caret becomes the primary caret.
        let ranges = in_place_ranges(&here, Path::new("/p/a.py"), TextSize::new(11)).unwrap();
        assert_eq!(ranges.iter().map(|r| u32::from(r.start())).collect::<Vec<_>>(), vec![10, 0, 20]);
        let elsewhere = [usage("/p/a.py", 0), usage("/p/b.py", 4)];
        assert_eq!(in_place_ranges(&elsewhere, Path::new("/p/a.py"), TextSize::new(0)), None);
        assert_eq!(in_place_ranges(&[], Path::new("/p/a.py"), TextSize::new(0)), None);
    }

    #[test]
    fn heads_sizes_and_explanations() {
        let dir = std::env::temp_dir().join(format!("rustpy-bg-heads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("big.bin");
        std::fs::write(&p, vec![7u8; 10_000]).unwrap();
        let (head, size) = read_head(&p, 4096).unwrap();
        assert_eq!((head.len(), size), (4096, 10_000));
        let (all, _) = read_head(&p, 1 << 20).unwrap();
        assert_eq!(all.len(), 10_000);
        assert!(read_head(&dir.join("missing"), 10).is_none());
        assert_eq!(format_size(35 * 1024 * 1024 + 200 * 1024), "35.2 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
        assert!(!large_file_explanation(30 << 20).contains("read-only"));
        assert!(large_file_explanation(200 << 20).contains("read-only"));
        // A cancelled read stops.
        let progress = ProgressReporter::new();
        assert_eq!(read_with_progress(&p, size, &progress).unwrap().len(), 10_000);
        assert_eq!(progress.progress().2, Some(1.0));
        progress.token().cancel();
        assert_eq!(read_with_progress(&p, size, &progress), Err(TaskError::Cancelled));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn module_symbols_follow_the_database() {
        let db = Analysis::for_project(Path::new("/proj"));
        let symbols: Vec<Symbol> = vec![("Foo".into(), String::new(), PathBuf::from("/proj/pkg/mod.py"), 0), ("bar".into(), "()".into(), PathBuf::from("/proj/pkg/__init__.py"), 3), ("out".into(), String::new(), PathBuf::from("/elsewhere/x.py"), 0)];
        let progress = ProgressReporter::new();
        assert_eq!(module_symbols(&db, &symbols, &progress).unwrap(), vec![("Foo".to_string(), "pkg.mod".to_string()), ("bar".to_string(), "pkg".to_string())]);
        progress.token().cancel();
        assert!(module_symbols(&db, &symbols, &progress).is_err());
    }
}
