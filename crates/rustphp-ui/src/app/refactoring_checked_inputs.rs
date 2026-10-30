//! Planning inputs are checked against retained snapshots, never a separate preflight read.
use super::*;

pub(super) fn check_planning_inputs(
    inputs: &BTreeMap<PathBuf, Option<String>>,
    baselines: &BTreeMap<PathBuf, Baseline>,
) -> Result<(), String> {
    for (path, expected) in inputs {
        let actual = baselines
            .get(path)
            .ok_or_else(|| format!("{}: missing planning snapshot", path.display()))?;
        let matches = match expected {
            Some(text) => actual.text.as_ref() == Some(text),
            None => {
                actual.document.is_none() && actual.metadata.is_none() && actual.bytes.is_none()
            }
        };
        if !matches {
            return Err(format!(
                "{} changed since planning; rebuild the refactoring",
                path.display()
            ));
        }
    }
    Ok(())
}

impl IdeApp {
    pub(super) fn capture_checked_inputs(
        &self,
        ops: &[FileOp],
        inputs: &BTreeMap<PathBuf, Option<String>>,
    ) -> Result<BTreeMap<PathBuf, Baseline>, String> {
        let mut baselines = BTreeMap::new();
        if inputs.is_empty() {
            return Ok(baselines);
        }
        for path in refactor_ui::file_op_paths(ops)
            .into_iter()
            .chain(inputs.keys().cloned())
        {
            if baselines.contains_key(&path) {
                continue;
            }
            let tab = self
                .tabs
                .iter()
                .find(|tab| tab.state.path.as_ref() == Some(&path));
            let bytes = disk_bytes(&path)?;
            let text = match tab {
                Some(tab) => Some(tab.state.doc.text()),
                None => bytes
                    .as_ref()
                    .map(|bytes| {
                        rustphp_text::Encoding::decode_for_path(
                            bytes,
                            &path,
                            self.encoding_override(&path)?,
                        )
                        .map(|(text, _)| text)
                        .map_err(|error| format!("{}: {error}", path.display()))
                    })
                    .transpose()?,
            };
            baselines.insert(
                path.clone(),
                Baseline {
                    text,
                    document: tab.map(|tab| (tab.state.doc.identity(), tab.state.doc.version())),
                    bytes,
                    metadata: metadata(&path),
                },
            );
        }
        check_planning_inputs(inputs, &baselines)?;
        Ok(baselines)
    }

