//! Semantic-safety rules of the code conversions (see the module doc of
//! `intentions.rs`): each conversion is offered only under its rule.
use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn proposals(source: &str, level: (u8, u8)) -> (String, Vec<PhpIntention>) {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let files = Arc::new(MemorySource::new());
    let path = Path::new("/project/safety.php");
    files.insert(path, &text);
    let db = PhpDb::new(files);
    let options = Options {
        level: Some(level),
        ..Default::default()
    };
    let actions = intentions_at(&db, path, TextSize::from(at as u32), &options, &|_| {
        Vec::new()
    });
    (text, actions)
}
fn apply(source: &str, level: (u8, u8), title: &str) -> String {
    let (text, actions) = proposals(source, level);
    let action = actions
        .iter()
        .find(|a| a.title == title)
        .unwrap_or_else(|| {
            panic!(
                "missing {title}: {:?}",
                actions.iter().map(|a| &a.title).collect::<Vec<_>>()
            )
        });
    let result = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
    assert!(
        rustphp_syntax::php::parse(&result).errors().is_empty(),
        "{result}"
    );
    result
}
fn absent(source: &str, level: (u8, u8), title: &str) {
    let (_, actions) = proposals(source, level);
    let found: Vec<&String> = actions.iter().map(|a| &a.title).collect();
    assert!(
        !found.iter().any(|t| *t == title),
        "{title} offered: {found:?}"
    );
}

#[test]
fn interpolation_only_for_variables_and_property_chains() {
    let title = "Convert concatenation to interpolation";
    assert_eq!(
        apply(
            "<?php\n$s = 'Hi ' .<|> $user->name->first . '!';\n",
            (8, 2),
            title
        ),
        "<?php\n$s = \"Hi {$user->name->first}!\";\n"
    );
    absent(
        "<?php\n$s = 'Hi ' .<|> $user->name() . '!';\n",
        (8, 2),
        title,
    );
    absent("<?php\n$s = 'Hi ' .<|> $names[0] . '!';\n", (8, 2), title);
    absent(
        "<?php\n$s = 'Hi ' .<|> $user?->name . '!';\n",
        (8, 2),
        title,
    );
    absent(
        "<?php\n$s = 'Hi ' .<|> strtoupper($n) . '!';\n",
        (8, 2),
        title,
    );
    // `sprintf()` accepts any expression.
    assert_eq!(
        apply(
            "<?php\n$s = 'Hi ' .<|> $user->name() . '!';\n",
            (8, 2),
            "Convert concatenation to 'sprintf()'"
        ),
        "<?php\n$s = sprintf('Hi %s!', $user->name());\n"
    );
}

#[test]
fn str_contains_needs_php80_and_two_positional_arguments() {
    let title = "Replace with 'str_contains()'";
    let src = "<?php\n$b = strpos($h, $n) !=<|>= false;\n";
    assert_eq!(
        apply(src, (8, 0), title),
        "<?php\n$b = str_contains($h, $n);\n"
    );
    absent(src, (7, 4), title);
    absent(
        "<?php\n$b = strpos($h, $n, 2) !=<|>= false;\n",
        (8, 2),
        title,
    );
    absent(
        "<?php\n$b = strpos(haystack: $h, needle: $n) !=<|>= false;\n",
        (8, 2),
        title,
    );
    absent(
        "<?php\n$b = strpos(...$args) !=<|>= false;\n",
        (8, 2),
        title,
    );
    assert_eq!(
        apply("<?php\n$b = strpos($h, $n) =<|>== false;\n", (8, 0), title),
        "<?php\n$b = !str_contains($h, $n);\n"
    );
}

