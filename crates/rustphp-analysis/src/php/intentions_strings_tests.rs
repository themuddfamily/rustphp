//! Static plans and finite engine acceptance; no engine runs without opt-in.
use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;
const SPRINTF: &str = "Convert interpolation to 'sprintf()'";
const HEREDOC: &str = "Convert to heredoc";
const NOWDOC: &str = "Convert to nowdoc";
fn proposals(source: &str, level: (u8, u8)) -> (String, Vec<PhpIntention>) {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let path = Path::new("/project/strings.php");
    let files = MemorySource::new();
    files.insert(path, &text);
    let db = PhpDb::new(Arc::new(files));
    let options = Options {
        level: Some(level),
        ..Default::default()
    };
    let actions = intentions_at(&db, path, TextSize::from(at as u32), &options, &|_| {
        Vec::new()
    });
    (text, actions)
}
fn convert(source: &str, level: (u8, u8), title: &str) -> String {
    let (text, actions) = proposals(source, level);
    let action = actions
        .iter()
        .find(|a| a.title == title)
        .unwrap_or_else(|| panic!("missing {title}: {source}: {actions:?}"));
    let result = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
    assert!(rustphp_syntax::php::parse(&result).ok(), "{result}");
    result
}
fn absent(source: &str, level: (u8, u8), title: &str) {
    let (_, actions) = proposals(source, level);
    assert!(
        !actions.iter().any(|a| a.title == title),
        "{source}: {actions:?}"
    );
}

#[test]
fn sprintf_freezes_proven_strings_scalars_and_references_in_source_order() {
    let result = convert(
        r#"<?php namespace App; function sprintf() {} function run(string &$name, int $count, bool $ok) { return "Hi <|>$name: $count/$ok"; }"#,
        (8, 0),
        SPRINTF,
    );
    assert!(
        result.contains(
            r#"\sprintf("Hi %s: %s/%s", (string) ($name), (string) ($count), (string) ($ok))"#
        ),
        "{result}"
    );
    assert_eq!(result.matches("(string) ($name)").count(), 1);
    assert!(!result.contains("static function"));
}

