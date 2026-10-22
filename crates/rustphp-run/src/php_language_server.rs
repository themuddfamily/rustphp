//! PHP language-server discovery and the managed Intelephense install.
//!
//! The managed install lives in `<system dir>/lsp/intelephense`: the pinned
//! package tarball is fetched with `npm pack`, its SHA-512 is checked against
//! the pinned registry integrity before anything is unpacked, and it is then
//! installed with `npm install --ignore-scripts` from that verified file.
use sha2::{Digest, Sha512};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The pinned Intelephense release installed by "Download".
pub const INTELEPHENSE_VERSION: &str = "1.18.5";
/// npm `dist.integrity` of the pinned tarball (SRI, SHA-512).
pub const INTELEPHENSE_INTEGRITY: &str =
    "sha512-dqCH1YNCRlHGBLND+iUFjBJlGwM4pPimX2jm8AaP/6K2WZNM2K2+E8dOWCD3ZYMP2zC2ICBD9Soe2oxKtU9d9A==";

/// A resolved server command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Where the server was found, for the settings page and messages.
    pub origin: String,
}

/// `<system dir>/lsp/intelephense`.
pub fn managed_dir(system_dir: &Path) -> PathBuf {
    system_dir.join("lsp").join("intelephense")
}

/// The managed install's JS entry when it is installed.
pub fn managed_entry(system_dir: &Path) -> Option<PathBuf> {
    let entry = managed_dir(system_dir).join("node_modules/intelephense/lib/intelephense.js");
    entry.is_file().then_some(entry)
}

/// The version recorded in the managed install's `package.json`.
pub fn managed_version(system_dir: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(
        managed_dir(system_dir).join("node_modules/intelephense/package.json"),
    )
    .ok()?;
    serde_json::from_str::<serde_json::Value>(&manifest).ok()?["version"]
        .as_str()
        .map(str::to_owned)
}

/// Finds `name` the way a command line would: a path with a directory part
/// as given (relative to `root`), otherwise on PATH.
pub fn find_program(name: &str, root: &Path) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let path = PathBuf::from(name);
    if path.is_absolute() || path.components().count() > 1 {
        let path = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        return path.is_file().then_some(path);
    }
    which::which(name).ok()
}

/// Intelephense: the user path (an executable or the `.js` entry), the managed
/// install, then `intelephense` on PATH. A `.js` entry runs on `node`.
pub fn resolve_intelephense(
    user_path: &str,
    node: &str,
    system_dir: &Path,
    root: &Path,
    max_memory: u32,
) -> Result<Launch, String> {
    let run_js = |entry: PathBuf, origin: String| -> Result<Launch, String> {
        let node = if node.trim().is_empty() { "node" } else { node };
        let program = find_program(node, root).ok_or_else(|| {
            format!("Node.js '{node}' was not found; configure a Node interpreter for Intelephense")
        })?;
        let mut args = Vec::new();
        if max_memory > 0 {
            args.push(format!("--max-old-space-size={max_memory}"));
        }
        args.push(entry.display().to_string());
        args.push("--stdio".into());
        Ok(Launch {
            program,
            args,
            origin,
        })
    };
    if !user_path.trim().is_empty() {
        let path = find_program(user_path, root)
            .ok_or_else(|| format!("Intelephense path '{}' does not exist", user_path.trim()))?;
        if path.extension().is_some_and(|extension| extension == "js") {
            return run_js(path, "user path".into());
        }
        return Ok(Launch {
            program: path,
            args: vec!["--stdio".into()],
            origin: "user path".into(),
        });
    }
    if let Some(entry) = managed_entry(system_dir) {
        let version = managed_version(system_dir).unwrap_or_default();
        return run_js(entry, format!("managed install {version}"));
    }
    if let Some(program) = find_program("intelephense", root) {
        return Ok(Launch {
            program,
            args: vec!["--stdio".into()],
            origin: "PATH".into(),
        });
    }
    Err("Intelephense is not installed: download it in Settings › PHP › Language Server, install it with npm, or set its path".into())
}

