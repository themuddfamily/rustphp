//! The code editor: state, commands (pure logic, headless-testable) and the
//! egui view. Roadmap §1.

pub mod commands;
pub mod state;
#[cfg(test)]
mod tests;
pub mod view;

pub use state::{Caret, EditOptions, EditorState, Language};
