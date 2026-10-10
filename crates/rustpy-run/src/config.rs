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

    /// The script of a Python-script configuration, resolved as a run resolves
    /// it: a relative path against the working directory (else `project_root`).
    pub fn script_path(&self, project_root: &Path) -> Option<PathBuf> {
        let RunConfigKind::Python { script } = &self.kind else { return None };
        Some(if script.is_absolute() { script.clone() } else { self.working_dir.as_deref().unwrap_or(project_root).join(script) })
    }

    /// Icon-ish short kind label.
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            RunConfigKind::Python { .. } => "Python",
            RunConfigKind::PythonModule { .. } => "Python",
            RunConfigKind::Pytest { .. } => "pytest",
            RunConfigKind::Unittest { .. } => "unittest",
            RunConfigKind::ShellScript { .. } => "Shell",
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

    /// Adds `cfg` as a new configuration and selects it; returns its name.
    /// Unlike [`upsert`](Self::upsert) it never replaces a configuration: a
    /// name that is taken gets a ` (1)`, ` (2)`… suffix (the Run/Debug
    /// Configurations dialog's "+" buttons).
    pub fn add_new(&mut self, mut cfg: RunConfig) -> String {
        cfg.name = self.unique_name(&cfg.name);
        let name = cfg.name.clone();
        self.configs.push(cfg);
        self.selected = Some(name.clone());
        name
    }

    /// The configuration a Run tab's Rerun starts. `name` is the tab's
    /// name and `own` the configuration it was started with
    /// ([`RunSession::config`](crate::RunSession::config)). The stored
    /// configuration of that name while it runs the same target (it may have
    /// been edited since), else `own`: a temporary configuration evicted by
    /// newer runs, or a deleted one. That one runs as a temporary
    /// configuration, so a deleted configuration is not stored for good again.
    pub fn config_for_rerun(&self, name: &str, own: Option<&RunConfig>) -> Option<RunConfig> {
        let stored = self.configs.iter().find(|c| c.name == name).filter(|c| own.is_none_or(|o| o.kind == c.kind));
        stored.cloned().or_else(|| own.map(|o| RunConfig { temporary: true, ..o.clone() }))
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

    /// The configuration that runs `script` from its editor or the Project view
    /// (Ctrl+Shift+F10, Ctrl+Shift+F9, the gutter ▶). Like PyCharm it reuses an
    /// existing Python configuration for that script (the selected one first,
    /// then permanent ones), so its parameters, environment and "Run with
    /// Python Console" apply; otherwise a new temporary configuration, named so
    /// that [`upsert`](Self::upsert) does not replace an unrelated one.
    pub fn context_config_for_script(&self, script: &Path, project_root: &Path) -> RunConfig {
        let runs_script = |c: &&RunConfig| c.script_path(project_root).is_some_and(|p| same_file(&p, script));
        let selected = self.selected.as_ref().and_then(|n| self.configs.iter().find(|c| &c.name == n)).filter(runs_script);
        let existing = selected.or_else(|| self.configs.iter().filter(|c| !c.temporary).find(runs_script)).or_else(|| self.configs.iter().find(runs_script));
        if let Some(cfg) = existing {
            return cfg.clone();
        }
        let mut cfg = RunConfig::for_script(script);
        cfg.name = self.unique_name(&cfg.name);
        cfg
    }

    /// Configuration for running the tests `target` from the editor (Ctrl+Shift+F10,
    /// gutter ▶): an existing pytest configuration for that target (stored ones
    /// first), else a new temporary one whose name replaces no other.
    pub fn context_config_for_pytest(&self, target: &str, name: Option<&str>, project_root: &Path) -> RunConfig {
        let runs_target = |c: &&RunConfig| matches!(&c.kind, RunConfigKind::Pytest { target: t, .. } if t == target);
        if let Some(cfg) = self.configs.iter().filter(|c| !c.temporary).find(runs_target).or_else(|| self.configs.iter().find(runs_target)) {
            return cfg.clone();
        }
        let mut cfg = RunConfig::for_pytest(target, project_root);
        if let Some(name) = name {
            cfg.name = name.to_string();
        }
        cfg.name = self.unique_name(&cfg.name);
        cfg
    }

    /// `name`, or `name (1)`, `name (2)`… when a configuration already has it.
    pub fn unique_name(&self, name: &str) -> String {
        let taken = |n: &str| self.configs.iter().any(|c| c.name == n);
        if !taken(name) {
            return name.to_string();
        }
        (1..).map(|i| format!("{name} ({i})")).find(|n| !taken(n)).unwrap_or_default()
    }
}

