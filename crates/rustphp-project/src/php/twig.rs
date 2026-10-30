//! IDE-only Twig query selection. Runtime paths/namespaces stay owned by
//! Symfony configuration and Twig FilesystemLoader declarations.
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
pub const MAX_SETTINGS_BYTES: usize = 64 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TwigSettings {
    pub version: u32,
    /// None follows captured APP_ENV and source metadata, never host env vars.
    pub environment: Option<String>,
}
impl Default for TwigSettings {
    fn default() -> Self {
        Self {
            version: 1,
            environment: None,
        }
    }
}
impl TwigSettings {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".rustphp/twig.json")
    }
    pub fn valid_environment(value: &str) -> bool {
        !value.is_empty()
            && value.len() <= 128
            && value
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("Unsupported Twig settings version".into());
        }
        if self
            .environment
            .as_deref()
            .is_some_and(|e| !Self::valid_environment(e))
        {
            return Err("Twig environment must be a single name of at most 128 bytes, using letters, digits, underscores or hyphens".into());
        }
        Ok(())
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_SETTINGS_BYTES {
            return Err("Twig settings exceed 64 KiB".into());
        }
        let settings: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        settings.validate()?;
        Ok(settings)
    }
    pub fn read(root: &Path) -> Result<Self, String> {
        Self::read_with_baseline(root).map(|(s, _)| s)
    }
    pub fn read_with_baseline(root: &Path) -> Result<(Self, Option<String>), String> {
        let text = read_text(&Self::path(root))?;
        let settings = text
            .as_deref()
            .map(Self::parse)
            .transpose()?
            .unwrap_or_default();
        Ok((settings, text))
    }
    /// Save only against the exact captured document. Unrelated JSON members
    /// survive a settings-page edit; malformed/future schemas are never replaced.
    pub fn save_checked(&self, root: &Path, baseline: Option<&str>) -> Result<String, String> {
        self.validate()?;
        let path = Self::path(root);
        let current = read_text(&path)?;
        if current.as_deref() != baseline {
            return Err("Twig settings changed on disk; reload before saving".into());
        }
        let mut value = if let Some(text) = baseline {
            Self::parse(text)?;
            serde_json::from_str::<serde_json::Value>(text).map_err(|e| e.to_string())?
        } else {
            serde_json::json!({})
        };
        let object = value
            .as_object_mut()
            .ok_or("Twig settings must be a JSON object")?;
        object.insert("version".into(), 1.into());
        if let Some(environment) = &self.environment {
            object.insert("environment".into(), environment.clone().into());
        } else {
            object.remove("environment");
        }
        let mut text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
        text.push('\n');
        if text.len() > MAX_SETTINGS_BYTES {
            return Err("Twig settings exceed 64 KiB".into());
        }
        let parent = path
            .parent()
            .ok_or("Twig settings have no parent directory")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        use std::{
            io::Write,
            sync::atomic::{AtomicU64, Ordering},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temporary = parent.join(format!(
            ".twig-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            drop(file);
            if read_text(&path)?.as_deref() != baseline {
                return Err("Twig settings changed on disk; reload before saving".into());
            }
            std::fs::rename(&temporary, &path).map_err(|e| e.to_string())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result?;
        Ok(text)
    }
}
fn read_text(path: &Path) -> Result<Option<String>, String> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err("Twig settings exceed 64 KiB".into());
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_single_environment_selection_are_project_local() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            TwigSettings::read(root.path()).unwrap(),
            TwigSettings::default()
        );
        let selected = TwigSettings {
            environment: Some("test_2".into()),
            ..Default::default()
        };
        let saved = selected.save_checked(root.path(), None).unwrap();
        assert_eq!(TwigSettings::read(root.path()).unwrap(), selected);
        assert_eq!(
            TwigSettings::read_with_baseline(root.path())
                .unwrap()
                .1
                .as_deref(),
            Some(saved.as_str())
        );
        assert_eq!(
            TwigSettings::read(tempfile::tempdir().unwrap().path()).unwrap(),
            TwigSettings::default()
        );
    }
    #[test]
    fn unknown_members_survive_and_automatic_selection_clears_only_override() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".rustphp")).unwrap();
        let initial = r#"{"version":1,"environment":"prod","future":{"enabled":true}}"#;
        std::fs::write(TwigSettings::path(root.path()), initial).unwrap();
        let saved = TwigSettings::default()
            .save_checked(root.path(), Some(initial))
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(value["future"]["enabled"], true);
        assert!(value.get("environment").is_none());
        assert_eq!(TwigSettings::read(root.path()).unwrap().environment, None);
    }
    #[test]
    fn malformed_future_dynamic_and_path_like_values_are_rejected() {
        for text in [
            "{",
            r#"{"version":9}"#,
            r#"{"environment":""}"#,
            r#"{"environment":"../prod"}"#,
            r#"{"environment":"%env(APP_ENV)%"}"#,
            r#"{"environment":" dev "}"#,
            r#"{"environment":["dev"]}"#,
        ] {
            assert!(TwigSettings::parse(text).is_err(), "{text}");
        }
        for value in ["dev", "prod", "test_2", "development-local"] {
            assert!(TwigSettings::valid_environment(value));
        }
        assert!(TwigSettings::parse(&" ".repeat(MAX_SETTINGS_BYTES + 1)).is_err());
    }
    #[test]
    fn checked_save_rejects_replaced_and_newly_created_documents() {
        let root = tempfile::tempdir().unwrap();
        let selected = TwigSettings {
            environment: Some("dev".into()),
            ..Default::default()
        };
        let saved = selected.save_checked(root.path(), None).unwrap();
        std::fs::write(TwigSettings::path(root.path()), r#"{"environment":"prod"}"#).unwrap();
        assert!(selected.save_checked(root.path(), Some(&saved)).is_err());
        assert!(selected.save_checked(root.path(), None).is_err());
        assert_eq!(
            TwigSettings::read(root.path())
                .unwrap()
                .environment
                .as_deref(),
            Some("prod")
        );
    }
}
