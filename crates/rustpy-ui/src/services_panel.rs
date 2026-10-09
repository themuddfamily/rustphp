//! Services tool window: run configurations grouped by type, running
//! processes, debug session, test runs and terminals.

use std::time::Duration;

use egui::{Sense, Vec2};
use rustpy_run::{RunConfig, RunConfigKind, SessionStatus};

use crate::theme::UiTheme;

pub enum ServicesEvent {
    Run(RunConfig),
    Debug(RunConfig),
    Edit(RunConfig),
    Delete(String),
    StopSession(u64),
    ShowSession(u64),
    StopDebug,
    ShowDebug,
    StopTests,
    ShowTests,
    ShowTerminal,
}

pub struct ProcessRow {
    pub id: u64,
    pub name: String,
    pub status: SessionStatus,
    pub elapsed: Duration,
}

pub struct ServicesInput<'a> {
    pub configs: &'a [RunConfig],
    pub selected: Option<&'a str>,
    pub processes: Vec<ProcessRow>,
    pub debug_state: Option<String>,
    pub tests_running: bool,
    pub tests_summary: Option<String>,
    pub terminals: usize,
}

#[derive(Default)]
pub struct ServicesPanel {
    pub selected_config: Option<String>,
}

fn kind_group(kind: &RunConfigKind) -> &'static str {
    match kind {
        RunConfigKind::Python { .. } => "Python",
        RunConfigKind::PythonModule { .. } => "Python",
        RunConfigKind::Pytest { .. } => "Python tests",
        RunConfigKind::Unittest { .. } => "Python tests",
        RunConfigKind::ShellScript { .. } => "Shell Script",
    }
}

impl ServicesPanel {
    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, input: ServicesInput<'_>) -> Vec<ServicesEvent> {
        let mut events = Vec::new();
        egui::ScrollArea::vertical().id_salt("services_scroll").auto_shrink([false, false]).show(ui, |ui| {
            // Run configurations by type.
            let mut groups: Vec<(&'static str, Vec<&RunConfig>)> = Vec::new();
            for c in input.configs {
                let g = kind_group(&c.kind);
                match groups.iter_mut().find(|(n, _)| *n == g) {
                    Some((_, v)) => v.push(c),
                    None => groups.push((g, vec![c])),
                }
            }
            ui.label(egui::RichText::new("Run Configurations").strong());
            if groups.is_empty() {
                ui.label(egui::RichText::new("   No run configurations yet. Run a file (Shift+F10) to create one.").color(theme.text_dim));
            }
            for (name, cfgs) in groups {
                ui.label(egui::RichText::new(format!("   {name}")).color(theme.text_dim));
                for c in cfgs {
                    let selected = self.selected_config.as_deref() == Some(c.name.as_str()) || input.selected == Some(c.name.as_str());
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                    if selected {
                        ui.painter().rect_filled(rect, 2.0, theme.selection_inactive_bg);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
                    }
                    ui.painter().text(egui::Pos2::new(rect.left() + 28.0, rect.center().y), egui::Align2::LEFT_CENTER, &c.name, egui::FontId::proportional(13.0), theme.text);
                    ui.painter().text(egui::Pos2::new(rect.left() + 28.0 + c.name.len() as f32 * 7.5 + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, c.kind_label(), egui::FontId::proportional(11.0), theme.text_dim);
                    let mut x = rect.right() - 8.0;
                    for (label, tip) in [("×", "Delete"), ("✎", "Edit…"), ("🐞", "Debug"), ("▶", "Run")] {
                        let w = 26.0;
                        let r = egui::Rect::from_min_size(egui::Pos2::new(x - w, rect.top() + 2.0), Vec2::new(w, 18.0));
                        x -= w + 2.0;
                        let label_text = if label == "✎" { "…" } else { label };
                        let color = match label {
                            "▶" => theme.success,
                            "🐞" => theme.accent,
                            "×" => theme.error,
                            _ => theme.text,
                        };
                        if ui.put(r, egui::Button::new(egui::RichText::new(label_text).color(color).small())).on_hover_text(tip).clicked() {
                            events.push(match label {
                                "▶" => ServicesEvent::Run(c.clone()),
                                "🐞" => ServicesEvent::Debug(c.clone()),
                                "×" => ServicesEvent::Delete(c.name.clone()),
                                _ => ServicesEvent::Edit(c.clone()),
                            });
                        }
                    }
                    if resp.clicked() {
                        self.selected_config = Some(c.name.clone());
                    }
                    if resp.double_clicked() {
                        events.push(ServicesEvent::Run(c.clone()));
                    }
                }
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Processes").strong());
            if input.processes.is_empty() {
                ui.label(egui::RichText::new("   No processes").color(theme.text_dim));
            }
            for p in &input.processes {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    let (status, color) = match &p.status {
                        SessionStatus::Running => ("running".to_string(), theme.success),
                        SessionStatus::Exited(0) => ("finished".to_string(), theme.text_dim),
                        SessionStatus::Exited(c) => (format!("exit code {c}"), theme.error),
                        SessionStatus::Killed => ("stopped".to_string(), theme.text_dim),
                        SessionStatus::Failed(e) => (format!("failed: {e}"), theme.error),
                    };
                    ui.painter().circle_filled(ui.cursor().left_top() + Vec2::new(4.0, 10.0), 4.0, color);
                    ui.add_space(12.0);
                    if ui.add(egui::Label::new(egui::RichText::new(&p.name).color(theme.text)).sense(Sense::click())).clicked() {
                        events.push(ServicesEvent::ShowSession(p.id));
                    }
                    ui.label(egui::RichText::new(format!("{status} · {:.1}s", p.elapsed.as_secs_f32())).color(theme.text_dim).small());
                    if matches!(p.status, SessionStatus::Running) && ui.small_button("Stop").clicked() {
                        events.push(ServicesEvent::StopSession(p.id));
                    }
                });
            }
            if let Some(d) = &input.debug_state {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.painter().circle_filled(ui.cursor().left_top() + Vec2::new(4.0, 10.0), 4.0, theme.accent);
                    ui.add_space(12.0);
                    if ui.add(egui::Label::new(egui::RichText::new("Debugger").color(theme.text)).sense(Sense::click())).clicked() {
                        events.push(ServicesEvent::ShowDebug);
                    }
                    ui.label(egui::RichText::new(d).color(theme.text_dim).small());
                    if ui.small_button("Stop").clicked() {
                        events.push(ServicesEvent::StopDebug);
                    }
                });
            }
            if input.tests_running || input.tests_summary.is_some() {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.painter().circle_filled(ui.cursor().left_top() + Vec2::new(4.0, 10.0), 4.0, if input.tests_running { theme.warning } else { theme.text_dim });
                    ui.add_space(12.0);
                    if ui.add(egui::Label::new(egui::RichText::new("Test run").color(theme.text)).sense(Sense::click())).clicked() {
                        events.push(ServicesEvent::ShowTests);
                    }
                    ui.label(egui::RichText::new(input.tests_summary.clone().unwrap_or_else(|| "running…".into())).color(theme.text_dim).small());
                    if input.tests_running && ui.small_button("Stop").clicked() {
                        events.push(ServicesEvent::StopTests);
                    }
                });
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Terminals").strong());
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                if ui.add(egui::Label::new(egui::RichText::new(format!("{} terminal tab(s)", input.terminals)).color(theme.text)).sense(Sense::click())).clicked() {
                    events.push(ServicesEvent::ShowTerminal);
                }
            });
        });
        events
    }
}