/// True when `a` and `b` name the same file: equal once `.` and `..` are
/// removed, or after resolving symbolic links when both exist.
fn same_file(a: &Path, b: &Path) -> bool {
    use std::path::Component;
    fn lexical(p: &Path) -> PathBuf {
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => match out.components().next_back() {
                    Some(Component::Normal(_)) => {
                        out.pop();
                    }
                    // `/..` is `/`.
                    Some(Component::RootDir | Component::Prefix(_)) => {}
                    _ => out.push(".."),
                },
                other => out.push(other.as_os_str()),
            }
        }
        out
    }
    lexical(a) == lexical(b) || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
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

    fn script_cfg(name: &str, script: &str, temporary: bool) -> RunConfig {
        RunConfig { name: name.into(), kind: RunConfigKind::Python { script: script.into() }, temporary, ..Default::default() }
    }

    #[test]
    fn context_runs_reuse_the_scripts_configuration() {
        let root = Path::new("/proj");
        let mut store = RunConfigStore::default();
        // A stored configuration that runs job.py in the Python Console with arguments.
        let mut job = script_cfg("Job (console)", "/proj/job.py", false);
        job.run_with_console = true;
        job.parameters = "a b".into();
        store.upsert(job.clone());
        store.upsert(script_cfg("other", "/proj/other.py", false));
        // Ctrl+Shift+F10 in job.py runs that configuration, not a fresh one.
        assert_eq!(store.context_config_for_script(Path::new("/proj/job.py"), root), job);
        assert_eq!(store.context_config_for_script(Path::new("/proj/./sub/../job.py"), root), job);
        // A relative script resolves against the working directory, else the project root.
        store.configs.clear();
        let mut rel = script_cfg("rel", "tools/run.py", false);
        rel.run_with_console = true;
        store.upsert(rel.clone());
        assert!(store.context_config_for_script(Path::new("/proj/tools/run.py"), root).run_with_console);
        rel.working_dir = Some("/proj/tools".into());
        store.upsert(rel.clone());
        assert!(!store.context_config_for_script(Path::new("/proj/tools/run.py"), root).run_with_console);
        assert!(store.context_config_for_script(Path::new("/proj/tools/tools/run.py"), root).run_with_console);
        // The selected configuration wins over other matches; permanent ones over temporary ones.
        store.configs.clear();
        store.upsert(script_cfg("temp", "/proj/main.py", true));
        store.upsert(script_cfg("kept", "/proj/main.py", false));
        store.selected = None;
        assert_eq!(store.context_config_for_script(Path::new("/proj/main.py"), root).name, "kept");
        store.selected = Some("temp".into());
        assert_eq!(store.context_config_for_script(Path::new("/proj/main.py"), root).name, "temp");
        store.selected = Some("other".into());
        assert_eq!(store.context_config_for_script(Path::new("/proj/main.py"), root).name, "kept");
    }

    #[test]
    fn new_context_configurations_do_not_replace_others() {
        let root = Path::new("/proj");
        let mut store = RunConfigStore::default();
        // A permanent configuration named "main" that runs another script.
        let mut other = script_cfg("main", "/proj/app/main.py", false);
        other.parameters = "--port 80".into();
        store.upsert(other.clone());
        let cfg = store.context_config_for_script(Path::new("/proj/main.py"), root);
        assert_eq!((cfg.name.as_str(), cfg.temporary), ("main (1)", true));
        assert_eq!(cfg.script_path(root).as_deref(), Some(Path::new("/proj/main.py")));
        store.upsert(cfg);
        assert_eq!(store.configs.iter().find(|c| c.name == "main"), Some(&other), "the other configuration is kept");
        assert_eq!(store.unique_name("main"), "main (2)");
        assert_eq!(store.unique_name("fresh"), "fresh");
        // Without a clash the configuration is named after the script.
        assert_eq!(RunConfigStore::default().context_config_for_script(Path::new("/proj/main.py"), root), RunConfig::for_script(Path::new("/proj/main.py")));
        // Persisting keeps the permanent configuration (temporary ones are not saved).
        let dir = tempfile::tempdir().unwrap();
        store.save(dir.path()).unwrap();
        assert_eq!(RunConfigStore::load(dir.path()).configs, vec![other]);
    }

    #[test]
    fn same_file_compares_normalised_paths() {
        assert!(same_file(Path::new("/a/b/../c.py"), Path::new("/a/c.py")));
        assert!(same_file(Path::new("/a/./c.py"), Path::new("/a/c.py")));
        assert!(same_file(Path::new("/../a.py"), Path::new("/a.py")));
        assert!(!same_file(Path::new("/a/c.py"), Path::new("/b/c.py")));
        assert!(!same_file(Path::new("../../x.py"), Path::new("x.py")));
        // Through a symbolic link.
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("real.py"), "").unwrap();
            std::os::unix::fs::symlink(dir.path().join("real.py"), dir.path().join("link.py")).unwrap();
            assert!(same_file(&dir.path().join("link.py"), &dir.path().join("real.py")));
        }
    }
}

