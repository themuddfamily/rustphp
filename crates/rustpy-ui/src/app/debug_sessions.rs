//! Each process retains its session, panel state, transport and stop ownership.
use super::*;
impl IdeApp {
    pub(super) fn attach_notebook_debugger(&mut self, host: String, port: u16) {
        if self.safe_mode {
            return;
        }
        let setup = self.debug_launch_setup();
        match DebugSession::attach_endpoint(&host, port, setup.options, setup.breakpoints) {
            Ok(mut session) => {
                session.id = self.next_session_id;
                self.next_session_id += 1;
                session.name = "Notebook cell".into();
                self.retain_debug_session();
                self.debug = Some(session);
                self.bottom = Some(BottomTool::Debug);
            }
            Err(error) => self.set_status(format!("Cannot attach notebook debugger: {error}")),
        }
    }
    pub(super) fn attach_failed_test_debugger(&mut self, host: String, port: u16) {
        if self.safe_mode {
            return;
        }
        let setup = self.debug_launch_setup();
        match DebugSession::attach_endpoint(&host, port, setup.options, setup.breakpoints) {
            Ok(mut session) => {
                session.id = self.next_session_id;
                self.next_session_id += 1;
                session.name = "Failed test (postmortem)".into();
                self.retain_debug_session();
                self.debug = Some(session);
                self.bottom = Some(BottomTool::Debug);
            }
            Err(error) => self.set_status(format!("Cannot attach failed-test debugger: {error}")),
        }
    }
    pub(super) fn debug_sessions_quit_state(&self) -> String {
        format!(
            "{:?}",
            (
                self.debug
                    .as_ref()
                    .map(|session| (session.id, &session.state)),
                self.debug_sessions
                    .iter()
                    .map(|(session, panel)| (
                        session.id,
                        &session.state,
                        panel.setup_task.as_ref().map(|task| task.owner_id)
                    ))
                    .collect::<Vec<_>>(),
                self.debug_panel
                    .setup_task
                    .as_ref()
                    .map(|task| task.owner_id)
            )
        )
    }
    pub(super) fn retain_debug_session(&mut self) {
        if let Some(session) = self.debug.take() {
            let panel = std::mem::take(&mut self.debug_panel);
            self.debug_sessions.push((session, panel));
        }
    }
    pub(super) fn has_running_debug_configuration(&self, name: &str) -> bool {
        self.debug
            .as_ref()
            .is_some_and(|session| session.is_active() && session.config.name == name)
            || self
                .debug_sessions
                .iter()
                .any(|(session, _)| session.is_active() && session.config.name == name)
    }
    pub(super) fn poll_debug_sessions(&mut self, ctx: &egui::Context) {
        if self.debug_breakpoints_snapshot != self.breakpoints {
            let paths = self
                .debug_breakpoints_snapshot
                .paths_differing(&self.breakpoints);
            for (session, _) in &mut self.debug_sessions {
                for path in &paths {
                    self.breakpoints.sync(path, session);
                }
                self.breakpoints.sync_global(session);
                session.options.backend.breakpoints = self
                    .breakpoints
                    .all()
                    .into_iter()
                    .map(|(path, line, bp)| {
                        rustpy_settings::debugger_workspace::AdvancedBreakpoint {
                            path,
                            line,
                            metadata: bp.metadata,
                        }
                    })
                    .collect();
            }
            if let Some(session) = &mut self.debug {
                session.options.backend.breakpoints = self
                    .breakpoints
                    .all()
                    .into_iter()
                    .map(|(path, line, bp)| {
                        rustpy_settings::debugger_workspace::AdvancedBreakpoint {
                            path,
                            line,
                            metadata: bp.metadata,
                        }
                    })
                    .collect();
            }
            self.debug_breakpoints_snapshot = self.breakpoints.clone();
        }
        let mut children = Vec::new();
        if let Some(parent) = &mut self.debug {
            for body in std::mem::take(&mut parent.backend.subprocesses) {
                children.push(parent.attach_subprocess(&body));
            }
        }
        for (session, _) in &mut self.debug_sessions {
            session.poll();
            for body in std::mem::take(&mut session.backend.subprocesses) {
                children.push(session.attach_subprocess(&body));
            }
            if session.is_active() {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
        for child in children {
            match child {
                Ok(mut session) => {
                    session.id = self.next_session_id;
                    self.next_session_id += 1;
                    self.debug_sessions.push((session, DebugPanel::default()));
                }
                Err(error) => self.set_status(format!("Cannot attach subprocess: {error}")),
            }
        }
    }
    pub(super) fn debug_session_tabs(&mut self, ui: &mut egui::Ui) {
        let mut select = None;
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            if let Some(session) = &self.debug {
                ui.strong(format!("{} [{:?}]", session.name, session.state));
            }
            for (index, (session, _)) in self.debug_sessions.iter().enumerate() {
                if ui
                    .selectable_label(false, format!("{} [{:?}]", session.name, session.state))
                    .clicked()
                {
                    select = Some(index);
                }
            }
            if !self.debug_sessions.is_empty() {
                ui.menu_button("Close session", |ui| {
                    for (index, (session, _)) in self.debug_sessions.iter().enumerate() {
                        if ui.button(&session.name).clicked() {
                            remove = Some(index);
                            ui.close();
                        }
                    }
                });
            }
        });
        if let Some(index) = select {
            let (session, panel) = self.debug_sessions.remove(index);
            self.retain_debug_session();
            self.debug = Some(session);
            self.debug_panel = panel;
            self.exec_point = None;
            self.exec_point_column = None;
            self.debug_was_stopped = false;
        } else if let Some(index) = remove {
            let (mut session, _) = self.debug_sessions.remove(index);
            session.stop();
        }
    }
}
