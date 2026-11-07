//! PHP run configuration options (roadmap §3.1): PHP Script, PHP Built-in Web
//! Server, PHP Web Page and the legacy PHP HTTP Request. The options persist
//! inside [`ConfigurationSpec::php`](crate::configuration_types::ConfigurationSpec)
//! and the process types lower to an ordinary `php …` program command line.
//!
//! The interpreter is a plain executable path (blank: `php` on `PATH`) plus an
//! optional configured-interpreter id; `rustphp_run::php` resolves the id
//! through a narrow lookup trait before launch.
use serde::{Deserialize, Serialize};

/// Default Xdebug 3 client port.
pub const XDEBUG_PORT: u16 = 9003;
/// IDE key sent with `XDEBUG_SESSION` / `xdebug.idekey`.
pub const DEFAULT_IDE_KEY: &str = "RUSTPHP";
/// Default port of a DBGp proxy (`dbgpProxy -i 0.0.0.0:9001`).
pub const DBGP_PROXY_PORT: u16 = 9001;

/// One `-d name=value` interpreter directive.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpDirective {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpOptions {
    /// Id of a configured PHP interpreter (Settings › PHP › CLI Interpreter);
    /// blank uses `ConfigurationSpec::executable`, else `php` on `PATH`.
    pub interpreter_id: String,
    /// `-d` directives, in order, before the configuration's own interpreter options.
    pub directives: Vec<PhpDirective>,
    /// Add the Xdebug 3 debug directives (`xdebug.mode=debug` …). The DBGp
    /// client that listens for them arrives with the debugger (P3).
    pub use_xdebug: bool,
    pub xdebug_port: u16,
    pub ide_key: String,
    /// Artisan: run through Laravel Sail (`vendor/bin/sail artisan …`, the
    /// command runs in the application container).
    pub sail: bool,
    /// Built-in server: document root (blank: the working directory).
    pub document_root: String,
    /// Built-in server: optional router script.
    pub router_script: String,
    /// Built-in server: open its URL in the browser once it listens.
    pub open_in_browser: bool,
    /// Web Page / built-in server: browser profile id (blank: Settings › Web Browsers default).
    pub browser: String,
    /// Web Page / HTTP Request: name of the server (Settings › PHP › Servers, P3).
    pub server_name: String,
    /// Web Page / HTTP Request: base URL of the server (`http://localhost:8000`).
    pub server_url: String,
    /// HTTP Request: method, query string (without `?`) and body.
    pub method: String,
    pub query: String,
    pub body: String,
    /// PHP Remote Debug: legacy proxy `host:port`; superseded by
    /// `proxy_host` / `proxy_port` and read only when those are blank.
    pub proxy_address: String,
    /// PHP Remote Debug: DBGp proxy host (blank: no proxy registration).
    pub proxy_host: String,
    /// PHP Remote Debug: DBGp proxy port (0: [`DBGP_PROXY_PORT`]).
    pub proxy_port: u16,
    /// PHP Remote Debug: IDE key registered with the proxy (blank: `ide_key`).
    pub proxy_ide_key: String,
    /// PHP Remote Debug: accept only connections carrying `ide_key`.
    pub filter_by_ide_key: bool,
    /// PHPUnit / Pest: `--configuration` (blank: the Test Frameworks default / auto).
    pub test_configuration: String,
    /// PHPUnit / Pest: `--bootstrap`.
    pub test_bootstrap: String,
    /// PHPUnit / Pest: `--group` (comma separated).
    pub test_groups: String,
    /// PHPUnit: `--testsuite`.
    pub test_suite: String,
    /// Behat --profile (blank: runtime default).
    pub behat_profile: String,
    /// PHP Console Command: the framework console (`artisan`, `symfony`,
    /// `wp-cli`, `drush`, `magento`; blank: `console_script` as given).
    pub console_tool: String,
    /// PHP Console Command: the console script or program (blank: the
    /// tool's default, see [`console_default`]).
    pub console_script: String,
}

