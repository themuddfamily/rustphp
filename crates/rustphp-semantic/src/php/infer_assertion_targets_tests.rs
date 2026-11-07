//! Assertion targets beyond parameters/properties: remembered method-call
//! results, literal array offsets, equality assertions, contracts reached
//! through first-class callables, nullsafe conditions and `if` narrowing
//! through already evaluated conditions.
use super::*;
use crate::php::MemorySource;
use std::path::Path;

fn returns(text: &str) -> PhpType {
    let source = MemorySource::new();
    source.insert("/project/assert.php", text);
    let db = PhpDb::new(Arc::new(source));
    let root = db
        .parse(Path::new("/project/assert.php"))
        .unwrap()
        .syntax_node();
    let function = root
        .descendants()
        .filter_map(FunctionLike::cast)
        .find(|f| f.name().is_some_and(|n| n.name() == "subject"))
        .unwrap();
    let names = NameContext::at(&root, function.syntax().text_range().start());
    Analyzer::new(&db, names, None).function(&function, Env::default())
}

const LIBRARY: &str = r#"
class Foo { public function id(): int { return 1; } }
class Bar {}
class Box {
    public function getFoo(): ?Foo { return null; }
    public function getOther(): ?Foo { return null; }
    public function reset(): void {}
    /** @phpstan-assert-if-true !null $this->getFoo() */
    public function hasFoo(): bool { return true; }
    /** @phpstan-assert !null $this->getFoo() */
    public function requireFoo(): void {}
    /** @phpstan-assert Foo $value */
    public function ensure(mixed $value): void {}
}
/** @phpstan-assert !null $box->getFoo() */
function boxed(Box $box): void {}
/** @phpstan-assert int $options['port'] */
function portIsInt(array $options): void {}
/** @psalm-assert-if-true string $row['name'] */
function named(array $row): bool { return true; }
/** @psalm-assert-if-true =int $value */
function equalsInt(mixed $value): bool { return true; }
/** @psalm-assert-if-false !=Foo $value */
function sameFoo(mixed $value): bool { return true; }
/** @phpstan-assert Foo $value */
function assertFoo(mixed $value): void {}
/** @phpstan-assert-if-true Foo $value */
function isFoo(mixed $value): bool { return true; }
"#;

fn with_library(body: &str) -> String {
    format!("<?php {LIBRARY}\n{body}")
}

#[test]
fn method_call_targets_are_remembered_until_the_receiver_changes() {
    let foo = PhpType::named("\\Foo");
    let nullable = PhpType::nullable(foo.clone());
    for (body, expected) in [
        ("function subject(Box $b) {$b->requireFoo(); return $b->getFoo();}", foo.clone()),
        ("function subject(Box $b) {boxed($b); return $b->getFoo();}", foo.clone()),
        (
            "function subject(Box $b) {if ($b->hasFoo()) {return $b->getFoo();} return 1;}",
            PhpType::union([foo.clone(), PhpType::IntLiteral(1)]),
        ),
        // The asserted result survives other reads of the same result.
        (
            "function subject(Box $b) {$b->requireFoo(); $b->getFoo(); return $b->getFoo();}",
            foo.clone(),
        ),
        // Another call on the receiver may change it.
        (
            "function subject(Box $b) {$b->requireFoo(); $b->reset(); return $b->getFoo();}",
            nullable.clone(),
        ),
        // Passing the receiver along may change it too.
        (
            "function subject(Box $b) {$b->requireFoo(); boxed2($b); return $b->getFoo();} function boxed2(Box $b): void {}",
            nullable.clone(),
        ),
        // Rebinding the variable forgets everything remembered on it.
        (
            "function subject(Box $b) {$b->requireFoo(); $b = new Box(); return $b->getFoo();}",
            nullable.clone(),
        ),
        // Another method's result is untouched.
        (
            "function subject(Box $b) {$b->requireFoo(); return $b->getOther();}",
            nullable.clone(),
        ),
        // Only one path asserted it.
        (
            "function subject(Box $b, bool $c) {if ($c) {$b->requireFoo();} return $b->getFoo();}",
            nullable.clone(),
        ),
        // Plain comparisons remember the result like PHPStan does.
        (
            "function subject(Box $b) {if ($b->getFoo() !== null) {return $b->getFoo();} return 1;}",
            PhpType::union([foo.clone(), PhpType::IntLiteral(1)]),
        ),
        (
            "function subject(Box $b) {if ($b->getFoo() instanceof Foo) {return $b->getFoo()->id();} return 's';}",
            PhpType::union([PhpType::Int, PhpType::StringLiteral("s".into())]),
        ),
    ] {
        assert_eq!(returns(&with_library(body)), expected, "{body}");
    }
}

#[test]
fn offset_targets_refine_literal_cells_of_proven_arrays() {
    assert_eq!(
        returns(&with_library(
            "function subject(array $o) {portIsInt($o); return $o['port'];}"
        )),
        PhpType::Int
    );
    assert_eq!(
        returns(&with_library(
            "function subject(array $r) {if (named($r)) {return $r['name'];} return 1;}"
        )),
        PhpType::union([PhpType::String, PhpType::IntLiteral(1)])
    );
    // Other keys keep their type; a non-array subject is left alone.
    assert_eq!(
        returns(&with_library(
            "/** @param array{host: string, port: mixed} $o */ function subject(array $o) {portIsInt($o); return $o['host'];}"
        )),
        PhpType::String
    );
    assert_eq!(
        returns(&with_library(
            "/** @param array{host: string, port: mixed} $o */ function subject(array $o) {portIsInt($o); return $o['port'];}"
        )),
        PhpType::Int
    );
    assert_eq!(
        returns(&with_library(
            "function subject(mixed $o) {portIsInt($o); return $o;}"
        )),
        PhpType::Mixed
    );
}

