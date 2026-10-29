use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn parameter_actions(source: &str) -> (String, Vec<PhpIntention>) {
    let offset = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let path = Path::new("/project/function.php");
    let files = MemorySource::new();
    files.insert(path, &text);
    let db = PhpDb::new(Arc::new(files));
    let actions = intentions_at(
        &db,
        path,
        TextSize::from(offset as u32),
        &Options::default(),
        &|_| Vec::new(),
    );
    (text, actions)
}

#[test]
fn offers_only_an_untyped_parameter_for_an_owned_function_or_method() {
    for source in [
        "<?php function run(int $id) { echo $<|>missing; }",
        "<?php class Worker { public function run() { echo $<|>missing; } }",
    ] {
        let (text, actions) = parameter_actions(source);
        let action = actions
            .iter()
            .find(|action| action.title == "Add parameter '$missing'")
            .expect("parameter quick fix");
        let result = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
        assert!(result.contains("$missing)"), "{result}");
        assert!(
            rustphp_syntax::php::parse(&result).errors().is_empty(),
            "{result}"
        );
    }
}

#[test]
fn preserves_calls_explicitly_and_refuses_unsafe_signatures() {
    let (text, actions) =
        parameter_actions("<?php run(1); function run($id) { echo $<|>missing; }");
    let action = actions
        .iter()
        .find(|action| action.title.contains("Add parameter '$missing'"))
        .expect("parameter quick fix");
    assert!(action.title.contains("call sites unchanged"));
    let changed = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
    assert!(changed.contains("run(1);"), "{changed}");
    assert!(changed.contains("function run($id, $missing)"), "{changed}");

    for source in [
        "<?php function run($id = 1) { echo $<|>missing; }",
        "<?php function run(...$args) { echo $<|>missing; }",
        "<?php function run() { $cb = function () { echo $<|>missing; }; }",
        "<?php function run() { $cb = fn() => $<|>missing; }",
        "<?php class Worker { public function run() { echo $this->mis<|>sing; } }",
        "<?php echo $<|>missing;",
    ] {
        let (_, actions) = parameter_actions(source);
        assert!(
            !actions
                .iter()
                .any(|action| action.title.starts_with("Add parameter")),
            "unsafe signature change for {source:?}"
        );
    }
}