#[cfg(test)]
mod context_tests {
    use super::*;

    #[test]
    fn pytest_context_runs_reuse_and_never_replace_stored_configs() {
        let root = Path::new("/p");
        let mut store = RunConfigStore::default();
        let mut stored = RunConfig::for_pytest("test_x.py", root);
        stored.temporary = false;
        if let RunConfigKind::Pytest { keywords, .. } = &mut stored.kind {
            *keywords = "fast".into();
        }
        let stored_name = stored.name.clone();
        store.upsert(stored);
        // The same target: the stored configuration (with its keywords) is used.
        let c = store.context_config_for_pytest("test_x.py", None, root);
        assert!(matches!(&c.kind, RunConfigKind::Pytest { keywords, .. } if keywords == "fast"));
        // Another target with a clashing name gets a unique name.
        let c = store.context_config_for_pytest("test_y.py", Some(&stored_name), root);
        assert_ne!(c.name, stored_name);
    }

    /// The Run/Debug Configurations dialog's "+ Python" / "+ pytest" add a
    /// configuration each time and never overwrite one (QA: "+ Python" after
    /// a removal replaced "Python 2" and lost its parameters).
    #[test]
    fn added_configurations_never_replace_existing_ones() {
        let root = Path::new("/p");
        let mut store = RunConfigStore::default();
        let python = || RunConfig { working_dir: Some(root.to_path_buf()), ..Default::default() };
        assert_eq!(store.add_new(python()), "Unnamed");
        assert_eq!(store.add_new(python()), "Unnamed (1)");
        store.configs[1].parameters = "--keep-me".into();
        store.configs.remove(0);
        assert_eq!(store.add_new(python()), "Unnamed");
        assert_eq!(store.add_new(python()), "Unnamed (2)");
        assert_eq!(store.configs.iter().find(|c| c.name == "Unnamed (1)").map(|c| c.parameters.as_str()), Some("--keep-me"));
        let mut pytest = RunConfig::for_pytest("", root);
        pytest.temporary = false;
        assert_eq!(store.add_new(pytest.clone()), "pytest");
        if let Some(RunConfigKind::Pytest { keywords, .. }) = store.configs.last_mut().map(|c| &mut c.kind) {
            *keywords = "slow".into();
        }
        assert_eq!(store.add_new(pytest), "pytest (1)");
        assert_eq!(store.selected.as_deref(), Some("pytest (1)"));
        assert!(matches!(&store.configs.iter().find(|c| c.name == "pytest").map(|c| &c.kind), Some(RunConfigKind::Pytest { keywords, .. }) if keywords == "slow"));
        let names: Vec<&str> = store.configs.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Unnamed (1)", "Unnamed", "Unnamed (2)", "pytest", "pytest (1)"]);
        // All of them are stored.
        let dir = tempfile::tempdir().unwrap();
        store.save(dir.path()).unwrap();
        assert_eq!(RunConfigStore::load(dir.path()).configs.len(), 5);
    }

    fn script(name: &str, script: &str) -> RunConfig {
        RunConfig { name: name.into(), kind: RunConfigKind::Python { script: PathBuf::from(script) }, temporary: true, ..Default::default() }
    }

    /// QA: after six context runs the first Run tab's temporary configuration
    /// was evicted and Rerun did nothing.
    #[test]
    fn rerun_falls_back_to_the_tabs_own_configuration() {
        let own = script("args", "/p/args.py");
        let mut store = RunConfigStore::default();
        store.upsert(own.clone());
        for i in 0..5 {
            store.upsert(script(&format!("s{i}"), &format!("/p/s{i}.py")));
        }
        assert!(store.configs.iter().all(|c| c.name != "args"), "evicted by newer runs");
        // Evicted: the tab's own configuration runs (as a temporary one).
        assert_eq!(store.config_for_rerun("args", Some(&own)), Some(own.clone()));
        let deleted = RunConfig { temporary: false, ..own.clone() };
        assert_eq!(store.config_for_rerun("args", Some(&deleted)), Some(own.clone()));
        // Still stored, maybe edited: the stored one.
        let edited = RunConfig { parameters: "--new".into(), ..own.clone() };
        store.upsert(edited.clone());
        assert_eq!(store.config_for_rerun("args", Some(&own)), Some(edited.clone()));
        assert_eq!(store.config_for_rerun("args", None), Some(edited));
        // The name now belongs to a configuration for another script.
        store.configs.clear();
        store.upsert(script("args", "/p/sub/args.py"));
        assert_eq!(store.config_for_rerun("args", Some(&own)), Some(own));
        assert_eq!(RunConfigStore::default().config_for_rerun("args", None), None);
    }
}
