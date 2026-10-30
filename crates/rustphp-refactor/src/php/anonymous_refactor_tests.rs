use crate::php::{
    self,
    rename::{rename, rename_target, RenameOptions},
    FileOp, PhpWorkspace,
};
use rustphp_core::TextSize;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
#[test]
fn anonymous_class_identity_is_not_a_class_rename_copy_or_namespace_move_target() {
    let code =
        "<?php class Outer{public function create(){return new class{public function local(){}};}}";
    let source = MemorySource::new();
    source.insert("/p/main.php", code);
    let db = PhpDb::new(Arc::new(source));
    let files = vec![PathBuf::from("/p/main.php")];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let at = TextSize::new((code.find("new class").unwrap() + 4) as u32);
    assert!(rename_target(&ws, Path::new("/p/main.php"), at).is_none());
    assert!(
        php::movement::move_class(&ws, Path::new("/p/main.php"), at, "Destination")
            .unwrap_err()
            .contains("Anonymous")
    );
    assert!(
        php::other::copy_class(&ws, Path::new("/p/main.php"), at, "Copy", None)
            .unwrap_err()
            .contains("Anonymous")
    );
}
#[test]
fn physical_method_rename_remains_safe_and_distinguishes_case_sensitive_source_paths() {
    let code="<?php $value=new class{public function ping():int{return 1;}public function run(){return $this->ping();}};$value->ping();";
    let source = MemorySource::new();
    for file in ["/p/A.php", "/p/a.php"] {
        source.insert(file, code);
    }
    let db = PhpDb::new(Arc::new(source));
    let files = vec![PathBuf::from("/p/A.php"), PathBuf::from("/p/a.php")];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let at = TextSize::new(code.find("ping").unwrap() as u32);
    let plan = rename(
        &ws,
        Path::new("/p/A.php"),
        at,
        "pong",
        RenameOptions::default(),
    )
    .unwrap();
    assert!(plan.warnings.iter().all(|w| !w.contains('\0')));
    let mut count = 0;
    for op in &plan.ops {
        if let FileOp::Edit(path, edits) = op {
            assert_eq!(path, Path::new("/p/A.php"));
            let updated = php::apply_edits(code, edits);
            assert_eq!(updated.matches("pong").count(), 3);
            assert!(!updated.contains('\0'));
            count += 1;
        }
    }
    assert_eq!(count, 1);
}
