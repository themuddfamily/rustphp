//! Project file index and background scans (roadmap §2.7 search scopes, §5
//! performance targets). Project-wide features see the files of the project
//! scope: the project directory and extra content roots, without the folders
//! marked Excluded. The list is built on a worker thread when the project
//! opens and again when files are created or deleted or folders are marked;
//! the Search Everywhere symbol scan and the TODO scan run on workers too.

use super::*;
use rustpy_search::{FileIndex, ProjectScope};

/// `(name, detail, path, line)` rows for Search Everywhere › Symbols.
pub(super) type SymbolList = Vec<(String, String, PathBuf, usize)>;
/// `(path, 0-based line, text)` rows for the TODO tool window.
pub(super) type TodoList = Vec<(PathBuf, usize, String)>;

#[derive(Default)]
pub(super) struct ProjectIndex {
    pub files: FileIndex,
    symbols_rx: Option<crossbeam_channel::Receiver<SymbolList>>,
    todos_rx: Option<crossbeam_channel::Receiver<TodoList>>,
    /// A file or folder was created, removed or renamed since the last rebuild.
    pub structure_changed: bool,
    /// `.rustpy/project.json` changed on disk (a pull, an edit): reload the structure.
    pub project_file_changed: bool,
}

impl ProjectIndex {
    /// Notes a file-system event; creations, deletions and renames change the file list.
    pub(super) fn note_fs_event(&mut self, kind: &notify::EventKind) {
        if matches!(kind, notify::EventKind::Create(_) | notify::EventKind::Remove(_) | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))) {
            self.structure_changed = true;
        }
    }

    /// Notes the paths of a file-system event; true when `.rustpy/project.json`
    /// is among them (the caller schedules the debounced refresh).
    pub(super) fn note_project_file(&mut self, paths: &[PathBuf]) -> bool {
        let hit = paths.iter().any(|p| p.file_name().is_some_and(|n| n == rustpy_settings::project::PROJECT_FILE) && p.parent().and_then(Path::file_name).is_some_and(|d| d == rustpy_settings::PROJECT_DIR_NAME));
        self.project_file_changed |= hit;
        hit
    }
}

impl IdeApp {
    /// What project-wide walks cover: the project directory and the extra content
    /// roots, without excluded folders (None without a project).
    pub(super) fn project_scope(&self) -> Option<ProjectScope> {
        let p = self.project.as_ref()?;
        Some(ProjectScope::new(&p.root).with_content_roots(p.tree.content_roots.iter().cloned()).with_excluded(p.tree.excluded.iter().cloned()))
    }

    /// The files of the project scope: the index when it is built, else a walk now.
    pub(super) fn scoped_project_files(&self) -> Vec<PathBuf> {
        let Some(scope) = self.project_scope() else { return Vec::new() };
        match self.project_index.files.files_for(&scope) {
            Some(files) => files.as_ref().clone(),
            None => rustpy_search::project_files_in(&scope),
        }
    }

    /// After a burst of file-system events (debounced): reloads a changed
    /// `project.json` and rebuilds the file index when files came or went.
    pub(super) fn after_fs_changes(&mut self) {
        if std::mem::take(&mut self.project_index.project_file_changed) {
            self.reload_project_structure();
        }
        if self.project_index.structure_changed {
            self.rebuild_file_index();
        }
    }

    /// Rebuilds the file index in the background (project opened, folders marked,
    /// files created or deleted); the symbol and TODO lists are rescanned on next use.
    pub(super) fn rebuild_file_index(&mut self) {
        self.project_index.structure_changed = false;
        match self.project_scope() {
            Some(scope) => self.project_index.files.rebuild(scope),
            None => self.project_index.files.clear(),
        }
        self.everywhere.symbols_scanned_at = -1000.0;
        self.todo_refreshed = -100.0;
    }

