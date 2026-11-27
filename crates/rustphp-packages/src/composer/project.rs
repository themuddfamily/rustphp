//! Project-level Composer support: Settings › PHP › Composer (executable,
//! "Synchronize IDE settings with composer.json", "Add packages as
//! libraries"), what synchronizing derives from `composer.json` (PSR-4
//! source/test roots with namespace prefixes, the PHP language level,
//! excluded vendor directory, frameworks), the banners to offer and
//! `composer outdated` results.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::constraint::Constraint;
use super::executable::{detect, ComposerExecutable};
use super::lock::{lock_out_of_date, parse_lock};
use super::manifest::{is_platform_package, ComposerJson};

/// Which Composer the project uses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposerChoice {
    /// [`detect`]: project `composer.phar`, then a system `composer`.
    #[default]
    Auto,
    /// A `composer.phar` (relative paths: project root), run with `php`.
    Phar { path: PathBuf },
    /// A `composer` executable.
    Executable { path: PathBuf },
    /// Composer inside the project's PHP interpreter environment (the
    /// interpreter model provides the [`super::PhpLauncher`]).
    Interpreter { phar: Option<PathBuf> },
}

/// Settings › PHP › Composer, stored per project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComposerSettings {
    pub executable: ComposerChoice,
    /// The PHP binary for `composer.phar` (`None`: `php` on `PATH`).
    pub php: Option<PathBuf>,
    pub synchronize_ide_settings: bool,
    pub add_packages_as_libraries: bool,
    /// Check `composer.lock` for vulnerable packages after install/update.
    pub check_vulnerabilities: bool,
}

impl Default for ComposerSettings {
    fn default() -> Self {
        ComposerSettings {
            executable: ComposerChoice::Auto,
            php: None,
            synchronize_ide_settings: true,
            add_packages_as_libraries: true,
            check_vulnerabilities: true,
        }
    }
}

impl ComposerSettings {
    /// `<project>/.rustphp/composer.json`.
    pub fn path(project: &Path) -> PathBuf {
        project.join(".rustphp").join("composer.json")
    }

    /// The saved settings, or the defaults.
    pub fn load(project: &Path) -> ComposerSettings {
        std::fs::read(Self::path(project))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> Result<()> {
        let path = Self::path(project);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("cannot write {}", path.display()))
    }

    /// The executable these settings select for `project` (`launcher` for
    /// [`ComposerChoice::Interpreter`]; if missing, the explicit interpreter
    /// choice is unavailable rather than silently falling back to local Composer).
    pub fn executable(
        &self,
        project: &Path,
        launcher: Option<std::sync::Arc<dyn super::PhpLauncher>>,
    ) -> Option<ComposerExecutable> {
        let absolute = |p: &Path| {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                project.join(p)
            }
        };
        match &self.executable {
            ComposerChoice::Auto => detect(project).map(|e| match e {
                ComposerExecutable::Phar { phar, .. } => ComposerExecutable::Phar {
                    phar,
                    php: self.php.clone(),
                },
                other => other,
            }),
            ComposerChoice::Phar { path } => Some(ComposerExecutable::Phar {
                phar: absolute(path),
                php: self.php.clone(),
            }),
            ComposerChoice::Executable { path } => Some(ComposerExecutable::Binary(absolute(path))),
            ComposerChoice::Interpreter { phar } => {
                launcher.map(|launcher| ComposerExecutable::Interpreter {
                    launcher,
                    phar: phar.as_deref().map(absolute),
                })
            }
        }
    }
}

/// What "Synchronize IDE settings with composer.json" applies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdeSync {
    /// `(directory, namespace prefix)` source roots.
    pub source_roots: Vec<(PathBuf, String)>,
    /// Test roots (from `autoload-dev`).
    pub test_roots: Vec<(PathBuf, String)>,
    /// Excluded from project code (indexed as libraries): the vendor dir.
    pub excluded: Vec<PathBuf>,
    /// The lowest PHP version `require.php` allows (`8.1`).
    pub language_level: Option<String>,
    /// Frameworks recognized from the requirements.
    pub frameworks: Vec<&'static str>,
}

