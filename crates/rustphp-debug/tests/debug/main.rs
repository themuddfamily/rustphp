//! The rustphp-debug integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod php_dbgp_recorded;
mod php_live_dbgp;
mod php_web_validation_live;
mod php_xdebug;
mod php_zend_real;
