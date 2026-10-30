use crate::php::{format_php, format_php_range};
use rustphp_core::{TextRange, TextSize};
use rustphp_settings::php_style::PhpStyle;

fn style(namespace: bool, breaks: bool) -> PhpStyle {
    let mut style = PhpStyle::preset("PSR-12").unwrap();
    assert!(style.set("NAMESPACE_INDENT", if namespace { "true" } else { "false" }));
    assert!(style.set(
        "INDENT_BREAK_FROM_CASE",
        if breaks { "true" } else { "false" }
    ));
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
fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

#[test]
fn defaults_keep_current_namespace_and_case_break_indentation() {
    let default = PhpStyle::preset("PSR-12").unwrap();
    assert!(default.flag("NAMESPACE_INDENT") && default.flag("INDENT_BREAK_FROM_CASE"));
    let source = include_str!("fixtures/structural_indent.php");
    assert_eq!(stable(source, &default), stable(source, &style(true, true)));
}

#[test]
fn named_and_global_braced_namespace_contents_follow_setting() {
    let source = "<?php\nnamespace Named {\nclass C {\npublic function f() {\nwork();\n}\n}\n}\nnamespace {\nfunction g() {\nwork();\n}\n}\n";
    let indented = stable(source, &style(true, true));
    let flat = stable(source, &style(false, true));
    assert!(indented.contains("\n    class C\n"), "{indented}");
    assert!(flat.contains("\nclass C\n"), "{flat}");
    assert!(indented.contains("\n    function g()"), "{indented}");
    assert!(flat.contains("\nfunction g()"), "{flat}");
    assert!(flat.contains("\n        work();"), "{flat}");
    // Semicolon namespaces never acquire a namespace-body indent.
    let plain = "<?php\nnamespace Named;\nclass C {}\n";
    assert_eq!(
        stable(plain, &style(true, true)),
        stable(plain, &style(false, true))
    );
}

#[test]
fn direct_case_breaks_align_with_labels_but_nested_breaks_keep_body_indent() {
    for namespace in [true, false] {
        let out = stable(
            include_str!("fixtures/structural_indent.php"),
            &style(namespace, false),
        );
        let lines: Vec<_> = out.lines().collect();
        let case = lines
            .iter()
            .find(|line| line.trim_start() == "case 1:")
            .unwrap();
        let direct = lines
            .iter()
            .position(|line| line.trim_start() == "break;")
            .unwrap();
        assert_eq!(indent(lines[direct]), indent(case), "{out}");
        let numeric = lines
            .iter()
            .find(|line| line.trim_start() == "break 2;")
            .unwrap();
        assert_eq!(indent(numeric), indent(case), "{out}");
        let nested = lines
            .iter()
            .position(|line| line.trim_start() == "while (ready()) {")
            .unwrap();
        assert_eq!(
            indent(lines[nested + 1]),
            indent(lines[nested]) + 4,
            "{out}"
        );
        // Alternative-syntax switch in the global namespace follows the flag too.
        let alternative = lines
            .iter()
            .rposition(|line| line.trim_start() == "case 1:")
            .unwrap();
        let alternative_break = lines[alternative + 1..]
            .iter()
            .find(|line| line.trim_start() == "break;")
            .unwrap();
        assert_eq!(
            indent(alternative_break),
            indent(lines[alternative]),
            "{out}"
        );
    }
}

#[test]
fn namespace_and_case_options_preserve_protection_ranges_tabs_and_crlf() {
    let source = "<?php\nnamespace Named {\n// @formatter:off\nclass Preserved {   }\n// @formatter:on\nclass C {\npublic function f($v) {\nswitch ($v) {\ncase 1:\nbreak;\n}\n}\n}\n}\n";
    let mut configured = style(false, false);
    assert!(configured.set("USE_TAB_CHARACTER", "true"));
    let out = stable(source, &configured);
    assert!(out.contains("class Preserved {   }"));
    assert!(out.contains("\n\tpublic function f"), "{out:?}");
    let crlf = stable(&source.replace('\n', "\r\n"), &configured);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
    let selected = "<?php\nnamespace Named {\n    class C {\n        public function f() {\n            work();\n        }\n    }\n}\n";
    let start = selected.find("            work").unwrap();
    let end = selected[start..].find('\n').unwrap() + start;
    let out = format_php_range(
        selected,
        &style(false, false),
        TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32)),
    )
    .unwrap();
    assert!(out.contains("    class C {\n        public function f() {"));
    assert!(out.contains("\n        work();\n"), "{out}");
}
