//! `rustphp install-launcher` and Tools › Create Command-line Launcher…: a small
//! script on the `PATH` that starts this RustPHP binary, like the conventional
//! PHP IDE "Create Command-line Launcher" (`pstorm`). A standard install writes both
//! `rustphp` and a `pstorm` shim next to it, so rustphp habits and scripts work.
use rustphp_core::vfs::PlainCanonicalize as _;

use std::path::{Path, PathBuf};

/// Every launcher script carries this line, so it can be replaced safely.
pub const MARKER: &str = "RustPHP command-line launcher";

fn script_name() -> &'static str {
    if cfg!(windows) {
        "rustphp.cmd"
    } else {
        rustphp_core::identity::LAUNCHER
    }
}

/// The `pstorm` shim (the conventional PHP IDE launcher name) written next to `rustphp`.
fn shim_name() -> &'static str {
    if cfg!(windows) {
        "pstorm.cmd"
    } else {
        rustphp_core::identity::PSTORM_SHIM
    }
}

/// `~/.local/bin/rustphp` (Linux, macOS), `%LOCALAPPDATA%\Programs\RustPHP\bin\rustphp.cmd` (Windows).
pub fn default_path() -> Option<PathBuf> {
    if cfg!(windows) {
        dirs::data_local_dir().map(|d| {
            d.join("Programs")
                .join("RustPHP")
                .join("bin")
                .join(script_name())
        })
    } else {
        dirs::home_dir().map(|h| h.join(".local").join("bin").join(script_name()))
    }
}

/// Where the script goes: an existing folder (or a path ending in a separator)
/// receives `rustphp`; any other path is the script itself.
pub fn script_path(given: Option<&Path>) -> Result<PathBuf, String> {
    let Some(p) = given else {
        return default_path()
            .ok_or_else(|| "no home directory; give the launcher's path".to_string());
    };
    let s = p.to_string_lossy();
    if p.is_dir() || s.ends_with('/') || s.ends_with(std::path::MAIN_SEPARATOR) {
        Ok(p.join(script_name()))
    } else {
        Ok(p.to_path_buf())
    }
}

/// The program the launcher starts: the AppImage when running from one (its
/// mount point is temporary), otherwise this executable.
pub fn target_executable() -> Result<PathBuf, String> {
    if let Some(appimage) = std::env::var_os("APPIMAGE")
        .filter(|a| !a.is_empty())
        .map(PathBuf::from)
    {
        if appimage.is_file() {
            return Ok(appimage);
        }
    }
    let exe =
        std::env::current_exe().map_err(|e| format!("cannot find the RustPHP executable: {e}"))?;
    Ok(exe.canonicalize_plain().unwrap_or(exe))
}

/// `'…'` for POSIX shells.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The launcher script for `exe`.
pub fn script_text(exe: &Path) -> String {
    let exe = exe.to_string_lossy();
    if cfg!(windows) {
        // `%` would start a variable in a batch file.
        format!("@echo off\r\nrem {MARKER} (rustphp install-launcher, Tools > Create Command-line Launcher...)\r\n\"{}\" %*\r\n", exe.replace('%', "%%"))
    } else {
        format!("#!/bin/sh\n# {MARKER} (rustphp install-launcher, Tools > Create Command-line Launcher...)\nexec {} \"$@\"\n", sh_quote(&exe))
    }
}

/// What [`install`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub path: PathBuf,
    pub target: PathBuf,
    /// An older launcher script was replaced.
    pub replaced: bool,
    /// `path` already is the RustPHP executable (scripts/install.sh puts the
    /// binary at `~/.local/bin/rustphp`): nothing was written.
    pub already_installed: bool,
    /// The script's folder is on the `PATH`.
    pub on_path: bool,
    /// The `pstorm` shim written (or updated) next to a standard `rustphp` launcher;
    /// `None` for a custom launcher name or when another program owns that name.
    pub pstorm: Option<PathBuf>,
}

