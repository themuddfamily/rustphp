//! Project-owned declarative Blade directives (.rustphp/blade.json).
pub use rustphp_syntax::blade::CustomDirective;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BladeSettings {
    pub version: u32,
    pub custom_directives: Vec<CustomDirective>,
}
impl Default for BladeSettings {
    fn default() -> Self {
        Self {
            version: 1,
            custom_directives: Vec::new(),
        }
    }
}
impl BladeSettings {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".rustphp/blade.json")
    }
    pub fn read(root: &Path) -> Result<Self, String> {
        Self::read_with_baseline(root).map(|(settings, _)| settings)
    }
    /// Parse and retain the same bytes for checked refactoring baselines.
    pub fn read_with_baseline(root: &Path) -> Result<(Self, Option<String>), String> {
        let path = Self::path(root);
        let mut file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Self::default(), None))
            }
            Err(error) => return Err(error.to_string()),
        };
        use std::io::Read;
        let mut data = Vec::new();
        file.by_ref()
            .take(1024 * 1024 + 1)
            .read_to_end(&mut data)
            .map_err(|error| error.to_string())?;
        if data.len() > 1024 * 1024 {
            return Err("Blade settings exceed 1 MiB".into());
        }
        let settings: Self = serde_json::from_slice(&data).map_err(|error| error.to_string())?;
        if settings.version != 1 {
            return Err("Unsupported Blade settings version".into());
        }
        rustphp_syntax::blade::validate_directives(&settings.custom_directives)?;
        let baseline = String::from_utf8(data).map_err(|error| error.to_string())?;
        Ok((settings, Some(baseline)))
    }
    pub fn load(root: &Path) -> Self {
        Self::read(root).unwrap_or_default()
    }
    pub fn save(&self, root: &Path) -> Result<(), String> {
        if self.version != 1 {
            return Err("Unsupported Blade settings version".into());
        }
        rustphp_syntax::blade::validate_directives(&self.custom_directives)?;
        let path = Self::path(root);
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
        let mut data = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        data.push(b'\n');
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, data).map_err(|error| error.to_string())?;
        std::fs::rename(temporary, path).map_err(|error| error.to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persistence_is_project_local_and_validated() {
        let root = tempfile::tempdir().unwrap();
        let settings = BladeSettings {
            custom_directives: vec![CustomDirective {
                name: "approved".into(),
                end: Some("endapproved".into()),
                branch: Some("elseapproved".into()),
                conditional: true,
                php_arguments: true,
            }],
            ..Default::default()
        };
        settings.save(root.path()).unwrap();
        assert_eq!(BladeSettings::read(root.path()).unwrap(), settings);
        let (captured, baseline) = BladeSettings::read_with_baseline(root.path()).unwrap();
        assert_eq!(captured, settings);
        assert_eq!(
            baseline.as_deref(),
            Some(
                std::fs::read_to_string(BladeSettings::path(root.path()))
                    .unwrap()
                    .as_str()
            )
        );
        std::fs::write(BladeSettings::path(root.path()), "{\"version\":99}").unwrap();
        assert!(BladeSettings::read_with_baseline(root.path()).is_err());
        assert_ne!(
            baseline,
            Some(std::fs::read_to_string(BladeSettings::path(root.path())).unwrap())
        );
        settings.save(root.path()).unwrap();
        let other = tempfile::tempdir().unwrap();
        assert_eq!(BladeSettings::load(other.path()), BladeSettings::default());
        let invalid = BladeSettings {
            custom_directives: vec![CustomDirective {
                name: "if".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(invalid.save(root.path()).is_err());
        assert_eq!(BladeSettings::load(root.path()), settings);
    }
}
