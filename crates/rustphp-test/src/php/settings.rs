//! Settings › PHP › Test Frameworks (project level, `.rustphp/php-test-frameworks.json`).
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{CoverageDriver, PhpTestOptions};

/// Where PHPUnit comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhpUnitSource {
    /// `vendor/bin/phpunit` of the Composer autoloader.
    #[default]
    Composer,
    /// A `phpunit.phar` path.
    Phar,
    /// A `phpunit` executable path (or one on the include path / PATH).
    Path,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpTestFrameworks {
    pub phpunit_source: PhpUnitSource,
    /// `phpunit.phar` or executable for [`PhpUnitSource::Phar`] / [`PhpUnitSource::Path`].
    pub phpunit_path: String,
    /// Default configuration file (blank: `phpunit.xml(.dist)` found by PHPUnit).
    pub default_configuration: String,
    /// Default bootstrap file.
    pub default_bootstrap: String,
    /// Pest executable (blank: `vendor/bin/pest`).
    pub pest_path: String,
    pub coverage_driver: CoverageDriver,
    /// ParaTest / `pest --parallel`.
    pub parallel: bool,
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join(".rustphp").join("php-test-frameworks.json")
}

impl PhpTestFrameworks {
    pub fn load(root: &Path) -> Self {
        std::fs::read(settings_path(root))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let path = settings_path(root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, json + "\n")
    }

    /// The process options of a run: these defaults, overridden by the
    /// configuration's own values (blank values keep the defaults).
    pub fn options(
        &self,
        pest: bool,
        configuration: &str,
        bootstrap: &str,
        groups: &str,
        suite: &str,
    ) -> PhpTestOptions {
        let path = |text: &str| (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
        let runner = if pest {
            path(&self.pest_path)
        } else {
            match self.phpunit_source {
                PhpUnitSource::Composer => None,
                PhpUnitSource::Phar | PhpUnitSource::Path => path(&self.phpunit_path),
            }
        };
        PhpTestOptions {
            runner,
            configuration: path(configuration).or_else(|| path(&self.default_configuration)),
            bootstrap: path(bootstrap).or_else(|| path(&self.default_bootstrap)),
            test_suite: suite.trim().to_string(),
            groups: groups
                .split(',')
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(str::to_string)
                .collect(),
            parallel: self.parallel,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let settings = PhpTestFrameworks {
            phpunit_source: PhpUnitSource::Phar,
            phpunit_path: "tools/phpunit.phar".into(),
            default_configuration: "phpunit.xml.dist".into(),
            coverage_driver: CoverageDriver::Pcov,
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        let loaded = PhpTestFrameworks::load(dir.path());
        assert_eq!(loaded, settings);
        let options = loaded.options(false, "", "boot.php", "slow, db", "Unit");
        assert_eq!(options.runner, Some(PathBuf::from("tools/phpunit.phar")));
        assert_eq!(
            options.configuration,
            Some(PathBuf::from("phpunit.xml.dist"))
        );
        assert_eq!(options.bootstrap, Some(PathBuf::from("boot.php")));
        assert_eq!(options.groups, ["slow", "db"]);
        assert_eq!(options.test_suite, "Unit");
        let pest = loaded.options(true, "custom.xml", "", "", "");
        assert_eq!(pest.runner, None);
        assert_eq!(pest.configuration, Some(PathBuf::from("custom.xml")));
    }
}
