//! Starting PHP under the debugger: the Xdebug 3 / Xdebug 2 / Zend Debugger
//! directives and environment for CLI scripts, the built-in server, Composer
//! scripts and (through [`DebugEnvironment`]) test runners, plus the client
//! host remote interpreters must connect back to.

use std::path::{Path, PathBuf};

/// Default DBGp port of Xdebug 3 (Xdebug 2 used 9000).
pub const XDEBUG_PORT: u16 = 9003;
pub const XDEBUG2_PORT: u16 = 9000;

pub use rustphp_project::php::model::DebuggerKind;

/// What to add to a PHP process so that it connects to the IDE.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugEnvironment {
    /// `-d…` arguments for the `php` command line (before the script).
    pub php_args: Vec<String>,
    /// Environment variables (also reach PHP started by tools such as
    /// Composer, PHPUnit or Pest, which cannot take `-d` arguments).
    pub env: Vec<(String, String)>,
}

/// The directives connecting a `kind` engine to `client_host:client_port`
/// with `idekey`. `load_extension` adds `-dzend_extension=…` for an
/// installed but not enabled Xdebug.
pub fn debug_environment(
    kind: DebuggerKind,
    client_host: &str,
    client_port: u16,
    idekey: &str,
    load_extension: Option<&str>,
) -> DebugEnvironment {
    let mut php_args = Vec::new();
    if let Some(extension) = load_extension {
        php_args.push(format!("-dzend_extension={extension}"));
    }
    let mut env = Vec::new();
    match kind {
        DebuggerKind::Xdebug3 => {
            php_args.extend([
                "-dxdebug.mode=debug".to_string(),
                "-dxdebug.start_with_request=yes".to_string(),
                format!("-dxdebug.client_host={client_host}"),
                format!("-dxdebug.client_port={client_port}"),
                format!("-dxdebug.idekey={idekey}"),
            ]);
            env.extend([
                ("XDEBUG_MODE".to_string(), "debug".to_string()),
                (
                    "XDEBUG_CONFIG".to_string(),
                    format!(
                        "client_host={client_host} client_port={client_port} idekey={idekey} start_with_request=yes"
                    ),
                ),
                ("XDEBUG_SESSION".to_string(), idekey.to_string()),
            ]);
        }
        DebuggerKind::Xdebug2 => {
            php_args.extend([
                "-dxdebug.remote_enable=1".to_string(),
                "-dxdebug.remote_autostart=1".to_string(),
                "-dxdebug.remote_connect_back=0".to_string(),
                format!("-dxdebug.remote_host={client_host}"),
                format!("-dxdebug.remote_port={client_port}"),
                format!("-dxdebug.idekey={idekey}"),
            ]);
            env.push((
                "XDEBUG_CONFIG".to_string(),
                format!("remote_enable=1 remote_autostart=1 remote_connect_back=0 remote_host={client_host} remote_port={client_port} idekey={idekey}"),
            ));
        }
        DebuggerKind::ZendDebugger => {
            php_args.extend([
                format!(
                    "-dzend_debugger.allow_hosts={}",
                    zend_allow_hosts(client_host)
                ),
                "-dzend_debugger.expose_remotely=always".to_string(),
            ]);
            env.push((
                "QUERY_STRING".to_string(),
                format!(
                    "start_debug=1&debug_host={client_host}&debug_port={client_port}&debug_stop=1"
                ),
            ));
        }
    }
    // Composer restarts PHP without Xdebug unless allowed.
    env.push(("COMPOSER_ALLOW_XDEBUG".to_string(), "1".to_string()));
    DebugEnvironment { php_args, env }
}

pub use rustphp_run::php::debug_connection::zend_allow_hosts;

/// The host a remote interpreter reaches the IDE on.
pub fn client_host_for(target: &rustphp_project::php::PhpTarget) -> &'static str {
    rustphp_run::php::debug_connection::client_host_for(target)
}

