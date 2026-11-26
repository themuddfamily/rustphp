use super::*;
use rustphp_semantic::php::{db::MemorySource, PhpDb};
use std::sync::Arc;
fn context(source: &str, declarations: &[(&str, &str)]) -> ParameterLanguages {
    let files = Arc::new(MemorySource::new());
    files.insert("/project/caller.php", source);
    for (path, text) in declarations {
        files.insert(*path, text);
    }
    resolve_parameter_languages(
        &PhpDb::new(files),
        Path::new("/project/caller.php"),
        source,
        &rustphp_core::CancellationToken::new(),
    )
}
fn language<'a>(facts: &'a ParameterLanguages, source: &str, literal: &str) -> Option<&'a str> {
    let start = source.find(literal).unwrap();
    facts
        .languages
        .get(&TextRange::new(
            TextSize::from(start as u32),
            TextSize::from((start + literal.len()) as u32),
        ))
        .map(String::as_str)
}
#[test]
fn actual_cross_file_function_alias_and_named_parameters_resolve_declaration_attributes() {
    let source = "<?php use function Library\\execute as invoke; invoke(unused:1, body:'payload');";
    let declaration = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Library; use @STUBNS@\Language as Embedded; function execute(#[Embedded(languageName:'SQL')] string $body, int $unused=0) {}"#,
    );
    let facts = context(source, &[("/project/api.php", declaration)]);
    assert_eq!(language(&facts, source, "'payload'"), Some("sql"));
    let parse = rustphp_syntax::php::parse(source);
    let injections = discover_with_context(source, &parse.syntax_node(), &[], None, &facts);
    assert!(injections.iter().any(|i| i.language == "sql"));
    assert!(discover_with_context(
        "<?php echo 'changed';",
        &rustphp_syntax::php::parse("<?php echo 'changed';").syntax_node(),
        &[],
        None,
        &facts
    )
    .is_empty());
}
#[test]
fn inherited_trait_alias_and_constructor_contracts_keep_physical_parameter_origins() {
    let declaration = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Library; use @STUBNS@\Language; trait Commands { public function send(#[Language('SQL')] string $body) {} } class ParentClient { use Commands { send as aliasSend; } } class Client extends ParentClient {} class Box { public function __construct(#[Language('XML')] string $data) {} } class Other {public function send(string $body){}}"#,
    );
    let source="<?php $client=new \\Library\\Client(); $client->aliasSend('sql payload'); new \\Library\\Box(data:'xml payload'); $other=new \\Library\\Other(); $other->send('plain payload');";
    let facts = context(source, &[("/project/client.php", declaration)]);
    assert_eq!(language(&facts, source, "'sql payload'"), Some("sql"));
    assert_eq!(language(&facts, source, "'xml payload'"), Some("xml"));
    assert_eq!(language(&facts, source, "'plain payload'"), None);
}
#[test]
fn direct_and_single_binding_closures_use_their_own_attributes_only() {
    let source = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php
(function(#[\@STUBNS@\Language('JSON')] $body) {})('json payload');
$callback=fn(#[\@STUBNS@\Language('CSS')] $body)=>$body;
$callback('css payload');
$unknown=fn(#[\@STUBNS@\Language('SQL')] $body)=>$body;
if ($condition) {$unknown=fn($body)=>$body;}
$unknown('unknown payload');
"#,
    );
    let facts = context(source, &[]);
    assert_eq!(language(&facts, source, "'json payload'"), Some("json"));
    assert_eq!(language(&facts, source, "'css payload'"), Some("css"));
    assert_eq!(language(&facts, source, "'unknown payload'"), None);
}
#[test]
fn conflicting_virtual_receivers_and_impostor_attributes_do_not_fabricate_languages() {
    let declaration = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Library; class Language {public function __construct($languageName){}} class A {function send(#[\@STUBNS@\Language('SQL')] $body){}} class B {function send(#[\@STUBNS@\Language('JSON')] $body){}} function fake(#[Language('CSS')] $body){}"#,
    );
    let source = r#"<?php function f(\Library\A|\Library\B $value) {$value->send('union payload');} \Library\fake('fake payload');"#;
    let facts = context(source, &[("/project/classes.php", declaration)]);
    assert!(facts.languages.is_empty());
}
#[test]
fn parameter_binding_honors_variadic_named_tail_and_refuses_unpacking_or_invalid_attributes() {
    let declaration = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Library; function many(#[\@STUBNS@\Language('SQL')] ...$queries) {} function bad(#[\@STUBNS@\Language(language:'JSON')] $body) {} function conflicting(#[\@STUBNS@\Language('CSS')] #[\@STUBNS@\Language('HTML')] $body) {}"#,
    );
    let source = r#"<?php \Library\many('one payload', another:'two payload'); \Library\many(...$unknown); \Library\bad('bad payload'); \Library\conflicting('conflict payload');"#;
    let facts = context(source, &[("/project/variadic.php", declaration)]);
    assert_eq!(language(&facts, source, "'one payload'"), Some("sql"));
    assert_eq!(language(&facts, source, "'two payload'"), Some("sql"));
    assert_eq!(language(&facts, source, "'bad payload'"), None);
    assert_eq!(language(&facts, source, "'conflict payload'"), None);
}
#[test]
fn callee_overlay_changes_and_removal_produce_new_immutable_contracts() {
    let source = r#"<?php \Library\run('payload');"#;
    let files = Arc::new(MemorySource::new());
    files.insert("/project/caller.php", source);
    files.insert(
        "/project/api.php",
        &rustphp_index::php::stubs::expand_stub_names(
            r#"<?php namespace Library; function run(#[\@STUBNS@\Language('SQL')] $body) {}"#,
        ),
    );
    let db = PhpDb::new(files);
    let old = resolve_parameter_languages(
        &db,
        Path::new("/project/caller.php"),
        source,
        &rustphp_core::CancellationToken::new(),
    );
    db.set_overlay(
        "/project/api.php",
        &rustphp_index::php::stubs::expand_stub_names(
            r#"<?php namespace Library; function run(#[\@STUBNS@\Language('JSON')] $body) {}"#,
        ),
    );
    let changed = resolve_parameter_languages(
        &db,
        Path::new("/project/caller.php"),
        source,
        &rustphp_core::CancellationToken::new(),
    );
    assert_eq!(language(&old, source, "'payload'"), Some("sql"));
    assert_eq!(language(&changed, source, "'payload'"), Some("json"));
    db.set_overlay(
        "/project/api.php",
        r#"<?php namespace Library; function run($body) {}"#,
    );
    assert!(resolve_parameter_languages(
        &db,
        Path::new("/project/caller.php"),
        source,
        &rustphp_core::CancellationToken::new()
    )
    .languages
    .is_empty());
}
#[test]
fn duplicate_physical_declarations_and_cancellation_withhold_attribute_facts() {
    let source = r#"<?php \Library\run('payload');"#;
    let declaration = &rustphp_index::php::stubs::expand_stub_names(
        r#"<?php namespace Library; function run(#[\@STUBNS@\Language('SQL')] $body) {}"#,
    );
    assert!(context(
        source,
        &[
            ("/project/one.php", declaration),
            ("/project/two.php", declaration)
        ]
    )
    .languages
    .is_empty());
    let files = Arc::new(MemorySource::new());
    files.insert("/project/caller.php", source);
    files.insert("/project/one.php", declaration);
    let token = rustphp_core::CancellationToken::new();
    token.cancel();
    assert!(resolve_parameter_languages(
        &PhpDb::new(files),
        Path::new("/project/caller.php"),
        source,
        &token
    )
    .languages
    .is_empty());
}