impl Default for PhpOptions {
    fn default() -> Self {
        Self {
            interpreter_id: String::new(),
            directives: Vec::new(),
            use_xdebug: false,
            xdebug_port: XDEBUG_PORT,
            ide_key: DEFAULT_IDE_KEY.into(),
            sail: false,
            document_root: String::new(),
            router_script: String::new(),
            open_in_browser: false,
            browser: String::new(),
            server_name: String::new(),
            server_url: "http://localhost:8000".into(),
            method: "GET".into(),
            query: String::new(),
            body: String::new(),
            proxy_address: String::new(),
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_ide_key: String::new(),
            filter_by_ide_key: true,
            test_configuration: String::new(),
            test_bootstrap: String::new(),
            test_groups: String::new(),
            test_suite: String::new(),
            behat_profile: String::new(),
            console_tool: String::new(),
            console_script: String::new(),
        }
    }
}

/// The framework consoles of the PHP Console Command configuration:
/// `(id, display name, default script)`.
pub const CONSOLE_TOOLS: &[(&str, &str, &str)] = &[
    ("artisan", "Laravel Artisan", "artisan"),
    ("symfony", "Symfony Console", "bin/console"),
    ("wp-cli", "WP-CLI", "wp"),
    ("drush", "Drush", "vendor/bin/drush"),
    ("magento", "Magento CLI", "bin/magento"),
];

/// The default console script of tool `id` (blank for unknown tools).
pub fn console_default(id: &str) -> &'static str {
    CONSOLE_TOOLS
        .iter()
        .find(|(tool, _, _)| *tool == id)
        .map_or("", |(_, _, script)| script)
}

/// How a console script runs: through `php` (a PHP file, a Phar or a
/// `#!…php` script) or as a program (`wp` / `drush` on `PATH`).
pub fn console_runs_with_php(script: &std::path::Path) -> bool {
    if !script.is_file() {
        return false;
    }
    if script
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("php") || e.eq_ignore_ascii_case("phar"))
    {
        return true;
    }
    let mut head = [0u8; 128];
    let n = std::fs::File::open(script)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .unwrap_or(0);
    let head = String::from_utf8_lossy(&head[..n]);
    let first = head.lines().next().unwrap_or("");
    // `#!/usr/bin/env php`, or a PHP file without a shebang (`artisan`).
    first.contains("php") || head.contains("<?php")
}

/// How Xdebug starts a session for the launched process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XdebugStart {
    /// CLI scripts: debug every request (`start_with_request=yes`).
    Always,
    /// Web servers: only requests carrying the `XDEBUG_SESSION` trigger.
    Trigger,
}

impl PhpOptions {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The `-d` directive arguments: configured directives, then the Xdebug ones.
    pub fn directive_arguments(&self, start: XdebugStart) -> Vec<String> {
        let mut args: Vec<String> = self
            .directives
            .iter()
            .filter(|directive| !directive.name.trim().is_empty())
            .map(|directive| format!("-d{}={}", directive.name.trim(), directive.value))
            .collect();
        if self.use_xdebug {
            args.extend(self.xdebug_directives(start));
        }
        args
    }

    /// Xdebug 3 directives for a debug session on `xdebug_port`.
    pub fn xdebug_directives(&self, start: XdebugStart) -> Vec<String> {
        let port = if self.xdebug_port == 0 {
            XDEBUG_PORT
        } else {
            self.xdebug_port
        };
        let key = if self.ide_key.trim().is_empty() {
            DEFAULT_IDE_KEY
        } else {
            self.ide_key.trim()
        };
        vec![
            "-dxdebug.mode=debug".into(),
            format!(
                "-dxdebug.start_with_request={}",
                match start {
                    XdebugStart::Always => "yes",
                    XdebugStart::Trigger => "trigger",
                }
            ),
            "-dxdebug.client_host=127.0.0.1".into(),
            format!("-dxdebug.client_port={port}"),
            format!("-dxdebug.idekey={key}"),
        ]
    }