impl Installed {
    /// A message for the user.
    pub fn describe(&self) -> String {
        let mut msg = if self.already_installed {
            format!(
                "{} already is the RustPHP executable; nothing to do.",
                self.path.display()
            )
        } else if self.replaced {
            format!(
                "Updated the launcher {} (starts {}).",
                self.path.display(),
                self.target.display()
            )
        } else {
            format!(
                "Created the launcher {} (starts {}).",
                self.path.display(),
                self.target.display()
            )
        };
        if let Some(shim) = &self.pstorm {
            msg.push_str(&format!(
                "\n{} runs it under the conventional PHP IDE launcher name.",
                shim.display()
            ));
        }
        if !self.on_path {
            let dir = self
                .path
                .parent()
                .unwrap_or(Path::new(""))
                .display()
                .to_string();
            if cfg!(windows) {
                msg.push_str(&format!("\n{dir} is not on your PATH: add it in System Properties › Environment Variables to run 'rustphp' from a terminal."));
            } else {
                msg.push_str(&format!("\n{dir} is not on your PATH: add it (for example export PATH=\"{dir}:$PATH\" in ~/.profile) to run 'rustphp' from a terminal."));
            }
        }
        msg
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize_plain(), b.canonicalize_plain()) {
        (Ok(x), Ok(y)) if x == y => return true,
        _ => {}
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
    }
    false
}

fn dir_on_path(dir: &Path) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let dir_c = dir
        .canonicalize_plain()
        .unwrap_or_else(|_| dir.to_path_buf());
    std::env::split_paths(&path)
        .any(|p| p == dir || p.canonicalize_plain().is_ok_and(|c| c == dir_c))
}

/// Writes the launcher at `given` (see [`script_path`]) for `target` (see
/// [`target_executable`]). A file that is not a launcher script is only
/// replaced with `force`; the RustPHP executable itself never is.
pub fn install_for(given: Option<&Path>, target: &Path, force: bool) -> Result<Installed, String> {
    let path = script_path(given)?;
    let on_path = path.parent().is_some_and(dir_on_path);
    if path.is_dir() {
        return Err(format!("{} is a folder", path.display()));
    }
    let mut replaced = false;
    if path.exists() {
        if same_file(&path, target) {
            return Ok(Installed {
                path,
                target: target.to_path_buf(),
                replaced: false,
                already_installed: true,
                on_path,
                pstorm: None,
            });
        }
        if !is_launcher_script(&path) && !force {
            return Err(format!(
                "{} exists and is not a RustPHP launcher; use --force to replace it",
                path.display()
            ));
        }
        replaced = true;
    }
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    write_script(&dir, &path, target)?;
    // The pstorm shim accompanies a launcher under the standard name only, and never
    // replaces a file that is not a RustPHP launcher (e.g. another IDE's own pstorm).
    let pstorm = (path.file_name() == Some(std::ffi::OsStr::new(script_name())))
        .then(|| dir.join(shim_name()))
        .filter(|shim| !shim.exists() || (is_launcher_script(shim) && !same_file(shim, target)))
        .and_then(|shim| write_script(&dir, &shim, target).ok().map(|()| shim));
    Ok(Installed {
        path,
        target: target.to_path_buf(),
        replaced,
        already_installed: false,
        on_path,
        pstorm,
    })
}

fn is_launcher_script(path: &Path) -> bool {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b[..b.len().min(4096)]).contains(MARKER))
        .unwrap_or(false)
}

/// Writes the launcher script for `target` to `path` (in `dir`) atomically.
fn write_script(dir: &Path, path: &Path, target: &Path) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, script_text(target))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot make {} executable: {e}", tmp.display()));
        }
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", path.display()));
    }
    Ok(())
}

