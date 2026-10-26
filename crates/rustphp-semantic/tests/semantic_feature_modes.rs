//! Run this fixture with and without `--features python` to cover both frontends.

use std::sync::Arc;

use rustphp_semantic::features::{matches_prefix, CompletionKind};
use rustphp_semantic::php::{MemberKind, MemorySource, PhpDb, PhpType};

#[test]
fn php_semantics_and_shared_completion_types_remain_available() {
    let source = MemorySource::new();
    source.insert(
        "/project/Greeter.php",
        "<?php class Greeter { public function hello(): string { return 'hello'; } }",
    );
    let db = PhpDb::new(Arc::new(source));
    assert!(db.class("Greeter").is_some());
    assert!(db
        .member(&PhpType::named("Greeter"), MemberKind::Method, "hello")
        .is_some());
    assert!(matches_prefix("getValue", "gv"));
    assert_eq!(CompletionKind::Method, CompletionKind::Method);
}

#[cfg(feature = "python")]
#[test]
fn opted_in_python_inference_and_index_queries_remain_available() {
    use std::path::Path;

    use rustphp_semantic::{infer::Inferer, types::Type, Analysis};
    use rustphp_syntax::ast::{self, AstNode};

    let db = Analysis::for_project(Path::new("/semantic-feature-modes"));
    let id = db.set_file_text(
        Path::new("/semantic-feature-modes/main.py"),
        "answer = 40 + 2\n",
    );
    let file = db.file(id).unwrap();
    let binary = file
        .parse
        .syntax_node()
        .descendants()
        .find_map(ast::BinaryExpr::cast)
        .unwrap();
    let ty = Inferer::new(&db).type_of_expr(&file, &ast::Expr::Binary(binary));
    assert_eq!(
        ty,
        Type::Literal(rustphp_semantic::types::LiteralValue::Int(42))
    );
    assert!(file.scopes.bindings.iter().any(|b| b.name == "answer"));
}
