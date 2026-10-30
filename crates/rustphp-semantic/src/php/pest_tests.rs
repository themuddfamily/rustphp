use super::*;
use crate::php::{
    db::{MemberKind, MemorySource},
    query::{resolve_at, type_at},
};
use rustphp_core::TextSize;
use std::sync::Arc;
const FRAMEWORK: &str = r#"<?php namespace PHPUnit\Framework;class TestCase {public function assertTrue(bool $value):void{}}
namespace Illuminate\Foundation\Testing;class TestCase extends \PHPUnit\Framework\TestCase {public function get(string $uri):\Illuminate\Testing\TestResponse{}}
trait RefreshDatabase {public function beginDatabaseTransaction():void{}}
namespace Illuminate\Testing;class TestResponse {public function assertOk():static{return $this;}}
namespace Tests;class TestCase extends \Illuminate\Foundation\Testing\TestCase {} class UnitCase extends \PHPUnit\Framework\TestCase {}
namespace App;class User{}
"#;
const DSL: &str = "<?php function test($description=null,$callback=null){} function it($description,$callback=null){} function beforeEach($callback){} function afterEach($callback){} function beforeAll($callback){} function uses(...$classes){} function pest(){}";
fn database(code: &str, configuration: &str) -> PhpDb {
    let source = MemorySource::new();
    source.insert("/p/vendor/pestphp/pest/src/Functions.php", DSL);
    source.insert("/p/vendor/framework.php", FRAMEWORK);
    source.insert("/p/tests/Pest.php", configuration);
    source.insert("/p/tests/Feature/HomeTest.php", code);
    let db = PhpDb::new(Arc::new(source));
    db.add_extension(Arc::new(Pest::new(Path::new("/p"))));
    db
}
fn context(db: &PhpDb, needle: &str) -> Option<FunctionContext> {
    let parsed = db
        .parse(Path::new("/p/tests/Feature/HomeTest.php"))
        .unwrap();
    let root = parsed.syntax_node();
    let text = root.text().to_string();
    let offset = text.find(needle).unwrap();
    let function = root
        .descendants()
        .find(|n| {
            n.text_range().start() == TextSize::new(offset as u32)
                && (ast::Closure::cast(n.clone()).is_some()
                    || ast::ArrowFunction::cast(n.clone()).is_some())
        })
        .unwrap();
    Pest::new(Path::new("/p")).function_context(
        db,
        Path::new("/p/tests/Feature/HomeTest.php"),
        &function,
    )
}
#[test]
fn scoped_laravel_test_context_reaches_real_return_member_and_navigation_consumers() {
    let code = "<?php it('home',function(){ $response=$this->get('/');$response; });";
    let db = database(
        code,
        "<?php pest()->extend(Tests\\TestCase::class)->in('Feature');",
    );
    assert_eq!(
        context(&db, "function()").unwrap().this_type,
        Some(PhpType::named("Tests\\TestCase"))
    );
    let ty = type_at(
        &db,
        Path::new("/p/tests/Feature/HomeTest.php"),
        TextSize::new(code.find("$response;").unwrap() as u32),
    )
    .unwrap();
    assert_eq!(ty, PhpType::named("Illuminate\\Testing\\TestResponse"));
    assert!(db.member(&ty, MemberKind::Method, "assertOk").is_some());
    let resolved = resolve_at(
        &db,
        Path::new("/p/tests/Feature/HomeTest.php"),
        TextSize::new(code.find("get(").unwrap() as u32),
    );
    assert!(resolved.is_some());
}
#[test]
fn aliases_file_bindings_hooks_traits_and_overlay_changes_are_observed() {
    let code="<?php use function it as example;beforeEach(function(){ $this->assertTrue(true); });example('x',fn()=> $this->get('/'));";
    let db=database(code,"<?php uses(Tests\\TestCase::class,Illuminate\\Foundation\\Testing\\RefreshDatabase::class)->in('Feature/*Test.php');");
    let expected = PhpType::Intersection(vec![
        PhpType::named("Tests\\TestCase"),
        PhpType::named("Illuminate\\Foundation\\Testing\\RefreshDatabase"),
    ]);
    assert_eq!(
        context(&db, "function()").unwrap().this_type,
        Some(expected.clone())
    );
    assert_eq!(context(&db, "fn()").unwrap().this_type, Some(expected));
    db.set_overlay(
        "/p/tests/Pest.php",
        "<?php pest()->extend(Tests\\UnitCase::class)->in('Feature');",
    );
    assert_eq!(
        context(&db, "fn()").unwrap().this_type,
        Some(PhpType::named("Tests\\UnitCase"))
    );
    db.set_overlay(
        "/p/tests/Feature/HomeTest.php",
        "<?php pest()->extend(Tests\\TestCase::class);it('x',function(){});",
    );
    // Conflicting class declarations do not fabricate a single TestCase.
    assert!(context(&db, "function()").is_none());
}
#[test]
fn unrelated_symbols_nested_and_static_callbacks_and_before_all_are_not_bound() {
    let code="<?php namespace Local;function test($d,$f){} test('x',function(){});\\it('x',static function(){});\\beforeAll(function(){});\\it('x',function(){array_map(function(){},[]);});";
    let db = database(
        code,
        "<?php pest()->extend(Tests\\TestCase::class)->in('Feature');",
    );
    assert!(context(&db, "function(){}").is_none());
    assert!(context(&db, "static function()").is_none());
    let parsed = db
        .parse(Path::new("/p/tests/Feature/HomeTest.php"))
        .unwrap();
    let hooks = parsed
        .syntax_node()
        .descendants()
        .filter_map(ast::Closure::cast)
        .collect::<Vec<_>>();
    let provider = Pest::new(Path::new("/p"));
    assert!(provider
        .function_context(
            &db,
            Path::new("/p/tests/Feature/HomeTest.php"),
            hooks[2].syntax()
        )
        .is_none());
    assert!(provider
        .function_context(
            &db,
            Path::new("/p/tests/Feature/HomeTest.php"),
            hooks[4].syntax()
        )
        .is_none());
}
#[test]
fn default_and_static_dataset_arguments_remain_conservative_for_dynamic_configuration() {
    let code="<?php it('row',function($user,$label){$user;$label;})->with([[new \\App\\User(),'a'],[new \\App\\User(),'b']]);";
    let db = database(
        code,
        "<?php pest()->extend(Tests\\TestCase::class)->in('Unit');",
    );
    let result = context(&db, "function($user").unwrap();
    assert_eq!(
        result.this_type,
        Some(PhpType::named("PHPUnit\\Framework\\TestCase"))
    );
    assert_eq!(result.parameters[0], Some(PhpType::named("App\\User")));
    assert_eq!(
        type_at(
            &db,
            Path::new("/p/tests/Feature/HomeTest.php"),
            TextSize::new(code.find("$user;").unwrap() as u32)
        ),
        Some(PhpType::named("App\\User"))
    );
    assert_eq!(
        result.parameters[1],
        Some(PhpType::union([
            PhpType::StringLiteral("a".into()),
            PhpType::StringLiteral("b".into())
        ]))
    );
    db.set_overlay(
        "/p/tests/Pest.php",
        "<?php pest()->extend($base)->in('Feature');",
    );
    assert!(context(&db, "function($user").is_none());
}
#[test]
fn scoped_paths_do_not_escape_or_expand_ambiguous_configuration() {
    assert!(config::applies(
        Path::new("/p/tests"),
        "Feature/*Test.php",
        Path::new("/p/tests/Feature/HomeTest.php")
    ));
    assert!(!config::applies(
        Path::new("/p/tests"),
        "Feature/*Test.php",
        Path::new("/p/tests/Feature/Nested/HomeTest.php")
    ));
    assert!(config::applies(
        Path::new("/p/tests"),
        "../Modules/*/Tests",
        Path::new("/p/Modules/Shop/Tests/HomeTest.php")
    ));
}