/// PHP language levels the IDE knows, oldest first.
pub const LANGUAGE_LEVELS: [&str; 15] = [
    "5.6", "7.0", "7.1", "7.2", "7.3", "7.4", "8.0", "8.1", "8.2", "8.3", "8.4", "8.5", "8.6",
    "8.7", "9.0",
];

/// The lowest known PHP version matching a `require.php` constraint.
pub fn language_level(php_constraint: &str) -> Option<String> {
    let c = Constraint::parse(php_constraint).ok()?;
    LANGUAGE_LEVELS
        .iter()
        .find(|level| {
            // `^8.1` admits 8.1.0; `>8.1` only 8.1.x patches: try a late patch too.
            c.matches_str(&format!("{level}.0")) || c.matches_str(&format!("{level}.99"))
        })
        .map(|l| l.to_string())
}

const FRAMEWORKS: &[(&str, &str)] = &[
    ("laravel/framework", "Laravel"),
    ("symfony/framework-bundle", "Symfony"),
    ("drupal/core", "Drupal"),
    ("drupal/core-recommended", "Drupal"),
    ("johnpbloch/wordpress-core", "WordPress"),
    ("roots/wordpress", "WordPress"),
    ("yiisoft/yii2", "Yii"),
    ("cakephp/cakephp", "CakePHP"),
    ("laminas/laminas-mvc", "Laminas"),
    ("magento/product-community-edition", "Magento"),
    ("codeigniter4/framework", "CodeIgniter"),
    ("phpunit/phpunit", "PHPUnit"),
    ("pestphp/pest", "Pest"),
];

/// Derives the IDE settings from `composer.json`.
pub fn ide_sync(project: &Path, manifest: &ComposerJson) -> IdeSync {
    let mut sync = IdeSync::default();
    for root in &manifest.psr4 {
        for path in &root.paths {
            let dir = project.join(path.trim_end_matches('/'));
            let entry = (dir, root.prefix.clone());
            let list = if root.dev {
                &mut sync.test_roots
            } else {
                &mut sync.source_roots
            };
            if !list.contains(&entry) {
                list.push(entry);
            }
        }
    }
    sync.excluded.push(project.join(&manifest.vendor_dir));
    sync.language_level = manifest
        .require
        .iter()
        .find(|(n, _)| n == "php")
        .and_then(|(_, c)| language_level(c));
    for (package, framework) in FRAMEWORKS {
        let required = manifest
            .require
            .iter()
            .chain(&manifest.require_dev)
            .any(|(n, _)| n.eq_ignore_ascii_case(package));
        if required && !sync.frameworks.contains(framework) {
            sync.frameworks.push(framework);
        }
    }
    sync
}

/// The editor banner for a project's Composer state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerBanner {
    /// No `composer.json`, but PHP files: "Initialize Composer".
    Initialize,
    /// Dependencies are not installed (`vendor/` or the lock missing).
    Install,
    /// `composer.json` requires packages that `composer.lock` lacks.
    Update,
}

impl ComposerBanner {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Initialize => "This project has no composer.json",
            Self::Install => "Composer dependencies are not installed",
            Self::Update => "composer.lock is out of date with composer.json",
        }
    }

    pub fn action(&self) -> &'static str {
        match self {
            Self::Initialize => "Initialize Composer",
            Self::Install => "Install",
            Self::Update => "Update",
        }
    }
}

