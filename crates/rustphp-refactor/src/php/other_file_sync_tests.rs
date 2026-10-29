use super::super::super::{apply_edits, Psr4Root};
use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::PathBuf, sync::Arc};

#[test]
fn filename_plan_renames_class_import_doc_and_usage_in_one_move() {
    for keyword in ["class", "interface", "trait", "enum"] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Before.php");
        let usage = dir.path().join("use.php");
        let code = format!("<?php namespace App; {keyword} Before {{}}");
        let uses =
            "<?php namespace Client; use App\\Before; /** @var Before $v */ $v = new Before();";
        std::fs::write(&file, &code).unwrap();
        std::fs::write(&usage, uses).unwrap();
        let source = MemorySource::new();
        source.insert(&file, code.as_str());
        source.insert(&usage, uses);
        let db = PhpDb::new(Arc::new(source));
        let files = vec![file.clone(), usage.clone()];
        let roots = vec![Psr4Root {
            prefix: "App".into(),
            dir: dir.path().to_path_buf(),
        }];
        let ws = PhpWorkspace {
            db: &db,
            files: &files,
            roots: &roots,
        };
        let target = dir.path().join("After.php");
        let result = rename_file_with_class(&ws, dir.path(), &file, &target, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            result
                .ops
                .iter()
                .filter(|op| matches!(op, FileOp::Move(..)))
                .count(),
            1
        );
        assert!(result.ops.contains(&FileOp::Move(file.clone(), target)));
        assert!(apply_edits(&code, &result.edits_for(&file)).contains(&format!("{keyword} After")));
        let changed = apply_edits(uses, &result.edits_for(&usage));
        assert!(changed.contains("use App\\After"), "{changed}");
        assert!(changed.contains("new After()"), "{changed}");
        assert!(changed.contains("@var After"), "{changed}");
        assert!(file.exists()); // Planning never publishes.
    }
}

#[test]
fn mismatch_multiple_declarations_and_extension_change_are_plain_renames() {
    for code in [
        "<?php class Different {}",
        "<?php class Before {} class Other {}",
        "<?php class Before {} function unrelated() {}",
        "<?php class Before {} const FLAG = 1;",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Before.php");
        std::fs::write(&file, code).unwrap();
        let source = MemorySource::new();
        source.insert(&file, code);
        let db = PhpDb::new(Arc::new(source));
        let files = vec![file.clone()];
        let roots = vec![Psr4Root {
            prefix: String::new(),
            dir: dir.path().to_path_buf(),
        }];
        let ws = PhpWorkspace {
            db: &db,
            files: &files,
            roots: &roots,
        };
        assert!(rename_file_with_class(
            &ws,
            dir.path(),
            &file,
            &dir.path().join("After.php"),
            false
        )
        .unwrap()
        .is_none());
        assert!(rename_file_with_class(
            &ws,
            dir.path(),
            &file,
            &dir.path().join("After.txt"),
            false
        )
        .unwrap()
        .is_none());
    }
}

#[test]
fn refuses_unsaved_stale_invalid_and_open_destination_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Before.php");
    let target = dir.path().join("After.php");
    let code = "<?php class Before {}";
    std::fs::write(&file, code).unwrap();
    let source = MemorySource::new();
    source.insert(&file, code);
    let db = PhpDb::new(Arc::new(source));
    let files = vec![file.clone()];
    let roots = vec![Psr4Root {
        prefix: String::new(),
        dir: dir.path().to_path_buf(),
    }];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &roots,
    };
    assert!(rename_file_with_class(&ws, dir.path(), &file, &target, true).is_err());
    for bad in [
        PathBuf::from("/outside/After.php"),
        dir.path().join("not-valid.php"),
        dir.path().join("class.php"),
    ] {
        assert!(rename_file_with_class(&ws, dir.path(), &file, &bad, false).is_err());
    }
    db.set_overlay(target.clone(), "<?php // open target");
    assert!(rename_file_with_class(&ws, dir.path(), &file, &target, false).is_err());
    db.remove_overlay(&target);
    std::fs::write(&file, "<?php class Before { public $changed; }").unwrap();
    assert!(rename_file_with_class(&ws, dir.path(), &file, &target, false).is_err());
}
