//! Coverage tool window: run output, per-file percentages, totals.

use std::path::{Path, PathBuf};

use egui::Sense;
use rustpy_run::{CoverageReport, CoverageRun, LineCoverage};

use crate::theme::UiTheme;

pub enum CoverageEvent {
    OpenFile(PathBuf),
    Status(String),
}

#[derive(Default)]
pub struct CoveragePanel {
    pub run: Option<CoverageRun>,
    pub report: Option<CoverageReport>,
    pub log: Vec<(String, bool)>,
    pub show_log: bool,
}

impl CoveragePanel {
    pub fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.is_running())
    }

    pub fn start(&mut self, run: CoverageRun) {
        self.log.clear();
        self.log.push((format!("$ {}", run.command_line), false));
        self.report = None;
        self.show_log = true;
        self.run = Some(run);
    }

    /// Drains output; returns true when something changed.
    pub fn poll(&mut self) -> bool {
        let Some(run) = &mut self.run else { return false };
        let lines = run.poll();
        let mut changed = !lines.is_empty();
        self.log.extend(lines);
        if !run.is_running() {
            if let Some(r) = run.report() {
                self.report = Some(r.clone());
                self.show_log = false;
            } else if let Some(e) = run.error() {
                self.log.push((e.to_string(), true));
            }
            self.run = None;
            changed = true;
        }
        changed
    }

    /// Gutter states for one file: `(0-based line, state)`.
    pub fn lines_for(&self, path: &Path) -> Vec<(usize, LineCoverage)> {
        let Some(report) = &self.report else { return Vec::new() };
        let canon = path.canonicalize().ok();
        let Some(f) = report.file(path).or_else(|| canon.as_deref().and_then(|c| report.file(c))) else { return Vec::new() };
        let mut out = Vec::new();
        for l in &f.executed {
            out.push((l.saturating_sub(1), LineCoverage::Covered));
        }
        for l in &f.missing {
            out.push((l.saturating_sub(1), LineCoverage::Missed));
        }
        for l in &f.excluded {
            out.push((l.saturating_sub(1), LineCoverage::Excluded));
        }
        out.sort_by_key(|(l, _)| *l);
        out
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, mono: egui::FontId, root: &Path) -> Vec<CoverageEvent> {
        let mut events = Vec::new();
        ui.horizontal(|ui| {
            if self.is_running() {
                ui.label(egui::RichText::new("Running with coverage…").color(theme.warning));
                if ui.button(egui::RichText::new("■ Stop").color(theme.error)).clicked() {
                    if let Some(r) = &mut self.run {
                        r.stop();
                    }
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
            } else if let Some(r) = &self.report {
                let (covered, total) = r.totals();
                ui.label(egui::RichText::new(format!("Coverage: {:.1}% of statements ({covered}/{total}) in {} file(s)", r.total_percent, r.files.len())).strong().color(if r.total_percent >= 80.0 { theme.success } else { theme.warning }));
            } else {
                ui.label(egui::RichText::new("Run → Run with Coverage to collect line coverage (requires the `coverage` package).").color(theme.text_dim));
            }
            ui.toggle_value(&mut self.show_log, "Output");
        });
        ui.separator();
        if self.show_log || self.report.is_none() {
            egui::ScrollArea::vertical().id_salt("coverage_log").auto_shrink([false, false]).stick_to_bottom(true).max_height(if self.report.is_some() { 120.0 } else { f32::INFINITY }).show(ui, |ui| {
                for (line, err) in &self.log {
                    ui.label(egui::RichText::new(line).font(mono.clone()).color(if *err { theme.error } else { theme.text }));
                }
            });
            if self.report.is_some() {
                ui.separator();
            }
        }
        if let Some(r) = &self.report {
            egui::ScrollArea::vertical().id_salt("coverage_files").auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("coverage_grid").num_columns(3).striped(true).spacing([16.0, 3.0]).show(ui, |ui| {
                    ui.label(egui::RichText::new("File").strong());
                    ui.label(egui::RichText::new("Statements").strong());
                    ui.label(egui::RichText::new("Coverage").strong());
                    ui.end_row();
                    for f in &r.files {
                        let rel = f.path.strip_prefix(root).unwrap_or(&f.path).display().to_string();
                        if ui.add(egui::Label::new(egui::RichText::new(rel).color(theme.accent)).sense(Sense::click())).clicked() {
                            events.push(CoverageEvent::OpenFile(f.path.clone()));
                        }
                        ui.label(format!("{}/{}", f.executed.len(), f.statements()));
                        let color = if f.percent >= 80.0 { theme.success } else if f.percent >= 50.0 { theme.warning } else { theme.error };
                        ui.label(egui::RichText::new(format!("{:.1}%", f.percent)).color(color));
                        ui.end_row();
                    }
                });
            });
        }
        if let Some(e) = self.run.as_ref().and_then(|r| r.error()).map(|e| e.to_string()) {
            events.push(CoverageEvent::Status(e));
        }
        events
    }
}
