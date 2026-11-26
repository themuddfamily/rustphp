//! PHP trust rules (roadmap "PHP trust rules", P2). An untrusted project
//! (safe mode) must not get to run its own code before the user trusts it:
//!
//! * Composer (scripts, plugins, a project-local `composer.phar`): the IDE's
//!   Composer entry points check safe mode (`rustphp-ui` Composer tool window,
//!   composer.json gutter, Composer script run configurations).
//! * `php` probes of project-local binaries ([`may_run_interpreter`]).
//! * Quality tools from `vendor/bin` ([`quality_tool`]).
//! * `.rustphp.meta.php`-driven code insight ([`meta_files`]).
//!
//! Every function takes `trusted` explicitly so the rule is decided by the
//! caller's trust state, never by a default.

use std::path::{Component, Path, PathBuf};

use super::{InterpreterScope, PhpInterpreter, PhpTarget};

/// Why an untrusted project's interpreter is not run.
pub const UNTRUSTED_INTERPRETER: &str =
    "Safe mode: this interpreter belongs to the untrusted project (File → Trust Project)";

/// `path` (relative paths count from `root`) lies inside the project.
pub fn is_project_local(path: &Path, root: &Path) -> bool {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let normal = |p: &Path| {
        let mut out = PathBuf::new();
        for component in p.components() {
            match component {
                Component::ParentDir => {
                    out.pop();
                }
                Component::CurDir => {}
                other => out.push(other),
            }
        }
        out
    };
    let (path, root) = (normal(&joined), normal(root));
    if path.starts_with(&root) {
        return true;
    }
    // Symbolic links (`/tmp` → `/private/tmp`) resolve when both exist.
    match (path.canonicalize(), root.canonicalize()) {
        (Ok(path), Ok(root)) => path.starts_with(root),
        _ => false,
    }
}

/// Whether the IDE may run `interpreter` (probe it, show phpinfo) for the
/// project at `root`. Trusted projects run anything. Untrusted ones only
/// run a shared local interpreter outside the project: not one stored in
/// the project, not a binary inside it, and not a remote target (Docker
/// Compose, Vagrant and Docker use the project's files and configuration).
pub fn may_run_interpreter(
    interpreter: &PhpInterpreter,
    root: &Path,
    trusted: bool,
) -> Result<(), &'static str> {
    if trusted {
        return Ok(());
    }
    let local = matches!(interpreter.target, PhpTarget::Local);
    if !local
        || interpreter.scope == InterpreterScope::Project
        || is_project_local(Path::new(&interpreter.php), root)
        || interpreter
            .config_file
            .as_deref()
            .is_some_and(|ini| is_project_local(Path::new(ini), root))
    {
        return Err(UNTRUSTED_INTERPRETER);
    }
    Ok(())
}

/// A quality tool (`phpstan`, `phpcs`, `php-cs-fixer`, `psalm`, `phpmd`, …)
/// installed by Composer: `vendor/bin/<name>` (`<name>.bat` on Windows).
/// `None` in an untrusted project: those are the project's own scripts, and
/// the tools load the project's configuration and bootstrap files anyway.
pub fn quality_tool(root: &Path, name: &str, trusted: bool) -> Option<PathBuf> {
    if !trusted || name.is_empty() || name.contains(['/', '\\']) || name == ".." {
        return None;
    }
    let bin = root.join("vendor").join("bin");
    let candidates = if cfg!(windows) {
        vec![bin.join(format!("{name}.bat")), bin.join(name)]
    } else {
        vec![bin.join(name)]
    };
    candidates.into_iter().find(|path| path.is_file())
}

