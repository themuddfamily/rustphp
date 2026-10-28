//! `composer.lock` and `vendor/composer/installed.json`: the resolved and
//! the installed packages, classified as direct (required by
//! `composer.json`), dev or transitive.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::constraint::ComposerVersion;
use super::manifest::ComposerJson;

/// How a package got into the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Dependency {
    /// In `require`.
    Direct,
    /// In `require-dev`.
    DirectDev,
    /// Pulled in by another package (from `packages`).
    Transitive,
    /// Pulled in by another package, only for development (`packages-dev`).
    TransitiveDev,
}

impl Dependency {
    pub fn is_direct(self) -> bool {
        matches!(self, Dependency::Direct | Dependency::DirectDev)
    }

    pub fn is_dev(self) -> bool {
        matches!(self, Dependency::DirectDev | Dependency::TransitiveDev)
    }

    pub fn label(self) -> &'static str {
        match self {
            Dependency::Direct => "direct",
            Dependency::DirectDev => "dev",
            Dependency::Transitive => "transitive",
            Dependency::TransitiveDev => "transitive (dev)",
        }
    }
}

/// A resolved or installed package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedPackage {
    pub name: String,
    /// As locked: `v5.4.1`, `1.2.3`, `dev-main`.
    pub version: String,
    pub description: String,
    pub package_type: String,
    pub homepage: Option<String>,
    /// The source repository URL (`source.url`, `.git` dropped).
    pub source: Option<String>,
    pub license: Vec<String>,
    /// Packages it requires (platform requirements included).
    pub requires: Vec<String>,
    /// From `packages-dev` (lock) / `dev: true` in installed.json.
    pub dev: bool,
    pub abandoned: Option<String>,
}

fn package_from(value: &Value, dev: bool) -> Option<LockedPackage> {
    let name = value.get("name")?.as_str()?.to_string();
    let s = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let source = value
        .get("source")
        .and_then(|src| src.get("url"))
        .and_then(Value::as_str)
        .map(|u| u.trim_end_matches(".git").to_string());
    let abandoned = match value.get("abandoned") {
        Some(Value::String(replacement)) => Some(replacement.clone()),
        Some(Value::Bool(true)) => Some(String::new()),
        _ => None,
    };
    Some(LockedPackage {
        name,
        version: s("version").unwrap_or_default(),
        description: s("description").unwrap_or_default(),
        package_type: s("type").unwrap_or_else(|| "library".into()),
        homepage: s("homepage").filter(|h| !h.is_empty()),
        source,
        license: value
            .get("license")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        requires: value
            .get("require")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default(),
        dev,
        abandoned,
    })
}

/// The packages of a `composer.lock` document (`packages` then
/// `packages-dev`).
pub fn parse_lock(text: &str) -> Result<Vec<LockedPackage>> {
    let doc: Value = serde_json::from_str(text).context("invalid composer.lock")?;
    let mut out = Vec::new();
    for (key, dev) in [("packages", false), ("packages-dev", true)] {
        for p in doc.get(key).and_then(Value::as_array).into_iter().flatten() {
            out.extend(package_from(p, dev));
        }
    }
    Ok(out)
}

/// A branch alias proven by both the lock's alias entry and its locked
/// package/version. A name alone (or a stale, malformed alias) is insufficient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedAlias {
    pub package: String,
    pub source: ComposerVersion,
    pub numeric: ComposerVersion,
}

pub fn parse_lock_aliases(text: &str) -> Vec<LockedAlias> {
    let Ok(doc) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let locked: Vec<(&str, &str)> = ["packages", "packages-dev"]
        .iter()
        .flat_map(|section| {
            doc.get(*section)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|package| {
            Some((
                package.get("name")?.as_str()?,
                package.get("version")?.as_str()?,
            ))
        })
        .collect();
    doc.get("aliases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let package = entry.get("package")?.as_str()?;
            let version = entry.get("version")?.as_str()?;
            let alias = entry.get("alias")?.as_str()?;
            if !locked.iter().any(|(name, locked_version)| {
                name.eq_ignore_ascii_case(package) && *locked_version == version
            }) {
                return None;
            }
            let source = ComposerVersion::parse(version)?;
            if source.stability != super::constraint::Stability::Dev {
                return None;
            }
            let numeric = super::constraint::numeric_branch_alias(alias)?;
            if entry.get("alias_normalized").is_some_and(|value| {
                value.as_str().and_then(ComposerVersion::parse).as_ref() != Some(&numeric)
            }) {
                return None;
            }
            Some(LockedAlias {
                package: package.into(),
                source,
                numeric,
            })
        })
        .collect()
}

