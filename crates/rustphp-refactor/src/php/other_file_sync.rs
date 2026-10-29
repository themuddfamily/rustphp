//! Filename-driven class rename. Planning never publishes files.
use super::super::{
    occurrences::Symbol,
    rename::{rename_symbol, RenameOptions},
    FileOp, PhpRefactoring, PhpWorkspace,
};
use std::path::{Component, Path};

/// `None` deliberately retains a plain file rename: extension changes, mismatched
/// names and files with multiple declarations must not rename unrelated symbols.
/// A matching saved single-class-like file returns one semantic edit/move plan.
pub fn rename_file_with_class(
    ws: &PhpWorkspace<'_>,
    project_root: &Path,
    path: &Path,
    target: &Path,
    unsaved: bool,
) -> Result<Option<PhpRefactoring>, String> {
    if path.extension().is_none_or(|e| e != "php")
        || target.extension().is_none_or(|e| e != "php")
        || path.is_dir()
    {
        return Ok(None);
    }
    if path.parent() != target.parent()
        || target.file_name().is_none()
        || target
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("File rename requires a sibling filename".into());
    }
    if path == target {
        return Err("The file already has that name".into());
    }
    let model = ws
        .db
        .file_model(path)
        .ok_or("Cannot inspect the PHP file")?;
    if model.classes.len() != 1 || !model.functions.is_empty() || !model.constants.is_empty() {
        return Ok(None);
    }
    let class = &model.classes[0];
    if path.file_stem().and_then(|s| s.to_str()) != Some(class.name.as_str()) {
        return Ok(None);
    }
    if unsaved {
        return Err(
            "Save the modified PHP file before synchronizing its filename and class".into(),
        );
    }
    if !ws.files.iter().any(|p| p == path) || !path.is_file() {
        return Err("Only saved project PHP files can synchronize a class name".into());
    }
    let disk =
        std::fs::read_to_string(path).map_err(|_| "Cannot verify the saved PHP source as UTF-8")?;
    if ws.db.text(path).as_deref() != Some(disk.as_str()) {
        return Err("The PHP source changed since planning; save and rebuild the rename".into());
    }
    let new = target
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Invalid PHP filename")?;
    if !super::super::is_identifier(new) || super::super::is_reserved_class_name(new) {
        return Err("The PHP filename must be a valid class name".into());
    }
    let new_fqn = class
        .fqn
        .rsplit_once('\\')
        .map_or_else(|| new.to_string(), |(ns, _)| format!("{ns}\\{new}"));
    if !new_fqn.eq_ignore_ascii_case(&class.fqn) && ws.db.class(&new_fqn).is_some() {
        return Err(format!("Class {new_fqn} already exists"));
    }
    if target.exists() || ws.files.iter().any(|p| p == target) || ws.db.text(target).is_some() {
        return Err("The destination already exists, including an open unsaved destination".into());
    }
    let roots: Vec<_> = ws
        .roots
        .iter()
        .map(|r| (r.prefix.clone(), r.dir.clone()))
        .collect();
    for candidate in [path, target] {
        if candidate
            .ancestors()
            .any(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
            || !rustphp_semantic::php::create_guard::writable_target(
                candidate,
                Some(project_root),
                &roots,
                None,
            )
        {
            return Err("Cannot rename through an external, excluded or symlinked path".into());
        }
    }
    let mut plan = rename_symbol(
        ws,
        &Symbol::Class {
            fqn: class.fqn.clone(),
        },
        new,
        RenameOptions {
            rename_file: false,
            in_strings: true,
            ..Default::default()
        },
    )?;
    if !plan.warnings.is_empty() {
        return Err(plan.warnings.join("\n"));
    }
    plan.ops
        .push(FileOp::Move(path.to_path_buf(), target.to_path_buf()));
    plan.title = format!("Rename PHP file and class to {new}");
    Ok(Some(plan))
}

#[cfg(test)]
#[path = "other_file_sync_tests.rs"]
mod tests;
