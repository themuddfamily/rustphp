use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn offers(
    class_path: &str,
    class_text: &str,
    unsaved_class: Option<&str>,
    access: &str,
) -> Vec<PhpIntention> {
    let caller = Path::new("/project/src/Caller.php");
    let class = Path::new(class_path);
    let source = format!("<?php namespace App; function run(User $user) {{ $user->{access}; }}");
    let files = MemorySource::new();
    files.insert(caller, &source);
    files.insert(class, class_text);
    let db = PhpDb::new(Arc::new(files));
    if let Some(unsaved) = unsaved_class {
        db.set_overlay(class.to_path_buf(), unsaved);
    }
    let offset = source.find(access).unwrap() + 2;
    intentions_at(
        &db,
        caller,
        TextSize::from(offset as u32),
        &Options {
            root_prefixes: vec![("App".into(), "/project/src".into())],
            ..Default::default()
        },
        &|_| Vec::new(),
    )
}

#[test]
fn magic_method_in_another_project_file_preserves_unsaved_description() {
    let original = "<?php namespace App; /** Old summary. */ class User { public function __call(string $name, array $args) {} }";
    let unsaved = "<?php namespace App; /** Unsaved description. */ class User { public function __call(string $name, array $args) {} }";
    let actions = offers(
        "/project/src/User.php",
        original,
        Some(unsaved),
        "missing()",
    );
    let add = actions
        .iter()
        .find(|action| action.title.contains("Add '@method' for 'missing()'"))
        .expect("magic method quick fix");
    let (path, edits) = add.other_file.as_ref().expect("cross-file edit");
    assert_eq!(path, Path::new("/project/src/User.php"));
    let result = rustphp_syntax::printer::apply_text_edits(unsaved, edits).unwrap();
    assert!(result.contains("Unsaved description."), "{result}");
    assert!(result.contains("@method mixed missing()"), "{result}");
    assert!(!result.contains("Old summary."));

    let documented = "<?php namespace App; /**\n * Unsaved description.\n * @method mixed MISSING()\n */ class User { public function __call(string $name, array $args) {} }";
    let actions = offers("/project/src/User.php", documented, None, "missing()");
    assert!(!actions
        .iter()
        .any(|action| action.title.contains("Add '@method'")));
}

#[test]
fn magic_property_preserves_multiline_docs_and_rejects_duplicate_tags() {
    let source = "<?php namespace App; /**\n * Existing description.\n */\nclass User { public function __get(string $name): mixed { return null; } }";
    let actions = offers("/project/src/User.php", source, None, "missing");
    let add = actions
        .iter()
        .find(|action| action.title.contains("Add '@property'"))
        .expect("magic property quick fix");
    let (_, edits) = add.other_file.as_ref().unwrap();
    let result = rustphp_syntax::printer::apply_text_edits(source, edits).unwrap();
    assert!(result.contains("Existing description."), "{result}");
    assert!(result.contains("@property mixed $missing"), "{result}");

    let existing = source.replace(
        " * Existing description.",
        " * Existing description.\n * @property-read string $missing",
    );
    let actions = offers("/project/src/User.php", &existing, None, "missing");
    assert!(!actions
        .iter()
        .any(|action| action.title.contains("Add '@property'")));
}

#[test]
fn magic_doc_refuses_external_classes_and_unresolved_receivers() {
    let magic =
        "<?php namespace App; class User { public function __call(string $name, array $args) {} }";
    for path in [
        "/project/vendor/Acme/User.php",
        "/external/include/User.php",
    ] {
        let actions = offers(path, magic, None, "missing()");
        assert!(!actions
            .iter()
            .any(|action| action.title.contains("Add '@method'")));
    }
    let actions = offers("/project/src/User.php", magic, None, "missing()");
    assert!(actions
        .iter()
        .any(|action| action.title.contains("Add '@method'")));

    let caller = Path::new("/project/src/Caller.php");
    let unknown = "<?php namespace App; $unknown->missing();";
    let files = MemorySource::new();
    files.insert(caller, unknown);
    files.insert("/project/src/User.php", magic);
    let db = PhpDb::new(Arc::new(files));
    let at = TextSize::from(unknown.find("missing").unwrap() as u32);
    let actions = intentions_at(&db, caller, at, &Options::default(), &|_| Vec::new());
    assert!(!actions
        .iter()
        .any(|action| action.title.contains("Add '@method'")));
}
