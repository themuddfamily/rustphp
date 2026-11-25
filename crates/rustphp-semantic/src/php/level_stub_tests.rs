//! Version-dependent reference-ide-stubs signatures follow the project's PHP
//! language level (`#[LanguageLevelTypeAware]`).
use crate::php::{query::type_at, MemorySource, PhpDb, PhpType as P};
use rustphp_core::TextSize;
use std::{path::Path, sync::Arc};

const STUB: &str = r#"<?php
/**
 * @return string[]|false
 */
#[Pure]
#[LanguageLevelTypeAware(["8.0" => "string[]"], default: "string[]|false")]
function explode(string $separator, string $string, int $limit = PHP_INT_MAX) {}

#[LanguageLevelTypeAware(['8.0' => 'int', '8.3' => 'positive-int'], default: 'int|false')]
function levels() {}
"#;

fn inferred(level: Option<(u8, u8)>, code: &str, needle: &str) -> P {
    let source = MemorySource::new();
    source.insert("/stubs/standard/standard_1.php", STUB);
    source.insert("/p/a.php", code);
    source.set_language_level(level);
    let db = PhpDb::new(Arc::new(source));
    type_at(
        &db,
        Path::new("/p/a.php"),
        TextSize::new(code.find(needle).unwrap() as u32),
    )
    .unwrap()
}

#[test]
fn explode_returns_an_array_from_php_8_and_array_or_false_before() {
    let code = "<?php\n$parts = explode(',', 'a,b');\n$parts;\n";
    let php8 = inferred(Some((8, 2)), code, "$parts;");
    assert!(!php8.to_string().contains("false"), "{php8}");
    let php74 = inferred(Some((7, 4)), code, "$parts;");
    assert!(php74.to_string().contains("false"), "{php74}");
    // Without a known level the newest variant applies.
    let newest = inferred(None, code, "$parts;");
    assert_eq!(newest, php8);
}

#[test]
fn the_newest_variant_not_above_the_level_is_selected() {
    let code = "<?php\n$n = levels();\n$n;\n";
    assert_eq!(inferred(Some((8, 1)), code, "$n;"), P::Int);
    assert!(inferred(Some((7, 0)), code, "$n;")
        .to_string()
        .contains("false"));
    assert_ne!(inferred(Some((8, 3)), code, "$n;"), P::Int);
}
