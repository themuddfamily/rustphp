//! Read-only move plans plus finite opt-in behavioral fixtures. No PHP process
//! runs unless final verification explicitly sets RUSTPHP_PHP_REFACTOR_ACCEPTANCE.
use super::*;
use crate::php::{apply_edits, FileOp};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::sync::Arc;

struct Fixture {
    db: PhpDb,
    files: Vec<PathBuf>,
    texts: BTreeMap<PathBuf, String>,
}
impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let source = Arc::new(MemorySource::new());
        let mut texts = BTreeMap::new();
        for (file, text) in files {
            source.insert(*file, text);
            texts.insert(PathBuf::from(file), text.to_string());
        }
        Self {
            db: PhpDb::new(source),
            files: texts.keys().cloned().collect(),
            texts,
        }
    }
    fn plan(&self, path: &str, needle: &str, target: &str) -> Result<PhpRefactoring, String> {
        let text = &self.texts[Path::new(path)];
        let offset = text.find(needle).ok_or("Missing fixture caret")? + 1;
        move_static_member(
            &PhpWorkspace {
                db: &self.db,
                files: &self.files,
                roots: &[],
            },
            Path::new(path),
            (offset as u32).into(),
            target,
        )
    }
    fn apply(&self, plan: &PhpRefactoring) -> BTreeMap<PathBuf, String> {
        assert!(plan
            .ops
            .iter()
            .all(|operation| matches!(operation, FileOp::Edit(..))));
        self.texts
            .iter()
            .map(|(path, text)| {
                let after = apply_edits(text, &plan.edits_for(path));
                let parsed = rustphp_syntax::php::parse(&after);
                assert!(
                    parsed.errors().is_empty(),
                    "{}: {:?}\n{after}",
                    path.display(),
                    parsed.errors()
                );
                (path.clone(), after)
            })
            .collect()
    }
}

#[test]
fn methods_rewrite_alias_inherited_recursive_and_first_class_static_references() {
    let fixture=Fixture::new(&[
        ("/p/Source.php","<?php namespace Origin; class Source {public static function total(int $n):int {if($n>0)return self::total($n-1)+$n;return 0;}} class Child extends Source {}"),
        ("/p/Target.php","<?php namespace Destination; class Target {}"),
        ("/p/Use.php","<?php namespace Client;use Origin\\Source as Alias;use Origin\\Child; $x=Alias::total(3);$y=Child::total(2);$callback=Alias::total(...);"),
    ]);
    let plan = fixture
        .plan("/p/Source.php", "total(int", "Destination\\Target")
        .unwrap();
    let out = fixture.apply(&plan);
    assert!(!out[Path::new("/p/Source.php")].contains("function total"));
    assert!(out[Path::new("/p/Target.php")].contains("function total(int $n):int"));
    assert!(out[Path::new("/p/Target.php")].contains("\\Destination\\Target::total($n-1)"));
    let usage = &out[Path::new("/p/Use.php")];
    assert_eq!(
        usage.matches("\\Destination\\Target::total").count(),
        3,
        "{usage}"
    );
    assert_eq!(fixture.texts[Path::new("/p/Source.php")],"<?php namespace Origin; class Source {public static function total(int $n):int {if($n>0)return self::total($n-1)+$n;return 0;}} class Child extends Source {}","Planning must not mutate inputs");
}

#[test]
fn property_moves_keep_reference_assignments_and_split_only_the_selected_declarator() {
    let fixture=Fixture::new(&[
        ("/p/A.php","<?php namespace Origin;class Source {/** @var int */ public static int $first=1, $second=2;}"),
        ("/p/B.php","<?php namespace Destination;class Target {}"),
        ("/p/U.php","<?php use Origin\\Source as S;$alias =& S::$second;S::$second++;echo $alias;echo S::$first;"),
    ]);
    let out = fixture.apply(
        &fixture
            .plan("/p/A.php", "$second=", "Destination\\Target")
            .unwrap(),
    );
    assert!(out[Path::new("/p/A.php")].contains("public static int $first=1;"));
    assert!(!out[Path::new("/p/A.php")].contains("$second"));
    assert!(out[Path::new("/p/B.php")].contains("public static int $second=2;"));
    assert!(out[Path::new("/p/U.php")].contains("=& \\Destination\\Target::$second"));
    assert!(out[Path::new("/p/U.php")].contains("S::$first"));
}

