//! PHP quality tools (roadmap §7): PHP_CodeSniffer, PHP CS Fixer, PHPStan,
//! Psalm, PHP Mess Detector and Laravel Pint as external-annotator
//! inspections, batch analysis, per-file fixers and external formatters.
//!
//! Every tool runs on a PHP interpreter from the registry (local, or remote
//! with its command wrapping and path mappings); the executable is the
//! project's `vendor/bin/<tool>` or an explicit path. Settings live in
//! `.rustphp/php-quality-tools.json` (Settings › PHP › Quality Tools).
pub mod command;
mod execution;
pub mod fixes;
pub mod parse;
mod rector;
mod remote_format;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use command::{
    analyze, analyze_cancellable, fix_file, fix_file_cancellable, fixer_succeeded, format_text,
    format_text_cancellable, run_tool, tool_args, tool_command, Purpose, ToolCommand, ToolOutput,
};
pub use execution::run_tool_cancellable;
pub use fixes::{
    baseline_command, baseline_command_cancellable, baseline_file, suppression_fix, Suppression,
};
pub use parse::{parse_output, rector_diffs, RectorDiff};
pub use rector::{apply_rector_diff, apply_unified_diff, rector_preview, RectorPreview};
pub use remote_format::{format_command as remote_format_command, formatted_output};

/// A PHP quality tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QualityTool {
    #[serde(rename = "phpcs")]
    Phpcs,
    PhpCsFixer,
    #[serde(rename = "phpstan")]
    Phpstan,
    Psalm,
    #[serde(rename = "phpmd")]
    Phpmd,
    Pint,
    /// Rector: proposed refactorings (a diff preview; "Fix the file" applies them).
    Rector,
    /// Deptrac: architecture layer violations.
    Deptrac,
}

impl QualityTool {
    pub const ALL: [Self; 8] = [
        Self::Phpcs,
        Self::PhpCsFixer,
        Self::Phpstan,
        Self::Psalm,
        Self::Phpmd,
        Self::Pint,
        Self::Rector,
        Self::Deptrac,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Phpcs => "phpcs",
            Self::PhpCsFixer => "php-cs-fixer",
            Self::Phpstan => "phpstan",
            Self::Psalm => "psalm",
            Self::Phpmd => "phpmd",
            Self::Pint => "pint",
            Self::Rector => "rector",
            Self::Deptrac => "deptrac",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Phpcs => "PHP_CodeSniffer",
            Self::PhpCsFixer => "PHP CS Fixer",
            Self::Phpstan => "PHPStan",
            Self::Psalm => "Psalm",
            Self::Phpmd => "PHP Mess Detector",
            Self::Pint => "Laravel Pint",
            Self::Rector => "Rector",
            Self::Deptrac => "Deptrac",
        }
    }

    /// The analyser's `vendor/bin` name.
    pub fn binary(self) -> &'static str {
        self.id()
    }

    /// Tools that rewrite files ("Fix the file", external formatter).
    pub fn fixes(self) -> bool {
        matches!(
            self,
            Self::Phpcs | Self::PhpCsFixer | Self::Pint | Self::Rector
        )
    }

    /// The fixer binary (`phpcbf` for PHP_CodeSniffer).
    pub fn fixer_binary(self) -> &'static str {
        match self {
            Self::Phpcs => "phpcbf",
            other => other.id(),
        }
    }

    /// Tools that analyse the whole project for one file (cached by the tool).
    pub fn project_wide(self) -> bool {
        matches!(self, Self::Phpstan | Self::Psalm | Self::Deptrac)
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.id() == id)
    }
}

/// Severity of a finding in the editor and the Problems view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FindingSeverity {
    Error,
    Warning,
    WeakWarning,
    Info,
}

/// One problem reported by a tool (1-based lines/columns).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub tool: QualityTool,
    pub path: PathBuf,
    pub line: usize,
    pub column: Option<usize>,
    pub end_line: Option<usize>,
    pub end_column: Option<usize>,
    pub severity: FindingSeverity,
    pub message: String,
    /// Sniff, rule, identifier or issue type (`PSR12.Files.FileHeader`, `return.type`).
    pub rule: String,
    pub fixable: bool,
}

