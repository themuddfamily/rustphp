//! The rustphp-notebook integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod configured_kernel_session;
mod configured_remote_ssh;
mod configured_remote_tls;
mod notebook;
mod runner;
mod workspace;
