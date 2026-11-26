//! The rustphp-run integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod concurrency_live;
mod configured_framework_profile;
mod coverage_profile;
mod coverage_suites;
mod orphan_cleanup;
mod php_profiler_snapshots;
mod php_quality;
mod php_run;
mod php_symfony;
mod profile_tools;
mod ssh_acceptance;
mod xdebug_profile;
