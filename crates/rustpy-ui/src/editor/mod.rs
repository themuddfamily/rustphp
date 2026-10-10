//! The code editor: state, commands (pure logic, headless-testable) and the
//! egui view. Roadmap §1.

pub mod commands;
pub mod diag_style;
pub mod state;
pub mod rich_copy;
pub mod syntax_support;
#[cfg(test)]
mod tests;
pub mod view;

pub use state::{Caret, EditOptions, EditorState, Language};
