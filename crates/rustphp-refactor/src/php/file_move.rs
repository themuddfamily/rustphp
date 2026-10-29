//! PSR-4 filename mismatch: preview one guarded, undoable in-project move.
use std::path::Path;

use super::{FileOp, PhpRefactoring, PhpWorkspace};

fn symlinked(path: &Path) -> bool {
    path.ancestors().any(|parent| {
        std::fs::symlink_metadata(parent).is_ok_and(|meta| meta.file_type().is_symlink())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::sync::Arc;

    #[test]
    fn previews_a_single_in_project_move_and_rejects_conflicts_or_unsaved_source() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let original = src.join("Old.php");
        let target = src.join("Box.php");
        let code = "<?php namespace App; class Box {}\n";
        std::fs::write(&original, code).unwrap();
        let source = MemorySource::new();
        source.insert(&original, code);
        let db = PhpDb::new(Arc::new(source));
        let files = vec![original.clone()];
        let roots = vec![super::super::Psr4Root {
            prefix: "App".into(),
            dir: src,
        }];
        let ws = PhpWorkspace {
            db: &db,
            files: &files,
            roots: &roots,
        };
        let plan = move_class_file(&ws, root, &original, "Box", false).unwrap();
        assert_eq!(
            plan.ops,
            vec![FileOp::Move(original.clone(), target.clone())]
        );
        assert!(move_class_file(&ws, root, &original, "Box", true).is_err());
        db.set_overlay(target.clone(), "<?php class Unsaved {}\n");
        assert!(move_class_file(&ws, root, &original, "Box", false).is_err());
        db.remove_overlay(&target);
        std::fs::write(&target, "<?php class Existing {}\n").unwrap();
        assert!(move_class_file(&ws, root, &original, "Box", false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn external_symlink_source_is_never_moved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let external = dir.path().join("Outside.php");
        let alias = src.join("Old.php");
        let code = "<?php namespace App; class Box {}\n";
        std::fs::write(&external, code).unwrap();
        std::os::unix::fs::symlink(&external, &alias).unwrap();
        let source = MemorySource::new();
        source.insert(&alias, code);
        let db = PhpDb::new(Arc::new(source));
        let files = vec![alias.clone()];
        let roots = vec![super::super::Psr4Root {
            prefix: "App".into(),
            dir: src,
        }];
        let ws = PhpWorkspace {
            db: &db,
            files: &files,
            roots: &roots,
        };
        assert!(move_class_file(&ws, &root, &alias, "Box", false).is_err());
        assert!(external.exists());
    }
}

pub fn move_class_file(
    ws: &PhpWorkspace<'_>,
    project_root: &Path,
    path: &Path,
    class_name: &str,
    unsaved: bool,
) -> Result<PhpRefactoring, String> {
    if unsaved {
        return Err("Save the modified PHP file before moving it".into());
    }
    if !ws.files.iter().any(|file| file == path) || !path.is_file() {
        return Err("Only saved project PHP files can be moved".into());
    }
    let model = ws
        .db
        .file_model(path)
        .ok_or("Cannot inspect the PHP file")?;
    if model.classes.len() != 1 || !model.functions.is_empty() {
        return Err("The file must declare exactly one class-like and no functions".into());
    }
    let class = &model.classes[0];
    if class.name != class_name || !super::is_identifier(class_name) {
        return Err("The class name changed; inspect the file again".into());
    }
    let target = path.with_file_name(format!("{class_name}.php"));
    if target == path || target.exists() || ws.db.text(&target).is_some() {
        return Err("The destination already exists or the file already has that name".into());
    }
    let roots = ws
        .roots
        .iter()
        .map(|root| (root.prefix.clone(), root.dir.clone()))
        .collect::<Vec<_>>();
    if !rustphp_semantic::php::create_guard::writable_target(path, Some(project_root), &roots, None)
        || !rustphp_semantic::php::create_guard::writable_target(
            &target,
            Some(project_root),
            &roots,
            None,
        )
        || symlinked(path)
        || symlinked(&target)
    {
        return Err("Cannot move a PHP file through an external or symlinked path".into());
    }
    Ok(PhpRefactoring {
        title: format!("Move PHP file to {class_name}.php"),
        ops: vec![FileOp::Move(path.to_path_buf(), target)],
        warnings: Vec::new(),
    })
}
