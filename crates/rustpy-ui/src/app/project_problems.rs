//! Problems › Project Errors (roadmap §2.5 "Problems tool window (Current
//! File / Project Errors)", §2.2 "parallel analysis across cores"): every
//! Python file of the project is inspected in parallel by a cancellable
//! background task, and the errors are listed by file.

use std::time::Duration;

use rustpy_core::{Diagnostic, TaskError, TaskHandle, TaskManager};

use super::*;

/// A file's errors: `(0-based line, 0-based character column, diagnostic)`.
pub(super) type FileErrors = (PathBuf, Vec<(usize, usize, Diagnostic)>);

/// Background task key: a new run replaces the running one.
const INSPECT_TASK: &str = "inspect-project";

/// State of the Project Errors scope.
#[derive(Default)]
pub(super) struct ProjectProblems {
    /// The Problems tool window shows the project's errors (else the current file's).
    pub show: bool,
    results: Vec<FileErrors>,
    /// Files inspected and how long it took, once a run finished.
    summary: Option<(usize, Duration)>,
    job: Option<TaskHandle<(Vec<FileErrors>, usize)>>,
}

impl ProjectProblems {
    pub fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel();
        }
    }

    /// Forgets the results (another project).
    pub fn clear(&mut self) {
        self.cancel();
        self.results.clear();
        self.summary = None;
    }
}

/// 0-based line and character column of byte `offset` in `text`.
pub(super) fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..rustpy_core::floor_char_boundary(text, offset)];
    let line = before.matches('\n').count();
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
    (line, col)
}

/// The errors among `problems`, with their positions in `text`.
pub(super) fn errors_of(
    text: &str,
    problems: Vec<inspections::Problem>,
) -> Vec<(usize, usize, Diagnostic)> {
    problems
        .into_iter()
        .filter(|p| p.diagnostic.severity == rustpy_core::Severity::Error)
        .map(|p| {
            let (line, col) = line_col(text, usize::from(p.diagnostic.range.start()));
            (line, col, p.diagnostic)
        })
        .collect()
}

impl IdeApp {
    /// Inspects every Python file of the project in the background.
    pub(super) fn inspect_project(&mut self) {
        let Some(p) = &self.project else { return };
        let (root, db) = (p.root.clone(), p.analysis.clone());
        let excluded = self.excluded_dirs();
        // Open editors' texts are what gets inspected.
        self.sync_open_tabs_now();
        let opts = self.analysis_inputs().inspections;
        self.bg.problems.cancel();
        let handle = TaskManager::global()
            .task("Inspecting project")
            .exclusive(INSPECT_TASK)
            .spawn(move |progress| {
                progress.set_text("Inspecting project files");
                let files: Vec<PathBuf> =
                    rustpy_search::project_files_with_progress(&root, &excluded, progress)
                        .into_iter()
                        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py"))
                        .collect();
                progress.check()?;
                let found = inspections::inspect_files(&db, &files, &opts, progress)?;
                let errors: Vec<FileErrors> = found
                    .into_iter()
                    .filter_map(|(path, problems)| {
                        let text = db.current_text(&path)?;
                        let errors = errors_of(&text, problems);
                        (!errors.is_empty()).then_some((path, errors))
                    })
                    .collect();
                Ok((errors, files.len()))
            });
        self.bg.problems.job = Some(handle);
    }

    pub(super) fn poll_project_problems(&mut self) {
        let Some(result) = self.bg.problems.job.as_mut().and_then(|j| j.try_result()) else {
            return;
        };
        let took = self
            .bg
            .problems
            .job
            .take()
            .map(|j| j.elapsed())
            .unwrap_or_default();
        match result {
            Ok((errors, files)) => {
                self.bg.problems.results = errors;
                self.bg.problems.summary = Some((files, took));
            }
            Err(TaskError::Cancelled) => {}
            Err(TaskError::Failed(e)) => {
                self.set_status(format!("Inspecting the project failed: {e}"))
            }
        }
    }

    /// The Problems tool window's scope tabs. True when the Project Errors
    /// scope is shown (it drew the rest of the window).
    pub(super) fn problems_scope(&mut self, ui: &mut egui::Ui) -> bool {
        let mut project = self.bg.problems.show;
        ui.horizontal(|ui| {
            if ui.selectable_label(!project, "Current File").clicked() {
                project = false;
            }
            if ui
                .selectable_label(project, "Project Errors")
                .on_hover_text("Errors in every Python file of the project")
                .clicked()
            {
                project = true;
            }
        });
        if project
            && !self.bg.problems.show
            && self.bg.problems.summary.is_none()
            && self.bg.problems.job.is_none()
        {
            self.inspect_project();
        }
        self.bg.problems.show = project;
        if project {
            self.project_errors_view(ui);
        }
        project
    }

