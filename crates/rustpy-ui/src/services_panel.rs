//! Services tool window: run configurations grouped by type, running
//! processes, debug session, test runs and terminals.

use std::time::Duration;

use egui::{Sense, Vec2};
use rustpy_project::{RunConfig, RunConfigKind};
use rustpy_run::SessionStatus;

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
    /// Run `docker <args>` in the background (lifecycle commands).
    Docker(Vec<String>),
    /// Run `docker <args>` in a terminal tab (logs, exec, compose up).
    DockerTerminal(String, Vec<String>),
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
    accessibility_blocked: bool,
    menu_owner: Option<(egui::Id, bool, String)>,
    pub selected_config: Option<String>,
    pub docker: DockerState,
}

/// Docker node of the Services tool window (refreshed in the background).
#[derive(Default)]
pub struct DockerState {
    pub snapshot: Option<Result<rustpy_docker::Snapshot, String>>,
    rx: Option<std::sync::mpsc::Receiver<Result<rustpy_docker::Snapshot, String>>>,
    last_refresh: f64,
    pub program: String,
    pub force_refresh: bool,
}

impl DockerState {
    fn poll(&mut self, now: f64, ctx: &egui::Context) {
        if let Some(rx) = &self.rx {
            if let Ok(r) = rx.try_recv() {
                self.snapshot = Some(r);
                self.rx = None;
                self.last_refresh = now;
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            return;
        }
        let stale = self.snapshot.is_none() || now - self.last_refresh > 10.0 || self.force_refresh;
        if stale {
            self.force_refresh = false;
            let program = if self.program.is_empty() {
                "docker".to_string()
            } else {
                self.program.clone()
            };
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(rustpy_docker::snapshot(&program).map_err(|e| e.to_string()));
            });
            self.rx = Some(rx);
            self.last_refresh = now;
        }
        ctx.request_repaint_after(Duration::from_secs(10));
    }
}

fn kind_group(kind: &RunConfigKind) -> &'static str {
    match kind {
        RunConfigKind::Python { .. } => "Python",
        RunConfigKind::PythonModule { .. } => "Python",
        RunConfigKind::Pytest { .. } => "Python tests",
        RunConfigKind::Unittest { .. } => "Python tests",
        RunConfigKind::ShellScript { .. } => "Shell Script",
        RunConfigKind::Program { .. } => "External Tools",
    }
}

impl ServicesPanel {
    pub(crate) fn set_accessibility_owner(&mut self, available: bool) {
        self.accessibility_blocked = !available;
        if !available {
            self.menu_owner = None;
        }
    }
    pub(crate) fn claims_context_menu(
        &self,
        ctx: &egui::Context,
        key: egui::Key,
        mods: egui::Modifiers,
    ) -> bool {
        if self.accessibility_blocked
            || key != egui::Key::F10
            || mods != egui::Modifiers::SHIFT
            || egui::Popup::is_any_open(ctx)
        {
            return false;
        }
        let Some((focus, image, id)) = &self.menu_owner else {
            return false;
        };
        let Some(Ok(snapshot)) = &self.docker.snapshot else {
            return false;
        };
        ctx.memory(|memory| memory.has_focus(*focus))
            && if *image {
                snapshot.images.iter().any(|item| &item.id == id)
            } else {
                snapshot.containers.iter().any(|item| &item.id == id)
            }
    }

