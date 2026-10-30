//! Shared action compatibility when the Python editor engine is unavailable.
//! PHP smart keys live in php_editing and do not route through these methods.
use super::state::EditorState;
impl EditorState {
    /// Python docstring generation is unavailable without the Python feature.
    pub fn prepare_docstring_stub(&mut self) -> bool {
        false
    }
    /// No Python docstring was generated, so there is no summary to select.
    pub fn caret_to_docstring_summary(&mut self) {}
}
