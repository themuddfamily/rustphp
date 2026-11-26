#![cfg(feature = "python")]

#[cfg(feature = "typeshed")]
#[test]
fn opted_in_python_stubs_resolve_stdlib_modules() {
    use rustphp_semantic::typeshed;

    assert!(typeshed::is_stdlib("builtins"));
    assert!(
        typeshed::stub_for_module("builtins").is_some_and(|source| source.contains("class int"))
    );
    assert!(typeshed::top_level_modules().any(|module| module == "builtins"));
}

#[cfg(not(feature = "typeshed"))]
#[test]
fn php_only_build_has_no_python_stub_catalogue() {
    use rustphp_semantic::typeshed;

    assert!(!typeshed::is_stdlib("builtins"));
    assert!(typeshed::stub_for_module("builtins").is_none());
    assert!(!typeshed::module_available("builtins", (3, 12)));
    assert!(typeshed::top_level_modules().next().is_none());
    assert!(typeshed::all_modules().is_empty());
}

#[test]
fn native_php_runtime_stubs_do_not_depend_on_python_typeshed() {
    use rustphp_semantic::php::{MemorySource, PhpDb, PhpType};
    use std::sync::Arc;

    let source = MemorySource::new();
    source.insert(
        "/p/Example.php",
        "<?php class Example { public function run(): int { return 1; } }",
    );
    let db = PhpDb::new(Arc::new(source));
    assert!(db.class("Example").is_some());
    assert!(db
        .member(
            &PhpType::named("Example"),
            rustphp_semantic::php::MemberKind::Method,
            "run"
        )
        .is_some());
}
