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
    /// `$_SERVER['HTTP_HOST']`: the address the client used. Behind a
    /// container port mapping or proxy, `SERVER_NAME`/`SERVER_PORT` describe
    /// the in-container bind (`0.0.0.0:8080`) while the configured server is
    /// the published address (`127.0.0.1:8000`), so this is matched too.
    pub http_host: Option<(String, Option<u16>)>,
}

/// `host[:port]` / `[v6]:port` of an HTTP `Host` header.
pub fn parse_http_host(value: &str) -> Option<(String, Option<u16>)> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Some(rest) = value.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
        return Some((host.to_string(), port));
    }
    match value.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            Some((host.to_string(), Some(port.parse().ok()?)))
        }
        _ => Some((value.to_string(), None)),
    }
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
        http_host: eval("(string) (isset($_SERVER['HTTP_HOST']) ? $_SERVER['HTTP_HOST'] : '')")
            .as_deref()
            .and_then(parse_http_host),
    }
}
