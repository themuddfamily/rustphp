use crate::php::{format_php, format_php_range};
use rustphp_core::{TextRange, TextSize};
use rustphp_settings::php_style::PhpStyle;

fn style(mode: &str) -> PhpStyle {
    let mut style = PhpStyle::preset("PSR-12").unwrap();
    assert!(style.set("METHOD_CALL_CHAIN_WRAP", mode));
    assert!(style.set("RIGHT_MARGIN", "60"));
    style
}
fn stable(source: &str, style: &PhpStyle) -> String {
    let once = format_php(source, style).unwrap();
    assert_eq!(
        format_php(&once, style).unwrap(),
        once,
        "non-idempotent: {once}"
    );
    once
}

#[test]
fn all_chain_wrap_modes_apply_to_short_and_long_chains() {
    let short = "<?php\n$x = $b->first()->second();\n";
    for mode in ["off", "normal", "on_every_item"] {
        assert!(stable(short, &style(mode)).contains("$b->first()->second()"));
    }
    let split = stable(short, &style("split_into_lines"));
    assert!(split.contains("\n    ->first()\n    ->second()"), "{split}");
    let long = "<?php\n$x = $builder->firstArgument('one')->secondArgument('two')->thirdArgument('three')->last();\n";
    assert!(!stable(long, &style("off")).contains("\n    ->"));
    let fill = stable(long, &style("normal"));
    assert!(fill.contains("\n    ->"), "{fill}");
    assert!(
        fill.lines().any(|line| line.matches("->").count() >= 2),
        "{fill}"
    );
    let chop = stable(long, &style("on_every_item"));
    assert_eq!(
        chop.lines()
            .filter(|line| line.trim_start().starts_with("->"))
            .count(),
        4
    );
}

#[test]
fn chain_alignment_and_semicolon_use_visual_columns() {
    let source = "<?php\n$builder->one()\n->two()\n->three();\n";
    let mut aligned = style("off");
    assert!(aligned.set("ALIGN_MULTILINE_CHAINED_METHODS", "true"));
    assert!(aligned.set("PLACE_SEMICOLON_ON_NEW_LINE_FOR_CHAIN", "true"));
    let result = stable(source, &aligned);
    assert!(
        result.contains("\n        ->two()\n        ->three()\n;"),
        "{result}"
    );
    let mut chopped = style("split_into_lines");
    assert!(chopped.set("ALIGN_MULTILINE_CHAINED_METHODS", "true"));
    stable("<?php\n$result = $builder->first()->second();\n", &chopped);
}

#[test]
fn nullsafe_and_nested_chains_remain_structurally_safe_and_stable() {
    let source = include_str!("fixtures/method_chains.php");
    for mode in ["off", "normal", "on_every_item", "split_into_lines"] {
        let result = stable(source, &style(mode));
        assert!(result.contains("?->"));
        assert!(result.contains("'active'"));
    }
}

#[test]
fn comments_protection_partial_selections_and_crlf_do_not_get_new_chain_breaks() {
    let style = style("split_into_lines");
    let protected = "<?php\n// @formatter:off\n$x=$b->first()->second();\n// @formatter:on\n";
    assert!(stable(protected, &style).contains("$x=$b->first()->second();"));
    let commented = "<?php\n$b->first() /* keep */ ->second();\n";
    assert!(stable(commented, &style).contains("->first() /* keep */ ->second()"));
    let source = "<?php\n$b->first()->second();\n";
    let start = source.find("first").unwrap();
    let partial = format_php_range(
        source,
        &style,
        TextRange::new(
            TextSize::from(start as u32),
            TextSize::from((start + 5) as u32),
        ),
    )
    .unwrap();
    assert!(!partial.contains("\n    ->"), "{partial}");
    let crlf = stable(&source.replace('\n', "\r\n"), &style);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
}

#[test]
fn chop_if_long_chops_preexisting_multiline_chain_and_single_call_is_unchanged() {
    let result = stable("<?php\n$b->first()\n->second();\n", &style("on_every_item"));
    assert!(
        result.contains("\n    ->first()\n    ->second()"),
        "{result}"
    );
    assert!(stable("<?php\n$b->single();\n", &style("split_into_lines")).contains("$b->single();"));
}

#[test]
fn nested_statement_chain_uses_statement_indent_and_unbreakable_item_is_retained() {
    let result = stable("<?php\nfunction f() { $b->first()->second('a single deliberately unbreakable literal that is longer than the margin'); }\n", &style("split_into_lines"));
    assert!(
        result.contains("\n        ->first()\n        ->second("),
        "{result}"
    );
    assert!(result
        .contains("'a single deliberately unbreakable literal that is longer than the margin'"));
}
