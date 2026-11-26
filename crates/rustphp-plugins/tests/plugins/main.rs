//! The rustphp-plugins integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod catalog;
#[path = "../common/mod.rs"]
mod common;
mod csv_plugin;
mod manifest;
mod registry;
