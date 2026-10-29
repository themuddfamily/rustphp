//! `composer.json` editing support: schema-based completion (keys, enum
//! values, package names and versions from Packagist, PSR-4 directories,
//! script references) and validation (syntax, schema keys, package names,
//! version constraints, PSR-4 prefixes and paths, script references).

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

#[path = "remote_schema_cache.rs"]
pub mod remote_schema;

use super::constraint::{recommended_constraint, ComposerVersion, Constraint, Stability};
use super::manifest::{
    is_platform_package, is_valid_package_name, json_members, json_position, JsonKind, JsonMember,
    JsonPosition,
};
use super::packagist::Packagist;

/// Top-level `composer.json` properties (Composer's schema) with a
/// one-line description and the JSON type of their value.
pub const ROOT_KEYS: &[(&str, &str, JsonKind)] = &[
    ("name", "Package name, vendor/name", JsonKind::String),
    ("description", "Short package description", JsonKind::String),
    (
        "version",
        "Package version (usually inferred from VCS)",
        JsonKind::String,
    ),
    (
        "type",
        "Package type: library, project, metapackage, composer-plugin",
        JsonKind::String,
    ),
    ("keywords", "Keywords for searching", JsonKind::Array),
    ("homepage", "Project homepage URL", JsonKind::String),
    ("readme", "Path to the readme", JsonKind::String),
    ("time", "Release date", JsonKind::String),
    ("license", "SPDX license identifier(s)", JsonKind::String),
    ("authors", "Package authors", JsonKind::Array),
    (
        "support",
        "Support information (issues, source, docs, …)",
        JsonKind::Object,
    ),
    ("funding", "Funding links", JsonKind::Array),
    ("require", "Required packages", JsonKind::Object),
    (
        "require-dev",
        "Packages required for development",
        JsonKind::Object,
    ),
    (
        "conflict",
        "Packages that conflict with this one",
        JsonKind::Object,
    ),
    ("replace", "Packages replaced by this one", JsonKind::Object),
    (
        "provide",
        "Virtual packages provided by this one",
        JsonKind::Object,
    ),
    ("suggest", "Suggested packages", JsonKind::Object),
    (
        "autoload",
        "Autoload mapping (psr-4, psr-0, classmap, files)",
        JsonKind::Object,
    ),
    (
        "autoload-dev",
        "Autoload mapping for development",
        JsonKind::Object,
    ),
    ("include-path", "Legacy include paths", JsonKind::Array),
    (
        "target-dir",
        "Deprecated installation target",
        JsonKind::String,
    ),
    (
        "minimum-stability",
        "Minimum stability of packages: stable, RC, beta, alpha, dev",
        JsonKind::String,
    ),
    (
        "prefer-stable",
        "Prefer stable packages when possible",
        JsonKind::Bool,
    ),
    (
        "repositories",
        "Custom package repositories",
        JsonKind::Array,
    ),
    ("config", "Composer configuration", JsonKind::Object),
    ("scripts", "Scripts and event hooks", JsonKind::Object),
    (
        "scripts-descriptions",
        "Descriptions of custom scripts",
        JsonKind::Object,
    ),
    (
        "scripts-aliases",
        "Aliases of custom scripts",
        JsonKind::Object,
    ),
    (
        "extra",
        "Extra data for scripts and plugins",
        JsonKind::Object,
    ),
    (
        "bin",
        "Binaries to symlink into vendor/bin",
        JsonKind::Array,
    ),
    ("archive", "Archive options", JsonKind::Object),
    (
        "abandoned",
        "Marks the package as abandoned",
        JsonKind::String,
    ),
    (
        "non-feature-branches",
        "Branch name patterns that are not feature branches",
        JsonKind::Array,
    ),
    ("php-ext", "PHP extension packaging (PIE)", JsonKind::Object),
    ("$schema", "JSON schema URL", JsonKind::String),
];

const AUTOLOAD_KEYS: &[&str] = &[
    "psr-4",
    "psr-0",
    "classmap",
    "files",
    "exclude-from-classmap",
];

const CONFIG_KEYS: &[&str] = &[
    "allow-plugins",
    "apcu-autoloader",
    "audit",
    "autoloader-suffix",
    "bin-compat",
    "bin-dir",
    "bump-after-update",
    "cache-dir",
    "classmap-authoritative",
    "discard-changes",
    "lock",
    "notify-on-install",
    "optimize-autoloader",
    "platform",
    "platform-check",
    "preferred-install",
    "prepend-autoloader",
    "process-timeout",
    "secure-http",
    "sort-packages",
    "use-include-path",
    "vendor-dir",
];

/// Composer's script events.
pub const SCRIPT_EVENTS: &[&str] = &[
    "pre-install-cmd",
    "post-install-cmd",
    "pre-update-cmd",
    "post-update-cmd",
    "pre-status-cmd",
    "post-status-cmd",
    "pre-archive-cmd",
    "post-archive-cmd",
    "pre-autoload-dump",
    "post-autoload-dump",
    "post-root-package-install",
    "post-create-project-cmd",
    "pre-operations-exec",
    "pre-package-install",
    "post-package-install",
    "pre-package-update",
    "post-package-update",
    "pre-package-uninstall",
    "post-package-uninstall",
];

const PACKAGE_TYPES: &[&str] = &["library", "project", "metapackage", "composer-plugin"];

const LICENSES: &[&str] = &[
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "GPL-2.0-only",
    "GPL-2.0-or-later",
    "GPL-3.0-only",
    "GPL-3.0-or-later",
    "LGPL-2.1-only",
    "LGPL-3.0-or-later",
    "MPL-2.0",
    "ISC",
    "proprietary",
];

const PLATFORM_PACKAGES: &[(&str, &str)] = &[
    ("php", "The PHP version"),
    ("php-64bit", "A 64-bit PHP"),
    ("composer-runtime-api", "The Composer runtime API version"),
    ("composer-plugin-api", "The Composer plugin API version"),
    ("ext-ctype", "PHP extension"),
    ("ext-curl", "PHP extension"),
    ("ext-dom", "PHP extension"),
    ("ext-fileinfo", "PHP extension"),
    ("ext-gd", "PHP extension"),
    ("ext-iconv", "PHP extension"),
    ("ext-intl", "PHP extension"),
    ("ext-json", "PHP extension"),
    ("ext-libxml", "PHP extension"),
    ("ext-mbstring", "PHP extension"),
    ("ext-openssl", "PHP extension"),
    ("ext-pcntl", "PHP extension"),
    ("ext-pdo", "PHP extension"),
    ("ext-pdo_mysql", "PHP extension"),
    ("ext-pdo_pgsql", "PHP extension"),
    ("ext-redis", "PHP extension"),
    ("ext-simplexml", "PHP extension"),
    ("ext-sodium", "PHP extension"),
    ("ext-tokenizer", "PHP extension"),
    ("ext-xml", "PHP extension"),
    ("ext-zip", "PHP extension"),
];

const PHP_CONSTRAINTS: &[&str] = &["^8.1", "^8.2", "^8.3", "^8.4", ">=8.1", "^7.4 || ^8.0"];

