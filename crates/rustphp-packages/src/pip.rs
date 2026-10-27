//! Python-only pip installation and upgrade operations.

use std::path::Path;
use std::process::Command;

use anyhow::{bail, Result};

pub use crate::task::{PackageTask as PipTask, PackageTaskKind as PipTaskKind};

fn spawn(kind: PipTaskKind, interpreter: &Path, args: &[String]) -> Result<PipTask> {
    crate::python_managers()?;
    let manager = crate::package_manager(interpreter);
    let (cmd, command_line) = match &manager {
        crate::PackageManager::Uv { exe } => {
            let uv_args = crate::uv_pip_args(interpreter, args);
            let line = std::iter::once(exe.display().to_string())
                .chain(uv_args.iter().cloned())
                .collect::<Vec<_>>()
                .join(" ");
            let mut c = Command::new(exe);
            c.args(&uv_args);
            (c, line)
        }
        crate::PackageManager::Pip => {
            let mut c = rustphp_core::interpreter_launch::interpreter_command(interpreter);
            c.arg("-u").arg("-m").arg("pip");
            c.args(args);
            c.arg("--no-input");
            let line = std::iter::once(interpreter.display().to_string())
                .chain(["-m".to_string(), "pip".to_string()])
                .chain(args.iter().cloned())
                .chain(["--no-input".to_string()])
                .collect::<Vec<_>>()
                .join(" ");
            (c, line)
        }
    };
    PipTask::spawn_command(kind, cmd, command_line)
}

fn non_empty(s: &str, what: &str) -> Result<String> {
    let s = s.trim();
    if s.is_empty() {
        bail!("empty {what}");
    }
    Ok(s.to_string())
}

/// pip's PEP 668 refusal ("externally-managed-environment"): the interpreter
/// is a distro-managed one; retry with `--break-system-packages` or use a venv.
pub fn is_externally_managed_error(output_lines: &[String]) -> bool {
    output_lines
        .iter()
        .any(|l| l.contains("externally-managed-environment"))
}

/// The pip flag that overrides the PEP 668 refusal.
pub const BREAK_SYSTEM_PACKAGES: &str = "--break-system-packages";

/// `pip install <spec> [extra args]`, e.g. spec `requests>=2` or `./path`.
pub fn install(interpreter: &Path, spec: &str, extra_args: &[String]) -> Result<PipTask> {
    let spec = non_empty(spec, "package specification")?;
    let mut args = vec!["install".to_string(), "--progress-bar".into(), "off".into()];
    args.extend(extra_args.iter().cloned());
    args.push(spec.clone());
    spawn(PipTaskKind::Install { spec }, interpreter, &args)
}

/// `pip uninstall -y <name>`.
pub fn uninstall(interpreter: &Path, name: &str) -> Result<PipTask> {
    uninstall_with(interpreter, name, &[])
}

/// `pip uninstall -y <name> [extra args]` (e.g. `--break-system-packages`).
pub fn uninstall_with(interpreter: &Path, name: &str, extra_args: &[String]) -> Result<PipTask> {
    let name = non_empty(name, "package name")?;
    let mut args = vec!["uninstall".to_string(), "-y".into()];
    args.extend(extra_args.iter().cloned());
    args.push(name.clone());
    spawn(PipTaskKind::Uninstall { name }, interpreter, &args)
}

/// `pip install --upgrade <name>`.
pub fn upgrade(interpreter: &Path, name: &str) -> Result<PipTask> {
    upgrade_with(interpreter, name, &[])
}

/// `pip install --upgrade <name> [extra args]`.
pub fn upgrade_with(interpreter: &Path, name: &str, extra_args: &[String]) -> Result<PipTask> {
    let name = non_empty(name, "package name")?;
    let mut args = vec![
        "install".to_string(),
        "--upgrade".into(),
        "--progress-bar".into(),
        "off".into(),
    ];
    args.extend(extra_args.iter().cloned());
    args.push(name.clone());
    spawn(PipTaskKind::Upgrade { name }, interpreter, &args)
}

/// `pip install -r <path>`.
pub fn install_requirements(interpreter: &Path, path: &Path) -> Result<PipTask> {
    install_requirements_with(interpreter, path, &[])
}

/// `pip install -r <path> [extra args]`.
pub fn install_requirements_with(
    interpreter: &Path,
    path: &Path,
    extra_args: &[String],
) -> Result<PipTask> {
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    let mut args = vec!["install".to_string(), "--progress-bar".into(), "off".into()];
    args.extend(extra_args.iter().cloned());
    args.push("-r".into());
    args.push(path.display().to_string());
    spawn(
        PipTaskKind::InstallRequirements {
            path: path.to_path_buf(),
        },
        interpreter,
        &args,
    )
}
