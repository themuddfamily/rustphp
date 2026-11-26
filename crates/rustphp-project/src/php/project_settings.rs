//! Per-project PHP settings in `.rustphp/php.xml` (shared through VCS):
//! language level, "Synchronize with composer.json" and the project's CLI
//! interpreter, the include path and the PHP runtime extensions. Unknown
//! components and attributes are preserved on save.

use super::language_level::PhpLanguageLevel;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const COMPONENT: &str = "PhpProjectSharedConfiguration";
const INTERPRETER_COMPONENT: &str = "PhpInterpreterSelection";
const INCLUDE_PATH_COMPONENT: &str = "PhpIncludePathManager";
const RUNTIME_COMPONENT: &str = "PhpRuntimeConfiguration";
const SERVERS_COMPONENT: &str = "PhpServers";
const DEBUG_COMPONENT: &str = "PhpDebugGeneral";
/// Prefix of include-path entries inside the project.
pub const PROJECT_DIR_MACRO: &str = "$PROJECT_DIR$";

/// Extensions every PHP build has; always enabled for code insight.
pub const CORE_EXTENSIONS: &[&str] = &[
    "Core",
    "date",
    "hash",
    "json",
    "pcre",
    "random",
    "Reflection",
    "SPL",
    "standard",
];

/// Bundled stub extensions offered in Settings › PHP › PHP Runtime.
pub const KNOWN_EXTENSIONS: &[&str] = &[
    "amqp",
    "apcu",
    "bcmath",
    "bz2",
    "calendar",
    "ctype",
    "curl",
    "dom",
    "exif",
    "fileinfo",
    "filter",
    "ftp",
    "gd",
    "gettext",
    "gmp",
    "iconv",
    "igbinary",
    "imagick",
    "imap",
    "intl",
    "ldap",
    "libxml",
    "mbstring",
    "memcached",
    "mongodb",
    "mysqli",
    "mysqlnd",
    "openssl",
    "pcntl",
    "pcov",
    "PDO",
    "pdo_mysql",
    "pdo_pgsql",
    "pdo_sqlite",
    "pgsql",
    "Phar",
    "posix",
    "readline",
    "redis",
    "session",
    "shmop",
    "SimpleXML",
    "soap",
    "sockets",
    "sodium",
    "sqlite3",
    "swoole",
    "sysvmsg",
    "sysvsem",
    "sysvshm",
    "tidy",
    "tokenizer",
    "xdebug",
    "xml",
    "xmlreader",
    "xmlwriter",
    "xsl",
    "yaml",
    "Zend OPcache",
    "zip",
    "zlib",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpProjectSettings {
    /// The configured level; with `synchronize_with_composer` the detected one
    /// takes precedence while `composer.json` declares `require.php`.
    pub language_level: PhpLanguageLevel,
    pub synchronize_with_composer: bool,
    /// Name of the selected CLI interpreter (shared or project).
    pub interpreter: Option<String>,
    /// Include path entries: absolute, or `$PROJECT_DIR$/…` inside the project.
    pub include_path: Vec<String>,
    /// PHP Runtime overrides: extension → enabled. Extensions without an
    /// override follow detection (interpreter `php -m`, composer `ext-*`).
    pub extensions: BTreeMap<String, bool>,
    /// Custom stub directories (PHP Runtime › Stubs): absolute, or
    /// `$PROJECT_DIR$/…`. Indexed like the bundled stubs, always enabled.
    pub stub_dirs: Vec<String>,
    /// Settings › PHP › Servers.
    pub servers: Vec<PhpServer>,
    /// Settings › PHP › Debug.
    pub debug: PhpDebugSettings,
    document: Element,
}

/// The debugger extension a server uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhpServerDebugger {
    #[default]
    Xdebug,
    ZendDebugger,
}

/// A web server the IDE debugs (Settings › PHP › Servers). Its `name` is
/// the `serverName` of `PHP_IDE_CONFIG`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpServer {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub debugger: PhpServerDebugger,
    pub use_path_mappings: bool,
    /// `(local, remote)`; local may start with `$PROJECT_DIR$`.
    pub mappings: Vec<(String, String)>,
}

