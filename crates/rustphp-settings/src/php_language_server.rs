//! Settings › PHP › Language Server: which external server drives PHP code
//! insight (the LSP stopgap) and the options passed to it. The Intelephense
//! licence key is never stored here; only whether one is in the password safe.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Password-safe key of the Intelephense licence key.
pub const LICENCE_SECRET_KEY: &str = "php.language-server.intelephense.licence-key";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    /// Intelephense (Node.js), the default.
    #[default]
    Intelephense,
    Phpactor,
    /// The IDE's own PHP analysis only; no external server is started.
    Native,
    Off,
}

impl Engine {
    pub const ALL: [Engine; 4] = [
        Engine::Intelephense,
        Engine::Phpactor,
        Engine::Native,
        Engine::Off,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Engine::Intelephense => "Intelephense",
            Engine::Phpactor => "Phpactor",
            Engine::Native => "Native (built-in analysis only)",
            Engine::Off => "Off",
        }
    }
    /// Whether this choice starts an external language server.
    pub fn external(self) -> bool {
        matches!(self, Engine::Intelephense | Engine::Phpactor)
    }
}

impl PhpLanguageServer {
    /// Whether the native engine answers completion, Parameter Info and
    /// Quick Documentation (the language server, when chosen for them, is
    /// asked instead; the two are never merged).
    /// Alt+Enter asks the server only while it owns PHP diagnostics or code
    /// insight; otherwise the native intentions and quick-fixes answer, so
    /// the two sources are never merged.
    pub fn server_code_actions(&self) -> bool {
        self.engine.external() && (!self.native_inspections || !self.native_code_insight())
    }
    pub fn native_code_insight(&self) -> bool {
        match self.engine {
            Engine::Native => true,
            Engine::Off => false,
            Engine::Intelephense | Engine::Phpactor => !self.lsp_code_insight,
        }
    }
}

/// PHP language levels offered by the page (the reference IDE's list from 7.0).
pub const LANGUAGE_LEVELS: &[&str] = &[
    "7.0", "7.1", "7.2", "7.3", "7.4", "8.0", "8.1", "8.2", "8.3", "8.4",
];

