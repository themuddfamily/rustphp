//! Workspace runs retain native assertions while dependencies may have Python
//! unified by another selected member. Strict standalone dependency isolation:
//! `RUSTPHP_EXPECT_PYTHON_ISOLATION=1 cargo test --locked -p rustphp-search --no-default-features --test search -- --test-threads=2 no_default_isolation::`
//! Use the shared Cargo lock, CPU/niceness and TMPDIR controls in `qa/README.md`.
//! Parser availability never selects the mode or proves isolation by itself.

#![cfg(not(feature = "python"))]

fn assert_python_is_unavailable_in_strict_mode() {
    let Some(strict) = std::env::var_os("RUSTPHP_EXPECT_PYTHON_ISOLATION") else {
        return;
    };
    assert_eq!(
        strict.to_str(),
        Some("1"),
        "strict-isolation marker must be 1 or unset"
    );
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
fn php_lexical_search_remains_native_with_search_python_feature_disabled() {
    use rustphp_search::{build_regex, ContextFilter, SearchOptions};
    assert_python_is_unavailable_in_strict_mode();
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
