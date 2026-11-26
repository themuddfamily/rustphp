//! The rustphp-project integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod configured_additional_managers;
mod configured_conda_environment;
mod configured_document_inspections;
mod configured_environment_managers;
mod configured_manager_discovery;
mod configured_windows_interpreters;
mod dev_environment_docker;
mod env;
mod framework_feature_modes;
mod persistence_compatibility;
mod setup_lifecycle;
mod workspace_scope;
