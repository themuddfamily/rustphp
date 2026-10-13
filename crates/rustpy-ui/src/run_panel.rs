//! Run tool window: process consoles with ANSI colors, file hyperlinks,
//! stdin input and session tabs (roadmap §3.2).

use std::path::{Path, PathBuf};

use rustpy_project::{RunConfig, RunConfigStore};
use rustpy_run::{OutputKind, RunSession, SessionStatus};

use crate::console_view::{ConsoleAction, ConsoleView};
use crate::run_anything::CommandSpec;
use crate::theme::UiTheme;

/// Events the run panel asks the app to perform.
pub enum RunPanelEvent {
    Rerun(u64),
    Stop(u64),
    Close(u64),
    OpenFile(PathBuf, usize),
}

/// What Rerun of a Run-window session starts.
#[derive(Clone, Debug, PartialEq)]
pub enum RerunPlan {
    /// A run configuration.
    Config(RunConfig),
    /// A Run Anything command (session name and command).
    Command(String, CommandSpec),
}

/// State of the run tool window.
pub struct RunPanel {
    pub sessions: Vec<RunSession>,
    pub active: Option<u64>,
    pub scroll_to_end: bool,
    pub soft_wrap: bool,
    input: String,
    /// Console of the active session: wrapped rows, selection, find.
    console: ConsoleView,
    /// Whether the console, its find field or the input line has keyboard
    /// focus (the app then leaves Ctrl+F / F3 to the console).
    pub focused: bool,
    /// Run Anything, the Run…/Debug… choosers and the Stop picker.
    pub launcher: crate::run_anything::Launcher,
}

impl Default for RunPanel {
    fn default() -> Self {
        Self {
            sessions: Vec::new(),
            active: None,
            scroll_to_end: true,
            soft_wrap: true,
            input: String::new(),
            console: ConsoleView::default(),
            focused: false,
            launcher: Default::default(),
        }
    }
}

impl RunPanel {
    pub(crate) fn claims_context_menu(
        &self,
        ctx: &egui::Context,
        key: egui::Key,
        mods: egui::Modifiers,
    ) -> bool {
        self.console
            .claims_context_menu(ctx, key, mods, self.active)
    }

    pub(crate) fn set_announcement_owner(&mut self, available: bool) {
        self.console.set_announcement_owner(available);
    }

    pub fn add_session(&mut self, s: RunSession) {
        // A failed spawn must preserve previous output, including finished sessions.
        if !matches!(s.status, SessionStatus::Failed(_)) {
            if let Some(i) = self
                .sessions
                .iter()
                .position(|x| x.name == s.name && !x.is_running())
            {
                self.sessions.remove(i);
            }
        }
        self.active = Some(s.id);
        self.sessions.push(s);
    }

    /// Remembers the configuration session `id` (already added) was started from.
    pub fn record_launch(&mut self, id: u64, cfg: RunConfig) {
        let live: Vec<u64> = self.sessions.iter().map(|s| s.id).collect();
        self.launcher.launched.retain(|k, _| live.contains(k));
        self.launcher.launched.insert(id, cfg);
    }

    /// What Rerun of session `id` starts; the app resolves it before it
    /// stops anything. A configuration session reruns its configuration as
    /// stored now (edits apply), else as it was launched, as a temporary
    /// configuration (see [`RunConfigStore::config_for_rerun`]: a temporary
    /// configuration may have been evicted since, and its name taken by a
    /// configuration for another script); a Run Anything session reruns its
    /// command. `None`: nothing to start.
    pub fn rerun_plan(&self, id: u64, store: &RunConfigStore) -> Option<RerunPlan> {
        let name = &self.sessions.iter().find(|s| s.id == id)?.name;
        if let Some(launched) = self.launcher.launched.get(&id) {
            return store
                .config_for_rerun(name, Some(launched))
                .map(RerunPlan::Config);
        }
        if let Some(spec) = self.launcher.commands.get(name) {
            return Some(RerunPlan::Command(name.clone(), spec.clone()));
        }
        store.config_for_rerun(name, None).map(RerunPlan::Config)
    }

    /// Stops session `id` and closes its tab if it is still running (a
    /// rerun replaces it; a finished one is replaced by [`Self::add_session`]).
    pub fn replace_running(&mut self, id: u64) {
        if let Some(s) = self
            .sessions
            .iter_mut()
            .find(|s| s.id == id && s.is_running())
        {
            s.stop();
            self.sessions.retain(|s| s.id != id);
        }
    }

