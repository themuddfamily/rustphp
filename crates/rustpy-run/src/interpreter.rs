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
        let short: String = self.version.split('.').take(2).collect::<Vec<_>>().join(".");
        let name = if self.is_venv { self.prefix.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.kind.clone()) } else { self.kind.clone() };
        format!("Python {short} ({name})")
    }

    pub fn major_minor(&self) -> (u32, u32) {
        let mut it = self.version.split('.').filter_map(|p| p.parse::<u32>().ok());
        (it.next().unwrap_or(3), it.next().unwrap_or(12))
    }

    /// Site-packages and other library directories (for module resolution).
    pub fn search_paths(&self) -> Vec<PathBuf> {
        self.sys_path.iter().filter(|p| p.is_dir()).cloned().collect()
    }
}

const PROBE: &str = r#"import sys, json
print(json.dumps({"version": "%d.%d.%d" % sys.version_info[:3], "prefix": sys.prefix, "base_prefix": getattr(sys, "base_prefix", sys.prefix), "path": [p for p in sys.path if p], "platform": sys.platform}))"#;

/// Runs the interpreter at `path` to read its version and `sys.path`.
pub fn probe(path: &Path, kind: &str) -> Option<Interpreter> {
    let output = run_with_timeout(path, &["-I", "-c", PROBE], Duration::from_secs(8))?;
    let json: serde_json::Value = serde_json::from_slice(&output).ok()?;
    let version = json["version"].as_str()?.to_string();
    let prefix = PathBuf::from(json["prefix"].as_str()?);
    let base_prefix = PathBuf::from(json["base_prefix"].as_str().unwrap_or(""));
    let sys_path = json["path"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).map(PathBuf::from).collect()).unwrap_or_default();
    let platform = json["platform"].as_str().unwrap_or("").to_string();
    let is_venv = prefix != base_prefix;
    Some(Interpreter { path: path.to_path_buf(), version, prefix, sys_path, is_venv, platform, kind: kind.to_string() })
}

fn run_with_timeout(path: &Path, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    let mut child = Command::new(path).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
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

/// Candidate interpreter paths with their origin kind, without probing.
pub fn candidate_paths(project_root: Option<&Path>) -> Vec<(PathBuf, String)> {
    candidate_paths_with(project_root, true)
}

/// Like [`candidate_paths`]; with `include_project_envs` false (an untrusted
/// project) nothing inside `project_root` is a candidate: neither its
/// `.venv`/`venv`/`env`/`.env` nor a `python` found there through `PATH` or
/// `VIRTUAL_ENV`. Probing runs the binary, so this keeps safe mode from
/// executing a file committed to the repository.
pub fn candidate_paths_with(project_root: Option<&Path>, include_project_envs: bool) -> Vec<(PathBuf, String)> {
    let mut out = all_candidates(if include_project_envs { project_root } else { None });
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
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    let mut push = |p: PathBuf, kind: &str| {
        if p.is_file() && !out.iter().any(|(q, _)| q == &p) {
            out.push((p, kind.to_string()));
        }
    };
    let bin = if cfg!(windows) { "Scripts" } else { "bin" };
    let exe = if cfg!(windows) { "python.exe" } else { "python" };
    if let Some(root) = project_root {
        for venv in [".venv", "venv", "env", ".env"] {
            push(root.join(venv).join(bin).join(exe), "project venv");
        }
    }
    if let Ok(v) = std::env::var("VIRTUAL_ENV") {
        push(PathBuf::from(v).join(bin).join(exe), "venv");
    }
    if let Ok(c) = std::env::var("CONDA_PREFIX") {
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
    if let Some(home) = dirs::home_dir() {
        for conda in [".miniconda3", "miniconda3", "anaconda3", ".anaconda3", "miniforge3", "mambaforge"] {
            let base = home.join(conda);
            push(base.join(bin).join(exe), "conda");
            if let Ok(rd) = std::fs::read_dir(base.join("envs")) {
                for e in rd.flatten() {
                    push(e.path().join(bin).join(exe), "conda");
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(home.join(".pyenv").join("versions")) {
            for e in rd.flatten() {
                push(e.path().join("bin").join("python"), "pyenv");
            }
        }
        for uv in [home.join(".local/share/uv/python")] {
            if let Ok(rd) = std::fs::read_dir(uv) {
                for e in rd.flatten() {
                    push(e.path().join("bin").join("python3"), "uv");
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(home.join(".virtualenvs")) {
            for e in rd.flatten() {
                push(e.path().join(bin).join(exe), "virtualenv");
            }
        }
    }
    // Resolve symlinks so duplicates collapse.
    let mut seen: Vec<PathBuf> = Vec::new();
    out.retain(|(p, _)| {
        let real = p.canonicalize().unwrap_or_else(|_| p.clone());
        if seen.contains(&real) {
            false
        } else {
            seen.push(real);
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
pub fn discover_interpreters_with(project_root: Option<&Path>, include_project_envs: bool) -> Vec<Interpreter> {
    let mut out = Vec::new();
    for (p, kind) in candidate_paths_with(project_root, include_project_envs) {
        if let Some(i) = probe(&p, &kind) {
            if !out.iter().any(|x: &Interpreter| x.prefix == i.prefix && x.version == i.version) {
                out.push(i);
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
        let root = std::env::temp_dir().join(format!("rustpy-interp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = if cfg!(windows) { "Scripts" } else { "bin" };
        let exe = if cfg!(windows) { "python.exe" } else { "python" };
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
        let dir = root.join(".venv").join(if cfg!(windows) { "Scripts" } else { "bin" });
        std::fs::read_dir(dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".ran"))
    }

    #[test]
    fn untrusted_project_envs_are_not_candidates() {
        let root = fake_project("untrusted");
        let trusted = candidate_paths_with(Some(&root), true);
        assert!(trusted.iter().any(|(p, kind)| p.starts_with(&root) && kind == "project venv"), "{trusted:?}");
        let untrusted = candidate_paths_with(Some(&root), false);
        assert!(untrusted.iter().all(|(p, _)| !p.starts_with(&root)), "{untrusted:?}");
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
        let Ok(p) = which::which("python3") else { return };
        let i = probe(&p, "system").expect("probe python3");
        assert!(i.version.starts_with('3'));
        assert!(!i.sys_path.is_empty());
        assert!(i.label().starts_with("Python 3."));
        let found = discover_interpreters(None);
        assert!(!found.is_empty());
    }
}
