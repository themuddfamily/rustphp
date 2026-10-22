//! Stand-in for the Jupyter notebook editor when the `python` feature is off.
//!
//! [`NotebookTab`] is uninhabited: no tab ever holds a notebook, so `.ipynb`
//! files open as plain JSON and every notebook code path is dead.

/// A notebook editor that cannot exist in the PHP-only build.
pub enum NotebookTab {}

impl NotebookTab {
    pub fn is_dirty(&self) -> bool {
        match *self {}
    }
    pub fn set_dirty(&mut self, _dirty: bool) {
        match *self {}
    }
    pub fn text(&self) -> String {
        match *self {}
    }
    pub fn set_synced_version(&mut self, _version: Option<u64>) {
        match *self {}
    }
    pub fn synced_version(&self) -> Option<u64> {
        match *self {}
    }
    pub fn split_view(&self) -> Self {
        match *self {}
    }
    pub fn to_json(&self) -> serde_json::Value {
        match *self {}
    }
    pub fn is_busy(&self) -> bool {
        match *self {}
    }
    pub fn poll(&mut self) -> bool {
        match *self {}
    }
    pub fn shutdown(&mut self) {
        match *self {}
    }
    pub fn append_markdown(&mut self, _source: String) -> Result<(), String> {
        match *self {}
    }
    pub(crate) fn service_snapshot(&self) -> Option<(u64, ())> {
        match *self {}
    }
    pub(crate) fn restart_service(&mut self) {
        match *self {}
    }
    pub(crate) fn take_debugger_endpoint(&mut self) -> Option<Result<(String, u16), String>> {
        match *self {}
    }
    pub(crate) fn quit_process_state(&self) -> String {
        match *self {}
    }
    pub(crate) fn stop_quit_process(&mut self) {
        match *self {}
    }
    pub(crate) fn owns_quit_process(&self) -> bool {
        match *self {}
    }
}
