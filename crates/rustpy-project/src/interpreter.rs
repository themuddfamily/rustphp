//! Python interpreter discovery and introspection (roadmap §2.12).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interpreter {
    pub path: PathBuf,
    /// e.g. `3.12.3`
    pub version: String,
    pub prefix: PathBuf,
    pub sys_path: Vec<PathBuf>,
    pub is_venv: bool,
    pub platform: String,
    /// Human readable origin: "venv", "conda", "pyenv", "system", "project".
    pub kind: String,
}

impl Interpreter {
    /// `Python 3.12 (venv)` style label.
    pub fn label(&self) -> String {
        let short: String = self
            .version
            .split('.')
            .take(2)
            .collect::<Vec<_>>()
            .join(".");
        let name = if self.is_venv {
            self.prefix
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.kind.clone())
        } else {
            self.kind.clone()
        };
        format!("Python {short} ({name})")
    }

    pub fn major_minor(&self) -> (u32, u32) {
        let mut it = self
            .version
            .split('.')
            .filter_map(|p| p.parse::<u32>().ok());
        (it.next().unwrap_or(3), it.next().unwrap_or(12))
    }

    /// Site-packages and other library directories (for module resolution).
    pub fn search_paths(&self) -> Vec<PathBuf> {
        self.sys_path
            .iter()
            .filter(|p| p.is_dir())
            .cloned()
            .collect()
    }
}

const PROBE: &str = r#"import sys, json
print(json.dumps({"version": "%d.%d.%d" % sys.version_info[:3], "prefix": sys.prefix, "base_prefix": getattr(sys, "base_prefix", sys.prefix), "path": [p for p in sys.path if p], "platform": sys.platform}))"#;

/// Runs the interpreter at `path` to read its version and `sys.path`.
pub fn probe(path: &Path, kind: &str) -> Option<Interpreter> {
    let output = crate::probe::probe_output(path, &["-I", "-c", PROBE], Duration::from_secs(8))?;
    let json: serde_json::Value = serde_json::from_slice(&output).ok()?;
    let version = json["version"].as_str()?.to_string();
    let prefix = PathBuf::from(json["prefix"].as_str()?);
    let base_prefix = PathBuf::from(json["base_prefix"].as_str().unwrap_or(""));
    let sys_path = json["path"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    let platform = json["platform"].as_str().unwrap_or("").to_string();
    let is_venv = prefix != base_prefix;
    Some(Interpreter {
        path: path.to_path_buf(),
        version,
        prefix,
        sys_path,
        is_venv,
        platform,
        kind: kind.to_string(),
    })
}

/// Candidate interpreter paths with their origin kind, without probing.
pub fn candidate_paths(project_root: Option<&Path>) -> Vec<(PathBuf, String)> {
    candidate_paths_with(project_root, true)
}

/// Like [`candidate_paths`]; with `include_project_envs` false (an untrusted
/// project) nothing inside `project_root` is a candidate: neither its
/// `.venv`/`venv`/`env`/`.env` nor a `python` found there through `PATH` or
/// `VIRTUAL_ENV`. Probing runs the binary, so this keeps safe mode from
/// executing a file committed to the repository.
pub fn candidate_paths_with(
    project_root: Option<&Path>,
    include_project_envs: bool,
) -> Vec<(PathBuf, String)> {
    let mut out = all_candidates(if include_project_envs {
        project_root
    } else {
        None
    });
    if let (Some(root), false) = (project_root, include_project_envs) {
        let real_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        out.retain(|(p, _)| {
            let real = p.canonicalize().unwrap_or_else(|_| p.clone());
            !p.starts_with(root) && !real.starts_with(&real_root)
        });
    }
    out
}

fn all_candidates(project_root: Option<&Path>) -> Vec<(PathBuf, String)> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut out = project_tool_envs(project_root);
    for c in candidate_paths_in(project_root, &home, &|k| std::env::var(k).ok()) {
        if !out.iter().any(|(p, _)| p == &c.0) {
            out.push(c);
        }
    }
    dedup_candidates(out)
}

