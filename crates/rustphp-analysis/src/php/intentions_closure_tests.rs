use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn capture(source: &str) -> Option<String> {
    let offset = source.find("<|>").expect("caret");
    let text = source.replace("<|>", "");
    let path = Path::new("/project/captures.php");
    let files = MemorySource::new();
    files.insert(path, &text);
    let db = PhpDb::new(Arc::new(files));
    let found = intentions_at(
        &db,
        path,
        TextSize::from(offset as u32),
        &Options::default(),
        &|_| Vec::new(),
    );
    let action = found
        .into_iter()
        .find(|intent| intent.title == "Import '$outer' into the closure with 'use'")?;
    Some(rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap())
}

#[test]
fn captures_defined_top_level_and_outer_parameter_values() {
    let source = "<?php $outer = 1; $cb = function () { echo $ou<|>ter; };";
    let changed = capture(source).expect("top-level capture");
    assert!(changed.contains("function () use ($outer)"), "{changed}");

    let source = "<?php function run($outer, $first, $second) { return function () use (&$first, $second) { echo $ou<|>ter; }; }";
    let changed = capture(source).expect("existing by-reference captures");
    assert!(
        changed.contains("use (&$first, $second, $outer)"),
        "{changed}"
    );

    let source = "<?php function run($outer) { return function () use () { echo $ou<|>ter; }; }";
    let changed = capture(source).expect("empty capture list");
    assert!(changed.contains("use ($outer)"), "{changed}");
}

#[test]
fn does_not_import_duplicate_shadowed_or_implicitly_captured_variables() {
    for source in [
        "<?php function run($outer) { return function () use (&$outer) { echo $ou<|>ter; }; }",
        "<?php function run($outer) { return function ($outer) { echo $ou<|>ter; }; }",
        "<?php function run($outer) { return fn() => $ou<|>ter; }",
        "<?php $cb = function () { echo $ou<|>ter; }; $outer = 1;",
        "<?php echo $outer; $cb = function () { echo $ou<|>ter; };",
    ] {
        assert!(
            capture(source).is_none(),
            "offered unsafe capture for {source:?}"
        );
    }
}