/// The metadata files whose `override()`/`expectedArguments()` directives
/// drive completion and type inference: a `.rustphp.meta.php` file, or every
/// `*.php` in a `.rustphp.meta.php/` directory, sorted. The metadata file name
/// that generated helpers ship (see `rustphp_core::php_names`) is read too,
/// after RustPHP's own. None for an untrusted project, so its metadata cannot
/// steer code insight before trust.
pub fn meta_files(root: &Path, trusted: bool) -> Vec<PathBuf> {
    if !trusted {
        return Vec::new();
    }
    let mut metas: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(rustphp_core::php_names::is_meta_file_name)
        })
        .map(|entry| entry.path())
        .collect();
    // RustPHP's own name first, then the vendor one.
    metas.sort_by_key(|path| {
        (
            path.file_name() != Some(std::ffi::OsStr::new(rustphp_core::php_names::META_FILE)),
            path.clone(),
        )
    });
    let mut out = Vec::new();
    for meta in metas {
        if meta.is_file() {
            out.push(meta);
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&meta)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|e| e == "php"))
            .collect();
        files.sort();
        out.extend(files);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(root: &Path, name: &str) -> PathBuf {
        let bin = root.join("vendor/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = bin.join(if cfg!(windows) {
            format!("{name}.bat")
        } else {
            name.to_owned()
        });
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        path
    }

    #[test]
    fn project_local_paths() {
        let root = Path::new("/work/app");
        assert!(is_project_local(Path::new("/work/app/bin/php"), root));
        assert!(is_project_local(Path::new("bin/php"), root));
        assert!(is_project_local(Path::new("./vendor/bin/../bin/php"), root));
        assert!(!is_project_local(Path::new("/usr/bin/php"), root));
        assert!(!is_project_local(Path::new("../other/php"), root));
        assert!(!is_project_local(Path::new("/work/application/php"), root));
    }

    #[test]
    fn untrusted_projects_only_run_shared_interpreters_outside_the_project() {
        let root = Path::new("/work/app");
        let system = PhpInterpreter::local("PHP 8.4", "/usr/bin/php8.4");
        let bundled = PhpInterpreter::local("Bundled", "/work/app/tools/php");
        let relative = PhpInterpreter::local("Relative", "tools/php");
        let mut stored = system.clone();
        stored.scope = InterpreterScope::Project;
        let mut ini = system.clone();
        ini.config_file = Some("/work/app/php.ini".into());
        let mut docker = system.clone();
        docker.target = PhpTarget::Docker(Default::default());
        assert_eq!(may_run_interpreter(&system, root, false), Ok(()));
        for refused in [&bundled, &relative, &stored, &ini, &docker] {
            assert_eq!(
                may_run_interpreter(refused, root, false),
                Err(UNTRUSTED_INTERPRETER),
                "{}",
                refused.name
            );
            assert_eq!(may_run_interpreter(refused, root, true), Ok(()));
        }
    }

    #[test]
    fn vendor_bin_quality_tools_need_trust() {
        let dir = tempfile::tempdir().unwrap();
        let phpstan = tool(dir.path(), "phpstan");
        assert_eq!(quality_tool(dir.path(), "phpstan", true), Some(phpstan));
        assert_eq!(quality_tool(dir.path(), "phpstan", false), None);
        assert_eq!(quality_tool(dir.path(), "phpcs", true), None);
        assert_eq!(quality_tool(dir.path(), "../bin/phpstan", true), None);
    }

    #[test]
    fn rustphp_meta_needs_trust() {
        let dir = tempfile::tempdir().unwrap();
        assert!(meta_files(dir.path(), true).is_empty());
        let file = dir.path().join(".rustphp.meta.php");
        std::fs::write(&file, "<?php namespace RUSTPHP_META;\n").unwrap();
        assert_eq!(meta_files(dir.path(), true), vec![file.clone()]);
        assert!(meta_files(dir.path(), false).is_empty());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        for name in ["b.php", "a.php", "notes.txt"] {
            std::fs::write(file.join(name), "<?php\n").unwrap();
        }
        assert_eq!(
            meta_files(dir.path(), true),
            vec![file.join("a.php"), file.join("b.php")]
        );
        assert!(meta_files(dir.path(), false).is_empty());
    }
}
