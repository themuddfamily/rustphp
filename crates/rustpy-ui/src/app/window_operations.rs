//! Window-owned dialogs and settings jobs use captured TaskManager identities.
use super::*;

impl IdeApp {
    pub(super) fn window_operation_jobs(&self) -> Vec<(u64, String)> {
        let mut jobs = self.native_ui_jobs();
        jobs.extend(self.dialog_workspace_pending());
        jobs
    }
    pub(super) fn stop_window_operation(&mut self, id: u64) {
        if self.dialog_workspace_pending().is_some_and(|job| job.0 == id) {
            self.cancel_dialog_workspace_job();
        }
        self.stop_native_ui_job(id);
    }
    pub(super) fn cancel_window_operations(&mut self) {
        self.cancel_native_ui();
        self.cancel_dialog_workspace_job();
    }
    pub(super) fn finish_requested_restart(&mut self) {
        if self.pending_update_restart() {
            self.cancel_dialog_restart();
            self.finish_update_restart();
        } else if self.pending_dialog_restart() {
            self.finish_dialog_restart();
        }
    }
}
