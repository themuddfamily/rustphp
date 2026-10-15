//! Database tool window (SQLite): data sources, tables, data grid, SQL console.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::Sense;
use rustpy_db::{Connection, DataSource, QueryResult, TableInfo, Value};

use crate::theme::UiTheme;
mod catalog;
mod console;
mod grid;
mod plan;
mod properties;
mod workspace;

pub enum DbEvent {
    Status(String),
    Navigate(PathBuf, usize),
}

#[derive(Default)]
pub struct DbPanel {
    workspace: workspace::DatabaseWorkspace,
    execution_allowed: bool,
    pub sources: Vec<DataSource>,
    connections: HashMap<String, Connection>,
    connection_sources: HashMap<String, String>,
    tables: HashMap<String, Vec<TableInfo>>,
    pub selected_source: Option<String>,
    pub selected_table: Option<String>,
    pub expanded: std::collections::HashSet<String>,
    grid: Option<QueryResult>,
    grid_offset: usize,
    grid_order: Option<(String, bool)>,
    pub sql: String,
    console_result: Option<Result<QueryResult, String>>,
    pub new_source_path: String,
    pub loaded_for: Option<PathBuf>,
    pub show_console: bool,
}

const PAGE: usize = 100;

impl DbPanel {
    pub(crate) fn service_rows(&self) -> Vec<(String, DataSource, bool)> {
        self.workspace
            .model
            .sources
            .iter()
            .map(|source| {
                let ds = DataSource {
                    name: source.name.clone(),
                    kind: rustpy_db::DataSourceKind::External {
                        configuration: Box::new(source.clone()),
                    },
                };
                (
                    serde_json::to_string(source).unwrap_or_default(),
                    ds,
                    self.workspace
                        .owners
                        .iter()
                        .any(|c| c.owner.source == *source && c.owner.alive() && !c.owner.stopping),
                )
            })
            .collect()
    }
    pub(crate) fn select_service(&mut self, id: &str) -> bool {
        let Some(source) = self
            .workspace
            .model
            .sources
            .iter()
            .find(|s| serde_json::to_string(s).ok().as_deref() == Some(id))
            .cloned()
        else {
            return false;
        };
        self.workspace.selected = Some(source.id);
        self.selected_source = Some(source.name.clone());
        self.show_console = true;
        self.workspace.active = None;
        if let Some(c) = self
            .workspace
            .owners
            .iter()
            .find(|c| c.owner.source == source && c.owner.alive())
        {
            self.workspace.active = Some(c.owner.id);
        }
        true
    }
    pub(crate) fn connect_service(&mut self, id: &str) -> Result<(), String> {
        if !self.select_service(id) {
            return Err("Database source no longer exists".into());
        }
        let source = self
            .workspace
            .model
            .sources
            .iter()
            .find(|s| serde_json::to_string(s).ok().as_deref() == Some(id))
            .cloned()
            .unwrap();
        self.workspace.connect(source)
    }
    pub(crate) fn disconnect_service(&mut self, id: &str) {
        for console in &mut self.workspace.owners {
            if serde_json::to_string(&console.owner.source).ok().as_deref() == Some(id) {
                console.owner.stop();
            }
        }
    }
    pub fn load(&mut self, project: &Path) {
        self.workspace.load(project);
        self.workspace.admitted = self.execution_allowed;
        if self.loaded_for.as_deref() == Some(project) {
            return;
        }
        self.loaded_for = Some(project.to_path_buf());
        self.sources = rustpy_db::load_data_sources(project);
        self.connections.clear();
        self.connection_sources.clear();
        self.tables.clear();
        self.selected_source = None;
        self.selected_table = None;
        self.grid = None;
        self.console_result = None;
    }