impl Finding {
    /// The inspection code shown in the editor (`phpstan:return.type`).
    pub fn code(&self) -> String {
        if self.rule.is_empty() {
            self.tool.id().to_string()
        } else {
            format!("{}:{}", self.tool.id(), self.rule)
        }
    }
}

/// Configuration of one tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolConfig {
    pub enabled: bool,
    /// Run on the fly (on save and when the editor is idle).
    pub on_the_fly: bool,
    /// PHP interpreter name (blank: the project interpreter, else `php` on PATH).
    pub interpreter: String,
    /// Executable path (blank: `vendor/bin/<tool>`, then PATH).
    pub path: String,
    pub timeout_secs: u64,
    /// `memory_limit` for the tool's PHP process (`-1`, `1G`; blank: default).
    pub memory_limit: String,
    /// Configuration file (`phpcs.xml`, `.php-cs-fixer.dist.php`, `phpstan.neon`,
    /// `psalm.xml`, custom PHPMD ruleset XML, `pint.json`); blank: auto.
    pub config: String,
    /// PHPCS standard (`PSR12`), PHP CS Fixer rules (`@PSR12`), PHPMD
    /// rulesets (`cleancode,codesize,…`), Pint preset (`laravel`).
    pub ruleset: String,
    /// PHPStan level (`0`–`10`, `max`); used without a `phpstan.neon`.
    pub level: String,
    /// PHPStan: pass `level` even when a `phpstan.neon(.dist)` sets one.
    pub override_level: bool,
    /// PHPStan `--autoload-file`.
    pub autoload: String,
    /// PHPCS `installed_paths`.
    pub installed_paths: String,
    /// PHPCS: warnings are weak warnings; PHPStan/Psalm: errors are errors.
    pub warnings_as_weak: bool,
    /// PHPCS: show sniff names in messages.
    pub show_sniff: bool,
    /// PHP CS Fixer: allow risky rules.
    pub allow_risky: bool,
    /// Psalm: show info-level issues; find unused code; threads.
    pub show_info: bool,
    pub find_unused: bool,
    pub threads: u32,
}

impl ToolConfig {
    pub fn for_tool(tool: QualityTool) -> Self {
        Self {
            enabled: false,
            on_the_fly: true,
            interpreter: String::new(),
            path: String::new(),
            timeout_secs: if tool.project_wide() { 60 } else { 30 },
            memory_limit: String::new(),
            config: String::new(),
            ruleset: match tool {
                QualityTool::Phpcs => "PSR12".into(),
                QualityTool::PhpCsFixer => "@PSR12".into(),
                QualityTool::Phpmd => {
                    "cleancode,codesize,controversial,design,naming,unusedcode".into()
                }
                QualityTool::Pint => String::new(),
                _ => String::new(),
            },
            level: if tool == QualityTool::Phpstan {
                "5".into()
            } else {
                String::new()
            },
            override_level: false,
            autoload: String::new(),
            installed_paths: String::new(),
            warnings_as_weak: true,
            show_sniff: true,
            allow_risky: false,
            show_info: false,
            find_unused: false,
            threads: 1,
        }
    }
}

impl Default for ToolConfig {
    fn default() -> Self {
        Self::for_tool(QualityTool::Phpstan)
    }
}

/// Settings › PHP › Quality Tools.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QualityToolsSettings {
    pub tools: BTreeMap<QualityTool, ToolConfig>,
    /// External formatter used by Reformat Code for PHP files (PHP CS Fixer,
    /// `phpcbf` or Pint); `None` keeps the built-in behaviour.
    pub external_formatter: Option<QualityTool>,
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join(".rustphp").join("php-quality-tools.json")
}

impl QualityToolsSettings {
    pub fn load(root: &Path) -> Self {
        std::fs::read(settings_path(root))
            .ok()
            .and_then(|bytes| Self::from_json(&bytes))
            .unwrap_or_default()
    }

