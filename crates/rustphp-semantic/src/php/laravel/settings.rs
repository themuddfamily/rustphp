//! Settings › PHP › Frameworks › Laravel, stored per project in
//! `.rustphp/laravel.json`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaravelSettings {
    /// `None`: follow detection (`laravel/framework` in composer.json);
    /// `Some(false)`: off; `Some(true)`: on for an unusual layout.
    pub enabled: Option<bool>,
    /// The Artisan script, relative to the project (default `artisan`).
    pub artisan: String,
    /// `make:*` generators ask for the class name in a dialog.
    pub generator_dialogs: bool,
    /// Honour `_ide_helper.php` / `.reference-ide.meta.php` when present.
    pub use_ide_helpers: bool,
    /// Generated duplicate-model metadata paths, relative to the project.
    pub model_helper_files: Vec<String>,
    /// Recently run Artisan command lines (newest first).
    pub history: Vec<String>,
    /// Run Artisan through Laravel Sail (`vendor/bin/sail artisan …`) when
    /// `vendor/bin/sail` exists.
    pub sail: bool,
}

impl Default for LaravelSettings {
    fn default() -> Self {
        LaravelSettings {
            enabled: None,
            artisan: "artisan".into(),
            generator_dialogs: true,
            use_ide_helpers: true,
            model_helper_files: vec!["_ide_helper_models.php".into()],
            history: Vec::new(),
            sail: false,
        }
    }
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join(".rustphp").join("laravel.json")
}

impl LaravelSettings {
    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(settings_path(root))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let path = settings_path(root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }

    /// The Artisan script's path.
    pub fn artisan_path(&self, root: &Path) -> PathBuf {
        let artisan = if self.artisan.trim().is_empty() {
            "artisan"
        } else {
            self.artisan.trim()
        };
        root.join(artisan)
    }

    /// Records a command line at the top of the history (at most 30).
    pub fn remember(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        self.history.retain(|h| h != line);
        self.history.insert(0, line.to_string());
        self.history.truncate(30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_with_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = LaravelSettings::load(dir.path());
        assert_eq!(settings, LaravelSettings::default());
        settings.remember("migrate");
        settings.remember("route:list");
        settings.remember("migrate");
        settings.artisan = "tools/artisan".into();
        settings.save(dir.path()).unwrap();
        let loaded = LaravelSettings::load(dir.path());
        assert_eq!(loaded.history, ["migrate", "route:list"]);
        assert_eq!(
            loaded.artisan_path(dir.path()),
            dir.path().join("tools/artisan")
        );
    }
}
