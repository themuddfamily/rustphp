//! Enabled-plugin CSV table route, with per-view cached Document authority.
use super::csv_table::{self, CsvError, Table};
use super::*;

const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
#[derive(Default)]
pub(super) struct CsvUi {
    parsed: Option<Result<Table, CsvError>>,
    stamp: Option<(rustpy_text::DocumentId, u64, u64)>,
    oversized: bool,
    source_mode: bool,
}
impl IdeApp {
    pub(super) fn csv_registration(&self, index: usize) -> Option<(u64, String)> {
        let tab = self.tabs.get(index)?;
        if tab.image.is_some()
            || tab.notebook.is_some()
            || tab.state.is_large_file()
            || self.is_large_file_placeholder(index)
            || self.permission_viewers.contains(&tab.state.doc.identity())
        {
            return None;
        }
        let extension = tab.state.path.as_ref()?.extension()?.to_str()?;
        let registration = crate::plugin_host::table_editors()
            .into_iter()
            .find(|entry| {
                entry.kind == rustpy_plugins::TableEditorKind::Csv
                    && entry
                        .extensions
                        .iter()
                        .any(|candidate| candidate.eq_ignore_ascii_case(extension))
            })?;
        Some((crate::plugin_host::generation(), registration.name))
    }
    /// Root adds this conjunction to actual editor keyboard/global editing ownership.
    /// Resolving plugin state here prevents a disabled plugin leaving stale ownership.
    #[cfg(test)]
    pub(super) fn csv_source_mode(&self, view: egui::Id) -> bool {
        self.csv_routes
            .get(&view)
            .is_some_and(|cache| cache.source_mode)
    }
    pub(super) fn csv_table_owns_input(&self) -> bool {
        self.active
            .is_some_and(|index| self.csv_table_owns_input_for(index))
    }
    pub(super) fn csv_table_owns_input_for(&self, index: usize) -> bool {
        self.csv_registration(index).is_some()
            && self
                .csv_routes
                .get(&self.tabs[index].view.id)
                .is_none_or(|cache| !cache.source_mode)
    }
    /// Root invokes before ordinary text rendering, after image/notebook/large-file routes.
    /// Returns true when the table owns the editor area; false draws ordinary source.
    pub(super) fn csv_table_area(&mut self, ui: &mut egui::Ui, index: usize) -> bool {
        let Some((generation, name)) = self.csv_registration(index) else {
            if let Some(tab) = self.tabs.get(index) {
                self.csv_routes.remove(&tab.view.id);
            }
            return false;
        };
        self.csv_routes
            .retain(|id, _| self.tabs.iter().any(|tab| tab.view.id == *id));
        let tab = &self.tabs[index];
        let id = tab.view.id;
        let stamp = (
            tab.state.doc.identity(),
            tab.state.doc.version(),
            generation,
        );
        let cache = self.csv_routes.entry(id).or_default();
        if cache.stamp != Some(stamp) {
            cache.oversized = u32::from(tab.state.doc.len()) as usize > MAX_SOURCE_BYTES;
            if !cache.oversized {
                // Bounded current shared Document snapshot, exactly once per changed stamp.
                cache.parsed = Some(csv_table::parse(&tab.state.doc.text()));
            }
            cache.stamp = Some(stamp);
        }
        let old_source = cache.source_mode;
        ui.horizontal(|ui| {
            ui.label(name);
            ui.selectable_value(&mut cache.source_mode, false, "Table");
            ui.selectable_value(&mut cache.source_mode, true, "Source");
        });
        if cache.source_mode {
            if !old_source {
                self.focus_editor = true;
            }
            return false;
        }
        if cache.oversized {
            ui.label("CSV table unavailable: source exceeds 8 MiB; choose Source");
        } else {
            match &cache.parsed {
                Some(Ok(table)) => csv_table::show(ui, table, id.with("csv")),
                Some(Err(error)) => {
                    ui.label(format!(
                        "CSV table unavailable at byte {}: {}",
                        error.byte, error.message
                    ));
                }
                None => {
                    ui.label("CSV table pending");
                }
            }
        }
        true
    }
}