    /// Parses the settings file; fields a tool's entry omits take that
    /// tool's defaults (not PHPStan's, which `ToolConfig::default` uses).
    pub fn from_json(bytes: &[u8]) -> Option<Self> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        if let Some(tools) = value.get_mut("tools").and_then(|t| t.as_object_mut()) {
            for (id, entry) in tools.iter_mut() {
                let (Some(tool), Some(fields)) = (QualityTool::from_id(id), entry.as_object())
                else {
                    continue;
                };
                let mut merged = serde_json::to_value(ToolConfig::for_tool(tool)).ok()?;
                if let Some(defaults) = merged.as_object_mut() {
                    for (key, field) in fields {
                        defaults.insert(key.clone(), field.clone());
                    }
                }
                *entry = merged;
            }
        }
        serde_json::from_value(value).ok()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let path = settings_path(root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, json + "\n")
    }

    /// The configuration of `tool` (defaults when not configured).
    pub fn tool(&self, tool: QualityTool) -> ToolConfig {
        self.tools
            .get(&tool)
            .cloned()
            .unwrap_or_else(|| ToolConfig::for_tool(tool))
    }

    pub fn tool_mut(&mut self, tool: QualityTool) -> &mut ToolConfig {
        self.tools
            .entry(tool)
            .or_insert_with(|| ToolConfig::for_tool(tool))
    }

    /// Enabled tools, in order.
    pub fn enabled(&self) -> Vec<QualityTool> {
        QualityTool::ALL
            .into_iter()
            .filter(|tool| self.tools.get(tool).is_some_and(|c| c.enabled))
            .collect()
    }
}

/// The tool executable of a project: an explicit path, else
/// `vendor/bin/<name>` through the project trust rules
/// ([`rustphp_project::php::trust::quality_tool`]: nothing from an untrusted
/// project), else `<name>` on PATH.
pub fn tool_executable(root: &Path, name: &str, explicit: &str, trusted: bool) -> Option<PathBuf> {
    let allowed =
        |path: &Path| trusted || !rustphp_project::php::trust::is_project_local(path, root);
    let explicit = explicit.trim();
    if !explicit.is_empty() {
        let path = PathBuf::from(explicit);
        let path = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        return allowed(&path).then_some(path);
    }
    if let Some(vendor) = rustphp_project::php::trust::quality_tool(root, name, trusted) {
        return Some(vendor);
    }
    which::which(name).ok().filter(|path| allowed(path))
}

impl QualityTool {
    /// Project configuration files the tool reads by itself (first match wins).
    pub fn config_files(self) -> &'static [&'static str] {
        match self {
            Self::Phpcs => &[
                ".phpcs.xml",
                "phpcs.xml",
                ".phpcs.xml.dist",
                "phpcs.xml.dist",
            ],
            Self::PhpCsFixer => &[".php-cs-fixer.php", ".php-cs-fixer.dist.php"],
            Self::Phpstan => &["phpstan.neon", "phpstan.neon.dist", "phpstan.dist.neon"],
            Self::Psalm => &["psalm.xml", "psalm.xml.dist"],
            Self::Phpmd => &["phpmd.xml", "phpmd.xml.dist", ".phpmd.xml"],
            Self::Pint => &["pint.json"],
            Self::Rector => &["rector.php"],
            Self::Deptrac => &["deptrac.yaml", "deptrac.yml", "depfile.yaml"],
        }
    }
}

/// The project configuration file of `tool` found in `root`
/// (`phpcs.xml`, `phpstan.neon`, `psalm.xml`, `rector.php`, …).
pub fn detected_config(root: &Path, tool: QualityTool) -> Option<PathBuf> {
    tool.config_files()
        .iter()
        .map(|name| root.join(name))
        .find(|path| path.is_file())
}

/// Is the tool installed in the project (`vendor/bin`)?
pub fn detected(root: &Path, tool: QualityTool) -> bool {
    root.join("vendor")
        .join("bin")
        .join(tool.binary())
        .is_file()
}

#[cfg(test)]
mod tests;
