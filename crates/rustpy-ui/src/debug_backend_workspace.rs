//! Explicit suspension-owned value views. Opening a renderer executes in the selected frame.
use rustpy_debug::DebugSession;
pub fn show(ui: &mut egui::Ui, session: &mut DebugSession) -> Option<(std::path::PathBuf, usize)> {
    let mut navigate = None;
    ui.collapsing("Python value views", |ui| {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(session.is_stopped(), egui::Button::new("Async tasks"))
                .clicked()
            {
                session.inspect_async_tasks();
            }
            if ui.button("Copy stack").clicked() {
                ui.ctx().copy_text(session.copy_stack());
            }
            ui.checkbox(
                &mut session.options.backend.show_special,
                "Special variables",
            );
            ui.checkbox(
                &mut session.options.backend.show_protected,
                "Protected variables",
            );
            ui.checkbox(
                &mut session.options.backend.sort_variables,
                "Sort variables",
            );
        });
        ui.horizontal(|ui| {
            ui.label("Rows");
            ui.add(egui::DragValue::new(&mut session.backend.rows).range(1..=1000));
            ui.label("Offset");
            ui.add(egui::DragValue::new(&mut session.backend.offset));
            ui.label("Slice");
            ui.text_edit_singleline(&mut session.backend.slice);
            ui.label("Filter");
            ui.text_edit_singleline(&mut session.backend.filter);
        });
        if session.backend.pending_view {
            ui.spinner();
        }
        if let Some((expression, kind, text)) = session.backend.value_view.clone() {
            ui.label(format!("{expression} ({kind})"));
            if ui.button("Copy rendered value").clicked() {
                ui.ctx().copy_text(text.clone());
            }
            if matches!(kind.as_str(), "source" | "type_source") {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(path) = value["path"].as_str() {
                        if ui.button("Open source").clicked() {
                            navigate =
                                Some((path.into(), value["line"].as_u64().unwrap_or(1) as usize));
                        }
                    }
                }
            }
            egui::ScrollArea::both().max_height(240.0).show(ui, |ui| {
                ui.monospace(text);
            });
        }
        if let Some(table) = session.backend.data_view.clone() {
            ui.label(format!("{} — {} rows", table["type"], table["total"]));
            egui::ScrollArea::both().max_height(280.0).show(ui, |ui| {
                egui::Grid::new("debug_value_table")
                    .striped(true)
                    .show(ui, |ui| {
                        if let Some(columns) = table["columns"].as_array() {
                            for column in columns {
                                ui.strong(column.as_str().unwrap_or(""));
                            }
                            ui.end_row();
                        }
                        if let Some(rows) = table["rows"].as_array() {
                            for row in rows {
                                if let Some(cells) = row.as_array() {
                                    if !session.backend.filter.is_empty()
                                        && !cells.iter().any(|cell| {
                                            cell.as_str()
                                                .unwrap_or("")
                                                .contains(&session.backend.filter)
                                        })
                                    {
                                        continue;
                                    }
                                    for cell in cells {
                                        ui.monospace(cell.as_str().unwrap_or(""));
                                    }
                                    ui.end_row();
                                }
                            }
                        }
                    });
            });
        }
        if let Some(tasks) = &session.backend.async_tasks {
            egui::ScrollArea::both().max_height(200.0).show(ui, |ui| {
                ui.monospace(tasks);
            });
        }
        for (label, expression) in &session.backend.labels {
            ui.label(format!("{label}: {expression}"));
        }
    });
    navigate
}