/// Phpactor: the user path, else `phpactor` on PATH. A `.phar` runs on `php`.
pub fn resolve_phpactor(user_path: &str, root: &Path) -> Result<Launch, String> {
    let name = if user_path.trim().is_empty() {
        "phpactor"
    } else {
        user_path
    };
    let path = find_program(name, root).ok_or_else(|| {
        format!(
            "Phpactor '{}' was not found; install it or set its path",
            name.trim()
        )
    })?;
    let origin = if user_path.trim().is_empty() {
        "PATH"
    } else {
        "user path"
    };
    if path
        .extension()
        .is_some_and(|extension| extension == "phar")
    {
        let php =
            find_program("php", root).ok_or("php was not found on PATH to run phpactor.phar")?;
        return Ok(Launch {
            program: php,
            args: vec![path.display().to_string(), "language-server".into()],
            origin: origin.into(),
        });
    }
    Ok(Launch {
        program: path,
        args: vec!["language-server".into()],
        origin: origin.into(),
    })
}

/// Whether `bytes` match an SRI `sha512-<base64>` integrity string.
pub fn integrity_matches(bytes: &[u8], integrity: &str) -> bool {
    let Some(expected) = integrity.trim().strip_prefix("sha512-") else {
        return false;
    };
    base64(&Sha512::digest(bytes)) == expected
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(TABLE[(n >> shift) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Installs the pinned Intelephense into [`managed_dir`] with `npm` and returns
/// the JS entry. `progress` receives one line per step. Blocking: run it on a
/// background thread.
pub fn install_intelephense(
    npm: &str,
    system_dir: &Path,
    mut progress: impl FnMut(String),
) -> Result<PathBuf, String> {
    install_package(
        npm,
        system_dir,
        &format!("intelephense@{INTELEPHENSE_VERSION}"),
        INTELEPHENSE_INTEGRITY,
        &mut progress,
    )
}

fn install_package(
    npm: &str,
    system_dir: &Path,
    spec: &str,
    integrity: &str,
    progress: &mut dyn FnMut(String),
) -> Result<PathBuf, String> {
    let npm = if npm.trim().is_empty() { "npm" } else { npm };
    let npm = find_program(npm, system_dir)
        .ok_or_else(|| format!("npm '{npm}' was not found; install Node.js or configure npm"))?;
    let dir = managed_dir(system_dir);
    let download = dir.join("download");
    std::fs::create_dir_all(&download).map_err(|error| error.to_string())?;
    progress(format!("Downloading {spec}…"));
    let output = npm_command(&npm)
        .arg("pack")
        .arg(spec)
        .arg("--ignore-scripts")
        .arg("--json")
        .arg("--pack-destination")
        .arg(&download)
        .current_dir(&download)
        .output()
        .map_err(|error| format!("{}: {error}", npm.display()))?;
    if !output.status.success() {
        return Err(format!(
            "npm pack failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Unexpected npm pack output: {error}"))?;
    // npm ≤ 11 prints an array of packs, npm 12 an object keyed by name.
    let file = report[0]["filename"]
        .as_str()
        .or_else(|| {
            report
                .as_object()
                .and_then(|packs| packs.values().next())
                .and_then(|pack| pack["filename"].as_str())
        })
        .ok_or("npm pack did not name the downloaded tarball")?;
    // npm ≥ 7 reports `@scope/name-1.0.0.tgz` as `scope-name-1.0.0.tgz` on disk.
    let tarball = download.join(file.trim_start_matches('@').replace('/', "-"));
    let bytes =
        std::fs::read(&tarball).map_err(|error| format!("{}: {error}", tarball.display()))?;
    if !integrity_matches(&bytes, integrity) {
        let _ = std::fs::remove_file(&tarball);
        return Err(format!(
            "Checksum mismatch for {spec}: the downloaded tarball does not match the pinned SHA-512"
        ));
    }
    progress(format!(
        "Checksum verified ({} bytes); installing…",
        bytes.len()
    ));
    let output = npm_command(&npm)
        .arg("install")
        .arg("--prefix")
        .arg(&dir)
        .args([
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--omit=dev",
            "--no-save",
        ])
        .arg(&tarball)
        .current_dir(&dir)
        .output()
        .map_err(|error| format!("{}: {error}", npm.display()))?;
    if !output.status.success() {
        return Err(format!(
            "npm install failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let entry = managed_entry(system_dir).ok_or("Intelephense entry missing after install")?;
    progress(format!("Installed {spec} in {}", dir.display()));
    Ok(entry)
}

fn npm_command(npm: &Path) -> Command {
    let mut command = rustphp_project::interpreter::interpreter_command(npm);
    command.stdin(std::process::Stdio::null());
    command
}

#[cfg(test)]
mod fixtures {
    use super::*;
    #[test]
    fn sri_sha512_integrity_is_checked_exactly() {
        // `printf abc | openssl dgst -sha512 -binary | base64`
        let abc = "sha512-3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==";
        assert!(integrity_matches(b"abc", abc));
        assert!(!integrity_matches(b"abd", abc));
        assert!(!integrity_matches(
            b"abc",
            "sha1-qZk+NkcGgWq6PiVxeFDCbJzQ2J0="
        ));
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
    }
    #[test]
    fn discovery_prefers_user_path_then_managed_install_and_runs_js_on_node() {
        let directory = tempfile::tempdir().unwrap();
        let system = directory.path().join("system");
        let missing = resolve_intelephense("", "node", &system, directory.path(), 0);
        if which::which("intelephense").is_err() {
            assert!(missing.unwrap_err().contains("not installed"));
        }
        let entry = managed_dir(&system).join("node_modules/intelephense/lib/intelephense.js");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "").unwrap();
        std::fs::write(
            entry
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("package.json"),
            "{\"version\":\"1.18.5\"}",
        )
        .unwrap();
        // A fake node so the test does not depend on an installed one.
        let node = directory.path().join("fake-node");
        std::fs::write(&node, "").unwrap();
        let launch =
            resolve_intelephense("", node.to_str().unwrap(), &system, directory.path(), 1024)
                .unwrap();
        assert_eq!(launch.program, node);
        assert_eq!(
            launch.args,
            vec![
                "--max-old-space-size=1024".to_string(),
                entry.display().to_string(),
                "--stdio".into()
            ]
        );
        assert_eq!(launch.origin, "managed install 1.18.5");
        let user = directory.path().join("bin/intelephense");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, "").unwrap();
        let launch =
            resolve_intelephense("bin/intelephense", "", &system, directory.path(), 0).unwrap();
        assert_eq!(
            (launch.program, launch.args),
            (user, vec!["--stdio".into()])
        );
        assert!(resolve_intelephense("bin/missing", "", &system, directory.path(), 0).is_err());
        let phar = directory.path().join("phpactor.phar");
        std::fs::write(&phar, "").unwrap();
        if let Ok(launch) = resolve_phpactor("phpactor.phar", directory.path()) {
            assert_eq!(launch.args[1], "language-server");
        }
    }
    /// `RUSTPHP_REQUIRE_PHP_LSP_DOWNLOAD=1 cargo test -p rustphp-run managed_install -- --ignored`
    #[test]
    #[ignore = "downloads the pinned Intelephense from the npm registry"]
    fn managed_install_verifies_the_pinned_tarball_and_installs_the_entry() {
        assert_eq!(
            std::env::var("RUSTPHP_REQUIRE_PHP_LSP_DOWNLOAD").as_deref(),
            Ok("1")
        );
        let directory = tempfile::tempdir().unwrap();
        let mut steps = Vec::new();
        let entry = install_intelephense("npm", directory.path(), |line| steps.push(line)).unwrap();
        assert!(entry.is_file());
        assert_eq!(
            managed_version(directory.path()).as_deref(),
            Some(INTELEPHENSE_VERSION)
        );
        assert!(steps
            .iter()
            .any(|step| step.starts_with("Checksum verified")));
        // A wrong pin is refused before anything is unpacked.
        let other = tempfile::tempdir().unwrap();
        let error = install_package(
            "npm",
            other.path(),
            &format!("intelephense@{INTELEPHENSE_VERSION}"),
            "sha512-AAAA",
            &mut |_| {},
        )
        .unwrap_err();
        assert!(error.contains("Checksum mismatch"), "{error}");
        assert!(managed_entry(other.path()).is_none());
    }
}
