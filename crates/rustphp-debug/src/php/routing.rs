//! Where an incoming engine connection belongs: an IDE-started launch (by
//! IDE key), a configured server (by `PHP_IDE_CONFIG` serverName, else host
//! and port), a local script, or the user's decision.

use std::path::Path;

use rustphp_project::php::{PhpDebugSettings, PhpServer};

use super::mapping::uri_to_path;
use super::RequestInfo;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// The IDE launched it (index into the launch keys).
    Launch(usize),
    /// A configured server (index).
    Server(usize),
    /// A script the IDE can open as it is (no mapping needed).
    Local,
    /// Ask with the Incoming Connection dialog.
    Ask,
    /// Settings › PHP › Debug ignores unregistered connections.
    Ignore,
}

pub fn route(
    fileuri: &str,
    idekey: Option<&str>,
    info: &RequestInfo,
    launch_keys: &[String],
    servers: &[PhpServer],
    settings: &PhpDebugSettings,
) -> Route {
    if let Some(i) = idekey.and_then(|key| launch_keys.iter().position(|k| k == key)) {
        return Route::Launch(i);
    }
    if let Some(i) = servers.iter().position(|server| {
        server.matches(info.server_name.as_deref(), info.host.as_deref(), info.port)
    }) {
        return Route::Server(i);
    }
    // The published address the browser used (container port mappings).
    if info.server_name.is_none() {
        if let Some((host, port)) = &info.http_host {
            let default_port = if port.is_none() { Some(80) } else { *port };
            if let Some(i) = servers
                .iter()
                .position(|server| server.matches(None, Some(host), default_port))
            {
                return Route::Server(i);
            }
        }
    }
    let local = uri_to_path(fileuri).is_some_and(|path| Path::new(&path).is_file());
    if local && info.server_name.is_none() {
        return Route::Local;
    }
    if settings.ignore_unregistered {
        Route::Ignore
    } else {
        Route::Ask
    }
}

/// Whether the session should stop at the first line: the setting, or the
/// "force" options when no mapping applies or the script is outside the project.
pub fn break_at_first_line(
    settings: &PhpDebugSettings,
    mapped: bool,
    inside_project: bool,
) -> bool {
    settings.break_at_first_line
        || (settings.force_break_no_mapping && !mapped)
        || (settings.force_break_outside_project && !inside_project)
}

/// The remote directory to map for a file the IDE does not know: the
/// script's directory (the user adjusts it in the dialog).
pub fn suggested_remote_root(fileuri: &str) -> String {
    let path = uri_to_path(fileuri).unwrap_or_default();
    match path.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => path[..i].to_string(),
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, host: &str, port: u16) -> PhpServer {
        PhpServer {
            name: name.into(),
            host: host.into(),
            port,
            ..Default::default()
        }
    }

    #[test]
    fn routes_by_launch_key_server_and_local_file() {
        let settings = PhpDebugSettings::default();
        let info = RequestInfo::default();
        let keys = vec!["RUSTPHP-1".to_string()];
        let servers = vec![server("docker", "localhost", 8080)];
        assert_eq!(
            route(
                "file:///x.php",
                Some("RUSTPHP-1"),
                &info,
                &keys,
                &servers,
                &settings
            ),
            Route::Launch(0)
        );
        let web = RequestInfo {
            server_name: Some("docker".into()),
            ..Default::default()
        };
        assert_eq!(
            route(
                "file:///var/www/x.php",
                None,
                &web,
                &keys,
                &servers,
                &settings
            ),
            Route::Server(0)
        );
        let by_host = RequestInfo {
            host: Some("localhost".into()),
            port: Some(8080),
            ..Default::default()
        };
        assert_eq!(
            route(
                "file:///var/www/x.php",
                None,
                &by_host,
                &keys,
                &servers,
                &settings
            ),
            Route::Server(0)
        );
        // A container's `php -S 0.0.0.0:8080` published on localhost:8080
        // reports its bind; the Host header names the configured server.
        let published = RequestInfo {
            host: Some("0.0.0.0".into()),
            port: Some(80),
            http_host: super::super::parse_http_host("LOCALHOST:8080"),
            ..Default::default()
        };
        assert_eq!(
            route(
                "file:///var/www/x.php",
                None,
                &published,
                &keys,
                &servers,
                &settings
            ),
            Route::Server(0)
        );
        assert_eq!(
            super::super::parse_http_host("[::1]:9000"),
            Some(("::1".into(), Some(9000)))
        );
        assert_eq!(
            super::super::parse_http_host("example.test"),
            Some(("example.test".into(), None))
        );
        let script = std::env::temp_dir().join("rustphp-route-test.php");
        std::fs::write(&script, "<?php").unwrap();
        let uri = super::super::mapping::path_to_uri(&script.to_string_lossy());
        assert_eq!(
            route(&uri, None, &info, &keys, &servers, &settings),
            Route::Local
        );
        let _ = std::fs::remove_file(&script);
        assert_eq!(
            route(
                "file:///srv/unknown.php",
                None,
                &info,
                &keys,
                &servers,
                &settings
            ),
            Route::Ask
        );
        let ignoring = PhpDebugSettings {
            ignore_unregistered: true,
            ..Default::default()
        };
        assert_eq!(
            route(
                "file:///srv/unknown.php",
                None,
                &info,
                &keys,
                &servers,
                &ignoring
            ),
            Route::Ignore
        );
    }

    #[test]
    fn first_line_rules_and_suggested_root() {
        let mut settings = PhpDebugSettings::default();
        assert!(!break_at_first_line(&settings, true, true));
        assert!(break_at_first_line(&settings, false, true));
        assert!(break_at_first_line(&settings, true, false));
        settings.force_break_no_mapping = false;
        settings.force_break_outside_project = false;
        assert!(!break_at_first_line(&settings, false, false));
        settings.break_at_first_line = true;
        assert!(break_at_first_line(&settings, true, true));
        assert_eq!(
            suggested_remote_root("file:///var/www/html/index.php"),
            "/var/www/html"
        );
        assert_eq!(suggested_remote_root("file:///index.php"), "/");
    }
}
