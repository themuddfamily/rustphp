//! RustPy project structure, interpreter discovery and run configuration persistence.

pub mod config;
pub mod env;
pub mod files;
pub mod interpreter;
#[cfg(all(test, unix))]
mod interpreter_provider_fixture;
pub mod native_skeleton;
pub mod probe;
pub mod project;
pub mod scope;
pub mod setup;
pub mod workspace;

pub use config::{RunConfig, RunConfigKind, RunConfigStore};
pub use interpreter::{discover_interpreters, discover_interpreters_with, Interpreter};
pub use project::{ProjectModel, RootKind};

pub use scope::ProjectScope;
pub use workspace::WorkspaceSnapshot;