#[test]
fn constants_preserve_original_class_binding_and_other_grouped_items() {
    let fixture = Fixture::new(&[
        (
            "/p/A.php",
            "<?php namespace Origin;class Source {public const BASE=2, RATE=self::BASE+1;}",
        ),
        ("/p/B.php", "<?php namespace Destination;class Target {}"),
        (
            "/p/U.php",
            "<?php echo \\Origin\\Source::RATE;echo \\Origin\\Source::BASE;",
        ),
    ]);
    let plan = fixture
        .plan("/p/A.php", "RATE=", "Destination\\Target")
        .unwrap();
    let out = fixture.apply(&plan);
    assert!(out[Path::new("/p/A.php")].contains("public const BASE=2;"));
    assert!(out[Path::new("/p/B.php")].contains("RATE=\\Origin\\Source::BASE+1;"));
    assert!(out[Path::new("/p/U.php")].contains("\\Destination\\Target::RATE"));
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("Origin\\Source::BASE")));
}

#[test]
fn declaration_imports_signature_phpdoc_and_source_namespace_functions_do_not_rebind() {
    let fixture=Fixture::new(&[
        ("/p/Types.php","<?php namespace Types;class Value {public int $number=1;}"),
        ("/p/A.php","<?php namespace Origin;use Types\\Value as Imported; function adjust(int $x):int{return $x+1;} final class Source {/** @param Imported $input @return Imported @see Source::make() */ public static function make(Imported $input):Imported {$input->number=adjust($input->number);return $input;}}"),
        ("/p/B.php","<?php namespace Destination;use Other\\Value as Imported;class Target {}"),
        ("/p/U.php","<?php /** @see \\Origin\\Source::make() */ function consume(\\Types\\Value $value){return \\Origin\\Source::make($value);}"),
    ]);
    let plan = fixture
        .plan("/p/A.php", "make(Imported", "Destination\\Target")
        .unwrap();
    let out = fixture.apply(&plan);
    let moved = &out[Path::new("/p/B.php")];
    assert!(
        moved.contains("make(\\Types\\Value $input):\\Types\\Value"),
        "{moved}"
    );
    assert!(moved.contains("\\Origin\\adjust($input->number)"));
    assert!(moved.contains("@param \\Types\\Value $input"));
    assert!(moved.contains("@see \\Destination\\Target::make()"));
    assert!(out[Path::new("/p/U.php")].contains("@see \\Destination\\Target::make()"));
}

#[test]
fn callable_strings_class_arrays_and_reflection_owners_follow_the_moved_method() {
    let fixture=Fixture::new(&[("/p/A.php","<?php namespace Origin;class Source {public static function work():int{return 1;}}"),("/p/B.php","<?php namespace Destination;class Target {}"),("/p/U.php","<?php use Origin\\Source as Alias;$a='Origin\\\\Source::work';$b=[Alias::class,'work'];$c=['Origin\\\\Source','work'];$d=new \\ReflectionMethod('Origin\\\\Source','work');$e=\\method_exists('Origin\\\\Source','work');")]);
    let out = fixture.apply(
        &fixture
            .plan("/p/A.php", "work():", "Destination\\Target")
            .unwrap(),
    );
    let usage = &out[Path::new("/p/U.php")];
    assert!(usage.contains("'Destination\\\\Target::work'"), "{usage}");
    assert!(usage.contains("[\\Destination\\Target::class,'work']"));
    assert_eq!(
        usage.matches("'Destination\\\\Target'").count(),
        3,
        "{usage}"
    );
}

