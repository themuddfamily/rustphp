//! Native PHP template frontends remain independent of Python-template engines.
#[test]
fn native_php_template_lexers_keep_template_tokens_without_python() {
    use rustphp_syntax::{blade, smarty, twig};
    assert!(twig::tokenize("{{ value|escape }}")
        .iter()
        .any(|token| token.kind == twig::TwigKind::Filter));
    assert!(blade::tokenize("@if($ready){{ $value }}@endif")
        .iter()
        .any(|token| token.kind == blade::BladeKind::Directive));
    assert!(!smarty::tokenize("{if $ready}{$value}{/if}", &smarty::Options::default()).is_empty());
}
#[cfg(feature = "python")]
#[test]
fn enabled_python_template_grammars_validate_real_expressions_and_statements() {
    use rustphp_syntax::template::{parse, Dialect};
    assert!(!parse("{% for broken %}{{ value + }}", Dialect::Jinja)
        .diagnostics
        .is_empty());
    assert!(parse(
        "{% for value in values %}{{ value }}{% endfor %}",
        Dialect::Jinja
    )
    .diagnostics
    .is_empty());
}
