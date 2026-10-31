//! PHP debugging (roadmap §3, phase 3): an Xdebug / DBGp client. Engines
//! connect to [`connection::XdebugListener`]; each accepted connection is
//! wrapped in a [`backend::DbgpBackend`] and served to the IDE's existing
//! DAP-based debugger by [`bridge::start_bridge`].

pub mod backend;
pub mod bridge;
pub mod connection;
pub mod dbgp;
pub mod launch;
pub mod mapping;
pub mod proxy;
pub mod routing;
pub mod templates;
pub mod zend;
pub mod zend_web;
pub mod zeroconf;

pub use backend::{DbgpBackend, DbgpOptions, DebugBackend};
pub use bridge::start_bridge;
pub use connection::{DbgpConnection, IncomingConnection, XdebugListener};
pub use mapping::PathMapper;

use std::time::Duration;

/// What the engine tells about the web request (for server matching).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestInfo {
    /// `serverName` from the `PHP_IDE_CONFIG` environment / server variable.
    pub server_name: Option<String>,
    /// `$_SERVER['SERVER_NAME']` / `SERVER_PORT` (web requests only).
    pub host: Option<String>,
    pub port: Option<u16>,
}

/// Reads [`RequestInfo`] through `eval` before the script starts.
pub fn request_info(connection: &mut DbgpConnection) -> RequestInfo {
    let mut eval = |code: &str| -> Option<String> {
        let response = connection
            .call(
                &dbgp::Command::new("eval").data(code),
                Duration::from_secs(5),
            )
            .ok()?;
        let value = response.properties.first()?.value.clone()?;
        (!value.is_empty()).then_some(value)
    };
    let ide_config = eval(
        "(string) (getenv('PHP_IDE_CONFIG') ?: (isset($_SERVER['PHP_IDE_CONFIG']) ? $_SERVER['PHP_IDE_CONFIG'] : ''))",
    );
    RequestInfo {
        server_name: ide_config
            .as_deref()
            .and_then(launch::server_name_from_ide_config),
        host: eval("(string) (isset($_SERVER['SERVER_NAME']) ? $_SERVER['SERVER_NAME'] : '')"),
        port: eval("(string) (isset($_SERVER['SERVER_PORT']) ? $_SERVER['SERVER_PORT'] : '')")
            .and_then(|p| p.parse().ok()),
    }
}
