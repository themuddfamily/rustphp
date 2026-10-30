//! IntelliJ color-page markup adapter. Only descriptor-proven exact paired
//! markers are metadata; ordinary PHP operators, HTML and template tags stay
//! byte-for-byte data. This contains no product implementation.
use rustphp_core::{TextRange, TextSize};
use rustphp_highlight::{php_background_only, HighlightTag, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Segment {
    pub(super) range: TextRange,
    pub(super) foreground: Option<HighlightTag>,
    pub(super) background: Option<HighlightTag>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MarkupError {
    DuplicateDescriptor,
    InvalidDescriptor,
    UnexpectedClose(usize),
    UnclosedMarker,
    TooLarge,
}
#[derive(Clone, Debug)]
struct MarkerSpan {
    span: Span,
    depth: usize,
    order: usize,
}
#[derive(Clone, Debug)]
pub(super) struct MarkedDemo {
    pub(super) text: String,
    markers: Vec<MarkerSpan>,
}
struct Open<'a> {
    name: &'a str,
    tag: Option<HighlightTag>,
    start: usize,
    depth: usize,
    order: usize,
}
fn range(start: usize, end: usize) -> Result<TextRange, MarkupError> {
    Ok(TextRange::new(
        TextSize::try_from(start).map_err(|_| MarkupError::TooLarge)?,
        TextSize::try_from(end).map_err(|_| MarkupError::TooLarge)?,
    ))
}
/// `None` keeps a proven marker's text and native lexical style without
/// inventing an unavailable palette attribute (for example dynamic rainbow).
pub(super) fn parse(
    source: &str,
    descriptors: &[(&str, Option<HighlightTag>)],
) -> Result<MarkedDemo, MarkupError> {
    for (index, (name, _)) in descriptors.iter().enumerate() {
        if name.is_empty()
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
        {
            return Err(MarkupError::InvalidDescriptor);
        }
        if descriptors[..index].iter().any(|(other, _)| other == name) {
            return Err(MarkupError::DuplicateDescriptor);
        }
    }
    let mut text = String::with_capacity(source.len());
    let mut markers = Vec::new();
    let mut stack: Vec<Open<'_>> = Vec::new();
    let mut cursor = 0;
    let mut order = 0;
    while cursor < source.len() {
        if source.as_bytes()[cursor] == b'<' {
            if let Some(end) = source[cursor..].find('>') {
                let token = &source[cursor + 1..cursor + end];
                let (closing, name) = token
                    .strip_prefix('/')
                    .map_or((false, token), |name| (true, name));
                if let Some((_, tag)) = descriptors.iter().find(|(known, _)| *known == name) {
                    if closing {
                        let Some(open) = stack.pop().filter(|open| open.name == name) else {
                            return Err(MarkupError::UnexpectedClose(cursor));
                        };
                        if let Some(tag) = open.tag {
                            if open.start != text.len() {
                                markers.push(MarkerSpan {
                                    span: Span {
                                        range: range(open.start, text.len())?,
                                        tag,
                                    },
                                    depth: open.depth,
                                    order: open.order,
                                });
                            }
                        }
                    } else {
                        stack.push(Open {
                            name,
                            tag: *tag,
                            start: text.len(),
                            depth: stack.len(),
                            order,
                        });
                        order += 1;
                    }
                    cursor += end + 1;
                    continue;
                }
            }
        }
        let character = source[cursor..]
            .chars()
            .next()
            .ok_or(MarkupError::TooLarge)?;
        text.push(character);
        cursor += character.len_utf8();
    }
    if !stack.is_empty() {
        return Err(MarkupError::UnclosedMarker);
    }
    let _ = range(0, text.len())?;
    Ok(MarkedDemo { text, markers })
}
impl MarkedDemo {
    /// Semantic markers take precedence over native lexer spans. Nested tags
    /// use the innermost style, with deterministic source order for ties.
    /// Invalid native spans are ignored; emitted spans never overlap or split
    /// a UTF-8 codepoint. Adjacent equal styles are coalesced.
    pub(super) fn segments(&self, baseline: Vec<Span>) -> Vec<Segment> {
        let valid = |span: &Span| {
            let start = usize::from(span.range.start());
            let end = usize::from(span.range.end());
            start < end
                && end <= self.text.len()
                && self.text.is_char_boundary(start)
                && self.text.is_char_boundary(end)
        };
        let baseline: Vec<_> = baseline.into_iter().filter(valid).collect();
        let mut boundaries = vec![
            TextSize::from(0),
            TextSize::try_from(self.text.len()).unwrap_or(TextSize::from(0)),
        ];
        for span in baseline.iter().chain(self.markers.iter().map(|m| &m.span)) {
            boundaries.extend([span.range.start(), span.range.end()]);
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        let mut result: Vec<Segment> = Vec::new();
        for pair in boundaries.windows(2) {
            let interval = TextRange::new(pair[0], pair[1]);
            let choose = |background: bool| {
                self.markers
                    .iter()
                    .filter(|m| {
                        php_background_only(m.span.tag) == background
                            && m.span.range.contains_range(interval)
                    })
                    .max_by_key(|m| (m.depth, m.order))
                    .map(|m| m.span.tag)
                    .or_else(|| {
                        baseline
                            .iter()
                            .rev()
                            .find(|s| {
                                php_background_only(s.tag) == background
                                    && s.range.contains_range(interval)
                            })
                            .map(|s| s.tag)
                    })
            };
            let foreground = choose(false);
            let background = choose(true);
            if let Some(previous) = result.last_mut().filter(|s| {
                s.foreground == foreground
                    && s.background == background
                    && s.range.end() == interval.start()
            }) {
                previous.range = TextRange::new(previous.range.start(), interval.end());
            } else {
                result.push(Segment {
                    range: interval,
                    foreground,
                    background,
                });
            }
        }
        result
    }
    #[cfg(test)]
    fn highlight(&self, baseline: Vec<Span>) -> Vec<Span> {
        self.segments(baseline)
            .into_iter()
            .filter_map(|s| {
                s.foreground.map(|tag| Span {
                    range: s.range,
                    tag,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TAGS: &[(&str, Option<HighlightTag>)] = &[
        ("phpclass", Some(HighlightTag::PhpClass)),
        ("phpfield", Some(HighlightTag::PhpField)),
        ("rainbow", None),
    ];
    #[test]
    fn only_proven_exact_marker_tags_are_removed() {
        let source="<div class='real'><?php $x < $y; $x <= 2; <phpclass>Été</phpclass>; '<phpclass data-x>literal</phpclass data-x>'; ?></div> {% if x < 2 %}{{ x }}{% endif %} @if($x < 2)@endif";
        let parsed = parse(source, TAGS).unwrap();
        assert_eq!(
            parsed.text,
            source.replace("<phpclass>Été</phpclass>", "Été")
        );
        assert_eq!(
            &parsed.text[std::ops::Range::<usize>::from(parsed.markers[0].span.range)],
            "Été"
        );
    }
    #[test]
    fn nested_semantic_spans_override_native_without_overlap_or_utf8_splits() {
        let parsed = parse("<?php <phpclass>é<phpfield>λ</phpfield>z</phpclass>;", TAGS).unwrap();
        let result = parsed.highlight(vec![Span {
            range: range(0, parsed.text.len()).unwrap(),
            tag: HighlightTag::PhpIdentifier,
        }]);
        let pieces: Vec<_> = result
            .iter()
            .map(|s| (&parsed.text[std::ops::Range::<usize>::from(s.range)], s.tag))
            .collect();
        assert_eq!(
            pieces,
            [
                ("<?php ", HighlightTag::PhpIdentifier),
                ("é", HighlightTag::PhpClass),
                ("λ", HighlightTag::PhpField),
                ("z", HighlightTag::PhpClass),
                (";", HighlightTag::PhpIdentifier)
            ]
        );
        assert!(result
            .windows(2)
            .all(|w| w[0].range.end() <= w[1].range.start()));
    }
    #[test]
    fn unbalanced_or_crossing_known_markers_fail_without_partial_text_replacement() {
        assert!(matches!(
            parse("<phpclass>x", TAGS),
            Err(MarkupError::UnclosedMarker)
        ));
        assert!(matches!(
            parse("<phpclass><phpfield>x</phpclass></phpfield>", TAGS),
            Err(MarkupError::UnexpectedClose(_))
        ));
        assert_eq!(
            parse("<custom>x</custom>", TAGS).unwrap().text,
            "<custom>x</custom>"
        );
    }
    #[test]
    fn unsupported_palette_and_bad_native_ranges_do_not_fabricate_styles() {
        let parsed = parse("<rainbow>é</rainbow>", TAGS).unwrap();
        let spans = parsed.highlight(vec![
            Span {
                range: range(0, 1).unwrap(),
                tag: HighlightTag::PhpClass,
            },
            Span {
                range: range(0, 2).unwrap(),
                tag: HighlightTag::PhpVar,
            },
        ]);
        assert_eq!(
            spans,
            [Span {
                range: range(0, 2).unwrap(),
                tag: HighlightTag::PhpVar
            }]
        );
    }
    #[test]
    fn nested_background_layers_keep_inner_semantic_foreground() {
        let parsed = parse(
            "<bg>é<field>x</field></bg>",
            &[
                ("bg", Some(HighlightTag::PhpScriptingBackground)),
                ("field", Some(HighlightTag::PhpField)),
            ],
        )
        .unwrap();
        let segments = parsed.segments(vec![Span {
            range: range(0, parsed.text.len()).unwrap(),
            tag: HighlightTag::PhpString,
        }]);
        assert_eq!(
            segments,
            [
                Segment {
                    range: range(0, 2).unwrap(),
                    foreground: Some(HighlightTag::PhpString),
                    background: Some(HighlightTag::PhpScriptingBackground)
                },
                Segment {
                    range: range(2, 3).unwrap(),
                    foreground: Some(HighlightTag::PhpField),
                    background: Some(HighlightTag::PhpScriptingBackground)
                }
            ]
        );
    }
}
