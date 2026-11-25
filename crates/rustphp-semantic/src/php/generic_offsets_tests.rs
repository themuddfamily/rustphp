use super::*;
use crate::php::{query::type_at, MemorySource};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
// These are the physical global contracts from reference-ide-stubs Core/Core_c.php
// and standard/_types.php; the analysis integration also loads bundled stubs.
// PHPDoc tags are recognized at line starts only.
const CONTRACTS: &str = r#"<?php
namespace {
/**
 * @template TKey
 * @template TValue
 */
interface ArrayAccess {
    /**
     * @param TKey $offset
     * @return TValue
     */
    function offsetGet(mixed $offset): mixed;
    /**
     * @param TKey $offset
     * @param TValue $value
     */
    function offsetSet(mixed $offset, mixed $value): void;
    /** @param TKey $offset */
    function offsetExists(mixed $offset): bool;
    /** @param TKey $offset */
    function offsetUnset(mixed $offset): void;
}
/**
 * @template-covariant TKey
 * @template-covariant TYield
 * @template TSend
 * @template-covariant TReturn
 */
final class Generator {
    /**
     * @param TSend $value
     * @return TYield|null
     */
    function send(mixed $value): mixed {}
    /** @return TReturn */
    function getReturn(): mixed {}
}
}
namespace Fixture {
class Value {}
class Result {}
/**
 * @template K
 * @template V
 * @implements \ArrayAccess<K,V>
 */
abstract class Store implements \ArrayAccess {}
/** @template T */
class Shadow {
    /**
     * @template T
     * @param T $value
     * @return T
     */
    function same($value) { return $value; }
}
class Duck {
    /** @return string */
    function offsetGet($key) { return 'duck'; }
}
/** @mixin \ArrayAccess<string,int> */
class MixinOnly {}
}
"#;
fn database(source: &str) -> PhpDb {
    let memory = MemorySource::new();
    memory.insert("/p/contracts.php", CONTRACTS);
    memory.insert("/p/use.php", source);
    PhpDb::new(Arc::new(memory))
}
fn observed(db: &PhpDb, source: &str, expression: &str) -> PhpType {
    let at = source.find(expression).unwrap() + expression.len() - 1;
    type_at(db, Path::new("/p/use.php"), TextSize::new(at as u32)).unwrap()
}
#[test]
fn generator_send_and_return_bind_all_receiver_arguments() {
    let source = "<?php\n/** @param \\Generator<int,\\Fixture\\Value,string,\\Fixture\\Result> $stream */\nfunction useStream(\\Generator $stream) { $sent=$stream->send('input'); $result=$stream->getReturn(); }";
    let db = database(source);
    assert_eq!(
        observed(&db, source, "$stream->send('input')"),
        PhpType::nullable(PhpType::named("Fixture\\Value"))
    );
    assert_eq!(
        observed(&db, source, "$stream->getReturn()"),
        PhpType::named("Fixture\\Result")
    );
    let receiver = PhpType::Named {
        fqn: "Generator".into(),
        args: vec![
            PhpType::Int,
            PhpType::named("Fixture\\Value"),
            PhpType::String,
            PhpType::named("Fixture\\Result"),
        ],
    };
    let member = db.member(&receiver, MemberKind::Method, "send").unwrap();
    assert_eq!(member.method.unwrap().params[0].ty, PhpType::String);
}
#[test]
fn inherited_array_access_reads_and_writes_keep_key_value_and_source_identity() {
    let source = "<?php\n/** @param \\Fixture\\Store<string,\\Fixture\\Value> $store */\nfunction useStore(\\Fixture\\Store $store) { $before=$store['first']; $store['second']=new \\Fixture\\Value; $after=$store['second']; $after; }";
    let db = database(source);
    for expression in ["$store['first']", "$store['second']"] {
        // Closing bracket selects the access, not its key or receiver leaf;
        // rfind selects the read after the write for the second expression.
        let at = source.rfind(expression).unwrap() + expression.len() - 1;
        let ty = type_at(&db, Path::new("/p/use.php"), TextSize::new(at as u32)).unwrap();
        assert_eq!(ty, PhpType::named("Fixture\\Value"));
    }
    // The write invoked offsetSet on the object; the receiver stays a Store.
    let at = source.find("$after; }").unwrap() + 1;
    assert_eq!(
        type_at(&db, Path::new("/p/use.php"), TextSize::new(at as u32)).unwrap(),
        PhpType::named("Fixture\\Value")
    );
    let receiver = PhpType::Named {
        fqn: "Fixture\\Store".into(),
        args: vec![PhpType::String, PhpType::named("Fixture\\Value")],
    };
    let setter = db.array_access_method(&receiver, "offsetSet").unwrap();
    let parameters = setter.method.unwrap().params;
    assert_eq!(parameters[0].ty, PhpType::String);
    assert_eq!(parameters[1].ty, PhpType::named("Fixture\\Value"));
    assert_eq!(setter.location.path, Path::new("/p/contracts.php"));
}
#[test]
fn duck_methods_and_method_local_templates_keep_their_existing_meaning() {
    let source = "<?php\n/** @param \\Fixture\\Shadow<string> $shadow */\nfunction f(\\Fixture\\Shadow $shadow, \\Fixture\\Duck $duck) { $a=$shadow->same(42); $b=$duck['key']; }";
    let db = database(source);
    assert_eq!(
        observed(&db, source, "$shadow->same(42)"),
        PhpType::IntLiteral(42)
    );
    assert_eq!(observed(&db, source, "$duck['key']"), PhpType::String);
    assert!(db
        .array_access_method(&PhpType::named("Fixture\\Duck"), "offsetSet")
        .is_none());
    assert!(db
        .array_access_method(&PhpType::named("Fixture\\MixinOnly"), "offsetSet")
        .is_none());
}
#[test]
fn duplicate_interface_and_overlay_changes_never_reuse_stale_constraints() {
    let db = database("<?php");
    let receiver = PhpType::Named {
        fqn: "Fixture\\Store".into(),
        args: vec![PhpType::String, PhpType::Int],
    };
    assert!(db.array_access_method(&receiver, "offsetSet").is_some());
    db.set_overlay(
        "/p/contracts.php",
        &CONTRACTS.replace("@param TValue $value", "@param bool $value"),
    );
    assert_eq!(
        db.array_access_method(&receiver, "offsetSet")
            .unwrap()
            .method
            .unwrap()
            .params[1]
            .ty,
        PhpType::Bool
    );
    let memory = MemorySource::new();
    memory.insert("/p/contracts.php", CONTRACTS);
    memory.insert("/p/duplicate.php", "<?php interface ArrayAccess {}");
    let ambiguous = PhpDb::new(Arc::new(memory));
    assert!(ambiguous
        .array_access_method(&receiver, "offsetSet")
        .is_none());
}
