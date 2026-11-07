//! Static/instance call mismatch fixtures.
use super::*;
use rustphp_semantic::php::MemorySource;

fn inspect_source(source: &str, level: Option<(u8, u8)>) -> Vec<Problem> {
    let files = MemorySource::new();
    files.insert("/p/calls.php", source);
    let db = PhpDb::new(Arc::new(files));
    inspect_with(
        &db,
        Path::new("/p/calls.php"),
        &Options {
            level,
            ..Options::default()
        },
    )
    .into_iter()
    .filter(|p| {
        matches!(
            p.diagnostic.code.as_str(),
            DYNAMIC_AS_STATIC_CALL | STATIC_AS_DYNAMIC_CALL
        )
    })
    .collect()
}

fn texts(source: &str, code: &str) -> Vec<String> {
    inspect_source(source, None)
        .into_iter()
        .filter(|p| p.diagnostic.code == code)
        .map(|p| source[p.diagnostic.range].to_owned())
        .collect()
}

const CLASSES: &str = r#"<?php
class Base {
    public function inst(): int { return 1; }
    public static function stat(): int { return 2; }
}
class Child extends Base {
    public function viaThis(): int { return $this->inst() + self::inst() + parent::inst() + Base::inst(); }
    public static function viaStatic(): int { return Base::inst(); }
    public function closure(): callable { return static fn () => Base::inst(); }
    public function bound(): callable { return fn () => Base::inst(); }
}
class Other {
    public function unrelated(): int { return Base::inst(); }
}
function free(Base $b): int { return Base::inst() + $b->stat() + Base::stat(); }
"#;

#[test]
fn instance_method_called_statically_without_a_compatible_this() {
    let found = texts(CLASSES, DYNAMIC_AS_STATIC_CALL);
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(found.iter().all(|t| t == "Base::inst"), "{found:?}");
    let problems = inspect_source(CLASSES, Some((8, 0)));
    assert!(problems
        .iter()
        .filter(|p| p.diagnostic.code == DYNAMIC_AS_STATIC_CALL)
        .all(|p| p.diagnostic.severity == Severity::Error));
    let legacy = inspect_source(CLASSES, Some((7, 4)));
    assert!(legacy
        .iter()
        .filter(|p| p.diagnostic.code == DYNAMIC_AS_STATIC_CALL)
        .all(|p| p.diagnostic.severity == Severity::Warning));
}

#[test]
fn static_method_called_via_instance_offers_the_static_call() {
    let source = r#"<?php
namespace App;
class Util {
    public static function make(): static { return new static(); }
    public function run(): void { $this->make(); }
}
function f(Util $u) { $u->make(); $u->make(...); }
"#;
    let problems = inspect_source(source, None);
    let found: Vec<_> = problems
        .iter()
        .filter(|p| p.diagnostic.code == STATIC_AS_DYNAMIC_CALL)
        .collect();
    assert_eq!(found.len(), 2, "{found:?}");
    let edits: Vec<String> = found
        .iter()
        .map(|p| p.fixes[0].edits[0].1.clone())
        .collect();
    assert_eq!(edits, vec!["static::", "Util::"]);
    assert!(found
        .iter()
        .all(|p| p.fixes[0].title == "Replace with static call"));
}

#[test]
fn magic_unknown_and_interface_receivers_stay_silent() {
    let source = r#"<?php
class Magic {
    public function inst(): void {}
    public static function __callStatic(string $n, array $a) {}
}
interface Shape { public function area(): float; }
function f($unknown, Shape $s) {
    Magic::inst();
    $unknown->whatever();
    $s->area();
    Shape::area();
    Undefined::inst();
}
"#;
    assert!(inspect_source(source, None).is_empty());
}