    fn docker_ui(&mut self, ui: &mut egui::Ui, theme: &UiTheme, events: &mut Vec<ServicesEvent>) {
        use rustpy_docker::{compose_args, container_args, ContainerAction};
        let now = ui.input(|i| i.time);
        let open = egui::CollapsingHeader::new(egui::RichText::new("Docker").strong())
            .id_salt("svc_docker")
            .default_open(true)
            .show(ui, |ui| match &self.docker.snapshot {
                None => {
                    ui.label(egui::RichText::new("Connecting…").color(theme.text_dim));
                }
                Some(Err(e)) => {
                    ui.label(
                        egui::RichText::new(format!("Docker is not available: {e}"))
                            .color(theme.text_dim),
                    );
                    if ui.small_button("Retry").clicked() {
                        self.docker.force_refresh = true;
                    }
                }
                Some(Ok(snap)) => {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("Engine {}", snap.server_version))
                                .color(theme.text_dim)
                                .small(),
                        );
                        if ui.small_button("⟳").on_hover_text("Refresh").clicked() {
                            self.docker.force_refresh = true;
                        }
                    });
                    egui::CollapsingHeader::new(format!("Containers ({})", snap.containers.len()))
                        .id_salt("svc_docker_containers")
                        .default_open(true)
                        .show(ui, |ui| {
                            for c in &snap.containers {
                                ui.push_id(("docker-container", &c.id), |ui| {
                                    ui.horizontal(|ui| {
                                        let color = if c.is_running() {
                                            theme.success
                                        } else {
                                            theme.text_dim
                                        };
                                        ui.painter().circle_filled(
                                            ui.cursor().left_top() + Vec2::new(4.0, 10.0),
                                            4.0,
                                            color,
                                        );
                                        ui.add_space(12.0);
                                        let resp = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&c.names).color(theme.text),
                                            )
                                            .sense(Sense::click()),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} · {}{}",
                                                c.image,
                                                c.status,
                                                if c.ports.is_empty() {
                                                    String::new()
                                                } else {
                                                    format!(" · {}", c.ports)
                                                }
                                            ))
                                            .color(theme.text_dim)
                                            .small(),
                                        );
                                        let id = c.id.chars().take(12).collect::<String>();
                                        if c.is_running() {
                                            if ui.small_button("Stop").clicked() {
                                                events.push(ServicesEvent::Docker(container_args(
                                                    ContainerAction::Stop,
                                                    &id,
                                                )));
                                            }
                                        } else if ui.small_button("Start").clicked() {
                                            events.push(ServicesEvent::Docker(container_args(
                                                ContainerAction::Start,
                                                &id,
                                            )));
                                        }
                                        if resp.has_focus() {
                                            self.menu_owner = Some((resp.id, false, c.id.clone()));
                                        }
                                        crate::a11y::keyboard_context_menu(
                                            &resp,
                                            !self.accessibility_blocked,
                                        )
                                        .show(|ui| {
                                            if ui.button("Show Log").clicked() {
                                                events.push(ServicesEvent::DockerTerminal(
                                                    format!("log: {}", c.names),
                                                    vec![
                                                        "logs".into(),
                                                        "-f".into(),
                                                        "--tail".into(),
                                                        "500".into(),
                                                        id.clone(),
                                                    ],
                                                ));
                                                ui.close();
                                            }
                                            if ui
                                                .add_enabled(
                                                    c.is_running(),
                                                    egui::Button::new("Open Shell (exec sh)"),
                                                )
                                                .clicked()
                                            {
                                                events.push(ServicesEvent::DockerTerminal(
                                                    format!("exec: {}", c.names),
                                                    vec![
                                                        "exec".into(),
                                                        "-it".into(),
                                                        id.clone(),
                                                        "sh".into(),
                                                    ],
                                                ));
                                                ui.close();
                                            }
                                            if ui.button("Restart").clicked() {
                                                events.push(ServicesEvent::Docker(container_args(
                                                    ContainerAction::Restart,
                                                    &id,
                                                )));
                                                ui.close();
                                            }
                                            if ui.button("Inspect").clicked() {
                                                events.push(ServicesEvent::DockerTerminal(
                                                    format!("inspect: {}", c.names),
                                                    vec!["inspect".into(), id.clone()],
                                                ));
                                                ui.close();
                                            }
                                            ui.separator();
                                            if ui.button("Delete").clicked() {
                                                events.push(ServicesEvent::Docker(container_args(
                                                    ContainerAction::Remove,
                                                    &id,
                                                )));
                                                ui.close();
                                            }
                                        });
                                        if resp.double_clicked() {
                                            events.push(ServicesEvent::DockerTerminal(
                                                format!("log: {}", c.names),
                                                vec![
                                                    "logs".into(),
                                                    "-f".into(),
                                                    "--tail".into(),
                                                    "500".into(),
                                                    id.clone(),
                                                ],
                                            ));
                                        }
                                    })
                                });
                            }
                        });
                    egui::CollapsingHeader::new(format!("Images ({})", snap.images.len()))
                        .id_salt("svc_docker_images")
                        .show(ui, |ui| {
                            for im in &snap.images {
                                ui.push_id(("docker-image", &im.id), |ui| {
                                    ui.horizontal(|ui| {
                                        let r = im.reference();
                                        let resp = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&r).color(theme.text),
                                            )
                                            .sense(Sense::click()),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} · {}",
                                                im.size, im.created_since
                                            ))
                                            .color(theme.text_dim)
                                            .small(),
                                        );
                                        if resp.has_focus() {
                                            self.menu_owner = Some((resp.id, true, im.id.clone()));
                                        }
                                        crate::a11y::keyboard_context_menu(
                                            &resp,
                                            !self.accessibility_blocked,
                                        )
                                        .show(|ui| {
                                            if ui.button("Create and Run Container").clicked() {
                                                events.push(ServicesEvent::DockerTerminal(
                                                    format!("run: {r}"),
                                                    vec![
                                                        "run".into(),
                                                        "--rm".into(),
                                                        "-it".into(),
                                                        r.clone(),
                                                    ],
                                                ));
                                                ui.close();
                                            }
                                            if ui.button("Pull").clicked() {
                                                events.push(ServicesEvent::DockerTerminal(
                                                    format!("pull: {r}"),
                                                    vec!["pull".into(), r.clone()],
                                                ));
                                                ui.close();
                                            }
                                            if ui.button("Delete").clicked() {
                                                events.push(ServicesEvent::Docker(vec![
                                                    "rmi".into(),
                                                    r.clone(),
                                                ]));
                                                ui.close();
                                            }
                                        });
                                    })
                                });
                            }
                        });
                    egui::CollapsingHeader::new(format!("Compose ({})", snap.compose.len()))
                        .id_salt("svc_docker_compose")
                        .default_open(true)
                        .show(ui, |ui| {
                            for p in &snap.compose {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(&p.name).color(theme.text));
                                    ui.label(
                                        egui::RichText::new(&p.status)
                                            .color(theme.text_dim)
                                            .small(),
                                    );
                                    if ui.small_button("Up").clicked() {
                                        events.push(ServicesEvent::DockerTerminal(
                                            format!("compose up: {}", p.name),
                                            compose_args(p, "up -d"),
                                        ));
                                    }
                                    if ui.small_button("Down").clicked() {
                                        events.push(ServicesEvent::Docker(compose_args(p, "down")));
                                    }
                                    if ui.small_button("Logs").clicked() {
                                        events.push(ServicesEvent::DockerTerminal(
                                            format!("compose logs: {}", p.name),
                                            compose_args(p, "logs -f --tail 200"),
                                        ));
                                    }
                                });
                            }
                        });
                }
            });
        if open.fully_open() || open.openness > 0.0 {
            self.docker.poll(now, ui.ctx());
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        input: ServicesInput<'_>,
    ) -> Vec<ServicesEvent> {
        let mut events = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("services_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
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
                    ui.label(
                        egui::RichText::new(
                            "   No run configurations yet. Run a file (Shift+F10) to create one.",
                        )
                        .color(theme.text_dim),
                    );
                }
                for (name, cfgs) in groups {
                    ui.label(egui::RichText::new(format!("   {name}")).color(theme.text_dim));
                    for c in cfgs {
                        let selected = self.selected_config.as_deref() == Some(c.name.as_str())
                            || input.selected == Some(c.name.as_str());
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 22.0),
                            Sense::click(),
                        );
                        if selected {
                            ui.painter()
                                .rect_filled(rect, 2.0, theme.selection_inactive_bg);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 2.0, theme.hover_bg);
                        }
                        ui.painter().text(
                            egui::Pos2::new(rect.left() + 28.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            &c.name,
                            egui::FontId::proportional(13.0),
                            theme.text,
                        );
                        ui.painter().text(
                            egui::Pos2::new(
                                rect.left() + 28.0 + c.name.len() as f32 * 7.5 + 12.0,
                                rect.center().y,
                            ),
                            egui::Align2::LEFT_CENTER,
                            c.kind_label(),
                            egui::FontId::proportional(11.0),
                            theme.text_dim,
                        );
                        let mut x = rect.right() - 8.0;
                        for (label, tip) in [
                            ("×", "Delete"),
                            ("✎", "Edit…"),
                            ("🐞", "Debug"),
                            ("▶", "Run"),
                        ] {
                            let w = 26.0;
                            let r = egui::Rect::from_min_size(
                                egui::Pos2::new(x - w, rect.top() + 2.0),
                                Vec2::new(w, 18.0),
                            );
                            x -= w + 2.0;
                            let label_text = if label == "✎" { "…" } else { label };
                            let color = match label {
                                "▶" => theme.success,
                                "🐞" => theme.accent,
                                "×" => theme.error,
                                _ => theme.text,
                            };
                            if ui
                                .put(
                                    r,
                                    egui::Button::new(
                                        egui::RichText::new(label_text).color(color).small(),
                                    ),
                                )
                                .on_hover_text(tip)
                                .clicked()
                            {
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
                        ui.painter().circle_filled(
                            ui.cursor().left_top() + Vec2::new(4.0, 10.0),
                            4.0,
                            color,
                        );
                        ui.add_space(12.0);
                        if ui
                            .add(
                                egui::Label::new(egui::RichText::new(&p.name).color(theme.text))
                                    .sense(Sense::click()),
                            )
                            .clicked()
                        {
                            events.push(ServicesEvent::ShowSession(p.id));
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "{status} · {:.1}s",
                                p.elapsed.as_secs_f32()
                            ))
                            .color(theme.text_dim)
                            .small(),
                        );
                        if matches!(p.status, SessionStatus::Running)
                            && ui.small_button("Stop").clicked()
                        {
                            events.push(ServicesEvent::StopSession(p.id));
                        }
                    });
                }
                if let Some(d) = &input.debug_state {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.painter().circle_filled(
                            ui.cursor().left_top() + Vec2::new(4.0, 10.0),
                            4.0,
                            theme.accent,
                        );
                        ui.add_space(12.0);
                        if ui
                            .add(
                                egui::Label::new(egui::RichText::new("Debugger").color(theme.text))
                                    .sense(Sense::click()),
                            )
                            .clicked()
                        {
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
                        ui.painter().circle_filled(
                            ui.cursor().left_top() + Vec2::new(4.0, 10.0),
                            4.0,
                            if input.tests_running {
                                theme.warning
                            } else {
                                theme.text_dim
                            },
                        );
                        ui.add_space(12.0);
                        if ui
                            .add(
                                egui::Label::new(egui::RichText::new("Test run").color(theme.text))
                                    .sense(Sense::click()),
                            )
                            .clicked()
                        {
                            events.push(ServicesEvent::ShowTests);
                        }
                        ui.label(
                            egui::RichText::new(
                                input
                                    .tests_summary
                                    .clone()
                                    .unwrap_or_else(|| "running…".into()),
                            )
                            .color(theme.text_dim)
                            .small(),
                        );
                        if input.tests_running && ui.small_button("Stop").clicked() {
                            events.push(ServicesEvent::StopTests);
                        }
                    });
                }
                ui.add_space(8.0);
                self.docker_ui(ui, theme, &mut events);
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Terminals").strong());
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    if ui
                        .add(
                            egui::Label::new(
                                egui::RichText::new(format!("{} terminal tab(s)", input.terminals))
                                    .color(theme.text),
                            )
                            .sense(Sense::click()),
                        )
                        .clicked()
                    {
                        events.push(ServicesEvent::ShowTerminal);
                    }
                });
            });
        events
    }
}
