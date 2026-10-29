//! Source-authored regressions; execution belongs to the final verification stage.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustphp_core::TextSize;
use rustphp_semantic::php::{MemorySource, PhpDb};

use super::super::{apply_edits, PhpRefactoring, PhpWorkspace};
use super::{rename, RenameOptions};

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = MemorySource::new();
        for (path, text) in files {
            source.insert(*path, text);
        }
        Self {
            db: PhpDb::new(Arc::new(source)),
            files: files.iter().map(|(p, _)| PathBuf::from(p)).collect(),
        }
    }
    fn plan(&self, path: &str, declaration: &str, options: RenameOptions) -> PhpRefactoring {
        let text = self.db.text(Path::new(path)).unwrap();
        let at = text.find(declaration).unwrap() + declaration.rfind(' ').unwrap() + 1;
        rename(
            &PhpWorkspace {
                db: &self.db,
                files: &self.files,
                roots: &[],
            },
            Path::new(path),
            TextSize::from(at as u32),
            "renamed",
            options,
        )
        .unwrap()
    }
    fn after(&self, plan: &PhpRefactoring, path: &str) -> String {
        apply_edits(
            &self.db.text(Path::new(path)).unwrap(),
            &plan.edits_for(Path::new(path)),
        )
    }
}
fn strings() -> RenameOptions {
    RenameOptions {
        in_strings: true,
        rename_file: false,
        ..Default::default()
    }
}

#[test]
fn callbacks_follow_runtime_fqns_and_class_constant_imports_not_string_aliases() {
    let defs = "<?php namespace App; class Handler { public static function work() {} }";
    let calls = r#"<?php namespace Client;
use App\Handler as Imported;
use function array_map as map_values;
call_user_func('App\\Handler::WORK');
call_user_func_array([Imported::class, 'WoRk'], []);
map_values(callback: [Imported::class, 'work'], array: []);
\Closure::fromCallable([Imported::class, 'work']);
('App\\Handler::work')();
$first = Imported::work(...);
call_user_func('Imported::work');
call_user_func(['Imported', 'work']);
$ordinary = 'work';
$ordinary_array = [Imported::class, 'work'];
"#;
    let f = Fixture::new(&[("/p/Handler.php", defs), ("/p/calls.php", calls)]);
    let plan = f.plan("/p/Handler.php", "function work", strings());
    let after = f.after(&plan, "/p/calls.php");
    assert!(after.contains("'App\\\\Handler::renamed'"), "{after}");
    assert_eq!(
        after.matches("[Imported::class, 'renamed']").count(),
        3,
        "{after}"
    );
    assert!(after.contains("Imported::renamed(...)"), "{after}");
    assert!(after.contains("'Imported::work'"));
    assert!(after.contains("['Imported', 'work']"));
    assert!(after.contains("$ordinary = 'work'"));
    assert!(after.contains("$ordinary_array = [Imported::class, 'work']"));
    let no_strings = f.plan(
        "/p/Handler.php",
        "function work",
        RenameOptions {
            rename_file: false,
            ..Default::default()
        },
    );
    let unchanged = f.after(&no_strings, "/p/calls.php");
    assert!(unchanged.contains("Imported::renamed(...)"));
    assert!(unchanged.contains("[Imported::class, 'WoRk']"));
}

#[test]
fn function_callbacks_preserve_ordinary_fqn_text_option_and_do_not_expand_import_aliases() {
    let source = r#"<?php namespace App;
function work() {}
use function App\work as local_alias;
$documented = 'App\work';
array_map('App\\WORK', []);
array_filter([], callback: 'App\\work');
call_user_func('local_alias');
call_user_func('work');
$first = local_alias(...);
"#;
    let f = Fixture::new(&[("/p/functions.php", source)]);
    let plan = f.plan("/p/functions.php", "function work", strings());
    let after = f.after(&plan, "/p/functions.php");
    assert!(after.contains("$documented = 'App\\renamed'"), "{after}");
    assert!(after.contains("array_map('App\\\\renamed'"), "{after}");
    assert!(after.contains("callback: 'App\\\\renamed'"), "{after}");
    assert!(after.contains("call_user_func('local_alias')"));
    assert!(after.contains("call_user_func('work')"));
    assert!(after.contains("local_alias(...)"));
}

#[test]
fn dynamic_receivers_unknown_methods_nonstatic_class_callbacks_and_shadowed_builtins_stay_unchanged(
) {
    let source = r#"<?php namespace App;
class A { public function work() {} }
class B { public function work() {} }
function array_map($callback, $array) {}
function test(A|B $maybe, A $known, $unknown, $method) {
    \call_user_func([$known, 'work']);
    \call_user_func([$maybe, 'work']);
    \call_user_func([$unknown, 'work']);
    \call_user_func([$known, $method]);
    \call_user_func([A::class, 'work']);
    array_map([$known, 'work'], []);
    \call_user_func(...[[$known, 'work']]);
    \call_user_func(['class' => A::class, 'method' => 'work']);
}
"#;
    let f = Fixture::new(&[("/p/ambiguous.php", source)]);
    let plan = f.plan("/p/ambiguous.php", "function work", strings());
    let after = f.after(&plan, "/p/ambiguous.php");
    assert_eq!(after.matches("[$known, 'renamed']").count(), 1, "{after}");
    for untouched in [
        "[$maybe, 'work']",
        "[$unknown, 'work']",
        "[$known, $method]",
        "[A::class, 'work']",
        "array_map([$known, 'work']",
        "...[[",
        "'method' => 'work'",
    ] {
        assert!(after.contains(untouched), "{untouched}: {after}");
    }
}

