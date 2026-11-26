//! The rustphp-format integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod black_corpus;
mod candidate;
mod candidate_feature_modes;
mod cst_contract;
mod formatter_option_contracts;
mod logical_ranges;
mod no_default_isolation;
mod python_feature_boundary;
