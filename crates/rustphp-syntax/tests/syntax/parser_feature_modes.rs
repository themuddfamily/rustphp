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
fn python_reparse_falls_back_without_compiling_incremental_parser() {
    use rustphp_syntax::reparse::{diff_edit, reparse_text, ReparseKind};

    let before = "name = '🐍'\n";
    let after = "name = '🦀'\n";
    let (range, inserted) = diff_edit(before, after);
    assert!(before.is_char_boundary(usize::from(range.start())));
    assert!(before.is_char_boundary(usize::from(range.end())));
    assert_eq!(
        format!(
            "{}{}{}",
            &before[..range.start().into()],
            inserted,
            &before[range.end().into()..]
        ),
        after
    );

    let old = rustphp_syntax::parse(before);
    let (updated, kind) = reparse_text(&old, before, after);
    assert_eq!(kind, ReparseKind::Full);
    assert_eq!(updated, rustphp_syntax::parse(after));
    assert_eq!(updated.syntax_node().text().to_string(), after);
    assert!(updated
        .errors()
        .iter()
        .any(|error| error.message.contains("requires the python feature")));

    let php_before = "<?php $name = '🐍';";
    let php_after = "<?php $name = '🦀';";
    let old_php = rustphp_syntax::php::parse(php_before);
    let updated_php = rustphp_syntax::php::reparse::reparse_text(&old_php, php_before, php_after).0;
    assert_eq!(updated_php.syntax_node().text().to_string(), php_after);
    assert_eq!(
        updated_php.green(),
        rustphp_syntax::php::parse(php_after).green()
    );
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
