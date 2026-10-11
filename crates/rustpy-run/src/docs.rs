//! Docstrings of builtins and compiled standard-library modules read from an
//! interpreter (roadmap §2.10 "Quick Documentation sources"). Typeshed stubs
//! carry no docstrings, and `print`, `str.split` or `math.sqrt` have no
//! Python source to read them from, so `docs_dump.py` collects them with
//! `inspect` in the project interpreter. The dump runs once per interpreter
//! version and platform and is cached as JSON.

use std::path::Path;
use std::time::Duration;

use rustpy_project::interpreter::Interpreter;

pub const DUMP_SOURCE: &str = include_str!("docs_dump.py");

/// Version of the dump's content: older caches are not used.
const FORMAT: u32 = 1;

/// Interpreters reached through a wrapper (SSH, Docker, WSL) are not run for
/// documentation: the dump would land on the other side, and Docker would
/// start a container.
pub fn supports(interpreter: &Interpreter) -> bool {
    !matches!(interpreter.kind.as_str(), "ssh" | "docker" | "wsl")
}

/// Cache file of the dump for `interpreter`: the standard library's docs
/// depend on the Python version and platform only.
pub fn cache_file_name(interpreter: &Interpreter) -> String {
    let clean = |s: &str| {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    format!(
        "v{FORMAT}-python{}-{}.json",
        clean(&interpreter.version),
        clean(&interpreter.platform)
    )
}

/// The dump for `interpreter` from `cache_dir`, or a new one (then cached).
/// `None` when the interpreter cannot run the script.
pub fn load_or_dump(interpreter: &Interpreter, cache_dir: &Path) -> Option<String> {
    let name = cache_file_name(interpreter);
    let path = cache_dir.join(&name);
    if let Ok(text) = std::fs::read_to_string(&path) {
        if looks_valid(&text) {
            return Some(text);
        }
    }
    if !supports(interpreter) {
        return None;
    }
    std::fs::create_dir_all(cache_dir).ok()?;
    // Unique per dump: two dumps for one version (interpreters switched back and
    // forth) never write the same file.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = cache_dir.join(format!(".{name}.{}-{n}.tmp", std::process::id()));
    let text = dump_to(&interpreter.path, &tmp)
        .then(|| std::fs::read_to_string(&tmp).ok())
        .flatten()
        .filter(|t| looks_valid(t));
    match &text {
        Some(_) => {
            let _ = std::fs::rename(&tmp, &path);
        }
        None => {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    text
}

/// Runs the dump script with the interpreter at `python`, writing the JSON to
/// `out`: isolated mode (nothing from the project is imported), at most a minute.
pub fn dump_to(python: &Path, out: &Path) -> bool {
    let out = out.to_string_lossy();
    rustpy_project::probe::probe_output(
        python,
        &["-I", "-c", DUMP_SOURCE, &out],
        Duration::from_secs(60),
    )
    .is_some()
}

/// A complete dump of the current format (a truncated or older file is redone).
fn looks_valid(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .is_ok_and(|v| v["format"].as_u64() == Some(u64::from(FORMAT)) && v["docs"].is_object())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn interpreter(kind: &str, version: &str) -> Interpreter {
        Interpreter {
            path: PathBuf::from("/usr/bin/python3"),
            version: version.into(),
            prefix: PathBuf::from("/usr"),
            sys_path: Vec::new(),
            is_venv: false,
            platform: "linux".into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn cache_names_and_remote_interpreters() {
        assert_eq!(
            cache_file_name(&interpreter("system", "3.12.3")),
            "v1-python3.12.3-linux.json"
        );
        assert!(supports(&interpreter("venv", "3.12.3")));
        assert!(!supports(&interpreter("docker", "3.12.3")));
        assert!(!supports(&interpreter("ssh", "3.11.2")));
    }

    #[test]
    fn a_valid_cache_is_used_without_running_anything() {
        let dir = tempfile::tempdir().unwrap();
        let mut i = interpreter("ssh", "3.12.3");
        i.path = dir.path().join("missing-python");
        let cached = "{\"docs\": {\"builtins.len\": \"Return the number of items in a container.\"}, \"format\": 1, \"version\": \"3.12.3\"}";
        std::fs::write(dir.path().join(cache_file_name(&i)), cached).unwrap();
        assert_eq!(load_or_dump(&i, dir.path()).as_deref(), Some(cached));
        // An outdated or broken cache is not, and a remote interpreter is not run.
        for stale in [
            "{\"docs\": {}, \"format\": 0}",
            "{\"docs\": {\"builtins.len\": \"Return the",
            "{\"format\": 1, \"note\": \"}\"}",
        ] {
            std::fs::write(dir.path().join(cache_file_name(&i)), stale).unwrap();
            assert_eq!(load_or_dump(&i, dir.path()), None, "{stale}");
        }
    }

    #[test]
    fn dumps_with_a_real_interpreter() {
        let Ok(python) = which::which("python3") else {
            return;
        };
        let Some(i) = rustpy_project::interpreter::probe(&python, "system") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let text = load_or_dump(&i, dir.path()).expect("dump");
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let docs = &v["docs"];
        assert!(
            docs["builtins.len"]
                .as_str()
                .is_some_and(|d| d.contains("number of items")),
            "{}",
            docs["builtins.len"]
        );
        assert!(docs["builtins.str.split"]
            .as_str()
            .is_some_and(|d| d.contains("substrings")));
        assert!(docs["math.sqrt"]
            .as_str()
            .is_some_and(|d| d.contains("square root")));
        assert!(docs["itertools.chain"].is_string() && docs["time.sleep"].is_string());
        // Cached: the second call reads the file.
        assert!(dir.path().join(cache_file_name(&i)).is_file());
        assert_eq!(load_or_dump(&i, dir.path()).as_deref(), Some(text.as_str()));
    }
}