/// What a completion inserts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Property,
    Value,
    Package,
    Version,
    Path,
    Script,
}

/// A completion proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    /// Replaces `range`.
    pub insert: String,
    pub detail: String,
    pub kind: ItemKind,
    pub range: Range<usize>,
}

/// Package names and versions for completion. The IDE passes a
/// cache-only source on the UI thread and [`Packagist`] on workers.
pub trait PackageSource {
    /// `(name, description)` of packages matching `prefix`.
    fn search(&self, prefix: &str) -> Vec<(String, String)>;
    /// Versions of `package`, newest first.
    fn versions(&self, package: &str) -> Vec<String>;
    /// Named dev branches and provenance-backed numeric aliases, with details.
    fn development_versions(&self, _package: &str) -> Vec<(String, String)> {
        Vec::new()
    }
}

impl PackageSource for Packagist {
    fn search(&self, prefix: &str) -> Vec<(String, String)> {
        match Packagist::search(self, prefix, 20) {
            Ok((hits, _)) => hits.into_iter().map(|h| (h.name, h.description)).collect(),
            Err(e) => {
                log::debug!("Packagist search for {prefix:?} failed: {e:#}");
                Vec::new()
            }
        }
    }

    fn versions(&self, package: &str) -> Vec<String> {
        Packagist::versions(self, package).unwrap_or_default()
    }
    fn development_versions(&self, package: &str) -> Vec<(String, String)> {
        self.package(package)
            .map(|(package, _)| package.development_proposals())
            .unwrap_or_default()
    }
}

/// A source that only reads the Packagist cache (never blocks on the
/// network).
pub struct CachedPackages<'a>(pub &'a Packagist);

impl PackageSource for CachedPackages<'_> {
    fn search(&self, prefix: &str) -> Vec<(String, String)> {
        let names = self.0.cached_names();
        super::packagist::rank_names(prefix, &names, 20)
            .into_iter()
            .map(|n| {
                let d = self
                    .0
                    .cached_package(&n)
                    .map(|p| p.description)
                    .unwrap_or_default();
                (n, d)
            })
            .collect()
    }

    fn versions(&self, package: &str) -> Vec<String> {
        self.0
            .cached_package(package)
            .map(|p| p.versions)
            .unwrap_or_default()
    }
    fn development_versions(&self, package: &str) -> Vec<(String, String)> {
        self.0
            .cached_package(package)
            .map(|package| package.development_proposals())
            .unwrap_or_default()
    }
}

/// No package data (offline and nothing cached).
pub struct NoPackages;