fn bin_exe() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("Scripts", "python.exe")
    } else {
        ("bin", "python")
    }
}

/// `pyproject.toml` / `Pipfile` based environments of the project itself,
/// asked from the tools (`poetry env info --path`, `pipenv --venv`, `hatch env find`).
fn project_tool_envs(project_root: Option<&Path>) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let Some(root) = project_root else { return out };
    let (bin, exe) = bin_exe();
    let pyproject = std::fs::read_to_string(root.join("pyproject.toml")).unwrap_or_default();
    let ask = |tool: &str, args: &[&str]| -> Option<PathBuf> {
        let prog = which::which(tool).ok()?;
        let mut cmd_args: Vec<&str> = Vec::new();
        cmd_args.extend_from_slice(args);
        let out = run_in_dir_with_timeout(&prog, &cmd_args, root, Duration::from_secs(5))?;
        let text = String::from_utf8_lossy(&out);
        let line = text
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())?
            .to_string();
        Some(PathBuf::from(line))
    };
    if pyproject.contains("[tool.poetry") {
        if let Some(env) = ask("poetry", &["env", "info", "--path"]) {
            out.push((env.join(bin).join(exe), "poetry venv".to_string()));
        }
    }
    if root.join("Pipfile").is_file() {
        if let Some(env) = ask("pipenv", &["--venv"]) {
            out.push((env.join(bin).join(exe), "pipenv venv".to_string()));
        }
    }
    if pyproject.contains("[tool.hatch") {
        if let Some(env) = ask("hatch", &["env", "find"]) {
            out.push((env.join(bin).join(exe), "hatch venv".to_string()));
        }
    }
    out.retain(|(p, _)| p.is_file());
    out
}