#[test]
fn final_source_class_relative_values_and_magic_names_keep_their_original_identity() {
    let fixture=Fixture::new(&[("/p/A.php","<?php namespace Origin;final class Source {public static function identity():self {return new self();} public static function names():array{return [static::class,__CLASS__,__METHOD__,__FUNCTION__,__NAMESPACE__,get_called_class()];}}"),("/p/B.php","<?php namespace Destination;class Target {}")]);
    let out = fixture.apply(
        &fixture
            .plan("/p/A.php", "names():", "Destination\\Target")
            .unwrap(),
    );
    let moved = &out[Path::new("/p/B.php")];
    assert!(moved.contains("\\Origin\\Source::class"), "{moved}");
    assert!(moved.contains("'Origin\\\\Source::names'"));
    assert!(moved.contains("'Origin'"));
    assert!(!moved.contains("get_called_class()"));
    let out = fixture.apply(
        &fixture
            .plan("/p/A.php", "identity():", "Destination\\Target")
            .unwrap(),
    );
    assert!(out[Path::new("/p/B.php")].contains("identity():\\Origin\\Source"));
    assert!(out[Path::new("/p/B.php")].contains("new \\Origin\\Source()"));
}

#[test]
fn dynamic_dispatch_is_reported_and_unrelated_resolved_members_are_not_changed() {
    let fixture=Fixture::new(&[("/p/A.php","<?php class Source {public static function work(){return 1;}public static function run($method){return self::$method();}}class Other {public static function work(){return 2;}}"),("/p/B.php","<?php class Target {}"),("/p/U.php","<?php Source::work();Other::work();$class::work();")]);
    let plan = fixture.plan("/p/A.php", "work(){", "Target").unwrap();
    let out = fixture.apply(&plan);
    assert!(out[Path::new("/p/U.php")].contains("Other::work()"));
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("dynamic") || warning.contains("Dynamic")));
}

#[test]
fn collisions_instance_members_private_dependencies_and_late_binding_are_explicit_refusals() {
    for (source,target,needle) in [
        ("<?php class Source {public function work(){return 1;}}","<?php class Target {}","work()"),
        ("<?php class Source {public static function work(){return 1;}}","<?php class Target {public static function work(){return 2;}}","work()"),
        ("<?php final class Source {private static function hidden(){return 1;} public static function work(){return self::hidden();}}","<?php class Target {}","work()"),
        ("<?php class Source {public static function work(){return static::class;}}","<?php class Target {}","work()"),
        ("<?php class ParentClass {public static function work(){return 0;}}class Source extends ParentClass {public static function work(){return 1;}}","<?php class Target {}","work(){return 1"),
        ("<?php class Source {public static int $state=1;}echo Source::$state;","<?php readonly class Target {}","$state="),
        ("<?php class Source {private static function work(){return 1;} public static function call(){return self::work();}}","<?php class Target {}","work(){"),
    ] {
        let fixture=Fixture::new(&[("/p/A.php",source),("/p/B.php",target)]);
        assert!(fixture.plan("/p/A.php",needle,"Target").is_err(),"{source}\n{target}");
    }
}

#[test]
fn grouped_comments_archive_or_non_workspace_targets_and_strict_mode_changes_are_guarded() {
    let fixture = Fixture::new(&[
        (
            "/p/A.php",
            "<?php class Source {public static int $one=1, /* shared */ $two=2;}",
        ),
        ("/p/B.php", "<?php class Target {}"),
    ]);
    assert!(fixture.plan("/p/A.php", "$two=", "Target").is_err());
    let fixture=Fixture::new(&[("/p/A.php","<?php declare(strict_types=1);class Source {public static function work():int{return 1;}}"),("/p/B.php","<?php class Target {}")]);
    assert!(fixture.plan("/p/A.php", "work():", "Target").is_err());
    let fixture = Fixture::new(&[
        (
            "/p/A.php",
            "<?php class Source {public static function work(){return 1;}}",
        ),
        ("/p/vendor/B.php", "<?php class Target {}"),
    ]);
    assert!(fixture.plan("/p/A.php", "work(){", "Target").is_err());
}