/// Intelephense's default stub list (core and bundled extensions).
pub const DEFAULT_STUBS: &[&str] = &[
    "apache",
    "bcmath",
    "bz2",
    "calendar",
    "com_dotnet",
    "Core",
    "ctype",
    "curl",
    "date",
    "dba",
    "dom",
    "enchant",
    "exif",
    "FFI",
    "fileinfo",
    "filter",
    "fpm",
    "ftp",
    "gd",
    "gettext",
    "gmp",
    "hash",
    "iconv",
    "imap",
    "intl",
    "json",
    "ldap",
    "libxml",
    "mbstring",
    "meta",
    "mysqli",
    "oci8",
    "odbc",
    "openssl",
    "pcntl",
    "pcre",
    "PDO",
    "pdo_ibm",
    "pdo_mysql",
    "pdo_pgsql",
    "pdo_sqlite",
    "pgsql",
    "Phar",
    "posix",
    "pspell",
    "random",
    "readline",
    "Reflection",
    "session",
    "shmop",
    "SimpleXML",
    "snmp",
    "soap",
    "sockets",
    "sodium",
    "SPL",
    "sqlite3",
    "standard",
    "superglobals",
    "sysvmsg",
    "sysvsem",
    "sysvshm",
    "tidy",
    "tokenizer",
    "xml",
    "xmlreader",
    "xmlrpc",
    "xmlwriter",
    "xsl",
    "Zend OPcache",
    "zip",
    "zlib",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpLanguageServer {
    pub engine: Engine,
    /// Start the server for PHP files of trusted projects without asking.
    pub automatic: bool,
    /// Native PHP inspections own diagnostics (the stopgap hand-over): the
    /// language server's diagnostics are then ignored, never merged.
    pub native_inspections: bool,
    /// Intelephense: a user-specified `intelephense` executable or its
    /// `lib/intelephense.js` entry. Empty: the managed install in the system
    /// directory, then `intelephense` on PATH.
    pub intelephense_path: String,
    /// Node.js used for a `.js` entry. Empty: Web Development's Node, else PATH.
    pub node: String,
    /// Phpactor executable (or `phpactor.phar`). Empty: `phpactor` on PATH.
    pub phpactor_path: String,
    /// Extra arguments appended to the server command line.
    pub arguments: Vec<String>,
    pub language_level: String,
    pub include_paths: Vec<String>,
    pub stubs: Vec<String>,
    pub file_associations: Vec<String>,
    /// Server memory limit in MiB (Intelephense `maxMemory`, Node heap).
    pub max_memory: u32,
    /// A licence key is kept in the password safe under [`LICENCE_SECRET_KEY`].
    pub licence_key_stored: bool,
    /// Extra initialization options merged over the generated ones.
    pub initialization: Value,
    /// "Use language server for PHP completion, parameter info and
    /// documentation": off, the native engine answers them (the stopgap
    /// hand-over); the server keeps the features the native engine lacks.
    pub lsp_code_insight: bool,
}

impl Default for PhpLanguageServer {
    fn default() -> Self {
        Self {
            engine: Engine::Intelephense,
            automatic: true,
            native_inspections: true,
            intelephense_path: String::new(),
            node: String::new(),
            phpactor_path: String::new(),
            arguments: Vec::new(),
            language_level: "8.4".into(),
            include_paths: Vec::new(),
            stubs: DEFAULT_STUBS.iter().map(|stub| (*stub).into()).collect(),
            file_associations: vec!["*.php".into(), "*.phtml".into()],
            max_memory: 0,
            licence_key_stored: false,
            initialization: json!({}),
            lsp_code_insight: false,
        }
    }
}

impl PhpLanguageServer {
    /// Whether `file_name` matches a file association (`*.ext` or an exact name).
    pub fn associated(&self, file_name: &str) -> bool {
        self.file_associations.iter().any(|pattern| {
            let pattern = pattern.trim();
            match pattern.strip_prefix('*') {
                Some(suffix) if !suffix.is_empty() => file_name
                    .to_ascii_lowercase()
                    .ends_with(&suffix.to_ascii_lowercase()),
                _ => !pattern.is_empty() && pattern == file_name,
            }
        })
    }

    /// `workspace/configuration` / `didChangeConfiguration` settings for the
    /// selected server (Intelephense reads the `intelephense` section).
    pub fn configuration(&self) -> Value {
        let mut this = self.clone();
        for values in [
            &mut this.include_paths,
            &mut this.stubs,
            &mut this.file_associations,
        ] {
            values.retain(|value| !value.trim().is_empty());
            for value in values.iter_mut() {
                *value = value.trim().to_owned();
            }
        }
        this.configuration_of_trimmed()
    }
    fn configuration_of_trimmed(&self) -> Value {
        match self.engine {
            Engine::Intelephense => {
                let mut environment = json!({
                    "phpVersion": full_version(&self.language_level),
                    "includePaths": self.include_paths,
                });
                if self.include_paths.is_empty() {
                    environment.as_object_mut().unwrap().remove("includePaths");
                }
                let mut section = json!({
                    "environment": environment,
                    "stubs": self.stubs,
                    "files": {"associations": self.file_associations, "maxSize": 5_000_000},
                    "completion": {"insertUseDeclaration": true, "fullyQualifyGlobalConstantsAndFunctions": false},
                    "format": {"enable": true},
                    "diagnostics": {"enable": true},
                });
                if self.max_memory > 0 {
                    section["maxMemory"] = json!(self.max_memory);
                }
                json!({ "intelephense": section })
            }
            Engine::Phpactor => json!({ "phpactor": self.phpactor_options() }),
            Engine::Native | Engine::Off => json!({}),
        }
    }

    /// `initializationOptions`. `storage` is the server's cache directory and
    /// `licence` the key read from the password safe at start.
    pub fn initialization_options(&self, storage: &str, licence: Option<&str>) -> Value {
        let mut options = match self.engine {
            Engine::Intelephense => {
                let mut options = json!({
                    "storagePath": storage,
                    "globalStoragePath": storage,
                    "clearCache": false,
                });
                if let Some(key) = licence.filter(|key| !key.trim().is_empty()) {
                    options["licenceKey"] = json!(key.trim());
                }
                options
            }
            Engine::Phpactor => {
                let mut options = self.phpactor_options();
                options["indexer.index_path"] = json!(storage);
                options
            }
            Engine::Native | Engine::Off => json!({}),
        };
        if let (Some(target), Some(extra)) =
            (options.as_object_mut(), self.initialization.as_object())
        {
            for (key, value) in extra {
                target.insert(key.clone(), value.clone());
            }
        }
        options
    }

    fn phpactor_options(&self) -> Value {
        let patterns = self
            .file_associations
            .iter()
            .filter(|pattern| !pattern.trim().is_empty())
            .map(|pattern| format!("/**/{}", pattern.trim()))
            .collect::<Vec<_>>();
        let mut options = json!({
            "language_server_phpstan.enabled": false,
            "language_server_psalm.enabled": false,
            "language_server_worse_reflection.inlay_hints.enable": true,
            "language_server_worse_reflection.inlay_hints.types": true,
            "language_server_worse_reflection.inlay_hints.params": true,
            "indexer.include_patterns": patterns,
            "php.version": full_version(&self.language_level),
        });
        let include = self
            .include_paths
            .iter()
            .map(|path| path.trim())
            .filter(|path| !path.is_empty())
            .collect::<Vec<_>>();
        if !include.is_empty() {
            options["indexer.stub_paths"] = json!(include);
        }
        if self.max_memory > 0 {
            options["core.min_memory_limit"] = json!(u64::from(self.max_memory) * 1024 * 1024);
        }
        options
    }
}

/// `8.4` → `8.4.0` (Intelephense expects a full semantic version).
fn full_version(level: &str) -> String {
    let level = level.trim();
    match level.matches('.').count() {
        0 if !level.is_empty() => format!("{level}.0.0"),
        1 => format!("{level}.0"),
        _ => level.into(),
    }
}

#[cfg(test)]
mod fixtures {
    use super::*;
    #[test]
    fn native_engine_answers_code_insight_unless_the_server_is_chosen_for_it() {
        let mut settings = PhpLanguageServer::default();
        assert!(settings.native_code_insight(), "native is the default");
        settings.lsp_code_insight = true;
        assert!(!settings.native_code_insight());
        settings.engine = Engine::Native;
        assert!(settings.native_code_insight());
        settings.engine = Engine::Off;
        assert!(!settings.native_code_insight());
        let old: PhpLanguageServer = serde_json::from_str(r#"{"engine":"Phpactor"}"#).unwrap();
        assert!(old.native_code_insight() && !old.lsp_code_insight);
    }
    #[test]
    fn alt_enter_goes_to_the_server_only_while_it_owns_diagnostics_or_insight() {
        let mut settings = PhpLanguageServer::default();
        assert!(!settings.server_code_actions(), "native by default");
        settings.native_inspections = false;
        assert!(settings.server_code_actions());
        settings.native_inspections = true;
        settings.lsp_code_insight = true;
        assert!(settings.server_code_actions());
        for engine in [Engine::Native, Engine::Off] {
            settings.engine = engine;
            assert!(!settings.server_code_actions());
        }
    }
    #[test]
    fn intelephense_configuration_carries_language_level_paths_and_memory() {
        let mut settings = PhpLanguageServer {
            include_paths: vec!["/opt/lib".into()],
            max_memory: 2048,
            language_level: "8.1".into(),
            ..Default::default()
        };
        let configuration = settings.configuration();
        let section = &configuration["intelephense"];
        assert_eq!(section["environment"]["phpVersion"], "8.1.0");
        assert_eq!(section["environment"]["includePaths"][0], "/opt/lib");
        assert_eq!(section["maxMemory"], 2048);
        assert_eq!(section["files"]["associations"][1], "*.phtml");
        assert!(section["stubs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|stub| stub == "standard"));
        let init = settings.initialization_options("/cache", Some(" KEY "));
        assert_eq!(init["licenceKey"], "KEY");
        assert_eq!(init["storagePath"], "/cache");
        assert!(settings
            .initialization_options("/cache", None)
            .get("licenceKey")
            .is_none());
        settings.engine = Engine::Phpactor;
        settings.initialization = json!({"language_server_phpstan.enabled": true});
        let init = settings.initialization_options("/cache", Some("ignored"));
        assert_eq!(init["language_server_phpstan.enabled"], true);
        assert_eq!(init["indexer.stub_paths"][0], "/opt/lib");
        assert_eq!(init["indexer.index_path"], "/cache");
        assert!(init.get("licenceKey").is_none());
    }
    #[test]
    fn file_associations_match_suffixes_case_insensitively() {
        let settings = PhpLanguageServer::default();
        assert!(settings.associated("index.php"));
        assert!(settings.associated("view.PHTML"));
        assert!(!settings.associated("script.js"));
        let settings = PhpLanguageServer {
            file_associations: vec!["*.inc".into(), "artisan".into()],
            ..Default::default()
        };
        assert!(settings.associated("config.inc") && settings.associated("artisan"));
        assert!(!settings.associated("index.php"));
    }
    #[test]
    fn old_settings_without_the_page_deserialize_to_defaults() {
        let settings: PhpLanguageServer =
            serde_json::from_str("{\"engine\":\"Phpactor\"}").unwrap();
        assert_eq!(settings.engine, Engine::Phpactor);
        assert_eq!(settings.language_level, "8.4");
        assert!(settings.automatic);
    }
}