fn run_in_dir_with_timeout(
    path: &Path,
    args: &[&str],
    dir: &Path,
    timeout: Duration,
) -> Option<Vec<u8>> {
    let mut child = Command::new(path)
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut out = Vec::new();
                use std::io::Read;
                child.stdout.take()?.read_to_end(&mut out).ok()?;
                return Some(out);
            }
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// Normalized project name as Poetry/Pipenv put it in env directory names.
fn env_name_prefix(project_root: &Path) -> String {
    let name = project_root
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Pure part of the discovery (testable with a fake home and environment).
pub fn candidate_paths_in(
    project_root: Option<&Path>,
    home: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<(PathBuf, String)> {
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    let mut push = |p: PathBuf, kind: &str| {
        if p.is_file() && !out.iter().any(|(q, _)| q == &p) {
            out.push((p, kind.to_string()));
        }
    };
    let (bin, exe) = bin_exe();
    let prefix = project_root.map(env_name_prefix).unwrap_or_default();
    if let Some(root) = project_root {
        for venv in [".venv", "venv", "env", ".env"] {
            push(root.join(venv).join(bin).join(exe), "project venv");
        }
    }
    // Tool-managed environment stores; envs named after this project come first.
    let xdg_cache = env("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cache"));
    let xdg_data = env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let mut stores: Vec<(PathBuf, &str)> = vec![
        (xdg_cache.join("pypoetry/virtualenvs"), "poetry"),
        (home.join("Library/Caches/pypoetry/virtualenvs"), "poetry"),
        (
            env("WORKON_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| xdg_data.join("virtualenvs")),
            "pipenv",
        ),
        (home.join(".virtualenvs"), "virtualenv"),
    ];
    if let Some(local) = env("LOCALAPPDATA") {
        stores.push((
            PathBuf::from(local).join("pypoetry/Cache/virtualenvs"),
            "poetry",
        ));
    }
    let mut others: Vec<(PathBuf, String)> = Vec::new();
    for (dir, kind) in &stores {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for e in entries {
            let py = e.join(bin).join(exe);
            let name = e
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !prefix.is_empty() && name.starts_with(&format!("{prefix}-")) {
                push(py, &format!("{kind} venv"));
            } else {
                others.push((py, kind.to_string()));
            }
        }
    }
    // Hatch: <data>/hatch/env/virtual/<project>/<hash>/<env>.
    let hatch = xdg_data.join("hatch/env/virtual");
    if let Ok(projects) = std::fs::read_dir(&hatch) {
        for p in projects.flatten() {
            let mine = p
                .file_name()
                .to_string_lossy()
                .to_lowercase()
                .replace('_', "-")
                == prefix;
            for h in std::fs::read_dir(p.path()).into_iter().flatten().flatten() {
                for e in std::fs::read_dir(h.path()).into_iter().flatten().flatten() {
                    let py = e.path().join(bin).join(exe);
                    if mine {
                        push(py, "hatch venv");
                    } else {
                        others.push((py, "hatch".to_string()));
                    }
                }
            }
        }
    }
    if let Some(v) = env("VIRTUAL_ENV") {
        push(PathBuf::from(v).join(bin).join(exe), "venv");
    }
    if let Some(c) = env("CONDA_PREFIX") {
        push(PathBuf::from(c).join(bin).join(exe), "conda");
    }
    for name in ["python3", "python"] {
        if let Ok(p) = which::which(name) {
            push(p, "system");
        }
    }
    for v in ["3.14", "3.13", "3.12", "3.11", "3.10", "3.9", "3.8"] {
        push(PathBuf::from(format!("/usr/bin/python{v}")), "system");
        push(PathBuf::from(format!("/usr/local/bin/python{v}")), "system");
    }
    if cfg!(windows) {
        if let Some(local) = env("LOCALAPPDATA") {
            if let Ok(rd) = std::fs::read_dir(PathBuf::from(local).join("Programs/Python")) {
                for e in rd.flatten() {
                    push(e.path().join("python.exe"), "system");
                }
            }
        }
    }
    let conda_bin = if cfg!(windows) { "" } else { "bin" };
    let conda_exe = if cfg!(windows) {
        "python.exe"
    } else {
        "python"
    };
    for conda in [
        ".miniconda3",
        "miniconda3",
        "anaconda3",
        ".anaconda3",
        "miniforge3",
        "mambaforge",
    ] {
        let base = home.join(conda);
        push(base.join(conda_bin).join(conda_exe), "conda");
        if let Ok(rd) = std::fs::read_dir(base.join("envs")) {
            for e in rd.flatten() {
                push(e.path().join(conda_bin).join(conda_exe), "conda");
            }
        }
    }
    // Every environment conda knows about.
    if let Ok(list) = std::fs::read_to_string(home.join(".conda/environments.txt")) {
        for line in list
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            push(PathBuf::from(line).join(conda_bin).join(conda_exe), "conda");
        }
    }
    if let Ok(rd) = std::fs::read_dir(home.join(".pyenv").join("versions")) {
        for e in rd.flatten() {
            push(e.path().join("bin").join("python"), "pyenv");
        }
    }
    if let Ok(rd) = std::fs::read_dir(xdg_data.join("uv/python")) {
        for e in rd.flatten() {
            push(e.path().join("bin").join("python3"), "uv");
        }
    }
    for (p, kind) in others {
        push(p, &kind);
    }
    out
}

/// Collapses symlinked duplicates of base interpreters, but never merges two
/// virtual environments (their `python` links to the same base interpreter).
fn dedup_candidates(mut out: Vec<(PathBuf, String)>) -> Vec<(PathBuf, String)> {
    let mut seen: Vec<PathBuf> = Vec::new();
    out.retain(|(p, _)| {
        let in_venv = p
            .parent()
            .and_then(Path::parent)
            .is_some_and(|env| env.join("pyvenv.cfg").is_file());
        let key = if in_venv {
            p.clone()
        } else {
            p.canonicalize().unwrap_or_else(|_| p.clone())
        };
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    out
}

/// Discovers and probes interpreters (slow: runs each candidate once).
pub fn discover_interpreters(project_root: Option<&Path>) -> Vec<Interpreter> {
    discover_interpreters_with(project_root, true)
}

/// Like [`discover_interpreters`]; pass `include_project_envs = false` while the
/// project is not trusted, so no binary from inside it is run (see [`candidate_paths_with`]).
pub fn discover_interpreters_with(
    project_root: Option<&Path>,
    include_project_envs: bool,
) -> Vec<Interpreter> {
    discover_interpreters_with_preferred(project_root, include_project_envs, None)
}

/// Probes a trusted workspace's saved choice before automatic candidates. Keep
/// the recorded path intact: resolving a venv's Python symlink loses its identity.
/// Untrusted workspace choices are never executed, even outside the project.
pub fn discover_interpreters_with_preferred(
    project_root: Option<&Path>,
    trusted: bool,
    preferred: Option<&Path>,
) -> Vec<Interpreter> {
    discover_candidates(
        candidate_paths_with(project_root, trusted),
        trusted.then_some(preferred).flatten(),
        probe,
    )
}

fn discover_candidates(
    candidates: Vec<(PathBuf, String)>,
    preferred: Option<&Path>,
    mut probe_candidate: impl FnMut(&Path, &str) -> Option<Interpreter>,
) -> Vec<Interpreter> {
    let mut out = Vec::new();
    if let Some(path) = preferred {
        if let Some(interpreter) = probe_candidate(path, "workspace") {
            out.push(interpreter);
        }
    }
    for (path, kind) in candidates {
        if out.iter().any(|i: &Interpreter| i.path == path) {
            continue;
        }
        if let Some(interpreter) = probe_candidate(&path, &kind) {
            if !out.iter().any(|i: &Interpreter| {
                i.prefix == interpreter.prefix && i.version == interpreter.version
            }) {
                out.push(interpreter);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project whose `.venv/bin/python` (or `Scripts/python.exe`) is a marker file.
    fn fake_project(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("rustpy-interp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = if cfg!(windows) { "Scripts" } else { "bin" };
        let exe = if cfg!(windows) {
            "python.exe"
        } else {
            "python"
        };
        for venv in [".venv", "venv"] {
            let dir = root.join(venv).join(bin);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join(exe);
            std::fs::write(&file, "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        root
    }

    fn fake_python_ran(root: &Path) -> bool {
        let dir = root
            .join(".venv")
            .join(if cfg!(windows) { "Scripts" } else { "bin" });
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".ran"))
    }

    #[test]
    fn untrusted_project_envs_are_not_candidates() {
        let root = fake_project("untrusted");
        let trusted = candidate_paths_with(Some(&root), true);
        assert!(
            trusted
                .iter()
                .any(|(p, kind)| p.starts_with(&root) && kind == "project venv"),
            "{trusted:?}"
        );
        let untrusted = candidate_paths_with(Some(&root), false);
        assert!(
            untrusted.iter().all(|(p, _)| !p.starts_with(&root)),
            "{untrusted:?}"
        );
        // Discovery in safe mode never executes the committed "python"…
        let _ = discover_interpreters_with(Some(&root), false);
        assert!(!fake_python_ran(&root));
        // …while trusted discovery probes (runs) it.
        #[cfg(unix)]
        {
            let _ = discover_interpreters_with(Some(&root), true);
            assert!(fake_python_ran(&root));
        }
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn probes_system_python() {
        let Ok(p) = which::which("python3") else {
            return;
        };
        let i = probe(&p, "system").expect("probe python3");
        assert!(i.version.starts_with('3'));
        assert!(!i.sys_path.is_empty());
        assert!(i.label().starts_with("Python 3."));
        let found = discover_interpreters(None);
        assert!(!found.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn finds_tool_managed_envs_and_keeps_distinct_venvs() {
        let root = std::env::temp_dir().join(format!("rustpy-interp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let project = root.join("work/My_Shop");
        std::fs::create_dir_all(&project).unwrap();
        let mk_venv = |dir: PathBuf| {
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::fs::write(dir.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
            let py = dir.join("bin/python");
            std::os::unix::fs::symlink("/usr/bin/python3", &py).unwrap();
            py
        };
        let mine = mk_venv(home.join(".cache/pypoetry/virtualenvs/my-shop-AbCd1234-py3.12"));
        let other = mk_venv(home.join(".cache/pypoetry/virtualenvs/other-XyZ-py3.12"));
        let pipenv = mk_venv(home.join(".local/share/virtualenvs/my-shop-Q1w2E3r4"));
        let hatch = mk_venv(home.join(".local/share/hatch/env/virtual/my-shop/aB12/default"));
        let conda_env = root.join("opt/conda-envs/ml");
        std::fs::create_dir_all(conda_env.join("bin")).unwrap();
        std::fs::write(conda_env.join("bin/python"), "").unwrap();
        std::fs::create_dir_all(home.join(".conda")).unwrap();
        std::fs::write(
            home.join(".conda/environments.txt"),
            format!("{}\n", conda_env.display()),
        )
        .unwrap();

        let c = dedup_candidates(candidate_paths_in(Some(&project), &home, &|_| None));
        let kind_of = |p: &Path| c.iter().find(|(q, _)| q == p).map(|(_, k)| k.clone());
        assert_eq!(kind_of(&mine).as_deref(), Some("poetry venv"));
        assert_eq!(kind_of(&pipenv).as_deref(), Some("pipenv venv"));
        assert_eq!(kind_of(&hatch).as_deref(), Some("hatch venv"));
        assert_eq!(
            kind_of(&other).as_deref(),
            Some("poetry"),
            "other projects' envs are listed but not preferred"
        );
        assert_eq!(
            kind_of(&conda_env.join("bin/python")).as_deref(),
            Some("conda")
        );
        // Project envs come before system interpreters and other projects' envs.
        let pos = |p: &Path| c.iter().position(|(q, _)| q == p).unwrap();
        assert!(pos(&mine) < pos(&other));
        if let Some(sys) = c.iter().position(|(_, k)| k == "system") {
            assert!(pos(&mine) < sys);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
    #[cfg(unix)]
    #[test]
    fn recorded_external_provider_keeps_symlink_identity_and_falls_back_when_invalid() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let provider = dir.path().join("provider");
        std::fs::write(&provider, "#!/bin/sh\nprintf '%s\n' '{\"version\":\"3.12.1\",\"prefix\":\"/external/env\",\"base_prefix\":\"/usr\",\"path\":[],\"platform\":\"linux\"}'\n").unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
        let recorded = dir.path().join("venv-python");
        symlink(&provider, &recorded).unwrap();
        let candidates = vec![(provider.clone(), "system".to_string())];
        let found = discover_candidates(candidates.clone(), Some(&recorded), probe);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, recorded);
        assert!(found[0].is_venv);
        let actual = discover_interpreters_with_preferred(None, true, Some(&recorded));
        assert_eq!(
            actual[0].path, recorded,
            "saved external path wins outside automatic discovery"
        );
        let stale = dir.path().join("missing");
        assert_eq!(
            discover_candidates(candidates.clone(), Some(&stale), probe)[0].path,
            provider
        );
        let malformed = dir.path().join("malformed");
        std::fs::write(&malformed, "#!/bin/sh\necho malformed\n").unwrap();
        std::fs::set_permissions(&malformed, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            discover_candidates(candidates, Some(&malformed), probe)[0].path,
            provider
        );
    }

    #[cfg(unix)]
    #[test]
    fn untrusted_recorded_external_provider_is_never_executed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let provider = dir.path().join("python");
        let marker = dir.path().join("executed");
        std::fs::write(
            &provider,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
        discover_interpreters_with_preferred(Some(dir.path()), false, Some(&provider));
        assert!(!marker.exists());
    }
}
