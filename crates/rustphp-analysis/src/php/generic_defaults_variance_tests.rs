//! Template defaults, declared variance (plain and `@phpstan-`/`@psalm-`
//! prefixed) and `@template-extends`/`@template-implements` edge cases as
//! live inspection contracts over the bundled stubs.
use super::*;
fn problems(source: &str, code: &str) -> Vec<String> {
    let path = PathBuf::from("/project/generic-defaults.php");
    let db = db_with(&[(path.clone(), source.into())]);
    inspect_with(&db, &path, &Options::default())
        .into_iter()
        .filter(|problem| problem.diagnostic.code == code)
        .map(|problem| {
            format!(
                "{}: {}",
                &source[problem.diagnostic.range], problem.diagnostic.message
            )
        })
        .collect()
}
#[test]
fn prefixed_variance_declarations_report_vendor_style_parameter_and_return_uses() {
    let source = r#"<?php
namespace Vendor;
/**
 * @psalm-template TKey of array-key
 * @template-covariant T
 * @template-extends \IteratorAggregate<TKey, T>
 */
interface ReadableCollection extends \IteratorAggregate {
    /** @psalm-return T|false */
    public function first();
    /** @psalm-param \Closure(T, TKey): bool $p */
    public function filter(\Closure $p);
}
/**
 * @psalm-template TKey of array-key
 * @phpstan-template-covariant T
 * @template-extends ReadableCollection<TKey, T>
 */
interface Collection extends ReadableCollection {
    /** @psalm-param T $element */
    public function add(mixed $element);
}
/** @psalm-template-contravariant T */
interface Sink {
    /** @param T $value */
    public function accept($value);
    /** @return T */
    public function wrong();
}
"#;
    let messages = problems(source, TEMPLATE_VARIANCE);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("'T' is covariant and cannot be used in a parameter")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("'T' is contravariant and cannot be used in a return")),
        "{messages:?}"
    );
}
#[test]
fn defaults_variance_and_template_extends_edge_cases_drive_argument_compatibility() {
    let source = r#"<?php
namespace Edge;
class Animal {} final class Dog extends Animal {}
/**
 * @template TKey of array-key = int
 * @template-covariant TValue = mixed
 */
interface Bag {}
/**
 * @template TKey of array-key = int
 * @template TValue = mixed
 * @phpstan-implements Bag<TKey, TValue>
 */
class ArrayBag implements Bag {}
/**
 * @template T
 * @template-extends ArrayBag<string, non-empty-list<T>>
 */
class Nested extends ArrayBag {}
/** @psalm-extends ArrayBag */
class Defaulted extends ArrayBag {}
/** @extends ArrayBag<int, Dog, bool, string> */
class Extra extends ArrayBag {}
/** @template-extends ArrayBag<string> */
class Partial extends ArrayBag {}
/** @param Bag<int, Animal> $bag */
function animals(Bag $bag) {}
/** @param Bag<int, mixed> $bag */
function anything(Bag $bag) {}
/** @param Bag<string, mixed> $bag */
function stringKeys(Bag $bag) {}
/** @param Bag<string, array<int, Dog>> $bag */
function nestedDogs(Bag $bag) {}
/** @param ArrayBag<int, Dog> $bag */
function invariantDogs(ArrayBag $bag) {}
/**
 * @param ArrayBag<int, Dog> $dogs
 * @param ArrayBag<int, Animal> $animals
 * @param Nested<Dog> $nested
 * @param Nested<Animal> $wrongNested
 */
function run(ArrayBag $dogs, ArrayBag $animals, Nested $nested, Nested $wrongNested, Defaulted $defaulted, Extra $extra, Partial $partial) {
    animals($dogs);
    anything(new ArrayBag());
    anything($defaulted);
    animals($extra);
    nestedDogs($nested);
    nestedDogs($wrongNested);
    invariantDogs($dogs);
    invariantDogs($animals);
    stringKeys($partial);
    anything($partial);
    invariantDogs(new ArrayBag());
}
"#;
    let messages = problems(source, ARGUMENT_TYPE);
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert!(messages[0].starts_with("$wrongNested:"), "{messages:?}");
    assert!(messages[1].starts_with("$animals:"), "{messages:?}");
    assert!(messages[2].starts_with("$partial:"), "{messages:?}");
}
#[test]
fn bundled_array_access_contracts_follow_template_defaults_through_prefixed_extends() {
    let source = r#"<?php
namespace Stubbed;
class Article {}
/**
 * @template TKey of array-key = int
 * @template-covariant T = mixed
 * @phpstan-extends \ArrayAccess<TKey, T>
 */
interface Items extends \ArrayAccess {}
/** @template-implements Items<string, Article> */
abstract class Articles implements Items {}
/** @param Items<int, Article> $items */
function read(Items $items, Items $bare, Articles $articles) {
    $direct = $items[0];
    $unknown = $bare[0];
    $keyed = $articles['slug'];
}
"#;
    let path = PathBuf::from("/project/stubbed-items.php");
    let db = db_with(&[(path.clone(), source.into())]);
    let at = |needle: &str| {
        let offset = source.rfind(needle).unwrap() + 1;
        rustphp_semantic::php::query::type_at(
            &db,
            &path,
            rustphp_core::TextSize::new(offset as u32),
        )
        .unwrap()
        .to_string()
    };
    assert_eq!(at("$direct ="), "\\Stubbed\\Article");
    assert_eq!(at("$unknown ="), "mixed");
    assert_eq!(at("$keyed ="), "\\Stubbed\\Article");
}
