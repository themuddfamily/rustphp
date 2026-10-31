//! Vendor-shaped generic collections (Doctrine `Collection<TKey, T>` and
//! Laravel `Collection<TKey, TValue>`), modelled on the real library PHPDoc:
//! template defaults, `@template-extends`/`@template-implements`, closure
//! callbacks binding method templates and `static<TKey, TMapValue>` returns.
use crate::php::{
    db::{MemorySource, PhpDb},
    query::type_at,
    PhpType as P,
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
const DOCTRINE: &str = r#"<?php
namespace Doctrine\Common\Collections;
/**
 * @psalm-template TKey of array-key
 * @template-covariant T
 * @template-extends \IteratorAggregate<TKey, T>
 */
interface ReadableCollection extends \Countable, \IteratorAggregate
{
    /** @psalm-return T|false */
    public function first();
    /** @psalm-return T|false */
    public function last();
    /**
     * @param string|int $key
     * @psalm-param TKey $key
     * @psalm-return T|null
     */
    public function get(string|int $key);
    /**
     * @psalm-param \Closure(T, TKey):bool $p
     * @psalm-return ReadableCollection<TKey, T>
     */
    public function filter(\Closure $p);
    /**
     * @psalm-template U
     * @psalm-param \Closure(T):U $func
     * @psalm-return ReadableCollection<TKey, U>
     */
    public function map(\Closure $func);
    /** @psalm-return list<T> */
    public function getValues();
    /** @psalm-return array<TKey, T> */
    public function toArray();
}
/**
 * @psalm-template TKey of array-key
 * @template-covariant T
 * @template-extends ReadableCollection<TKey, T>
 * @template-extends \ArrayAccess<TKey, T>
 */
interface Collection extends ReadableCollection, \ArrayAccess
{
    /** @psalm-param T $element */
    public function add(mixed $element);
    /**
     * @psalm-param TKey $key
     * @psalm-param T $value
     */
    public function set(string|int $key, mixed $value);
    /**
     * @psalm-param \Closure(T, TKey):bool $p
     * @psalm-return Collection<TKey, T>
     */
    public function filter(\Closure $p);
}
/**
 * @psalm-template TKey of array-key
 * @psalm-template T
 * @template-implements Collection<TKey,T>
 */
class ArrayCollection implements Collection
{
    /** @psalm-param array<TKey,T> $elements */
    public function __construct(array $elements = []) {}
    /** @psalm-return T|false */
    public function first() { return false; }
    /** @psalm-return T|false */
    public function last() { return false; }
    /** @psalm-return T|null */
    public function get(string|int $key) { return null; }
    /**
     * @psalm-param \Closure(T, TKey):bool $p
     * @psalm-return ArrayCollection<TKey,T>
     */
    public function filter(\Closure $p) { return $this; }
    /**
     * @psalm-template U
     * @psalm-param \Closure(T):U $func
     * @psalm-return ArrayCollection<TKey, U>
     */
    public function map(\Closure $func) { return $this; }
    /** @psalm-return list<T> */
    public function getValues() { return []; }
    /** @psalm-return array<TKey, T> */
    public function toArray() { return []; }
    public function add(mixed $element) {}
    public function set(string|int $key, mixed $value) {}
    public function offsetExists(mixed $offset): bool { return false; }
    public function offsetGet(mixed $offset): mixed { return null; }
    public function offsetSet(mixed $offset, mixed $value): void {}
    public function offsetUnset(mixed $offset): void {}
    public function count(): int { return 0; }
    public function getIterator(): \Traversable { return new \ArrayIterator([]); }
}
"#;
const LARAVEL: &str = r#"<?php
namespace Illuminate\Support;
/**
 * @template TKey of array-key
 * @template TValue
 * @extends \IteratorAggregate<TKey, TValue>
 */
interface Enumerable extends \Countable, \IteratorAggregate
{
    /**
     * @template TMapValue
     * @param callable(TValue, TKey): TMapValue $callback
     * @return static<TKey, TMapValue>
     */
    public function map(callable $callback);
}
/**
 * @template TKey of array-key
 * @template TValue
 * @implements \ArrayAccess<TKey, TValue>
 * @implements Enumerable<TKey, TValue>
 */
class Collection implements \ArrayAccess, Enumerable
{
    /** @var array<TKey, TValue> */
    protected $items = [];
    /** @param iterable<TKey, TValue>|null $items */
    public function __construct($items = []) {}
    /** @return array<TKey, TValue> */
    public function all() { return $this->items; }
    /**
     * @template TMapValue
     * @param callable(TValue, TKey): TMapValue $callback
     * @return static<TKey, TMapValue>
     */
    public function map(callable $callback) { return new static(); }
    /**
     * @template TFirstDefault
     * @param (callable(TValue, TKey): bool)|null $callback
     * @param TFirstDefault|(\Closure(): TFirstDefault) $default
     * @return TValue|TFirstDefault
     */
    public function first(?callable $callback = null, $default = null) { return $default; }
    /**
     * @param (callable(TValue, TKey): bool)|null $callback
     * @return static
     */
    public function filter(?callable $callback = null) { return $this; }
    /**
     * @param string|int|array<array-key, string>|null $value
     * @param string|null $key
     * @return static<array-key, mixed>
     */
    public function pluck($value, $key = null) { return new static(); }
    /**
     * @template TKeyByKey of array-key
     * @param (callable(TValue, TKey): TKeyByKey)|array<array-key, string>|string $keyBy
     * @return static<TKeyByKey, TValue>
     */
    public function keyBy($keyBy) { return new static(); }
    public function offsetExists(mixed $offset): bool { return false; }
    public function offsetGet(mixed $offset): mixed { return null; }
    public function offsetSet(mixed $offset, mixed $value): void {}
    public function offsetUnset(mixed $offset): void {}
    public function count(): int { return 0; }
    public function getIterator(): \Traversable { return new \ArrayIterator([]); }
}
namespace Illuminate\Database\Eloquent;
/**
 * @template TKey of array-key
 * @template TModel of Model
 * @extends \Illuminate\Support\Collection<TKey, TModel>
 */
class Collection extends \Illuminate\Support\Collection
{
    /**
     * @param (callable(TModel, TKey): bool)|null $callback
     * @return static<TKey, TModel>
     */
    public function filter(?callable $callback = null) { return $this; }
}
abstract class Model {}
"#;
fn database(code: &str) -> PhpDb {
    let files = MemorySource::new();
    files.insert("/vendor/doctrine.php", DOCTRINE);
    files.insert("/vendor/laravel.php", LARAVEL);
    files.insert("/p/main.php", code);
    PhpDb::new(Arc::new(files))
}
/// The type of the last occurrence of `needle`, probed inside its first token.
fn inferred(db: &PhpDb, code: &str, needle: &str) -> P {
    let offset = code.rfind(needle).expect("needle") + 1;
    type_at(db, Path::new("/p/main.php"), TextSize::new(offset as u32))
        .unwrap_or_else(|| panic!("no type at {needle:?}"))
}
fn display(db: &PhpDb, code: &str, needle: &str) -> String {
    inferred(db, code, needle).to_string()
}
#[test]
fn doctrine_collection_members_bind_receiver_templates_and_callbacks() {
    let code = r#"<?php
namespace App;
use Doctrine\Common\Collections\ArrayCollection;
use Doctrine\Common\Collections\Collection;
class Article { public string $title = ''; }
class Blog {
    /** @var Collection<int, Article> */
    public Collection $articles;
    public function run(Article $article): void {
        $first = $this->articles->first(); $first;
        $one = $this->articles->get(0); $one;
        $kept = $this->articles->filter(fn($candidate) => $candidate->title !== ''); $kept;
        $titles = $this->articles->map(fn($item) => $item->title); $titles;
        $values = $this->articles->getValues(); $values;
        $array = $this->articles->toArray(); $array;
        foreach ($this->articles as $key => $each) { $key; $each; }
        $fresh = new ArrayCollection(); $fresh;
        $freshArray = $fresh->toArray(); $freshArray;
        $typed = new ArrayCollection(['a' => $article]); $typed;
        $typedFirst = $typed->first(); $typedFirst;
        $mapped = $typed->map(fn($item) => 42); $mapped;
    }
}
"#;
    let db = database(code);
    for (needle, expected) in [
        ("$first;", "\\App\\Article|false"),
        ("$one;", "\\App\\Article|null"),
        (
            "$kept;",
            "\\Doctrine\\Common\\Collections\\Collection<int, \\App\\Article>",
        ),
        ("$candidate->", "\\App\\Article"),
        (
            "$titles;",
            "\\Doctrine\\Common\\Collections\\ReadableCollection<int, string>",
        ),
        ("$values;", "list<\\App\\Article>"),
        ("$array;", "array<int, \\App\\Article>"),
        ("$key;", "int"),
        ("$each;", "\\App\\Article"),
        ("$freshArray;", "array<int|string, mixed>"),
        (
            "$typed;",
            "\\Doctrine\\Common\\Collections\\ArrayCollection<'a', \\App\\Article>",
        ),
        ("$typedFirst;", "\\App\\Article|false"),
        (
            "$mapped;",
            "\\Doctrine\\Common\\Collections\\ArrayCollection<'a', 42>",
        ),
    ] {
        assert_eq!(display(&db, code, needle), expected, "{needle}");
    }
}
#[test]
fn laravel_collection_map_first_pluck_and_eloquent_subclass_keep_static_arguments() {
    let code = r#"<?php
namespace App;
use Illuminate\Support\Collection;
use Illuminate\Database\Eloquent\Collection as EloquentCollection;
use Illuminate\Database\Eloquent\Model;
class User extends Model { public string $name = ''; public int $age = 0; }
/**
 * @param Collection<int, User> $users
 * @param EloquentCollection<int, User> $models
 */
function run(Collection $users, EloquentCollection $models): void {
    $names = $users->map(fn($user) => $user->name); $names;
    $ages = $users->map(fn(User $user, int $index) => $index); $ages;
    $first = $users->first(); $first;
    $firstOr = $users->first(null, 'none'); $firstOr;
    $plucked = $users->pluck('name'); $plucked;
    $filtered = $users->filter(fn($user) => $user->age > 1); $filtered;
    $keyed = $users->keyBy(fn($user) => $user->name); $keyed;
    $all = $users->all(); $all;
    $modelNames = $models->map(fn($model) => $model->name); $modelNames;
    $modelFirst = $models->first(); $modelFirst;
    $modelFiltered = $models->filter(); $modelFiltered;
    $empty = new Collection(); $empty;
    $emptyFirst = $empty->first(); $emptyFirst;
    $emptyAll = $empty->all(); $emptyAll;
    $typed = new Collection(['a' => 1]); $typed;
    $typedAll = $typed->all(); $typedAll;
    foreach ($models as $model) { $model; }
}
"#;
    let db = database(code);
    for (needle, expected) in [
        ("$names;", "\\Illuminate\\Support\\Collection<int, string>"),
        ("$ages;", "\\Illuminate\\Support\\Collection<int, int>"),
        ("$first;", "\\App\\User|null"),
        ("$firstOr;", "\\App\\User|'none'"),
        (
            "$plucked;",
            "\\Illuminate\\Support\\Collection<int|string, mixed>",
        ),
        (
            "$filtered;",
            "\\Illuminate\\Support\\Collection<int, \\App\\User>",
        ),
        (
            "$keyed;",
            "\\Illuminate\\Support\\Collection<string, \\App\\User>",
        ),
        ("$all;", "array<int, \\App\\User>"),
        (
            "$modelNames;",
            "\\Illuminate\\Database\\Eloquent\\Collection<int, string>",
        ),
        ("$modelFirst;", "\\App\\User|null"),
        (
            "$modelFiltered;",
            "\\Illuminate\\Database\\Eloquent\\Collection<int, \\App\\User>",
        ),
        ("$emptyFirst;", "mixed"),
        ("$emptyAll;", "array<int|string, mixed>"),
        ("$typed;", "\\Illuminate\\Support\\Collection<'a', 1>"),
        ("$typedAll;", "array<'a', 1>"),
        ("$model;", "\\App\\User"),
    ] {
        assert_eq!(display(&db, code, needle), expected, "{needle}");
    }
}
