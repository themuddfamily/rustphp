//! Native inspection entry points; these fixtures do not execute PHP.
use super::super::{inspect_with, registry::DOC_SIGNATURE_MISMATCH, Options};
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{path::Path, sync::Arc};
fn diagnostics(code: &str) -> Vec<crate::inspections::Problem> {
    let source = MemorySource::new();
    source.insert("/project/example.php", code);
    let db = PhpDb::new(Arc::new(source));
    inspect_with(&db, Path::new("/project/example.php"), &Options::default())
        .into_iter()
        .filter(|p| p.diagnostic.code == DOC_SIGNATURE_MISMATCH)
        .collect()
}
#[test]
fn missing_reordered_and_duplicate_parameters_have_actual_inspection_diagnostics() {
    let code = r"<?php
/**
 * @param int $second
 * @param int $first
 * @param int $first repeated explanation
 */
function target(int $first,int $second,string $third):void{}
";
    let problems = diagnostics(code);
    for expected in [
        "declaration order",
        "Duplicate PHPDoc @param '$first'",
        "missing @param '$third'",
    ] {
        assert!(
            problems
                .iter()
                .any(|p| p.diagnostic.message.contains(expected)),
            "{problems:?}"
        );
    }
    assert!(problems
        .iter()
        .find(|p| p.diagnostic.message.starts_with("Duplicate"))
        .unwrap()
        .fixes
        .is_empty());
}
#[test]
fn synchronization_corrects_proven_types_order_and_missing_tags_without_losing_prose_or_native_source(
) {
    let code = r"<?php
/**
 * Keep summary and prose.
 *
 * @param int $second second description
 * @param string $first first description
 * @return string return explanation
 * @deprecated retain this note
 */
function target(int $first,int $second=2,string $third='x'):int{return 1;}
";
    let problems = diagnostics(code);
    assert!(
        problems
            .iter()
            .any(|p| p.diagnostic.message.contains("@return")
                && p.diagnostic.message.contains("incompatible")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.diagnostic.message.contains("@param '$first'")
                && p.diagnostic.message.contains("incompatible")),
        "{problems:?}"
    );
    let incompatible = problems
        .iter()
        .find(|problem| {
            problem.diagnostic.message.contains("@param '$first'")
                && problem.diagnostic.message.contains("incompatible")
        })
        .unwrap();
    assert_eq!(
        &code[std::ops::Range::<usize>::from(incompatible.diagnostic.range)],
        "string"
    );
    assert!(problems
        .iter()
        .any(|problem| problem.diagnostic.message.contains("declaration order")));
    let fix = problems
        .iter()
        .flat_map(|p| &p.fixes)
        .find(|f| f.title == "Synchronize PHPDoc with signature")
        .unwrap();
    let updated = rustphp_refactor::php::apply_edits(code, &fix.edits);
    for retained in [
        "Keep summary and prose.",
        "first description",
        "second description",
        "return explanation",
        "@deprecated retain this note",
        "function target(int $first,int $second=2,string $third='x'):int{return 1;}",
    ] {
        assert!(updated.contains(retained), "{updated}");
    }
    assert!(
        updated.find("$first first description").unwrap()
            < updated.find("$second second description").unwrap()
    );
    assert!(
        updated.contains("@param int $first first description"),
        "{updated}"
    );
    assert!(updated.contains("@param string $third"), "{updated}");
    assert!(
        updated.contains("@return int return explanation"),
        "{updated}"
    );
    assert!(diagnostics(&updated).is_empty(), "{updated}");
}
#[test]
fn prefixed_refinements_equivalent_dialects_templates_and_covariant_returns_are_legitimate() {
    let code = r"<?php
class Base {} class Child extends Base {}
/**
 * @param mixed $items portability annotation
 * @phpstan-param list<Child> $items precise list
 * @psalm-param list<Child> $items equivalent different dialect
 * @return object portable
 * @phpstan-return Child refined
 * @psalm-return Child equivalent
 */
function collection(array $items):Base{return new Child();}
/**
 * @template T of Base
 * @param T $value
 * @return T
 */
function identity(Base $value):Base{return $value;}
/** @return 'ready' */ function literal():string{return 'ready';}
/** @param 'price $amount' $label */function literalParameter(string $label):void{}
/** @return non-empty-list<Child> */function values():array{return [new Child()];}
/** @param callable(int):string $callback */function invoke(callable $callback):void{}
";
    assert!(diagnostics(code).is_empty(), "{:?}", diagnostics(code));
}
#[test]
fn effective_prefixed_return_is_checked_without_rejecting_portability_fallbacks() {
    let code = r"<?php
/**
 * @return string portable annotation
 * @phpstan-return positive-int actual contract
 */
function valid():int{return 1;}
/**
 * @return int portable annotation
 * @phpstan-return string stale analyzer contract
 */
function invalid():int{return 1;}
";
    let problems = diagnostics(code);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].diagnostic.range.start()
            > rustphp_core::TextSize::new(code.find("function valid").unwrap() as u32)
    );
    assert!(problems[0].diagnostic.message.contains("@return"));
}
#[test]
fn multiline_refinements_nullable_defaults_unresolved_types_and_function_templates_stay_conservative(
) {
    let code = r"<?php
/**
 * @param array{
 *   name: non-empty-string,
 *   callback?: callable(int):string
 * } $options useful details
 * @param int|null $legacy
 * @return array{name: string}
 */
function valid(array $options,int $legacy=null):array{return ['name'=>'a'];}
/** @return MissingDependency */function uncertain():OtherMissing{return load();}
/**
 * @template T
 * @param callable(T):T $callback
 * @return T
 */function generic(callable $callback){return $callback(null);}
";
    assert!(diagnostics(code).is_empty(), "{:?}", diagnostics(code));
}
#[test]
fn unknown_name_keeps_precise_rename_and_does_not_offer_a_prose_dropping_sync() {
    let code = r"<?php
/**
 * @param int $old authored description
 * @return int
 */
function renamed(int $current):int{return $current;}
";
    let problems = diagnostics(code);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].fixes[0].title, "Rename to '$current'");
    let updated = rustphp_refactor::php::apply_edits(code, &problems[0].fixes[0].edits);
    assert!(updated.contains("$current authored description"));
    assert!(diagnostics(&updated).is_empty());
}
#[test]
fn duplicate_returns_within_one_dialect_are_reported_but_not_destructively_removed() {
    let code = r"<?php
/**
 * @return int first explanation
 * @return int second explanation
 * @phpstan-return positive-int refined
 */function target():int{return 1;}
";
    let problems = diagnostics(code);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0]
        .diagnostic
        .message
        .contains("Duplicate PHPDoc @return"));
    assert!(problems[0].fixes.is_empty());
}
#[test]
fn prose_only_docs_and_variadic_ahead_of_signature_helpers_are_not_forced_into_full_tag_lists() {
    let code = r"<?php
/** A fully native signature needs no duplicate documentation. */function native(int $value):int{return $value;}
/**
 * @param int $first
 * @param string $legacy
 */function dynamic(int $first /*, string $legacy */){return func_get_arg(1);}
/** @param int ...$values */function many(int ...$values):void{}
";
    assert!(diagnostics(code).is_empty(), "{:?}", diagnostics(code));
}
