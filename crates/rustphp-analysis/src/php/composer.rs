//! Composer inspections (roadmap "Composer (P4)"). In PHP files: an
//! extension used without `ext-*` in `require`, a class of a `require-dev`
//! package used in production code, and a class of a package the project
//! does not require (a transitive dependency). In `composer.json`
//! ([`inspect_composer_json`]): a required package missing from
//! `composer.lock`, and a locked package that is not installed. Schema,
//! package-name and version-constraint validation lives in
//! `rustphp_packages::composer::editing::validate`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rustphp_core::{Diagnostic, Severity, TextRange, TextSize};
use rustphp_semantic::php::model::Location;
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::PhpSyntaxNode;

use super::level::package_dir;
use super::registry::*;
use super::{kind, name_text, Cx, N};
use crate::inspections::{Problem, QuickFix};

/// The title of the quick-fix that runs `composer install` (the IDE runs it).
pub const RUN_COMPOSER_INSTALL: &str = "Run 'composer install'";
/// The title prefix of the quick-fix that runs `composer update <package>`.
pub const RUN_COMPOSER_UPDATE: &str = "Run 'composer update ";

/// What the PHP inspections need to know about a project's `composer.json`.
#[derive(Clone, Debug, Default)]
pub struct ComposerFacts {
    pub root: PathBuf,
    /// Lower-case names from `require` (`php`, `ext-json`, `acme/lib`).
    pub require: HashSet<String>,
    pub require_dev: HashSet<String>,
    /// Packages a required package replaces or provides are declared too.
    pub replaced: HashSet<String>,
    /// PSR-4 roots: (namespace prefix, directory, from `autoload-dev`).
    pub psr4: Vec<(String, PathBuf, bool)>,
    pub vendor_dir: PathBuf,
}

impl ComposerFacts {
    pub fn parse(root: &Path, text: &str) -> Option<Self> {
        let json: serde_json::Value = serde_json::from_str(text).ok()?;
        let names = |key: &str| -> HashSet<String> {
            json.get(key)
                .and_then(|v| v.as_object())
                .map(|o| o.keys().map(|k| k.to_ascii_lowercase()).collect())
                .unwrap_or_default()
        };
        let autoload =
            rustphp_project::php::composer_autoload::ComposerAutoload::from_json(root, &json)
                .unwrap_or_default();
        let mut replaced = names("replace");
        replaced.extend(names("provide"));
        Some(Self {
            root: root.to_path_buf(),
            require: names("require"),
            require_dev: names("require-dev"),
            replaced,
            psr4: autoload
                .psr4
                .iter()
                .map(|r| (r.prefix.clone(), r.path.clone(), r.dev))
                .collect(),
            vendor_dir: autoload.vendor_dir.clone(),
        })
    }

    pub fn load(root: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(root.join("composer.json")).ok()?;
        Self::parse(root, &text)
    }

    /// The nearest directory with a `composer.json` above `file` (outside `vendor/`).
    pub fn root_of(file: &Path) -> Option<PathBuf> {
        let mut dir = file.parent();
        while let Some(d) = dir {
            if d.file_name().is_some_and(|n| n == "vendor") {
                return None;
            }
            if d.join("composer.json").is_file() {
                return Some(d.to_path_buf());
            }
            dir = d.parent();
        }
        None
    }

    fn is_dev_path(&self, path: &Path) -> bool {
        self.psr4
            .iter()
            .any(|(_, dir, dev)| *dev && path.starts_with(dir))
            || path.strip_prefix(&self.root).ok().is_some_and(|rel| {
                rel.components().any(|c| {
                    let c = c.as_os_str().to_string_lossy().to_ascii_lowercase();
                    c == "tests" || c == "test" || c == "fixtures"
                })
            })
    }
}

/// Extensions every PHP build has.
const BUNDLED: &[&str] = &[
    "core",
    "standard",
    "spl",
    "date",
    "pcre",
    "reflection",
    "random",
    "hash",
    "json",
];