#[test]
fn equality_assertions_only_narrow_where_they_prove_the_type() {
    // `=int` holding narrows; failing proves nothing.
    assert_eq!(
        returns(&with_library(
            "function subject(int|string $v) {if (equalsInt($v)) {return $v;} return 's';}"
        )),
        PhpType::union([PhpType::Int, PhpType::StringLiteral("s".into())])
    );
    assert_eq!(
        returns(&with_library(
            "function subject(int|string $v) {if (equalsInt($v)) {return 1;} return $v;}"
        )),
        PhpType::union([PhpType::IntLiteral(1), PhpType::Int, PhpType::String])
    );
    // `!=Foo` on the false branch: not-equal holding proves nothing, but
    // the true branch (inverse) proves equality.
    assert_eq!(
        returns(&with_library(
            "function subject(Foo|Bar $v) {if (!sameFoo($v)) {return $v;} return 1;}"
        ))
        .members()
        .len(),
        3
    );
    assert_eq!(
        returns(&with_library(
            "function subject(Foo|Bar $v) {if (sameFoo($v)) {return $v;} return 1;}"
        )),
        PhpType::union([PhpType::named("\\Foo"), PhpType::IntLiteral(1)])
    );
}

#[test]
fn first_class_callables_carry_their_assertion_contract() {
    let foo = PhpType::named("\\Foo");
    for body in [
        "function subject(mixed $v) {$check = assertFoo(...); $check($v); return $v;}",
        "function subject(mixed $v) {$check = (new Box())->ensure(...); $check($v); return $v;}",
        "function subject(mixed $v) {$check = assertFoo(...); if (true) {} $check($v); return $v;}",
    ] {
        assert_eq!(returns(&with_library(body)), foo, "{body}");
    }
    assert_eq!(
        returns(&with_library(
            "function subject(mixed $v) {$is = isFoo(...); if ($is($v)) {return $v;} return 1;}"
        )),
        PhpType::union([foo.clone(), PhpType::IntLiteral(1)])
    );
    // Rebinding the variable drops the contract; so does a disagreeing join.
    for body in [
        "function subject(mixed $v) {$check = assertFoo(...); $check = strlen(...); $check($v); return $v;}",
        "function subject(mixed $v, bool $c) {$check = assertFoo(...); if ($c) {$check = isFoo(...);} $check($v); return $v;}",
        "function subject(mixed $v) {$check = fn($x) => assertFoo($x); $check($v); return $v;}",
    ] {
        assert_eq!(returns(&with_library(body)), PhpType::Mixed, "{body}");
    }
}

#[test]
fn nullsafe_conditions_prove_their_receivers() {
    let foo = PhpType::named("\\Foo");
    let bx = PhpType::named("\\Box");
    for (body, expected) in [
        (
            "function subject(?Box $b) {if ($b?->hasFoo()) {return $b;} return 1;}",
            PhpType::union([bx.clone(), PhpType::IntLiteral(1)]),
        ),
        (
            "function subject(?Box $b) {if ($b?->hasFoo()) {return $b->getFoo();} return 1;}",
            PhpType::union([foo.clone(), PhpType::IntLiteral(1)]),
        ),
        (
            "function subject(?Box $b) {if ($b?->getFoo() !== null) {return $b;} return 1;}",
            PhpType::union([bx.clone(), PhpType::IntLiteral(1)]),
        ),
        (
            "function subject(?Box $b) {if ($b?->getFoo() === null) {return 1;} return $b;}",
            PhpType::union([PhpType::IntLiteral(1), bx.clone()]),
        ),
        (
            "function subject(?Box $b) {if ($b?->getFoo() instanceof Foo) {return $b;} return 1;}",
            PhpType::union([bx.clone(), PhpType::IntLiteral(1)]),
        ),
        (
            "function subject(?Box $b) {if (isset($b?->getFoo()->id)) {return $b;} return 1;}",
            PhpType::union([bx.clone(), PhpType::IntLiteral(1)]),
        ),
    ] {
        assert_eq!(returns(&with_library(body)), expected, "{body}");
    }
    // The falsey outcome may be the short-circuit: the receiver stays nullable.
    assert_eq!(
        returns(&with_library(
            "function subject(?Box $b) {if (!$b?->hasFoo()) {return $b;} return 1;}"
        )),
        PhpType::union([PhpType::nullable(bx), PhpType::IntLiteral(1)])
    );
}

#[test]
fn if_conditions_narrow_through_their_evaluated_paths() {
    // Assignment targets still narrow after their own write.
    assert_eq!(
        returns(&with_library(
            "function f(): ?Foo {return null;} function subject() {if ($x = f()) {return $x;} return 1;}"
        )),
        PhpType::union([PhpType::named("\\Foo"), PhpType::IntLiteral(1)])
    );
    // A nested write inside the predicate withholds the stale fact.
    assert_eq!(
        returns(&with_library(
            "function subject(?Foo $x, ?Foo $y) {if ($x !== null && ($x = $y) === $y) {return $x;} return 1;}"
        )),
        PhpType::union([PhpType::nullable(PhpType::named("\\Foo")), PhpType::IntLiteral(1)])
    );
    // Lazy paths recorded by `||` drive both branches of `if`/`elseif`.
    assert_eq!(
        returns(&with_library(
            "function subject(Foo|Bar|null $v) {if ($v === null || $v instanceof Bar) {return 1;} elseif (isFoo($v)) {return $v;} return 2;}"
        )),
        PhpType::union([PhpType::IntLiteral(1), PhpType::named("\\Foo"), PhpType::IntLiteral(2)])
    );
}
