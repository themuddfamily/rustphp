use super::super::{apply_edits, Psr4Root};
use super::*;
use rustphp_semantic::php::{MemorySource, PhpDb};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

fn plan(
    files: &[(&str, &str)],
    path: &str,
    needle: &str,
    target: &str,
) -> Result<(PhpRefactoring, BTreeMap<PathBuf, String>), String> {
    let source = MemorySource::new();
    for (path, text) in files {
        source.insert(*path, text);
    }
    let db = PhpDb::new(Arc::new(source));
    let paths: Vec<_> = files.iter().map(|(p, _)| PathBuf::from(p)).collect();
    let roots = vec![Psr4Root {
        prefix: String::new(),
        dir: PathBuf::from("/move"),
    }];
    let ws = PhpWorkspace {
        db: &db,
        files: &paths,
        roots: &roots,
    };
    let text = files.iter().find(|(p, _)| *p == path).unwrap().1;
    // Symbol resolution expects the declaration identifier, not the class keyword.
    // Single-class fallback must not mask a misplaced caret in extraction fixtures.
    let within = if needle.starts_with("class ") {
        "class ".len()
    } else {
        1
    };
    let offset = TextSize::from((text.find(needle).unwrap() + within) as u32);
    let result = move_class(&ws, Path::new(path), offset, target)?;
    let mut out: BTreeMap<_, _> = files
        .iter()
        .map(|(p, t)| (PathBuf::from(p), t.to_string()))
        .collect();
    for op in &result.ops {
        if let FileOp::Edit(path, changes) = op {
            out.insert(path.clone(), apply_edits(&out[path], changes));
        }
    }
    for op in &result.ops {
        match op {
            FileOp::Move(from, to) => {
                let text = out.remove(from).unwrap();
                out.insert(to.clone(), text);
            }
            FileOp::Create(path, text) => {
                out.insert(path.clone(), text.clone());
            }
            _ => {}
        }
    }
    for (path, text) in &out {
        assert!(
            rustphp_syntax::php::parse(text).ok(),
            "{}:\n{text}",
            path.display()
        );
    }
    Ok((result, out))
}

#[test]
fn expands_group_import_aliases_and_keeps_other_members() {
    let (_, out) = plan(&[
        ("/move/Old/C.php", "<?php\nnamespace Old; class C {}"),
        ("/move/use.php", "<?php\nuse Old\\{C as Alias, /* keep */ Other, function helper, const FLAG,};\nnew Alias();"),
    ], "/move/Old/C.php", "class C", "NewNs").unwrap();
    let usage = &out[Path::new("/move/use.php")];
    assert!(usage.contains("NewNs\\C as Alias"), "{usage}");
    assert!(usage.contains("/* keep */ Old\\Other"), "{usage}");
    assert!(usage.contains("function Old\\helper"), "{usage}");
    assert!(usage.contains("const Old\\FLAG"), "{usage}");
    assert!(usage.contains("new Alias()"));
}

#[test]
fn isolates_class_and_preserves_defaults_docs_imports_and_source_bindings() {
    let (_, out) = plan(&[
        ("/move/Old/mixed.php", "<?php\ndeclare(strict_types=1);\nnamespace Old;\nuse Vendor\\Thing as T;\nclass Other {}\nconst VALUE = 7;\nfunction helper() {}\n/** @return Other */\nclass Chosen extends Other { public T $t; public $v = VALUE; public function f() { helper(); return new Chosen(); } }\nclass User extends Chosen {}\n"),
        ("/move/Vendor/Thing.php", "<?php namespace Vendor; class Thing {}"),
    ], "/move/Old/mixed.php", "Chosen extends", "NewNs").unwrap();
    let source = &out[Path::new("/move/Old/mixed.php")];
    assert!(source.contains("namespace Old;"));
    assert!(source.contains("class Other"));
    assert!(source.contains("function helper"));
    assert!(!source.contains("class Chosen"));
    assert!(source.contains("extends \\NewNs\\Chosen"), "{source}");
    let moved = &out[Path::new("/move/NewNs/Chosen.php")];
    assert!(moved.contains("declare(strict_types=1)"));
    assert!(moved.contains("namespace NewNs;"));
    assert!(moved.contains("use Vendor\\Thing as T;"));
    assert!(moved.contains("@return \\Old\\Other"), "{moved}");
    assert!(moved.contains("extends \\Old\\Other"), "{moved}");
    assert!(moved.contains("= \\Old\\VALUE"), "{moved}");
    assert!(moved.contains("\\Old\\helper()"), "{moved}");
    assert!(!moved.contains("class Other"));
}

#[test]
fn braced_namespace_can_become_global_and_global_can_become_named() {
    let (_, out) = plan(
        &[("/move/Old/C.php", "<?php\nnamespace Old { class C {} }\n")],
        "/move/Old/C.php",
        "class C",
        "",
    )
    .unwrap();
    assert!(out[Path::new("/move/C.php")].contains("namespace  {"));
    let (_, out) = plan(
        &[(
            "/move/C.php",
            "<?php\ndeclare(strict_types=1);\nnamespace { class C {} }\n",
        )],
        "/move/C.php",
        "class C",
        "Named",
    )
    .unwrap();
    assert!(out[Path::new("/move/Named/C.php")].contains("namespace Named {"));
}

