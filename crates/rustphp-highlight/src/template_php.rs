//! Blade and Twig highlighters on the native lexers of `rustphp-syntax`
//! (TextMate grammars remain the fallback for other template engines). The
//! template text is highlighted as HTML with the template constructs
//! blanked out (so `href="{{ $url }}"` stays an attribute string); Blade's
//! PHP (echoes, directive arguments, `@php` blocks) gets the PHP
//! highlighter, Twig expressions their own attributes.

use rustphp_syntax::blade::{self, BladeKind};
use rustphp_syntax::smarty::{self, Kind as SmartyKind};
use rustphp_syntax::twig::{self, TwigKind};

use crate::common::{finish, span};
use crate::{highlight_html, highlight_php, HighlightTag as T, Span};

/// HTML spans of `src` with the `holes` blanked (same length, newlines
/// kept), minus spans touching a hole.
fn html_around(src: &str, holes: &[std::ops::Range<usize>]) -> Vec<Span> {
    let mut masked = src.as_bytes().to_vec();
    for h in holes {
        for b in &mut masked[h.clone()] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    // Only ASCII bytes were replaced inside the holes, which start and end
    // on char boundaries; replacing multi-byte characters by spaces keeps
    // the text valid UTF-8.
    let masked = String::from_utf8(masked).unwrap_or_else(|_| " ".repeat(src.len()));
    // Spans crossing a hole (an attribute string around `{{ $url }}`) keep
    // their parts outside it.
    let mut out = Vec::new();
    for s in highlight_html(&masked) {
        let (start, b) = (usize::from(s.range.start()), usize::from(s.range.end()));
        let mut a = start;
        for h in holes.iter().filter(|h| h.start < b && start < h.end) {
            out.extend(span(a, h.start.max(a), s.tag));
            a = h.end.max(a);
        }
        out.extend(span(a, b.max(a), s.tag));
    }
    out
}

/// PHP spans for `code` at `offset` (an expression or statements without
/// `<?php`).
fn php_fragment(out: &mut Vec<Span>, src: &str, range: std::ops::Range<usize>, tagged: bool) {
    let code = &src[range.clone()];
    let (text, shift) = if tagged {
        (code.to_string(), 0usize)
    } else {
        (format!("<?php {code}"), 6usize)
    };
    for s in highlight_php(&text) {
        let (a, b) = (usize::from(s.range.start()), usize::from(s.range.end()));
        if a < shift {
            continue;
        }
        if let Some(sp) = span(range.start + a - shift, range.start + b - shift, s.tag) {
            out.push(sp);
        }
    }
}

/// Highlights a Blade template.
pub fn highlight_blade(src: &str) -> Vec<Span> {
    highlight_blade_with(src, &[])
}
pub fn highlight_blade_with(src: &str, custom: &[blade::CustomDirective]) -> Vec<Span> {
    let tokens = blade::tokenize_with(src, custom);
    let holes: Vec<_> = tokens
        .iter()
        .filter(|t| t.kind != BladeKind::Text)
        .map(|t| t.range.clone())
        .collect();
    let mut out = html_around(src, &holes);
    for (index, t) in tokens.iter().enumerate() {
        let r = t.range.clone();
        match t.kind {
            BladeKind::Text => {}
            BladeKind::EchoOpen | BladeKind::EchoClose => {
                out.extend(span(r.start, r.end, T::BladeEchoBraces))
            }
            BladeKind::Comment => out.extend(span(r.start, r.end, T::BladeComment)),
            BladeKind::Directive => out.extend(span(r.start, r.end, T::BladeDirective)),
            BladeKind::Escaped => {}
            BladeKind::DirectiveArgs => {
                let directive = tokens[..index]
                    .iter()
                    .rev()
                    .find(|token| token.kind == BladeKind::Directive)
                    .map(|token| &src[token.range.start + 1..token.range.end]);
                if directive.is_some_and(|name| {
                    custom.iter().any(|directive| {
                        (directive.name == name || directive.branch.as_deref() == Some(name))
                            && !directive.php_arguments
                    })
                }) {
                    out.extend(span(r.start, r.end, T::BladeDirective));
                    continue;
                }
                out.extend(span(r.start, r.start + 1, T::PhpParentheses));
                let inner_end = if src[r.clone()].ends_with(')') {
                    r.end - 1
                } else {
                    r.end
                };
                php_fragment(&mut out, src, r.start + 1..inner_end, false);
                if inner_end < r.end {
                    out.extend(span(inner_end, r.end, T::PhpParentheses));
                }
            }
            BladeKind::Php => {
                let tagged = src[r.clone()].starts_with("<?");
                php_fragment(&mut out, src, r, tagged);
            }
        }
    }
    finish(src, out)
}

/// Highlights a Twig template.
pub fn highlight_twig(src: &str) -> Vec<Span> {
    let tokens = twig::tokenize(src);
    let holes: Vec<_> = tokens
        .iter()
        .filter(|t| t.kind != TwigKind::Text)
        .map(|t| t.range.clone())
        .collect();
    let mut out = html_around(src, &holes);
    for t in &tokens {
        let tag = match t.kind {
            TwigKind::Text | TwigKind::Whitespace | TwigKind::Verbatim => None,
            TwigKind::Punctuation
                if matches!(&src[t.range.clone()], "(" | ")" | "[" | "]" | "{" | "}") =>
            {
                Some(T::TwigBrackets)
            }
            TwigKind::Punctuation => None,
            TwigKind::TagOpen | TwigKind::TagClose => Some(T::TwigTagBraces),
            TwigKind::VarOpen | TwigKind::VarClose => Some(T::TwigVarBraces),
            TwigKind::Comment => Some(T::TwigComment),
            TwigKind::TagName => Some(T::TwigTagName),
            TwigKind::Keyword => Some(T::TwigKeyword),
            TwigKind::Name => Some(T::TwigVariable),
            TwigKind::Property => Some(T::TwigProperty),
            TwigKind::Filter => Some(T::TwigFilter),
            TwigKind::Function => Some(T::TwigFunction),
            TwigKind::Test => Some(T::TwigTest),
            TwigKind::String => Some(T::TwigString),
            TwigKind::Number => Some(T::TwigNumber),
            TwigKind::Operator
                if src[t.range.clone()]
                    .bytes()
                    .any(|b| b.is_ascii_control() && !b.is_ascii_whitespace()) =>
            {
                Some(T::TwigBadCharacter)
            }
            TwigKind::Operator => Some(T::TwigOperator),
        };
        if let Some(tag) = tag {
            out.extend(span(t.range.start, t.range.end, tag));
        }
    }
    // Verbatim text is template output: HTML.
    finish(src, out)
}

/// Highlights a Smarty (`.tpl`, with `opts` delimiters) or Latte template
/// (Twig's color-scheme attributes).
pub fn highlight_smarty(src: &str, opts: &smarty::Options) -> Vec<Span> {
    let tokens = smarty::tokenize(src, opts);
    let holes: Vec<_> = tokens
        .iter()
        .filter(|t| t.kind != SmartyKind::Text)
        .map(|t| t.range.clone())
        .collect();
    let mut out = html_around(src, &holes);
    for t in &tokens {
        let tag = match t.kind {
            SmartyKind::Text | SmartyKind::Whitespace | SmartyKind::Literal => None,
            SmartyKind::Punctuation => None,
            SmartyKind::Open | SmartyKind::Close => Some(T::TwigTagBraces),
            SmartyKind::Comment => Some(T::TwigComment),
            SmartyKind::TagName | SmartyKind::NAttribute => Some(T::TwigTagName),
            SmartyKind::Variable => Some(T::TwigVariable),
            SmartyKind::Property => Some(T::TwigProperty),
            SmartyKind::Modifier => Some(T::TwigFilter),
            SmartyKind::Name => Some(T::TwigFunction),
            SmartyKind::String => Some(T::TwigString),
            SmartyKind::Number => Some(T::TwigNumber),
            SmartyKind::Operator => Some(T::TwigOperator),
        };
        if let Some(tag) = tag {
            out.extend(span(t.range.start, t.range.end, tag));
        }
    }
    finish(src, out)
}

/// Highlights a Latte template.
pub fn highlight_latte(src: &str) -> Vec<Span> {
    highlight_smarty(src, &smarty::Options::latte())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::testing::{check_all, has, tagged};

    const BLADE: &str = "@extends('layouts.app')\n@section('content')\n  <a href=\"{{ $url }}\">{!! $user->name !!}</a> {{-- note --}}\n  @if (count($items) > 0)\n  @endif\n  @php $x = 1; @endphp\n@endsection\n";
    const TWIG: &str = "{% extends \"base.html.twig\" %}\n{% block body %}\n  <h1 class=\"{{ cls }}\">{{ page.title|upper }}</h1>\n  {# note #}\n  {% for u in users if u is defined %}{{ u.name ~ 1 }}{% endfor %}\n{% endblock %}\n";

    #[test]
    fn highlights_blade() {
        let spans = highlight_blade(BLADE);
        let t = tagged(BLADE, &spans);
        assert!(has(&t, "@extends", T::BladeDirective));
        assert!(has(&t, "@endsection", T::BladeDirective));
        assert!(has(&t, "{{", T::BladeEchoBraces));
        assert!(has(&t, "!!}", T::BladeEchoBraces));
        assert!(has(&t, "{{-- note --}}", T::BladeComment));
        assert!(has(&t, "'layouts.app'", T::PhpString));
        assert!(has(&t, "$url", T::PhpVar));
        assert!(has(&t, "$x", T::PhpVar));
        assert!(has(&t, "<a", T::Tag));
        assert!(has(&t, "href", T::Parameter));
        assert!(has(&t, "\"", T::String));
        check_all(highlight_blade, BLADE);
    }

    #[test]
    fn highlights_twig() {
        let spans = highlight_twig(TWIG);
        let t = tagged(TWIG, &spans);
        assert!(has(&t, "{%", T::TwigTagBraces));
        assert!(has(&t, "{{", T::TwigVarBraces));
        assert!(has(&t, "extends", T::TwigTagName));
        assert!(has(&t, "\"base.html.twig\"", T::TwigString));
        assert!(has(&t, "page", T::TwigVariable));
        assert!(has(&t, "title", T::TwigProperty));
        assert!(has(&t, "upper", T::TwigFilter));
        assert!(has(&t, "defined", T::TwigTest));
        assert!(has(&t, "in", T::TwigKeyword));
        assert!(has(&t, "~", T::TwigOperator));
        assert!(has(&t, "1", T::TwigNumber));
        assert!(has(&t, "{# note #}", T::TwigComment));
        assert!(has(&t, "<h1", T::Tag));
        check_all(highlight_twig, TWIG);
    }

    #[test]
    fn highlights_smarty_and_latte() {
        let src = "<a href=\"{$url}\">{$user.name|upper}</a>{* c *}{if $x}{/if}";
        let spans = highlight_smarty(src, &smarty::Options::default());
        let t = tagged(src, &spans);
        assert!(has(&t, "$url", T::TwigVariable));
        assert!(has(&t, "upper", T::TwigFilter));
        assert!(has(&t, "{* c *}", T::TwigComment));
        assert!(has(&t, "if", T::TwigTagName));
        assert!(has(&t, "<a", T::Tag));
        check_all(|s| highlight_smarty(s, &smarty::Options::default()), src);
        let latte = "<ul n:if=\"$items\">{foreach $items as $i}{$i|upper}{/foreach}</ul>";
        let t = tagged(latte, &highlight_latte(latte));
        assert!(has(&t, "n:if", T::TwigTagName));
        assert!(has(&t, "foreach", T::TwigTagName));
        check_all(highlight_latte, latte);
    }
}

#[cfg(test)]
mod configured_tests {
    use super::*;
    #[test]
    fn literal_custom_payload_is_never_highlighted_as_php() {
        let src = "@literal($not_php) @approved {{ $real }} @done";
        let custom = vec![
            blade::CustomDirective {
                name: "literal".into(),
                php_arguments: false,
                ..Default::default()
            },
            blade::CustomDirective {
                name: "approved".into(),
                end: Some("done".into()),
                ..Default::default()
            },
        ];
        let spans = highlight_blade_with(src, &custom);
        let at = src.find("$not_php").unwrap();
        assert!(!spans.iter().any(|s| s.tag == T::PhpVar
            && usize::from(s.range.start()) <= at
            && at < usize::from(s.range.end())));
    }
}

#[cfg(test)]
mod canonical_category_tests {
    use super::*;
    #[test]
    fn twig_collection_brackets_use_canonical_distinct_key_without_losing_semantic_controls() {
        let source = "{{ [1, {'name': user.name}]|first }}";
        let spans = highlight_twig(source);
        assert!(spans
            .iter()
            .any(|span| span.tag == T::TwigBrackets && &source[span.range] == "["));
        assert!(spans
            .iter()
            .any(|span| span.tag == T::TwigVariable && &source[span.range] == "user"));
        assert!(spans
            .iter()
            .any(|span| span.tag == T::TwigProperty && &source[span.range] == "name"));
        let mut scheme = crate::ColorScheme::darcula();
        scheme.set_php_attribute_style("TWIG_IDENTIFIER", crate::TextStyle::fg(0xabcdef));
        assert_eq!(
            scheme.style(T::TwigVariable).fg,
            Some(crate::Rgb::hex(0xabcdef))
        );
        scheme.set_php_attribute_style("TWIG_VARIABLE", crate::TextStyle::fg(0x123456));
        assert_eq!(
            scheme.style(T::TwigVariable).fg,
            Some(crate::Rgb::hex(0x123456))
        );
    }
}