    pub fn validate(&self) -> Result<(), String> {
        for directive in &self.directives {
            let name = directive.name.trim();
            if name.is_empty() && !directive.value.is_empty() {
                return Err("Every -d directive needs a name".into());
            }
            if name.contains('=') || name.contains(char::is_whitespace) {
                return Err(format!("Invalid PHP directive name: {name}"));
            }
        }
        if self.use_xdebug && self.ide_key.contains(char::is_whitespace) {
            return Err("The Xdebug IDE key cannot contain spaces".into());
        }
        Ok(())
    }

    /// The DBGp proxy (`host:port`) a Remote Debug configuration registers
    /// with: `proxy_host` / `proxy_port`, else the legacy `proxy_address`,
    /// else none.
    pub fn proxy_endpoint(&self) -> Option<String> {
        let host = self.proxy_host.trim();
        if !host.is_empty() {
            let port = if self.proxy_port == 0 {
                DBGP_PROXY_PORT
            } else {
                self.proxy_port
            };
            return Some(format!("{host}:{port}"));
        }
        let legacy = self.proxy_address.trim();
        if legacy.is_empty() {
            return None;
        }
        match legacy.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok() => {
                Some(legacy.to_string())
            }
            Some(_) => None,
            None => Some(format!("{legacy}:{DBGP_PROXY_PORT}")),
        }
    }

    /// The IDE key registered with the DBGp proxy: `proxy_ide_key`, else the
    /// configuration's own `ide_key`.
    pub fn proxy_registration_key(&self) -> &str {
        let key = self.proxy_ide_key.trim();
        if key.is_empty() {
            self.ide_key.trim()
        } else {
            key
        }
    }

    /// Problems of the PHP Remote Debug fields (IDE key filter and DBGp proxy).
    pub fn validate_remote_debug(&self) -> Result<(), String> {
        if self.filter_by_ide_key && self.ide_key.trim().is_empty() {
            return Err("Specify the IDE key to filter debug connections by".into());
        }
        if self.ide_key.contains(char::is_whitespace) {
            return Err("The Xdebug IDE key cannot contain spaces".into());
        }
        let host = self.proxy_host.trim();
        if host.contains(char::is_whitespace) || host.contains('/') {
            return Err("Specify the DBGp proxy host name or address".into());
        }
        if host.is_empty() && self.proxy_port != 0 {
            return Err("Specify the DBGp proxy host for its port".into());
        }
        if self.proxy_ide_key.contains(char::is_whitespace) {
            return Err("The DBGp proxy IDE key cannot contain spaces".into());
        }
        if self.proxy_endpoint().is_some() && self.proxy_registration_key().is_empty() {
            return Err("Specify the IDE key to register with the DBGp proxy".into());
        }
        Ok(())
    }

    /// `server_url` without a trailing slash (`http://localhost:8000`).
    pub fn base_url(&self) -> String {
        let base = self.server_url.trim();
        let base = if base.is_empty() {
            "http://localhost"
        } else {
            base
        };
        base.trim_end_matches('/').to_string()
    }
}

/// `http://host:port/` of a built-in server (`0.0.0.0`/`::` are opened as `localhost`).
pub fn server_url(host: &str, port: u16) -> String {
    let host = match host.trim() {
        "" | "0.0.0.0" | "::" | "[::]" => "localhost",
        other => other,
    };
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{port}/")
    } else {
        format!("http://{host}:{port}/")
    }
}

/// Joins a server's base URL and a start path (`/index.php`, `index.php` or a full URL).
pub fn join_url(base: &str, path: &str) -> String {
    let path = path.trim();
    if path.starts_with("http://") || path.starts_with("https://") {
        return path.to_string();
    }
    let base = base.trim_end_matches('/');
    if path.is_empty() {
        format!("{base}/")
    } else {
        format!("{base}/{}", path.trim_start_matches('/'))
    }
}

