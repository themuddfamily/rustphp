use super::super::{pull_up, pull_up_with_members, push_down};
use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::sync::Arc;

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
    texts: Vec<String>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        for (path, text) in files {
            source.insert(*path, text);
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(path, _)| PathBuf::from(path)).collect(),
            texts: files.iter().map(|(_, text)| text.to_string()).collect(),
        }
    }
    fn ws(&self) -> PhpWorkspace<'_> {
        PhpWorkspace {
            db: &self.db,
            files: &self.files,
            roots: &[],
        }
    }
    fn offset(&self, file: usize, needle: &str) -> TextSize {
        TextSize::new(self.texts[file].find(needle).unwrap() as u32)
    }
    fn output(&self, plan: &PhpRefactoring, file: usize) -> String {
        super::super::super::apply_edits(&self.texts[file], &plan.edits_for(&self.files[file]))
    }
}

#[test]
fn inherited_protected_fields_remain_available_up_and_down() {
    let f = Fixture::new(&[
        ("/p/Base.php", "<?php class Base { protected $value = 1; }"),
        (
            "/p/Child.php",
            "<?php class Child extends Base { function run(): int { return $this->value; } }",
        ),
    ]);
    let plan = pull_up(&f.ws(), &f.files[1], f.offset(1, "run"), "Base", false).unwrap();
    assert!(f.output(&plan, 0).contains("return $this->value;"));
    let f = Fixture::new(&[("/p/Base.php","<?php class Base { protected $value = 1; function run(): int { return $this->value; } }"),("/p/Child.php","<?php class Child extends Base {}")]);
    let plan = push_down(&f.ws(), &f.files[0], f.offset(0, "run"), false).unwrap();
    assert!(f.output(&plan, 1).contains("return $this->value;"));
}

#[test]
fn child_only_dependencies_require_explicit_complete_selection() {
    let f = Fixture::new(&[("/p/Base.php","<?php class Base {}"),("/p/Child.php","<?php class Child extends Base { private $value = 1; function run() { return $this->value; } }")]);
    assert!(pull_up(&f.ws(), &f.files[1], f.offset(1, "run"), "Base", false).is_err());
    let plan = pull_up_with_members(
        &f.ws(),
        &f.files[1],
        f.offset(1, "run"),
        "Base",
        false,
        &["run".into(), "value".into()],
    )
    .unwrap();
    assert!(f.output(&plan, 0).contains("return $this->value;"));
    let property = pull_up_with_members(
        &f.ws(),
        &f.files[1],
        f.offset(1, "$value"),
        "Base",
        false,
        &["run".into(), "value".into()],
    )
    .unwrap();
    assert!(f.output(&property, 0).contains("protected $value"));
}

#[test]
fn native_imports_and_contextual_types_are_relocated() {
    let f = Fixture::new(&[("/p/Base.php","<?php namespace ParentNs; class Base {}"),("/p/Child.php","<?php namespace ChildNs; use Vendor\\Payload as P; use function Vendor\\build as make; class Child extends \\ParentNs\\Base { function run(self $owner, P $p): self { make($p); return $owner; } }")]);
    let plan = pull_up(
        &f.ws(),
        &f.files[1],
        f.offset(1, "run"),
        "ParentNs\\Base",
        false,
    )
    .unwrap();
    let output = f.output(&plan, 0);
    assert!(output.contains("\\ChildNs\\Child $owner"));
    assert!(output.contains("\\Vendor\\Payload $p"));
    assert!(output.contains("\\Vendor\\build($p)"));
    assert!(output.contains(": \\ChildNs\\Child"));
}

#[test]
fn pushed_private_dependencies_and_retained_base_callers_are_refused() {
    for source in [
        "<?php class Base { private $value = 1; function run() { return $this->value; } }",
        "<?php class Base { function run() { return 1; } function caller() { return $this->run(); } }",
    ] {
        let f = Fixture::new(&[("/p/Base.php",source),("/p/Child.php","<?php class Child extends Base {}")]);
        assert!(push_down(&f.ws(),&f.files[0],f.offset(0,"run"),false).is_err());
    }
}

#[test]
fn parent_dispatch_is_allowed_only_when_the_same_declaration_remains_selected() {
    let f = Fixture::new(&[
        (
            "/p/Ancestor.php",
            "<?php class Ancestor { function value() { return 1; } }",
        ),
        (
            "/p/Base.php",
            "<?php class Base extends Ancestor { function run() { return parent::value(); } }",
        ),
        ("/p/Child.php", "<?php class Child extends Base {}"),
    ]);
    assert!(push_down(&f.ws(), &f.files[1], f.offset(1, "run"), false).is_ok());
    let f = Fixture::new(&[("/p/Ancestor.php","<?php class Ancestor { function value() { return 1; } }"),("/p/Base.php","<?php class Base extends Ancestor { function value() { return 2; } function run() { return parent::value(); } }"),("/p/Child.php","<?php class Child extends Base {}")]);
    assert!(push_down(&f.ws(), &f.files[1], f.offset(1, "run"), false).is_err());
}

#[test]
fn signature_only_pull_up_ignores_unmoved_private_body_dependencies() {
    let f = Fixture::new(&[("/p/I.php","<?php interface I {}"),("/p/C.php","<?php class C implements I { private $secret = 1; public function run(self $owner): self { $this->secret++; return $owner; } }")]);
    let plan = pull_up(&f.ws(), &f.files[1], f.offset(1, "run"), "I", false).unwrap();
    assert!(f
        .output(&plan, 0)
        .contains("function run(\\C $owner): \\C;"));
    assert!(plan.edits_for(&f.files[1]).is_empty());
}

#[test]
fn changed_self_lookup_magic_context_and_target_collisions_are_handled() {
    let f = Fixture::new(&[("/p/Base.php", "<?php class Base { const VALUE = 1; function run(): self { echo __CLASS__; return $this; } }"),("/p/Child.php", "<?php class Child extends Base {}")]);
    let plan = push_down(&f.ws(), &f.files[0], f.offset(0, "run"), false).unwrap();
    let output = f.output(&plan, 1);
    assert!(output.contains(": \\Base"));
    assert!(output.contains("echo 'Base'"));
    let f = Fixture::new(&[
        (
            "/p/Base.php",
            "<?php class Base { const VALUE = 1; function run() { return self::VALUE; } }",
        ),
        (
            "/p/Child.php",
            "<?php class Child extends Base { const VALUE = 2; }",
        ),
    ]);
    assert!(push_down(&f.ws(), &f.files[0], f.offset(0, "run"), false).is_err());
    let f = Fixture::new(&[
        ("/p/Base.php", "<?php class Base { function run() {} }"),
        (
            "/p/Child.php",
            "<?php class Child extends Base { function run() {} }",
        ),
    ]);
    assert!(pull_up(&f.ws(), &f.files[1], f.offset(1, "run"), "Base", false).is_err());
}

#[test]
fn rewrite_ranges_are_ordered_and_exact_duplicate_ranges_replace_deterministically() {
    let mut changes = Changes::default();
    let range = |start, end| TextRange::new(TextSize::new(start), TextSize::new(end));
    changes.insert(range(10, 15), "later".into());
    changes.insert(range(2, 5), "old".into());
    changes.insert(range(2, 5), "replacement".into());
    assert_eq!(
        changes.into_iter().collect::<Vec<_>>(),
        vec![
            (range(2, 5), "replacement".into()),
            (range(10, 15), "later".into())
        ]
    );
}
