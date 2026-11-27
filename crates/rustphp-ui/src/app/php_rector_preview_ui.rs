//! Code › Run Rector (Preview Changes)… (roadmap §7 Rector): one project-wide
//! `rector process --dry-run`, the proposed diff of every file with the
//! applied rules, and "Apply Selected" for the checked files. Applying uses
//! exactly the previewed diff (context-checked): open editors get one
//! undoable edit, closed files are rewritten on disk; a file changed since the
//! preview is refused.
use super::*;
use crate::a11y::DialogWindow;
use crate::i18n::tr_static;
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::quality::{self, QualityTool, RectorDiff, RectorPreview};
use rustphp_run::php::PhpInterpreterRegistry;

#[derive(Default)]
pub(crate) struct State {
    pub(super) open: bool,
    root: Option<PathBuf>,
    job: Option<TaskHandle<RectorPreview>>,
    pub(super) preview: Option<RectorPreview>,
    /// Checked files (parallel to `preview.diffs`).
    pub(super) selected: Vec<bool>,
    /// The file whose diff is shown.
    pub(super) current: usize,
    pub(super) error: Option<String>,
    pub(super) applied: Vec<String>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
}

impl IdeApp {
    pub(super) fn open_rector_preview(&mut self) {
        self.rector_preview.open = true;
        self.refresh_rector_preview();
    }

    #[cfg(test)]
    pub(super) fn rector_preview_running(&self) -> bool {
        self.rector_preview.job.is_some()
    }

