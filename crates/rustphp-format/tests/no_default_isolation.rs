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

#[test]
fn unavailable_python_comment_check_never_accepts_lost_comments() {
    for (source, formatted) in [
        ("# keep\nvalue=1\n", "value = 1\n"),
        ("# first\n", "# replaced\n"),
        ("value=1\n", "value=1\n"),
    ] {
        assert!(!rustphp_format::comments_preserved(source, formatted));
    }
}

#[test]
fn native_php_comment_fingerprint_preserves_real_comments() {
    let source = "<?php\n/** π docs */\n$value='# literal'; // keep\n";
    let formatted =
        rustphp_format::php::format_php(source, &rustphp_settings::php_style::PhpStyle::default())
            .unwrap();
    let identity = |text: &str| {
        rustphp_format::php::fingerprint(&rustphp_syntax::php::parse(text).syntax_node())
    };
    assert_eq!(identity(source), identity(&formatted));
    assert_ne!(
        identity(source),
        identity(&formatted.replace("// keep", ""))
    );
    assert_ne!(
        identity(source),
        identity(&formatted.replace("/** π docs */", ""))
    );
}