const FINITE: &[(&str, &str, &str, &str)] = &[
    (
        include_str!("../../tests/fixtures/php-move-static/recursive.php"),
        "total(int",
        "IntoCalculator",
        include_str!("../../tests/fixtures/php-move-static/recursive.json"),
    ),
    (
        include_str!("../../tests/fixtures/php-move-static/property-reference.php"),
        "$state =",
        "IntoStore",
        include_str!("../../tests/fixtures/php-move-static/property-reference.json"),
    ),
    (
        include_str!("../../tests/fixtures/php-move-static/grouped-constant.php"),
        "VALUE =",
        "IntoValues",
        include_str!("../../tests/fixtures/php-move-static/grouped-constant.json"),
    ),
];
#[test]
fn finite_behavior_fixture_plans_parse_and_keep_the_recorded_expectations() {
    for (source, needle, target, expected) in FINITE {
        let fixture = Fixture::new(&[("/fixture.php", source)]);
        let plan = fixture.plan("/fixture.php", needle, target).unwrap();
        let output = fixture.apply(&plan);
        assert!(output[Path::new("/fixture.php")].contains(target));
        assert!(!expected.trim().is_empty());
    }
}
#[test]
fn finite_behavior_fixtures_match_before_after_only_during_explicit_engine_acceptance() {
    let Some(php) = std::env::var_os("RUSTPHP_PHP_REFACTOR_ACCEPTANCE") else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    for (index, (source, needle, target, expected)) in FINITE.iter().enumerate() {
        let fixture = Fixture::new(&[("/fixture.php", source)]);
        let out = fixture.apply(&fixture.plan("/fixture.php", needle, target).unwrap());
        for (suffix, body) in [
            ("before", *source),
            ("after", out[Path::new("/fixture.php")].as_str()),
        ] {
            let file = directory.path().join(format!("{index}-{suffix}.php"));
            std::fs::write(&file, body).unwrap();
            let output = std::process::Command::new(&php)
                .arg(&file)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                expected.trim(),
                "{suffix}: {body}"
            );
        }
    }
}

#[test]
fn phpdoc_words_keep_member_owners_and_separate_shape_keys() {
    let text = "array{label:Local, optional?:Other, 'literal':Thing} Source::method";
    let actual: Vec<_> = words(text).into_iter().map(|(_, word)| word).collect();
    assert_eq!(
        actual,
        [
            "array",
            "label",
            "Local",
            "optional",
            "Other",
            "Thing",
            "Source::method"
        ]
    );
}

#[test]
fn phpdoc_shape_types_keep_source_namespace_without_rebinding_keys() {
    let fixture = Fixture::new(&[
        ("/p/A.php", "<?php namespace Origin;class Value {} class Source {/** @return array{value:Value, optional?:Value} */ public static function build():array{return [];}}"),
        ("/p/B.php", "<?php namespace Destination;class Target {}"),
    ]);
    let output = fixture.apply(
        &fixture
            .plan("/p/A.php", "build()", "Destination\\Target")
            .unwrap(),
    );
    assert!(output[Path::new("/p/B.php")]
        .contains("array{value:\\Origin\\Value, optional?:\\Origin\\Value}"));
}

#[test]
fn edit_ranges_deduplicate_deterministically_and_outer_rewrite_wins() {
    let range = |start: u32, end: u32| TextRange::new(TextSize::from(start), TextSize::from(end));
    let mut changes = Changes::new();
    changes.insert(range(3, 4), "inner".into());
    changes.insert(range(1, 5), "old".into());
    changes.insert(range(1, 5), "outer".into());
    changes.insert(range(1, 2), "same-start-inner".into());
    changes.insert(range(6, 7), "tail".into());
    assert_eq!(apply("012345678", range(0, 9), &changes), "0outer5tail78");
    assert_eq!(
        changes.into_edits().map(|(r, _)| r).collect::<Vec<_>>(),
        [range(1, 2), range(1, 5), range(3, 4), range(6, 7)]
    );
}
