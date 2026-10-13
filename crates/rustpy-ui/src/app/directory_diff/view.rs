//! Selectable inventory. File rows open through the existing live-buffer-aware diff route.
use super::inventory::{Difference, Report};
use super::job::DirectoryJob;
use rustpy_core::{CancellationToken, TaskManager};
use std::path::PathBuf;

pub(in crate::app) struct DirectoryDiff {
    pub left: PathBuf,
    pub right: PathBuf,
    job: Option<DirectoryJob>,
    report: Option<Report>,
    selected: Option<usize>,
    failed: Option<String>,
}
impl DirectoryDiff {
    pub(in crate::app) fn with_domain(
        manager: &TaskManager,
        owner: &CancellationToken,
        left: PathBuf,
        right: PathBuf,
    ) -> Self {
        let job = DirectoryJob::spawn(manager, owner, left.clone(), right.clone());
        Self {
            left,
            right,
            job: Some(job),
            report: None,
            selected: None,
            failed: None,
        }
    }
    pub(in crate::app) fn pending(&self) -> bool {
        self.job.as_ref().is_some_and(DirectoryJob::pending)
    }
    /// Caller retains this exact job in its App-owned drain list on dialog close.
    pub(in crate::app) fn take_job_for_drain(&mut self) -> Option<DirectoryJob> {
        self.job.take().inspect(|job| job.cancel())
    }
    pub(in crate::app) fn quit_stamp(&self) -> String {
        self.job
            .as_ref()
            .map(DirectoryJob::quit_stamp)
            .unwrap_or_else(|| "directory-task:none".into())
    }
    pub(in crate::app) fn poll(&mut self) {
        if self.report.is_none() && self.failed.is_none() {
            if let Some(result) = self.job.as_mut().and_then(DirectoryJob::take_result) {
                match result {
                    Ok(report) => self.report = Some(report),
                    Err(error) => {
                        self.failed = Some(format!(
                            "Directory comparison failed; inventory incomplete: {error}"
                        ))
                    }
                }
            }
        }
    }
    pub(in crate::app) fn show(&mut self, ui: &mut egui::Ui) -> Option<(PathBuf, PathBuf)> {
        self.poll();
        ui.label(format!("Left: {}", self.left.display()));
        ui.label(format!("Right: {}", self.right.display()));
        if let Some(error) = &self.failed {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return None;
        }
        let Some(report) = &self.report else {
            ui.label("Comparing directories…");
            if ui.button("Cancel comparison").clicked() {
                if let Some(job) = &self.job {
                    job.cancel();
                }
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
            return None;
        };
        if !report.complete {
            ui.colored_label(ui.visuals().warn_fg_color,"Incomplete comparison: errors, cancellation or limits occurred. Missing entries are not evidence of equality.");
        }
        ui.label("Left-only entries are removed; right-only entries are added. Symlinks are not followed.");
        egui::ScrollArea::vertical()
            .max_height(400.0)
            .show(ui, |ui| {
                for (index, entry) in report.entries.iter().enumerate() {
                    let status = match &entry.difference {
                        Difference::SameFile => "Same file".into(),
                        Difference::SameDirectory => "Directory".into(),
                        Difference::Added => "Added".into(),
                        Difference::Removed => "Removed".into(),
                        Difference::Changed => "Changed".into(),
                        Difference::TypeConflict => "Type conflict".into(),
                        Difference::SymlinkSkipped => "Symlink skipped (content unknown)".into(),
                        Difference::Error(error) => format!("Error: {error}"),
                    };
                    if ui
                        .selectable_label(
                            self.selected == Some(index),
                            format!("{} — {status}", entry.relative.display()),
                        )
                        .clicked()
                    {
                        self.selected = Some(index);
                    }
                }
            });
        let entry = self.selected.and_then(|index| report.entries.get(index));
        let allowed = entry.is_some_and(|entry| {
            entry.paired_files
                && matches!(entry.difference, Difference::SameFile | Difference::Changed)
        });
        if ui.add_enabled(allowed,egui::Button::new("Compare current files")).on_hover_text("Capture the current files, including unsaved editor buffers, using the existing file comparison.").clicked(){let entry=entry.unwrap();return Some((report.left.join(&entry.relative),report.right.join(&entry.relative)));}
        None
    }
}
impl Drop for DirectoryDiff {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn actual_selectable_unicode_row_opens_only_existing_paired_file_operands() {
        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let name = "λ🙂.py";
        std::fs::write(left.path().join(name), "before\n").unwrap();
        std::fs::write(right.path().join(name), "after\n").unwrap();
        std::fs::write(right.path().join("added.py"), "new\n").unwrap();
        let owner = CancellationToken::new();
        let mut panel = DirectoryDiff::with_domain(
            TaskManager::global(),
            &owner,
            left.path().into(),
            right.path().into(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while panel.report.is_none() {
            panel.poll();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(panel.report.as_ref().unwrap().complete);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut frame = |time, events| {
            let mut picked = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events,
                    focused: true,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(700.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| picked = panel.show(ui));
                },
            );
            let tree = output.platform_output.accesskit_update.clone().unwrap();
            output.drop_without_applying_deltas();
            (tree, picked)
        };
        let point = |tree: &egui::accesskit::TreeUpdate, label: &str| {
            let bounds = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .expect("actual named selectable control")
                .1
                .bounds()
                .unwrap();
            egui::Pos2::new(
                ((bounds.x0 + bounds.x1) / 2.0) as f32,
                ((bounds.y0 + bounds.y1) / 2.0) as f32,
            )
        };
        let event = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let (tree, _) = frame(0.0, vec![]);
        let row = point(&tree, &format!("{name} — Changed"));
        frame(0.1, vec![egui::Event::PointerMoved(row), event(row, true)]);
        let (tree, picked) = frame(0.2, vec![event(row, false)]);
        assert!(picked.is_none());
        let button = point(&tree, "Compare current files");
        frame(
            0.3,
            vec![egui::Event::PointerMoved(button), event(button, true)],
        );
        let (_, picked) = frame(0.4, vec![event(button, false)]);
        assert_eq!(
            picked,
            Some((left.path().join(name), right.path().join(name)))
        );
        assert_eq!(std::fs::read(left.path().join(name)).unwrap(), b"before\n");
        assert_eq!(std::fs::read(right.path().join(name)).unwrap(), b"after\n");
    }
}
