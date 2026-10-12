//! Staged local participant in a coordinated Quit. Durable cohort verification
//! belongs to the shell's commit callback, never to transport enqueueing.
use super::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuitGuard {
    pub nonce: String,
    pub state: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuitProgress {
    PendingProcesses {
        processes: Vec<String>,
    },
    PendingDocument {
        view_id: egui::Id,
        title: String,
        error: Option<String>,
    },
    Prepared {
        guard: QuitGuard,
    },
    Rejected {
        message: String,
    },
    Aborted,
    Committed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitAnswer {
    Continue,
    Save,
    Discard,
    Cancel,
}
pub(super) struct WindowQuit {
    transaction: String,
    processes: Vec<String>,
    consent: bool,
    discarded: HashMap<egui::Id, String>,
    guard: Option<QuitGuard>,
    error: Option<String>,
}
fn digest(bytes: &[u8]) -> String {
    rustpy_core::vfs::ContentRevision::of(bytes)
        .0
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
static NEXT_PROCESS_OWNER: AtomicU64 = AtomicU64::new(1);
pub(crate) fn next_process_owner() -> u64 {
    NEXT_PROCESS_OWNER.fetch_add(1, Ordering::Relaxed)
}
static NEXT_GUARD: AtomicU64 = AtomicU64::new(1);

impl IdeApp {
    pub fn coordinated_quit_active(&self) -> bool {
        self.coordinated_quit.is_some()
    }
    pub fn prepare_coordinated_quit(&mut self, transaction: &str) -> QuitProgress {
        if self.coordinated_quit_committed {
            return if self
                .coordinated_quit
                .as_ref()
                .is_some_and(|quit| quit.transaction == transaction)
            {
                QuitProgress::Committed
            } else {
                QuitProgress::Rejected {
                    message: "Committed quit transaction mismatch".into(),
                }
            };
        }
        if let Some(quit) = &self.coordinated_quit {
            if quit.transaction != transaction {
                return QuitProgress::Rejected {
                    message: "Another quit transaction is active".into(),
                };
            }
            return self.poll_coordinated_quit(transaction);
        }
        if transaction.is_empty()
            || !matches!(self.dialog, Dialog::None)
            || self.layout.exit_prompt.is_some()
        {
            return QuitProgress::Rejected {
                message: "Finish the current dialog before quitting all windows".into(),
            };
        }
        let (mut processes, _) = self.running_processes();
        if self.pending_venv.is_some() {
            processes.push("Project setup".into());
        }
        if self.pkg_panel.is_running() {
            processes.push("Package operation".into());
        }
        for tab in &self.tabs {
            if tab
                .notebook
                .as_ref()
                .is_some_and(|notebook| notebook.owns_quit_process())
            {
                processes.push(format!("Notebook '{}'", tab.state.title()));
            }
        }
        self.coordinated_quit = Some(WindowQuit {
            transaction: transaction.into(),
            consent: !self.settings.confirm_exit && processes.is_empty(),
            processes,
            discarded: HashMap::new(),
            guard: None,
            error: None,
        });
        self.poll_coordinated_quit(transaction)
    }
    pub fn poll_coordinated_quit(&mut self, transaction: &str) -> QuitProgress {
        let Some(quit) = &self.coordinated_quit else {
            return QuitProgress::Aborted;
        };
        if quit.transaction != transaction {
            return QuitProgress::Rejected {
                message: "Quit transaction mismatch".into(),
            };
        }
        // The shell freezes normal UI/callback publication while prepared.
        // Expensive observational state is rechecked explicitly at checkpoint/commit,
        // never copied merely to paint the modal.
        if let Some(guard) = &quit.guard {
            return QuitProgress::Prepared {
                guard: guard.clone(),
            };
        }
        if !quit.consent {
            return QuitProgress::PendingProcesses {
                processes: quit.processes.clone(),
            };
        }
        for tab in &self.tabs {
            if let Some(stamp) = quit.discarded.get(&tab.view.id) {
                if stamp != &Self::quit_tab_stamp(tab) {
                    return QuitProgress::Rejected {
                        message: "An editor changed after its discard decision".into(),
                    };
                }
            } else if tab.has_unsaved_changes() {
                return QuitProgress::PendingDocument {
                    view_id: tab.view.id,
                    title: tab.state.title(),
                    error: quit.error.clone(),
                };
            }
        }
        if self.setup_workspace_choice_pending() {
            return QuitProgress::Rejected {
                message: "Resolve the pending interpreter choice before quitting".into(),
            };
        }
        let persisted = self.save_workspace();
        let provisional = self
            .workspace_client
            .as_ref()
            .is_some_and(|client| client.quit_clean_provisional());
        if !persisted && !provisional {
            return QuitProgress::Rejected { message: "Workspace persistence failed; cancel Quit and retry or explicitly discard the pending choice".into() };
        }
        let guard = QuitGuard {
            nonce: digest(
                format!(
                    "{}:{}",
                    transaction,
                    NEXT_GUARD.fetch_add(1, Ordering::Relaxed)
                )
                .as_bytes(),
            ),
            state: self.coordinated_quit_stamp(),
        };
        self.coordinated_quit.as_mut().unwrap().guard = Some(guard.clone());
        QuitProgress::Prepared { guard }
    }
    pub fn answer_coordinated_quit(
        &mut self,
        transaction: &str,
        answer: QuitAnswer,
    ) -> QuitProgress {
        if answer == QuitAnswer::Cancel {
            return self.abort_coordinated_quit(transaction);
        }
        match self.poll_coordinated_quit(transaction) {
            QuitProgress::PendingProcesses { .. } if answer == QuitAnswer::Continue => {
                self.coordinated_quit.as_mut().unwrap().consent = true;
            }
            QuitProgress::PendingDocument { view_id, .. }
                if matches!(answer, QuitAnswer::Save | QuitAnswer::Discard) =>
            {
                let Some(index) = self.tabs.iter().position(|tab| tab.view.id == view_id) else {
                    return QuitProgress::Rejected {
                        message: "Editor disappeared".into(),
                    };
                };
                if answer == QuitAnswer::Discard {
                    let stamp = Self::quit_tab_stamp(&self.tabs[index]);
                    self.coordinated_quit
                        .as_mut()
                        .unwrap()
                        .discarded
                        .insert(view_id, stamp);
                } else if !self.save_tab(index) {
                    self.coordinated_quit.as_mut().unwrap().error = Some(
                        self.status
                            .as_ref()
                            .map(|(message, _)| message.clone())
                            .unwrap_or_else(|| "Save failed".into()),
                    );
                } else {
                    self.coordinated_quit.as_mut().unwrap().error = None;
                }
            }
            progress => return progress,
        }
        self.poll_coordinated_quit(transaction)
    }
    pub fn abort_coordinated_quit(&mut self, transaction: &str) -> QuitProgress {
        if self.coordinated_quit_committed {
            return if self
                .coordinated_quit
                .as_ref()
                .is_some_and(|quit| quit.transaction == transaction)
            {
                QuitProgress::Committed
            } else {
                QuitProgress::Rejected {
                    message: "Committed quit transaction mismatch".into(),
                }
            };
        }
        if self
            .coordinated_quit
            .as_ref()
            .is_some_and(|quit| quit.transaction != transaction)
        {
            return QuitProgress::Rejected {
                message: "Quit transaction mismatch".into(),
            };
        }
        self.coordinated_quit = None;
        QuitProgress::Aborted
    }
    pub fn validate_coordinated_quit(
        &self,
        transaction: &str,
        guard: &QuitGuard,
    ) -> Result<(), String> {
        let quit = self.coordinated_quit.as_ref().ok_or("No prepared quit")?;
        if quit.transaction != transaction
            || quit.guard.as_ref() != Some(guard)
            || guard.state != self.coordinated_quit_stamp()
        {
            return Err("Prepared window guard no longer matches".into());
        }
        Ok(())
    }
    /// The shell must verify the durable, transaction-bound complete cohort
    /// certificate inside `verify_checkpoint`; transport acceptance is insufficient.
    pub fn commit_coordinated_quit(
        &mut self,
        transaction: &str,
        guard: &QuitGuard,
        verify_checkpoint: impl FnOnce(&str, &QuitGuard) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.coordinated_quit_committed {
            return if self.coordinated_quit.as_ref().is_some_and(|quit| {
                quit.transaction == transaction && quit.guard.as_ref() == Some(guard)
            }) {
                Ok(())
            } else {
                Err("Committed quit transaction mismatch".into())
            };
        }
        self.validate_coordinated_quit(transaction, guard)?;
        verify_checkpoint(transaction, guard)?;
        self.validate_coordinated_quit(transaction, guard)?;
        self.coordinated_quit_committed = true;
        self.terminate_processes();
        self.test_panel.stop_quit_process();
        self.py_console.stop_quit_process();
        self.pkg_panel.stop_quit_process();
        for tab in &mut self.tabs {
            if let Some(notebook) = &mut tab.notebook {
                notebook.stop_quit_process();
            }
        }
        self.cancel_startup_terminal();
        self.cancel_project_tasks();
        if let Some(setup) = &mut self.pending_venv {
            setup.stop_quit_process();
        }
        self.pending_venv = None;
        self.exit_requested = true;
        Ok(())
    }
    pub fn coordinated_quit_guard_ui(&mut self, ctx: &egui::Context) {
        let Some(transaction) = self
            .coordinated_quit
            .as_ref()
            .map(|quit| quit.transaction.clone())
        else {
            return;
        };
        let progress = self.poll_coordinated_quit(&transaction);
        let mut answer = None;
        egui::Modal::new(egui::Id::new("coordinated_quit")).show(ctx, |ui| {
            ui.heading("Quit all RustPy windows");
            match &progress {
                QuitProgress::PendingProcesses { processes } => {
                    ui.label("These processes will stop after all windows are ready:");
                    for process in processes {
                        ui.label(process);
                    }
                    if ui.button("Continue").clicked() {
                        answer = Some(QuitAnswer::Continue);
                    }
                }
                QuitProgress::PendingDocument { title, error, .. } => {
                    ui.label(format!("Save changes to {title}?"));
                    if let Some(error) = error {
                        ui.colored_label(egui::Color32::RED, error);
                    }
                    if ui.button("Save").clicked() {
                        answer = Some(QuitAnswer::Save);
                    }
                    if ui.button("Don't Save").clicked() {
                        answer = Some(QuitAnswer::Discard);
                    }
                }
                QuitProgress::Prepared { .. } => {
                    ui.label("Waiting for the other windows and the saved checkpoint…");
                }
                QuitProgress::Rejected { message } => {
                    ui.label(message);
                }
                _ => {}
            }
            if ui.button("Cancel").clicked() {
                answer = Some(QuitAnswer::Cancel);
            }
        });
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            answer = Some(QuitAnswer::Cancel);
        }
        if let Some(answer) = answer {
            self.answer_coordinated_quit(&transaction, answer);
        }
    }
    fn quit_tab_stamp(tab: &Tab) -> String {
        format!(
            "{:?}",
            (
                tab.view.id,
                &tab.state.path,
                tab.group,
                tab.pinned,
                tab.preview,
                tab.state.doc.quit_guard_state(),
                &tab.state.carets,
                tab.view.session_position(&tab.state),
                tab.notebook.as_ref().map(|notebook| (
                    notebook.nb.to_json(),
                    notebook.dirty,
                    notebook.synced_version
                ))
            )
        )
    }
    fn coordinated_quit_stamp(&self) -> String {
        let tabs = self
            .tabs
            .iter()
            .map(Self::quit_tab_stamp)
            .collect::<Vec<_>>();
        let workspace = self
            .workspace_client
            .as_ref()
            .map(|client| client.quit_guard_state());
        let setup = self
            .pending_venv
            .as_ref()
            .map(|setup| setup.quit_guard_state());
        let processes = format!(
            "{:?}",
            (
                self.run_panel
                    .sessions
                    .iter()
                    .map(|session| (session.id, &session.status))
                    .collect::<Vec<_>>(),
                self.debug
                    .as_ref()
                    .map(|session| (session.id, &session.state)),
                self.coverage_panel.run.as_ref().map(|run| run.id),
                self.profiler_panel.run.as_ref().map(|run| run.id),
                self.terminal_panel
                    .tabs
                    .iter()
                    .map(|tab| tab.id)
                    .collect::<Vec<_>>(),
                self.test_panel.quit_process_state(),
                self.py_console.quit_process_state(),
                self.pkg_panel.quit_process_state(),
                self.tabs
                    .iter()
                    .filter_map(|tab| tab
                        .notebook
                        .as_ref()
                        .map(|notebook| (tab.view.id, notebook.quit_process_state())))
                    .collect::<Vec<_>>()
            )
        );
        let state = format!(
            "{:?}",
            (
                tabs,
                self.active,
                self.group_active,
                self.capture_editor_layout(),
                self.file_session,
                self.encoding_generation,
                &self.encoding_overrides,
                self.actual_current_project_root(),
                workspace,
                setup,
                processes
            )
        );
        digest(state.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, IdeApp) {
        let dir = tempfile::tempdir().unwrap();
        for name in ["first.py", "second.py"] {
            std::fs::write(dir.path().join(name), "value = 1\n").unwrap();
        }
        let mut settings = Settings::default();
        settings.confirm_exit = false;
        settings.trust_project(dir.path());
        let mut app = IdeApp::new(settings, Some(dir.path().to_path_buf()));
        for name in ["first.py", "second.py"] {
            app.open_file(&dir.path().join(name));
        }
        assert_eq!(app.tabs.len(), 2);
        for tab in &mut app.tabs {
            tab.state.doc.set_text("value = 2\n", &[], &[]).unwrap();
        }
        (dir, app)
    }
    #[test]
    fn discard_then_cancel_retains_both_dirty_documents_and_lease() {
        let (_dir, mut app) = fixture();
        let before = app.coordinated_quit_stamp();
        assert!(matches!(
            app.prepare_coordinated_quit("discard"),
            QuitProgress::PendingDocument { .. }
        ));
        assert!(matches!(
            app.answer_coordinated_quit("discard", QuitAnswer::Discard),
            QuitProgress::PendingDocument { .. }
        ));
        assert_eq!(
            app.answer_coordinated_quit("discard", QuitAnswer::Cancel),
            QuitProgress::Aborted
        );
        assert_eq!(app.coordinated_quit_stamp(), before);
        assert!(app.tabs.iter().all(Tab::has_unsaved_changes));
    }
    #[test]
    fn authorized_save_then_cancel_keeps_saved_tab_and_remaining_dirty_tab() {
        let (dir, mut app) = fixture();
        app.prepare_coordinated_quit("save");
        assert!(matches!(
            app.answer_coordinated_quit("save", QuitAnswer::Save),
            QuitProgress::PendingDocument { .. }
        ));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("first.py")).unwrap(),
            "value = 2\n"
        );
        assert_eq!(
            app.answer_coordinated_quit("save", QuitAnswer::Cancel),
            QuitProgress::Aborted
        );
        assert_eq!(app.tabs.len(), 2);
        assert!(!app.tabs[0].has_unsaved_changes());
        assert!(app.tabs[1].has_unsaved_changes());
    }
    #[test]
    fn prepared_guard_rejects_changed_state_and_failed_certificate_without_side_effects() {
        let (_dir, mut app) = fixture();
        app.prepare_coordinated_quit("guard");
        app.answer_coordinated_quit("guard", QuitAnswer::Discard);
        let QuitProgress::Prepared { guard } =
            app.answer_coordinated_quit("guard", QuitAnswer::Discard)
        else {
            panic!("not prepared")
        };
        let before = app.coordinated_quit_stamp();
        assert!(app
            .commit_coordinated_quit("guard", &guard, |_, _| Err("checkpoint unavailable".into()))
            .is_err());
        assert_eq!(app.coordinated_quit_stamp(), before);
        assert!(!app.exit_requested);
        app.tabs[0].pinned = !app.tabs[0].pinned;
        assert!(app.validate_coordinated_quit("guard", &guard).is_err());
        assert_eq!(app.abort_coordinated_quit("guard"), QuitProgress::Aborted);
        assert_eq!(app.tabs.len(), 2);
    }
    #[test]
    fn failed_save_retains_document_disk_and_abortability() {
        let (dir, mut app) = fixture();
        app.tabs[0]
            .state
            .doc
            .set_encoding(rustpy_text::Encoding::Latin1);
        app.tabs[0]
            .state
            .doc
            .set_text("value = '😀'\n", &[], &[])
            .unwrap();
        let before = app.tabs[0].state.doc.quit_guard_state();
        app.prepare_coordinated_quit("failure");
        assert!(matches!(
            app.answer_coordinated_quit("failure", QuitAnswer::Save),
            QuitProgress::PendingDocument { error: Some(_), .. }
        ));
        assert_eq!(app.tabs[0].state.doc.quit_guard_state(), before);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("first.py")).unwrap(),
            "value = 1\n"
        );
        assert_eq!(app.abort_coordinated_quit("failure"), QuitProgress::Aborted);
        assert_eq!(app.tabs.len(), 2);
    }
    #[test]
    fn only_verified_commit_sets_exit_and_duplicate_is_transaction_bound() {
        let (_dir, mut app) = fixture();
        app.prepare_coordinated_quit("commit");
        app.answer_coordinated_quit("commit", QuitAnswer::Discard);
        let QuitProgress::Prepared { guard } =
            app.answer_coordinated_quit("commit", QuitAnswer::Discard)
        else {
            panic!("not prepared")
        };
        assert!(!app.exit_requested);
        app.commit_coordinated_quit("commit", &guard, |tx, passed| {
            assert_eq!(tx, "commit");
            assert_eq!(passed, &guard);
            Ok(())
        })
        .unwrap();
        assert!(app.exit_requested);
        assert_eq!(app.tabs.len(), 2);
        assert!(app.tabs.iter().all(Tab::has_unsaved_changes));
        app.commit_coordinated_quit("commit", &guard, |_, _| {
            panic!("duplicate must not verify again")
        })
        .unwrap();
        assert!(app
            .commit_coordinated_quit("other", &guard, |_, _| Ok(()))
            .is_err());
    }

    #[test]
    fn dirty_notebook_discard_cancel_preserves_model_and_clean_document() {
        let (dir, mut app) = fixture();
        let path = dir.path().join("model.ipynb");
        let notebook = rustpy_notebook::new_notebook();
        std::fs::write(&path, notebook.to_json()).unwrap();
        app.open_file(&path);
        for tab in &mut app.tabs {
            tab.state.doc.mark_saved();
        }
        let tab = app
            .tabs
            .iter_mut()
            .find(|tab| tab.state.path.as_ref() == Some(&path))
            .unwrap();
        let model = tab.notebook.as_mut().unwrap();
        model.nb.cells[0].source = "unsaved = 7\n".into();
        model.dirty = true;
        let before = model.nb.to_json();
        let id = tab.view.id;
        assert!(
            matches!(app.prepare_coordinated_quit("notebook"), QuitProgress::PendingDocument { view_id, .. } if view_id == id)
        );
        assert!(matches!(
            app.answer_coordinated_quit("notebook", QuitAnswer::Discard),
            QuitProgress::Prepared { .. }
        ));
        assert_eq!(
            app.abort_coordinated_quit("notebook"),
            QuitProgress::Aborted
        );
        let tab = app.tabs.iter().find(|tab| tab.view.id == id).unwrap();
        assert!(!tab.state.doc.is_modified());
        assert!(tab.notebook.as_ref().unwrap().dirty);
        assert_eq!(tab.notebook.as_ref().unwrap().nb.to_json(), before);
        assert_eq!(std::fs::read_to_string(path).unwrap(), notebook.to_json());
    }
    #[test]
    fn damaged_workspace_prepares_only_without_explicit_pending_intent() {
        let dir = tempfile::tempdir().unwrap();
        let path = Workspace::path_for(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let corrupt = b"damaged workspace retained";
        std::fs::write(&path, corrupt).unwrap();
        let mut settings = Settings::default();
        settings.confirm_exit = false;
        settings.trust_project(dir.path());
        let mut app = IdeApp::new(settings, Some(dir.path().to_path_buf()));
        assert!(matches!(
            app.prepare_coordinated_quit("provisional"),
            QuitProgress::Prepared { .. }
        ));
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
        app.abort_coordinated_quit("provisional");
        app.workspace_client.as_mut().unwrap().pending.interpreter =
            Some(Some(dir.path().join("selected-python")));
        assert!(matches!(
            app.prepare_coordinated_quit("intent"),
            QuitProgress::Rejected { .. }
        ));
        assert!(app
            .workspace_client
            .as_ref()
            .unwrap()
            .pending
            .interpreter
            .is_some());
        assert_eq!(std::fs::read(path).unwrap(), corrupt);
        assert_eq!(app.abort_coordinated_quit("intent"), QuitProgress::Aborted);
    }
}
