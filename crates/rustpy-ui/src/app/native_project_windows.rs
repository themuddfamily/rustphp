//! The native shell owns viewport closure; each app still approves its own
//! exact documents/processes through the ordinary local and coordinated guards.
use super::*;
impl IdeApp {
    #[cfg(target_os = "macos")]
    pub(crate) fn bind_native_project_window(
        &mut self,
        binding: crate::launch::native_project_windows::Binding,
    ) {
        self.native_project_binding = Some(binding);
    }
    pub(crate) fn native_project_close(&mut self, ctx: &egui::Context) -> bool {
        let Some(binding) = &self.native_project_binding else {
            return false;
        };
        binding.close(ctx);
        true
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn native_project_viewport_begin(&self, ctx: &egui::Context) {
        self.theme.apply(ctx);
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn request_native_host_quit(&mut self) {
        self.shell_global_quit_requested = true;
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn native_project_finish_restart(&mut self) {
        self.finish_requested_restart();
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn native_project_restart_pending(&self) -> bool {
        self.pending_update_restart() || self.pending_dialog_restart()
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn native_project_open_paths(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if path.is_dir() {
                self.request_open_project(&path);
            } else {
                self.open_file(&path);
            }
        }
    }
    pub(crate) fn take_macos_window_paths(&self, ctx: &egui::Context) -> Vec<PathBuf> {
        if self.native_project_binding.is_some() {
            Vec::new()
        } else {
            crate::macos_open::take_opened_paths(ctx)
        }
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn native_project_report(&mut self, message: String) {
        self.set_status(message);
    }
}