impl PhpServer {
    /// Browser base URL for a named PHP server. The server record has no URL
    /// scheme; port 443 implies HTTPS, otherwise preserve an explicit HTTPS
    /// preference from the Web Page configuration.
    pub fn browser_base_url(&self, prefer_https: bool) -> Option<String> {
        let host = self.host.trim();
        if host.is_empty()
            || host
                .chars()
                .any(|ch| ch.is_whitespace() || matches!(ch, '/' | '?' | '#' | '@' | '\\'))
        {
            return None;
        }
        let https = self.port == 443 || prefer_https;
        let scheme = if https { "https" } else { "http" };
        let port = if self.port == 0 {
            if https {
                443
            } else {
                80
            }
        } else {
            self.port
        };
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        Some(format!("{scheme}://{host}:{port}/"))
    }

    /// The path mappings with `$PROJECT_DIR$` expanded.
    pub fn path_mappings(&self, project_root: &Path) -> Vec<super::remote::PathMapping> {
        if !self.use_path_mappings {
            return Vec::new();
        }
        self.mappings
            .iter()
            .filter(|(local, remote)| !local.trim().is_empty() && !remote.trim().is_empty())
            .map(|(local, remote)| {
                let local = match local.strip_prefix(PROJECT_DIR_MACRO) {
                    Some(rest) => project_root.join(rest.trim_start_matches(['/', '\\'])),
                    None => PathBuf::from(local),
                };
                super::remote::PathMapping::new(local, remote.trim())
            })
            .collect()
    }

    /// Whether this server is the one a request reports.
    pub fn matches(
        &self,
        server_name: Option<&str>,
        host: Option<&str>,
        port: Option<u16>,
    ) -> bool {
        if let Some(name) = server_name {
            return self.name == name;
        }
        host.is_some_and(|h| h.eq_ignore_ascii_case(&self.host))
            && port.is_none_or(|p| p == self.port || self.port == 0)
    }
}

/// Settings › PHP › Debug.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpDebugSettings {
    /// Xdebug ports (`9003`, plus `9000` for Xdebug 2).
    pub xdebug_ports: Vec<u16>,
    pub break_at_first_line: bool,
    pub force_break_no_mapping: bool,
    pub force_break_outside_project: bool,
    pub ignore_unregistered: bool,
    pub notify_not_paused: bool,
    pub resolve_breakpoints: bool,
    pub max_connections: usize,
    /// Accept connections from other hosts (Docker, VMs, remote servers).
    pub accept_external: bool,
    /// Zend Debugger port (0: not listening for Zend Debugger).
    pub zend_port: u16,
    /// Step filters: skipped directories (`$PROJECT_DIR$/vendor`) and
    /// functions / methods (`Class::method`).
    pub step_filters: bool,
    pub skipped_paths: Vec<String>,
    pub skipped_functions: Vec<String>,
    /// DBGp proxy (`host:port`) and the IDE key registered there.
    pub proxy_address: String,
    pub proxy_idekey: String,
    /// The server's `xdebug.trigger_value` (Xdebug 3): sent as
    /// `XDEBUG_TRIGGER` with HTTP Client debug / profile requests when set.
    pub trigger_value: String,
}

impl Default for PhpDebugSettings {
    fn default() -> Self {
        Self {
            xdebug_ports: vec![9003],
            break_at_first_line: false,
            force_break_no_mapping: true,
            force_break_outside_project: true,
            ignore_unregistered: false,
            notify_not_paused: true,
            resolve_breakpoints: true,
            max_connections: 5,
            accept_external: true,
            zend_port: 10137,
            step_filters: true,
            skipped_paths: Vec::new(),
            skipped_functions: Vec::new(),
            proxy_address: String::new(),
            proxy_idekey: String::new(),
            trigger_value: String::new(),
        }
    }
}

impl Default for PhpProjectSettings {
    fn default() -> Self {
        Self {
            language_level: PhpLanguageLevel::LATEST,
            synchronize_with_composer: true,
            interpreter: None,
            include_path: Vec::new(),
            extensions: BTreeMap::new(),
            stub_dirs: Vec::new(),
            servers: Vec::new(),
            debug: PhpDebugSettings::default(),
            document: Element::new("project"),
        }
    }
}

pub fn settings_path(project_root: &Path) -> PathBuf {
    project_root.join(".rustphp").join("php.xml")
}

impl PhpProjectSettings {
    pub fn load(project_root: &Path) -> Self {
        std::fs::read_to_string(settings_path(project_root))
            .ok()
            .and_then(|text| Self::from_xml(&text))
            .unwrap_or_default()
    }