#[test]
fn inherited_callbacks_and_unions_respect_the_selected_rename_family() {
    let source = r#"<?php
class Base { public function work() {} }
class Child extends Base { public function work() {} }
class Inherited extends Base {}
function send(Base|Child $object, Inherited $inherited) {
    call_user_func([$object, 'WORK']);
    call_user_func([$inherited, 'work']);
}
"#;
    let f = Fixture::new(&[("/p/family.php", source)]);
    let all = f.plan("/p/family.php", "function work", strings());
    let after = f.after(&all, "/p/family.php");
    assert_eq!(after.matches("function renamed").count(), 2, "{after}");
    assert!(after.contains("[$object, 'renamed']"), "{after}");
    assert!(after.contains("[$inherited, 'renamed']"));
    let single = f.plan(
        "/p/family.php",
        "function work",
        RenameOptions {
            hierarchy: false,
            ..strings()
        },
    );
    let after = f.after(&single, "/p/family.php");
    assert!(after.contains("[$object, 'WORK']"), "{after}");
    assert!(after.contains("[$inherited, 'renamed']"));
}

#[test]
fn collision_warnings_keep_other_classes_and_private_external_callbacks_separate() {
    let source = r#"<?php
class A { private static function work() {} public static function renamed() {} }
class B { public static function work() {} }
call_user_func('A::work');
call_user_func('B::work');
"#;
    let f = Fixture::new(&[("/p/collision.php", source)]);
    let plan = f.plan("/p/collision.php", "function work", strings());
    assert!(plan.warnings.iter().any(|w| w.contains("renamed")));
    let after = f.after(&plan, "/p/collision.php");
    assert!(after.contains("'A::work'"));
    assert!(after.contains("'B::work'"));
}

#[test]
fn class_rename_updates_callable_qualifiers_without_rewriting_import_aliases_or_escaping() {
    let source = r#"<?php namespace App;
class Handler { public static function work() {} }
\call_user_func('App\\Handler::work');
\call_user_func(['App\\Handler', 'work']);
"#;
    let f = Fixture::new(&[("/p/class.php", source)]);
    let plan = f.plan("/p/class.php", "class Handler", strings());
    let after = f.after(&plan, "/p/class.php");
    assert!(after.contains("'App\\\\renamed::work'"), "{after}");
    assert!(after.contains("['App\\\\renamed', 'work']"), "{after}");
}

#[test]
fn closure_factory_aliases_and_lexical_self_parent_resolve_without_late_static_guesses() {
    let source = r#"<?php namespace App;
use Closure as Factory;
class Builder { public static function fromCallable($value) {} }
class Base {
    protected static function work() {}
    public function own() { return Factory::fromCallable(callback: [self::class, 'WORK']); }
}
class Child extends Base {
    public function callbacks() {
        \call_user_func([parent::class, 'work']);
        Builder::fromCallable([parent::class, 'work']);
        \call_user_func([static::class, 'work']);
    }
}
"#;
    let f = Fixture::new(&[("/p/lexical.php", source)]);
    let plan = f.plan("/p/lexical.php", "function work", strings());
    let after = f.after(&plan, "/p/lexical.php");
    assert!(after.contains("[self::class, 'renamed']"), "{after}");
    assert!(after.contains("\\call_user_func([parent::class, 'renamed'])"));
    assert!(after.contains("Builder::fromCallable([parent::class, 'work'])"));
    assert!(after.contains("[static::class, 'work']"));
}

#[test]
fn undecodable_callback_escapes_cannot_fall_back_to_textual_fqn_matches() {
    let source = r#"<?php namespace App;
function run() {}
$ordinary_text = "App\run";
array_map("App\run", []);
call_user_func("App\\RUN");
"#;
    let f = Fixture::new(&[("/p/escapes.php", source)]);
    let plan = f.plan("/p/escapes.php", "function run", strings());
    let after = f.after(&plan, "/p/escapes.php");
    // The optional ordinary-text pass is retained; confirmed callback positions
    // instead require a decodable runtime name and an editable spelling.
    assert!(
        after.contains("$ordinary_text = \"App\\renamed\""),
        "{after}"
    );
    assert!(after.contains("array_map(\"App\\run\", [])"), "{after}");
    assert!(
        after.contains("call_user_func(\"App\\\\renamed\")"),
        "{after}"
    );
}

#[test]
fn duplicate_class_declarations_are_not_proof_for_callable_edits() {
    let f = Fixture::new(&[
        (
            "/p/one.php",
            "<?php class A { public static function work() {} }",
        ),
        (
            "/p/two.php",
            "<?php class A { public static function work() {} }",
        ),
        ("/p/call.php", "<?php call_user_func('A::work');"),
    ]);
    let plan = f.plan("/p/one.php", "function work", strings());
    assert_eq!(
        f.after(&plan, "/p/call.php"),
        "<?php call_user_func('A::work');"
    );
}

#[test]
fn callback_slots_maps_and_direct_array_callable_constructions_are_previewed() {
    let source = r#"<?php
class Handler { public static function work() {} }
usort([], [Handler::class, 'work']);
array_reduce([], [Handler::class, 'work']);
preg_replace_callback_array(['/x/' => [Handler::class, 'WORK']], 'x');
array_udiff_uassoc([], [], [Handler::class, 'work'], [Handler::class, 'work']);
([Handler::class, 'work'])(...);
"#;
    let f = Fixture::new(&[("/p/slots.php", source)]);
    let plan = f.plan("/p/slots.php", "function work", strings());
    let after = f.after(&plan, "/p/slots.php");
    assert_eq!(
        after.matches("[Handler::class, 'renamed']").count(),
        6,
        "{after}"
    );
    assert!(!plan.edits_for(Path::new("/p/slots.php")).is_empty());
}