impl PackageSource for NoPackages {
    fn search(&self, _: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn versions(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
}

fn is_requirement_section(key: &str) -> bool {
    matches!(
        key,
        "require" | "require-dev" | "conflict" | "replace" | "provide" | "suggest"
    )
}

/// Completion proposals at byte `offset` of a `composer.json`.
pub fn complete(
    text: &str,
    offset: usize,
    project: Option<&Path>,
    packages: &dyn PackageSource,
) -> Vec<CompletionItem> {
    complete_with_local_schema(text, offset, project, false, packages)
}

/// Completion with explicit project trust for local and cached remote `$schema` documents.
/// Untrusted or unavailable references leave bundled Composer completion intact.
pub fn complete_with_local_schema(
    text: &str,
    offset: usize,
    project: Option<&Path>,
    trusted: bool,
    packages: &dyn PackageSource,
) -> Vec<CompletionItem> {
    let Some(position) = json_position(text, offset) else {
        return Vec::new();
    };
    let lower = |s: &str| s.to_ascii_lowercase();
    let mut out = Vec::new();
    let mk =
        |label: String, insert: String, detail: String, kind: ItemKind, range: &Range<usize>| {
            CompletionItem {
                label,
                insert,
                detail,
                kind,
                range: range.clone(),
            }
        };
    // Members already present in the enclosing object are not proposed again.
    let members = json_members(text);
    let local_schema = project_schema(&members, project, trusted).ok().flatten();
    let siblings = |path: &[String]| -> Vec<String> {
        members
            .iter()
            .filter(|m| m.path.len() == path.len() + 1 && m.path[..path.len()] == *path)
            .map(|m| m.key().to_string())
            .collect()
    };
    match &position {
        JsonPosition::Key {
            path,
            prefix,
            range,
            quoted,
        } => {
            let present = siblings(path);
            let key_insert = |key: &str, kind: JsonKind| -> String {
                if *quoted {
                    key.to_string()
                } else {
                    let value = match kind {
                        JsonKind::Object => "{}",
                        JsonKind::Array => "[]",
                        JsonKind::Bool => "true",
                        _ => "\"\"",
                    };
                    format!("\"{key}\": {value}")
                }
            };
            let mut keys: Vec<(&str, String, JsonKind)> = match path.as_slice() {
                [] => ROOT_KEYS
                    .iter()
                    .map(|(k, d, t)| (*k, d.to_string(), *t))
                    .collect(),
                [section] if is_requirement_section(section) => {
                    let mut v: Vec<(String, String)> = PLATFORM_PACKAGES
                        .iter()
                        .filter(|(n, _)| n.starts_with(&lower(prefix)))
                        .map(|(n, d)| (n.to_string(), d.to_string()))
                        .collect();
                    if prefix.len() >= 2 && !lower(prefix).starts_with("ext-") {
                        v.extend(packages.search(prefix));
                    }
                    for (name, description) in v {
                        if present.iter().any(|p| p.eq_ignore_ascii_case(&name))
                            && !name.eq_ignore_ascii_case(prefix)
                        {
                            continue;
                        }
                        let insert = if *quoted {
                            name.clone()
                        } else {
                            format!("\"{name}\": \"\"")
                        };
                        out.push(mk(name, insert, description, ItemKind::Package, range));
                    }
                    return dedup(out);
                }
                [a] if a == "autoload" || a == "autoload-dev" => AUTOLOAD_KEYS
                    .iter()
                    .map(|k| {
                        let t = if matches!(*k, "psr-4" | "psr-0") {
                            JsonKind::Object
                        } else {
                            JsonKind::Array
                        };
                        (*k, String::new(), t)
                    })
                    .collect(),
                [c] if c == "config" => CONFIG_KEYS
                    .iter()
                    .map(|k| (*k, String::new(), JsonKind::String))
                    .collect(),
                [s] if s == "scripts" => SCRIPT_EVENTS
                    .iter()
                    .map(|k| (*k, "Script event".to_string(), JsonKind::String))
                    .collect(),
                _ => Vec::new(),
            };
            if path.is_empty() {
                if let Some(properties) = local_schema
                    .as_ref()
                    .and_then(|schema| schema.value.get("properties"))
                    .and_then(serde_json::Value::as_object)
                {
                    for (name, definition) in properties {
                        if !keys.iter().any(|(builtin, _, _)| *builtin == name) {
                            keys.push((
                                name.as_str(),
                                definition
                                    .get("description")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("Local schema property")
                                    .to_string(),
                                schema_value_kind(definition),
                            ));
                        }
                    }
                }
            }
            for (key, detail, kind) in keys {
                if present.iter().any(|p| p == key) || !key.starts_with(prefix.as_str()) {
                    continue;
                }
                out.push(mk(
                    key.to_string(),
                    key_insert(key, kind),
                    detail,
                    ItemKind::Property,
                    range,
                ));
            }
        }
        JsonPosition::Value {
            path,
            prefix,
            range,
            quoted,
        } => {
            let wrap = |v: &str| {
                if *quoted {
                    v.to_string()
                } else {
                    format!("\"{v}\"")
                }
            };
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            match path.as_slice() {
                ["type"] => {
                    for t in PACKAGE_TYPES
                        .iter()
                        .filter(|t| t.starts_with(prefix.as_str()))
                    {
                        out.push(mk(
                            t.to_string(),
                            wrap(t),
                            String::new(),
                            ItemKind::Value,
                            range,
                        ));
                    }
                }
                ["minimum-stability"] => {
                    for s in Stability::NAMES
                        .iter()
                        .filter(|s| lower(s).starts_with(&lower(prefix)))
                    {
                        out.push(mk(
                            s.to_string(),
                            wrap(s),
                            String::new(),
                            ItemKind::Value,
                            range,
                        ));
                    }
                }
                ["license"] => {
                    for l in LICENSES
                        .iter()
                        .filter(|l| lower(l).starts_with(&lower(prefix)))
                    {
                        out.push(mk(
                            l.to_string(),
                            wrap(l),
                            String::new(),
                            ItemKind::Value,
                            range,
                        ));
                    }
                }
                ["prefer-stable"] if !*quoted => {
                    for b in ["true", "false"] {
                        out.push(mk(
                            b.into(),
                            b.into(),
                            String::new(),
                            ItemKind::Value,
                            range,
                        ));
                    }
                }
                [section, package] if is_requirement_section(section) && *section != "suggest" => {
                    for (label, detail) in version_proposals(package, packages) {
                        if label.starts_with(prefix.as_str()) || prefix.is_empty() {
                            out.push(mk(
                                label.clone(),
                                wrap(&label),
                                detail,
                                ItemKind::Version,
                                range,
                            ));
                        }
                    }
                }
                [a, kind, _]
                    if (*a == "autoload" || *a == "autoload-dev")
                        && (*kind == "psr-4" || *kind == "psr-0") =>
                {
                    for dir in directories(project, prefix) {
                        out.push(mk(
                            dir.clone(),
                            wrap(&dir),
                            String::new(),
                            ItemKind::Path,
                            range,
                        ));
                    }
                }
                ["scripts", _] => {
                    for s in script_references(&members, prefix) {
                        out.push(mk(
                            s.clone(),
                            wrap(&s),
                            "Script".into(),
                            ItemKind::Script,
                            range,
                        ));
                    }
                }
                _ => {}
            }
        }
        JsonPosition::Element {
            path,
            prefix,
            range,
            quoted,
        } => {
            let wrap = |v: &str| {
                if *quoted {
                    v.to_string()
                } else {
                    format!("\"{v}\"")
                }
            };
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            match path.as_slice() {
                [a, ..] if *a == "autoload" || *a == "autoload-dev" => {
                    for dir in directories(project, prefix) {
                        out.push(mk(
                            dir.clone(),
                            wrap(&dir),
                            String::new(),
                            ItemKind::Path,
                            range,
                        ));
                    }
                }
                ["scripts", _] => {
                    for s in script_references(&members, prefix) {
                        out.push(mk(
                            s.clone(),
                            wrap(&s),
                            "Script".into(),
                            ItemKind::Script,
                            range,
                        ));
                    }
                }
                ["license"] => {
                    for l in LICENSES
                        .iter()
                        .filter(|l| lower(l).starts_with(&lower(prefix)))
                    {
                        out.push(mk(
                            l.to_string(),
                            wrap(l),
                            String::new(),
                            ItemKind::Value,
                            range,
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    dedup(out)
}

fn dedup(mut items: Vec<CompletionItem>) -> Vec<CompletionItem> {
    let mut seen = std::collections::HashSet::new();
    items.retain(|i| seen.insert(i.label.clone()));
    items
}

/// Version proposals for a package: the recommended caret constraint of
/// the latest stable release, the latest release of each earlier major
/// line, then exact versions; platform packages get common constraints.
pub fn version_proposals(package: &str, packages: &dyn PackageSource) -> Vec<(String, String)> {
    if package.eq_ignore_ascii_case("php") {
        return PHP_CONSTRAINTS
            .iter()
            .map(|c| (c.to_string(), "PHP version".into()))
            .collect();
    }
    if is_platform_package(package) {
        return vec![("*".into(), "Any version".into())];
    }
    let versions = packages.versions(package);
    let mut out: Vec<(String, String)> = Vec::new();
    let mut majors_seen = Vec::new();
    for v in &versions {
        let Some(parsed) = ComposerVersion::parse(v) else {
            continue;
        };
        if !parsed.is_stable() {
            continue;
        }
        let major = parsed.parts[0];
        if majors_seen.contains(&major) || majors_seen.len() >= 4 {
            continue;
        }
        majors_seen.push(major);
        if let Some(c) = recommended_constraint(v) {
            out.push((c, format!("latest {v}")));
        }
    }
    for v in versions.iter().take(15) {
        let exact = v.trim_start_matches(['v', 'V']).to_string();
        if !out.iter().any(|(l, _)| *l == exact) {
            out.push((exact, "exact version".into()));
        }
    }
    for (version, detail) in packages.development_versions(package) {
        if !out.iter().any(|(label, _)| *label == version) {
            out.push((version, detail));
        }
    }
    out.push(("*".into(), "any version".into()));
    out
}

/// Project directories (with a trailing `/`) under the typed prefix.
fn directories(project: Option<&Path>, prefix: &str) -> Vec<String> {
    let Some(project) = project else {
        return Vec::new();
    };
    let (base, partial) = match prefix.rfind('/') {
        Some(i) => (&prefix[..=i], &prefix[i + 1..]),
        None => ("", prefix),
    };
    let mut out: Vec<String> = std::fs::read_dir(project.join(base))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && n != "vendor" && n.starts_with(partial))
        .map(|n| format!("{base}{n}/"))
        .collect();
    out.sort();
    out
}

/// `@name` references to the other scripts (and Composer's `@php` /
/// `@composer` / `@putenv` prefixes).
fn script_references(members: &[JsonMember], prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = ["@php ", "@composer ", "@putenv "]
        .iter()
        .map(|s| s.to_string())
        .collect();
    out.extend(
        members
            .iter()
            .filter(|m| m.path.len() == 2 && m.path[0] == "scripts")
            .map(|m| format!("@{}", m.path[1])),
    );
    out.retain(|s| s.starts_with(prefix));
    out
}

/// Problem severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A problem found in `composer.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestProblem {
    pub range: Range<usize>,
    pub message: String,
    pub severity: Severity,
}

/// Validates a `composer.json` source; `project` enables PSR-4 path checks.
/// Local schema files require the explicit trusted-project variant below.
pub fn validate(text: &str, project: Option<&Path>) -> Vec<ManifestProblem> {
    validate_with_local_schema(text, project, false)
}

/// Validate using a trusted local or cached remote `$schema`. This function
/// never fetches remote resources; request them asynchronously via `remote_schema`.
pub fn validate_with_local_schema(
    text: &str,
    project: Option<&Path>,
    trusted: bool,
) -> Vec<ManifestProblem> {
    let mut problems = Vec::new();
    let mut add = |range: Range<usize>, message: String, severity: Severity| {
        problems.push(ManifestProblem {
            range,
            message,
            severity,
        })
    };
    match serde_json::from_str::<serde_json::Value>(text) {
        Err(e) => {
            let offset = line_col_offset(text, e.line(), e.column());
            add(
                offset..(offset + 1).min(text.len()).max(offset),
                format!("Invalid JSON: {e}"),
                Severity::Error,
            );
            return problems;
        }
        Ok(v) if !v.is_object() => {
            add(
                0..text.len().min(1),
                "composer.json must contain a JSON object".into(),
                Severity::Error,
            );
            return problems;
        }
        Ok(_) => {}
    }
    let members = json_members(text);
    let schema = match project_schema(&members, project, trusted) {
        Ok(schema) => schema,
        Err(message) => {
            if let Some(reference) = members.iter().find(|m| m.path == ["$schema"]) {
                add(reference.value_range.clone(), message, Severity::Warning);
            }
            None
        }
    };
    if schema.is_some() {
        if let (Some(project), Some(reference)) = (
            project,
            members.iter().find(|member| member.path == ["$schema"]),
        ) {
            if let Some(message) = reference
                .string_value
                .as_deref()
                .and_then(|url| remote_schema::warning(project, url))
            {
                add(reference.value_range.clone(), message, Severity::Warning);
            }
        }
    }
    let at = |path: &[&str]| {
        members
            .iter()
            .find(|m| m.path.iter().map(String::as_str).eq(path.iter().copied()))
    };
    for m in members.iter().filter(|m| m.path.len() == 1) {
        let key = m.key();
        match ROOT_KEYS.iter().find(|(k, _, _)| *k == key) {
            None if schema.is_some() || schema_root_key(key) => {}
            None => add(
                m.key_range.clone(),
                format!("Unknown property `{key}`"),
                Severity::Warning,
            ),
            Some((_, _, kind)) => {
                let ok = m.kind == *kind
                    || (key == "license" && m.kind == JsonKind::Array)
                    || (key == "abandoned" && m.kind == JsonKind::Bool)
                    || (key == "repositories" && m.kind == JsonKind::Object);
                if !ok {
                    add(
                        m.value_range.clone(),
                        format!("`{key}` must be {}", kind_name(*kind)),
                        Severity::Error,
                    );
                }
            }
        }
    }
    if let Some(m) = at(&["name"]) {
        if let Some(name) = &m.string_value {
            if !is_valid_package_name(name) {
                add(
                    m.value_range.clone(),
                    format!("`{name}` is not a valid package name (lower-case vendor/name)"),
                    Severity::Error,
                );
            }
        }
    }
    if let Some(m) = at(&["minimum-stability"]) {
        if let Some(s) = &m.string_value {
            if Stability::parse(s).is_none()
                || matches!(
                    s.to_ascii_lowercase().as_str(),
                    "patch" | "pl" | "p" | "a" | "b"
                )
            {
                add(
                    m.value_range.clone(),
                    format!("Invalid stability `{s}`: use stable, RC, beta, alpha or dev"),
                    Severity::Error,
                );
            }
        }
    }
    let mut seen_require: Vec<String> = Vec::new();
    let locked_aliases = if text.contains(" as ") {
        project
            .map(super::lock::project_lock_aliases)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let installed_aliases = if text.contains(" as ") {
        project
            .and_then(|root| {
                super::manifest::ComposerJson::parse(text)
                    .ok()
                    .map(|manifest| {
                        super::lock::project_installed_aliases(root, &manifest.vendor_dir)
                    })
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    for section in ["require", "require-dev", "conflict", "replace", "provide"] {
        for m in members
            .iter()
            .filter(|m| m.path.len() == 2 && m.path[0] == section)
        {
            let name = m.key();
            if !is_platform_package(name) && !is_valid_package_name(name) {
                let lower = name.to_ascii_lowercase();
                let hint = if is_valid_package_name(&lower) {
                    format!(" (did you mean `{lower}`?)")
                } else {
                    String::new()
                };
                add(
                    m.key_range.clone(),
                    format!("`{name}` is not a valid package name{hint}"),
                    Severity::Error,
                );
            }
            let Some(constraint) = &m.string_value else {
                add(
                    m.value_range.clone(),
                    "The version constraint must be a string".into(),
                    Severity::Error,
                );
                continue;
            };
            match Constraint::parse(constraint) {
                Err(e) => add(m.value_range.clone(), format!("{e}"), Severity::Error),
                Ok(parsed) if section == "require" || section == "require-dev" => {
                    if parsed.is_unsatisfiable() {
                        add(
                            m.value_range.clone(),
                            format!("No version can satisfy `{constraint}`; check the intersecting bounds"),
                            Severity::Error,
                        );
                    } else {
                        let locked: Vec<bool> = locked_aliases
                            .iter()
                            .filter(|alias| alias.package.eq_ignore_ascii_case(name))
                            .filter_map(|alias| {
                                parsed.matches_locked_alias(&alias.source, &alias.numeric)
                            })
                            .collect();
                        let from = if locked.is_empty() {
                            "Installed"
                        } else {
                            "Locked"
                        };
                        let proven: Vec<bool> = if locked.is_empty() {
                            installed_aliases
                                .iter()
                                .filter(|alias| alias.package.eq_ignore_ascii_case(name))
                                .filter_map(|alias| {
                                    parsed.matches_locked_alias(&alias.source, &alias.numeric)
                                })
                                .collect()
                        } else {
                            locked
                        };
                        if !proven.is_empty() && !proven.iter().any(|matched| *matched) {
                            add(
                                m.value_range.clone(),
                                format!("{from} branch alias for `{name}` does not satisfy `{constraint}`; refresh Composer metadata"),
                                Severity::Warning,
                            );
                        } else if let Some(message) = constraint_warning(constraint) {
                            add(m.value_range.clone(), message, Severity::Warning);
                        }
                    }
                }
                Ok(_) => {}
            }
            if section == "require" || section == "require-dev" {
                let lower = name.to_ascii_lowercase();
                if seen_require.contains(&lower) {
                    add(
                        m.key_range.clone(),
                        format!("`{name}` is required in both require and require-dev"),
                        Severity::Warning,
                    );
                }
                seen_require.push(lower);
            }
        }
    }
    for autoload in ["autoload", "autoload-dev"] {
        for kind in ["psr-4", "psr-0"] {
            for m in members
                .iter()
                .filter(|m| m.path.len() == 3 && m.path[0] == autoload && m.path[1] == kind)
            {
                let prefix = m.key();
                if kind == "psr-4" && !prefix.is_empty() && !prefix.ends_with('\\') {
                    add(
                        m.key_range.clone(),
                        format!(
                            "PSR-4 prefix `{prefix}` must end with a namespace separator (`\\\\`)"
                        ),
                        Severity::Error,
                    );
                }
                let Some(project) = project else { continue };
                let paths: Vec<(String, Range<usize>)> = match m.kind {
                    JsonKind::String => vec![(
                        m.string_value.clone().unwrap_or_default(),
                        m.value_range.clone(),
                    )],
                    JsonKind::Array => array_strings(text, &m.value_range),
                    _ => Vec::new(),
                };
                for (path, range) in paths {
                    if !path.is_empty() && !project.join(&path).is_dir() {
                        add(
                            range,
                            format!("Directory `{path}` does not exist"),
                            Severity::Warning,
                        );
                    }
                }
            }
        }
    }
    let script_names: Vec<String> = members
        .iter()
        .filter(|m| m.path.len() == 2 && m.path[0] == "scripts")
        .map(|m| m.path[1].clone())
        .collect();
    for m in members
        .iter()
        .filter(|m| m.path.len() == 2 && m.path[0] == "scripts")
    {
        let refs: Vec<(String, Range<usize>)> = match m.kind {
            JsonKind::String => vec![(
                m.string_value.clone().unwrap_or_default(),
                m.value_range.clone(),
            )],
            JsonKind::Array => array_strings(text, &m.value_range),
            _ => Vec::new(),
        };
        for (command, range) in refs {
            let Some(target) = command.strip_prefix('@') else {
                continue;
            };
            let target = target.split_whitespace().next().unwrap_or("");
            if matches!(target, "php" | "composer" | "putenv" | "additional_args")
                || target.is_empty()
            {
                continue;
            }
            if !script_names.iter().any(|s| s == target) {
                add(
                    range,
                    format!("Unknown script `@{target}`"),
                    Severity::Warning,
                );
            }
        }
    }
    // Composer's JSON schema: everything the checks above do not cover
    // (`$ref`'d definitions such as `repositories`, `config`, `extra`
    // shapes), reported once per member.
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        for (range, message) in schema_problems(
            &value,
            &members,
            schema.as_ref().map(|loaded| &loaded.validator),
        ) {
            let covered = problems.iter().any(|p: &ManifestProblem| {
                p.range.start <= range.start && range.end <= p.range.end.max(p.range.start + 1)
            });
            if !covered {
                problems.push(ManifestProblem {
                    range,
                    message,
                    severity: Severity::Error,
                });
            }
        }
    }
    problems
}

/// Composer's `validate` warnings: unbounded constraints.
fn constraint_warning(constraint: &str) -> Option<String> {
    let c = constraint.trim();
    if c == "*" || c == "@dev" || c == "*@dev" {
        return Some(
            "Unbound version constraint `*`: it may install incompatible future versions".into(),
        );
    }
    let unbounded = c.replace("||", "|").split('|').any(|alt| {
        let parts: Vec<&str> = alt.split([',', ' ']).filter(|p| !p.is_empty()).collect();
        parts
            .iter()
            .any(|p| p.starts_with(">=") || (p.starts_with('>') && !p.starts_with(">=")))
            && !parts.iter().any(|p| p.starts_with('<'))
    });
    unbounded.then(|| format!("Unbound version constraint `{c}`: add an upper bound (e.g. `^`)"))
}

fn kind_name(kind: JsonKind) -> &'static str {
    match kind {
        JsonKind::Object => "an object",
        JsonKind::Array => "an array",
        JsonKind::String => "a string",
        JsonKind::Number => "a number",
        JsonKind::Bool => "a boolean",
        JsonKind::Null => "null",
        JsonKind::Invalid => "valid JSON",
    }
}

/// The string elements of an array value with their ranges (quotes
/// included).
fn array_strings(text: &str, range: &Range<usize>) -> Vec<(String, Range<usize>)> {
    let Some(slice) = text.get(range.clone()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let bytes = slice.as_bytes();
    let mut i = 0;
    let mut depth = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth -= 1,
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                let end = (i + 1).min(bytes.len());
                if depth == 1 {
                    let raw = &slice[start..end];
                    if let Ok(s) = serde_json::from_str::<String>(raw) {
                        out.push((s, range.start + start..range.start + end));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn line_col_offset(text: &str, line: usize, column: usize) -> usize {
    let mut offset = 0;
    for (i, l) in text.split_inclusive('\n').enumerate() {
        if i + 1 == line {
            return (offset + column.saturating_sub(1)).min(text.len());
        }
        offset += l.len();
    }
    text.len()
}

/// Composer's schema (`res/composer-schema.json`, MIT; see
/// `data/NOTICE-composer-schema.txt`).
const COMPOSER_SCHEMA: &str = include_str!("../../data/composer-schema.json");

fn composer_schema() -> Option<&'static serde_json::Value> {
    static SCHEMA: std::sync::OnceLock<Option<serde_json::Value>> = std::sync::OnceLock::new();
    SCHEMA
        .get_or_init(|| serde_json::from_str(COMPOSER_SCHEMA).ok())
        .as_ref()
}

const MAX_LOCAL_SCHEMA_BYTES: u64 = 256 * 1024;

struct LoadedSchema {
    value: serde_json::Value,
    validator: jsonschema::Validator,
}

fn project_schema(
    members: &[JsonMember],
    project: Option<&Path>,
    trusted: bool,
) -> Result<Option<Arc<LoadedSchema>>, String> {
    use std::io::Read;
    use std::path::Component;

    let Some(reference) = members
        .iter()
        .find(|member| member.path == ["$schema"])
        .and_then(|member| member.string_value.as_deref())
    else {
        return Ok(None);
    };
    if matches!(
        reference,
        "https://getcomposer.org/schema.json" | "http://getcomposer.org/schema.json"
    ) {
        return Ok(None);
    }
    if reference.starts_with("http://") || reference.starts_with("https://") {
        let root = project.ok_or("Open a project to resolve its remote JSON schema")?;
        return remote_schema::cached(root, reference, trusted).map(Some);
    }
    if reference.contains("://") || reference.starts_with("file:") {
        return Err(
            "Only HTTP(S) remote JSON schemas are supported; using bundled Composer schema".into(),
        );
    }
    if !trusted {
        return Err(
            "Trust the project to use its local JSON schema; using bundled Composer schema".into(),
        );
    }
    let root = project.ok_or("Open a project to resolve its local JSON schema")?;
    let relative = Path::new(reference);
    if reference.is_empty()
        || reference.len() > 4096
        || reference
            .chars()
            .any(|c| matches!(c, '\\' | ':' | '#' | '?' | '\0'))
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("JSON schema must be a relative project-local file path".into());
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|_| "Cannot resolve project directory for local JSON schema")?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|_| "Cannot read local JSON schema; using bundled Composer schema")?;
    if !path.starts_with(&canonical_root) || !path.is_file() {
        return Err("JSON schema must be a regular file inside the project".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .map_err(|_| "Cannot open local JSON schema")?
        .take(MAX_LOCAL_SCHEMA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read local JSON schema")?;
    if bytes.len() as u64 > MAX_LOCAL_SCHEMA_BYTES {
        return Err("Local JSON schema exceeds 256 KiB".into());
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Local JSON schema is not valid JSON; using bundled Composer schema")?;
    compile_project_schema(value).map(|schema| Some(Arc::new(schema)))
}

/// Compile only self-contained Draft 4 schemas. Reject external refs before
/// invoking jsonschema, whose default retriever must never perform implicit IO.
fn compile_project_schema(value: serde_json::Value) -> Result<LoadedSchema, String> {
    let Some(object) = value.as_object() else {
        return Err("Custom JSON schema must contain an object".into());
    };
    fn external_ref(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(object) => object.iter().any(|(key, value)| {
                (key == "$ref"
                    && value
                        .as_str()
                        .is_some_and(|reference| !reference.starts_with('#')))
                    || external_ref(value)
            }),
            serde_json::Value::Array(values) => values.iter().any(external_ref),
            _ => false,
        }
    }
    if external_ref(&value) {
        return Err("External $ref resources are unsupported in custom JSON schemas; bundle definitions with internal # references".into());
    }
    if let Some(draft) = object.get("$schema").and_then(serde_json::Value::as_str) {
        if !matches!(
            draft,
            "http://json-schema.org/draft-04/schema#" | "https://json-schema.org/draft-04/schema#"
        ) {
            return Err("Only Draft 4 custom JSON schemas are supported offline".into());
        }
    }
    let mut compiled = value.clone();
    compiled["$schema"] = "http://json-schema.org/draft-04/schema#".into();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft4)
        .build(&compiled)
        .map_err(|_| "Cannot compile custom JSON schema offline; using bundled Composer schema")?;
    Ok(LoadedSchema { value, validator })
}

fn schema_value_kind(value: &serde_json::Value) -> JsonKind {
    match value.get("type").and_then(serde_json::Value::as_str) {
        Some("object") => JsonKind::Object,
        Some("array") => JsonKind::Array,
        Some("boolean") => JsonKind::Bool,
        Some("integer" | "number") => JsonKind::Number,
        _ => JsonKind::String,
    }
}

fn schema_root_key(key: &str) -> bool {
    composer_schema()
        .and_then(|schema| schema.get("properties"))
        .and_then(|properties| properties.get(key))
        .is_some()
}

/// Schema violations as (member range, message).
fn schema_problems(
    value: &serde_json::Value,
    members: &[super::manifest::JsonMember],
    local_validator: Option<&jsonschema::Validator>,
) -> Vec<(Range<usize>, String)> {
    static VALIDATOR: std::sync::OnceLock<Option<jsonschema::Validator>> =
        std::sync::OnceLock::new();
    let Some(validator) = local_validator.or_else(|| {
        VALIDATOR
            .get_or_init(|| {
                let mut schema = composer_schema()?.clone();
                // The bundled meta-schema (the `https` URL would be fetched).
                schema.as_object_mut()?.insert(
                    "$schema".into(),
                    "http://json-schema.org/draft-04/schema#".into(),
                );
                jsonschema::options()
                    .with_draft(jsonschema::Draft::Draft4)
                    .build(&schema)
                    .ok()
            })
            .as_ref()
    }) else {
        return Vec::new();
    };
    let mut out: Vec<(Range<usize>, String)> = Vec::new();
    for error in validator.iter_errors(value).take(64) {
        let pointer = error.instance_path.to_string();
        let path: Vec<String> = pointer
            .split('/')
            .skip(1)
            .map(|p| p.replace("~1", "/").replace("~0", "~"))
            .collect();
        // The deepest member on the path (array indices have no member).
        let mut range = 0..0;
        for len in (1..=path.len()).rev() {
            if let Some(m) = members.iter().find(|m| {
                m.path
                    .iter()
                    .map(String::as_str)
                    .eq(path[..len].iter().map(String::as_str))
            }) {
                range = if len == path.len() || m.kind == JsonKind::Array {
                    // Array indices have no JsonMember of their own. Point at
                    // the containing value rather than its unrelated key.
                    m.value_range.clone()
                } else {
                    m.key_range.clone()
                };
                break;
            }
        }
        // Unknown top-level keys are reported by the key check above.
        if pointer.is_empty()
            && local_validator.is_none()
            && error.to_string().contains("Additional properties")
        {
            continue;
        }
        let field = if pointer.is_empty() {
            "composer.json".to_string()
        } else {
            format!("`{}`", path.join("."))
        };
        let message = format!("{field}: {error}");
        if !out.iter().any(|(r, _)| *r == range) {
            out.push((range, message));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl PackageSource for Fake {
        fn search(&self, prefix: &str) -> Vec<(String, String)> {
            ["monolog/monolog", "psr/log"]
                .iter()
                .filter(|n| n.contains(prefix))
                .map(|n| (n.to_string(), format!("{n} description")))
                .collect()
        }
        fn versions(&self, package: &str) -> Vec<String> {
            if package == "monolog/monolog" {
                ["3.5.0", "3.4.0", "3.0.0-RC1", "2.9.2", "1.27.1"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            } else {
                Vec::new()
            }
        }
    }

    fn complete_at(text_with_cursor: &str, project: Option<&Path>) -> Vec<CompletionItem> {
        let offset = text_with_cursor.find('|').unwrap();
        complete(
            &text_with_cursor.replacen('|', "", 1),
            offset,
            project,
            &Fake,
        )
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn completes_root_keys_and_values() {
        let items = complete_at("{\n  \"name\": \"a/b\",\n  \"re|\"\n}", None);
        assert_eq!(
            labels(&items),
            [
                "readme",
                "require",
                "require-dev",
                "replace",
                "repositories"
            ]
        );
        assert_eq!(items[1].insert, "require");
        // Without quotes the whole member is inserted.
        let items = complete_at("{\n  \"name\": \"a/b\",\n  |\n}", None);
        let req = items.iter().find(|i| i.label == "require").unwrap();
        assert_eq!(req.insert, "\"require\": {}");
        assert!(
            !items.iter().any(|i| i.label == "name"),
            "present keys are skipped"
        );
        assert_eq!(
            labels(&complete_at(r#"{"type": "|"}"#, None)),
            PACKAGE_TYPES
        );
        assert_eq!(
            labels(&complete_at(r#"{"minimum-stability": "b|"}"#, None)),
            ["beta"]
        );
        assert_eq!(
            labels(&complete_at(r#"{"autoload": {"p|"}}"#, None)),
            ["psr-4", "psr-0"]
        );
        assert!(labels(&complete_at(r#"{"scripts": {"post-a|"}}"#, None))
            .contains(&"post-autoload-dump"));
    }

    #[test]
    fn completes_packages_and_versions() {
        let items = complete_at(r#"{"require": {"mono|"}}"#, None);
        assert_eq!(labels(&items), ["monolog/monolog"]);
        assert_eq!(items[0].detail, "monolog/monolog description");
        let items = complete_at(r#"{"require": {"ext-mb|"}}"#, None);
        assert_eq!(labels(&items), ["ext-mbstring"]);
        let items = complete_at(r#"{"require": {"monolog/monolog": "|"}}"#, None);
        assert_eq!(
            &labels(&items)[..5],
            ["^3.5", "^2.9", "^1.27", "3.5.0", "3.4.0"]
        );
        assert_eq!(items.last().unwrap().label, "*");
        let items = complete_at(r#"{"require": {"php": "^8|"}}"#, None);
        assert!(labels(&items).contains(&"^8.3"));
        // Packages already required are not proposed again.
        let items = complete_at(r#"{"require": {"monolog/monolog": "^3", "mono|"}}"#, None);
        assert!(items.is_empty(), "{items:?}");
    }

    #[test]
    fn completes_paths_and_script_references() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/Domain")).unwrap();
        std::fs::create_dir_all(dir.path().join("tests")).unwrap();
        std::fs::create_dir_all(dir.path().join("vendor")).unwrap();
        let items = complete_at(
            r#"{"autoload": {"psr-4": {"App\\": "|"}}}"#,
            Some(dir.path()),
        );
        assert_eq!(labels(&items), ["src/", "tests/"]);
        let items = complete_at(
            r#"{"autoload": {"psr-4": {"App\\": ["src/D|"]}}}"#,
            Some(dir.path()),
        );
        assert_eq!(labels(&items), ["src/Domain/"]);
        let items = complete_at(r#"{"scripts": {"test": "phpunit", "ci": ["@t|"]}}"#, None);
        assert_eq!(labels(&items), ["@test"]);
    }

    fn messages(text: &str, project: Option<&Path>) -> Vec<(String, Severity, String)> {
        validate(text, project)
            .into_iter()
            .map(|p| (text[p.range.clone()].to_string(), p.severity, p.message))
            .collect()
    }

    #[test]
    fn validates_syntax_schema_and_constraints() {
        let syntax = validate("{\n  \"name\": \"a/b\",\n}", None);
        assert_eq!(syntax.len(), 1);
        assert!(syntax[0].message.starts_with("Invalid JSON"));
        let found = messages(
            r#"{
  "name": "Acme/Demo",
  "nmae": "x",
  "require": {
    "php": ">=8.1",
    "Monolog/Monolog": "^3.0",
    "psr/log": "^9 garbage",
    "psr/container": "*",
    "symfony/console": 5
  },
  "require-dev": { "psr/log": "^3" },
  "minimum-stability": "beta2",
  "prefer-stable": "yes"
}"#,
            None,
        );
        let has = |piece: &str, sev: Severity, text: &str| {
            found
                .iter()
                .any(|(p, s, m)| p == piece && *s == sev && m.contains(text))
        };
        assert!(
            has("\"Acme/Demo\"", Severity::Error, "not a valid package name"),
            "{found:#?}"
        );
        assert!(has("\"nmae\"", Severity::Warning, "Unknown property"));
        assert!(has("\">=8.1\"", Severity::Warning, "Unbound"));
        assert!(has(
            "\"Monolog/Monolog\"",
            Severity::Error,
            "did you mean `monolog/monolog`"
        ));
        assert!(has(
            "\"^9 garbage\"",
            Severity::Error,
            "invalid version constraint"
        ));
        assert!(has("\"*\"", Severity::Warning, "Unbound"));
        assert!(has("5", Severity::Error, "must be a string"));
        assert!(has(
            "\"psr/log\"",
            Severity::Warning,
            "both require and require-dev"
        ));
        assert!(has("\"beta2\"", Severity::Error, "Invalid stability"));
        assert!(has("\"yes\"", Severity::Error, "must be a boolean"));
        assert!(messages(
            r#"{"require": {"php": "^8.1", "a/b": "^1.0 || ^2.0"}}"#,
            None
        )
        .is_empty());
    }

    #[test]
    fn impossible_require_constraints_are_inspected_without_inventing_a_fix() {
        let text = r#"{"require":{"a/b":">=2 <1","c/d":"^2 <2","e/f":">=2 <1 || ^3"},"require-dev":{"g/h":">1 <=1"},"conflict":{"i/j":">2 <1"}}"#;
        let found = messages(text, None);
        let impossible = |value: &str| {
            found.iter().any(|(range, severity, message)| {
                range == value
                    && *severity == Severity::Error
                    && message.contains("No version can satisfy")
            })
        };
        assert!(impossible("\">=2 <1\""), "{found:#?}");
        assert!(impossible("\">1 <=1\""), "{found:#?}");
        assert!(
            !impossible("\"^2 <2\""),
            "pre-releases can satisfy it: {found:#?}"
        );
        assert!(
            !impossible("\">=2 <1 || ^3\""),
            "one branch is valid: {found:#?}"
        );
        assert!(
            !impossible("\">2 <1\""),
            "conflict does not require an installable version"
        );
    }

    #[test]
    fn locked_alias_diagnostics_require_exact_local_proof() {
        let root = tempfile::tempdir().unwrap();
        let good = r#"{"require":{"vendor/tool":"dev-main as 1.2.x-dev ^1.2"}}"#;
        let stale = r#"{"require":{"vendor/tool":"dev-main as 2.0.x-dev ^2"}}"#;
        let bounded = r#"{"require":{"vendor/tool":"dev-main as 1.2.x-dev >=2"}}"#;
        let warning = |text: &str| {
            messages(text, Some(root.path()))
                .into_iter()
                .filter(|(_, severity, message)| {
                    *severity == Severity::Warning && message.contains("Locked branch alias")
                })
                .collect::<Vec<_>>()
        };
        assert!(
            warning(stale).is_empty(),
            "missing lock is unknown, not incompatible"
        );
        let lock = include_str!("../../tests/fixtures/composer/tiny/inline-alias.lock.json");
        std::fs::write(root.path().join("composer.lock"), lock).unwrap();
        assert!(warning(good).is_empty());
        assert_eq!(warning(stale).len(), 1);
        assert_eq!(warning(bounded).len(), 1);
        let unrelated = r#"{"require":{"vendor/other":"dev-main as 2.0.x-dev ^2"}}"#;
        assert!(warning(unrelated).is_empty());
        let bad_lock = lock.replace("\"version\":\"dev-main\"", "\"version\":\"dev-next\"");
        std::fs::write(root.path().join("composer.lock"), bad_lock).unwrap();
        assert!(
            warning(stale).is_empty(),
            "stale source cannot prove a mismatch"
        );
    }

    #[test]
    fn installed_provider_alias_is_used_only_with_source_evidence() {
        let root = tempfile::tempdir().unwrap();
        let vendor = root.path().join("vendor/composer");
        std::fs::create_dir_all(&vendor).unwrap();
        let installed =
            include_str!("../../tests/fixtures/composer/tiny/inline-alias.installed.json");
        let good = r#"{"require":{"vendor/tool":"dev-main as 1.2.x-dev ^1.2"}}"#;
        let stale = r#"{"require":{"vendor/tool":"dev-main as 2.0.x-dev ^2"}}"#;
        let warnings = |text: &str| {
            messages(text, Some(root.path()))
                .into_iter()
                .filter(|(_, severity, message)| {
                    *severity == Severity::Warning && message.contains("branch alias")
                })
                .collect::<Vec<_>>()
        };
        assert!(
            warnings(stale).is_empty(),
            "no installed metadata is unknown"
        );
        std::fs::write(vendor.join("installed.json"), installed).unwrap();
        assert!(warnings(good).is_empty());
        assert_eq!(warnings(stale).len(), 1);
        assert!(warnings(stale)[0].2.contains("Installed branch alias"));
        assert!(warnings(r#"{"require":{"vendor/other":"dev-main as 2.0.x-dev ^2"}}"#).is_empty());
        std::fs::write(
            vendor.join("installed.json"),
            installed.replace("0123456789abcdef0123456789abcdef01234567", "bad"),
        )
        .unwrap();
        assert!(
            warnings(stale).is_empty(),
            "unverified reference is unknown"
        );
    }

    #[test]
    fn validates_against_the_composer_schema() {
        let text = r#"{
  "require": {"php": "^8.2"},
  "config": {"process-timeout": "soon"},
  "repositories": [{"type": "vcs"}]
}"#;
        let found = validate(text, None);
        let at = |p: &ManifestProblem| &text[p.range.clone()];
        assert!(
            found
                .iter()
                .any(|p| at(p) == "\"soon\"" && p.message.contains("config.process-timeout")),
            "{found:#?}"
        );
        // Array-element errors point to the containing value.
        assert!(
            found
                .iter()
                .any(|p| at(p) == "[{\"type\": \"vcs\"}]" && p.severity == Severity::Error),
            "{found:#?}"
        );
        // A real project manifest (the laravel/laravel skeleton) is clean.
        let laravel = include_str!("../../tests/fixtures/laravel-composer.json");
        let errors: Vec<_> = validate(laravel, None)
            .into_iter()
            .filter(|p| p.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:#?}");
    }

    #[test]
    fn resolves_bundled_references_and_anchors_array_errors_to_values() {
        let valid = r#"{"authors":[{"name":"Ada","email":"ada@example.test"}],"autoload":{"psr-4":{"App\\":"src/"}},"source":{"type":"git","url":"https://example.test/repo.git","reference":"abc"}}"#;
        let errors: Vec<_> = validate(valid, None)
            .into_iter()
            .filter(|p| p.severity == Severity::Error || p.message.contains("Unknown property"))
            .collect();
        assert!(
            errors.is_empty(),
            "schema-valid referenced definitions: {errors:#?}"
        );

        let missing_name = r#"{"authors":[{"email":"ada@example.test"}]}"#;
        let found = messages(missing_name, None);
        assert!(
            found.iter().any(|(range, severity, message)| {
                range == "[{\"email\":\"ada@example.test\"}]"
                    && *severity == Severity::Error
                    && message.contains("authors.0")
            }),
            "authors $ref required name: {found:#?}"
        );

        let invalid_path = r#"{"autoload":{"psr-4":{"App\\":["src/",42]}}}"#;
        let found = messages(invalid_path, None);
        assert!(
            found.iter().any(|(range, severity, message)| {
                range == "[\"src/\",42]"
                    && *severity == Severity::Error
                    && message.contains("autoload.psr-4.App\\.1")
            }),
            "autoload $ref validates array element types: {found:#?}"
        );
        assert!(messages(r#"{"nmae":"a/b"}"#, None)
            .iter()
            .any(|(_, _, message)| message.contains("Unknown property")));
    }

    #[test]
    fn validates_psr4_and_scripts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let found = messages(
            r#"{
  "autoload": { "psr-4": { "App": "src/", "Lib\\": ["src/", "lib/"] } },
  "scripts": { "test": "phpunit", "ci": ["@test", "@lint", "@php -v"] }
}"#,
            Some(dir.path()),
        );
        assert_eq!(found.len(), 3, "{found:#?}");
        assert!(found[0].0 == "\"App\"" && found[0].2.contains("must end with"));
        assert!(found[1].0 == "\"lib/\"" && found[1].2.contains("does not exist"));
        assert!(found[2].0 == "\"@lint\"" && found[2].2.contains("Unknown script"));
    }

    #[test]
    fn trusted_local_schema_validates_and_completes_offline() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/composer/tiny");
        let valid = include_str!("../../tests/fixtures/composer/tiny/local-schema-valid.json");
        let invalid = include_str!("../../tests/fixtures/composer/tiny/local-schema-invalid.json");
        assert!(validate_with_local_schema(valid, Some(&root), true).is_empty());
        let errors = validate_with_local_schema(invalid, Some(&root), true);
        assert!(
            errors.iter().any(|error| {
                &invalid[error.range.clone()] == "42"
                    && error.severity == Severity::Error
                    && error.message.contains("local-setting")
            }),
            "{errors:#?}"
        );
        assert!(!validate(invalid, Some(&root))
            .iter()
            .any(|error| error.severity == Severity::Error
                && error.message.contains("local-setting")));

        let source = r#"{"$schema":"./local-composer-schema.json","name":"vendor/package","loc|"}"#;
        let offset = source.find('|').unwrap();
        let text = source.replacen('|', "", 1);
        let proposals = complete_with_local_schema(&text, offset, Some(&root), true, &NoPackages);
        let item = proposals
            .iter()
            .find(|item| item.label == "local-setting")
            .unwrap();
        assert_eq!(item.detail, "Project-local setting");
        assert!(!complete(&text, offset, Some(&root), &NoPackages)
            .iter()
            .any(|item| item.label == "local-setting"));
    }

    #[test]
    fn local_schema_rejection_keeps_bundled_validation_and_diagnostics() {
        let root = tempfile::tempdir().unwrap();
        let cases = [
            ("../outside.json", "project-local"),
            ("https://example.test/schema.json", "unavailable offline"),
            ("missing.json", "Cannot read local JSON schema"),
        ];
        for (reference, expected) in cases {
            let text = format!(
                r#"{{"$schema":"{reference}","require":{{"php":"^8.2"}},"config":{{"process-timeout":"soon"}}}}"#
            );
            let problems = validate_with_local_schema(&text, Some(root.path()), true);
            assert!(
                problems
                    .iter()
                    .any(|p| p.severity == Severity::Warning && p.message.contains(expected)),
                "{reference}: {problems:#?}"
            );
            assert!(
                problems.iter().any(|p| p.severity == Severity::Error
                    && p.message.contains("config.process-timeout")),
                "{reference}: {problems:#?}"
            );
        }
        let composer =
            r#"{"$schema":"https://getcomposer.org/schema.json","require":{"php":"^8.2"}}"#;
        assert!(validate_with_local_schema(composer, Some(root.path()), false).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn local_schema_symlink_cannot_escape_the_project() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("schema.json"), "{}").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("schema.json"),
            project.path().join("schema.json"),
        )
        .unwrap();
        let text = r#"{"$schema":"schema.json","name":"vendor/package"}"#;
        let found = validate_with_local_schema(text, Some(project.path()), true);
        assert!(
            found
                .iter()
                .any(|p| p.message.contains("inside the project")),
            "{found:#?}"
        );
    }
}