    fn connect(&mut self, name: &str) -> Result<(), String> {
        let Some(ds) = self.sources.iter().find(|s| s.name == name).cloned() else {
            return Err("unknown data source".into());
        };
        let identity = serde_json::to_string(&ds).map_err(|error| error.to_string())?;
        if self.connections.contains_key(name)
            && self.connection_sources.get(name) == Some(&identity)
        {
            return Ok(());
        }
        self.connections.remove(name);
        self.connection_sources.remove(name);
        self.tables.remove(name);
        let conn = Connection::open(&ds).map_err(|e| e.to_string())?;
        let tables = conn.tables().map_err(|e| e.to_string())?;
        self.tables.insert(name.to_string(), tables);
        self.connections.insert(name.to_string(), conn);
        self.connection_sources.insert(name.into(), identity);
        Ok(())
    }

    fn load_grid(&mut self) {
        let (Some(src), Some(table)) = (self.selected_source.clone(), self.selected_table.clone())
        else {
            return;
        };
        let Some(conn) = self.connections.get(&src) else {
            return;
        };
        self.grid = conn
            .table_data(&table, self.grid_offset, PAGE, self.grid_order.clone())
            .ok();
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        _theme: &UiTheme,
        _mono: egui::FontId,
        project: &Path,
    ) -> Vec<DbEvent> {
        self.workspace_ui(ui, project)
    }
    fn legacy_ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &UiTheme,
        mono: egui::FontId,
        project: &Path,
    ) -> Vec<DbEvent> {
        let mut events = Vec::new();
        self.load(project);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Database").strong());
            ui.add(
                egui::TextEdit::singleline(&mut self.new_source_path)
                    .hint_text("path/to/database.sqlite")
                    .desired_width(260.0),
            );
            if ui.button("+ SQLite data source").clicked()
                && !self.new_source_path.trim().is_empty()
            {
                let p = PathBuf::from(self.new_source_path.trim());
                let p = if p.is_absolute() { p } else { project.join(p) };
                let name = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "sqlite".into());
                self.sources.retain(|s| s.name != name);
                self.sources.push(DataSource::sqlite(&name, &p));
                let _ = rustpy_db::save_data_sources(project, &self.sources);
                self.new_source_path.clear();
                match self.connect(&name) {
                    Ok(()) => self.selected_source = Some(name),
                    Err(e) => events.push(DbEvent::Status(e)),
                }
            }
            ui.toggle_value(&mut self.show_console, "Console");
        });
        ui.separator();
        egui::Panel::left("db_tree")
            .resizable(true)
            .default_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("db_tree_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.sources.is_empty() {
                            ui.label(
                                egui::RichText::new("No data sources. Add a SQLite file above.")
                                    .color(theme.text_dim),
                            );
                        }
                        let sources = self.sources.clone();
                        let mut remove: Option<String> = None;
                        for ds in &sources {
                            let name = ds.name.clone();
                            let open = self.expanded.contains(&name);
                            ui.horizontal(|ui| {
                                if ui
                                    .selectable_label(
                                        open,
                                        egui::RichText::new(format!(
                                            "{} {}",
                                            if open { "▼" } else { "▶" },
                                            ds.label()
                                        ))
                                        .color(theme.text),
                                    )
                                    .clicked()
                                {
                                    if open {
                                        self.expanded.remove(&name);
                                    } else {
                                        match self.connect(&name) {
                                            Ok(()) => {
                                                self.expanded.insert(name.clone());
                                                self.selected_source = Some(name.clone());
                                            }
                                            Err(e) => events.push(DbEvent::Status(e)),
                                        }
                                    }
                                }
                                if ui
                                    .small_button("×")
                                    .on_hover_text("Remove data source")
                                    .clicked()
                                {
                                    remove = Some(name.clone());
                                }
                            });
                            if open {
                                let tables = self.tables.get(&name).cloned().unwrap_or_default();
                                for t in &tables {
                                    let key = format!("{name}::{}", t.name);
                                    let texp = self.expanded.contains(&key);
                                    let selected = self.selected_source.as_deref()
                                        == Some(name.as_str())
                                        && self.selected_table.as_deref() == Some(t.name.as_str());
                                    ui.horizontal(|ui| {
                                        ui.add_space(14.0);
                                        if ui.small_button(if texp { "▼" } else { "▶" }).clicked()
                                        {
                                            if texp {
                                                self.expanded.remove(&key);
                                            } else {
                                                self.expanded.insert(key.clone());
                                            }
                                        }
                                        let label = format!(
                                            "{}{}",
                                            t.name,
                                            t.row_count
                                                .map(|n| format!("  ({n})"))
                                                .unwrap_or_default()
                                        );
                                        if ui
                                            .selectable_label(
                                                selected,
                                                egui::RichText::new(label).color(theme.text),
                                            )
                                            .clicked()
                                        {
                                            self.selected_source = Some(name.clone());
                                            self.selected_table = Some(t.name.clone());
                                            self.grid_offset = 0;
                                            self.grid_order = None;
                                            // Browsing a table replaces an old console result or error.
                                            self.console_result = None;
                                            self.load_grid();
                                        }
                                    });
                                    if texp {
                                        for c in &t.columns {
                                            ui.horizontal(|ui| {
                                                ui.add_space(40.0);
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{}{}",
                                                        c.name,
                                                        if c.primary_key { " 🔑" } else { "" }
                                                    ))
                                                    .color(theme.text),
                                                );
                                                ui.label(
                                                    egui::RichText::new(&c.data_type)
                                                        .color(theme.text_dim)
                                                        .small(),
                                                );
                                            });
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(n) = remove {
                            self.sources.retain(|s| s.name != n);
                            self.connections.remove(&n);
                            self.connection_sources.remove(&n);
                            self.tables.remove(&n);
                            let _ = rustpy_db::save_data_sources(project, &self.sources);
                        }
                    });
            });
        if self.show_console {
            egui::Panel::top("db_console")
                .resizable(true)
                .default_size(140.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "SQL console ({})",
                                self.selected_source
                                    .clone()
                                    .unwrap_or_else(|| "no data source".into())
                            ))
                            .color(theme.text_dim),
                        );
                        if ui.button("▶ Run").clicked() {
                            if let Some(src) = self.selected_source.clone() {
                                if let Some(conn) = self.connections.get(&src) {
                                    // `{:#}` keeps SQLite's reason ("no such column: nme") after the statement context.
                                    self.console_result = Some(
                                        conn.query(&self.sql, 500).map_err(|e| format!("{e:#}")),
                                    );
                                    self.tables
                                        .insert(src.clone(), conn.tables().unwrap_or_default());
                                }
                            }
                        }
                        if ui.button("Explain").clicked() {
                            if let Some(conn) = self
                                .selected_source
                                .clone()
                                .and_then(|s| self.connections.get(&s))
                            {
                                let lines = conn
                                    .explain(&self.sql)
                                    .unwrap_or_else(|e| vec![format!("{e:#}")]);
                                events.push(DbEvent::Status(lines.join(" | ")));
                            }
                        }
                        if let Some(Ok(r)) = &self.console_result {
                            ui.label(egui::RichText::new(r.summary()).color(theme.text_dim));
                            if ui.small_button("Copy as CSV").clicked() {
                                ui.ctx().copy_text(rustpy_db::export_csv(r));
                            }
                        }
                    });
                    ui.add(
                        egui::TextEdit::multiline(&mut self.sql)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .hint_text("SELECT * FROM table LIMIT 10;"),
                    );
                });
        }
        egui::ScrollArea::both()
            .id_salt("db_grid")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let result = match (&self.console_result, &self.grid) {
                    // A console error only while the console is open.
                    (Some(Err(e)), _) if self.show_console => {
                        ui.colored_label(theme.error, e);
                        None
                    }
                    (Some(Ok(r)), _) if self.show_console => Some(r.clone()),
                    (_, Some(g)) => Some(g.clone()),
                    _ => None,
                };
                let Some(r) = result else {
                    ui.label(
                        egui::RichText::new(
                            "Select a table to browse its rows, or run a query in the console.",
                        )
                        .color(theme.text_dim),
                    );
                    return;
                };
                if let Some(t) = self.selected_table.clone() {
                    if !self.show_console {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{t}  rows {}–{}",
                                    self.grid_offset + 1,
                                    self.grid_offset + r.rows.len()
                                ))
                                .color(theme.text_dim),
                            );
                            if ui
                                .add_enabled(self.grid_offset > 0, egui::Button::new("◀ Previous"))
                                .clicked()
                            {
                                self.grid_offset = self.grid_offset.saturating_sub(PAGE);
                                self.load_grid();
                            }
                            if ui
                                .add_enabled(r.rows.len() >= PAGE, egui::Button::new("Next ▶"))
                                .clicked()
                            {
                                self.grid_offset += PAGE;
                                self.load_grid();
                            }
                            if ui.small_button("Copy as CSV").clicked() {
                                ui.ctx().copy_text(rustpy_db::export_csv(&r));
                            }
                        });
                    }
                }
                egui::Grid::new("db_grid_cells")
                    .striped(true)
                    .spacing([14.0, 2.0])
                    .show(ui, |ui| {
                        let mut sort: Option<String> = None;
                        for c in &r.columns {
                            let marker = match &self.grid_order {
                                Some((col, asc)) if col == c => {
                                    if *asc {
                                        " ▲"
                                    } else {
                                        " ▼"
                                    }
                                }
                                _ => "",
                            };
                            if ui
                                .add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("{c}{marker}")).strong(),
                                    )
                                    .sense(Sense::click()),
                                )
                                .clicked()
                            {
                                sort = Some(c.clone());
                            }
                        }
                        ui.end_row();
                        for row in &r.rows {
                            for v in row {
                                let text = v.display();
                                let color = match v {
                                    Value::Null => theme.text_dim,
                                    Value::Int(_) | Value::Real(_) => theme.accent,
                                    _ => theme.text,
                                };
                                ui.label(egui::RichText::new(text).font(mono.clone()).color(color));
                            }
                            ui.end_row();
                        }
                        if let Some(c) = sort {
                            let asc = !matches!(&self.grid_order, Some((col, true)) if *col == c);
                            self.grid_order = Some((c, asc));
                            self.grid_offset = 0;
                            self.load_grid();
                        }
                    });
                if r.truncated {
                    ui.label(egui::RichText::new("Result truncated").color(theme.warning));
                }
            });
        events
    }
}

#[cfg(test)]
mod services_tests {
    use super::*;
    #[test]
    fn edited_source_service_identity_cannot_select_previous_configuration() {
        let mut panel = DbPanel::default();
        panel
            .workspace
            .model
            .sources
            .push(rustpy_db::workspace::Source {
                id: 1,
                name: "same name".into(),
                file: "one.sqlite".into(),
                ..Default::default()
            });
        let first = panel.service_rows()[0].0.clone();
        panel.workspace.model.sources[0].file = "two.sqlite".into();
        let second = panel.service_rows()[0].0.clone();
        assert_ne!(first, second);
        assert!(!panel.select_service(&first));
        assert!(panel.select_service(&second));
        assert!(!panel.service_rows()[0].2);
    }
    #[test]
    fn safe_mode_refuses_console_admission_before_any_driver_or_file_access() {
        let mut panel = DbPanel::default();
        panel
            .workspace
            .model
            .sources
            .push(rustpy_db::workspace::Source {
                id: 1,
                file: "must-not-create.sqlite".into(),
                ..Default::default()
            });
        let id = panel.service_rows()[0].0.clone();
        assert!(panel.connect_service(&id).unwrap_err().contains("Trust"));
        assert!(panel.database_owners().is_empty());
    }
}
