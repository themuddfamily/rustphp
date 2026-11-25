//! CMS and framework integrations (roadmap §8.3): WordPress, Drupal,
//! Joomla! and Magento 2 — detection, the per-project settings of
//! Settings › PHP › Frameworks (`.rustphp/cms.json`), and the analyses the
//! editor uses (hooks, YAML/XML references). Generic frameworks (CakePHP,
//! Yii, Laminas, CodeIgniter) are covered by `.reference-ide.meta.php`
//! ([`super::meta`]).
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod drupal;
pub mod drupal_native;
pub mod frameworks;
pub mod magento;
pub mod scan;
pub mod wordpress;

/// Where the settings live, relative to the project root.
pub const SETTINGS_FILE: &str = ".rustphp/cms.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordPressSettings {
    /// `None`: on when detected.
    pub enabled: Option<bool>,
    /// The WordPress installation (blank: found from the project).
    pub install_path: String,
    /// WP-CLI (blank: `wp` on `PATH`, `vendor/bin/wp` or a `wp-cli.phar`).
    pub wp_cli: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DrupalSettings {
    pub enabled: Option<bool>,
    /// The Drupal root (blank: found from the project).
    pub install_path: String,
    /// The major version (blank: read from `core/lib/Drupal.php`).
    pub version: String,
    /// Drush (blank: `vendor/bin/drush`, else `drush` on `PATH`).
    pub drush: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JoomlaSettings {
    pub enabled: Option<bool>,
    pub install_path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MagentoSettings {
    pub enabled: Option<bool>,
}

/// Settings › PHP › Smarty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartySettings {
    pub left_delimiter: String,
    pub right_delimiter: String,
    /// Template directories for `{include}` (relative to the project root).
    pub template_dirs: Vec<String>,
}

impl Default for SmartySettings {
    fn default() -> Self {
        SmartySettings {
            left_delimiter: "{".into(),
            right_delimiter: "}".into(),
            template_dirs: vec!["templates".into()],
        }
    }
}

/// Settings › PHP › Frameworks for WordPress, Drupal, Joomla! and Magento.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CmsSettings {
    pub wordpress: WordPressSettings,
    pub drupal: DrupalSettings,
    pub joomla: JoomlaSettings,
    pub magento: MagentoSettings,
    pub smarty: SmartySettings,
}

impl CmsSettings {
    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(root.join(SETTINGS_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let path = root.join(SETTINGS_FILE);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text + "\n")
    }

    /// The WordPress installation: the configured path, else found from the project.
    pub fn wordpress_install(&self, root: &Path) -> Option<PathBuf> {
        configured(root, &self.wordpress.install_path)
            .filter(|p| p.join("wp-includes").is_dir())
            .or_else(|| wordpress::installation(root))
    }

    pub fn wordpress_enabled(&self, root: &Path) -> bool {
        self.wordpress
            .enabled
            .unwrap_or_else(|| wordpress::detect(root))
    }

    pub fn drupal_root(&self, root: &Path) -> Option<PathBuf> {
        configured(root, &self.drupal.install_path)
            .filter(|p| p.join("core/lib/Drupal.php").is_file())
            .or_else(|| drupal::drupal_root(root))
    }

    pub fn drupal_enabled(&self, root: &Path) -> bool {
        self.drupal.enabled.unwrap_or_else(|| drupal::detect(root))
    }

    pub fn joomla_enabled(&self, root: &Path) -> bool {
        self.joomla
            .enabled
            .unwrap_or_else(|| magento::detect_joomla(root))
    }

    /// The Smarty lexer options.
    pub fn smarty_options(&self) -> rustphp_syntax::smarty::Options {
        let s = &self.smarty;
        let mut opts = rustphp_syntax::smarty::Options::default();
        if !s.left_delimiter.trim().is_empty() && !s.right_delimiter.trim().is_empty() {
            opts.left = s.left_delimiter.trim().to_string();
            opts.right = s.right_delimiter.trim().to_string();
        }
        opts
    }

    pub fn magento_enabled(&self, root: &Path) -> bool {
        self.magento
            .enabled
            .unwrap_or_else(|| magento::detect(root))
    }
}

/// A configured path (relative to the project root, `~` expanded); `None` when blank.
pub fn configured(root: &Path, path: &str) -> Option<PathBuf> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Some(PathBuf::from(home).join(rest));
        }
    }
    Some(root.join(path))
}

/// Whether `composer.json` of `root` requires one of `packages` (a trailing
/// `/` matches a vendor prefix).
pub fn composer_requires(root: &Path, packages: &[&str]) -> bool {
    let Ok(text) = std::fs::read_to_string(root.join("composer.json")) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    ["require", "require-dev"].iter().any(|section| {
        json[section].as_object().is_some_and(|deps| {
            deps.keys().any(|name| {
                packages.iter().any(|p| {
                    if p.ends_with('/') {
                        name.starts_with(p)
                    } else {
                        name == p
                    }
                })
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_detection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(!CmsSettings::default().wordpress_enabled(root));
        std::fs::write(
            root.join("composer.json"),
            r#"{"require":{"drupal/core-recommended":"^11","wpackagist-plugin/akismet":"*"}}"#,
        )
        .unwrap();
        assert!(composer_requires(root, &["drupal/core-recommended"]));
        assert!(composer_requires(root, &["wpackagist-plugin/"]));
        assert!(!composer_requires(root, &["drupal/core"]));
        let settings = CmsSettings::default();
        assert!(settings.drupal_enabled(root) && settings.wordpress_enabled(root));
        let mut settings = CmsSettings::default();
        settings.wordpress.enabled = Some(false);
        settings.wordpress.install_path = "../wp".into();
        settings.save(root).unwrap();
        let loaded = CmsSettings::load(root);
        assert_eq!(loaded, settings);
        assert!(!loaded.wordpress_enabled(root));
        // A plugin header.
        let plugin = root.join("plugin");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(
            plugin.join("demo.php"),
            "<?php\n/**\n * Plugin Name: Demo\n */\n",
        )
        .unwrap();
        assert!(wordpress::detect(&plugin));
    }
}
