use crate::php::{format_php, format_php_range};
use rustphp_core::{TextRange, TextSize};
use rustphp_settings::php_style::PhpStyle;

fn style(keep: bool) -> PhpStyle {
    let mut style = PhpStyle::preset("PSR-12").unwrap();
    for key in [
        "CALL_PARAMETERS_WRAP",
        "METHOD_PARAMETERS_WRAP",
        "ARRAY_INITIALIZER_WRAP",
    ] {
        assert!(style.set(key, "normal"));
    }
    assert!(style.set("RIGHT_MARGIN", "60"));
    assert!(style.set("KEEP_LINE_BREAKS", if keep { "true" } else { "false" }));
    for key in [
        "CALL_PARAMETERS_LPAREN_ON_NEXT_LINE",
        "CALL_PARAMETERS_RPAREN_ON_NEXT_LINE",
        "METHOD_PARAMETERS_LPAREN_ON_NEXT_LINE",
        "METHOD_PARAMETERS_RPAREN_ON_NEXT_LINE",
        "ARRAY_INITIALIZER_LBRACE_ON_NEXT_LINE",
        "ARRAY_INITIALIZER_RBRACE_ON_NEXT_LINE",
    ] {
        assert!(style.set(key, "false"));
    }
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
fn fills_long_lines_inside_existing_multiline_calls_parameters_and_arrays() {
    let out = stable(include_str!("fixtures/normal_list_fill.php"), &style(true));
    for line in out.lines() {
        assert!(line.chars().count() <= 60, "{line}");
    }
    assert!(out.contains("// leading comment for ten\n"));
    assert!(out.contains("'three', // trailing note\n"), "{out}");
    assert!(
        out.lines()
            .any(|line| line.matches("'two'").count() == 1 && line.contains("'one'")),
        "{out}"
    );
}

#[test]
fn keep_line_breaks_controls_repacking_safe_boundaries() {
    let source = "<?php\nfoo(\n1,\n2,\n3\n);\n$items = [\n1,\n2,\n3\n];\n";
    let kept = stable(source, &style(true));
    assert!(!kept.contains("foo(1, 2, 3)"), "{kept}");
    let joined = stable(source, &style(false));
    assert!(joined.contains("foo(1, 2, 3)"), "{joined}");
    assert!(joined.contains("[1, 2, 3]"), "{joined}");
}

#[test]
fn trailing_and_leading_comments_keep_their_attachment_when_repacking() {
    let source = "<?php\nfoo(1, // first stays here\n2,\n// next belongs to three\n3, /* after three */ 4, 5);\n";
    let out = stable(source, &style(false));
    assert!(out.contains("1, // first stays here\n"), "{out}");
    assert!(out.contains("// next belongs to three\n"), "{out}");
    assert!(out.contains("3, /* after three */"), "{out}");
    assert_eq!(out.matches("first stays here").count(), 1);
}

#[test]
fn nested_layout_and_multiline_literals_preserve_bytes_and_are_stable() {
    let source = "<?php\nfoo([1, 2, 3], bar(\n4,\n5\n), 'a literal that cannot be split despite being much longer than the configured right margin', \"line one\nline two\", <<<TXT\nheredoc bytes\nTXT\n);\n";
    for keep in [true, false] {
        let out = stable(source, &style(keep));
        assert!(out.contains("\"line one\nline two\""), "{out}");
        assert!(out.contains("<<<TXT\nheredoc bytes\nTXT"), "{out}");
        assert!(out.contains("'a literal that cannot be split despite being much longer than the configured right margin'"));
    }
}

#[test]
fn comment_wrapping_preserves_formatter_off_partial_ranges_and_crlf() {
    let configured = style(false);
    let source = "<?php\n// @formatter:off\nfoo( 1,2,3 );\n// @formatter:on\nfoo(\n1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18,\n);\n";
    let out = stable(source, &configured);
    assert!(out.contains("foo( 1,2,3 );"));
    let crlf = stable(&source.replace('\n', "\r\n"), &configured);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
    let plain = "<?php\nfoo(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18);\n";
    let start = plain.find("10").unwrap();
    let partial = format_php_range(
        plain,
        &configured,
        TextRange::new(
            TextSize::from(start as u32),
            TextSize::from((start + 2) as u32),
        ),
    )
    .unwrap();
    assert!(!partial.contains("\n    "), "{partial}");
}

#[test]
fn inline_block_comment_remains_before_the_next_wrapped_argument() {
    let source = "<?php\nfoo('one', 'two', /* explains two */ 'three_long_argument', 'four_long_argument', 'five_long_argument');\n";
    let out = stable(source, &style(true));
    assert!(out.contains("'two', /* explains two */"), "{out}");
    assert_eq!(out.matches("/* explains two */").count(), 1);
    assert!(out.contains("\n    "), "{out}");
}

#[test]
fn full_list_selection_fills_but_other_statements_and_mixed_html_remain_safe() {
    let configured = style(true);
    let source = "<?php\n$unselected=1;\nfoo(\n1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18,\n);\n$after=2;\n";
    let start = source.find('(').unwrap();
    let end = source.find(");").unwrap() + 1;
    let out = format_php_range(
        source,
        &configured,
        TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32)),
    )
    .unwrap();
    assert!(out.contains("$unselected=1;") && out.contains("$after=2;"));
    assert!(out
        .lines()
        .filter(|line| line.trim_start().starts_with('1'))
        .all(|line| line.chars().count() <= 60));
    stable(
        "<p>template</p><?php foo(1, 2, 3); ?><p>end</p>",
        &configured,
    );
}

#[test]
fn normal_fill_honors_delimiter_line_options_without_chopping_every_item() {
    let mut configured = style(false);
    assert!(configured.set("CALL_PARAMETERS_LPAREN_ON_NEXT_LINE", "true"));
    assert!(configured.set("CALL_PARAMETERS_RPAREN_ON_NEXT_LINE", "true"));
    let out = stable(
        "<?php\nfoo('one', 'two', 'three', 'four', 'five', 'six', 'seven', 'eight', 'nine');\n",
        &configured,
    );
    assert!(out.contains("foo(\n"), "{out}");
    assert!(out.contains("\n);"), "{out}");
    assert!(
        out.lines().any(|line| line.matches("',").count() >= 2),
        "{out}"
    );
}

#[test]
fn unbreakable_items_wider_than_the_margin_stay_whole_and_neighbours_still_fill() {
    let long = "'".to_string() + &"x".repeat(70) + "'";
    let source =
        format!("<?php\nfoo(1, {long}, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16);\n");
    let out = stable(&source, &style(false));
    // The literal is never split and sits on a line of its own content.
    assert!(out.contains(&format!("\n    {long},")), "{out}");
    for line in out.lines().filter(|l| !l.contains(&long)) {
        assert!(line.chars().count() <= 60, "{line:?}\n{out}");
    }
    // A pre-existing multiline list with a comment before an unbreakable item
    // keeps the comment attached to the item it precedes.
    let source = format!("<?php\nfoo(\n1,\n2,\n// why\n{long},\n3,\n);\n");
    let out = stable(&source, &style(false));
    assert!(out.contains(&format!("// why\n    {long},")), "{out}");
}