/// The extension a stub file declares (`…/rustphp-stubs/mbstring/mbstring.php` → `mbstring`).
fn stub_extension(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    if !text.contains("rustphp-stubs") {
        return None;
    }
    path.parent()?
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
}

/// `vendor/acme/lib/…` → `acme/lib`.
fn package_name(path: &Path) -> Option<String> {
    let dir = package_dir(path)?;
    let mut parts = dir.components().rev();
    let name = parts.next()?.as_os_str().to_string_lossy().to_string();
    let vendor = parts.next()?.as_os_str().to_string_lossy().to_string();
    Some(format!("{vendor}/{name}").to_ascii_lowercase())
}

impl Cx<'_> {
    pub(super) fn composer_checks(&mut self) {
        let Some(facts) = self.options.composer.clone() else {
            return;
        };
        if !self.path.starts_with(&facts.root) || self.path.starts_with(&facts.vendor_dir) {
            return;
        }
        let dev_file = facts.is_dev_path(self.path);
        let mut reported: HashSet<String> = HashSet::new();
        let nodes: Vec<PhpSyntaxNode> = self.root.descendants().collect();
        for node in nodes {
            let (location, range) = match kind(&node) {
                Some(N::FuncCall) => {
                    let Some(callee) = self.callee(&node) else {
                        continue;
                    };
                    let Some(name) = ast::FuncCall::cast(node.clone()).and_then(|c| c.name())
                    else {
                        continue;
                    };
                    (callee.location, name.syntax().text_range())
                }
                Some(N::Name) => {
                    let Some(parent) = node.parent() else {
                        continue;
                    };
                    if !matches!(
                        kind(&parent),
                        Some(
                            N::NewExpr
                                | N::StaticCall
                                | N::ClassConstFetch
                                | N::InstanceofExpr
                                | N::ExtendsClause
                                | N::ImplementsClause
                                | N::NameList
                        )
                    ) || node.ancestors().any(|a| kind(&a) == Some(N::UseDecl))
                    {
                        continue;
                    }
                    let written = name_text(&node);
                    if matches!(
                        written.to_ascii_lowercase().as_str(),
                        "self" | "static" | "parent"
                    ) {
                        continue;
                    }
                    let fqn = self.names(&node).resolve_class_name(&written);
                    let Some(class) = self.db.class(&fqn) else {
                        continue;
                    };
                    (class.location.clone(), node.text_range())
                }
                _ => continue,
            };
            self.dependency_of(&facts, &location, range, dev_file, &mut reported);
        }
    }

    fn dependency_of(
        &mut self,
        facts: &ComposerFacts,
        location: &Location,
        range: TextRange,
        dev_file: bool,
        reported: &mut HashSet<String>,
    ) {
        if let Some(ext) = stub_extension(&location.path) {
            if BUNDLED.contains(&ext.as_str()) {
                return;
            }
            let key = format!("ext-{ext}");
            if facts.require.contains(&key)
                || facts.require_dev.contains(&key)
                || !reported.insert(key.clone())
            {
                return;
            }
            let fix = QuickFix {
                title: format!("Add '\"{key}\": \"*\"' to composer.json"),
                edits: Vec::new(),
            };
            self.report(
                COMPOSER_EXTENSION,
                Self::default_severity(COMPOSER_EXTENSION),
                range,
                format!(
                    "The '{ext}' extension is used but '{key}' is not required in composer.json"
                ),
                vec![fix],
            );
            return;
        }
        if !location.path.starts_with(&facts.vendor_dir) {
            return;
        }
        let Some(package) = package_name(&location.path) else {
            return;
        };
        if facts.require_dev.contains(&package) && !facts.require.contains(&package) {
            if !dev_file && reported.insert(format!("dev:{package}")) {
                self.problem(
                    COMPOSER_DEV_DEPENDENCY,
                    range,
                    format!("'{package}' is a require-dev package but is used in production code"),
                );
            }
            return;
        }
        if !facts.require.contains(&package)
            && !facts.require_dev.contains(&package)
            && !facts.replaced.contains(&package)
            && reported.insert(format!("undeclared:{package}"))
        {
            self.problem(
                COMPOSER_UNDECLARED,
                range,
                format!("'{package}' is not required in composer.json (it is installed only as a dependency of another package)"),
            );
        }
    }
}

