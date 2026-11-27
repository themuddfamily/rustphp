//! Deployment servers as PHP Servers (Settings › PHP › Servers): a deployment
//! server with a web URL is offered to Web Page runs and to Xdebug routing
//! under its deployment name (`PHP_IDE_CONFIG="serverName=<name>"`), with its
//! deployment path mappings reused as debugger path mappings. Derived servers
//! are never persisted to `.rustphp/php.xml`; an explicitly configured PHP
//! server with the same name wins.

use std::path::Path;

use rustphp_project::php::project_settings::PROJECT_DIR_MACRO;
use rustphp_project::php::{PhpServer, PhpServerDebugger};

use crate::config::{DeploymentConfig, Server};
use crate::paths::{mapping_local_root, mapping_remote_root};

/// Host and port of a deployment web URL (`https://example.com` → `("example.com", 443)`).
pub fn web_host_port(web_url: &str) -> Option<(String, u16)> {
    let url = web_url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    if authority.is_empty() {
        return None;
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        (host.to_string(), tail.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host.to_string(), Some(port)),
            None => (authority.to_string(), None),
        }
    };
    if host.is_empty() {
        return None;
    }
    let port = match port {
        Some(port) => port.parse::<u16>().ok().filter(|p| *p != 0)?,
        None => default_port,
    };
    Some((host, port))
}

/// The PHP server a deployment server provides, or `None` without a web URL.
pub fn php_server(server: &Server, project_root: &Path) -> Option<PhpServer> {
    let (host, port) = web_host_port(server.web_url.as_deref()?)?;
    let mappings = server
        .effective_mappings()
        .iter()
        .map(|mapping| {
            let local = mapping.local.trim();
            // Rooted (Windows: driveless `\\x`, on the project's drive) counts as absolute.
            let local = if Path::new(local).has_root() {
                mapping_local_root(project_root, mapping)
                    .to_string_lossy()
                    .into_owned()
            } else {
                let relative = local
                    .split(['/', '\\'])
                    .filter(|segment| !segment.is_empty() && *segment != ".")
                    .collect::<Vec<_>>()
                    .join("/");
                if relative.is_empty() {
                    PROJECT_DIR_MACRO.to_string()
                } else {
                    format!("{PROJECT_DIR_MACRO}/{relative}")
                }
            };
            (local, server_path(server, mapping))
        })
        .filter(|(_, remote)| !remote.trim().is_empty())
        .collect::<Vec<_>>();
    Some(PhpServer {
        name: server.name.clone(),
        host,
        port,
        debugger: PhpServerDebugger::Xdebug,
        use_path_mappings: !mappings.is_empty(),
        mappings,
    })
}

/// The path the web server sees for a mapping: for a local or mounted
/// folder that is the folder itself joined with the (folder-relative)
/// deployment path, never the relative `.`; for remote servers the remote
/// path as deployed.
fn server_path(server: &Server, mapping: &crate::config::Mapping) -> String {
    let remote = mapping_remote_root(server, mapping);
    match &server.kind {
        // A local server's paths are relative to its folder, `/` included.
        crate::config::ServerKind::Local { root } => {
            let mut path = root.clone();
            for segment in remote.split('/').filter(|s| !s.is_empty() && *s != ".") {
                path.push(segment);
            }
            path.to_string_lossy().into_owned()
        }
        _ => remote,
    }
}

/// All PHP servers the deployment configuration provides, in configuration order.
pub fn php_servers(config: &DeploymentConfig, project_root: &Path) -> Vec<PhpServer> {
    config
        .servers
        .iter()
        .filter_map(|server| php_server(server, project_root))
        .collect()
}

/// Appends the deployment-provided PHP servers whose names are not taken by
/// an explicitly configured PHP server. The result is a working view, not a
/// settings document to save.
pub fn merge_into(configured: &mut Vec<PhpServer>, config: &DeploymentConfig, project_root: &Path) {
    for server in php_servers(config, project_root) {
        if !configured
            .iter()
            .any(|existing| existing.name == server.name)
        {
            configured.push(server);
        }
    }
}

