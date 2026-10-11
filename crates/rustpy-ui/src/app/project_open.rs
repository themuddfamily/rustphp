//! Opening projects safely: trust is IDE-level only (Trust Project, Trusted
//! Locations), File › Open / Recent Projects / Get from VCS / a dropped folder
//! ask "This Window / New Window" while a project is open, and unsaved editors
//! are saved before the project changes (edits that cannot be saved are only
//! dropped after an explicit "Discard").

use super::*;
use rustpy_settings::OpenProjectIn;

/// A question asked before a project opens.
pub(super) struct OpenProjectState {
    pub root: PathBuf,
    /// Modified editors that could not be saved: asks whether to discard them.
    pub unsaved: Vec<String>,
    /// "Remember my decision" for the This Window / New Window question.
    pub remember: bool,
}

/// What a request to open `target` does.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OpenDecision {
    /// No project is open, or the user chose this window.
    OpenHere,
    AlreadyOpen,
    NewWindow,
    Ask,
}

pub(super) fn decide_open(
    current: Option<&Path>,
    target: &Path,
    pref: OpenProjectIn,
) -> OpenDecision {
    match current {
        None => OpenDecision::OpenHere,
        Some(c) if c == target => OpenDecision::AlreadyOpen,
        Some(_) => match pref {
            OpenProjectIn::Ask => OpenDecision::Ask,
            OpenProjectIn::CurrentWindow => OpenDecision::OpenHere,
            OpenProjectIn::NewWindow => OpenDecision::NewWindow,
        },
    }
}

/// Starts another RustPy process on `root` (settings are merged safely between
/// processes, see `rustpy_settings::persist`). `--new-window` keeps it from
/// handing the folder back to this IDE (the single-instance launcher).
pub(super) fn spawn_new_window(root: &Path) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut child = std::process::Command::new(exe)
        .arg("--new-window")
        .arg(root)
        .stdin(std::process::Stdio::null())
        .spawn()?;
    // Reap the child when it exits so it does not linger as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

impl IdeApp {
    /// File › Open, Recent Projects, Get from VCS and dropped folders: opens `root`
    /// here, in a new window, or asks, per Settings › System Settings.
    pub(super) fn request_open_project(&mut self, root: &Path) {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let current = self.project.as_ref().map(|p| p.root.clone());
        match decide_open(current.as_deref(), &root, self.settings.open_project_in()) {
            OpenDecision::OpenHere => self.open_project(&root),
            OpenDecision::AlreadyOpen => {
                self.set_status(format!("{} is already open", root.display()))
            }
            OpenDecision::NewWindow => self.open_in_new_window(&root),
            OpenDecision::Ask => {
                self.dialog = Dialog::OpenProject(Box::new(OpenProjectState {
                    root,
                    unsaved: Vec::new(),
                    remember: false,
                }))
            }
        }
    }

    pub(super) fn open_in_new_window(&mut self, root: &Path) {
        // The new process reads settings.json: write this window's state first.
        let _ = self.settings.save();
        self.save_workspace();
        match spawn_new_window(root) {
            Ok(()) => self.set_status(format!("Opening {} in a new window", root.display())),
            Err(e) => self.set_status(format!("Cannot start a new window: {e}")),
        }
    }