    /// The scope's files for a worker thread (the index, or a walk on that thread).
    fn files_for_worker(&self) -> Option<impl FnOnce() -> Vec<PathBuf> + Send + 'static> {
        let scope = self.project_scope()?;
        let index = self.project_index.files.clone();
        Some(move || index.files_for(&scope).map(|f| f.as_ref().clone()).unwrap_or_else(|| rustpy_search::project_files_in(&scope)))
    }

    /// Search Everywhere › Symbols: rescans the project's Python files on a worker
    /// thread when the list is older than 5 s (`now`: [`wall_clock_secs`]).
    pub(super) fn request_symbol_scan(&mut self, now: f64) {
        if self.project_index.symbols_rx.is_some() || now - self.everywhere.symbols_scanned_at <= 5.0 {
            return;
        }
        let Some(files) = self.files_for_worker() else { return };
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send(crate::search_ui::scan_symbols(&files()));
        });
        self.project_index.symbols_rx = Some(rx);
        self.everywhere.symbols_scanned_at = now;
    }

    /// TODO tool window: rescans on a worker thread at most every 15 s while it is shown.
    pub(super) fn request_todo_scan(&mut self, now: f64) {
        if self.project_index.todos_rx.is_some() || now - self.todo_refreshed <= 15.0 {
            return;
        }
        let Some(files) = self.files_for_worker() else { return };
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send(scan_todos(&files()));
        });
        self.project_index.todos_rx = Some(rx);
        self.todo_refreshed = now;
    }

    /// Open editors with unsaved changes contribute their current symbols
    /// (unsaved functions are found too) instead of the disk's.
    pub(super) fn overlay_unsaved_symbols(&mut self) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        for t in &self.tabs {
            let Some(path) = t.state.path.as_ref().filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py") && p.starts_with(&root)) else { continue };
            if t.state.doc.is_modified() {
                self.everywhere.symbols.retain(|(_, _, sp, _)| sp != path);
                self.everywhere.symbols.extend(crate::search_ui::symbols_in_text(path, &t.state.doc.text()));
            }
        }
    }

    /// Whether the TODO list is being rescanned.
    pub(super) fn todo_scan_running(&self) -> bool {
        self.project_index.todos_rx.is_some()
    }

    /// Per frame: hands finished scans to their views and gives the search popups
    /// the index and scope.
    pub(super) fn poll_project_index(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.project_index.symbols_rx {
            match rx.try_recv() {
                Ok(symbols) => {
                    self.everywhere.set_symbols(symbols);
                    self.project_index.symbols_rx = None;
                    self.overlay_unsaved_symbols();
                }
                Err(crossbeam_channel::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(crossbeam_channel::TryRecvError::Disconnected) => self.project_index.symbols_rx = None,
            }
        }
        if let Some(rx) = &self.project_index.todos_rx {
            match rx.try_recv() {
                Ok(items) => {
                    self.todo_items = items;
                    self.project_index.todos_rx = None;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(crossbeam_channel::TryRecvError::Disconnected) => self.project_index.todos_rx = None,
            }
        }
        let scope = self.project_scope();
        self.everywhere.set_index(self.project_index.files.clone(), scope.clone());
        self.find_in_files.set_project_scope(scope);
        if self.project_index.files.is_building() && (self.everywhere.visible || self.find_in_files.visible) {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }
}

/// Seconds since the Unix epoch: a clock that runs while the UI is idle
/// (frame counts do not).
pub(super) fn wall_clock_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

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

/// TODO / FIXME / XXX / HACK comments in the text files among `files`.
pub(super) fn scan_todos(files: &[PathBuf]) -> TodoList {
    let mut out = Vec::new();
    for path in files {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "py" | "pyi" | "md" | "txt" | "rst" | "toml" | "cfg" | "ini" | "yaml" | "yml" | "sh" | "js" | "ts" | "html" | "css") {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_scan_reads_only_the_given_files() {
        let dir = std::env::temp_dir().join(format!("rustpy-todo-scan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("vendor")).unwrap();
        std::fs::write(dir.join("a.py"), "x = 1  # TODO: fix\ns = 'TODO in a string'\n").unwrap();
        std::fs::write(dir.join("notes.md"), "FIXME later\n").unwrap();
        std::fs::write(dir.join("vendor/b.py"), "# TODO vendored\n").unwrap();
        let scope = ProjectScope::new(&dir).with_excluded([dir.join("vendor")]);
        let todos = scan_todos(&rustpy_search::project_files_in(&scope));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(todos, vec![(dir.join("a.py"), 0, "TODO: fix".to_string()), (dir.join("notes.md"), 0, "FIXME later".to_string())]);
    }

    #[test]
    fn creations_and_deletions_change_the_file_list() {
        use notify::event::{CreateKind, DataChange, ModifyKind, RemoveKind, RenameMode};
        let mut idx = ProjectIndex::default();
        idx.note_fs_event(&notify::EventKind::Modify(ModifyKind::Data(DataChange::Content)));
        assert!(!idx.structure_changed, "saving a file keeps the list");
        idx.note_fs_event(&notify::EventKind::Create(CreateKind::File));
        assert!(idx.structure_changed);
        for kind in [notify::EventKind::Remove(RemoveKind::Folder), notify::EventKind::Modify(ModifyKind::Name(RenameMode::Both))] {
            let mut idx = ProjectIndex::default();
            idx.note_fs_event(&kind);
            assert!(idx.structure_changed, "{kind:?}");
        }
    }

    #[test]
    fn project_file_changes_are_noticed() {
        let mut idx = ProjectIndex::default();
        assert!(!idx.note_project_file(&[PathBuf::from("/p/.rustpy/workspace.json"), PathBuf::from("/p/project.json")]));
        assert!(!idx.project_file_changed);
        assert!(idx.note_project_file(&[PathBuf::from("/p/.rustpy/project.json.tmp"), PathBuf::from("/p/.rustpy/project.json")]));
        assert!(idx.project_file_changed);
    }
}