/// The banner to show for `project` (`has_php_files`: whether to offer
/// initialization when there is no `composer.json`).
pub fn banner(project: &Path, has_php_files: bool) -> Option<ComposerBanner> {
    let manifest = match ComposerJson::load(project) {
        Ok(m) => m,
        Err(_) if !project.join("composer.json").exists() => {
            return has_php_files.then_some(ComposerBanner::Initialize)
        }
        Err(_) => return None,
    };
    let lock = std::fs::read_to_string(project.join("composer.lock"))
        .ok()
        .and_then(|t| parse_lock(&t).ok());
    // The PHP runtime, extensions and Composer API are platform requirements,
    // not vendor packages to install into `vendor/`.
    let wants = manifest
        .require
        .iter()
        .chain(&manifest.require_dev)
        .any(|(name, _)| !is_platform_package(name));
    let installed = project
        .join(&manifest.vendor_dir)
        .join("composer/installed.json")
        .is_file();
    if lock.is_some() && lock_out_of_date(&manifest, lock.as_deref()) {
        return Some(ComposerBanner::Update);
    }
    if wants && (lock.is_none() || !installed) {
        return Some(ComposerBanner::Install);
    }
    None
}

/// A `composer outdated --format=json` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutdatedPackage {
    pub name: String,
    pub version: String,
    pub latest: String,
    /// `semver-safe-update` (within the constraint), `update-possible`
    /// (needs a constraint change) or `up-to-date`.
    pub latest_status: String,
    pub direct: bool,
    pub description: String,
    pub abandoned: Option<String>,
}

impl OutdatedPackage {
    /// Whether `composer update` can install `latest` without editing
    /// `composer.json`.
    pub fn safe_update(&self) -> bool {
        self.latest_status == "semver-safe-update"
    }
}

