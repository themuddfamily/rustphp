//! The rustphp-test integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod behave;
mod configured_framework_producers;
mod configured_lettuce_legacy;
mod framework_policy;
mod ini_framework;
mod php_frameworks;
mod php_runs;
mod trial;
