use super::*;
use crate::php::{format_php, format_php_range};

fn style(tabs: bool, smart: bool, blanks: bool) -> PhpStyle {
    let mut style = PhpStyle::preset("PSR-12").unwrap();
    for (key, value) in [
        ("USE_TAB_CHARACTER", tabs),
        ("SMART_TABS", smart),
        ("KEEP_INDENTS_ON_EMPTY_LINES", blanks),
        ("ALIGN_MULTILINE_PARAMETERS_IN_CALLS", true),
        ("ALIGN_MULTILINE_CHAINED_METHODS", true),
    ] {
        assert!(style.set(key, if value { "true" } else { "false" }));
    }
    style
}
fn stable(source: &str, style: &PhpStyle) -> String {
    let once = format_php(source, style).unwrap();
    assert_eq!(
        format_php(&once, style).unwrap(),
        once,
        "not idempotent: {once:?}"
    );
    once
}
fn column(text: &str, tab: usize) -> usize {
    text.chars().fold(0, |column, ch| {
        if ch == '\t' {
            column + tab - column % tab
        } else {
            column + 1
        }
    })
}

#[test]
fn smart_tabs_separate_structural_indentation_from_alignment_spaces() {
    let source = include_str!("fixtures/smart_tabs.php");
    let smart = stable(source, &style(true, true, false));
    let legacy = stable(source, &style(true, false, false));
    let spaces = stable(source, &style(false, true, false));
    for (smart, spaces) in smart.lines().zip(spaces.lines()) {
        assert_eq!(smart.trim_start(), spaces.trim_start());
        let smart_prefix = &smart[..smart.len() - smart.trim_start().len()];
        let space_prefix = &spaces[..spaces.len() - spaces.trim_start().len()];
        assert_eq!(column(smart_prefix, 4), column(space_prefix, 4));
    }
    let argument = smart.lines().find(|line| line.contains("$second")).unwrap();
    assert!(
        argument.starts_with('\t') && argument.chars().filter(|&ch| ch == '\t').count() == 1,
        "{smart:?}"
    );
    assert!(
        argument.trim_start_matches('\t').starts_with(' '),
        "{argument:?}"
    );
    let legacy_argument = legacy
        .lines()
        .find(|line| line.contains("$second"))
        .unwrap();
    assert!(
        legacy_argument.chars().filter(|&ch| ch == '\t').count() > 1,
        "{legacy:?}"
    );
}

#[test]
fn tab_stops_advance_from_existing_visual_columns() {
    let configured = style(true, true, false);
    let source = "<?php\n$x = 'a\tb';\n";
    let root = rustphp_syntax::php::parse(source).syntax_node();
    let layout = Layout::new(&root, source, &configured, None);
    assert_eq!(layout.column_after(3, "\t"), 4);
    assert_eq!(layout.column_after(5, " \t x"), 10);
    assert_eq!(layout.width("  \t "), 5);
    assert_eq!(layout.column_after(7, "x\r\n \tx"), 5);
    let out = stable(source, &configured);
    assert!(out.contains("'a\tb'"));
}

#[test]
fn empty_line_indentation_obeys_setting_and_existing_blank_caps() {
    let source = "<?php\nfunction f() {\nif ($ready) {\nrun();\n\n\n\n}\n}\n";
    let mut configured = style(true, true, true);
    assert!(configured.set("KEEP_BLANK_LINES_IN_CODE", "1"));
    assert!(configured.set("KEEP_BLANK_LINES_BEFORE_RBRACE", "1"));
    let kept = stable(source, &configured);
    assert!(kept.contains("run();\n\t\t\n\t}"), "{kept:?}");
    assert!(!kept.contains("\n\t\t\n\t\t\n"), "{kept:?}");
    let stripped = stable(source, &style(true, true, false));
    assert!(
        !stripped
            .lines()
            .any(|line| !line.is_empty() && line.trim().is_empty()),
        "{stripped:?}"
    );
    let spaces = stable(source, &style(false, true, true));
    assert!(spaces.contains("run();\n        \n"), "{spaces:?}");
}