    fn refresh_rector_preview(&mut self) {
        if let Some(job) = self.rector_preview.job.take() {
            job.cancel();
        }
        let state = &mut self.rector_preview;
        state.preview = None;
        state.selected.clear();
        state.current = 0;
        state.applied.clear();
        state.error = None;
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            self.rector_preview.error = Some(tr_static("Open a project to run Rector").into());
            return;
        };
        if self.project_safe_mode() {
            self.rector_preview.error =
                Some(tr_static("Trust the project before running Rector").into());
            return;
        }
        let config = quality::QualityToolsSettings::load(&root).tool(QualityTool::Rector);
        self.rector_preview.root = Some(root.clone());
        self.rector_preview.job = Some(
            TaskManager::global()
                .task(tr_static("Rector: preview changes"))
                .spawn(move |progress| {
                    let registry = PhpInterpreterRegistry::load(&root);
                    let result =
                        quality::rector_preview(&config, &root, &registry, true, progress.token());
                    if progress.token().is_cancelled() {
                        return Err(TaskError::Cancelled);
                    }
                    result.map_err(TaskError::Failed)
                }),
        );
    }

    /// Per frame: collects the dry run's result.
    pub(super) fn poll_rector_preview(&mut self) {
        let Some(result) = self
            .rector_preview
            .job
            .as_mut()
            .and_then(|job| job.try_result())
        else {
            return;
        };
        self.rector_preview.job = None;
        match result {
            Ok(preview) => {
                self.rector_preview.selected = vec![true; preview.diffs.len()];
                self.rector_preview.preview = Some(preview);
            }
            Err(TaskError::Failed(error)) => self.rector_preview.error = Some(error),
            Err(TaskError::Cancelled) => {}
        }
    }

    /// Applies the checked diffs; returns `(applied, failures)`.
    pub(super) fn apply_rector_selection(&mut self) -> (usize, Vec<String>) {
        if self.project_safe_mode() {
            return (
                0,
                vec![tr_static("Trust the project before applying Rector changes").into()],
            );
        }
        let Some(preview) = self.rector_preview.preview.take() else {
            return (0, Vec::new());
        };
        let root = self.project_root();
        let selected = std::mem::take(&mut self.rector_preview.selected);
        let mut applied = 0;
        let mut failures = Vec::new();
        let mut kept: Vec<RectorDiff> = Vec::new();
        let mut kept_selected = Vec::new();
        for (diff, checked) in preview.diffs.into_iter().zip(selected) {
            if !checked {
                kept.push(diff);
                kept_selected.push(false);
                continue;
            }
            let shown = diff
                .path
                .strip_prefix(&root)
                .unwrap_or(&diff.path)
                .display()
                .to_string();
            match self.apply_rector_diff(&diff) {
                Ok(()) => {
                    applied += 1;
                    self.rector_preview.applied.push(shown);
                }
                Err(error) => {
                    failures.push(format!("{shown}: {error}"));
                    kept.push(diff);
                    kept_selected.push(true);
                }
            }
        }
        self.rector_preview.current = 0;
        self.rector_preview.selected = kept_selected;
        self.rector_preview.preview = Some(RectorPreview {
            diffs: kept,
            errors: preview.errors,
        });
        // Analyses of the changed files are stale.
        self.php_quality_changed();
        (applied, failures)
    }

    fn apply_rector_diff(&mut self, diff: &RectorDiff) -> Result<(), String> {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.state.path.as_deref() == Some(diff.path.as_path()))
        {
            let text = self.tabs[index].state.doc.text();
            let changed = quality::apply_unified_diff(&text, &diff.diff)?;
            self.tabs[index].state.apply_text_edits(
                vec![(
                    TextRange::new(0.into(), (text.len() as u32).into()),
                    changed,
                )],
                "Rector",
            );
            Ok(())
        } else {
            quality::apply_rector_diff(diff)
        }
    }

    pub(super) fn rector_preview_ui(&mut self, ctx: &egui::Context) {
        self.poll_rector_preview();
        if !self.rector_preview.open {
            return;
        }
        let root = self.rector_preview.root.clone().unwrap_or_default();
        let mut open = true;
        let mut refresh = false;
        let mut apply = false;
        let mut navigate: Option<PathBuf> = None;
        let running = self.rector_preview.job.is_some();
        let (error, success, dim, warning) = (
            self.theme.error,
            self.theme.success,
            self.theme.text_dim,
            self.theme.warning,
        );
        let state = &mut self.rector_preview;
        egui::Window::new(tr_static("Rector — Preview Changes"))
            .id(egui::Id::new("rector_preview_dialog"))
            .open(&mut open)
            .default_size([980.0, 600.0])
            .collapsible(false)
            .show_modeless(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(tr_static(
                            "Proposed by `rector process --dry-run` over the paths of rector.php. Check the files to change and apply them.",
                        ))
                        .color(dim),
                    );
                });
                if running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr_static("Running Rector (dry run)…"));
                    });
                }
                if let Some(message) = &state.error {
                    ui.colored_label(error, message);
                }
                for applied in &state.applied {
                    ui.colored_label(success, format!("Applied: {applied}"));
                }
                let Some(preview) = state.preview.as_ref() else {
                    ui.horizontal(|ui| {
                        if ui.button(tr_static("Refresh")).clicked() {
                            refresh = true;
                        }
                    });
                    return;
                };
                for problem in &preview.errors {
                    ui.colored_label(warning, problem);
                }
                if preview.diffs.is_empty() {
                    ui.label(tr_static("Rector proposes no changes."));
                }
                let checked = state.selected.iter().filter(|c| **c).count();
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "{} file(s) with changes, {checked} selected",
                        preview.diffs.len()
                    ));
                    if ui.button(tr_static("Select All")).clicked() {
                        state.selected.iter_mut().for_each(|c| *c = true);
                    }
                    if ui.button(tr_static("Select None")).clicked() {
                        state.selected.iter_mut().for_each(|c| *c = false);
                    }
                    if ui
                        .add_enabled(!running, egui::Button::new(tr_static("Refresh")))
                        .clicked()
                    {
                        refresh = true;
                    }
                    if ui
                        .add_enabled(
                            checked > 0 && !running,
                            egui::Button::new(format!("Apply Selected ({checked})")),
                        )
                        .clicked()
                    {
                        apply = true;
                    }
                });
                ui.separator();
                let height = ui.available_height().max(200.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(330.0);
                        egui::ScrollArea::vertical()
                            .id_salt("rector_preview_files")
                            .max_height(height)
                            .show(ui, |ui| {
                                for (index, diff) in preview.diffs.iter().enumerate() {
                                    let name = diff
                                        .path
                                        .strip_prefix(&root)
                                        .unwrap_or(&diff.path)
                                        .display()
                                        .to_string();
                                    ui.horizontal(|ui| {
                                        if let Some(flag) = state.selected.get_mut(index) {
                                            ui.checkbox(flag, "");
                                        }
                                        let response =
                                            ui.selectable_label(state.current == index, &name);
                                        if response.clicked() {
                                            state.current = index;
                                        }
                                        if response.double_clicked() {
                                            navigate = Some(diff.path.clone());
                                        }
                                    });
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "      {}",
                                            diff.rectors.join(", ")
                                        ))
                                        .small()
                                        .color(dim),
                                    );
                                }
                            });
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        let Some(diff) = preview.diffs.get(state.current) else {
                            return;
                        };
                        ui.strong(
                            diff.path
                                .strip_prefix(&root)
                                .unwrap_or(&diff.path)
                                .display()
                                .to_string(),
                        );
                        egui::ScrollArea::both()
                            .id_salt("rector_preview_diff")
                            .max_height(height - 24.0)
                            .show(ui, |ui| {
                                for line in diff.diff.lines() {
                                    let color = if line.starts_with("+++")
                                        || line.starts_with("---")
                                    {
                                        dim
                                    } else if line.starts_with('+') {
                                        success
                                    } else if line.starts_with('-') {
                                        error
                                    } else if line.starts_with("@@") {
                                        warning
                                    } else {
                                        ui.visuals().text_color()
                                    };
                                    ui.label(egui::RichText::new(line).monospace().color(color));
                                }
                            });
                    });
                });
            });
        self.rector_preview.open = open;
        if !open {
            if let Some(job) = self.rector_preview.job.take() {
                job.cancel();
            }
            return;
        }
        if let Some(path) = navigate {
            self.open_file(&path);
        }
        if refresh {
            self.refresh_rector_preview();
        }
        if apply {
            let (applied, failures) = self.apply_rector_selection();
            self.rector_preview.error = (!failures.is_empty()).then(|| failures.join("\n"));
            self.set_status(format!("Rector: applied changes to {applied} file(s)"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch Rector project inside the quality-tool fixture
    /// (`RUSTPHP_PHP_QUALITY_DIR`, tools in `vendor/bin`).
    fn project() -> Option<(tempfile::TempDir, PathBuf)> {
        let fixture = PathBuf::from(std::env::var_os("RUSTPHP_PHP_QUALITY_DIR")?);
        if !fixture.join("vendor/bin/rector").is_file() {
            return None;
        }
        let dir = tempfile::Builder::new()
            .prefix("qt-rector-")
            .tempdir_in(&fixture)
            .unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        let layered = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rustphp-run/tests/fixtures/php_quality/project");
        for name in [
            "rector.php",
            "src/Domain/Order.php",
            "src/Infrastructure/Database.php",
        ] {
            let target = root.join(name);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(layered.join(name), target).unwrap();
        }
        crate::symlink_dir_for_tests(fixture.join("vendor"), root.join("vendor")).unwrap();
        Some((dir, root))
    }

    #[test]
    fn rector_preview_dialog_applies_selected_files_to_editors_and_disk() {
        let Some((_dir, root)) = project() else {
            return;
        };
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        let order = root.join("src/Domain/Order.php");
        let database = root.join("src/Infrastructure/Database.php");
        app.open_file(&order);
        let index = app.active.unwrap();
        app.open_rector_preview();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        while app.rector_preview_running() {
            assert!(
                std::time::Instant::now() < deadline,
                "Rector did not finish"
            );
            app.poll_rector_preview();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert_eq!(app.rector_preview.error, None);
        let preview = app.rector_preview.preview.clone().unwrap();
        let mut files: Vec<PathBuf> = preview.diffs.iter().map(|d| d.path.clone()).collect();
        files.sort();
        assert_eq!(files, vec![order.clone(), database.clone()]);
        assert_eq!(app.rector_preview.selected, vec![true, true]);

        // Apply both: the open editor gets an undoable edit (disk untouched),
        // the closed file is rewritten.
        let disk_before = std::fs::read_to_string(&order).unwrap();
        let (applied, failures) = app.apply_rector_selection();
        assert_eq!((applied, failures), (2, Vec::<String>::new()));
        assert!(app.tabs[index].state.doc.text().contains("$lines = [];"));
        assert!(app.tabs[index].state.doc.is_modified());
        assert_eq!(std::fs::read_to_string(&order).unwrap(), disk_before);
        assert!(std::fs::read_to_string(&database)
            .unwrap()
            .contains("return [1, 2, 3];"));
        assert!(app
            .rector_preview
            .preview
            .as_ref()
            .unwrap()
            .diffs
            .is_empty());

        // A stale preview is refused and kept for a refresh.
        app.rector_preview.preview = Some(preview.clone());
        app.rector_preview.selected = preview.diffs.iter().map(|d| d.path == database).collect();
        let (applied, failures) = app.apply_rector_selection();
        assert_eq!(applied, 0);
        assert!(
            failures[0].contains("changed since the preview"),
            "{failures:?}"
        );
        assert_eq!(app.rector_preview.preview.as_ref().unwrap().diffs.len(), 2);
    }
}
