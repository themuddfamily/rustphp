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
fn php_lexical_search_remains_native_without_python_dependency_features() {
    use rustphp_search::{build_regex, ContextFilter, SearchOptions};
    assert_python_is_unavailable();
    let source = "<?php $needle = 'needle'; // needle\n";
    let options = SearchOptions {
        context: ContextFilter::Comments,
        ..Default::default()
    };
    let regex = build_regex("needle", &options).unwrap();
    let found = rustphp_search::file_search::ranges_in(
        std::path::Path::new("App.php"),
        source,
        &regex,
        &options,
    );
    let start = source.rfind("needle").unwrap();
    assert_eq!(found, vec![start..start + 6]);
}