/// Read only a small local lock snapshot. Invalid or oversized lock data is
/// unknown evidence, never a reason to warn that an alias is wrong.
pub fn project_lock_aliases(project: &Path) -> Vec<LockedAlias> {
    use std::io::Read;

    const MAX_LOCK_BYTES: u64 = 8 * 1024 * 1024;
    let Ok(file) = std::fs::File::open(project.join("composer.lock")) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_LOCK_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_LOCK_BYTES
    {
        return Vec::new();
    }
    std::str::from_utf8(&bytes).map_or_else(|_| Vec::new(), parse_lock_aliases)
}

/// Installed-package metadata can preserve a package's `extra.branch-alias`
/// even when composer.lock has no alias entry. Require a source repository and
/// full commit reference in the *same* package record before using it as
/// evidence; a package name or dev version alone is not sufficient.
pub fn parse_installed_aliases(text: &str) -> Vec<LockedAlias> {
    let Ok(doc) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let entries = match &doc {
        Value::Array(entries) => Some(entries),
        Value::Object(_) => doc.get("packages").and_then(Value::as_array),
        _ => None,
    };
    entries
        .into_iter()
        .flatten()
        .flat_map(|entry| {
            let Some(package) = entry.get("name").and_then(Value::as_str) else {
                return Vec::new();
            };
            let Some(version) = entry.get("version").and_then(Value::as_str) else {
                return Vec::new();
            };
            let Some(source) = ComposerVersion::parse(version)
                .filter(|source| source.stability == super::constraint::Stability::Dev)
            else {
                return Vec::new();
            };
            let repository = entry.get("source");
            let valid_url = repository
                .and_then(|source| source.get("url"))
                .and_then(Value::as_str)
                .is_some_and(|url| !url.trim().is_empty());
            let valid_reference = repository
                .and_then(|source| source.get("reference"))
                .and_then(Value::as_str)
                .is_some_and(|reference| {
                    (40..=64).contains(&reference.len())
                        && reference.bytes().all(|byte| byte.is_ascii_hexdigit())
                });
            if !valid_url || !valid_reference {
                return Vec::new();
            }
            entry
                .pointer("/extra/branch-alias")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|aliases| aliases.iter())
                .filter_map(|(branch, alias)| {
                    if ComposerVersion::parse(branch).as_ref() != Some(&source) {
                        return None;
                    }
                    let numeric = super::constraint::numeric_branch_alias(alias.as_str()?)?;
                    Some(LockedAlias {
                        package: package.into(),
                        source: source.clone(),
                        numeric,
                    })
                })
                .collect()
        })
        .collect()
}

fn is_alias_package(entry: &Value, alias: &LockedAlias) -> bool {
    entry
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| name.eq_ignore_ascii_case(&alias.package))
        && entry
            .get("version")
            .and_then(Value::as_str)
            .and_then(ComposerVersion::parse)
            .as_ref()
            == Some(&alias.source)
}

