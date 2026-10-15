//! App consumers keep source actions tied to the captured file, never the active editor.
use super::*;
use crate::git_panel::commit_workspace::{CheckKind, Event};
impl IdeApp {
    pub(super) fn commit_workspace_event(&mut self, event: Event) {
        match event {
            Event::NewBranchCommit(name) => {
                let result = self
                    .project
                    .as_ref()
                    .and_then(|project| project.git.as_ref())
                    .ok_or_else(|| "Repository unavailable".to_string())
                    .and_then(|repo| {
                        repo.create_branch(&name, true)
                            .map_err(|error| error.to_string())
                    });
                match result {
                    Ok(()) => self.commit_from_git_panel(false, 0.0),
                    Err(error) => self.report_git_status(error),
                }
            }
            Event::History(path) => {
                if let Some(repo) = self
                    .project
                    .as_ref()
                    .and_then(|project| project.git.as_ref())
                {
                    self.git_panel.show_file_history(repo, &path);
                    self.bottom = Some(BottomTool::Git);
                }
            }
            Event::Annotate(path) => {
                self.open_file(&path);
                self.annotate_enabled = true;
                self.blame = None;
            }
            Event::Repository(path, revision) => {
                let text = self
                    .project
                    .as_ref()
                    .and_then(|project| project.git.as_ref())
                    .map(|repo| repo.file_at_commit(&revision, &path));
                match text {
                    Some(Ok(text)) => {
                        let mut document = Document::new(&text);
                        document.set_read_only(true);
                        let virtual_path =
                            PathBuf::from(format!("<git:{revision}>/{}", path.display()));
                        let state = EditorState::new(document, Some(virtual_path));
                        self.push_tab(state);
                    }
                    Some(Err(error)) => self.set_status(error.to_string()),
                    None => self.set_status("Repository is no longer available"),
                }
            }
            Event::CheckFiles(kind) => {
                let mut paths: Vec<_> = self.git_panel.checked.iter().cloned().collect();
                paths.sort();
                if matches!(kind, CheckKind::Optimize) {
                    let message = match self.optimize_checked_commit_imports() {
                        Ok(()) => "Optimize imports completed for checked files".into(),
                        Err(error) => error,
                    };
                    self.report_git_status(message);
                    return;
                }
                if matches!(kind, CheckKind::Tests) {
                    self.run_tests(
                        paths
                            .iter()
                            .filter(|path| path.extension().is_some_and(|ext| ext == "py"))
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect(),
                        "",
                    );
                    return;
                }
                for path in paths {
                    self.open_file(&path);
                    if !self
                        .active
                        .and_then(|index| self.tabs.get(index))
                        .is_some_and(|tab| tab.state.path.as_ref() == Some(&path))
                    {
                        self.report_git_status(format!(
                            "Check stopped: could not open {}",
                            path.display()
                        ));
                        return;
                    }
                    match kind {
                        CheckKind::Reformat => self.reformat_code(),
                        CheckKind::Rearrange => self.request_rearrange(),
                        CheckKind::Cleanup => self.code_cleanup(),
                        CheckKind::Analyze => self.show_inspection_runner_for_path(&path),
                        _ => {}
                    }
                }
                self.report_git_status("Commit preparation requested for checked files; review edits and inspection results before committing".into());
            }
        }
    }
    /// Gutter source and patch must describe exactly the same saved buffer.
    pub(super) fn commit_workspace_gutter(
        &mut self,
        index: usize,
        line: usize,
        include: bool,
        single: bool,
    ) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let Some(path) = tab.state.path.clone() else {
            return;
        };
        if std::fs::read_to_string(&path).ok().as_deref() != Some(tab.state.doc.text()) {
            self.set_status("Save the current buffer before staging its hunk or line");
            return;
        }
        let Some(repo) = self
            .project
            .as_ref()
            .and_then(|project| project.git.as_ref())
        else {
            return;
        };
        let result = (|| -> Result<(), String> {
            let diffs = if include {
                repo.diff_working_tree(Some(&path))
                    .map_err(|error| error.to_string())?
                    .into_iter()
                    .map(|diff| diff.patch)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                repo.workspace_patch(true)
                    .map_err(|error| error.to_string())?
            };
            let patch = crate::git_panel::commit_workspace::hunk_at_line(
                &diffs,
                &path,
                repo.root(),
                line,
                single,
            )
            .ok_or("No matching saved hunk or line in this patch")?;
            let patch = if include {
                patch
            } else {
                crate::git_panel::commit_workspace::prepare_patch(&patch, 0, true)?
            };
            repo.workspace_apply_patch(&patch, true, true)
                .and_then(|_| repo.workspace_apply_patch(&patch, true, false))
                .map_err(|error| error.to_string())?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.git_panel.commit_workspace.index_commit = true;
                self.git_panel.last_refresh = -100.0;
                self.report_git_status(
                    if include {
                        "Included change in index commit"
                    } else {
                        "Excluded change from index commit"
                    }
                    .into(),
                );
            }
            Err(error) => self.report_git_status(error),
        }
    }
    pub(super) fn commit_workspace_move_gutter(&mut self, index: usize) {
        let path = self.tabs.get(index).and_then(|tab| tab.state.path.clone());
        if let Some(path) = path {
            if let Some(root) = self
                .project
                .as_ref()
                .and_then(|project| project.git.as_ref())
                .map(|repo| repo.root().to_path_buf())
            {
                self.git_panel.workspace_root(&root);
                self.git_panel.workspace_move_to_active(&path);
                self.set_status("Moved change to the active changelist");
            }
        }
    }
}