#[test]
fn defaults_crlf_ranges_and_formatter_off_preserve_their_contract() {
    let source = include_str!("fixtures/smart_tabs.php");
    let defaults = PhpStyle::preset("PSR-12").unwrap();
    assert!(!defaults.flag("SMART_TABS") && !defaults.flag("KEEP_INDENTS_ON_EMPTY_LINES"));
    let mut explicit = defaults.clone();
    assert!(explicit.set("SMART_TABS", "false"));
    assert!(explicit.set("KEEP_INDENTS_ON_EMPTY_LINES", "false"));
    assert_eq!(stable(source, &defaults), stable(source, &explicit));
    let configured = style(true, true, true);
    let crlf = stable(&source.replace('\n', "\r\n"), &configured);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
    let protected = "<?php\n// @formatter:off\nfunction f() {\n \t\n}\n// @formatter:on\n";
    assert!(stable(protected, &configured).contains("function f() {\n \t\n}"));
    let partial = "<?php\nfunction f() {\nconsume($a,\n        $b);\n\nother();\n}\n";
    let start = partial.find("        $b").unwrap();
    let end = start + "        $b);".len();
    let out = format_php_range(
        partial,
        &configured,
        TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32)),
    )
    .unwrap();
    assert!(out.contains("\nconsume($a,"));
    assert!(out.contains("\nother();\n"));
}

#[test]
fn smart_tabs_handle_indent_sizes_smaller_than_tab_stops() {
    let mut configured = style(true, true, false);
    assert!(configured.set("INDENT_SIZE", "2"));
    assert!(configured.set("TAB_SIZE", "4"));
    let source = "<?php\nclass C {\npublic function f() {\nwork();\n}\n}\n";
    let out = stable(source, &configured);
    assert!(out.contains("\n  public function f"), "{out:?}");
    assert!(out.contains("\n\twork();"), "{out:?}");
}

#[test]
fn file_ending_at_open_tag_formats_to_one_stable_line_break() {
    // Found by the qa/fuzz `php` target: "<?php" became "<?php\n", which then became "<?php\n\n".
    let defaults = PhpStyle::default();
    for source in ["<?php", "<?php\n", "<?php\n\n"] {
        let once = format_php(source, &defaults).unwrap();
        assert_eq!(once, "<?php\n", "{source:?}");
        assert_eq!(format_php(&once, &defaults).unwrap(), once, "{source:?}");
    }
}

#[test]
fn fingerprint_ignores_the_modifier_order_conversion() {
    // Found by the qa/fuzz `php` target: `static public` is rewritten as
    // `public static`, which the public structural fingerprint must accept.
    let source = "<?php\nclass A {\n    static public function values(?int $count): array\n    {\n        return [];\n    }\n}\n";
    let formatted = format_php(source, &PhpStyle::default()).unwrap();
    assert!(formatted.contains("public static function"), "{formatted}");
    let before = rustphp_syntax::php::parse(source);
    let after = rustphp_syntax::php::parse(&formatted);
    assert_eq!(
        crate::php::fingerprint(&before.syntax_node()),
        crate::php::fingerprint(&after.syntax_node())
    );
}

#[test]
fn doc_layout_whitespace_is_normalized_but_verified() {
    // Found by the qa/fuzz `php` target: tab runs in a one-line PHPDoc become one space.
    let source = "<?php\nclass Account {\n    /** @return array\t\t\tthe values */\n}\n";
    let formatted = format_php(source, &PhpStyle::default()).unwrap();
    let before = rustphp_syntax::php::parse(source);
    let after = rustphp_syntax::php::parse(&formatted);
    assert_eq!(
        crate::php::fingerprint_normalizing_docs(&before.syntax_node()),
        crate::php::fingerprint_normalizing_docs(&after.syntax_node())
    );
    assert_eq!(
        format_php(&formatted, &PhpStyle::default()).unwrap(),
        formatted
    );
}

#[test]
fn crlf_file_with_leading_inline_html_keeps_its_line_breaks() {
    // Found by the qa/fuzz `php` target: the kept trailing "\r\n" became "\r\r\n".
    let defaults = PhpStyle::default();
    for source in [
        "x<?php\nfunction f() {\r\n}\r\n",
        "<p>\r\n<?php\necho 1;\r\n",
    ] {
        let once = format_php(source, &defaults).unwrap();
        assert!(!once.contains("\r\r"), "{once:?}");
        assert_eq!(format_php(&once, &defaults).unwrap(), once, "{source:?}");
    }
}
