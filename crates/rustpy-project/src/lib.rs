//! RustPy project structure, interpreter discovery and run configuration persistence.

pub mod config;
pub mod configuration_types;
pub mod document_tools;
pub mod env;
pub mod files;
pub mod framework_catalog;
pub mod interpreter;
pub mod interpreter_remote;
#[cfg(all(test, unix))]
mod interpreter_provider_fixture;
pub mod native_skeleton;
pub mod probe;
pub mod project;
pub mod project_templates;
pub mod schema_store;
pub mod scope;
pub mod setup;
pub mod workspace;

pub use config::{RunConfig, RunConfigKind, RunConfigStore};
pub use interpreter::{Interpreter, discover_interpreters, discover_interpreters_with};
pub use project::{ProjectModel, RootKind};

pub use scope::ProjectScope;
pub use workspace::WorkspaceSnapshot;

pub mod sphinx;
