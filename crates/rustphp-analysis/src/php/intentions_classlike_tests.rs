use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn proposals(code: &str, options: &Options, target_overlay: Option<&str>) -> Vec<PhpIntention> {
    let offset = code.find("<|>").unwrap();
    let text = code.replace("<|>", "");
    let path = Path::new("/project/src/Main.php");
    let files = MemorySource::new();
    files.insert(path, &text);
    let db = PhpDb::new(Arc::new(files));
    if let Some(overlay) = target_overlay {
        db.set_overlay("/project/src/MissingType.php", overlay);
    }
    intentions_at(&db, path, TextSize::from(offset as u32), options, &|_| {
        Vec::new()
    })
    .into_iter()
    .filter(|item| item.new_file.is_some())
    .collect()
}

fn roots() -> Options {
    Options {
        root_prefixes: vec![("App".into(), "/project/src".into())],
        ..Default::default()
    }
}

#[test]
fn interface_and_enum_are_offered_only_in_valid_classlike_contexts() {
    for (source, expected) in [
        (
            "<?php namespace App; class Worker implements Missing<|>Type {}",
            vec!["interface"],
        ),
        (
            "<?php namespace App; interface Worker extends Missing<|>Type {}",
            vec!["interface"],
        ),
        (
            "<?php namespace App; class Worker extends Missing<|>Type {}",
            vec!["class"],
        ),
        (
            "<?php namespace App; class Worker implements \\App\\Missing<|>Type {}",
            vec!["interface"],
        ),
        (
            "<?php namespace App; interface Worker extends \\App\\Missing<|>Type {}",
            vec!["interface"],
        ),
        ("<?php namespace App; new Missing<|>Type();", vec!["class"]),
        (
            "<?php namespace App; function run(Missing<|>Type $arg) {}",
            vec!["class", "interface", "enum"],
        ),
    ] {
        let actions = proposals(source, &roots(), None);
        let kinds = actions
            .iter()
            .map(|item| {
                let (_, text) = item.new_file.as_ref().unwrap();
                assert!(text.contains("namespace App;"), "{text}");
                assert_eq!(
                    item.new_file.as_ref().unwrap().0.as_path(),
                    Path::new("/project/src/MissingType.php")
                );
                text.lines()
                    .find(|line| line.ends_with(" MissingType"))
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(kinds, expected, "{source}");
    }
}

#[test]
fn classlike_creation_rejects_existing_buffers_primitives_and_unsupported_enums() {
    let source = "<?php namespace App; function run(Missing<|>Type $value) {}";
    assert!(proposals(source, &roots(), Some("<?php class Unsaved {}\n")).is_empty());
    assert!(proposals("<?php function run(in<|>t $value) {}", &roots(), None).is_empty());
    let old = Options {
        level: Some((7, 4)),
        ..roots()
    };
    let actions = proposals(source, &old, None);
    assert_eq!(actions.len(), 2);
    assert!(!actions.iter().any(|item| item.title.contains("enum")));
    let vendor = Options {
        root_prefixes: vec![
            ("".into(), "/project/src".into()),
            ("App".into(), "/project/vendor/package".into()),
        ],
        ..Default::default()
    };
    assert!(proposals(source, &vendor, None).is_empty());
}

#[cfg(unix)]
#[test]
fn classlike_creation_rejects_external_symlinked_psr4_roots() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let external = scratch.path().join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    std::os::unix::fs::symlink(&external, root.join("src")).unwrap();
    let path = root.join("Main.php");
    let source = "<?php namespace App; new MissingType();";
    let offset = source.find("MissingType").unwrap();
    let files = MemorySource::new();
    files.insert(&path, source);
    let db = PhpDb::new(Arc::new(files));
    let options = Options {
        root_prefixes: vec![("".into(), root.clone()), ("App".into(), root.join("src"))],
        ..Default::default()
    };
    let actions = intentions_at(&db, &path, TextSize::from(offset as u32), &options, &|_| {
        Vec::new()
    });
    assert!(!actions.iter().any(|item| item.new_file.is_some()));
}
