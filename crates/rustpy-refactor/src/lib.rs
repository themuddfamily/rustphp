//! Python source refactorings (roadmap §2.9).

pub mod change_signature;
pub mod generation;
pub mod movement;
pub mod extraction;
pub mod refactor;
pub mod refactor2;
pub mod rename;
pub mod rename_family;
pub mod rename_framework;
pub mod safe_delete;

#[cfg(test)]
mod refactor_tests;
