//! The rustphp-i18n integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod api;
mod catalogs;
mod fonts;
#[path = "../support/mod.rs"]
mod support;
