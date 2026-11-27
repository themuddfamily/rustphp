//! Create from usage: class-like files from static calls, constant fetches,
//! `instanceof`, `catch` and attributes.
use super::*;
use rustphp_semantic::php::MemorySource;
use rustphp_core::test_paths::abs;
use std::sync::Arc;

fn kinds(source: &str, level: (u8, u8)) -> Vec<(String, String)> {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let files = Arc::new(MemorySource::new());
    let path = &abs("/project/src/Main.php");
    files.insert(path, &text);
    let db = PhpDb::new(files);
    let options = Options {
        level: Some(level),
        root_prefixes: vec![("App".into(), abs("/project/src"))],
        ..Default::default()
    };
    intentions_at(&db, path, TextSize::from(at as u32), &options, &|_| {
        Vec::new()
    })
    .into_iter()
    .filter_map(|item| {
        let (path, content) = item.new_file?;
        let declaration = content
            .lines()
            .find(|line| line.ends_with(" Missing"))?
            .split_whitespace()
            .next()?
            .to_string();
        Some((declaration, path.display().to_string()))
    })
    .collect()
}

#[test]
fn class_like_files_are_created_from_more_usage_sites() {
    let expect = |source: &str, expected: &[&str]| {
        let found = kinds(source, (8, 2));
        let declarations: Vec<&str> = found.iter().map(|(d, _)| d.as_str()).collect();
        assert_eq!(declarations, expected, "{source}");
        for (_, path) in &found {
            assert_eq!(Path::new(path), abs("/project/src/Missing.php"));
        }
    };
    expect("<?php namespace App; Mis<|>sing::run();", &["class"]);
    expect(
        "<?php namespace App; $x = Mis<|>sing::Active;",
        &["class", "enum"],
    );
    expect(
        "<?php namespace App; $x = Mis<|>sing::class;",
        &["class", "interface", "enum"],
    );
    expect(
        "<?php namespace App; $y = $x instanceof Mis<|>sing;",
        &["class", "interface"],
    );
    expect(
        "<?php namespace App; try {} catch (Mis<|>sing $e) {}",
        &["class", "interface"],
    );
    expect("<?php namespace App; #[Mis<|>sing] class A {}", &["class"]);
    // Enums need PHP 8.1; argument positions are not class positions.
    assert_eq!(
        kinds("<?php namespace App; $x = Mis<|>sing::Active;", (8, 0)).len(),
        1
    );
    expect("<?php namespace App; Other::run(Mis<|>sing);", &[]);
    expect("<?php namespace App; self<|>::run();", &[]);
}
