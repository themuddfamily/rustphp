use crate::php::{format_php, format_php_range};
use rustphp_core::{TextRange, TextSize};
use rustphp_settings::php_style::PhpStyle;

fn style(option: &str, mode: &str) -> PhpStyle {
    let mut style = PhpStyle::preset("PSR-12").unwrap();
    assert!(style.set(option, mode));
    assert!(style.set("RIGHT_MARGIN", "60"));
    style
}
fn stable(source: &str, style: &PhpStyle) -> String {
    let once = format_php(source, style).unwrap();
    assert_eq!(
        format_php(&once, style).unwrap(),
        once,
        "not idempotent: {once}"
    );
    once
}

#[test]
fn match_arm_wrap_modes_do_not_split_multiple_conditions_or_nested_arguments() {
    let short = "<?php\n$x = match ($v) { 1, 2 => foo(1, 2), default => 0 };\n";
    for mode in ["off", "normal", "on_every_item"] {
        let out = stable(short, &style("MATCH_ARMS_WRAP", mode));
        assert!(out.contains("{ 1, 2 => foo(1, 2), default => 0 }"), "{out}");
    }
    let split = stable(short, &style("MATCH_ARMS_WRAP", "split_into_lines"));
    assert!(
        split.contains("\n    1, 2 => foo(1, 2),\n    default => 0\n}"),
        "{split}"
    );
    let long = "<?php\n$x = match ($v) { 1 => first_long_result(), 2 => second_long_result(), 3 => third_long_result(), default => 0 };\n";
    for mode in ["normal", "on_every_item", "split_into_lines"] {
        let out = stable(long, &style("MATCH_ARMS_WRAP", mode));
        assert!(out.contains("\n    "), "{mode}: {out}");
        assert!(out.contains("first_long_result()") && out.contains("second_long_result()"));
    }
}

#[test]
fn attribute_group_and_sibling_group_controls_apply_without_new_syntax() {
    let source = "<?php\n#[First, Second(values: [1, 2])] #[Third] class C {}\n";
    let split = stable(source, &style("ATTRIBUTES_WRAP", "split_into_lines"));
    assert!(
        split.contains("#[\n    First,\n    Second(values: [1, 2])\n]"),
        "{split}"
    );
    assert!(split.contains("]\n#["), "{split}");
    let off = stable(source, &style("ATTRIBUTES_WRAP", "off"));
    assert!(!off.contains("#[\n"), "{off}");
    let long = "<?php\n#[FirstLongAttributeName, SecondLongAttributeName, ThirdLongAttributeName] class C {}\n";
    for mode in ["normal", "on_every_item"] {
        assert!(stable(long, &style("ATTRIBUTES_WRAP", mode)).contains("\n    "));
    }
}

#[test]
fn fixture_modes_are_stable_for_parameter_attributes_and_nested_match() {
    let source = include_str!("fixtures/attribute_match.php");
    for mode in ["off", "normal", "on_every_item", "split_into_lines"] {
        let mut configured = style("ATTRIBUTES_WRAP", mode);
        assert!(configured.set("MATCH_ARMS_WRAP", mode));
        stable(source, &configured);
    }
    stable(
        "<?php\n$x = match ($v) { 1 => match ($w) { 2 => 3, default => 4 }, default => 0 };\n",
        &style("MATCH_ARMS_WRAP", "split_into_lines"),
    );
}

#[test]
fn preserve_comments_protected_regions_partial_selections_and_crlf() {
    let mut configured = style("ATTRIBUTES_WRAP", "split_into_lines");
    assert!(configured.set("MATCH_ARMS_WRAP", "split_into_lines"));
    let comment = "<?php\n#[First, /* keep */ Second] class C {}\n$x = match ($v) { 1 => 2, /* keep */ default => 0 };\n";
    let out = stable(comment, &configured);
    assert!(out.contains("#[First, /* keep */ Second]"), "{out}");
    assert!(out.contains("{ 1 => 2, /* keep */ default => 0 }"), "{out}");
    let protected = "<?php\n// @formatter:off\n#[First,Second] class C {}\n$x=match($v){1=>2,default=>0};\n// @formatter:on\n";
    let out = stable(protected, &configured);
    assert!(out.contains("#[First,Second] class C {}\n$x=match($v){1=>2,default=>0};"));
    let source = "<?php\n$x = match ($v) { 1 => 2, default => 0 };\n";
    let start = source.find("default").unwrap();
    let partial = format_php_range(
        source,
        &configured,
        TextRange::new(
            TextSize::from(start as u32),
            TextSize::from((start + 7) as u32),
        ),
    )
    .unwrap();
    assert!(!partial.contains("\n    default"));
    let crlf = stable(&source.replace('\n', "\r\n"), &configured);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
}
