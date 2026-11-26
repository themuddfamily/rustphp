//! The rustphp-db integration tests, one binary: each former
//! `tests/<name>.rs` is the module `<name>` (test paths are `<name>::…`).

mod configured_native_transport;
mod configured_odbc_session;
mod configured_oracle_routine;
mod configured_oracle_session;
mod configured_postgres_ssl_tunnel;
mod configured_sqlserver_results;
mod configured_sqlserver_session;
mod manual_submit_transaction;
