//! Ownership guard for PHP declarations generated from a usage. Paths are
//! resolved through existing ancestors so a missing destination under a
//! symlinked source root cannot escape the project unnoticed.
use rustphp_core::vfs::PlainCanonicalize as _;
use std::path::{Path, PathBuf};

fn resolved(path: &Path) -> Option<PathBuf> {
    let mut at = path;
    let mut missing = Vec::new();
    loop {
        match at.canonicalize_plain() {
            Ok(mut existing) => {
                for part in missing.into_iter().rev() {
                    existing.push(part);
                }
                return Some(existing);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // A dangling symlink is an existing filesystem entry, not a
                // new logical target. Reconstructing its name under the
                // parent would erase the unresolved physical destination.
                if std::fs::symlink_metadata(at).is_ok() {
                    return None;
                }
                missing.push(at.file_name()?.to_os_string());
                at = at.parent()?;
            }
            Err(_) => return None,
        }
    }
}

fn library_path(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| name == "vendor" || rustphp_core::php_names::is_stubs_dir(name))
    })
}

/// Whether `path` or one of its ancestors inside the outermost owning folder (the
/// project root or a configured source root containing it) is a symlink. Folders
/// above the owner are the user's own layout and are not refused: macOS places
/// temporary and many home paths below the `/var` -> `/private/var` symlink. A
/// path no owner contains is checked along every ancestor.
pub fn symlink_in_owned_path(
    path: &Path,
    project_root: Option<&Path>,
    configured_roots: &[(String, PathBuf)],
) -> bool {
    let owner = project_root
        .into_iter()
        .chain(configured_roots.iter().map(|(_, dir)| dir.as_path()))
        .filter(|owner| path.starts_with(owner))
        .min_by_key(|owner| owner.components().count());
    path.ancestors()
        .take_while(|ancestor| owner.is_none_or(|owner| ancestor.starts_with(owner)))
        .any(|ancestor| {
            std::fs::symlink_metadata(ancestor).is_ok_and(|meta| meta.file_type().is_symlink())
        })
}

/// Refuse writes into library/include paths and source-root symlinks escaping
/// the project. Explicit source/test roots outside a Composer root represent
/// attached project folders, not implicit include paths.
pub fn writable_target(
    path: &Path,
    project_root: Option<&Path>,
    configured_roots: &[(String, PathBuf)],
    vendor_dir: Option<&Path>,
) -> bool {
    if library_path(path) {
        return false;
    }
    let Some(target) = resolved(path) else {
        return false;
    };
    if vendor_dir.is_some_and(|dir| {
        path.starts_with(dir) || resolved(dir).is_some_and(|vendor| target.starts_with(vendor))
    }) {
        return false;
    }
    if let Some(root) = project_root {
        let Some(project) = resolved(root) else {
            return false;
        };
        if path.starts_with(root) && target.starts_with(&project) {
            return true;
        }
    }
    if configured_roots.iter().any(|(_, dir)| {
        let attached = project_root.is_none_or(|root| !dir.starts_with(root));
        attached
            && path.starts_with(dir)
            && resolved(dir).is_some_and(|owner| target.starts_with(owner))
    }) {
        return true;
    }
    // Standalone in-memory analysis has no project ownership metadata. Keep
    // existing local intent availability, but never offer known library paths.
    project_root.is_none() && configured_roots.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_external_include_paths_and_symlinked_project_roots() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let external = temp.path().join("external");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        std::fs::create_dir_all(project.join("src")).unwrap();
        assert!(writable_target(
            &project.join("src/Service.php"),
            Some(&project),
            &[],
            Some(&project.join("vendor"))
        ));
        assert!(!writable_target(
            &external.join("Included.php"),
            Some(&project),
            &[],
            Some(&project.join("vendor"))
        ));
        assert!(!writable_target(
            &project.join("vendor/Package.php"),
            Some(&project),
            &[],
            Some(&project.join("vendor"))
        ));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&external, project.join("linked")).unwrap();
            assert!(!writable_target(
                &project.join("linked/New.php"),
                Some(&project),
                &[("App".into(), project.join("linked"))],
                None
            ));
            std::os::unix::fs::symlink(external.join("Missing.php"), project.join("Dangling.php"))
                .unwrap();
            assert!(!writable_target(
                &project.join("Dangling.php"),
                Some(&project),
                &[],
                None
            ));
            std::os::unix::fs::symlink(external.join("missing-dir"), project.join("dangling-dir"))
                .unwrap();
            assert!(!writable_target(
                &project.join("dangling-dir/New.php"),
                Some(&project),
                &[],
                None
            ));
            std::fs::write(external.join("Old.php"), "<?php class Old {}\n").unwrap();
            std::os::unix::fs::symlink(external.join("Old.php"), project.join("Old.php")).unwrap();
            assert!(!writable_target(
                &project.join("Old.php"),
                Some(&project),
                &[],
                None
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_symlinks_inside_the_owning_folder_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir_all(real.join("project/src")).unwrap();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let project = alias.join("project");
        let file = project.join("src/A.php");
        assert!(!symlink_in_owned_path(&file, Some(&project), &[]));
        assert!(!symlink_in_owned_path(
            &file,
            None,
            &[("App".into(), project.join("src"))]
        ));
        assert!(symlink_in_owned_path(&file, None, &[]));
        std::os::unix::fs::symlink(dir.path(), project.join("linked")).unwrap();
        assert!(symlink_in_owned_path(
            &project.join("linked/B.php"),
            Some(&project),
            &[]
        ));
    }
}
