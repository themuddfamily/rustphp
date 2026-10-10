//! Run/debug configurations and their persistence (roadmap §3.1).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunConfigKind {
    /// Run a script file.
    Python { script: PathBuf },
    /// `python -m module`.
    PythonModule { module: String },
    /// pytest / unittest target.
    Pytest { target: String, keywords: String },
    Unittest { target: String },
    ShellScript { script: PathBuf },
    /// A program started directly, without a shell, with arguments that are passed
    /// as they are (External Tools and File Watchers): spaces and shell characters
    /// in file names need no quoting, and it works the same on Windows.
    Program { program: PathBuf, args: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunConfig {
    pub name: String,
    pub kind: RunConfigKind,
    pub parameters: String,
    pub working_dir: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub interpreter_options: String,
    pub interpreter: Option<PathBuf>,
    pub emulate_terminal: bool,
    pub add_content_roots: bool,
    pub add_source_roots: bool,
    pub run_with_console: bool,
    pub temporary: bool,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self { name: "Unnamed".into(), kind: RunConfigKind::Python { script: PathBuf::new() }, parameters: String::new(), working_dir: None, env: BTreeMap::new(), interpreter_options: String::new(), interpreter: None, emulate_terminal: false, add_content_roots: true, add_source_roots: true, run_with_console: false, temporary: false }
    }
}

impl RunConfig {
    pub fn for_script(script: &Path) -> Self {
        let name = script.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "script".into());
        Self { name, kind: RunConfigKind::Python { script: script.to_path_buf() }, working_dir: script.parent().map(Path::to_path_buf), temporary: true, ..Default::default() }
    }

    pub fn for_pytest(target: &str, root: &Path) -> Self {
        let name = if target.is_empty() { "pytest".to_string() } else { format!("pytest in {}", Path::new(target).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| target.to_string())) };
        Self { name, kind: RunConfigKind::Pytest { target: target.to_string(), keywords: String::new() }, working_dir: Some(root.to_path_buf()), temporary: true, ..Default::default() }
    }

    /// Icon-ish short kind label.
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            RunConfigKind::Python { .. } => "Python",
            RunConfigKind::PythonModule { .. } => "Python",
            RunConfigKind::Pytest { .. } => "pytest",
            RunConfigKind::Unittest { .. } => "unittest",
            RunConfigKind::ShellScript { .. } => "Shell",
            RunConfigKind::Program { .. } => "Program",
        }
    }

    /// Splits `parameters` honoring simple quoting.
    pub fn split_args(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        let mut has = false;
        for c in s.chars() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => cur.push(c),
                None if c == '"' || c == '\'' => {
                    quote = Some(c);
                    has = true;
                }
                None if c.is_whitespace() => {
                    if has || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        has = false;
                    }
                }
                None => cur.push(c),
            }
        }
        if has || !cur.is_empty() {
            out.push(cur);
        }
        out
    }
}

/// Persistent store of a project's run configurations.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunConfigStore {
    pub configs: Vec<RunConfig>,
    pub selected: Option<String>,
}

impl RunConfigStore {
    pub fn path_for(project: &Path) -> PathBuf {
        project.join(".rustpy").join("runConfigurations.json")
    }

    pub fn load(project: &Path) -> Self {
        std::fs::read_to_string(Self::path_for(project)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> anyhow::Result<()> {
        let path = Self::path_for(project);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let persistent = RunConfigStore { configs: self.configs.iter().filter(|c| !c.temporary).cloned().collect(), selected: self.selected.clone() };
        std::fs::write(&path, serde_json::to_string_pretty(&persistent)?)?;
        Ok(())
    }

    /// Adds or replaces a configuration by name and selects it.
    pub fn upsert(&mut self, cfg: RunConfig) {
        if let Some(existing) = self.configs.iter_mut().find(|c| c.name == cfg.name) {
            *existing = cfg.clone();
        } else {
            self.configs.push(cfg.clone());
        }
        // Keep at most 5 temporary configurations.
        let temps = self.configs.iter().filter(|c| c.temporary).count();
        if temps > 5 {
            if let Some(i) = self.configs.iter().position(|c| c.temporary && c.name != cfg.name) {
                self.configs.remove(i);
            }
        }
        self.selected = Some(cfg.name);
    }

    pub fn selected_config(&self) -> Option<&RunConfig> {
        self.selected.as_ref().and_then(|n| self.configs.iter().find(|c| &c.name == n)).or_else(|| self.configs.first())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_args_and_persists() {
        assert_eq!(RunConfig::split_args(r#"a "b c" 'd' e"#), vec!["a", "b c", "d", "e"]);
        let dir = tempfile::tempdir().unwrap();
        let mut store = RunConfigStore::default();
        let mut cfg = RunConfig::for_script(&dir.path().join("main.py"));
        cfg.temporary = false;
        store.upsert(cfg.clone());
        store.save(dir.path()).unwrap();
        let loaded = RunConfigStore::load(dir.path());
        assert_eq!(loaded.configs.len(), 1);
        assert_eq!(loaded.selected.as_deref(), Some("main"));
        assert_eq!(loaded.selected_config().unwrap().kind_label(), "Python");
    }
}