    pub fn active_session_mut(&mut self) -> Option<&mut RunSession> {
        let id = self.active?;
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// Polls all sessions; returns true if any output changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            changed |= s.poll();
        }
        changed
    }

    /// Error output of the most recent session that failed (for "Fix with AI").
    pub fn last_error_text(&self) -> Option<String> {
        let s = self.sessions.iter().rev().find(|s| {
            matches!(s.status, SessionStatus::Exited(c) if c != 0)
                || matches!(s.status, SessionStatus::Failed(_))
        })?;
        let err: String = s
            .console
            .lines_from(0)
            .filter(|(_, l)| l.kind == OutputKind::Stderr)
            .map(|(_, l)| format!("{}\n", l.text))
            .collect();
        let tail: String = err
            .chars()
            .rev()
            .take(6000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if tail.trim().is_empty() {
            None
        } else {
            Some(tail)
        }
    }

    pub fn has_running(&self) -> bool {
        self.sessions.iter().any(|s| s.is_running())
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        mono: egui::FontId,
    ) -> Vec<RunPanelEvent> {
        let mut events = Vec::new();
        if self.sessions.is_empty() {
            ui.label(
                egui::RichText::new(
                    "Nothing has been run yet. Use Run ▶ (Shift+F10) or the gutter icons.",
                )
                .color(theme.text_dim),
            );
            return events;
        }
        // Session tabs.
        ui.horizontal(|ui| {
            let mut close = None;
            for s in &self.sessions {
                let running = s.is_running();
                let label = format!("{}{}", if running { "▶ " } else { "" }, s.name);
                let resp = ui.selectable_label(
                    self.active == Some(s.id),
                    egui::RichText::new(label).color(if running {
                        theme.success
                    } else {
                        theme.text
                    }),
                );
                if resp.clicked() {
                    self.active = Some(s.id);
                }
                if resp.middle_clicked() {
                    close = Some(s.id);
                }
            }
            if let Some(id) = close {
                events.push(RunPanelEvent::Close(id));
            }
        });
        let Some(id) = self.active else { return events };
        let Some(idx) = self.sessions.iter().position(|s| s.id == id) else {
            return events;
        };
        let (running, status, elapsed, name) = {
            let s = &self.sessions[idx];
            (
                s.is_running(),
                s.status.clone(),
                s.elapsed(),
                s.name.clone(),
            )
        };
        ui.horizontal(|ui| {
            if ui
                .button("↻ Rerun")
                .on_hover_text("Rerun (Ctrl+F5)")
                .clicked()
            {
                events.push(RunPanelEvent::Rerun(id));
            }
            if ui
                .add_enabled(running, egui::Button::new("■ Stop"))
                .on_hover_text("Stop (Ctrl+F2)")
                .clicked()
            {
                events.push(RunPanelEvent::Stop(id));
            }
            if ui.button("Clear").on_hover_text("Clear All").clicked() {
                self.sessions[idx].clear_output();
            }
            ui.checkbox(&mut self.scroll_to_end, "Scroll to end");
            ui.checkbox(&mut self.soft_wrap, "Soft wrap");
            if ui.button("×").on_hover_text("Close tab").clicked() {
                events.push(RunPanelEvent::Close(id));
            }
            let status_text = match &status {
                SessionStatus::Running => {
                    format!("{name}: running ({:.1}s)", elapsed.as_secs_f32())
                }
                SessionStatus::Exited(c) => {
                    format!("{name}: exit code {c} ({:.1}s)", elapsed.as_secs_f32())
                }
                SessionStatus::Killed => format!("{name}: killed"),
                SessionStatus::Failed(_) => format!("{name}: failed to start"),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(status_text).color(theme.text_dim))
                        .truncate(),
                );
            });
        });
        ui.separator();
        // Console.
        let mut input_submit = None;
        let input_h = 28.0;
        let actions = self.console.ui(
            ui,
            theme,
            mono,
            id,
            &self.sessions[idx].console,
            self.soft_wrap,
            self.scroll_to_end,
            input_h,
            self.focused,
        );
        for action in actions {
            match action {
                ConsoleAction::OpenFile(path, line) => {
                    events.push(RunPanelEvent::OpenFile(path, line))
                }
                ConsoleAction::ClearAll => self.sessions[idx].clear_output(),
            }
        }
        // stdin input line.
        let input_focused = ui
            .horizontal(|ui| {
                ui.label(egui::RichText::new("›").color(theme.text_dim));
                let resp = ui.add_enabled(
                    running,
                    egui::TextEdit::singleline(&mut self.input)
                        .desired_width(f32::INFINITY)
                        .hint_text("Type input and press Enter to send to the process"),
                );
                if (resp.lost_focus() || resp.has_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && running
                {
                    input_submit = Some(std::mem::take(&mut self.input));
                    resp.request_focus();
                }
                resp.has_focus()
            })
            .inner;
        self.focused = self.console.focused || input_focused;
        if let Some(text) = input_submit {
            self.sessions[idx].write_stdin(&format!("{text}\n"));
        }
        events
    }
}

