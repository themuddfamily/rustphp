//! The "Install package" quick fix for an unresolved import, and imports
//! resolving again once pip has changed the interpreter's packages.

use super::*;

impl IdeApp {
    /// Installs the distribution `dist` into the project interpreter, with the
    /// output in the Python Packages tool window.
    pub(super) fn install_package(&mut self, dist: &str) {
        // The interpreter may be a project-local environment.
        if self.safe_mode {
            self.set_status(
                "Safe mode: installing packages is disabled until the project is trusted",
            );
            return;
        }
        if self.packages_panel.is_running() {
            self.set_status("A package operation is already running");
            self.bottom = Some(BottomTool::Packages);
            return;
        }
        self.packages_panel.interpreter = self
            .project
            .as_ref()
            .and_then(|p| p.interpreter.as_ref().map(|i| i.path.clone()));
        match self.packages_panel.install(dist) {
            Some(e) => self.set_status(e),
            None => {
                self.set_status(format!("Installing '{dist}'…"));
                self.bottom = Some(BottomTool::Packages);
            }
        }
    }

    /// After a pip task: failed module lookups are forgotten and open files
    /// re-inspected, so "No module named …" clears without Invalidate Caches.
    pub(super) fn packages_changed(&mut self) {
        if let Some(p) = &self.project {
            p.analysis.invalidate_modules();
        }
        for t in &mut self.tabs {
            t.state.semantic_version = None;
        }
    }
}
