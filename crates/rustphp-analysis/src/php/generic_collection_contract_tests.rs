//! Real bundled declarations exercise native semantic and inspection consumers.
//! No PHP engine runs; fixtures are unexecuted until central verification.
use super::*;
use rustphp_core::TextSize;
use rustphp_semantic::php::{query::type_at, PhpType};
fn database(source: &str) -> (PhpDb, PathBuf) {
    let path = PathBuf::from("/project/generic-contracts.php");
    (db_with(&[(path.clone(), source.into())]), path)
}
/// The type of the last occurrence of `expression`. Boundary offsets prefer
/// variable and string tokens, so method calls are selected by their name
/// and offset accesses by their closing bracket.
fn expression(db: &PhpDb, path: &Path, source: &str, expression: &str) -> PhpType {
    let start = source.rfind(expression).unwrap();
    let at = match expression.find("->") {
        Some(arrow) => start + arrow + 2,
        None => start + expression.len() - 1,
    };
    type_at(db, path, TextSize::new(at as u32)).unwrap()
}
fn mismatches(db: &PhpDb, path: &Path, source: &str) -> Vec<String> {
    inspect_with(db, path, &Options::default())
        .into_iter()
        .filter(|problem| problem.diagnostic.code == ARGUMENT_TYPE)
        .map(|problem| source[problem.diagnostic.range].to_string())
        .collect()
}
#[test]
fn bundled_generator_send_input_and_yield_return_contracts_are_all_live() {
    let source = r#"<?php namespace Acceptance;
class Sent {} class Yielded {} class Finished {} class Wrong {}
/** @param \Generator<int,Yielded,Sent,Finished> $g */
function inspectGenerator(\Generator $g, Sent $ok, Wrong $bad) {
    $yielded=$g->send($ok);
    $finished=$g->getReturn();
    $g->send($bad);
}
"#;
    let (db, path) = database(source);
    assert_eq!(
        expression(&db, &path, source, "$g->send($ok)"),
        PhpType::nullable(PhpType::named("Acceptance\\Yielded"))
    );
    assert_eq!(
        expression(&db, &path, source, "$g->getReturn()"),
        PhpType::named("Acceptance\\Finished")
    );
    assert_eq!(mismatches(&db, &path, source), ["$bad"]);
}
#[test]
fn bundled_array_access_checks_keys_and_written_values_without_erasing_receiver() {
    // Weak mode leaves non-final objects at a `string` boundary unproven
    // (a `__toString` subclass may exist); strict mode rejects the key.
    let source = r#"<?php declare(strict_types=1); namespace Acceptance;
class Value {} class Wrong {}
/** @param \ArrayAccess<string,Value> $store */
function inspectStore(\ArrayAccess $store, Value $ok, Wrong $bad) {
    $before=$store['first'];
    $store['second']=$ok;
    $after=$store['second'];
    $store['wrong']=$bad;
    $store[]=$ok;
    $store[]=$bad;
    $invalid=$store[new \stdClass];
    $store[new \stdClass]=$ok;
}
"#;
    let (db, path) = database(source);
    for read in ["$store['first']", "$store['second']"] {
        assert_eq!(
            expression(&db, &path, source, read),
            PhpType::named("Acceptance\\Value")
        );
    }
    let mut actual = mismatches(&db, &path, source);
    actual.sort();
    let mut expected = vec!["$bad", "$bad", "new \\stdClass", "new \\stdClass"];
    expected.sort();
    assert_eq!(actual, expected);
}
#[test]
fn inherited_generic_offset_contracts_and_local_template_shadowing_are_distinct() {
    let source = r#"<?php namespace Acceptance;
class Value {} class Wrong {}
/**
 * @template K
 * @template V
 * @implements \ArrayAccess<K,V>
 */
abstract class Map implements \ArrayAccess {}
/** @extends Map<string,Value> */
abstract class Values extends Map {}
/** @template T */
class Shadow {
    /**
     * @template T
     * @param T $value
     * @return T
     */
    function same($value) { return $value; }
}
/** @param Shadow<Value> $shadow */
function inspectMap(Values $map, Value $ok, Wrong $bad, Shadow $shadow) {
    $map['good']=$ok; $map['bad']=$bad;
    $value=$map['good'];
    $number=$shadow->same(42);
}
"#;
    let (db, path) = database(source);
    assert_eq!(
        expression(&db, &path, source, "$map['good']"),
        PhpType::named("Acceptance\\Value")
    );
    assert_eq!(
        expression(&db, &path, source, "$shadow->same(42)"),
        PhpType::IntLiteral(42)
    );
    assert_eq!(mismatches(&db, &path, source), ["$bad"]);
}
#[test]
fn namespaced_lookalikes_and_mixin_only_offsets_do_not_gain_native_contracts() {
    let source = r#"<?php namespace Other;
/**
 * @template K
 * @template V
 */
interface ArrayAccess {
    /**
     * @param K $key
     * @param V $value
     */
    function offsetSet($key,$value);
}
/** @implements ArrayAccess<string,int> */
abstract class Lookalike implements ArrayAccess {}
/** @mixin \ArrayAccess<string,int> */
class MixinOnly {}
function unknown(Lookalike $fake,MixinOnly $mixin,$dynamic) {
    $fake['key']=new \stdClass;
    $mixin['key']=new \stdClass;
    $dynamic['key']=new \stdClass;
}
"#;
    let (db, path) = database(source);
    assert!(mismatches(&db, &path, source).is_empty());
}