    fn project_errors_view(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_default();
        let running = self.bg.problems.job.as_ref().map(|j| j.progress());
        let mut rerun = false;
        ui.horizontal(|ui| {
            match (&running, self.bg.problems.summary) {
                (Some((_, details, fraction)), _) => {
                    ui.add(egui::Spinner::new().size(12.0));
                    let pct = fraction
                        .map(|f| format!(" {:.0}%", f * 100.0))
                        .unwrap_or_default();
                    ui.label(
                        egui::RichText::new(format!(
                            "Inspecting…{pct} {}",
                            crate::progress_ui::ellipsize(details, 60)
                        ))
                        .color(theme.text_dim),
                    );
                    ui.ctx().request_repaint_after(Duration::from_millis(150));
                }
                (None, Some((files, took))) => {
                    let errors: usize = self.bg.problems.results.iter().map(|(_, e)| e.len()).sum();
                    ui.label(
                        egui::RichText::new(format!(
                            "{errors} error(s) in {} file(s) · {files} file(s) inspected in {}",
                            self.bg.problems.results.len(),
                            crate::progress_ui::format_elapsed(took)
                        ))
                        .color(theme.text_dim),
                    );
                }
                (None, None) => {
                    ui.label(
                        egui::RichText::new("The project has not been inspected yet")
                            .color(theme.text_dim),
                    );
                }
            }
            rerun = ui
                .small_button("⟳")
                .on_hover_text("Inspect the project again")
                .clicked();
        });
        ui.separator();
        let mut open: Option<(PathBuf, usize, usize)> = None;
        egui::ScrollArea::vertical()
            .id_salt("project_errors")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if running.is_none()
                    && self.bg.problems.summary.is_some()
                    && self.bg.problems.results.is_empty()
                {
                    ui.label(egui::RichText::new("✔ No errors found").color(theme.success));
                }
                for (path, errors) in &self.bg.problems.results {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} ({})",
                            path.strip_prefix(&root).unwrap_or(path).display(),
                            errors.len()
                        ))
                        .strong()
                        .color(theme.text),
                    );
                    for (line, col, d) in errors {
                        let resp = ui.horizontal(|ui| {
                            ui.add_space(14.0);
                            let (dot, _) =
                                ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 4.0, theme.error);
                            ui.add(
                                egui::Label::new(egui::RichText::new(&d.message).color(theme.text))
                                    .sense(Sense::click()),
                            )
                            .on_hover_text(d.code.as_str())
                            .union(
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("{}:{}", line + 1, col + 1))
                                            .color(theme.text_dim),
                                    )
                                    .sense(Sense::click()),
                                ),
                            )
                        });
                        if resp.inner.clicked() {
                            open = Some((path.clone(), *line, *col));
                        }
                    }
                }
            });
        if rerun {
            self.inspect_project();
        }
        if let Some((path, line, col)) = open {
            self.open_file(&path);
            if let Some(tab) = self
                .opened_editor_index(&path)
                .and_then(|i| self.tabs.get_mut(i))
            {
                tab.view.cancel_session_restore();
                tab.state.go_to_line(line + 1, Some(col + 1));
                tab.state.scroll_to_caret = true;
            }
            self.focus_editor = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_lines_and_characters() {
        let text = "a = 1\nb = ä + c\n";
        assert_eq!(line_col(text, 0), (0, 0));
        assert_eq!(line_col(text, 6), (1, 0));
        // Byte offset 15 is the `c` after `b = ä + ` (ä takes two bytes): character column 8.
        assert_eq!(line_col(text, 15), (1, 8));
        // Inside a character or past the end: clamped.
        assert_eq!(line_col(text, 11), (1, 4));
        assert_eq!(line_col(text, 1000), (2, 0));
    }

    #[test]
    fn only_errors_are_listed() {
        let db = Analysis::for_project(Path::new("/proj"));
        let src = "import os\nx = undefined_name\n";
        let id = db.set_file_text(Path::new("/proj/m.py"), src);
        let f = db.file(id).unwrap();
        let problems = inspections::inspect(&db, &f, &InspectionOptions::default());
        assert!(
            problems
                .iter()
                .any(|p| p.diagnostic.severity != rustpy_core::Severity::Error),
            "the unused import is a warning"
        );
        let errors = errors_of(src, problems);
        assert!(!errors.is_empty());
        assert!(errors
            .iter()
            .all(|(_, _, d)| d.severity == rustpy_core::Severity::Error));
        assert!(
            errors
                .iter()
                .any(|(line, col, d)| (*line, *col) == (1, 4)
                    && d.message.contains("undefined_name")),
            "{errors:?}"
        );
    }
}