/// Read installed metadata only from a canonical directory inside this
/// project. A custom vendor path or symlink outside it is not trusted data.
pub fn project_installed_aliases(project: &Path, vendor_dir: &str) -> Vec<LockedAlias> {
    use std::io::Read;

    const MAX_INSTALLED_BYTES: u64 = 8 * 1024 * 1024;
    let Ok(root) = project.canonicalize() else {
        return Vec::new();
    };
    let Ok(path) = project
        .join(vendor_dir)
        .join("composer/installed.json")
        .canonicalize()
    else {
        return Vec::new();
    };
    if !path.starts_with(&root) || !path.is_file() {
        return Vec::new();
    }
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_INSTALLED_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_INSTALLED_BYTES
    {
        return Vec::new();
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    let mut aliases = parse_installed_aliases(text);
    let lock = match std::fs::File::open(project.join("composer.lock")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return aliases,
        Err(_) => return Vec::new(),
    };
    let mut locked_bytes = Vec::new();
    if lock
        .take(MAX_INSTALLED_BYTES + 1)
        .read_to_end(&mut locked_bytes)
        .is_err()
        || locked_bytes.len() as u64 > MAX_INSTALLED_BYTES
    {
        return Vec::new();
    }
    let (Ok(installed), Ok(locked)) = (
        serde_json::from_slice::<Value>(&bytes),
        serde_json::from_slice::<Value>(&locked_bytes),
    ) else {
        return Vec::new();
    };
    let installed_entries = installed.get("packages").and_then(Value::as_array);
    aliases.retain(|alias| {
        let installed_source = installed_entries
            .into_iter()
            .flatten()
            .find(|entry| is_alias_package(entry, alias))
            .and_then(|entry| entry.get("source"));
        let locked_source = ["packages", "packages-dev"]
            .iter()
            .flat_map(|section| {
                locked
                    .get(*section)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
            .find(|entry| is_alias_package(entry, alias))
            .and_then(|entry| entry.get("source"));
        ["url", "reference"].iter().all(|key| {
            let value = installed_source.and_then(|source| source.get(*key));
            value.is_some() && value == locked_source.and_then(|source| source.get(*key))
        })
    });
    aliases
}

/// The `content-hash` of a `composer.lock`.
pub fn lock_content_hash(text: &str) -> Option<String> {
    let doc: Value = serde_json::from_str(text).ok()?;
    doc.get("content-hash")?.as_str().map(str::to_string)
}

/// The packages of `vendor/composer/installed.json` (Composer 2's
/// `{"packages": [...], "dev-package-names": [...]}` or Composer 1's bare
/// array).
pub fn parse_installed(text: &str) -> Result<Vec<LockedPackage>> {
    let doc: Value = serde_json::from_str(text).context("invalid installed.json")?;
    let (list, dev_names): (&[Value], Vec<String>) = match &doc {
        Value::Array(items) => (items, Vec::new()),
        Value::Object(_) => (
            doc.get("packages")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            doc.get("dev-package-names")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_lowercase)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        _ => (&[], Vec::new()),
    };
    Ok(list
        .iter()
        .filter_map(|p| {
            let name = p.get("name")?.as_str()?.to_lowercase();
            package_from(p, dev_names.contains(&name))
        })
        .collect())
}

/// A package as listed in the Composer packages view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPackage {
    pub package: LockedPackage,
    pub dependency: Dependency,
    /// The `composer.json` constraint for direct dependencies.
    pub constraint: Option<String>,
    /// Whether it is present in `vendor/` (installed.json).
    pub installed: bool,
}

/// The project's packages: from `composer.lock` (else installed.json),
/// classified against `composer.json`, plus required packages that are
/// neither locked nor installed (version empty). Sorted direct first, then
/// by name.
pub fn project_packages(project: &Path) -> Result<Vec<ProjectPackage>> {
    let manifest = ComposerJson::load(project)?;
    let lock = std::fs::read_to_string(project.join("composer.lock"))
        .ok()
        .and_then(|t| parse_lock(&t).ok());
    let installed = std::fs::read_to_string(
        project
            .join(&manifest.vendor_dir)
            .join("composer/installed.json"),
    )
    .ok()
    .and_then(|t| parse_installed(&t).ok())
    .unwrap_or_default();
    Ok(classify(&manifest, lock.as_deref(), &installed))
}

/// [`project_packages`] on already read data.
pub fn classify(
    manifest: &ComposerJson,
    lock: Option<&[LockedPackage]>,
    installed: &[LockedPackage],
) -> Vec<ProjectPackage> {
    let resolved: &[LockedPackage] = lock.unwrap_or(installed);
    let is_installed = |name: &str| installed.iter().any(|p| p.name.eq_ignore_ascii_case(name));
    let constraint_of = |name: &str| {
        manifest
            .require
            .iter()
            .chain(&manifest.require_dev)
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, c)| c.clone())
    };
    let mut out: Vec<ProjectPackage> = resolved
        .iter()
        .map(|p| {
            let dependency = match manifest.section_of(&p.name) {
                Some(super::manifest::Section::Require) => Dependency::Direct,
                Some(super::manifest::Section::RequireDev) => Dependency::DirectDev,
                None if p.dev => Dependency::TransitiveDev,
                None => Dependency::Transitive,
            };
            ProjectPackage {
                package: p.clone(),
                dependency,
                constraint: constraint_of(&p.name),
                installed: is_installed(&p.name),
            }
        })
        .collect();
    for (section, list) in [
        (Dependency::Direct, &manifest.require),
        (Dependency::DirectDev, &manifest.require_dev),
    ] {
        for (name, constraint) in list {
            if super::manifest::is_platform_package(name)
                || out
                    .iter()
                    .any(|p| p.package.name.eq_ignore_ascii_case(name))
            {
                continue;
            }
            out.push(ProjectPackage {
                package: LockedPackage {
                    name: name.clone(),
                    version: String::new(),
                    description: String::new(),
                    package_type: String::new(),
                    homepage: None,
                    source: None,
                    license: Vec::new(),
                    requires: Vec::new(),
                    dev: section.is_dev(),
                    abandoned: None,
                },
                dependency: section,
                constraint: Some(constraint.clone()),
                installed: false,
            });
        }
    }
    out.sort_by(|a, b| {
        b.dependency
            .is_direct()
            .cmp(&a.dependency.is_direct())
            .then_with(|| {
                a.package
                    .name
                    .to_lowercase()
                    .cmp(&b.package.name.to_lowercase())
            })
    });
    out
}

