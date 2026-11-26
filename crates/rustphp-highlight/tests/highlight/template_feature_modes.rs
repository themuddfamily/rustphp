use rustphp_highlight::{self as highlight, HighlightTag};
#[cfg(not(feature = "python"))]
#[test]
fn disabled_template_api_preserves_selected_host_data_without_python_overlays() {
    let source = "<b>{{ broken + }}</b>{% for bad %}${python_expression}";
    assert_eq!(
        highlight::highlight_jinja(source),
        highlight::highlight_html(source)
    );
    for engine in ["Django", "Jinja2", "Mako", "Chameleon"] {
        assert_eq!(
            highlight::template_engines::highlight(source, "j2", engine, "HTML"),
            highlight::highlight_html(source)
        );
        assert!(
            highlight::template_engines::highlight(source, "j2", engine, "Plain text").is_empty()
        );
        let css = ".item {color: red;}";
        assert_eq!(
            highlight::template_engines::highlight(css, "mako", engine, "CSS"),
            highlight::highlight_css(css)
        );
        let javascript = "const value = '${item}';";
        assert_eq!(
            highlight::template_engines::highlight(javascript, "pt", engine, "JavaScript"),
            highlight::highlight_javascript(javascript)
        );
    }
}
#[test]
fn php_template_and_neutral_data_highlighters_keep_their_own_roles() {
    let twig = "{{ value|escape }}";
    assert!(highlight::highlight_twig(twig)
        .iter()
        .any(|span| span.tag == HighlightTag::TwigFilter));
    assert!(!highlight::highlight_blade("@if($ready){{ $value }}@endif").is_empty());
    assert!(!highlight::highlight_smarty(
        "{if $ready}{$value}{/if}",
        &rustphp_syntax::smarty::Options::default()
    )
    .is_empty());
    assert!(!highlight::highlight_json("{\"name\":true}").is_empty());
}
#[cfg(feature = "python")]
#[test]
fn enabled_jinja_highlighting_keeps_template_keywords() {
    let source = "{% if ready %}{{ value|default('x') }}{% endif %}";
    assert!(highlight::highlight_jinja(source)
        .iter()
        .any(|span| span.tag == HighlightTag::Keyword
            && &source[usize::from(span.range.start())..usize::from(span.range.end())] == "if"));
}