/// Resolves a path from console output relative to the project root.
pub fn resolve_output_path(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn long_running(id: u64, name: &str) -> RunSession {
        RunSession::spawn_command(
            id,
            name,
            Path::new("sleep"),
            &["30".into()],
            Path::new("/"),
            &Default::default(),
        )
    }

    /// Rerun of a running session whose temporary configuration was evicted
    /// by five newer context launches reruns the configuration it was
    /// launched with (it used to stop the process, close its tab and start
    /// nothing); a session with nothing to rerun keeps running.
    #[cfg(unix)]
    #[test]
    fn rerun_is_resolved_before_anything_stops() {
        let mut store = RunConfigStore::default();
        let server = RunConfig::for_script(Path::new("/proj/server.py"));
        store.upsert(server.clone());
        let mut panel = RunPanel::default();
        panel.add_session(long_running(1, &server.name));
        panel.record_launch(1, server.clone());
        for n in 0..5 {
            store.upsert(RunConfig::for_script(Path::new(&format!("/proj/a{n}.py"))));
        }
        assert!(
            !store.configs.iter().any(|c| c.name == server.name),
            "the temporary configuration was evicted"
        );
        assert_eq!(
            panel.rerun_plan(1, &store),
            Some(RerunPlan::Config(server.clone()))
        );
        // The configuration as stored now wins (edits apply).
        let mut edited = server.clone();
        edited.parameters = "--port 81".into();
        store.upsert(edited.clone());
        assert_eq!(panel.rerun_plan(1, &store), Some(RerunPlan::Config(edited)));
        // A Run Anything session reruns its command.
        let spec = CommandSpec {
            program: PathBuf::from("pip"),
            args: vec!["list".into()],
            cwd: PathBuf::from("/proj"),
            env: Vec::new(),
        };
        panel
            .launcher
            .commands
            .insert("pip list".into(), spec.clone());
        panel.add_session(long_running(2, "pip list"));
        assert_eq!(
            panel.rerun_plan(2, &store),
            Some(RerunPlan::Command("pip list".into(), spec))
        );
        // Nothing to rerun: no plan, so the app leaves the running session alone.
        panel.add_session(long_running(3, "orphan"));
        assert_eq!(panel.rerun_plan(3, &store), None);
        assert_eq!(panel.rerun_plan(99, &store), None);
        // Replacing a running session stops it and closes its tab.
        panel.add_session(long_running(4, "closed"));
        panel.record_launch(4, server.clone());
        panel.replace_running(4);
        assert!(panel.sessions.iter().all(|s| s.id != 4));
        assert!(panel.sessions.iter().any(|s| s.id == 3 && s.is_running()));
        // Launch records are dropped with their sessions.
        panel.record_launch(3, server.clone());
        assert_eq!(
            panel
                .launcher
                .launched
                .keys()
                .copied()
                .collect::<std::collections::BTreeSet<_>>(),
            [1, 3].into()
        );
        for s in &mut panel.sessions {
            s.stop();
        }
    }

    /// Rerun of a session whose evicted temporary configuration's name now
    /// belongs to a context configuration for another script (a/main.py and
    /// b/main.py) reruns the session's own script; it used to stop the
    /// session and start the other script. A deleted permanent configuration
    /// reruns as a temporary one, so the rerun does not store it again.
    #[cfg(unix)]
    #[test]
    fn rerun_runs_the_sessions_own_configuration() {
        let root = Path::new("/proj");
        let mut store = RunConfigStore::default();
        let a = RunConfig::for_script(Path::new("/proj/a/main.py"));
        store.upsert(a.clone());
        let mut panel = RunPanel::default();
        panel.add_session(long_running(1, &a.name));
        panel.record_launch(1, a.clone());
        for n in 0..5 {
            store.upsert(RunConfig::for_script(Path::new(&format!("/proj/s{n}.py"))));
        }
        let b = store.resolve_temporary(
            RunConfig::for_script(Path::new("/proj/b/main.py")),
            true,
            root,
        );
        assert_eq!(b.name, a.name, "the evicted name is free again");
        store.upsert(b.clone());
        let plan_a = panel.rerun_plan(1, &store);
        let srv = RunConfig {
            name: "srv".into(),
            temporary: false,
            ..RunConfig::for_script(Path::new("/proj/srv.py"))
        };
        store.upsert(srv.clone());
        panel.add_session(long_running(2, "srv"));
        panel.record_launch(2, srv.clone());
        store.configs.retain(|c| c.name != "srv");
        let plan_srv = panel.rerun_plan(2, &store);
        // Edits of a permanent configuration apply, to its script too.
        let moved = RunConfig {
            kind: rustpy_project::RunConfigKind::Python {
                script: PathBuf::from("/proj/v2/srv.py"),
            },
            ..srv.clone()
        };
        store.upsert(moved.clone());
        let plan_moved = panel.rerun_plan(2, &store);
        for s in &mut panel.sessions {
            s.stop();
        }
        assert_eq!(
            plan_a,
            Some(RerunPlan::Config(a)),
            "reruns the session's own script"
        );
        assert_eq!(
            plan_srv,
            Some(RerunPlan::Config(RunConfig {
                temporary: true,
                ..srv
            })),
            "a deleted configuration reruns as a temporary one"
        );
        assert_eq!(plan_moved, Some(RerunPlan::Config(moved)));
    }
}
