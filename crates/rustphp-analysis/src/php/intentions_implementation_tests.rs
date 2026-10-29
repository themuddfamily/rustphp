use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn implementation(parent: &str, level: (u8, u8)) -> Option<String> {
    let source = "<?php namespace Target; class Child extends \\Source\\Base {}";
    let path = Path::new("/project/Child.php");
    let files = MemorySource::new();
    files.insert("/project/Base.php", parent);
    files.insert(path, source);
    let db = PhpDb::new(Arc::new(files));
    let options = Options {
        language_level: Some(level),
        ..Default::default()
    };
    let proposal = intentions_at(
        &db,
        path,
        TextSize::new(source.find("Child").unwrap() as u32),
        &options,
        &|_| Vec::new(),
    )
    .into_iter()
    .find(|proposal| proposal.title == "Implement methods")?;
    let mut result = source.to_string();
    for (range, replacement) in proposal.edits.into_iter().rev() {
        result.replace_range(
            usize::from(range.start())..usize::from(range.end()),
            &replacement,
        );
    }
    Some(result)
}

#[test]
fn implement_rebases_native_bindings_without_changing_literal_bytes() {
    let parent = r#"<?php namespace Source;
use Domain\Input as Imported;
class Ancestor {}
abstract class Base extends Ancestor {
    /** @param list<Imported> $input */
    abstract protected static function &resolve(self $owner, Imported $input, string $message = 'abstract  body'): parent;
}
"#;
    let result = implementation(parent, (8, 4)).unwrap();
    assert!(
        result.contains("protected static function &resolve("),
        "{result}"
    );
    assert!(result.contains("\\Source\\Base $owner"), "{result}");
    assert!(result.contains("\\Domain\\Input $input"), "{result}");
    assert!(result.contains("'abstract  body'"), "{result}");
    assert!(result.contains(": \\Source\\Ancestor"), "{result}");
    assert!(!result.contains("list<"), "{result}");
    assert!(rustphp_syntax::php::parse(&result).errors().is_empty());
}

#[test]
fn implement_keeps_phpdoc_only_parameters_untyped_on_legacy_projects() {
    let result = implementation("<?php namespace Source; abstract class Base { /** @param list<string> $items */ abstract public function consume($items); }", (5, 6)).unwrap();
    assert!(
        result.contains("public function consume($items)"),
        "{result}"
    );
    assert!(!result.contains("list<"), "{result}");
}

#[test]
fn implement_does_not_offer_a_partial_or_version_invalid_class() {
    let result = implementation("<?php namespace Source; abstract class Base { abstract public function first(); abstract public function modern(mixed $value): mixed; }", (7, 4));
    assert!(result.is_none());
}
