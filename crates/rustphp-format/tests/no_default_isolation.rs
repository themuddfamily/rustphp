#![cfg(not(feature = "python"))]

fn assert_python_is_unavailable() {
    let parse = rustphp_syntax::parse("value = 1\n");
    assert!(
        !parse.ok(),
        "a dev dependency silently enabled Python parsing"
    );
    assert!(parse
        .errors()
        .iter()
        .any(|error| error.message.contains("requires the python feature")));
}

#[test]
fn php_formatting_remains_native_without_python_dependency_features() {
    assert_python_is_unavailable();
    let source = "<?php\n$value=1;\n";
    let style = rustphp_settings::php_style::PhpStyle::default();
    let formatted = rustphp_format::php::format_php(source, &style).unwrap();
    assert!(formatted.contains("$value = 1;"));
    assert_eq!(
        rustphp_format::php::format_php(&formatted, &style).unwrap(),
        formatted
    );
}
