use super::*;
fn formatted(
    source: &str,
    language: Language,
    style: &TemplateStyle,
    outer: &str,
    range: Option<TextRange>,
) -> Result<String, Error> {
    let php = PhpStyle::preset("PSR-12").unwrap();
    let options = Options {
        language,
        style,
        php: &php,
        outer_language: outer,
        range,
        php_directives: &[],
        custom_directives: &[],
    };
    let once = format(source, &options)?;
    if range.is_none() {
        assert_eq!(format(&once, &options)?, once, "not idempotent: {once}");
    }
    Ok(once)
}
#[test]
fn blade_uses_php_style_and_preserves_rendered_text_and_raw_bytes() {
    let source = include_str!("fixtures/view.blade.php");
    let out = formatted(
        source,
        Language::Blade,
        &TemplateStyle::default(),
        "html",
        None,
    )
    .unwrap();
    assert!(out.contains("class=\"{{ $type }}\""), "{out}");
    assert!(out.contains("{{ $name . '!' }}"), "{out}");
    assert!(out.contains("@if($active && $ready)"), "{out}");
    assert!(out.contains("$value = 1 + 2;"), "{out}");
    assert!(
        out.contains("\n   Hello  ") && out.contains(" !\n\tLiteral indentation stays here.\n"),
        "{out}"
    );
    assert!(out.contains("{{-- comment {{ untouched }} --}}"));
    assert!(out.contains("@verbatim\n<div  class = \"raw\">{{ raw }}</div>\n@endverbatim"));
}
#[test]
fn twig_native_spacing_preserves_whitespace_control_and_rendered_data() {
    let source = include_str!("fixtures/view.twig");
    let out = formatted(
        source,
        Language::Twig,
        &TemplateStyle::default(),
        "html",
        None,
    )
    .unwrap();
    assert!(out.contains("{% if active and ready %}"), "{out}");
    assert!(out.contains("{{ name ~ '!' }}"), "{out}");
    assert!(out.contains("{{- item.name -}}"), "{out}");
    assert!(
        out.contains("\n   Hello  ") && out.contains(" !\n\tLiteral indentation stays here.\n"),
        "{out}"
    );
    assert!(out.contains("{# comment {{ untouched }} #}"));
    assert!(
        out.contains("{% verbatim %}\n<div  class = \"raw\">{{ raw }}</div>\n{% endverbatim %}")
    );
}
#[test]
fn controls_and_literal_bytes_are_not_merged_by_compact_spacing() {
    let style = TemplateStyle {
        spaces_inside_delimiters: false,
        space_around_operators: false,
        ..Default::default()
    };
    let out = formatted(
        "{{ -number }}|{{- value -}}|{{ '  literal  ' }}",
        Language::Twig,
        &style,
        "text",
        None,
    )
    .unwrap();
    assert!(out.contains("{{ -number}}"), "{out}");
    assert!(out.contains("{{-value-}}"));
    assert!(out.contains("'  literal  '"));
    let out = formatted("{{ --$counter }}", Language::Blade, &style, "text", None).unwrap();
    assert!(out.starts_with("{{ --"), "{out}");
}
#[test]
fn wrapping_and_styles_are_real_and_language_specific() {
    let style = TemplateStyle {
        wrap_expressions: true,
        right_margin: 30,
        continuation_indent: 2,
        space_after_comma: false,
        ..Default::default()
    };
    let out = formatted(
        "{{ call('first', 'second_long_argument', 'third_long_argument') }}",
        Language::Twig,
        &style,
        "text",
        None,
    )
    .unwrap();
    assert!(out.contains(",\n  "), "{out}");
    style.spaces_inside_delimiters = false;
    let compact = formatted("{{ name }}", Language::Twig, &style, "text", None).unwrap();
    assert_eq!(compact, "{{name}}");
    style.enabled = false;
    let original = "{{name}}<div  class = 'x'> text </div>";
    assert_eq!(
        formatted(original, Language::Twig, &style, "html", None).unwrap(),
        original
    );
}
#[test]
fn non_html_outer_languages_never_fall_back_to_html_formatting() {
    let source = "{\"markup\":\"<div  class = 'x'> literal </div>\",\"value\":{{name}}}";
    let out = formatted(
        source,
        Language::Twig,
        &TemplateStyle::default(),
        "json",
        None,
    )
    .unwrap();
    assert!(out.contains("<div  class = 'x'> literal </div>"));
    assert!(out.contains("{{ name }}"));
    let dynamic = "<div {{attrs}} class = 'x'> text </div>";
    let out = formatted(
        dynamic,
        Language::Twig,
        &TemplateStyle::default(),
        "html",
        None,
    )
    .unwrap();
    assert!(out.contains("class = 'x'"));
}
#[test]
fn comments_protected_regions_ranges_crlf_and_mixed_literal_endings_are_safe() {
    let source = "<!-- {{ untouched}} -->\n<!-- @formatter:off -->\n{{untouched}}<div  class = 'x'>\n<!-- @formatter:on -->\n{{name}}";
    let out = formatted(
        source,
        Language::Twig,
        &TemplateStyle::default(),
        "html",
        None,
    )
    .unwrap();
    assert!(out.contains("<!-- {{ untouched}} -->"));
    assert!(out.contains("{{untouched}}<div  class = 'x'>"));
    assert!(out.ends_with("{{ name }}"));
    let source = "{{first}} {{second}}";
    let range = TextRange::new(TextSize::from(10), TextSize::from(source.len() as u32));
    let out = formatted(
        source,
        Language::Twig,
        &TemplateStyle::default(),
        "html",
        Some(range),
    )
    .unwrap();
    assert!(out.starts_with("{{first}} "));
    assert!(out.ends_with("{{ second }}"));
    for language in [Language::Blade, Language::Twig] {
        let source = if language == Language::Blade {
            "<p>\r\n{{ $name }}\r\n</p>"
        } else {
            "<p>\r\n{{name}}\r\n</p>"
        };
        let out = formatted(source, language, &TemplateStyle::default(), "html", None).unwrap();
        assert!(!out.replace("\r\n", "").contains('\n'));
    }
    let mixed = "<p>\r\n{{ \"literal\nline\" }}\r\n</p>";
    let out = formatted(
        mixed,
        Language::Blade,
        &TemplateStyle::default(),
        "html",
        None,
    )
    .unwrap();
    assert!(out.contains("\"literal\nline\""));
}
#[test]
fn incomplete_and_over_budget_templates_are_refused_without_other_engine() {
    for (language, source) in [
        (Language::Blade, "@if($x) {{ $x }}"),
        (Language::Blade, "{{ $x"),
        (Language::Twig, "{% if x %}{{x}}"),
        (Language::Twig, "{{name"),
    ] {
        assert!(formatted(source, language, &TemplateStyle::default(), "html", None).is_err());
    }
    assert!(
        formatted(
            &"x".repeat(128 * 1024 + 1),
            Language::Twig,
            &TemplateStyle::default(),
            "html",
            None
        )
        .is_err()
    );
}

#[test]
fn custom_php_argument_contract_is_explicit_and_unknown_payloads_stay_exact() {
    let source = "@feature( $value+1 ) @otherwiseFeature( $other+2 ) @endFeature";
    let style = TemplateStyle::default();
    let php = PhpStyle::preset("PSR-12").unwrap();
    let names = vec!["feature".into(), "otherwiseFeature".into()];
    let options = Options {
        language: Language::Blade,
        style: &style,
        php: &php,
        outer_language: "text",
        range: None,
        php_directives: &names,
        custom_directives: &[],
    };
    let once = format(source, &options).unwrap();
    assert!(once.contains("@feature($value + 1)"), "{once}");
    assert!(once.contains("@otherwiseFeature($other + 2)"));
    assert_eq!(format(&once, &options).unwrap(), once);
    let unknown = formatted(source, Language::Blade, &style, "text", None).unwrap();
    assert_eq!(unknown, source);
}