    /// Saves modified editors before the project changes (PyCharm saves on project
    /// close). Returns false, and asks whether to discard them, when some could not
    /// be saved (untitled scratch editors, write errors).
    pub(super) fn save_before_switching(&mut self, root: &Path) -> bool {
        if !self.tabs.iter().any(|t| t.has_unsaved_changes()) {
            return true;
        }
        self.save_all();
        let unsaved: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| t.has_unsaved_changes())
            .map(|t| {
                t.state
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| t.state.title())
            })
            .collect();
        if unsaved.is_empty() {
            return true;
        }
        self.dialog = Dialog::OpenProject(Box::new(OpenProjectState {
            root: root.to_path_buf(),
            unsaved,
            remember: false,
        }));
        false
    }

    pub(super) fn open_project_dialog(
        &mut self,
        ctx: &egui::Context,
        mut st: Box<OpenProjectState>,
    ) {
        #[derive(PartialEq)]
        enum Choice {
            ThisWindow,
            NewWindow,
            Discard,
            Cancel,
        }
        let theme = self.theme.clone();
        let mut open = true;
        let mut choice: Option<Choice> = None;
        let name = st
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| st.root.display().to_string());
        let title = if st.unsaved.is_empty() {
            "Open Project"
        } else {
            "Unsaved Changes"
        };
        egui::Window::new(title).collapsible(false).resizable(false).default_width(500.0).anchor(Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(ctx, |ui| {
            if st.unsaved.is_empty() {
                ui.label(format!("Open '{name}' in this window or in a new window?"));
                ui.label(egui::RichText::new(st.root.display().to_string()).color(theme.text_dim).small());
                ui.add_space(4.0);
                ui.checkbox(&mut st.remember, "Remember my decision (Settings › Appearance & Behavior › Appearance)");
                ui.horizontal(|ui| {
                    if ui.button("This Window").clicked() {
                        choice = Some(Choice::ThisWindow);
                    }
                    if ui.button("New Window").clicked() {
                        choice = Some(Choice::NewWindow);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(Choice::Cancel);
                    }
                });
            } else {
                ui.label(format!("These files have changes that could not be saved. Discard the changes and open '{name}'?"));
                for f in &st.unsaved {
                    ui.label(egui::RichText::new(format!("• {f}")).color(theme.warning));
                }
                ui.horizontal(|ui| {
                    if ui.button("Discard Changes and Open").clicked() {
                        choice = Some(Choice::Discard);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(Choice::Cancel);
                    }
                });
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                choice = Some(Choice::Cancel);
            }
        });
        if st.remember && matches!(choice, Some(Choice::ThisWindow | Choice::NewWindow)) {
            self.settings
                .set_open_project_in(if choice == Some(Choice::ThisWindow) {
                    OpenProjectIn::CurrentWindow
                } else {
                    OpenProjectIn::NewWindow
                });
            let _ = self.settings.save();
        }
        match choice {
            Some(Choice::ThisWindow) => self.open_project(&st.root),
            Some(Choice::NewWindow) => self.open_in_new_window(&st.root),
            Some(Choice::Discard) => {
                // Only the editors the user saw listed are dropped; open_project closes the rest.
                self.tabs.retain(|t| !t.has_unsaved_changes());
                self.active = None;
                self.open_project(&st.root);
            }
            Some(Choice::Cancel) => self.focus_editor = true,
            None if open => self.dialog = Dialog::OpenProject(st),
            None => self.focus_editor = true,
        }
    }

    /// File › Trust Project.
    pub(super) fn trust_current_project(&mut self) {
        if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
            self.trust_project_at(&root);
        }
    }

    /// Records `root` as trusted in the IDE settings. For the open project this
    /// leaves safe mode and rediscovers interpreters, now including its own venvs.
    pub(super) fn trust_project_at(&mut self, root: &Path) {
        if self.settings.trust_project(root) {
            let _ = self.settings.save();
        }
        if !self.project.as_ref().is_some_and(|p| p.root == root) {
            return;
        }
        let was_safe = self.safe_mode;
        self.safe_mode = false;
        // A Terminal held back in safe mode may start its shell now.
        self.terminal_panel.set_auto_shell(true);
        if was_safe {
            self.rediscover_interpreters();
        }
        self.save_workspace();
        self.set_status("Project trusted");
    }

    /// Writes an explicitly chosen interpreter to `workspace.json` (`save_workspace`
    /// keeps the recorded one in safe mode and while discovery runs).
    pub(super) fn record_interpreter_choice(&self, path: &Path) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let mut ws = Workspace::load(&root);
        if ws.interpreter.as_deref() == Some(path) {
            return;
        }
        ws.interpreter = Some(path.to_path_buf());
        if let Err(e) = ws.save(&root) {
            log::warn!("cannot save workspace: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_prompts_for_unsynced_notebook_after_save_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("current");
        std::fs::create_dir_all(&current).unwrap();
        let path = current.join("pending.ipynb");
        let original = rustpy_notebook::new_notebook().to_string();
        std::fs::write(&path, &original).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(&current);
        let mut app = IdeApp::new(settings, Some(current.clone()));
        assert!(app.tabs.is_empty());
        app.open_file(&path);
        assert_eq!(app.tabs.len(), 1);
        let doc_version = app.tabs[0].state.doc.version();
        let history = app.tabs[0].state.doc.current_history();
        let nb = app.tabs[0].notebook.as_mut().unwrap();
        nb.nb.cells[0].source = "print('pending unsynced cell')".into();
        nb.dirty = true;
        let synced = nb.synced_version;
        assert!(!app.tabs[0].state.doc.is_modified());
        let external = rustpy_notebook::new_notebook().to_string() + "\n";
        std::fs::write(&path, &external).unwrap();
        let next = dir.path().join("next");
        std::fs::create_dir_all(&next).unwrap();
        assert!(!app.save_before_switching(&next));
        let Dialog::OpenProject(st) = &app.dialog else {
            panic!("unsaved changes must prompt")
        };
        assert_eq!(st.root, next);
        assert_eq!(st.unsaved, vec![path.display().to_string()]);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].state.doc.text(), original);
        assert_eq!(app.tabs[0].state.doc.version(), doc_version);
        assert_eq!(app.tabs[0].state.doc.current_history(), history);
        let nb = app.tabs[0].notebook.as_ref().unwrap();
        assert!(nb.dirty);
        assert_eq!(nb.synced_version, synced);
        assert_eq!(nb.nb.cells[0].source, "print('pending unsynced cell')");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), external);
        assert_eq!(app.project.as_ref().unwrap().root, current);
    }

    #[test]
    fn open_decision_follows_the_setting() {
        let a = Path::new("/p/a");
        let b = Path::new("/p/b");
        assert_eq!(
            decide_open(None, a, OpenProjectIn::NewWindow),
            OpenDecision::OpenHere,
            "nothing open: open here"
        );
        assert_eq!(
            decide_open(Some(a), a, OpenProjectIn::Ask),
            OpenDecision::AlreadyOpen
        );
        assert_eq!(
            decide_open(Some(a), b, OpenProjectIn::Ask),
            OpenDecision::Ask
        );
        assert_eq!(
            decide_open(Some(a), b, OpenProjectIn::CurrentWindow),
            OpenDecision::OpenHere
        );
        assert_eq!(
            decide_open(Some(a), b, OpenProjectIn::NewWindow),
            OpenDecision::NewWindow
        );
    }
    #[test]
    fn startup_terminal_waits_for_selected_interpreter_and_honors_activation() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        let mut app = IdeApp::new(settings, Some(dir.path().to_path_buf()));
        let (tx, rx) = crossbeam_channel::unbounded();
        let interpreter = rustpy_project::Interpreter {
            path: dir.path().join("external/bin/python"),
            version: "3.12.1".into(),
            prefix: dir.path().join("external"),
            sys_path: vec![],
            is_venv: true,
            platform: "linux".into(),
            kind: "workspace".into(),
        };
        Workspace {
            interpreter: Some(interpreter.path.clone()),
            ..Default::default()
        }
        .save(dir.path())
        .unwrap();
        app.project.as_mut().unwrap().interpreter_rx = Some(rx);
        app.terminal_on_start = Some("echo ready".into());
        assert!(app.take_startup_terminal(5.0).is_none());
        assert_eq!(app.terminal_panel.tab_count(), 0);
        tx.send(vec![interpreter.clone()]).unwrap();
        app.poll_interpreters();
        let StartupTerminalDispatch { cwd, env, command } = app.take_startup_terminal(5.0).unwrap();
        assert_eq!(cwd, dir.path());
        assert_eq!(command, "echo ready");
        assert_eq!(
            env,
            crate::terminal_panel::terminal_env(true, Some(&interpreter))
        );
        assert!(app.take_startup_terminal(5.0).is_none());
        app.settings.terminal.activate_virtualenv = false;
        app.terminal_on_start = Some("echo no-activation".into());
        assert!(app.take_startup_terminal(5.0).unwrap().env.is_empty());
    }

    #[test]
    fn startup_terminal_cancels_on_session_change_and_finishes_disconnected_discovery() {
        let initial = tempfile::tempdir().unwrap();
        let mut app = IdeApp::new(Settings::default(), Some(initial.path().to_path_buf()));
        assert_eq!(app.project.as_ref().unwrap().root, initial.path());
        app.terminal_on_start = Some("old-project-command".into());
        assert!(app.take_startup_terminal(0.5).is_none());
        app.file_session = app.file_session.wrapping_add(1);
        assert!(app.take_startup_terminal(5.0).is_none());
        assert!(app.terminal_on_start.is_none());
        let dir = tempfile::tempdir().unwrap();
        app.open_project(dir.path());
        let (tx, rx) = crossbeam_channel::unbounded();
        app.project.as_mut().unwrap().interpreter_rx = Some(rx);
        drop(tx);
        app.poll_interpreters();
        assert!(!app.interpreter_discovery_pending());
        app.terminal_on_start = Some("cancel on project switch".into());
        let next = tempfile::tempdir().unwrap();
        app.open_project(next.path());
        assert!(app.terminal_on_start.is_none());
        app.terminal_on_start = Some("cancel on close".into());
        app.close_project();
        assert!(app.terminal_on_start.is_none());
    }

    #[test]
    fn startup_terminal_ignores_old_project_discovery_events() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut app = IdeApp::new(Settings::default(), Some(first.path().to_path_buf()));
        let (old_tx, old_rx) = crossbeam_channel::unbounded();
        app.project.as_mut().unwrap().interpreter_rx = Some(old_rx);
        app.terminal_on_start = Some("old command".into());
        assert!(app.take_startup_terminal(5.0).is_none());
        app.open_project(second.path());
        assert!(
            old_tx.send(Vec::new()).is_err(),
            "switch drops old discovery receiver"
        );
        let (_new_tx, new_rx) = crossbeam_channel::unbounded();
        app.project.as_mut().unwrap().interpreter_rx = Some(new_rx);
        app.poll_interpreters();
        assert!(
            app.interpreter_discovery_pending(),
            "old event cannot finish new discovery"
        );
        assert!(app.take_startup_terminal(5.0).is_none());
        assert_eq!(app.terminal_panel.tab_count(), 0);
    }
}
