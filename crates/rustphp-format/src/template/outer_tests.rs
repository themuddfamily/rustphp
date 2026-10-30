use super::*;
fn run(
    source: &str,
    outer: &str,
    reindent: bool,
    language: Language,
    custom: &[rustphp_syntax::blade::CustomDirective],
) -> String {
    let style = TemplateStyle {
        reindent_outer: reindent,
        outer_indent: 2,
        ..Default::default()
    };
    let php = PhpStyle::preset("PSR-12").unwrap();
    let options = Options {
        language,
        style: &style,
        php: &php,
        outer_language: outer,
        range: None,
        php_directives: &[],
        custom_directives: custom,
    };
    let once = format(source, &options).unwrap();
    assert_eq!(
        format(&once, &options).unwrap(),
        once,
        "not stable for {outer}: {once}"
    );
    once
}
#[test]
fn json_holes_are_atomic_values_or_string_parts_and_keys_are_retained() {
    let source = r#"{"value":{{value}},"text":"a {{name}} b","duplicate":1,"duplicate":2}"#;
    let out = run(source, "json", false, Language::Twig, &[]);
    assert!(out.contains("\n  \"value\": {{ value }}"), "{out}");
    assert_eq!(out.matches("\"duplicate\"").count(), 2);
    assert!(out.contains("\"a {{ name }} b\""));
    let before = source.replace("{{value}}", "1").replace("{{name}}", "x");
    let after = out.replace("{{ value }}", "1").replace("{{ name }}", "x");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&before).unwrap(),
        serde_json::from_str::<serde_json::Value>(&after).unwrap()
    );
}
#[test]
fn javascript_has_real_body_layout_and_preserves_asi_strings_comments_and_holes() {
    let source = "function f(){\nreturn\n{{value}};const n=1e-3;const ratio=n/2;\nconst s=`literal ${call(`nested`)}`; // keep\n}\n";
    let out = run(source, "javascript", true, Language::Twig, &[]);
    assert!(out.contains("\n  return\n  {{ value }};"), "{out}");
    assert!(out.contains("1e-3"));
    assert!(out.contains("n / 2"));
    assert!(out.contains("`literal ${call(`nested`)}`"));
    assert!(out.contains("// keep"));
    assert!(out.contains("\n  const"));
    let regex = "const pattern=/a[ ]b/g; const value={{value}};";
    let out = run(regex, "javascript", true, Language::Twig, &[]);
    assert!(out.contains("const pattern=/a[ ]b/g; const value="));
}
#[test]
fn css_formats_declarations_but_preserves_selector_and_raw_value_semantics() {
    let source = ".a .b:hover{color:{{color}};background:url(data:image/png;base64,abc);--raw:  a  + b ;padding:0  1px;}";
    let out = run(source, "css", true, Language::Twig, &[]);
    assert!(out.starts_with(".a .b:hover {\n"), "{out}");
    assert!(out.contains("\n  color: {{ color }};"));
    assert!(out.contains("url(data:image/png;base64,abc)"));
    assert!(out.contains("--raw:  a  + b ;"));
    assert!(out.contains("\n  padding:"));
}
#[test]
fn sql_markdown_and_plain_have_explicit_outer_policies() {
    let sql = run(
        "select a,b from items where id={{id}}",
        "sql",
        true,
        Language::Twig,
        &[],
    );
    assert!(sql.contains("\nfrom ") || sql.contains("\nFROM "), "{sql}");
    assert!(sql.contains("{{ id }}"));
    let source = "paragraph  with  spaces  \n\n|a|b|\n|---|---|\n|{{value}}| text |\n\n```text\n|raw|code|\n```\n    |indented|code|\n";
    let md = run(source, "markdown", true, Language::Twig, &[]);
    assert!(md.contains("| a | b |"), "{md}");
    assert!(md.contains("paragraph  with  spaces  \n"));
    assert!(md.contains("```text\n|raw|code|\n```"));
    assert!(md.contains("    |indented|code|"));
    assert_eq!(
        run(
            "plain  text\n\t {{name}}",
            "plaintext",
            true,
            Language::Twig,
            &[]
        ),
        "plain  text\n\t {{ name }}"
    );
}
#[test]
fn markup_body_layout_is_opt_in_and_handles_standard_and_custom_blocks() {
    let source =
        "<div>\n{% if ready %}\n<span>\nHello\n</span>\n{% else %}\nOther\n{% endif %}\n</div>\n";
    let preserve = run(source, "html", false, Language::Twig, &[]);
    assert!(preserve.contains("\nHello\n"));
    let out = run(source, "html", true, Language::Twig, &[]);
    assert!(out.contains("\n  {% if ready %}\n    <span>\n      Hello\n    </span>\n  {% else %}\n    Other\n  {% endif %}"),"{out}");
    let custom = vec![rustphp_syntax::blade::CustomDirective {
        name: "feature".into(),
        end: Some("endfeature".into()),
        branch: Some("otherwise".into()),
        php_arguments: false,
        conditional: true,
    }];
    let out = run(
        "<section>\n@feature\nContent\n@otherwise\nOther\n@endfeature\n</section>\n",
        "html",
        true,
        Language::Blade,
        &custom,
    );
    assert!(
        out.contains("\n  @feature\n    Content\n  @otherwise\n    Other\n  @endfeature"),
        "{out}"
    );
    let xml = run(
        "<Root>\n<Item />\n</Root>\n",
        "xml",
        true,
        Language::Twig,
        &[],
    );
    assert!(xml.contains("\n  <Item />\n"));
}
#[test]
fn raw_trim_markers_comments_and_range_boundaries_keep_bytes() {
    let source = "<div>\n<pre>\n raw   text\n</pre>\n{% verbatim %}\n<broken\n{% endverbatim %}\n{{-value-}}\n<section>\ntext\n</section>\n</div>\n";
    let out = run(source, "html", true, Language::Twig, &[]);
    assert!(out.contains("<pre>\n raw   text\n</pre>"));
    assert!(out.contains("{% verbatim %}\n<broken\n{% endverbatim %}"));
    assert!(out.contains("\n{{- value -}}\n<section>\n"), "{out}");
    let source = "<div>\n<span>text</span>\n</div>\n";
    let style = TemplateStyle {
        reindent_outer: true,
        ..Default::default()
    };
    let php = PhpStyle::preset("PSR-12").unwrap();
    let range = TextRange::new(TextSize::from(6), TextSize::from(6));
    let options = Options {
        language: Language::Twig,
        style: &style,
        php: &php,
        outer_language: "html",
        range: Some(range),
        php_directives: &[],
        custom_directives: &[],
    };
    let out = format(source, &options).unwrap();
    assert!(out.contains("\n  <span>text</span>\n"));
    assert!(out.ends_with("</div>\n"));
    let protected = "<div>\n<!-- @formatter:off -->\n<div   x = '1'> raw </div>\n<!-- @formatter:on -->\n</div>";
    assert!(
        run(protected, "html", true, Language::Twig, &[]).contains("<div   x = '1'> raw </div>")
    );
}
#[test]
fn code_outer_preserves_crlf_and_whitespace_control_neighbors() {
    let source = "function f(){\r\nconst n=1;\r\nreturn {{value}};\r\n}\r\n";
    let out = run(source, "javascript", true, Language::Twig, &[]);
    assert!(out.contains("\r\n  const n = 1;\r\n"), "{out}");
    assert!(!out.replace("\r\n", "").contains('\n'));
    let source = "const n=1;   {{-value-}}   const m=2;";
    let out = run(source, "javascript", true, Language::Twig, &[]);
    assert_eq!(out, "const n=1;   {{- value -}}   const m=2;");
}
