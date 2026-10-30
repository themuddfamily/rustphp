//! Fold regions of Blade, Twig, Smarty and Latte templates from their native lexers:
//! paired directive / tag blocks (`@foreach … @endforeach`, `{% block %} …
//! {% endblock %}`), multi-line template comments, and the HTML structure
//! of the markup (indentation, as for HTML files).

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::{blade, smarty, twig};

use super::state::Language;
use super::syntax_support::{FoldKind, FoldRegion};

fn smarty_opts(language: Language) -> smarty::Options {
    if language == Language::Latte {
        smarty::Options::latte()
    } else {
        super::state::smarty_options()
    }
}

fn ts(n: usize) -> TextSize {
    TextSize::new(n as u32)
}

/// A block from the end of its opener to the start of its closer; the
/// closer's line stays visible.
fn block(
    open: std::ops::Range<usize>,
    close: Option<std::ops::Range<usize>>,
    placeholder: &str,
    line_of: &dyn Fn(TextSize) -> usize,
) -> Option<FoldRegion> {
    let close = close?;
    let first_line = line_of(ts(open.end));
    let close_line = line_of(ts(close.start));
    (close_line > first_line + 1 || (close_line > first_line && close.start > open.end)).then(
        || FoldRegion {
            range: TextRange::new(ts(open.end), ts(close.start)),
            first_line,
            last_line: close_line.saturating_sub(1).max(first_line),
            placeholder: placeholder.into(),
            kind: FoldKind::Block,
        },
    )
}

fn comment(
    range: std::ops::Range<usize>,
    line_of: &dyn Fn(TextSize) -> usize,
) -> Option<FoldRegion> {
    let first_line = line_of(ts(range.start));
    let last_line = line_of(ts(range.end));
    (last_line > first_line).then(|| FoldRegion {
        range: TextRange::new(ts(range.start), ts(range.end)),
        first_line,
        last_line,
        placeholder: "{{-- … --}}".into(),
        kind: FoldKind::Docstring,
    })
}

/// Fold regions of a Blade or Twig template.
pub fn fold_regions(
    language: Language,
    text: &str,
    line_of: &dyn Fn(TextSize) -> usize,
) -> Vec<FoldRegion> {
    fold_regions_with_blade(language, text, line_of, &[])
}
pub fn fold_regions_with_blade(
    language: Language,
    text: &str,
    line_of: &dyn Fn(TextSize) -> usize,
    custom: &[blade::CustomDirective],
) -> Vec<FoldRegion> {
    let mut out = Vec::new();
    match language {
        Language::Blade => {
            let tokens = blade::tokenize_with(text, custom);
            let (blocks, _) = blade::blocks_with(text, &tokens, custom);
            for b in blocks {
                // The fold starts after the directive's arguments.
                let open_end = tokens
                    .iter()
                    .skip_while(|t| t.range != b.open)
                    .skip(1)
                    .take(2)
                    .find(|t| t.kind == blade::BladeKind::DirectiveArgs)
                    .map_or(b.open.end, |t| t.range.end);
                out.extend(block(b.open.start..open_end, b.close, "…", line_of));
            }
            for t in tokens
                .iter()
                .filter(|t| t.kind == blade::BladeKind::Comment)
            {
                out.extend(comment(t.range.clone(), line_of));
            }
        }
        Language::Twig => {
            let tokens = twig::tokenize(text);
            let (blocks, _) = twig::blocks(text, &tokens);
            for b in blocks {
                out.extend(block(b.open, b.close, "…", line_of));
            }
            for t in tokens.iter().filter(|t| t.kind == twig::TwigKind::Comment) {
                if let Some(mut r) = comment(t.range.clone(), line_of) {
                    r.placeholder = "{# … #}".into();
                    out.push(r);
                }
            }
        }
        Language::Smarty | Language::Latte => {
            let opts = smarty_opts(language);
            let tokens = smarty::tokenize(text, &opts);
            let (blocks, _) = smarty::blocks(text, &tokens, opts.dialect);
            for b in blocks {
                out.extend(block(b.open, Some(b.close), "…", line_of));
            }
            for t in tokens.iter().filter(|t| t.kind == smarty::Kind::Comment) {
                if let Some(mut r) = comment(t.range.clone(), line_of) {
                    r.placeholder = "{* … *}".into();
                    out.push(r);
                }
            }
        }
        _ => return Vec::new(),
    }
    // The markup's own structure, where no template block starts.
    for r in super::text_folding::fold_regions(Language::Html, text, line_of) {
        if !out.iter().any(|o| o.first_line == r.first_line) {
            out.push(r);
        }
    }
    out.sort_by_key(|r| (r.first_line, std::cmp::Reverse(r.last_line)));
    out.dedup_by_key(|r| r.first_line);
    out
}

/// Whether `offset` is in template markup (HTML): inline HTML of a PHP
/// file (outside `<?php … ?>`), Blade text (outside echoes, directives and
/// PHP blocks).
pub fn caret_in_markup(language: Language, text: &str, offset: usize) -> bool {
    match language {
        Language::Blade => {
            blade::tokenize(text).iter().any(|t| {
                t.kind == blade::BladeKind::Text && t.range.start < offset && offset <= t.range.end
            }) || offset == 0
        }
        Language::Php => {
            let (tokens, _) = rustphp_syntax::php::tokenize(text);
            tokens.iter().any(|t| {
                t.kind == rustphp_syntax::php::PhpTokenKind::InlineHtml
                    && usize::from(t.range.start()) < offset
                    && offset <= usize::from(t.range.end())
            })
        }
        _ => false,
    }
}