    pub fn save(&self, project_root: &Path) -> std::io::Result<()> {
        let path = settings_path(project_root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("xml.tmp");
        std::fs::write(&temp, self.to_xml())?;
        std::fs::rename(temp, path)
    }

    pub fn from_xml(text: &str) -> Option<Self> {
        let document = parse(text)?;
        if document.name != "project" {
            return None;
        }
        let mut settings = Self {
            document,
            ..Self::default()
        };
        if let Some(component) = settings.document.component(COMPONENT) {
            if let Some(level) = component
                .attr("php_language_level")
                .and_then(PhpLanguageLevel::parse)
            {
                settings.language_level = level;
            }
            if let Some(sync) = component.attr("synchronize_with_composer") {
                settings.synchronize_with_composer = sync != "false";
            }
        }
        settings.interpreter = settings
            .document
            .component(INTERPRETER_COMPONENT)
            .and_then(|c| c.attr("interpreter_name"))
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        if let Some(component) = settings.document.component(INCLUDE_PATH_COMPONENT) {
            settings.include_path = component
                .children
                .iter()
                .filter(|c| c.name == "include_path")
                .flat_map(|c| &c.children)
                .filter(|c| c.name == "path")
                .filter_map(|c| c.attr("value"))
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .collect();
        }
        if let Some(component) = settings.document.component(RUNTIME_COMPONENT) {
            settings.extensions = component
                .children
                .iter()
                .filter(|c| c.name == "extensions")
                .flat_map(|c| &c.children)
                .filter(|c| c.name == "extension")
                .filter_map(|c| {
                    Some((
                        c.attr("name")?.to_string(),
                        c.attr("enabled") != Some("false"),
                    ))
                })
                .collect();
            settings.stub_dirs = component
                .children
                .iter()
                .filter(|c| c.name == "stub_paths")
                .flat_map(|c| &c.children)
                .filter(|c| c.name == "path")
                .filter_map(|c| c.attr("value"))
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .collect();
        }
        if let Some(component) = settings.document.component(SERVERS_COMPONENT) {
            settings.servers = component
                .children
                .iter()
                .filter(|c| c.name == "servers")
                .flat_map(|c| &c.children)
                .filter(|c| c.name == "server")
                .map(|c| PhpServer {
                    name: c.attr("name").unwrap_or_default().to_string(),
                    host: c.attr("host").unwrap_or_default().to_string(),
                    port: c.attr("port").and_then(|p| p.parse().ok()).unwrap_or(80),
                    debugger: if c.attr("debugger") == Some("Zend Debugger") {
                        PhpServerDebugger::ZendDebugger
                    } else {
                        PhpServerDebugger::Xdebug
                    },
                    use_path_mappings: c.attr("use_path_mappings") == Some("true"),
                    mappings: c
                        .children
                        .iter()
                        .filter(|m| m.name == "path_mappings")
                        .flat_map(|m| &m.children)
                        .filter(|m| m.name == "mapping")
                        .map(|m| {
                            (
                                m.attr("local-root").unwrap_or_default().to_string(),
                                m.attr("remote-root").unwrap_or_default().to_string(),
                            )
                        })
                        .collect(),
                })
                .collect();
        }
        if let Some(c) = settings.document.component(DEBUG_COMPONENT) {
            let d = &mut settings.debug;
            if let Some(ports) = c.attr("xdebug_debug_ports") {
                let ports: Vec<u16> = ports
                    .split(',')
                    .filter_map(|p| p.trim().parse().ok())
                    .filter(|p| *p != 0)
                    .collect();
                if !ports.is_empty() {
                    d.xdebug_ports = ports;
                }
            }
            let flag = |key: &str, default: bool| c.attr(key).map_or(default, |v| v == "true");
            d.break_at_first_line = flag("break_at_first_line", d.break_at_first_line);
            d.force_break_no_mapping = flag("force_break_no_mapping", d.force_break_no_mapping);
            d.force_break_outside_project =
                flag("force_break_outside_project", d.force_break_outside_project);
            d.ignore_unregistered = flag("ignore_unregistered", d.ignore_unregistered);
            d.notify_not_paused = flag("notify_not_paused", d.notify_not_paused);
            d.resolve_breakpoints = flag("resolve_breakpoints", d.resolve_breakpoints);
            d.accept_external = flag("accept_external", d.accept_external);
            if let Some(n) = c.attr("max_connections").and_then(|n| n.parse().ok()) {
                d.max_connections = n;
            }
            if let Some(n) = c.attr("zend_debug_port").and_then(|n| n.parse().ok()) {
                d.zend_port = n;
            }
            d.step_filters = flag("step_filters", d.step_filters);
            let list = |key: &str| -> Vec<String> {
                c.attr(key)
                    .map(|v| {
                        v.split(';')
                            .map(str::trim)
                            .filter(|p| !p.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            d.skipped_paths = list("skipped_paths");
            d.skipped_functions = list("skipped_functions");
            d.proxy_address = c.attr("proxy_address").unwrap_or_default().to_string();
            d.proxy_idekey = c.attr("proxy_idekey").unwrap_or_default().to_string();
            d.trigger_value = c.attr("trigger_value").unwrap_or_default().to_string();
        }
        Some(settings)
    }

    pub fn to_xml(&self) -> String {
        let mut document = self.document.clone();
        let component = document.component_mut(COMPONENT);
        component.set_attr("php_language_level", &self.language_level.to_string());
        component.set_attr(
            "synchronize_with_composer",
            if self.synchronize_with_composer {
                "true"
            } else {
                "false"
            },
        );
        match &self.interpreter {
            Some(name) => document
                .component_mut(INTERPRETER_COMPONENT)
                .set_attr("interpreter_name", name),
            None => document
                .children
                .retain(|c| c.name != "component" || c.attr("name") != Some(INTERPRETER_COMPONENT)),
        }
        let remove = |document: &mut Element, name: &str| {
            document
                .children
                .retain(|c| c.name != "component" || c.attr("name") != Some(name))
        };
        if self.include_path.is_empty() {
            remove(&mut document, INCLUDE_PATH_COMPONENT);
        } else {
            let mut list = Element::new("include_path");
            for path in &self.include_path {
                let mut entry = Element::new("path");
                entry.set_attr("value", path);
                list.children.push(entry);
            }
            let component = document.component_mut(INCLUDE_PATH_COMPONENT);
            component.children.retain(|c| c.name != "include_path");
            component.children.push(list);
        }
        if self.extensions.is_empty() && self.stub_dirs.is_empty() {
            remove(&mut document, RUNTIME_COMPONENT);
        } else {
            let mut list = Element::new("extensions");
            for (name, enabled) in &self.extensions {
                let mut entry = Element::new("extension");
                entry.set_attr("name", name);
                entry.set_attr("enabled", if *enabled { "true" } else { "false" });
                list.children.push(entry);
            }
            let mut stubs = Element::new("stub_paths");
            for path in &self.stub_dirs {
                let mut entry = Element::new("path");
                entry.set_attr("value", path);
                stubs.children.push(entry);
            }
            let component = document.component_mut(RUNTIME_COMPONENT);
            component
                .children
                .retain(|c| c.name != "extensions" && c.name != "stub_paths");
            if !self.extensions.is_empty() {
                component.children.push(list);
            }
            if !self.stub_dirs.is_empty() {
                component.children.push(stubs);
            }
        }
        if self.servers.is_empty() {
            remove(&mut document, SERVERS_COMPONENT);
        } else {
            let mut list = Element::new("servers");
            for server in &self.servers {
                let mut entry = Element::new("server");
                entry.set_attr("name", &server.name);
                entry.set_attr("host", &server.host);
                entry.set_attr("port", &server.port.to_string());
                entry.set_attr(
                    "debugger",
                    match server.debugger {
                        PhpServerDebugger::Xdebug => "Xdebug",
                        PhpServerDebugger::ZendDebugger => "Zend Debugger",
                    },
                );
                entry.set_attr(
                    "use_path_mappings",
                    if server.use_path_mappings {
                        "true"
                    } else {
                        "false"
                    },
                );
                if !server.mappings.is_empty() {
                    let mut mappings = Element::new("path_mappings");
                    for (local, remote) in &server.mappings {
                        let mut mapping = Element::new("mapping");
                        mapping.set_attr("local-root", local);
                        mapping.set_attr("remote-root", remote);
                        mappings.children.push(mapping);
                    }
                    entry.children.push(mappings);
                }
                list.children.push(entry);
            }
            let component = document.component_mut(SERVERS_COMPONENT);
            component.children.retain(|c| c.name != "servers");
            component.children.push(list);
        }
        if self.debug == PhpDebugSettings::default() {
            remove(&mut document, DEBUG_COMPONENT);
        } else {
            let d = &self.debug;
            let c = document.component_mut(DEBUG_COMPONENT);
            let ports: Vec<String> = d.xdebug_ports.iter().map(u16::to_string).collect();
            c.set_attr("xdebug_debug_ports", &ports.join(","));
            let b = |v: bool| if v { "true" } else { "false" };
            c.set_attr("break_at_first_line", b(d.break_at_first_line));
            c.set_attr("force_break_no_mapping", b(d.force_break_no_mapping));
            c.set_attr(
                "force_break_outside_project",
                b(d.force_break_outside_project),
            );
            c.set_attr("ignore_unregistered", b(d.ignore_unregistered));
            c.set_attr("notify_not_paused", b(d.notify_not_paused));
            c.set_attr("resolve_breakpoints", b(d.resolve_breakpoints));
            c.set_attr("accept_external", b(d.accept_external));
            c.set_attr("max_connections", &d.max_connections.to_string());
            c.set_attr("zend_debug_port", &d.zend_port.to_string());
            c.set_attr("step_filters", b(d.step_filters));
            c.set_attr("skipped_paths", &d.skipped_paths.join(";"));
            c.set_attr("skipped_functions", &d.skipped_functions.join(";"));
            c.set_attr("proxy_address", &d.proxy_address);
            c.set_attr("proxy_idekey", &d.proxy_idekey);
            c.set_attr("trigger_value", &d.trigger_value);
        }
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        document.write(&mut out, 0);
        out
    }

    /// The level from `composer.json` when synchronisation is on and the
    /// file declares `require.php`.
    pub fn composer_level(&self, project_root: &Path) -> Option<PhpLanguageLevel> {
        if !self.synchronize_with_composer {
            return None;
        }
        detect_composer_level(project_root)
    }

    /// The level analysis uses.
    pub fn effective_level(&self, project_root: &Path) -> PhpLanguageLevel {
        self.composer_level(project_root)
            .unwrap_or(self.language_level)
    }

    /// Include path entries as absolute directories.
    pub fn include_path_dirs(&self, project_root: &Path) -> Vec<PathBuf> {
        expand_project_dirs(&self.include_path, project_root)
    }

    /// Custom stub directories as absolute paths.
    pub fn stub_dir_paths(&self, project_root: &Path) -> Vec<PathBuf> {
        expand_project_dirs(&self.stub_dirs, project_root)
    }

    /// Adds a directory (stored with `$PROJECT_DIR$` inside the project);
    /// false when it is listed already.
    pub fn add_include_path(&mut self, project_root: &Path, dir: &Path) -> bool {
        let entry = match dir.strip_prefix(project_root) {
            Ok(rest) => {
                let rest: Vec<String> = rest
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                if rest.is_empty() {
                    PROJECT_DIR_MACRO.to_string()
                } else {
                    format!("{PROJECT_DIR_MACRO}/{}", rest.join("/"))
                }
            }
            Err(_) => dir.to_string_lossy().into_owned(),
        };
        if self.include_path.contains(&entry) {
            return false;
        }
        self.include_path.push(entry);
        true
    }

    /// "Add from composer": the `include-path` entries of `composer.json` and
    /// the installed package directories under `vendor`. Returns how many
    /// entries were added.
    pub fn add_include_path_from_composer(&mut self, project_root: &Path) -> usize {
        let Some(autoload) = super::composer_autoload::ComposerAutoload::load(project_root) else {
            return 0;
        };
        let mut dirs = autoload.include_path.clone();
        dirs.extend(
            super::composer_autoload::installed_package_dirs(&autoload.vendor_dir)
                .into_iter()
                .map(|(_, dir)| dir),
        );
        dirs.into_iter()
            .filter(|dir| self.add_include_path(project_root, dir))
            .count()
    }

    /// Extensions code insight uses. As in the reference IDE every bundled stub
    /// extension (`bundled`) is enabled by default, so `PDO`, `Redis` or
    /// `Memcached` resolve without a composer `ext-*` requirement; detected ones
    /// (interpreter `php -m`, composer `ext-*`) are added, and the PHP Runtime
    /// overrides switch extensions off (or on). Core extensions stay on.
    pub fn effective_extensions(
        &self,
        bundled: &[String],
        detected: &[String],
    ) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = CORE_EXTENSIONS.iter().map(|e| e.to_string()).collect();
        out.extend(bundled.iter().cloned());
        out.extend(detected.iter().cloned());
        for (name, enabled) in &self.extensions {
            if *enabled {
                out.insert(name.clone());
            } else if !CORE_EXTENSIONS.contains(&name.as_str()) {
                out.remove(name);
            }
        }
        out
    }

    /// Stores the detected composer level (after `composer.json` changed);
    /// returns whether the stored level changed.
    pub fn synchronize(&mut self, project_root: &Path) -> bool {
        match self.composer_level(project_root) {
            Some(level) if level != self.language_level => {
                self.language_level = level;
                true
            }
            _ => false,
        }
    }
}

/// The level `composer.json` `require.php` allows, whatever the sync option.
pub fn detect_composer_level(project_root: &Path) -> Option<PhpLanguageLevel> {
    let text = std::fs::read_to_string(project_root.join("composer.json")).ok()?;
    PhpLanguageLevel::from_composer_json(&text)
}

/// A minimal XML element: attributes and child elements (text is dropped).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Element>,
}

impl Element {
    fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn set_attr(&mut self, key: &str, value: &str) {
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value.into(),
            None => self.attrs.push((key.into(), value.into())),
        }
    }
    fn component(&self, name: &str) -> Option<&Element> {
        self.children
            .iter()
            .find(|c| c.name == "component" && c.attr("name") == Some(name))
    }
    fn component_mut(&mut self, name: &str) -> &mut Element {
        let index = match self
            .children
            .iter()
            .position(|c| c.name == "component" && c.attr("name") == Some(name))
        {
            Some(index) => index,
            None => {
                let mut component = Element::new("component");
                component.set_attr("name", name);
                self.children.push(component);
                self.children.len() - 1
            }
        };
        &mut self.children[index]
    }
    fn write(&self, out: &mut String, depth: usize) {
        out.push_str(&"  ".repeat(depth));
        out.push('<');
        out.push_str(&self.name);
        for (key, value) in &self.attrs {
            out.push_str(&format!(" {key}=\"{}\"", escape(value)));
        }
        if self.children.is_empty() {
            out.push_str(" />\n");
            return;
        }
        out.push_str(">\n");
        for child in &self.children {
            child.write(out, depth + 1);
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(&format!("</{}>\n", self.name));
    }
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Parses the element tree of a small settings document. Returns `None` on
/// malformed input rather than guessing.
fn parse(text: &str) -> Option<Element> {
    let mut stack: Vec<Element> = Vec::new();
    let mut rest = text;
    let mut root = None;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if rest.starts_with("<?") {
            rest = &rest[rest.find("?>")? + 2..];
        } else if rest.starts_with("<!--") {
            rest = &rest[rest.find("-->")? + 3..];
        } else if rest.starts_with("<![CDATA[") {
            rest = &rest[rest.find("]]>")? + 3..];
        } else if rest.starts_with("<!") {
            rest = &rest[rest.find('>')? + 1..];
        } else if let Some(close) = rest.strip_prefix("</") {
            let end = close.find('>')?;
            let name = close[..end].trim();
            let element = stack.pop()?;
            if element.name != name {
                return None;
            }
            match stack.last_mut() {
                Some(parent) => parent.children.push(element),
                None => root = Some(element),
            }
            rest = &close[end + 1..];
        } else {
            let (element, self_closing, after) = parse_tag(&rest[1..])?;
            rest = after;
            if self_closing {
                match stack.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => root = Some(element),
                }
            } else {
                stack.push(element);
            }
        }
    }
    if stack.is_empty() {
        root
    } else {
        None
    }
}

fn parse_tag(text: &str) -> Option<(Element, bool, &str)> {
    let name_end = text.find(|c: char| c.is_whitespace() || c == '>' || c == '/')?;
    let mut element = Element::new(&text[..name_end]);
    if element.name.is_empty() {
        return None;
    }
    let mut rest = &text[name_end..];
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            return Some((element, true, after));
        }
        if let Some(after) = rest.strip_prefix('>') {
            return Some((element, false, after));
        }
        let eq = rest.find('=')?;
        let key = rest[..eq].trim().to_string();
        rest = rest[eq + 1..].trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value_end = rest[1..].find(quote)? + 1;
        element.attrs.push((key, unescape(&rest[1..value_end])));
        rest = &rest[value_end + 1..];
    }
}