#[test]
fn scoped_configuration_chain_hooks_keep_their_declared_receiver() {
    let code="<?php pest()->extend(Tests\\TestCase::class)->in('Elsewhere')->beforeEach(function(){ $this->get('/'); });";
    let db = database(code, "<?php");
    // The hook is bound to the chain's selected tests, not HomeTest.php.
    assert_eq!(
        context(&db, "function()").unwrap().this_type,
        Some(PhpType::named("Tests\\TestCase"))
    );
}

#[test]
fn static_composer_vendor_directory_provenance_observes_unsaved_configuration() {
    let source = MemorySource::new();
    source.insert("/p/deps/pestphp/pest/src/Functions.php", DSL);
    source.insert("/p/vendor/framework.php", FRAMEWORK);
    source.insert(
        "/p/composer.json",
        r#"{"config":{"vendor-dir":"./cache/../deps"}}"#,
    );
    source.insert(
        "/p/tests/Pest.php",
        "<?php pest()->extend(Tests\\TestCase::class)->in('Feature');",
    );
    source.insert(
        "/p/tests/Feature/HomeTest.php",
        "<?php it('x',function(){});",
    );
    let db = PhpDb::new(Arc::new(source));
    db.add_extension(Arc::new(Pest::new(Path::new("/p"))));
    assert_eq!(
        context(&db, "function()").unwrap().this_type,
        Some(PhpType::named("Tests\\TestCase"))
    );
    db.set_overlay("/p/composer.json", r#"{"config":{"vendor-dir":"/p/deps"}}"#);
    assert!(context(&db, "function()").is_some());
    for invalid in [
        r#"{"config":{"vendor-dir":"$VENDOR"}}"#,
        r#"{"config":{"vendor-dir":false}}"#,
        "{broken",
        r#"{"config":{"vendor-dir":"other"}}"#,
    ] {
        db.set_overlay("/p/composer.json", invalid);
        assert!(context(&db, "function()").is_none(), "{invalid}");
    }
}

#[test]
fn global_configuration_hooks_retain_scoped_receiver_alternatives() {
    let configuration="<?php pest()->extend(Tests\\TestCase::class)->in('Feature');beforeEach(function(){$this->assertTrue(true);});";
    let db = database("<?php it('x',function(){});", configuration);
    let path = Path::new("/p/tests/Pest.php");
    let parsed = db.parse(path).unwrap();
    let function = parsed
        .syntax_node()
        .descendants()
        .find_map(ast::Closure::cast)
        .unwrap();
    let context = Pest::new(Path::new("/p"))
        .function_context(&db, path, function.syntax())
        .unwrap();
    assert!(context.bound_scope.is_none());
    assert_eq!(
        context.this_type,
        Some(PhpType::union([
            PhpType::named("Tests\\TestCase"),
            PhpType::named("PHPUnit\\Framework\\TestCase")
        ]))
    );
}

#[test]
fn actual_pest_callback_completes_protected_and_trait_private_without_base_private() {
    use crate::php::completion::{complete, CompletionOptions};
    let code = "<?php it('x',function() {$this->;});";
    let db = database(code, "<?php uses(Tests\\TestCase::class,Illuminate\\Foundation\\Testing\\RefreshDatabase::class)->in('Feature');");
    db.set_overlay("/p/vendor/framework.php", &FRAMEWORK.replace("public function assertTrue", "protected function protectedHelper():bool{} private function baseSecret():int{} public function assertTrue")
        .replace("trait RefreshDatabase {", "trait RefreshDatabase {private function traitSecret():string{} "));
    let hints = context(&db, "function()").unwrap();
    assert_eq!(
        hints.bound_scope.as_ref().unwrap().receiver(),
        hints.this_type.clone().unwrap()
    );
    let offset = code.find("->;").unwrap() + 2;
    let completed = complete(
        &db,
        Path::new("/p/tests/Feature/HomeTest.php"),
        code,
        offset,
        &CompletionOptions::default(),
    );
    assert!(completed
        .items
        .iter()
        .any(|item| item.label == "protectedHelper"));
    assert!(completed
        .items
        .iter()
        .any(|item| item.label == "traitSecret"));
    assert!(!completed
        .items
        .iter()
        .any(|item| item.label == "baseSecret"));
}

#[test]
fn globbed_directory_scopes_include_nested_unicode_files_without_crossing_components() {
    let base = Path::new("/p/tests");
    assert!(config::applies(
        base,
        "../Modules/*/Tests",
        Path::new("/p/Modules/商店/Tests/Nested/HomeTest.php")
    ));
    assert!(!config::applies(
        base,
        "../Modules/*/Tests",
        Path::new("/p/Modules/Shop/TestsOther/HomeTest.php")
    ));
    assert!(!config::applies(
        base,
        "../Modules/*/Tests",
        Path::new("/p/Modules/Shop/Nested/Tests/HomeTest.php")
    ));
}