/// `true` when the named PHP server comes from the deployment configuration
/// rather than from Settings › PHP › Servers.
pub fn is_derived(configured: &[PhpServer], config: &DeploymentConfig, name: &str) -> bool {
    !configured.iter().any(|server| server.name == name)
        && config
            .servers
            .iter()
            .any(|server| server.name == name && server.web_url.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::php::remote::map_to_local;

    fn config() -> DeploymentConfig {
        let mut config = DeploymentConfig::default();
        config.upsert_server(
            Server::sftp("staging", "staging.example.com", "deploy", "/var/www/app")
                .with_mapping("", "")
                .with_mapping("public", "/htdocs")
                .with_web_url("https://staging.example.com:8443/"),
        );
        config.upsert_server(Server::sftp(
            "backup",
            "backup.example.com",
            "deploy",
            "/backup",
        ));
        config.upsert_server(
            Server::sftp("docker", "localhost", "www", "/var/www/html")
                .with_web_url("http://localhost:8080"),
        );
        config
    }

    #[test]
    fn local_folder_servers_map_to_the_folder_not_a_relative_dot() {
        // Local folders are absolute host paths (`C:\srv\…` on Windows).
        let (app, site) = if cfg!(windows) {
            (r"C:\srv\app", r"C:\srv\site")
        } else {
            ("/srv/app", "/srv/site")
        };
        let mut config = DeploymentConfig::default();
        config.upsert_server(Server::local("folder", app).with_web_url("http://localhost:8080"));
        config.upsert_server(
            Server::local("nested", site)
                .with_mapping("public", "web")
                .with_web_url("http://localhost:8081"),
        );
        let servers = php_servers(&config, Path::new("/project"));
        assert_eq!(
            servers[0].mappings,
            [(PROJECT_DIR_MACRO.to_string(), app.to_string())]
        );
        assert_eq!(
            servers[1].mappings,
            [(
                format!("{PROJECT_DIR_MACRO}/public"),
                Path::new(site).join("web").to_string_lossy().into_owned()
            )]
        );
    }

    #[test]
    fn web_url_host_and_port_parsing() {
        assert_eq!(
            web_host_port("https://example.com"),
            Some(("example.com".into(), 443))
        );
        assert_eq!(
            web_host_port("http://example.com/app/"),
            Some(("example.com".into(), 80))
        );
        assert_eq!(
            web_host_port("http://user@localhost:8080"),
            Some(("localhost".into(), 8080))
        );
        assert_eq!(
            web_host_port("https://[::1]:9443/x"),
            Some(("::1".into(), 9443))
        );
        assert_eq!(web_host_port("ftp://example.com"), None);
        assert_eq!(web_host_port("http://example.com:0"), None);
        assert_eq!(web_host_port("example.com"), None);
        assert_eq!(web_host_port("http://"), None);
    }

    #[test]
    fn deployment_mappings_become_php_server_mappings() {
        let root = Path::new("/home/dev/app");
        let servers = php_servers(&config(), root);
        assert_eq!(
            servers.len(),
            2,
            "servers without a web URL are not PHP servers"
        );
        let staging = &servers[0];
        assert_eq!(staging.name, "staging");
        assert_eq!(
            (staging.host.as_str(), staging.port),
            ("staging.example.com", 8443)
        );
        assert_eq!(staging.debugger, PhpServerDebugger::Xdebug);
        assert!(staging.use_path_mappings);
        assert_eq!(
            staging.mappings,
            vec![
                ("$PROJECT_DIR$".to_string(), "/var/www/app".to_string()),
                (
                    "$PROJECT_DIR$/public".to_string(),
                    "/var/www/app/htdocs".to_string()
                ),
            ]
        );
        let expanded = staging.path_mappings(root);
        assert_eq!(expanded[1].local, root.join("public"));
        assert_eq!(expanded[1].remote, "/var/www/app/htdocs");
        let docker = &servers[1];
        assert_eq!((docker.host.as_str(), docker.port), ("localhost", 8080));
        assert_eq!(
            docker.mappings,
            vec![("$PROJECT_DIR$".to_string(), "/var/www/html".to_string())],
            "a server without mappings maps the project root to its root path"
        );
    }

    #[test]
    fn incoming_connection_with_deployment_server_name_maps_remote_path_to_local_file() {
        let project = crate::test_util::TempDir::new("php-servers");
        let root = project.path();
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/index.php"), "<?php").unwrap();
        std::fs::write(root.join("bootstrap.php"), "<?php").unwrap();
        let mut servers = vec![PhpServer {
            name: "local".into(),
            host: "localhost".into(),
            port: 80,
            ..Default::default()
        }];
        merge_into(&mut servers, &config(), root);
        assert_eq!(
            servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["local", "staging", "docker"]
        );
        // PHP_IDE_CONFIG="serverName=staging"
        let index = servers
            .iter()
            .position(|server| server.matches(Some("staging"), None, None))
            .unwrap();
        let mappings = servers[index].path_mappings(root);
        assert_eq!(
            map_to_local(&mappings, "/var/www/app/htdocs/index.php"),
            Some(root.join("public/index.php"))
        );
        assert_eq!(
            map_to_local(&mappings, "/var/www/app/bootstrap.php"),
            Some(root.join("bootstrap.php"))
        );
        assert_eq!(map_to_local(&mappings, "/srv/other/index.php"), None);
        // Host/port routing without a server name also reaches the derived server.
        assert_eq!(
            servers.iter().position(|server| server.matches(
                None,
                Some("STAGING.example.com"),
                Some(8443)
            )),
            Some(index)
        );
        assert!(is_derived(&servers[..1], &config(), "staging"));
        assert!(!is_derived(&servers[..1], &config(), "local"));
        assert!(!is_derived(&servers[..1], &config(), "backup"));
    }

    #[test]
    fn explicit_php_server_with_same_name_wins_and_absolute_mappings_are_kept() {
        let root = Path::new(if cfg!(windows) {
            r"C:\home\dev\app"
        } else {
            "/home/dev/app"
        });
        let shared = if cfg!(windows) {
            r"C:\mnt\shared\lib"
        } else {
            "/mnt/shared/lib"
        };
        let mut servers = vec![PhpServer {
            name: "staging".into(),
            host: "custom".into(),
            port: 9000,
            ..Default::default()
        }];
        merge_into(&mut servers, &config(), root);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].host, "custom");
        assert!(!is_derived(&servers, &config(), "staging"));
        let mut config = DeploymentConfig::default();
        config.upsert_server(
            Server::sftp("abs", "abs.test", "deploy", "/srv")
                .with_mapping(shared, "/lib")
                .with_web_url("http://abs.test"),
        );
        let server = php_server(config.server("abs").unwrap(), root).unwrap();
        assert_eq!(
            server.mappings,
            vec![(shared.to_string(), "/srv/lib".to_string())]
        );
        assert_eq!(server.path_mappings(root)[0].local, Path::new(shared));
    }
}
