//! The rustphp-deploy integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

#[path = "../common/mod.rs"]
mod common;
mod configured_ftps;
// Formerly `required-features = ["python"]`.
#[cfg(feature = "python")]
mod configured_remote_interpreters;
mod configured_targets;
mod ftp_curl;
mod local_workflow;
mod ssh_tools;
