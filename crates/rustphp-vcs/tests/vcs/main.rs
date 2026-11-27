//! The rustphp-vcs integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod configured_builtin_ssh;
mod configured_github_live;
mod configured_gitlab_live;
mod configured_hg_svn;
mod configured_hg_svn_extended;
mod configured_perforce;
mod configured_signing_hooks;
mod log_rebase_execution;
mod operations;
mod status_service;
mod workflows;