/// Whether `composer.lock` is missing, or older than `composer.json` by
/// content: Composer's `content-hash` is the md5 of selected keys, which is
/// not recomputed here, so this compares the requirement sets instead (a
/// required package missing from the lock).
pub fn lock_out_of_date(manifest: &ComposerJson, lock: Option<&[LockedPackage]>) -> bool {
    let Some(lock) = lock else {
        return manifest
            .require
            .iter()
            .chain(&manifest.require_dev)
            .any(|(name, _)| !super::manifest::is_platform_package(name));
    };
    manifest
        .require
        .iter()
        .chain(&manifest.require_dev)
        .filter(|(n, _)| !super::manifest::is_platform_package(n))
        .any(|(n, _)| !lock.iter().any(|p| p.name.eq_ignore_ascii_case(n)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"{
        "content-hash": "abc123",
        "packages": [
            {"name": "monolog/monolog", "version": "3.5.0", "description": "Logging",
             "type": "library", "homepage": "https://github.com/Seldaek/monolog",
             "source": {"type": "git", "url": "https://github.com/Seldaek/monolog.git"},
             "license": ["MIT"], "require": {"php": ">=8.1", "psr/log": "^2.0 || ^3.0"}},
            {"name": "psr/log", "version": "3.0.0", "description": "PSR logger", "abandoned": "x/y"}
        ],
        "packages-dev": [
            {"name": "phpunit/phpunit", "version": "10.5.0"},
            {"name": "sebastian/diff", "version": "5.0.0"}
        ]
    }"#;

    fn manifest() -> ComposerJson {
        ComposerJson::parse(
            r#"{"require": {"php": "^8.1", "monolog/monolog": "^3.0", "guzzlehttp/guzzle": "^7"},
                "require-dev": {"phpunit/phpunit": "^10"}}"#,
        )
        .unwrap()
    }

    #[test]
    fn installed_branch_alias_requires_source_url_and_commit_reference() {
        let installed =
            include_str!("../../tests/fixtures/composer/tiny/inline-alias.installed.json");
        let aliases = parse_installed_aliases(installed);
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].package, "vendor/tool");
        assert_eq!(
            aliases[0].source,
            ComposerVersion::parse("dev-main").unwrap()
        );
        assert_eq!(
            aliases[0].numeric,
            ComposerVersion::parse("1.2.x-dev").unwrap()
        );
        let value: Value = serde_json::from_str(installed).unwrap();
        for index in 0..4 {
            let mut invalid = value.clone();
            let entry = &mut invalid["packages"][0];
            match index {
                0 => entry["source"]["url"] = Value::Null,
                1 => entry["source"]["reference"] = "deadbeef".into(),
                2 => entry["extra"]["branch-alias"]["dev-main"] = Value::Null,
                3 => entry["version"] = "1.2.0".into(),
                _ => unreachable!(),
            }
            assert!(
                parse_installed_aliases(&invalid.to_string()).is_empty(),
                "{invalid}"
            );
        }
        let root = tempfile::tempdir().unwrap();
        let vendor = root.path().join("vendor/composer");
        std::fs::create_dir_all(&vendor).unwrap();
        std::fs::write(vendor.join("installed.json"), installed).unwrap();
        assert_eq!(project_installed_aliases(root.path(), "vendor").len(), 1);
        assert!(project_installed_aliases(root.path(), "../vendor").is_empty());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(outside.path().join("composer")).unwrap();
            std::fs::write(outside.path().join("composer/installed.json"), installed).unwrap();
            std::os::unix::fs::symlink(outside.path(), root.path().join("external")).unwrap();
            assert!(project_installed_aliases(root.path(), "external").is_empty());
        }
        let lock = serde_json::json!({"packages":[{
            "name":"vendor/tool", "version":"dev-main",
            "source":{"url":"https://example.test/vendor/tool.git",
                      "reference":"0123456789abcdef0123456789abcdef01234567"}
        }],"aliases":[]});
        std::fs::write(root.path().join("composer.lock"), lock.to_string()).unwrap();
        assert_eq!(project_installed_aliases(root.path(), "vendor").len(), 1);
        let mut stale = lock;
        stale["packages"][0]["source"]["reference"] =
            "fedcba9876543210fedcba9876543210fedcba98".into();
        std::fs::write(root.path().join("composer.lock"), stale.to_string()).unwrap();
        assert!(project_installed_aliases(root.path(), "vendor").is_empty());
    }

    #[test]
    fn aliases_require_the_exact_locked_package_and_normalized_version() {
        let snapshot = include_str!("../../tests/fixtures/composer/tiny/inline-alias.lock.json");
        let aliases = parse_lock_aliases(snapshot);
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].package, "vendor/tool");
        assert_eq!(
            aliases[0].source,
            ComposerVersion::parse("dev-main").unwrap()
        );
        assert_eq!(
            aliases[0].numeric,
            ComposerVersion::parse("1.2.x-dev").unwrap()
        );
        let value: Value = serde_json::from_str(snapshot).unwrap();
        for changed in [
            serde_json::json!({"packages":[], "aliases":value["aliases"]}),
            serde_json::json!({"packages":[{"name":"vendor/other","version":"dev-main"}], "aliases":value["aliases"]}),
            serde_json::json!({"packages":[{"name":"vendor/tool","version":"dev-next"}], "aliases":value["aliases"]}),
            serde_json::json!({"packages":value["packages"], "aliases":[{"package":"vendor/tool","version":"dev-main","alias":"1.2.x-dev","alias_normalized":"2.0.x-dev"}]}),
        ] {
            assert!(
                parse_lock_aliases(&changed.to_string()).is_empty(),
                "{changed}"
            );
        }
    }

    #[test]
    fn parses_lock_and_installed() {
        let lock = parse_lock(LOCK).unwrap();
        assert_eq!(lock.len(), 4);
        assert_eq!(
            lock[0].source.as_deref(),
            Some("https://github.com/Seldaek/monolog")
        );
        assert_eq!(lock[0].requires, ["php", "psr/log"]);
        assert_eq!(lock[1].abandoned.as_deref(), Some("x/y"));
        assert!(lock[2].dev && !lock[0].dev);
        assert_eq!(lock_content_hash(LOCK).as_deref(), Some("abc123"));
        let v2 = r#"{"packages": [{"name": "psr/log", "version": "3.0.0"}, {"name": "phpunit/phpunit", "version": "10.5.0"}],
                    "dev": true, "dev-package-names": ["phpunit/phpunit"]}"#;
        let installed = parse_installed(v2).unwrap();
        assert!(!installed[0].dev && installed[1].dev);
        let v1 = r#"[{"name": "psr/log", "version": "1.1.4"}]"#;
        assert_eq!(parse_installed(v1).unwrap()[0].version, "1.1.4");
    }

    #[test]
    fn classifies_packages() {
        let lock = parse_lock(LOCK).unwrap();
        let installed =
            parse_installed(r#"{"packages": [{"name": "monolog/monolog", "version": "3.5.0"}]}"#)
                .unwrap();
        let packages = classify(&manifest(), Some(&lock), &installed);
        let row = |name: &str| packages.iter().find(|p| p.package.name == name).unwrap();
        assert_eq!(row("monolog/monolog").dependency, Dependency::Direct);
        assert!(row("monolog/monolog").installed);
        assert_eq!(row("monolog/monolog").constraint.as_deref(), Some("^3.0"));
        assert_eq!(row("phpunit/phpunit").dependency, Dependency::DirectDev);
        assert_eq!(row("psr/log").dependency, Dependency::Transitive);
        assert_eq!(row("sebastian/diff").dependency, Dependency::TransitiveDev);
        assert!(!row("psr/log").installed);
        // Required but not locked: listed without a version; `php` is not a package.
        assert_eq!(row("guzzlehttp/guzzle").package.version, "");
        assert!(packages.iter().all(|p| p.package.name != "php"));
        // Direct first, then by name.
        let names: Vec<&str> = packages.iter().map(|p| p.package.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "guzzlehttp/guzzle",
                "monolog/monolog",
                "phpunit/phpunit",
                "psr/log",
                "sebastian/diff"
            ]
        );
        assert!(lock_out_of_date(&manifest(), Some(&lock)));
        assert!(lock_out_of_date(&manifest(), None));
        let in_sync =
            ComposerJson::parse(r#"{"require": {"php": "^8", "monolog/monolog": "^3"}}"#).unwrap();
        assert!(!lock_out_of_date(&in_sync, Some(&lock)));
        let platform_only = ComposerJson::parse(
            r#"{"require": {"php": "^8.1", "ext-json": "*"}, "require-dev": {"composer-runtime-api": "^2"}}"#,
        )
        .unwrap();
        assert!(!lock_out_of_date(&platform_only, None));
    }
}
