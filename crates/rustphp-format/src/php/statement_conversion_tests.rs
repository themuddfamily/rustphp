use super::*;

fn style(mode: &str) -> PhpStyle {
    let mut style = PhpStyle::preset("PSR-12").unwrap();
    for key in [
        "IF_BRACE_FORCE",
        "FOR_BRACE_FORCE",
        "WHILE_BRACE_FORCE",
        "DOWHILE_BRACE_FORCE",
    ] {
        assert!(style.set(key, mode));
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
fn all_brace_controls_apply_and_default_always_is_real() {
    let source = include_str!("fixtures/control_braces.php");
    let defaults = PhpStyle::preset("PSR-12").unwrap();
    for key in [
        "IF_BRACE_FORCE",
        "FOR_BRACE_FORCE",
        "WHILE_BRACE_FORCE",
        "DOWHILE_BRACE_FORCE",
    ] {
        assert_eq!(defaults.choice(key), "always");
    }
    let out = stable(source, &defaults);
    assert!(out.contains("if ($a) {\n    if ($b) {"), "{out}");
    for header in [
        "for ($i = 0; $i < 2; $i++) {",
        "foreach ($values as $value) {",
        "while (ready()) {",
        "do {",
    ] {
        assert!(out.contains(header), "{header}: {out}");
    }
    let never = stable(
        "<?php\nif ($a) work();\nwhile ($b) work();\n",
        &style("never"),
    );
    assert!(!never.contains('{'), "{never}");
    // Never means do not force new braces; existing blocks are not removed.
    assert!(stable("<?php if ($a) { work(); }", &style("never")).contains("if ($a) {"));
}

#[test]
fn multiline_mode_and_each_independent_control_option_are_honored() {
    let out = stable(
        "<?php\nif ($a) first();\nif ($b)\nsecond();\n",
        &style("if_multiline"),
    );
    assert!(out.contains("if ($a) first();"), "{out}");
    assert!(out.contains("if ($b) {"), "{out}");
    for (key, source, header) in [
        ("IF_BRACE_FORCE", "<?php if ($a) work();", "if ($a) {"),
        ("FOR_BRACE_FORCE", "<?php for (;;) work();", "for (;;)"),
        (
            "FOR_BRACE_FORCE",
            "<?php foreach ($a as $b) work();",
            "foreach ($a as $b) {",
        ),
        (
            "WHILE_BRACE_FORCE",
            "<?php while ($a) work();",
            "while ($a) {",
        ),
        (
            "DOWHILE_BRACE_FORCE",
            "<?php do work(); while ($a);",
            "do {",
        ),
    ] {
        let mut configured = style("never");
        assert!(configured.set(key, "always"));
        let out = stable(source, &configured);
        assert!(out.contains(header) && out.contains('{'), "{out}");
    }
}

#[test]
fn modifier_order_is_configurable_and_preserves_other_modifier_bytes() {
    let source = "<?php class C { final public static function a() {} static protected function b() {} private static $value = 1; }";
    let mut before = style("never");
    assert!(before.set("STATIC_BEFORE_VISIBILITY", "true"));
    let out = stable(source, &before);
    assert!(out.contains("final static public function a"), "{out}");
    assert!(out.contains("static protected function b"));
    assert!(out.contains("static private $value"));
    let out = stable(&out, &style("never"));
    assert!(out.contains("final public static function a"));
    assert!(out.contains("protected static function b"));
    let comments = "<?php class C { public /* keep */ static function a() {} }";
    assert!(stable(comments, &before).contains("public /* keep */ static"));
}

#[test]
fn dangling_else_and_comment_attachments_retain_verified_control_structure() {
    let source = "<?php\nif ($a) if ($b) work(); else other(); // trailing\nif ($c) // header\n/** attached */ work();\ndo work(); // do body\nwhile ($ready);\n";
    let root = parse(source).syntax_node();
    let converted = prepare(&root, source, &style("always"), None)
        .unwrap()
        .unwrap();
    assert!(equivalent(&root, &parse(&converted).syntax_node()));
    let out = stable(source, &style("always"));
    assert!(out.contains("other(); // trailing"), "{out}");
    assert!(out.contains("work(); // do body"), "{out}");
    assert_eq!(out.matches("/** attached */").count(), 1);
    let a = parse("<?php if ($a) { if ($b) work(); } else other();").syntax_node();
    let b = parse("<?php if ($a) if ($b) work(); else other();").syntax_node();
    assert!(!equivalent(&a, &b));
}

#[test]
fn protection_selections_alternative_syntax_and_crlf_are_preserved() {
    let configured = style("always");
    let protected =
        "<?php\n// @formatter:off\nif($a)work();\n// @formatter:on\nif ($b): work(); endif;\n";
    let out = stable(protected, &configured);
    assert!(out.contains("if($a)work();"));
    assert!(out.contains("if ($b):"));
    assert!(out.contains("endif;"));
    let source = "<?php\nif ($a) work();\nif ($b) other();\n";
    let start = source.find("if ($b)").unwrap();
    let end = source.len() - 1;
    let selected = format_php_range(
        source,
        &configured,
        TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32)),
    )
    .unwrap();
    assert!(selected.contains("if ($a) work();"));
    assert!(selected.contains("if ($b) {"));
    let partial = format_php_range(
        source,
        &configured,
        TextRange::new(
            TextSize::from(start as u32),
            TextSize::from((start + 7) as u32),
        ),
    )
    .unwrap();
    assert!(!partial.contains("if ($b) {"));
    let crlf = stable(&source.replace('\n', "\r\n"), &configured);
    assert!(!crlf.replace("\r\n", "").contains('\n'));
    let mixed = stable("<p>template</p><?php if ($a) work(); ?>", &configured);
    assert!(!mixed.contains("if ($a) {"));
}

#[test]
fn empty_bodies_else_if_and_post_layout_multiline_conversion_remain_stable() {
    stable(
        "<?php while (ready()); for (;;); do; while (ready());",
        &style("always"),
    );
    let else_if = stable(
        "<?php if ($a) first(); else if ($b) second();",
        &style("always"),
    );
    assert!(else_if.contains("elseif ($b) {"), "{else_if}");
    let mut configured = style("if_multiline");
    assert!(configured.set("CALL_PARAMETERS_WRAP", "split_into_lines"));
    let out = stable("<?php if ($a) work(1, 2, 3);", &configured);
    assert!(out.contains("if ($a) {"), "{out}");
}

#[test]
fn conversion_equivalence_rejects_visibility_and_body_changes() {
    let before =
        parse("<?php class C { public static function f() {} } if ($x) work();").syntax_node();
    let changed_visibility =
        parse("<?php class C { private static function f() {} } if ($x) { work(); }").syntax_node();
    let changed_body =
        parse("<?php class C { static public function f() {} } if ($x) { different(); }")
            .syntax_node();
    assert!(!equivalent(&before, &changed_visibility));
    assert!(!equivalent(&before, &changed_body));
}