#[cfg(test)]
mod debug_settings_tests {
    use super::*;

    #[test]
    fn servers_and_debug_settings_round_trip() {
        let mut settings = PhpProjectSettings::default();
        settings.servers.push(PhpServer {
            name: "docker".into(),
            host: "localhost".into(),
            port: 8080,
            debugger: PhpServerDebugger::Xdebug,
            use_path_mappings: true,
            mappings: vec![("$PROJECT_DIR$".into(), "/var/www/html".into())],
        });
        settings.debug.xdebug_ports = vec![9003, 9000];
        settings.debug.break_at_first_line = true;
        settings.debug.max_connections = 2;
        settings.debug.skipped_paths = vec!["$PROJECT_DIR$/vendor".into(), "/usr/share/php".into()];
        settings.debug.skipped_functions = vec!["Logger::log".into()];
        settings.debug.proxy_address = "proxy:9001".into();
        settings.debug.proxy_idekey = "ada".into();
        settings.debug.trigger_value = "team-secret".into();
        settings.debug.zend_port = 0;
        let xml = settings.to_xml();
        assert!(
            xml.contains("PhpServers") && xml.contains("remote-root=\"/var/www/html\""),
            "{xml}"
        );
        let back = PhpProjectSettings::from_xml(&xml).unwrap();
        assert_eq!(back.servers, settings.servers);
        assert_eq!(back.debug, settings.debug);
        let mappings = back.servers[0].path_mappings(Path::new("/home/u/app"));
        assert_eq!(mappings[0].local, PathBuf::from("/home/u/app"));
        assert_eq!(mappings[0].remote, "/var/www/html");
        assert!(back.servers[0].matches(Some("docker"), None, None));
        assert!(!back.servers[0].matches(Some("other"), Some("localhost"), Some(8080)));
        assert!(back.servers[0].matches(None, Some("LOCALHOST"), Some(8080)));
        assert!(!back.servers[0].matches(None, Some("localhost"), Some(80)));
        assert_eq!(
            back.servers[0].browser_base_url(false).as_deref(),
            Some("http://localhost:8080/")
        );
        let mut secure = back.servers[0].clone();
        secure.host = "staging.example.test".into();
        secure.port = 443;
        assert_eq!(
            secure.browser_base_url(false).as_deref(),
            Some("https://staging.example.test:443/")
        );
        secure.host = "bad.example/path".into();
        assert_eq!(secure.browser_base_url(true), None);
        // Defaults are not written.
        assert!(!PhpProjectSettings::default()
            .to_xml()
            .contains("PhpDebugGeneral"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_stub_directories_round_trip_with_the_runtime_component() {
        let settings = PhpProjectSettings {
            stub_dirs: vec!["$PROJECT_DIR$/stubs".into(), "/opt/stubs".into()],
            ..Default::default()
        };
        let xml = settings.to_xml();
        let back = PhpProjectSettings::from_xml(&xml).unwrap();
        assert_eq!(back.stub_dirs, settings.stub_dirs);
        assert!(back.extensions.is_empty());
        assert_eq!(
            back.stub_dir_paths(Path::new("/p")),
            [PathBuf::from("/p/stubs"), PathBuf::from("/opt/stubs")]
        );
    }

    #[test]
    fn round_trip_preserves_unknown_components() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- shared -->
<project version="4">
  <component name="PhpIncludePathManager">
    <include_path>
      <path value="$PROJECT_DIR$/vendor/a &amp; b" />
    </include_path>
  </component>
  <component name="PhpProjectSharedConfiguration" php_language_level="7.4" synchronize_with_composer="false" extra='x' />
</project>
"#;
        let mut settings = PhpProjectSettings::from_xml(text).unwrap();
        assert_eq!(settings.language_level, PhpLanguageLevel::Php74);
        assert!(!settings.synchronize_with_composer);
        settings.language_level = PhpLanguageLevel::Php82;
        settings.interpreter = Some("PHP <8.4>".into());
        let xml = settings.to_xml();
        assert!(
            xml.contains(r#"<path value="$PROJECT_DIR$/vendor/a &amp; b" />"#),
            "{xml}"
        );
        assert!(xml.contains(r#"php_language_level="8.2""#));
        assert!(xml.contains(r#"extra="x""#));
        let again = PhpProjectSettings::from_xml(&xml).unwrap();
        assert_eq!(again.interpreter.as_deref(), Some("PHP <8.4>"));
        assert_eq!(again.to_xml(), xml);
        assert!(PhpProjectSettings::from_xml("<project><a></b></project>").is_none());
        assert!(PhpProjectSettings::from_xml("<other/>").is_none());
    }

    #[test]
    fn composer_synchronisation_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut settings = PhpProjectSettings::load(root);
        assert_eq!(settings, PhpProjectSettings::default());
        std::fs::write(
            root.join("composer.json"),
            r#"{"require":{"php":">=8.1 <8.4"}}"#,
        )
        .unwrap();
        assert_eq!(settings.effective_level(root), PhpLanguageLevel::Php81);
        assert!(settings.synchronize(root));
        assert!(!settings.synchronize(root));
        settings.save(root).unwrap();
        let loaded = PhpProjectSettings::load(root);
        assert_eq!(loaded.language_level, PhpLanguageLevel::Php81);
        assert!(loaded.synchronize_with_composer);
        let mut manual = loaded;
        manual.synchronize_with_composer = false;
        manual.language_level = PhpLanguageLevel::Php56;
        assert_eq!(manual.effective_level(root), PhpLanguageLevel::Php56);
    }

    #[test]
    fn include_path_and_runtime_extensions_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("vendor/composer")).unwrap();
        std::fs::write(
            root.join("composer.json"),
            r#"{"include-path":["lib/"],"require":{"ext-intl":"*"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("vendor/composer/installed.json"),
            r#"{"packages":[{"name":"psr/log","install-path":"../psr/log"}]}"#,
        )
        .unwrap();
        let mut settings = PhpProjectSettings::default();
        assert_eq!(settings.add_include_path_from_composer(root), 2);
        assert_eq!(settings.add_include_path_from_composer(root), 0);
        assert!(settings.add_include_path(root, Path::new("/usr/share/php")));
        assert_eq!(
            settings.include_path,
            [
                "$PROJECT_DIR$/lib",
                "$PROJECT_DIR$/vendor/psr/log",
                "/usr/share/php"
            ]
        );
        assert_eq!(
            settings.include_path_dirs(root)[1],
            root.join("vendor").join("psr").join("log")
        );
        settings.extensions.insert("xdebug".into(), false);
        settings.extensions.insert("redis".into(), true);
        settings.extensions.insert("json".into(), false);
        settings.save(root).unwrap();
        let loaded = PhpProjectSettings::load(root);
        assert_eq!(loaded.include_path, settings.include_path);
        assert_eq!(loaded.extensions, settings.extensions);
        let detected = vec!["intl".to_string(), "xdebug".to_string()];
        let bundled = vec![
            "PDO".to_string(),
            "xdebug".to_string(),
            "memcached".to_string(),
        ];
        let effective = loaded.effective_extensions(&bundled, &detected);
        assert!(effective.contains("intl") && effective.contains("redis"));
        assert!(!effective.contains("xdebug"), "switched off in PHP Runtime");
        assert!(effective.contains("json"), "core extensions stay on");
        assert!(
            effective.contains("PDO") && effective.contains("memcached"),
            "bundled stub extensions are enabled by default"
        );
        // Clearing removes the components.
        let mut cleared = loaded;
        cleared.include_path.clear();
        cleared.extensions.clear();
        let xml = cleared.to_xml();
        assert!(
            !xml.contains(INCLUDE_PATH_COMPONENT) && !xml.contains(RUNTIME_COMPONENT),
            "{xml}"
        );
    }
}

/// `$PROJECT_DIR$/…` entries resolved against the project root.
fn expand_project_dirs(entries: &[String], project_root: &Path) -> Vec<PathBuf> {
    entries
        .iter()
        .map(|entry| match entry.strip_prefix(PROJECT_DIR_MACRO) {
            Some(rest) => {
                let mut path = project_root.to_path_buf();
                for part in rest.split(['/', '\\']).filter(|p| !p.is_empty()) {
                    path.push(part);
                }
                path
            }
            None => PathBuf::from(entry),
        })
        .collect()
}