#[test]
fn runtime_percent_escapes_and_literal_escape_spelling_are_kept_safe() {
    let result = convert(
        r#"<?php function run($x) { return "<|>100% \x25 \045 \445 \u{25} \%s \n\t\xFF $x"; }"#,
        (8, 0),
        SPRINTF,
    );
    assert!(
        result.contains(r#"100%% %% %% %% %% \%%s \n\t\xFF %s"#),
        "{result}"
    );
    let result = convert(
        r#"<?php function run($x) { return "<|>\u{25} $x"; }"#,
        (5, 6),
        SPRINTF,
    );
    assert!(result.contains(r#"\u{25} %s"#));
}

#[test]
fn basic_array_keys_become_literal_keys_but_complex_constant_keys_stay_constant() {
    let result = convert(
        r#"<?php function run($map) { return "<|>$map[key] $map[01] {$map[KEY]}"; }"#,
        (8, 0),
        SPRINTF,
    );
    assert!(result.contains("(string) ($map['key'])"), "{result}");
    assert!(result.contains("(string) ($map['01'])"));
    assert!(result.contains("(string) ($map[KEY])"));
}

#[test]
fn delimiter_collisions_and_backslash_runs_do_not_change_document_values() {
    let result = convert(r#"<?php $x = 'TEXT TEXT_ <|>it\'s \\ \n';"#, (8, 0), NOWDOC);
    assert!(result.contains("<<<'TEXT__'"), "{result}");
    assert!(result.contains("it's \\ \\n"));
    let result = convert(
        r#"<?php $x = "TEXT <|>say \"hello\" \\\"end\" \x25";"#,
        (8, 0),
        HEREDOC,
    );
    assert!(result.contains("<<<TEXT_"));
    assert!(result.contains(r#"say "hello" \\"end" \x25"#), "{result}");
}

#[test]
fn physical_multiline_crlf_and_trailing_newline_bytes_are_preserved() {
    let source = "<?php\r\nfunction run() { return '<|>first\r\nsecond\r\n'; }\r\n";
    let result = convert(source, (8, 0), NOWDOC);
    assert!(result.contains("<<<'TEXT'\r\n"));
    assert!(
        result.contains("    first\r\n    second\r\n    \r\n    TEXT"),
        "{result:?}"
    );
    assert!(!result.replace("\r\n", "").contains('\n'));
}

#[test]
fn legacy_closing_markers_are_column_zero_and_expression_continuation_moves_to_next_line() {
    let result = convert(
        "<?php\nfunction run() { return '<|>hello'; }\n",
        (5, 6),
        NOWDOC,
    );
    assert!(result.contains("<<<'TEXT'\nhello\nTEXT\n; }"), "{result}");
    let result = convert("<?php\nconsume('<|>hello', 2);\n", (7, 2), NOWDOC);
    assert!(result.contains("hello\nTEXT\n, 2)"), "{result}");
    let result = convert("<?php\nconsume('<|>hello', 2);\n", (7, 3), NOWDOC);
    assert!(result.contains("    hello\n    TEXT, 2)"));
    absent("<?php $x = '<|>hello';", (5, 2), NOWDOC);
}

#[test]
fn mixed_indentation_and_multiline_embedded_php_use_unindented_documents() {
    let result = convert("<?php\n    $x = '<|>a\n\tb';\n", (8, 0), NOWDOC);
    assert!(result.contains("<<<'TEXT'\na\n\tb\nTEXT;"), "{result:?}");
    let result = convert(
        "<?php function run($o) { return \"<|>a {$o->name(\"first\nsecond\")}\"; }",
        (8, 0),
        HEREDOC,
    );
    assert!(result.contains("name(\"first\nsecond\")"));
    assert!(result.contains("\nTEXT;"));
}

#[test]
fn heredoc_interpolation_can_be_formatted_without_copying_closing_indentation() {
    let result = convert(
        "<?php function run($x) { return <<<TEXT\n    hi <|>$x \\\" %%\n    TEXT; }",
        (8, 0),
        SPRINTF,
    );
    assert!(
        result.contains(r#"\sprintf("hi %s \\\" %%%%", (string) ($x))"#),
        "{result}"
    );
    assert!(!result.contains("    hi"));
}

#[test]
fn deprecated_dollar_curly_is_not_silently_reinterpreted_and_nullsafe_requires_php8() {
    absent(
        r#"<?php function run($x) { return "<|>${x}"; }"#,
        (8, 2),
        SPRINTF,
    );
    absent(
        r#"<?php function run($x) { return "<|>{$x?->name}"; }"#,
        (7, 4),
        SPRINTF,
    );
    let result = convert(
        r#"<?php function run($x) { return "<|>{$x?->name}"; }"#,
        (8, 0),
        SPRINTF,
    );
    assert!(result.contains("(string) ($x?->name)"));
}

#[test]
fn interpolation_to_concatenation_still_preserves_literal_and_variable_order() {
    let result = convert(
        r#"<?php $x = "Hello <|>$name, {$user->title}!";"#,
        (8, 0),
        "Convert interpolation to concatenation",
    );
    assert!(result.contains("'Hello ' . $name . ', ' . $user->title . '!'"));
    let result = convert(
        r#"<?php $x = "<|>{$first}{$second}";"#,
        (8, 0),
        "Convert interpolation to concatenation",
    );
    assert!(result.contains("'' . $first . $second"));
}

#[test]
fn optional_php_acceptance_keeps_bytes_coercion_warnings_references_and_evaluation_order() {
    let Some(php) = std::env::var_os("RUSTPHP_PHP_REFACTOR_ACCEPTANCE") else {
        return;
    };
    let cases = [
        (
            SPRINTF,
            r#"<?php
$GLOBALS['trace'] = []; $second = 'before';
class First { public function __toString() { $GLOBALS['trace'][] = 'cast'; $GLOBALS['second'] = 'after'; return 'first'; } }
$first = new First;
$result = "<|>{$first}|{$second}";
echo json_encode([bin2hex($result), $GLOBALS['trace'], $second]);
"#,
        ),
        (
            SPRINTF,
            r#"<?php
set_error_handler(function ($level, $message) { $GLOBALS['warnings'][] = [$level, $message]; return true; });
$GLOBALS['warnings'] = []; $map = ['key' => 'value', '01' => 'leading']; $x = [1];
$result = "<|>100% \x25 \045 \445 \u{25} \%s \xFF $map[key] $map[01] $x $undefined";
echo json_encode([bin2hex($result), $GLOBALS['warnings']]);
"#,
        ),
        (
            NOWDOC,
            r#"<?php $result = '<|>TEXT TEXT_ it\'s \\ \n
trailing
'; echo bin2hex($result);"#,
        ),
        (
            HEREDOC,
            r#"<?php $x = 'value'; $result = "<|>TEXT say \"hello\" \\\"end\" \n\xFF $x"; echo bin2hex($result);"#,
        ),
        (
            NOWDOC,
            "<?php\r\n$result = '<|>first\r\n\tsecond\r\n'; echo bin2hex($result);\r\n",
        ),
        (
            SPRINTF,
            "<?php $x = 'v'; $result = <<<TEXT\n    <|>hi $x \\\" %\n    TEXT; echo bin2hex($result);",
        ),
    ];
    let directory = tempfile::tempdir().unwrap();
    for (i, (title, source)) in cases.iter().enumerate() {
        let converted = convert(source, (8, 0), title);
        let original = source.replace("<|>", "");
        let mut outputs = Vec::new();
        for (name, code) in [("before", original), ("after", converted)] {
            let file = directory.path().join(format!("{i}-{name}.php"));
            std::fs::write(&file, code).unwrap();
            let result = std::process::Command::new(&php)
                .arg("-d")
                .arg("display_errors=stderr")
                .arg(&file)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{i}/{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(
                result.stderr.is_empty(),
                "{i}/{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            outputs.push(result.stdout);
        }
        assert_eq!(outputs[0], outputs[1], "fixture {i}");
    }
}

#[test]
fn binary_prefix_unknown_unicode_escapes_and_legacy_eof_are_not_corrupted() {
    let result = convert(
        r#"<?php function run($x) { return b"<|>\é $x"; }"#,
        (8, 0),
        SPRINTF,
    );
    assert!(result.contains(r#"\é %s"#), "{result}");
    let result = convert("<?php $x = '<|>last';", (5, 6), NOWDOC);
    assert!(result.contains("last\nTEXT\n;"), "{result}");
}
