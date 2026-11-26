//! The rustphp-ui integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod bundled_editor_highlighting;
mod configured_docker_build;
mod configured_docker_compose;
mod configured_docker_run_deploy;
mod configured_docker_sdk;
mod configured_openssh;
mod textmate_live_editor;