/// The `"key": { … }` object span of a top-level key in JSON text (the braces' range).
fn object_span(text: &str, key: &str) -> Option<(usize, usize)> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(i) = text[from..].find(&needle) {
        let at = from + i + needle.len();
        let rest = text[at..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest_trim = rest.trim_start();
            if rest_trim.starts_with('{') {
                let open = text.len() - rest_trim.len();
                let mut depth = 0;
                let mut in_string = false;
                let mut escaped = false;
                for (j, c) in text[open..].char_indices() {
                    if in_string {
                        if escaped {
                            escaped = false;
                        } else if c == '\\' {
                            escaped = true;
                        } else if c == '"' {
                            in_string = false;
                        }
                        continue;
                    }
                    match c {
                        '"' => in_string = true,
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some((open, open + j + 1));
                            }
                        }
                        _ => {}
                    }
                }
                return None;
            }
        }
        from = at;
    }
    None
}

fn is_platform(name: &str) -> bool {
    name == "php"
        || name.starts_with("ext-")
        || name.starts_with("lib-")
        || name == "composer-plugin-api"
        || name == "composer-runtime-api"
        || name == "composer"
}

/// Problems of a `composer.json` (in `root`) against `composer.lock` and `vendor/`.
pub fn inspect_composer_json(root: &Path, text: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    let Some(facts) = ComposerFacts::parse(root, text) else {
        return out;
    };
    let lock: Option<serde_json::Value> = std::fs::read_to_string(root.join("composer.lock"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    let Some(lock) = lock else { return out };
    let locked: HashSet<String> = ["packages", "packages-dev"]
        .iter()
        .filter_map(|k| lock.get(*k).and_then(|v| v.as_array()))
        .flatten()
        .filter_map(|p| p.get("name").and_then(|n| n.as_str()))
        .map(|n| n.to_ascii_lowercase())
        .collect();
    let vendor_exists = facts.vendor_dir.is_dir();
    for section in ["require", "require-dev"] {
        let Some((start, end)) = object_span(text, section) else {
            continue;
        };
        let names = if section == "require" {
            &facts.require
        } else {
            &facts.require_dev
        };
        let mut sorted: Vec<&String> = names.iter().collect();
        sorted.sort();
        for name in sorted {
            if is_platform(name) {
                continue;
            }
            let Some(rel) = text[start..end]
                .to_ascii_lowercase()
                .find(&format!("\"{name}\""))
            else {
                continue;
            };
            let at = start + rel;
            let range = TextRange::at(
                TextSize::from(at as u32),
                TextSize::from(name.len() as u32 + 2),
            );
            if !locked.contains(name) {
                out.push(Problem {
                    diagnostic: Diagnostic::new(
                        range,
                        Severity::Warning,
                        COMPOSER_LOCK_SYNC,
                        format!("'{name}' is not in composer.lock: the lock file is out of date"),
                    ),
                    fixes: vec![QuickFix {
                        title: format!("{RUN_COMPOSER_UPDATE}{name}'"),
                        edits: Vec::new(),
                    }],
                });
            } else if vendor_exists && !facts.vendor_dir.join(name).is_dir() {
                out.push(Problem {
                    diagnostic: Diagnostic::new(
                        range,
                        Severity::Warning,
                        COMPOSER_NOT_INSTALLED,
                        format!("'{name}' is not installed"),
                    ),
                    fixes: vec![QuickFix {
                        title: RUN_COMPOSER_INSTALL.into(),
                        edits: Vec::new(),
                    }],
                });
            }
        }
    }
    out
}

#[path = "composer_unused.rs"]
pub mod unused;