/// `-dzend_extension=xdebug` when `php` has no Xdebug loaded but the
/// extension is installed in its extension directory (Xdebug kept disabled
/// for normal runs). `None` when it is loaded already or not installed.
pub fn xdebug_extension_to_load(php: &Path) -> Option<String> {
    let output = std::process::Command::new(php)
        .args([
            "-r",
            "echo extension_loaded('xdebug') ? 'loaded' : ini_get('extension_dir');",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text == "loaded" || text.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(&text).join("xdebug.so");
    candidate.exists().then(|| "xdebug".to_string())
}

/// Whether `php` can debug at all (loaded or loadable Xdebug).
pub fn xdebug_available(php: &Path) -> bool {
    let output = std::process::Command::new(php)
        .args([
            "-r",
            "echo extension_loaded('xdebug') ? 'loaded' : ini_get('extension_dir');",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match output {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            text == "loaded" || (!text.is_empty() && Path::new(&text).join("xdebug.so").exists())
        }
        Err(_) => false,
    }
}

/// The "Install Xdebug" hint shown when a debug session cannot start.
pub const INSTALL_XDEBUG_HINT: &str = "Xdebug is not installed for this interpreter: install it \
     (Debian/Ubuntu `apt install php-xdebug`, macOS `pecl install xdebug`, Docker \
     `pecl install xdebug && docker-php-ext-enable xdebug`) and debug again.";

/// `serverName` of `PHP_IDE_CONFIG` (`serverName=docker`).
pub fn server_name_from_ide_config(value: &str) -> Option<String> {
    value.split([',', ';', ' ']).find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key.trim() == "serverName")
            .then(|| value.trim().trim_matches('"').to_string())
            .filter(|v| !v.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdebug3_directives_and_environment() {
        let env = debug_environment(
            DebuggerKind::Xdebug3,
            "127.0.0.1",
            9003,
            "RUSTPHP-1",
            Some("xdebug"),
        );
        assert_eq!(
            env.php_args,
            [
                "-dzend_extension=xdebug",
                "-dxdebug.mode=debug",
                "-dxdebug.start_with_request=yes",
                "-dxdebug.client_host=127.0.0.1",
                "-dxdebug.client_port=9003",
                "-dxdebug.idekey=RUSTPHP-1",
            ]
        );
        assert!(env.env.contains(&("XDEBUG_MODE".into(), "debug".into())));
        assert!(env
            .env
            .iter()
            .any(|(k, v)| k == "XDEBUG_CONFIG" && v.contains("client_port=9003")));
        let x2 = debug_environment(
            DebuggerKind::Xdebug2,
            "host.docker.internal",
            9000,
            "K",
            None,
        );
        assert!(x2
            .php_args
            .contains(&"-dxdebug.remote_port=9000".to_string()));
        assert!(x2
            .php_args
            .contains(&"-dxdebug.remote_host=host.docker.internal".to_string()));
        // The engine takes IP/CIDR lists only (real Zend Debugger 9.2 rejects names).
        assert_eq!(zend_allow_hosts("127.0.0.1"), "127.0.0.1/32");
        assert_eq!(zend_allow_hosts("::1"), "::1/128");
        let docker = debug_environment(
            DebuggerKind::ZendDebugger,
            "host.docker.internal",
            10137,
            "K",
            None,
        );
        assert!(docker.php_args.contains(
            &"-dzend_debugger.allow_hosts=127.0.0.1/32,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16"
                .to_string()
        ));
        let zend = debug_environment(DebuggerKind::ZendDebugger, "127.0.0.1", 10137, "K", None);
        assert!(zend
            .env
            .iter()
            .any(|(k, v)| k == "QUERY_STRING" && v.contains("debug_port=10137")));
    }

    #[test]
    fn server_name_is_read_from_php_ide_config() {
        assert_eq!(
            server_name_from_ide_config("serverName=docker").as_deref(),
            Some("docker")
        );
        assert_eq!(
            server_name_from_ide_config("a=b, serverName=\"web\"").as_deref(),
            Some("web")
        );
        assert_eq!(server_name_from_ide_config("serverName="), None);
        assert_eq!(server_name_from_ide_config(""), None);
    }

    #[test]
    fn docker_interpreters_connect_back_through_the_docker_host() {
        let docker = rustphp_project::php::PhpTarget::Docker(Default::default());
        assert_eq!(client_host_for(&docker), "host.docker.internal");
        assert_eq!(
            client_host_for(&rustphp_project::php::PhpTarget::Local),
            "127.0.0.1"
        );
    }
}