/// Parses `composer outdated --format=json`.
pub fn parse_outdated(output: &str) -> Result<Vec<OutdatedPackage>> {
    let start = output
        .find('{')
        .context("no JSON in composer outdated output")?;
    let doc: Value = serde_json::from_str(output[start..].trim())
        .context("cannot parse composer outdated JSON")?;
    Ok(doc
        .get("installed")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let name = s("name");
            (!name.is_empty()).then(|| OutdatedPackage {
                version: s("version"),
                latest: s("latest"),
                latest_status: s("latest-status"),
                direct: p
                    .get("direct-dependency")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                description: s("description"),
                abandoned: match p.get("abandoned") {
                    Some(Value::String(r)) => Some(r.clone()),
                    Some(Value::Bool(true)) => Some(String::new()),
                    _ => None,
                },
                name,
            })
        })
        .filter(|p| p.latest_status != "up-to-date")
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_levels() {
        assert_eq!(language_level("^8.1").as_deref(), Some("8.1"));
        assert_eq!(language_level(">=7.4").as_deref(), Some("7.4"));
        assert_eq!(language_level("^7.2 || ^8.0").as_deref(), Some("7.2"));
        assert_eq!(language_level(">8.1").as_deref(), Some("8.1"));
        assert_eq!(language_level("~8.3.0").as_deref(), Some("8.3"));
        assert_eq!(language_level("nonsense"), None);
    }

    #[test]
    fn synchronizes_roots_level_and_frameworks() {
        let manifest = ComposerJson::parse(
            r#"{"require": {"php": "^8.2", "laravel/framework": "^11"},
                "require-dev": {"phpunit/phpunit": "^10"},
                "autoload": {"psr-4": {"App\\": "app/", "Database\\Seeders\\": "database/seeders/"}},
                "autoload-dev": {"psr-4": {"Tests\\": "tests/"}}}"#,
        )
        .unwrap();
        let sync = ide_sync(Path::new("/p"), &manifest);
        assert_eq!(
            sync.source_roots,
            [
                (PathBuf::from("/p/app"), "App\\".to_string()),
                (
                    PathBuf::from("/p/database/seeders"),
                    "Database\\Seeders\\".to_string()
                )
            ]
        );
        assert_eq!(
            sync.test_roots,
            [(PathBuf::from("/p/tests"), "Tests\\".to_string())]
        );
        assert_eq!(sync.excluded, [PathBuf::from("/p/vendor")]);
        assert_eq!(sync.language_level.as_deref(), Some("8.2"));
        assert_eq!(sync.frameworks, ["Laravel", "PHPUnit"]);
    }

    #[test]
    fn banners() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        assert_eq!(banner(p, false), None);
        assert_eq!(banner(p, true), Some(ComposerBanner::Initialize));
        std::fs::write(
            p.join("composer.json"),
            r#"{"require": {"php": ">=8.1", "ext-json": "*"}, "require-dev": {"composer-plugin-api": "^2"}}"#,
        )
        .unwrap();
        assert_eq!(
            banner(p, true),
            None,
            "platform requirements need no vendor install"
        );
        std::fs::write(p.join("composer.json"), r#"{"require": {"psr/log": "^3"}}"#).unwrap();
        assert_eq!(banner(p, true), Some(ComposerBanner::Install));
        std::fs::write(
            p.join("composer.lock"),
            r#"{"packages": [{"name": "psr/log", "version": "3.0.0"}]}"#,
        )
        .unwrap();
        assert_eq!(
            banner(p, true),
            Some(ComposerBanner::Install),
            "vendor missing"
        );
        std::fs::create_dir_all(p.join("vendor/composer")).unwrap();
        std::fs::write(
            p.join("vendor/composer/installed.json"),
            r#"{"packages": []}"#,
        )
        .unwrap();
        assert_eq!(banner(p, true), None);
        std::fs::write(
            p.join("composer.json"),
            r#"{"require": {"psr/log": "^3", "monolog/monolog": "^3"}}"#,
        )
        .unwrap();
        assert_eq!(banner(p, true), Some(ComposerBanner::Update));
        assert_eq!(ComposerBanner::Update.action(), "Update");
        std::fs::write(p.join("composer.json"), "{ broken").unwrap();
        assert_eq!(banner(p, true), None);
    }

    #[test]
    fn settings_round_trip_and_select_executables() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        assert_eq!(ComposerSettings::load(p), ComposerSettings::default());
        let settings = ComposerSettings {
            executable: ComposerChoice::Phar {
                path: "tools/composer.phar".into(),
            },
            php: Some("/usr/bin/php8.4".into()),
            ..Default::default()
        };
        settings.save(p).unwrap();
        assert_eq!(ComposerSettings::load(p), settings);
        assert_eq!(
            settings.executable(p, None),
            Some(ComposerExecutable::Phar {
                phar: p.join("tools/composer.phar"),
                php: Some("/usr/bin/php8.4".into())
            })
        );
        // `/opt/composer` is not absolute on Windows (it resolves on the project's drive).
        let binary = if cfg!(windows) {
            r"C:\opt\composer"
        } else {
            "/opt/composer"
        };
        let exe = ComposerSettings {
            executable: ComposerChoice::Executable {
                path: binary.into(),
            },
            ..Default::default()
        };
        assert_eq!(
            exe.executable(p, None),
            Some(ComposerExecutable::Binary(binary.into()))
        );
        let remote = ComposerSettings {
            executable: ComposerChoice::Interpreter { phar: None },
            ..Default::default()
        };
        assert!(remote.executable(p, None).is_none());
    }

    #[test]
    fn parses_outdated() {
        let out = r#"{"installed": [
            {"name": "monolog/monolog", "direct-dependency": true, "version": "3.4.0", "latest": "3.5.0", "latest-status": "semver-safe-update", "description": "Logs", "abandoned": false},
            {"name": "psr/log", "direct-dependency": false, "version": "2.0.0", "latest": "3.0.0", "latest-status": "update-possible", "description": "", "abandoned": "x/y"},
            {"name": "a/b", "version": "1.0.0", "latest": "1.0.0", "latest-status": "up-to-date"}
        ]}"#;
        let rows = parse_outdated(out).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].safe_update() && rows[0].direct);
        assert!(!rows[1].safe_update());
        assert_eq!(rows[1].abandoned.as_deref(), Some("x/y"));
        assert!(parse_outdated(r#"{"installed": []}"#).unwrap().is_empty());
    }
}
