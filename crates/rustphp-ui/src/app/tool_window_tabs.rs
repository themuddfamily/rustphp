//! Session tabs retain backend identity and never close another running process.
use super::*;
use crate::tool_tabs::Command;

fn debug_tab_label(name: &str, id: u64, paused: bool, duplicate: bool) -> String {
    let name = if duplicate {
        format!("{name} [{id}]")
    } else {
        name.to_string()
    };
    if paused {
        format!("⏸ {name}")
    } else {
        name
    }
}

impl IdeApp {
    pub(super) fn debug_tool_content_tabs(&mut self, ui: &mut egui::Ui) {
        let mut rows: Vec<_> = self
            .debug
            .iter()
            .map(|session| {
                (
                    session.id,
                    session.name.clone(),
                    session.is_active(),
                    session.is_stopped(),
                    true,
                )
            })
            .collect();
        rows.extend(self.debug_sessions.iter().map(|(session, _)| {
            (
                session.id,
                session.name.clone(),
                session.is_active(),
                session.is_stopped(),
                false,
            )
        }));
        let mut select = None;
        let mut close = None;
        let mut close_others = None;
        ui.horizontal_wrapped(|ui| {
            for (id, name, _, paused, selected) in &rows {
                let duplicate = rows
                    .iter()
                    .filter(|(_, other, _, _, _)| other == name)
                    .take(2)
                    .count()
                    > 1;
                let appearance = self.layout.tools.debug_tabs.entry(*id).or_default();
                let label = debug_tab_label(name, *id, *paused, duplicate);
                let response = ui.selectable_label(*selected, appearance.label(&label));
                if response.clicked() {
                    select = Some(*id);
                }
                response.context_menu(|ui| match appearance.menu(ui) {
                    Command::Close => close = Some(*id),
                    Command::CloseOthers => close_others = Some(*id),
                    _ => {}
                });
            }
        });
        if let Some(id) = select {
            self.select_debug_session(id);
        }
        let mut closing = Vec::new();
        if let Some(keep) = close_others {
            closing.extend(
                rows.iter()
                    .filter(|(id, _, running, _, _)| {
                        *id != keep
                            && !*running
                            && !self
                                .layout
                                .tools
                                .debug_tabs
                                .get(id)
                                .is_some_and(|appearance| appearance.pinned)
                    })
                    .map(|(id, _, _, _, _)| *id),
            );
        }
        if let Some(id) = close {
            closing.push(id);
        }
        for id in closing {
            if self.debug.as_ref().is_some_and(|session| session.id == id) {
                if let Some(mut session) = self.debug.take() {
                    session.stop();
                }
                self.debug_panel = DebugPanel::default();
                self.exec_point = None;
                self.exec_point_column = None;
            } else if let Some(index) = self
                .debug_sessions
                .iter()
                .position(|(session, _)| session.id == id)
            {
                let (mut session, _) = self.debug_sessions.remove(index);
                session.stop();
            }
            self.layout.tools.debug_tabs.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::debug_tab_label;

    #[test]
    fn paused_sessions_and_same_named_connections_have_distinct_tabs() {
        assert_eq!(
            debug_tab_label("index.php", 12, true, true),
            "⏸ index.php [12]"
        );
        assert_eq!(
            debug_tab_label("index.php", 13, true, true),
            "⏸ index.php [13]"
        );
        assert_eq!(
            debug_tab_label("worker.php", 14, false, false),
            "worker.php"
        );
    }
}
