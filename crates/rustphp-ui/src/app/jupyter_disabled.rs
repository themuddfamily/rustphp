//! No-op notebook hooks for the PHP-only build (the `python` feature is off):
//! no tab holds a notebook, so there is nothing to poll, debug or commit.
use super::*;
impl IdeApp {
    pub(super) fn notebook_process_labels(&self) -> Vec<String> {
        Vec::new()
    }
    pub(super) fn poll_notebook_retirement(&mut self, _ctx: &egui::Context) -> bool {
        false
    }
    pub(super) fn notebook_structure_view(&mut self, _ui: &mut egui::Ui) -> bool {
        false
    }
    pub(super) fn notebook_global_shortcuts(&mut self, _ui: &mut egui::Ui) -> bool {
        false
    }
    pub(super) fn jupyter_settings_page(&mut self, ui: &mut egui::Ui) {
        ui.label("Jupyter support is not part of this build.");
    }
    pub(super) fn notebook_debug_breakpoints(
        &self,
    ) -> Vec<(PathBuf, Vec<rustphp_debug::Breakpoint>)> {
        Vec::new()
    }
    pub(super) fn navigate_notebook_debug_frame(
        &mut self,
        _path: &Path,
        _line: usize,
        _column: usize,
        _encoding: rustphp_debug::ColumnEncoding,
    ) -> bool {
        false
    }
    pub(super) fn prepare_notebooks_for_commit(&mut self) -> Result<(), String> {
        Ok(())
    }
}