#[test]
fn switch_to_match_needs_break_or_return_and_strict_safe_labels() {
    let title = "Convert 'switch' to 'match'";
    let direct = "<?php\nfunction f(int $x) {\n    sw<|>itch ($x) {\n        case 1:\n            return 'a';\n        default:\n            return 'b';\n    }\n}\n";
    assert_eq!(
        apply(direct, (8, 0), title),
        "<?php\nfunction f(int $x) {\n    return match ($x) {\n        1 => 'a',\n        default => 'b',\n    };\n}\n"
    );
    absent(direct, (7, 4), title);
    // A case falling through into the next one is not an arm.
    absent(
        "<?php\nfunction f(int $x) {\n    sw<|>itch ($x) {\n        case 1:\n            log('a');\n        case 2:\n            return 'b';\n        default:\n            return 'c';\n    }\n}\n",
        (8, 2),
        title,
    );
    // Mixed literal domains keep loose comparison through `match (true)`.
    let mixed = apply(
        "<?php\nfunction f($x) {\n    sw<|>itch ($x) {\n        case 1:\n            return 'a';\n        case 'one':\n            return 'b';\n        default:\n            return 'c';\n    }\n}\n",
        (8, 2),
        title,
    );
    assert!(mixed.contains("match (true)"), "{mixed}");
    assert!(mixed.contains("== (1)"), "{mixed}");
}

#[test]
fn closure_to_arrow_refuses_by_reference_multi_statement_and_free_variables() {
    let title = "Convert to arrow function";
    assert_eq!(
        apply(
            "<?php\n$f = fun<|>ction ($x) use ($y) { return $x + $y; };\n",
            (8, 2),
            title
        ),
        "<?php\n$f = fn($x) => $x + $y;\n"
    );
    absent(
        "<?php\n$f = fun<|>ction ($x) use (&$y) { return $x + $y; };\n",
        (8, 2),
        title,
    );
    absent(
        "<?php\n$f = fun<|>ction ($x) { $y = 2; return $x + $y; };\n",
        (8, 2),
        title,
    );
    absent(
        "<?php\n$f = fun<|>ction &($x) { return $x; };\n",
        (8, 2),
        title,
    );
    // `$y` is undefined inside the closure but captured by an arrow function.
    absent(
        "<?php\n$y = 1;\n$f = fun<|>ction ($x) { return $x + $y; };\n",
        (8, 2),
        title,
    );
    // Variables of a nested closure are not free variables of this one.
    assert!(apply(
        "<?php\n$f = fun<|>ction ($x) { return array_map(fn($y) => $y + $x, $x); };\n",
        (8, 2),
        title
    )
    .starts_with("<?php\n$f = fn($x) =>"));
}

#[test]
fn named_arguments_need_known_signature_without_variadics() {
    let title = "Use named arguments";
    assert_eq!(
        apply(
            "<?php\nfunction f(int $a, int $b) {}\nf(<|>1, 2);\n",
            (8, 0),
            title
        ),
        "<?php\nfunction f(int $a, int $b) {}\nf(a: 1, b: 2);\n"
    );
    absent(
        "<?php\nfunction f(int $a, int $b) {}\nf(<|>1, 2);\n",
        (7, 4),
        title,
    );
    absent(
        "<?php\nfunction f(int ...$a) {}\nf(<|>1, 2);\n",
        (8, 2),
        title,
    );
    absent("<?php\nunknown(<|>1, 2);\n", (8, 2), title);
    absent(
        "<?php\nfunction f(int $a, int $b) {}\nf(<|>...$pair);\n",
        (8, 2),
        title,
    );
    absent(
        "<?php\nfunction f(int $a, int $b) {}\n$g = 'f';\n$g(<|>1, 2);\n",
        (8, 2),
        title,
    );
}

#[test]
fn flip_operands_only_for_pure_operands_and_non_array_sums() {
    assert_eq!(
        apply("<?php\n$b = $a <<|> $c->d;\n", (8, 2), "Flip '<'"),
        "<?php\n$b = $c->d > $a;\n"
    );
    absent("<?php\n$b = f() =<|>= $c;\n", (8, 2), "Flip '=='");
    absent("<?php\n$b = $a &<|>& g();\n", (8, 2), "Flip '&&'");
    absent("<?php\n$b = $i++ <<|> $n;\n", (8, 2), "Flip '<'");
    absent("<?php\n$b = [1] +<|> $c;\n", (8, 2), "Flip '+'");
    absent("<?php\n$c = [2];\n$b = $c +<|> $d;\n", (8, 2), "Flip '+'");
    assert_eq!(
        apply("<?php\n$b = !$a |<|>| $c;\n", (8, 2), "Flip '||'"),
        "<?php\n$b = $c || !$a;\n"
    );
}
