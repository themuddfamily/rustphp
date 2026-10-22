//! Deployment-server linking for SSH PHP interpreters: an SFTP or rsync
//! server supplies the host, port, user, key and path mappings, and its
//! password safe entry is the one the interpreter authenticates with.

use crate::config::{Server, ServerKind};
use crate::paths::{mapping_local_root, mapping_remote_root};
use rustphp_project::php::{PathMapping, SshAuth, SshTarget};
use std::path::Path;

/// The SSH target and path mappings of a deployment server, or `None` for
/// servers without SSH (local folders, FTP).
pub fn ssh_target_from_server(
    server: &Server,
    project_root: &Path,
) -> Option<(SshTarget, Vec<PathMapping>)> {
    let (host, port, user, key_file) = match &server.kind {
        ServerKind::Sftp {
            host,
            port,
            user,
            key_file,
        } => (host, *port, user, key_file.clone()),
        ServerKind::Rsync { host, user, port } => (host, *port, user, None),
        _ => return None,
    };
    let options = &server.options;
    let auth = match (options.ssh_auth.as_str(), key_file) {
        ("password", _) => SshAuth::Password,
        (_, Some(key_file)) => SshAuth::KeyPair { key_file },
        _ => SshAuth::Agent,
    };
    let non_empty = |value: &str| (!value.trim().is_empty()).then(|| value.trim().to_string());
    let target = SshTarget {
        host: host.clone(),
        port,
        user: user.clone(),
        auth,
        deployment_server: Some(server.name.clone()),
        ssh_config_file: non_empty(&options.ssh_config_file).map(Into::into),
        jump_host: non_empty(&options.jump_host),
    };
    let mappings = server
        .effective_mappings()
        .iter()
        .map(|mapping| {
            PathMapping::new(
                mapping_local_root(project_root, mapping),
                mapping_remote_root(server, mapping),
            )
        })
        .collect();
    Some((target, mappings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Mapping;
    use std::path::PathBuf;

    #[test]
    fn sftp_servers_become_ssh_interpreter_targets() {
        let mut server = Server::new(
            "staging",
            ServerKind::Sftp {
                host: "staging.example.com".into(),
                port: 2222,
                user: "deploy".into(),
                key_file: Some("/home/u/.ssh/id_ed25519".into()),
            },
            "/var/www/app",
        );
        server.mappings = vec![Mapping::new("", "/"), Mapping::new("public", "htdocs")];
        server.options.jump_host = "bastion".into();
        let (target, mappings) = ssh_target_from_server(&server, Path::new("/home/u/app")).unwrap();
        assert_eq!(target.destination(), "deploy@staging.example.com");
        assert_eq!(target.port, 2222);
        assert_eq!(target.deployment_server.as_deref(), Some("staging"));
        assert_eq!(target.jump_host.as_deref(), Some("bastion"));
        assert_eq!(
            target.auth,
            SshAuth::KeyPair {
                key_file: "/home/u/.ssh/id_ed25519".into()
            }
        );
        // The interpreter and the server share one password safe entry.
        assert_eq!(
            target.credential_key(),
            "deployment/sftp://deploy@staging.example.com:2222"
        );
        assert_eq!(
            mappings,
            [
                PathMapping::new(PathBuf::from("/home/u/app"), "/var/www/app"),
                PathMapping::new(PathBuf::from("/home/u/app/public"), "/var/www/app/htdocs"),
            ]
        );
        let local = Server::local("folder", "/srv");
        assert!(ssh_target_from_server(&local, Path::new("/home/u/app")).is_none());
    }
}
