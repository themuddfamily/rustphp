//! Workspace runs retain native assertions while dependencies may have Python
//! unified by another selected member. Strict standalone dependency isolation:
//! `RUSTPHP_EXPECT_PYTHON_ISOLATION=1 cargo test --locked -p rustphp-refactor --no-default-features --test no_default_isolation -- --test-threads=2`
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
fn php_edits_remain_native_with_refactor_python_feature_disabled() {
    assert_python_is_unavailable_in_strict_mode();
    let source = "<?php $old = 1;";
    let start = source.find("old").unwrap() as u32;
    let edits = vec![(
        rustphp_core::TextRange::new(start.into(), (start + 3).into()),
        "new".into(),
    )];
    assert_eq!(
        rustphp_refactor::php::apply_edits(source, &edits),
        "<?php $new = 1;"
    );
}