    pub(super) fn revalidate_checked_inputs(
        &self,
        baselines: &BTreeMap<PathBuf, Baseline>,
        group: &UndoGroup,
    ) -> Result<(), String> {
        for (path, baseline) in baselines {
            let tab = self
                .tabs
                .iter()
                .find(|tab| tab.state.path.as_ref() == Some(path));
            if tab.map(|tab| (tab.state.doc.identity(), tab.state.doc.version()))
                != baseline.document
                || metadata(path) != baseline.metadata
                || disk_bytes(path)? != baseline.bytes
            {
                return Err(format!(
                    "{} changed while capturing refactoring inputs",
                    path.display()
                ));
            }
            // Ensure Undo and planning share the same bytes, including files captured recursively.
            if let Some((_, before, _)) = group.disk.iter().find(|(p, _, _)| p == path) {
                if baseline.bytes.as_ref() != Some(before) {
                    return Err(format!("{} changed while capturing Undo", path.display()));
                }
            }
            if let Some(fs) = &group.filesystem {
                if fs.roots.iter().any(|root| path.starts_with(root)) {
                    let captured = match fs.before.get(path) {
                        Some(FsNode::File(bytes, _)) => Some(bytes),
                        _ => None,
                    };
                    if captured != baseline.bytes.as_ref() {
                        return Err(format!("{} changed while capturing Undo", path.display()));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Exact operation roots, deliberately excluding missing parents and future operations.
/// Empty directories created for an operation may remain after a failed transaction.
pub(super) fn capture_owned_write(
    op: &FileOp,
    open: bool,
) -> Result<Option<FilesystemUndo>, String> {
    if open && matches!(op, FileOp::Edit(_, _)) {
        return Ok(None);
    }
    let roots = refactor_ui::file_op_paths(std::slice::from_ref(op));
    let before = capture_tree(&roots)?;
    // Until a successful write has a retained poststate, only the original state
    // is safe to claim. A partial failed write is preserved and reported.
    Ok(Some(FilesystemUndo {
        roots,
        after: before.clone(),
        before,
    }))
}

pub(super) fn rollback_owned_writes(writes: &[FilesystemUndo]) -> Result<(), String> {
    let mut errors = Vec::new();
    for write in writes.iter().rev() {
        if let Err(error) = write.restore() {
            errors.push(error);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app() -> IdeApp {
        IdeApp::new(Settings::default(), None)
    }
    #[test]
    fn stale_open_planning_source_and_unsaved_target_are_refused() {
        let mut app = app();
        let path = PathBuf::from("/checked-input.php");
        let mut editor = EditorState::from_text("<?php $new = 1;", Language::Php);
        editor.path = Some(path.clone());
        app.push_tab(editor);
        for expected in [Some("<?php $old = 1;".into()), None] {
            let inputs = BTreeMap::from([(path.clone(), expected)]);
            assert!(app.capture_checked_inputs(&[], &inputs).is_err());
            assert!(!app
                .apply_file_ops_atomically_with_inputs(vec![], "Move", &inputs)
                .is_empty());
            app.preview_file_ops_with_inputs(vec![], "Move", &inputs);
            assert!(!matches!(app.dialog, Dialog::RefactoringPreview(_)));
        }
    }
    #[test]
    fn absence_requires_no_filesystem_entry_and_text_is_exact() {
        let path = PathBuf::from("composer.json");
        let baseline = Baseline {
            text: Some("{}".into()),
            document: None,
            bytes: Some(b"{}".to_vec()),
            metadata: None,
        };
        let baselines = BTreeMap::from([(path.clone(), baseline)]);
        assert!(
            check_planning_inputs(&BTreeMap::from([(path.clone(), None)]), &baselines).is_err()
        );
        assert!(check_planning_inputs(
            &BTreeMap::from([(path.clone(), Some("[]".into()))]),
            &baselines
        )
        .is_err());
        assert!(
            check_planning_inputs(&BTreeMap::from([(path, Some("{}".into()))]), &baselines).is_ok()
        );
    }
    #[test]
    fn captured_manifest_and_new_target_races_are_detected() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("composer.json");
        let target = dir.path().join("new.php");
        std::fs::write(&manifest, "{}").unwrap();
        let mut app = app();
        let inputs = BTreeMap::from([
            (manifest.clone(), Some("{}".into())),
            (target.clone(), None),
        ]);
        let ops = vec![FileOp::Create(target.clone(), "<?php".into())];
        app.preview_file_ops_with_inputs(ops.clone(), "Move", &inputs);
        let Dialog::RefactoringPreview(state) = std::mem::replace(&mut app.dialog, Dialog::None)
        else {
            panic!("preview");
        };
        std::fs::write(&manifest, "[]").unwrap();
        assert!(app.refactoring_baselines_current(&state).is_err());
        assert!(!app
            .apply_file_ops_atomically_with_inputs(ops.clone(), "Move", &inputs)
            .is_empty());
        assert!(!target.exists());
        std::fs::write(&manifest, "{}").unwrap();
        std::fs::write(&target, "external").unwrap();
        assert!(app.refactoring_baselines_current(&state).is_err());
        assert!(!app
            .apply_file_ops_atomically_with_inputs(ops, "Move", &inputs)
            .is_empty());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "external");
    }
    #[test]
    fn checked_multifile_apply_keeps_atomic_workspace_undo() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.php");
        let manifest = dir.path().join("composer.json");
        let target = dir.path().join("target.php");
        std::fs::write(&source, "<?php old();").unwrap();
        std::fs::write(&manifest, "{}").unwrap();
        let inputs = BTreeMap::from([
            (source.clone(), Some("<?php old();".into())),
            (manifest.clone(), Some("{}".into())),
            (target.clone(), None),
        ]);
        let mut app = app();
        let ops = vec![
            FileOp::Edit(
                manifest.clone(),
                vec![(
                    TextRange::new(TextSize::new(0), TextSize::new(2)),
                    "[]".into(),
                )],
            ),
            FileOp::Move(source.clone(), target.clone()),
        ];
        assert!(app
            .apply_file_ops_atomically_with_inputs(ops, "Move", &inputs)
            .is_empty());
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), "[]");
        assert!(app.undo_workspace_refactoring(0));
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), "{}");
        assert!(source.exists());
        assert!(!target.exists());
    }
    #[test]
    fn undecodable_closed_inputs_are_refused_without_writes() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("composer.json");
        std::fs::write(&source, [0xff, 0xfe, 0xff]).unwrap();
        let mut app = app();
        let inputs = BTreeMap::from([(source.clone(), Some("{}".into()))]);
        assert!(!app
            .apply_file_ops_atomically_with_inputs(vec![], "Move", &inputs)
            .is_empty());
        assert_eq!(std::fs::read(source).unwrap(), [0xff, 0xfe, 0xff]);
    }
    #[test]
    fn declared_php_codec_is_used_for_planning_and_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.php");
        let codec = rustphp_text::Encoding::Legacy(rustphp_text::LegacyCodec::Iso8859_15);
        let source = "<?php declare(encoding='ISO-8859-15'); legacy('€');";
        std::fs::write(&path, codec.encode(source).unwrap()).unwrap();
        let inputs = BTreeMap::from([(path.clone(), Some(source.into()))]);
        let mut app = app();
        let offset = source.find("legacy").unwrap() as u32;
        let ops = vec![FileOp::Edit(
            path.clone(),
            vec![(
                TextRange::new(TextSize::new(offset), TextSize::new(offset + 6)),
                "modern".into(),
            )],
        )];
        assert!(app
            .apply_file_ops_atomically_with_inputs(ops, "Rename", &inputs)
            .is_empty());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            codec.encode(&source.replace("legacy", "modern")).unwrap()
        );
    }
    #[test]
    fn later_foreign_manifest_and_target_survive_owned_write_rollback() {
        for future_exists in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let owned = dir.path().join("first.php");
            let future = dir.path().join(if future_exists {
                "composer.json"
            } else {
                "next.php"
            });
            std::fs::write(&owned, "<?php old();").unwrap();
            if future_exists {
                std::fs::write(&future, "{}").unwrap();
            }
            let mut app = app();
            let op = FileOp::Edit(
                owned.clone(),
                vec![(
                    TextRange::new(TextSize::new(6), TextSize::new(9)),
                    "new".into(),
                )],
            );
            let next = if future_exists {
                FileOp::Edit(future.clone(), vec![])
            } else {
                FileOp::Create(future.clone(), "<?php".into())
            };
            let ops = vec![op.clone(), next];
            let inputs = BTreeMap::from([
                (owned.clone(), Some("<?php old();".into())),
                (future.clone(), future_exists.then(|| "{}".into())),
            ]);
            let mut baselines = app.capture_checked_inputs(&ops, &inputs).unwrap();
            let group = app.capture_refactoring_group(&ops).unwrap();
            let mut write = capture_owned_write(&op, false).unwrap().unwrap();
            app.apply_refactoring_operation(&op, "Move").unwrap();
            write.finish().unwrap();
            baselines.remove(&owned);
            // Deterministic external change after the first owned write, before the next op.
            std::fs::write(&future, "foreign bytes").unwrap();
            assert!(app.revalidate_checked_inputs(&baselines, &group).is_err());
            rollback_owned_writes(&[write]).unwrap();
            assert_eq!(std::fs::read_to_string(&owned).unwrap(), "<?php old();");
            assert_eq!(std::fs::read_to_string(&future).unwrap(), "foreign bytes");
        }
    }
    #[test]
    fn rollback_preserves_foreign_changes_to_a_completed_owned_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owned.php");
        std::fs::write(&path, "before").unwrap();
        let op = FileOp::Edit(path.clone(), vec![]);
        let mut write = capture_owned_write(&op, false).unwrap().unwrap();
        std::fs::write(&path, "owned poststate").unwrap();
        write.finish().unwrap();
        std::fs::write(&path, "later foreign poststate").unwrap();
        assert!(rollback_owned_writes(&[write]).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "later foreign poststate"
        );
    }
    #[test]
    fn failed_partial_create_is_not_claimed_without_a_proven_poststate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.php");
        let op = FileOp::Create(path.clone(), "complete".into());
        let write = capture_owned_write(&op, false).unwrap().unwrap();
        std::fs::write(&path, "partial or foreign").unwrap();
        assert!(rollback_owned_writes(&[write]).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "partial or foreign");
    }
    #[test]
    fn undo_capture_cannot_accept_a_different_planning_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.php");
        std::fs::write(&path, "<?php old();").unwrap();
        let inputs = BTreeMap::from([(path.clone(), Some("<?php old();".into()))]);
        let app = app();
        let ops = vec![FileOp::Edit(path.clone(), vec![])];
        let baselines = app.capture_checked_inputs(&ops, &inputs).unwrap();
        std::fs::write(&path, "<?php new();").unwrap();
        let group = app.capture_refactoring_group(&ops).unwrap();
        assert!(app.revalidate_checked_inputs(&baselines, &group).is_err());
        // Restoring the planning bytes still cannot validate the different Undo bytes.
        std::fs::write(&path, "<?php old();").unwrap();
        assert!(app.revalidate_checked_inputs(&baselines, &group).is_err());
    }
}
