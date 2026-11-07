//! `@template T of Bound` call-site fixtures.
use super::*;
use rustphp_semantic::php::MemorySource;

fn messages(source: &str) -> Vec<(String, String)> {
    let files = MemorySource::new();
    files.insert("/p/bounds.php", source);
    let db = PhpDb::new(Arc::new(files));
    inspect_with(&db, Path::new("/p/bounds.php"), &Options::default())
        .into_iter()
        .filter(|p| p.diagnostic.code == ARGUMENT_TYPE)
        .map(|p| (source[p.diagnostic.range].to_owned(), p.diagnostic.message))
        .collect()
}

#[test]
fn arguments_outside_a_template_bound_are_reported_once() {
    let source = r#"<?php
interface Shape {}
class Circle implements Shape {}
/**
 * @template T of Shape
 * @param T $shape
 * @return T
 */
function keep(mixed $shape): mixed { return $shape; }
/**
 * @template T
 * @param T $any
 */
function free(mixed $any): void {}
class Box {
    /**
     * @template V of \Countable
     * @param V $value
     */
    public static function wrap(mixed $value): void {}
}
function run(Shape $s, mixed $m, $untyped) {
    keep(new Circle());
    keep($s);
    keep($m);
    keep($untyped);
    keep('text');
    keep(shape: 12);
    free('anything');
    Box::wrap(new \ArrayObject());
    Box::wrap(3.5);
}
"#;
    let found = messages(source);
    let ranges: Vec<&str> = found.iter().map(|(r, _)| r.as_str()).collect();
    assert_eq!(ranges, ["'text'", "12", "3.5"], "{found:?}");
    assert_eq!(
        found[0].1,
        "Expected parameter of type 'T of Shape', ''text'' provided"
    );
    assert!(
        found[2]
            .1
            .starts_with("Expected parameter of type 'V of Countable'"),
        "{found:?}"
    );
}

#[test]
fn class_templates_keep_the_receiver_contract_and_spread_arguments_stay_silent() {
    let source = r#"<?php
/** @template T of object */
class Holder {
    /** @param T $item */
    public function add(mixed $item): void {}
    /**
     * @template U of int
     * @param U ...$items
     */
    public function many(mixed ...$items): void {}
}
function run(Holder $h, array $rest) {
    $h->add('text');
    $h->many(1, 2);
    $h->many(...$rest);
    $h->many(1, 'x');
}
"#;
    let found = messages(source);
    let ranges: Vec<&str> = found.iter().map(|(r, _)| r.as_str()).collect();
    // The class template's bound is the receiver contract of `add` (existing
    // argument check); variadic template parameters are not judged.
    assert_eq!(ranges, ["'text'"], "{found:?}");
    assert!(found[0].1.contains("'object'"), "{found:?}");
}
