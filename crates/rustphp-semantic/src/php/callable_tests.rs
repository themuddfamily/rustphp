use crate::php::{
    completion::{self, CompletionOptions},
    db::{MemorySource, PhpDb},
    names::NameContext,
    query::type_at,
    signature::signature_help,
    types::{self, PhpType},
};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};
const DECLARATIONS: &str = r#"<?php
namespace Fixture;
class Base {}
class Leaf extends Base {}
class User { public function name(): string { return 'name'; } }
function format(int &$number,string $suffix=''): string { return 'formatted'; }
class Service {
    public function format(int $number): string { return 'formatted'; }
    public static function count(string ...$words): int { return 1; }
}
/**
 * @template T = string
 * @param T $value
 * @return T
 */
function identity($value=null) { return $value; }
/**
 * @template T
 * @template U
 * @param T $value
 * @param callable(T):U $mapper
 * @return U
 */
function map($value,$mapper) { return $mapper($value); }
class Mapper {
    /**
     * @template T
     * @template U
     * @param T $value
     * @param callable(T):U $mapper
     * @return U
     */
    public function map($value,$mapper) { return $mapper($value); }
}
"#;
fn database(code: &str) -> PhpDb {
    let source = MemorySource::new();
    source.insert("/p/lib.php", DECLARATIONS);
    source.insert("/p/main.php", code);
    PhpDb::new(Arc::new(source))
}
fn ty(db: &PhpDb, code: &str, needle: &str) -> PhpType {
    type_at(
        db,
        Path::new("/p/main.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}
fn parse(text: &str) -> PhpType {
    types::parse_doc_type_str(text, &NameContext::default())
        .unwrap()
        .base_type()
}
#[test]
fn phpdoc_preserves_nested_named_optional_variadic_reference_and_return_contracts() {
    let ty=parse("callable(int &$number, \\Closure(string): bool $predicate=, string ...$rest): array<int, string>");
    let signature = ty.callable_signature().unwrap();
    assert_eq!(signature.params.len(), 3);
    assert_eq!(signature.params[0].name.as_deref(), Some("number"));
    assert!(signature.params[0].by_ref);
    assert!(signature.params[1].optional);
    assert!(
        signature.params[1]
            .ty
            .callable_signature()
            .unwrap()
            .is_closure
    );
    assert!(signature.params[2].variadic);
    assert_eq!(
        *signature.return_type,
        PhpType::array(PhpType::Int, PhpType::String)
    );
    assert!(
        parse("callable(int&, string=): bool")
            .callable_signature()
            .unwrap()
            .params[0]
            .by_ref
    );
    assert_eq!(parse("callable"), PhpType::Callable);
    assert_eq!(parse("\\Closure"), PhpType::named("Closure"));
    let roundtrip = ty.to_string();
    assert_eq!(parse(&roundtrip), ty, "{roundtrip}");
    assert!(types::parse_doc_type_str(
        "callable(int, ...string, bool): void",
        &NameContext::default()
    )
    .is_none());
}
#[test]
fn closures_arrows_use_real_parameter_types_captures_and_declared_results() {
    let code="<?php namespace Fixture; $captured=42; $closure=function(int &$number,string ...$words) use ($captured): string { return 'text'; }; $closure; $snapshot=function() use ($captured) { return $captured; }; $captured='later'; $before=$snapshot(); $before; $arrow=fn(int $n)=>$captured; $arrow; $text=$arrow(1); $text; $ref=function() use (&$captured) { return $captured; }; $captured=12; $unknown=$ref(); $unknown;";
    let db = database(code);
    let closure = ty(&db, code, "$closure;");
    let signature = closure.callable_signature().unwrap();
    assert!(signature.is_closure);
    assert!(
        !signature.by_ref,
        "by-ref parameter must not imply a reference return"
    );
    assert!(signature.params[0].by_ref);
    assert!(signature.params[1].variadic);
    assert_eq!(*signature.return_type, PhpType::String);
    assert_eq!(ty(&db, code, "$before;"), PhpType::IntLiteral(42));
    assert_eq!(
        ty(&db, code, "$text;"),
        PhpType::StringLiteral("later".into())
    );
    assert_eq!(ty(&db, code, "$unknown;"), PhpType::Mixed);
}
#[test]
fn union_invocation_direct_invoke_and_partial_return_are_preserved() {
    let code="<?php $callback=$condition ? fn():int=>1 : fn():string=>'text'; $value=$callback(); $value; $closure=fn(int $n):string=>'text'; $direct=$closure->__invoke(1); $direct; $partial=function($condition) { if ($condition) return 42; }; $result=$partial(true); $result;";
    let db = database(code);
    assert_eq!(
        ty(&db, code, "$value;"),
        PhpType::union([PhpType::Int, PhpType::String])
    );
    assert_eq!(ty(&db, code, "$direct;"), PhpType::String);
    assert_eq!(
        ty(&db, code, "$result;"),
        PhpType::union([PhpType::IntLiteral(42), PhpType::Null])
    );
}
#[test]
fn first_class_functions_instance_static_and_generic_defaults_are_not_invocations() {
    let code="<?php namespace Fixture; $pointer=format(...); $pointer; $number=1; $formatted=$pointer($number); $formatted; $service=new Service(); $method=$service->format(...); $method; $string=$method(1); $string; $static=Service::count(...); $count=$static('a','b'); $count; $generic=identity(...); $actual=$generic(42); $actual; $default=$generic(); $default; $returned=identity($generic); $retained=$returned(); $retained;";
    let db = database(code);
    let pointer = ty(&db, code, "$pointer;");
    let signature = pointer.callable_signature().unwrap();
    assert!(!signature.by_ref);
    assert!(signature.params[0].by_ref);
    assert!(signature.params[1].optional);
    for (needle, expected) in [
        ("$formatted;", PhpType::String),
        ("$string;", PhpType::String),
        ("$count;", PhpType::Int),
        ("$actual;", PhpType::IntLiteral(42)),
        ("$default;", PhpType::String),
        ("$retained;", PhpType::String),
    ] {
        assert_eq!(ty(&db, code, needle), expected, "{needle}");
    }
}
#[test]
fn contextual_generic_callbacks_bind_parameters_and_results_for_functions_and_methods() {
    let code="<?php namespace Fixture; $name=map(new User(),fn($user)=>$user->name()); $name; $mapper=new Mapper(); $other=$mapper->map(new User(),function($user) { return $user->name(); }); $other; $named=map(mapper:fn($user)=>$user->name(),value:new User()); $named;";
    let db = database(code);
    for needle in ["$name;", "$other;", "$named;"] {
        assert_eq!(ty(&db, code, needle), PhpType::String, "{needle}");
    }
}
#[test]
fn phpdoc_callable_variables_provide_named_argument_help_and_completion() {
    let code="<?php /** @var callable(int $number, string $suffix=): bool $callback */ $callback; $result=$callback(number: 1, suffix: 'x'); $result;";
    let db = database(code);
    assert_eq!(ty(&db, code, "$result;"), PhpType::Bool);
    let offset = code.find("suffix: 'x'").unwrap() + "suffix: ".len();
    let help = signature_help(&db, Path::new("/p/main.php"), TextSize::new(offset as u32)).unwrap();
    assert!(help.label.contains("int $number"), "{}", help.label);
    assert_eq!(help.active, Some(1));
    let partial = "<?php $callback=fn(int $number,string $suffix=''):bool=>true; $callback(su);";
    let db = database(partial);
    let offset = partial.rfind("su)").unwrap() + 2;
    let completion = completion::complete(
        &db,
        Path::new("/p/main.php"),
        partial,
        offset,
        &CompletionOptions::default(),
    );
    assert!(completion.items.iter().any(|i| i.label == "suffix:"));
    let unknown = "<?php /** @var callable(int):bool $callback */ $callback; $callback(ar);";
    let db = database(unknown);
    let offset = unknown.rfind("ar)").unwrap() + 2;
    let completion = completion::complete(
        &db,
        Path::new("/p/main.php"),
        unknown,
        offset,
        &CompletionOptions::default(),
    );
    assert!(!completion.items.iter().any(|i| i.label == "arg1:"));
}
#[test]
fn callable_compatibility_is_contravariant_in_parameters_and_covariant_in_returns() {
    let db = database("<?php");
    let wide = parse("callable(\\Fixture\\Base $item): \\Fixture\\Leaf");
    let narrow = parse("callable(\\Fixture\\Leaf $item): \\Fixture\\Base");
    assert!(completion::assignable(&db, &wide, &narrow));
    assert!(!completion::assignable(
        &db,
        &parse("callable(int): string"),
        &parse("callable(mixed): string")
    ));
    assert!(completion::assignable(
        &db,
        &parse("callable(mixed): string"),
        &parse("callable(int): string")
    ));
    assert!(!completion::assignable(&db, &narrow, &wide));
    assert!(!completion::assignable(
        &db,
        &parse("callable(int, string): bool"),
        &parse("callable(int): bool")
    ));
    assert!(completion::assignable(
        &db,
        &parse("callable(int, string=): bool"),
        &parse("callable(int): bool")
    ));
    assert!(!completion::assignable(
        &db,
        &parse("callable(int &$left): bool"),
        &parse("callable(int $left): bool")
    ));
    assert!(!completion::assignable(
        &db,
        &parse("callable(int $wrong): bool"),
        &parse("callable(int $name): bool")
    ));
    assert!(completion::assignable(
        &db,
        &parse("\\Closure(int): string"),
        &PhpType::Callable
    ));
    assert!(completion::assignable(
        &db,
        &parse("\\Closure(int): string"),
        &PhpType::named("Closure")
    ));
}
#[test]
fn substitution_erasure_union_display_and_callback_variance_visit_nested_types() {
    let names = NameContext {
        templates: vec!["T".into()],
        ..Default::default()
    };
    let callback = types::parse_doc_type_str("callable(T): array<int,T>", &names).unwrap();
    let concrete = callback.substitute(None, &[("T".into(), PhpType::String)]);
    assert_eq!(
        concrete.callable_signature().unwrap().params[0].ty,
        PhpType::String
    );
    assert_eq!(
        *concrete.callable_signature().unwrap().return_type,
        PhpType::array(PhpType::Int, PhpType::String)
    );
    assert_eq!(
        callback
            .erase_templates()
            .callable_signature()
            .unwrap()
            .params[0]
            .ty,
        PhpType::Mixed
    );
    let union = PhpType::union([concrete, PhpType::Null]);
    assert_eq!(parse(&union.to_string()), union);
    let errors = types::check_template_variance(
        &callback,
        types::TemplateTypePosition::Return,
        &[("T".into(), types::TemplateVariance::Covariant)],
        &|_, _| None,
    );
    assert_eq!(errors.len(), 1);
    assert!(matches!(
        errors[0].path[0],
        types::TemplateTypePath::CallableParameter(0)
    ));
}
#[test]
fn static_closures_do_not_capture_this_and_reference_results_keep_markers() {
    let code="<?php class Example { public function closures() { $normal=fn()=>$this; $normal; $static=static fn()=>$this; $static; $reference=function &(&$parameter) { return $parameter; }; $reference; } }";
    let db = database(code);
    let normal = ty(&db, code, "$normal;");
    assert_eq!(
        *normal.callable_signature().unwrap().return_type,
        PhpType::named("Example")
    );
    let static_ = ty(&db, code, "$static;");
    assert_eq!(
        *static_.callable_signature().unwrap().return_type,
        PhpType::Mixed
    );
    let reference = ty(&db, code, "$reference;");
    assert!(reference.callable_signature().unwrap().by_ref);
}

#[test]
fn reference_capture_results_are_not_creation_time_snapshots() {
    let code = "<?php $captured='before';$snapshot=function()use($captured){return $captured;};$reference=function()use(&$captured){return $captured;};$written=function()use(&$captured){$captured=7;return $captured;};$declared=function()use(&$captured):string{return $captured;};$captured=12;$snapshotResult=$snapshot();$snapshotResult;$referenceResult=$reference();$referenceResult;$writtenResult=$written();$writtenResult;$declaredResult=$declared();$declaredResult;";
    let db = database(code);
    assert_eq!(
        ty(&db, code, "$snapshotResult;"),
        PhpType::StringLiteral("before".into())
    );
    assert_eq!(ty(&db, code, "$referenceResult;"), PhpType::Mixed);
    assert_eq!(ty(&db, code, "$writtenResult;"), PhpType::IntLiteral(7));
    assert_eq!(ty(&db, code, "$declaredResult;"), PhpType::String);
}
