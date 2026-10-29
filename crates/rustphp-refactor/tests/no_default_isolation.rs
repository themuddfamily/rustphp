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
fn php_edits_remain_native_without_python_dependency_features() {
    assert_python_is_unavailable();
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