/// The paired block delimiters at `offset` (on a Blade opening or closing
/// directive, or a Twig opening or closing tag): `(opener, closer)`, for
/// the matching-brace highlight.
pub fn matching_block(
    language: Language,
    text: &str,
    offset: usize,
) -> Option<(TextRange, TextRange)> {
    matching_block_with_blade(language, text, offset, &[])
}
pub fn matching_block_with_blade(
    language: Language,
    text: &str,
    offset: usize,
    custom: &[blade::CustomDirective],
) -> Option<(TextRange, TextRange)> {
    let on = |r: &std::ops::Range<usize>| r.start <= offset && offset <= r.end;
    let pair = match language {
        Language::Blade => {
            let tokens = blade::tokenize_with(text, custom);
            let (blocks, _) = blade::blocks_with(text, &tokens, custom);
            blocks
                .into_iter()
                .filter_map(|b| Some((b.open, b.close?)))
                .find(|(open, close)| on(open) || on(close))
        }
        Language::Twig => {
            let tokens = twig::tokenize(text);
            let (blocks, _) = twig::blocks(text, &tokens);
            blocks
                .into_iter()
                .filter_map(|b| Some((b.open, b.close?)))
                .find(|(open, close)| on(open) || on(close))
        }
        Language::Smarty | Language::Latte => {
            let opts = smarty_opts(language);
            let tokens = smarty::tokenize(text, &opts);
            let (blocks, _) = smarty::blocks(text, &tokens, opts.dialect);
            blocks
                .into_iter()
                .map(|b| (b.open, b.close))
                .find(|(open, close)| on(open) || on(close))
        }
        _ => None,
    }?;
    let range = |r: std::ops::Range<usize>| TextRange::new(ts(r.start), ts(r.end));
    Some((range(pair.0), range(pair.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_on_a_directive_or_tag_matches_its_partner() {
        let blade = "@if ($a)\n  x\n@endif\n";
        let (open, close) = matching_block(Language::Blade, blade, 1).unwrap();
        assert_eq!(&blade[open], "@if");
        assert_eq!(&blade[close], "@endif");
        assert_eq!(
            matching_block(Language::Blade, blade, blade.len() - 2),
            Some((open, close))
        );
        assert_eq!(matching_block(Language::Blade, blade, 11), None);
        let twig = "{% for u in us %}{{ u }}{% endfor %}";
        let (open, close) = matching_block(Language::Twig, twig, 4).unwrap();
        assert_eq!(&twig[open], "{% for u in us %}");
        assert_eq!(&twig[close], "{% endfor %}");
    }

    #[test]
    fn move_to_matching_brace_jumps_between_template_blocks() {
        let mut state = crate::editor::EditorState::from_text(
            "@foreach ($xs as $x)\n  {{ $x }}\n@endforeach\n",
            Language::Blade,
        );
        state.move_to_matching_brace();
        assert_eq!(usize::from(state.primary().head()), 32);
        state.move_to_matching_brace();
        assert_eq!(usize::from(state.primary().head()), 0);
    }

    fn line_of(text: &str) -> impl Fn(TextSize) -> usize + '_ {
        move |off| {
            text[..usize::from(off).min(text.len())]
                .matches('\n')
                .count()
        }
    }

    #[test]
    fn folds_blocks_and_comments() {
        let blade = "@section('content')\n  @foreach ($a as $b)\n    {{ $b }}\n  @endforeach\n  {{--\n  note\n  --}}\n@endsection\n";
        let folds = fold_regions(Language::Blade, blade, &line_of(blade));
        let lines: Vec<(usize, usize)> =
            folds.iter().map(|f| (f.first_line, f.last_line)).collect();
        assert!(lines.contains(&(0, 6)), "{lines:?}");
        assert!(lines.contains(&(1, 2)), "{lines:?}");
        assert!(lines.contains(&(4, 6)), "{lines:?}");
        let twig =
            "{% block body %}\n  {% for x in y %}\n    {{ x }}\n  {% endfor %}\n{% endblock %}\n";
        let folds = fold_regions(Language::Twig, twig, &line_of(twig));
        let lines: Vec<(usize, usize)> =
            folds.iter().map(|f| (f.first_line, f.last_line)).collect();
        assert!(
            lines.contains(&(0, 3)) && lines.contains(&(1, 2)),
            "{lines:?}"
        );
    }

    #[test]
    fn markup_regions_for_emmet() {
        let php = "<div>\n  ul>li<?php echo 1; ?>\n";
        assert!(caret_in_markup(
            Language::Php,
            php,
            php.find("ul>li").unwrap() + 5
        ));
        assert!(!caret_in_markup(
            Language::Php,
            php,
            php.find("echo").unwrap() + 2
        ));
        let blade = "<div>ul>li {{ $x }}</div>";
        assert!(caret_in_markup(Language::Blade, blade, 10));
        assert!(!caret_in_markup(
            Language::Blade,
            blade,
            blade.find("$x").unwrap()
        ));
    }
}

#[cfg(test)]
mod configured_tests {
    use super::*;
    #[test]
    fn custom_argumentless_blocks_fold_and_match_without_affecting_builtin_providers() {
        let custom = vec![blade::CustomDirective {
            name: "approved".into(),
            end: Some("done".into()),
            ..Default::default()
        }];
        let text = "@approved\ncontent\n@done";
        let line = |offset: TextSize| text[..usize::from(offset)].matches('\n').count();
        assert_eq!(
            fold_regions_with_blade(Language::Blade, text, &line, &custom).len(),
            1
        );
        assert!(matching_block_with_blade(Language::Blade, text, 2, &custom).is_some());
        assert!(matching_block(Language::Blade, text, 2).is_none());
    }
}
