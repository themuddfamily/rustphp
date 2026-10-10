//! The code editor: state, commands (pure logic, headless-testable) and the
//! egui view. Roadmap §1.

pub mod commands;
pub mod state;
pub mod rich_copy;
pub mod syntax_support;
pub mod textmate;
#[cfg(test)]
mod tests;
pub mod view;

pub use state::{Caret, EditOptions, EditorState, Language};