/// [`install_for`] this RustPHP.
pub fn install(given: Option<&Path>, force: bool) -> Result<Installed, String> {
    install_for(given, &target_executable()?, force)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_quote_the_executable() {
        let text = script_text(Path::new("/opt/it's here/rustphp"));
        assert!(text.contains(MARKER));
        if cfg!(unix) {
            assert!(text.starts_with("#!/bin/sh\n"));
            assert!(
                text.contains(r#"exec '/opt/it'\''s here/rustphp' "$@""#),
                "{text}"
            );
        }
    }

    #[test]
    fn paths_for_folders_and_files() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            script_path(Some(dir.path())).unwrap(),
            dir.path().join(script_name())
        );
        assert_eq!(
            script_path(Some(&dir.path().join("pstorm"))).unwrap(),
            dir.path().join("pstorm")
        );
        let trailing = format!(
            "{}{}",
            dir.path().join("new").display(),
            std::path::MAIN_SEPARATOR
        );
        assert_eq!(
            script_path(Some(Path::new(&trailing))).unwrap(),
            dir.path().join("new").join(script_name())
        );
        if let Some(p) = default_path() {
            assert!(
                p.ends_with(if cfg!(windows) {
                    "bin/rustphp.cmd"
                } else {
                    ".local/bin/rustphp"
                }),
                "{}",
                p.display()
            );
        }
    }

    #[test]
    fn installs_replaces_and_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("rustphp-bin");
        std::fs::write(&target, "binary").unwrap();
        let bin = dir.path().join("bin");
        let first = install_for(Some(&bin.join("")), &target, false).unwrap();
        assert_eq!(first.path, bin.join(script_name()));
        assert!(!first.replaced && !first.already_installed);
        let text = std::fs::read_to_string(&first.path).unwrap();
        assert!(text.contains(&target.display().to_string()), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&first.path).unwrap().permissions().mode() & 0o777,
                0o755
            );
            let out = std::process::Command::new(&first.path)
                .arg("--version")
                .output();
            assert!(
                out.is_err() || !out.unwrap().status.success(),
                "the fake target is not runnable"
            );
        }
        let again = install_for(Some(&bin), &target, false).unwrap();
        assert!(again.replaced);
        assert!(first.describe().starts_with("Created the launcher"));
        assert!(again.describe().starts_with("Updated the launcher"));
        // Somebody else's program is kept unless --force.
        let other = bin.join("other");
        std::fs::write(&other, "#!/bin/sh\necho hi\n").unwrap();
        assert!(install_for(Some(&other), &target, false)
            .unwrap_err()
            .contains("--force"));
        assert!(install_for(Some(&other), &target, true).unwrap().replaced);
        // The binary itself (scripts/install.sh) is never overwritten.
        let same = install_for(Some(&target), &target, true).unwrap();
        assert!(same.already_installed);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "binary");
        assert!(same.describe().contains("nothing to do"));
        assert!(install_for(Some(dir.path()), &target, false)
            .unwrap()
            .path
            .ends_with(script_name()));
    }

    #[test]
    fn standard_launcher_brings_a_pstorm_shim() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("rustphp-bin");
        std::fs::write(&target, "binary").unwrap();
        let bin = dir.path().join("bin");
        let done = install_for(Some(&bin.join("")), &target, false).unwrap();
        let shim = bin.join(shim_name());
        assert_eq!(done.pstorm.as_deref(), Some(shim.as_path()));
        let text = std::fs::read_to_string(&shim).unwrap();
        assert!(text.contains(MARKER) && text.contains(&target.display().to_string()));
        assert!(done
            .describe()
            .contains("conventional PHP IDE launcher name"));
        // Updating keeps it in step.
        assert!(install_for(Some(&bin), &target, false)
            .unwrap()
            .pstorm
            .is_some());
        // A custom launcher name gets no shim.
        let custom = install_for(Some(&bin.join("ide")), &target, false).unwrap();
        assert!(custom.pstorm.is_none());
        // Another program called pstorm (a real rustphp) is left alone.
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join(shim_name()), "#!/bin/sh\nexec rustphp \"$@\"\n").unwrap();
        let kept = install_for(Some(&other), &target, false).unwrap();
        assert!(kept.pstorm.is_none());
        assert!(std::fs::read_to_string(other.join(shim_name()))
            .unwrap()
            .contains("rustphp"));
    }
}
