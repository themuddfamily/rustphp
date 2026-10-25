#[cfg(feature = "python")]
#[test]
fn python_grammar_remains_available_when_opted_in() {
    let source = "def greet(name):\n    return name\n";
    let parse = rustphp_syntax::parse(source);
    assert!(parse.errors().is_empty(), "{:?}", parse.errors());
    assert_eq!(parse.syntax_node().text().to_string(), source);
    assert!(rustphp_syntax::parser::sexp(&parse.syntax_node()).contains("FUNC_DEF"));
}

#[cfg(not(feature = "python"))]
#[test]
fn python_grammar_rejects_source_but_php_cst_still_round_trips() {
    let source = "def greet(name):\n    return name\n";
    for parse in [
        rustphp_syntax::parse(source),
        rustphp_syntax::parse_expression(source),
    ] {
        assert_eq!(parse.syntax_node().text().to_string(), source);
        assert!(parse.errors().iter().any(|error| {
            error
                .message
                .contains("Python tokenization requires the python feature")
        }));
    }

    let php = "<?php class Greeter { public function greet(): string { return 'hello'; } }";
    let parse = rustphp_syntax::php::parse(php);
    assert!(parse.errors().is_empty(), "{:?}", parse.errors());
    assert_eq!(parse.syntax_node().text().to_string(), php);
}
