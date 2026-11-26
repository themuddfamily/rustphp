//! The rustphp-packages integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod composer_workflow;
mod configured_local_distribution;
mod configured_private_repository;
mod feature_boundaries;
mod interpreter;
mod npm_registry;
mod project_workflows;
mod requirements_file;
mod vulnerabilities;