/// Is `path` a PHP source file the ▶ gutter and "Run 'file.php'" can run?
pub fn is_php_script(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "php" | "phtml" | "php3" | "php4" | "php5" | "php7" | "php8"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_proxy_address_roundtrips_without_breaking_old_php_configs() {
        let old: PhpOptions = serde_json::from_str("{}").unwrap();
        assert!(old.proxy_address.is_empty());
        assert_eq!(old.proxy_endpoint(), None);
        let configured = PhpOptions {
            proxy_address: "debug-proxy:9001".into(),
            ide_key: "TEAM".into(),
            ..Default::default()
        };
        let restored: PhpOptions =
            serde_json::from_str(&serde_json::to_string(&configured).unwrap()).unwrap();
        assert_eq!(restored, configured);
        // The legacy host:port still registers until the new fields are set.
        assert_eq!(
            restored.proxy_endpoint().as_deref(),
            Some("debug-proxy:9001")
        );
        assert_eq!(restored.proxy_registration_key(), "TEAM");
    }

    #[test]
    fn remote_debug_proxy_fields_persist_and_resolve_defaults() {
        let configured = PhpOptions {
            proxy_host: "proxy.internal".into(),
            proxy_port: 9010,
            proxy_ide_key: "team-ada".into(),
            ide_key: "ADA".into(),
            filter_by_ide_key: false,
            ..Default::default()
        };
        let json = serde_json::to_string(&configured).unwrap();
        let restored: PhpOptions = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, configured);
        assert_eq!(
            restored.proxy_endpoint().as_deref(),
            Some("proxy.internal:9010")
        );
        assert_eq!(restored.proxy_registration_key(), "team-ada");
        // Explicit fields win over a stale legacy address; port 0 is the default.
        let defaults = PhpOptions {
            proxy_host: " proxy ".into(),
            proxy_address: "old:9999".into(),
            ..Default::default()
        };
        assert_eq!(defaults.proxy_endpoint().as_deref(), Some("proxy:9001"));
        assert_eq!(defaults.proxy_registration_key(), DEFAULT_IDE_KEY);
        let bare_legacy = PhpOptions {
            proxy_address: "legacy-host".into(),
            ..Default::default()
        };
        assert_eq!(
            bare_legacy.proxy_endpoint().as_deref(),
            Some("legacy-host:9001")
        );
        let bad_legacy = PhpOptions {
            proxy_address: "host:notaport".into(),
            ..Default::default()
        };
        assert_eq!(bad_legacy.proxy_endpoint(), None);
        // Older JSON without the new fields deserializes to the defaults.
        let old: PhpOptions = serde_json::from_str(r#"{"proxy_address":"p:1"}"#).unwrap();
        assert!(old.proxy_host.is_empty() && old.proxy_port == 0);
        assert!(old.proxy_ide_key.is_empty());
    }

    #[test]
    fn remote_debug_validation_covers_filter_and_proxy_fields() {
        let mut options = PhpOptions::default();
        assert!(options.validate_remote_debug().is_ok());
        options.ide_key.clear();
        assert!(options.validate_remote_debug().is_err());
        options.filter_by_ide_key = false;
        assert!(options.validate_remote_debug().is_ok());
        options.proxy_host = "proxy".into();
        // No IDE key at all: nothing could be registered.
        assert!(options.validate_remote_debug().is_err());
        options.proxy_ide_key = "team".into();
        assert!(options.validate_remote_debug().is_ok());
        options.proxy_ide_key = "team key".into();
        assert!(options.validate_remote_debug().is_err());
        options.proxy_ide_key = "team".into();
        options.proxy_host = "bad host".into();
        assert!(options.validate_remote_debug().is_err());
        options.proxy_host.clear();
        options.proxy_port = 9001;
        assert!(options.validate_remote_debug().is_err());
        options.proxy_port = 0;
        options.ide_key = "A B".into();
        assert!(options.validate_remote_debug().is_err());
    }

    #[test]
    fn xdebug_directives_follow_the_start_mode() {
        let options = PhpOptions {
            use_xdebug: true,
            directives: vec![PhpDirective {
                name: "memory_limit".into(),
                value: "1G".into(),
            }],
            ..Default::default()
        };
        assert_eq!(
            options.directive_arguments(XdebugStart::Always),
            [
                "-dmemory_limit=1G",
                "-dxdebug.mode=debug",
                "-dxdebug.start_with_request=yes",
                "-dxdebug.client_host=127.0.0.1",
                "-dxdebug.client_port=9003",
                "-dxdebug.idekey=RUSTPHP"
            ]
        );
        assert!(options
            .directive_arguments(XdebugStart::Trigger)
            .contains(&"-dxdebug.start_with_request=trigger".to_string()));
    }

    #[test]
    fn urls_and_validation() {
        assert_eq!(server_url("0.0.0.0", 8080), "http://localhost:8080/");
        assert_eq!(server_url("::1", 8080), "http://[::1]:8080/");
        assert_eq!(
            join_url("http://localhost:8000/", "/a/b.php"),
            "http://localhost:8000/a/b.php"
        );
        assert_eq!(join_url("http://h", ""), "http://h/");
        assert_eq!(join_url("http://h", "https://x/y"), "https://x/y");
        let bad = PhpOptions {
            directives: vec![PhpDirective {
                name: "a b".into(),
                value: "1".into(),
            }],
            ..Default::default()
        };
        assert!(bad.validate().is_err());
        assert!(is_php_script(std::path::Path::new("/p/index.PHP")));
        assert!(!is_php_script(std::path::Path::new("/p/main.py")));
    }

    use crate::configuration_types::{php_script_config, ConfigurationSpec, ConfigurationType};
    use crate::{RunConfig, RunConfigKind, RunConfigStore};
    use std::path::{Path, PathBuf};

    fn program(cfg: &RunConfig) -> (PathBuf, Vec<String>) {
        match &cfg.kind {
            RunConfigKind::Program { program, args } => (program.clone(), args.clone()),
            other => panic!("not a program: {other:?}"),
        }
    }

    #[test]
    fn php_console_command_lines() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::write(
            dir.path().join("bin/console"),
            "#!/usr/bin/env php\n<?php\n",
        )
        .unwrap();
        let cfg = RunConfig {
            working_dir: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpConsole);
        spec.target = "cache:clear".into();
        spec.arguments = vec!["--env=prod".into()];
        match spec.materialize(&cfg).unwrap().kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, PathBuf::from("php"));
                assert_eq!(args, ["bin/console", "cache:clear", "--env=prod"]);
            }
            other => panic!("{other:?}"),
        }
        // WP-CLI from PATH.
        spec.php.console_tool = "wp-cli".into();
        spec.target = "plugin list".into();
        spec.arguments.clear();
        match spec.materialize(&cfg).unwrap().kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, PathBuf::from("wp"));
                assert_eq!(args, ["plugin", "list"]);
            }
            other => panic!("{other:?}"),
        }
        assert!(console_runs_with_php(&dir.path().join("bin/console")));
        assert!(!console_runs_with_php(&dir.path().join("missing")));
        assert_eq!(console_default("drush"), "vendor/bin/drush");
    }

    #[test]
    fn php_script_command_line() {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpScript);
        spec.target = "bin/tool.php".into();
        spec.arguments = vec!["--name".into(), "a b".into()];
        spec.php.directives.push(PhpDirective {
            name: "display_errors".into(),
            value: "stderr".into(),
        });
        let base = RunConfig {
            interpreter_options: "-n -d memory_limit=-1".into(),
            parameters: "extra".into(),
            ..Default::default()
        };
        let lowered = spec.materialize(&base).unwrap();
        let (php, args) = program(&lowered);
        assert_eq!(php, PathBuf::from("php"), "php on PATH by default");
        assert_eq!(
            args,
            [
                "-ddisplay_errors=stderr",
                "-n",
                "-d",
                "memory_limit=-1",
                "bin/tool.php",
                "--name",
                "a b"
            ]
        );
        assert_eq!(
            lowered.parameters, "extra",
            "parameters follow the type arguments"
        );
        assert!(!lowered.add_content_roots);
        spec.executable = "/opt/php84/bin/php".into();
        spec.php.use_xdebug = true;
        let (php, args) = program(&spec.materialize(&base).unwrap());
        assert_eq!(php, PathBuf::from("/opt/php84/bin/php"));
        assert!(args.contains(&"-dxdebug.mode=debug".to_string()));
        assert!(args.contains(&"-dxdebug.start_with_request=yes".to_string()));
        spec.target.clear();
        assert!(spec.validate().is_err(), "a script is required");
    }

    #[test]
    fn builtin_server_command_line() {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpBuiltInServer);
        assert_eq!((spec.host.as_str(), spec.port), ("localhost", 8000));
        let (_, args) = program(&spec.materialize(&RunConfig::default()).unwrap());
        assert_eq!(args, ["-S", "localhost:8000"]);
        spec.host = "0.0.0.0".into();
        spec.port = 8080;
        spec.php.document_root = "public".into();
        spec.php.router_script = "router.php".into();
        spec.php.use_xdebug = true;
        spec.php.xdebug_port = 9000;
        let (_, args) = program(&spec.materialize(&RunConfig::default()).unwrap());
        assert_eq!(
            args,
            [
                "-dxdebug.mode=debug",
                "-dxdebug.start_with_request=trigger",
                "-dxdebug.client_host=127.0.0.1",
                "-dxdebug.client_port=9000",
                "-dxdebug.idekey=RUSTPHP",
                "-S",
                "0.0.0.0:8080",
                "-t",
                "public",
                "router.php"
            ]
        );
        spec.host = "::1".into();
        let (_, args) = program(&spec.materialize(&RunConfig::default()).unwrap());
        assert!(args.contains(&"[::1]:8080".to_string()));
        spec.port = 0;
        assert!(spec.validate().is_err());
    }

    #[test]
    fn web_page_and_http_request_are_special() {
        for kind in [
            ConfigurationType::PhpWebPage,
            ConfigurationType::PhpHttpRequest,
        ] {
            assert!(kind.special() && kind.is_php());
            let mut spec = ConfigurationSpec::new(kind);
            assert!(spec.validate().is_ok());
            spec.php.server_url = "ftp://x".into();
            assert!(spec.validate().is_err());
        }
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpHttpRequest);
        spec.php.method = "PO ST".into();
        assert!(spec.validate().is_err());
    }

    #[test]
    fn php_configurations_survive_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut store = RunConfigStore::default();
        let mut server =
            crate::configuration_types::new_config(ConfigurationType::PhpBuiltInServer, root, &[]);
        let spec = server.type_options.as_mut().unwrap();
        spec.port = 8123;
        spec.php.document_root = "public".into();
        spec.php.open_in_browser = true;
        spec.php.directives.push(PhpDirective {
            name: "error_reporting".into(),
            value: "E_ALL".into(),
        });
        let mut page =
            crate::configuration_types::new_config(ConfigurationType::PhpWebPage, root, &[]);
        page.type_options.as_mut().unwrap().target = "/admin/index.php".into();
        let mut script = php_script_config(&root.join("index.php"));
        script.temporary = false;
        store.configs = vec![server, page, script];
        store.save(root).unwrap();
        let text = std::fs::read_to_string(RunConfigStore::path_for(root)).unwrap();
        assert!(text.contains("\"php_built_in_server\""), "{text}");
        assert!(text.contains("\"document_root\": \"public\""), "{text}");
        let loaded = RunConfigStore::load(root);
        assert_eq!(loaded.configs, store.configs);
        assert_eq!(loaded.configs[2].name, "index.php");
        // A Python configuration does not grow a `php` entry.
        let python =
            serde_json::to_value(ConfigurationSpec::new(ConfigurationType::Python)).unwrap();
        assert!(python.get("php").is_none());
    }

    #[test]
    fn gutter_configurations_reuse_the_same_script() {
        let root = Path::new("/project");
        let a = php_script_config(&root.join("web/index.php"));
        let mut b = a.clone();
        b.name = "other".into();
        assert!(a.same_target(&b, root));
        let c = php_script_config(&root.join("web/other.php"));
        assert!(!a.same_target(&c, root));
        assert_eq!(a.working_dir.as_deref(), Some(root.join("web").as_path()));
        assert!(a.temporary);
    }
}
