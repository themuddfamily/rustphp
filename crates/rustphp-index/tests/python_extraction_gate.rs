#[cfg(feature = "python")]
#[test]
fn opted_in_python_index_extracts_symbols() {
    let symbols = rustphp_index::extract("class Model:\n    def save(self): pass\n");
    assert!(symbols.symbols.iter().any(|symbol| symbol.name == "Model"));
    assert!(symbols.symbols.iter().any(|symbol| symbol.name == "save"));
}

#[cfg(not(feature = "python"))]
#[test]
fn php_only_index_does_not_extract_python_symbols() {
    let source = "class Model:\n    def save(self): pass\n";
    assert!(rustphp_index::extract(source).symbols.is_empty());
    let parsed = rustphp_syntax::parse(source);
    assert!(
        rustphp_index::extract::extract_from(&parsed.syntax_node(), source)
            .symbols
            .is_empty()
    );
}

#[test]
fn native_php_index_keeps_scanning_declarations() {
    use rustphp_index::php::extract::{scan, PhpSymbolKind};

    let source = "<?php namespace App; class Model { public function save(): void {} }";
    let symbols = scan(source);
    assert!(symbols
        .symbols
        .iter()
        .any(|symbol| { symbol.fqn == "App\\Model" && symbol.kind == PhpSymbolKind::Class }));
    assert!(symbols.symbols.iter().any(|symbol| {
        symbol.fqn == "App\\Model::save" && symbol.kind == PhpSymbolKind::Method
    }));
}
