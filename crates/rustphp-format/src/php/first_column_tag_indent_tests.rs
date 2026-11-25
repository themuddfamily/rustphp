//! Unexecuted regression fixtures for the native settings contract:
//! https://www.reference-vendor.com/help/reference-ide/settings-code-style-php.html
//! Keep-first-column preserves existing comment placement. PHP-tags indentation
//! contributes one structural level; lexical scopes survive PHP/HTML islands.
use super::*;
fn style(tags: bool, keep: bool) -> PhpStyle {
    let mut style = PhpStyle::preset("PSR-12").unwrap();
    for (key, value) in [
        (
            "INDENT_CODE_IN_PHP_TAGS",
            if tags { "true" } else { "false" },
        ),
        (
            "KEEP_FIRST_COLUMN_COMMENT",
            if keep { "true" } else { "false" },
        ),
        ("BLANK_LINES_AFTER_OPENING_TAG", "0"),
        ("INDENT_SIZE", "4"),
        ("CONTINUATION_INDENT_SIZE", "4"),
    ] {
        assert!(style.set(key, value), "{key}");
    }
    style
}
fn stable(source: &str, style: &PhpStyle) -> String {
    let once = format_php(source, style).unwrap_or_else(|e| panic!("{e}\n{source}"));
    let twice = format_php(&once, style).unwrap_or_else(|e| panic!("second pass: {e}\n{once}"));
    assert_eq!(once, twice, "idempotence");
    once
}
#[test]
fn column_zero_line_block_and_doc_comments_are_preserved_or_indented_by_context() {
    let source="<?php\nif ($ready) {\n// zero\n# hash\n/* block\n * content\n */\n/**\n * Summary.\n */\nwork();\n}\n";
    assert!(PhpStyle::default().flag("KEEP_FIRST_COLUMN_COMMENT"));
    let kept = stable(source, &style(false, true));
    for comment in [
        "\n// zero\n",
        "\n# hash\n",
        "\n/* block\n * content\n */",
        "\n/**\n * Summary.\n */",
    ] {
        assert!(kept.contains(comment), "{kept}");
    }
    assert!(kept.contains("\n    work();\n"), "{kept}");
    let aligned = stable(source, &style(false, false));
    for comment in [
        "\n    // zero\n",
        "\n    # hash\n",
        "\n    /* block\n     * content\n     */",
        "\n    /**\n     * Summary.\n     */",
    ] {
        assert!(aligned.contains(comment), "{aligned}");
    }
}
#[test]
fn keeping_zero_column_does_not_preserve_other_comment_indents_or_move_code() {
    let source =
        "<?php\nif ($ready) {\n // one-space comment\n// column-zero comment\nwork();\n}\n";
    let output = stable(source, &style(true, true));
    assert!(output.contains("\n    if ($ready) {"), "{output}");
    assert!(
        output.contains("\n        // one-space comment\n// column-zero comment\n        work();"),
        "{output}"
    );
}
#[test]
fn pure_php_tag_indent_adds_exactly_one_level_to_root_and_nested_code() {
    let source = "<?php\nif ($ready) {\nwork();\n}\nfinish();\n";
    let plain = stable(source, &style(false, false));
    assert!(
        plain.contains("\nif ($ready) {\n    work();\n}\nfinish();"),
        "{plain}"
    );
    let indented = stable(source, &style(true, false));
    assert!(
        indented.contains("\n    if ($ready) {\n        work();\n    }\n    finish();"),
        "{indented}"
    );
}
#[test]
fn first_comment_after_tag_can_stay_at_zero_without_canceling_tag_indent() {
    let source = "<?php\n// heading\nwork();\n";
    let kept = stable(source, &style(true, true));
    assert!(kept.contains("\n// heading\n    work();"), "{kept}");
    let moved = stable(source, &style(true, false));
    assert!(moved.contains("\n    // heading\n    work();"), "{moved}");
}
#[test]
fn mixed_html_php_lines_use_host_indent_without_modifying_html_or_tag_lines() {
    let source =
        "<section>\n  <?php\nif ($ready) {\nwork();\n}\n  ?>\n  <p> raw   text </p>\n</section>\n";
    for (tags, root, body) in [(false, "  ", "      "), (true, "      ", "          ")] {
        let output = stable(source, &style(tags, false));
        assert!(
            output.contains(&format!(
                "  <?php\n{root}if ($ready) {{\n{body}work();\n{root}}}\n  ?>"
            )),
            "{output}"
        );
        assert!(
            output.ends_with("  <p> raw   text </p>\n</section>\n"),
            "{output}"
        );
    }
}
#[test]
fn short_echo_and_inline_tags_do_not_gain_newlines_or_rewrite_literal_content() {
    let multiline = "<p><?=\n$value\n?></p>\n";
    assert_eq!(
        stable(multiline, &style(true, false)),
        "<p><?=\n    $value\n?></p>\n"
    );
    assert_eq!(stable(multiline, &style(false, false)), multiline);
    let inline = "<p><?=$value?></p>\n";
    assert_eq!(stable(inline, &style(true, false)), inline);
}
#[test]
fn scopes_cross_islands_without_accumulating_tag_indent_or_html_columns() {
    let source =
        "<?php if ($ready) { ?>\n<div>raw   output</div>\n  <?php\nwork();\n  ?>\n<?php\n}\n?>\n";
    let output = stable(source, &style(true, false));
    assert!(
        output.contains("  <?php\n          work();\n  ?>"),
        "{output}"
    );
    assert!(output.contains("<?php\n    }\n?>"), "{output}");
    assert!(output.contains("<div>raw   output</div>"), "{output}");
    // Content columns in a preceding HTML tag are not PHP scope indentation.
    let inline_host = "<div><?=\n$value\n?></div>";
    assert!(stable(inline_host, &style(true, false)).contains("<?=\n    $value\n?>"));
}
#[test]
fn alternative_control_blocks_and_multiple_short_echo_islands_keep_scope() {
    let source="<?php if ($ready): ?>\n<div>raw</div>\n  <?php\nwork();\n  ?>\n<?php else: ?>\n  <?=\n$value\n?>\n<?php endif; ?>\n";
    let output = stable(source, &style(true, false));
    assert!(
        output.contains("  <?php\n          work();\n  ?>"),
        "{output}"
    );
    assert!(output.contains("  <?=\n          $value\n?>"), "{output}");
    assert!(output.ends_with("<?php endif; ?>\n"), "{output}");
}
#[test]
fn strings_heredoc_and_formatter_off_spans_stay_verbatim() {
    let source="<?php\nif ($ready) {\n$s = \"literal\n  preserve\";\n$v = <<<TEXT\n  heredoc\nTEXT;\n// @formatter:off\n$untouched=  [1,2];\n// @formatter:on\nwork();\n}\n";
    let output = stable(source, &style(true, true));
    for exact in [
        "\"literal\n  preserve\"",
        "<<<TEXT\n  heredoc\nTEXT;",
        "// @formatter:off\n$untouched=  [1,2];\n// @formatter:on",
    ] {
        assert!(output.contains(exact), "{output}");
    }
    assert!(output.contains("\n        work();\n"), "{output}");
}
#[test]
fn crlf_and_smart_tabs_include_tag_indent_as_structural_indentation() {
    let mut style = style(true, false);
    assert!(style.set("USE_TAB_CHARACTER", "true"));
    assert!(style.set("SMART_TABS", "true"));
    assert!(style.set("TAB_SIZE", "4"));
    let source = "<?php\r\nif ($ready) {\r\nwork();\r\n}\r\n";
    let output = stable(source, &style);
    assert!(
        output.contains("\r\n\tif ($ready) {\r\n\t\twork();\r\n\t}\r\n"),
        "{output:?}"
    );
    assert!(!output.replace("\r\n", "").contains('\n'));
}
#[test]
fn partial_comments_and_selected_php_islands_preserve_unselected_host_bytes() {
    let source = "<?php\nif ($ready) {\n/* first\n * second\n */\nwork();\n}\n";
    let at = source.find("second").unwrap();
    let range = TextRange::new(TextSize::new(at as u32), TextSize::new((at + 6) as u32));
    assert_eq!(
        format_php_range(source, &style(true, false), range).unwrap(),
        source
    );
    let islands = "<?php\n$a=1;\n?>\n<div> raw   HTML </div>\n  <?php\n$b=2;\n  ?>\n";
    let selection = |text: &str| {
        let start = text.find("$b").unwrap();
        let end = start + text[start..].find(';').unwrap() + 1;
        TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32))
    };
    let output = format_php_range(islands, &style(true, false), selection(islands)).unwrap();
    assert!(
        output.starts_with("<?php\n$a=1;\n?>\n<div> raw   HTML </div>\n  <?php\n"),
        "{output}"
    );
    assert!(output.contains("\n      $b = 2;\n  ?>"), "{output}");
    assert_eq!(
        format_php_range(&output, &style(true, false), selection(&output)).unwrap(),
        output
    );
}