#[test]
fn multiple_namespaces_leave_other_namespace_and_declarations_in_source() {
    let (_, out) = plan(
        &[(
            "/move/mixed.php",
            "<?php\nnamespace Old { class C {} }\nnamespace Keep { class D {} }\n",
        )],
        "/move/mixed.php",
        "class C",
        "NewNs",
    )
    .unwrap();
    let original = &out[Path::new("/move/mixed.php")];
    assert!(original.contains("namespace Keep { class D {} }"));
    assert!(!original.contains("class C"));
    assert!(out[Path::new("/move/NewNs/C.php")].contains("namespace NewNs;"));
}

#[test]
fn open_destination_and_symbol_collisions_are_refused() {
    assert!(plan(
        &[
            ("/move/Old/C.php", "<?php namespace Old; class C {}"),
            ("/move/NewNs/C.php", "<?php // unsaved destination")
        ],
        "/move/Old/C.php",
        "class C",
        "NewNs"
    )
    .is_err());
    assert!(plan(
        &[
            ("/move/Old/C.php", "<?php namespace Old; class C {}"),
            ("/move/other.php", "<?php namespace NewNs; class C {}")
        ],
        "/move/Old/C.php",
        "class C",
        "NewNs"
    )
    .is_err());
}

#[test]
fn namespace_move_reuses_psr4_directory_and_reference_plan() {
    let source = MemorySource::new();
    source.insert("/move/Old/C.php", "<?php namespace Old; class C {}");
    source.insert("/move/use.php", "<?php new \\Old\\C();");
    let db = PhpDb::new(Arc::new(source));
    let files = vec![
        PathBuf::from("/move/Old/C.php"),
        PathBuf::from("/move/use.php"),
    ];
    let roots = vec![Psr4Root {
        prefix: String::new(),
        dir: PathBuf::from("/move"),
    }];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &roots,
    };
    let r = move_namespace(&ws, &files[0], TextSize::from(18), "NewNs").unwrap();
    assert!(r.ops.iter().any(|op| matches!(op, FileOp::Move(from, to) if from == &files[0] && to == Path::new("/move/NewNs/C.php"))));
    assert!(r
        .edits_for(&files[1])
        .iter()
        .any(|(_, text)| text.contains("NewNs")));
    assert!(move_namespace(&ws, &files[0], TextSize::from(18), "").is_err());
}

#[test]
fn plain_global_namespace_insertion_follows_strict_types_and_keeps_crlf() {
    let (_, out) = plan(
        &[(
            "/move/C.php",
            "<?php\r\ndeclare(strict_types=1);\r\nclass C { public int $n = 1; }\r\n",
        )],
        "/move/C.php",
        "class C",
        "Named",
    )
    .unwrap();
    let moved = &out[Path::new("/move/Named/C.php")];
    assert!(moved.find("strict_types").unwrap() < moved.find("namespace Named").unwrap());
    assert!(moved.contains("public int $n"), "{moved}");
    assert!(!moved.replace("\r\n", "").contains('\n'), "{moved:?}");
}

#[test]
fn qualified_phpdoc_reference_does_not_keep_old_namespace_prefix() {
    let (_, out) = plan(
        &[
            ("/move/Old/C.php", "<?php namespace Old; class C {}"),
            ("/move/doc.php", "<?php /** @var \\Old\\C $c */ $c = null;"),
        ],
        "/move/Old/C.php",
        "class C",
        "NewNs",
    )
    .unwrap();
    assert!(out[Path::new("/move/doc.php")].contains("@var \\NewNs\\C"));
    assert!(!out[Path::new("/move/doc.php")].contains("Old\\\\"));
}

#[test]
fn extraction_refuses_source_bootstrap_calls_assignments_and_html() {
    for source in [
        "<?php namespace Old; bootstrap(); class C {}",
        "<?php namespace Old; $initialized = initialize(); class C {}",
        "<?php namespace Old; class C {} ?>autoload output<?php ",
        "<?php namespace Old { class C {} } namespace Bootstrap { initialize(); }",
        "<?php namespace Old; require_once 'bootstrap.php'; class C {}",
    ] {
        let error = plan(
            &[("/move/Old/mixed.php", source)],
            "/move/Old/mixed.php",
            "class C",
            "NewNs",
        )
        .unwrap_err();
        assert!(
            error.contains("original file") && error.contains("autoloaded"),
            "{error}"
        );
    }
}

#[test]
fn extraction_keeps_pure_declaration_files_supported() {
    let (result, out) = plan(&[("/move/Old/mixed.php", "<?php namespace Old; const FLAG = 1; function helper() { initialize_later(); } class Other { public $value = FLAG; } class C {}")], "/move/Old/mixed.php", "class C", "NewNs").unwrap();
    assert!(!result
        .warnings
        .iter()
        .any(|warning| warning.contains("bootstrap")));
    let source = &out[Path::new("/move/Old/mixed.php")];
    assert!(
        source.contains("const FLAG")
            && source.contains("function helper")
            && source.contains("class Other")
    );
    assert!(!source.contains("class C"));
    assert!(out[Path::new("/move/NewNs/C.php")].contains("class C"));
}
