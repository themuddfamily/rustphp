//! How problems look in the editor, after PyCharm's and the reference IDE's text
//! attributes: unused imports and local variables are grayed out with no
//! underline (`NOT_USED_ELEMENT_ATTRIBUTES`), uses of deprecated APIs are
//! struck through (`DEPRECATED_ATTRIBUTES`), unresolved PHP symbols are
//! colored like `WRONG_REFERENCES_ATTRIBUTES`, `@internal` usages carry the
//! `WARNING_ATTRIBUTES` background under their lexical color, and every
//! other problem gets a wavy underline in its severity's color.
//!
//! Only the native engines drive these attributes: findings of external
//! annotators and language servers carry a `tool:` prefixed code and are
//! never promoted to semantic highlighting.

use rustphp_core::{Diagnostic, TextRange};
use rustphp_highlight::{HighlightTag, Span};
use rustphp_syntax::rowan::NodeOrToken;
use rustphp_syntax::{Parse, SyntaxKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Wave,
    /// Gray text ([`HighlightTag::Unused`]), no underline.
    Unused,
    /// A line through the text ([`HighlightTag::Deprecated`]), no underline.
    StrikeOut,
    /// An `@internal` symbol used outside its package: the warning wave plus
    /// the [`HighlightTag::Warning`] background.
    Internal,
    /// An undefined PHP symbol: the error wave plus
    /// [`HighlightTag::UnknownSymbol`] text.
    Unresolved,
}

pub fn look(d: &Diagnostic) -> Look {
    // `tool:code` findings come from quality tools or language servers.
    if d.code.contains(':') {
        return Look::Wave;
    }
    match d.code.as_str() {
        "PyUnusedImports" | "PyUnusedLocal" => Look::Unused,
        // Unused symbols are greyed; deprecated and removed ones struck through.
        "PhpUnusedAliasInspection"
        | "PhpUnusedLocalVariableInspection"
        | "PhpUnusedParameterInspection"
        | "PhpUnusedClosureUseInspection"
        | "PhpUnusedPrivateMethodInspection"
        | "PhpUnusedPrivateFieldInspection"
        | "PhpUnusedPrivateConstantInspection" => Look::Unused,
        "PyDeprecation" | "PhpDeprecationInspection" | "PhpRemovedFunctionInspection" => {
            Look::StrikeOut
        }
        "PhpInternalEntityUsedInspection" => Look::Internal,
        "PhpUndefinedVariableInspection"
        | "PhpUndefinedFunctionInspection"
        | "PhpUndefinedClassInspection"
        | "PhpUndefinedClassInPhpDocInspection"
        | "PhpUndefinedMethodInspection"
        | "PhpUndefinedFieldInspection"
        | "PhpUndefinedConstantInspection"
        | "PhpUndefinedNamespaceInspection"
        | "PhpUndefinedGotoLabelInspection" => Look::Unresolved,
        _ => Look::Wave,
    }
}

/// The text attribute that replaces the lexical one for a problem's text
/// (`None`: the lexical color stays).
pub fn semantic_tag(look: Look) -> Option<HighlightTag> {
    match look {
        Look::Unused => Some(HighlightTag::Unused),
        Look::StrikeOut => Some(HighlightTag::Deprecated),
        Look::Unresolved => Some(HighlightTag::UnknownSymbol),
        Look::Internal | Look::Wave => None,
    }
}

/// The background attribute layered under a problem's lexical color.
pub fn overlay_tag(look: Look) -> Option<HighlightTag> {
    match look {
        Look::Internal => Some(HighlightTag::Warning),
        _ => None,
    }
}

/// Messages of the problems at `offset` (as the editor's hover tooltip lists them).
pub fn messages_at(diags: &[Diagnostic], offset: rustphp_core::TextSize) -> Vec<String> {
    diags
        .iter()
        .filter(|d| {
            d.range.contains_inclusive(offset) && (!d.range.is_empty() || d.range.start() == offset)
        })
        .map(|d| d.message.clone())
        .collect()
}

/// The text whose attribute an inspection replaces, sorted and disjoint
/// (the earlier problem wins where two overlap): unused locals, unused
/// Python imports widened to their alias (`path as p`) or, when no name of
/// the statement is used, to the whole `import` statement (`parse` is the
/// Python tree; PHP ranges are used as reported), deprecated and
/// unresolved symbols.
pub fn semantic_ranges(
    diags: &[Diagnostic],
    parse: Option<&Parse>,
) -> Vec<(TextRange, HighlightTag)> {
    let root = parse.map(|parse| parse.syntax_node());
    let end = root.as_ref().map(|root| root.text_range().end());
    let unused_imports: Vec<TextRange> = diags
        .iter()
        .filter(|d| d.code == "PyUnusedImports")
        .map(|d| d.range)
        .collect();
    let mut ranges: Vec<(TextRange, HighlightTag)> = Vec::new();
    for d in diags
        .iter()
        .filter(|d| end.is_none_or(|end| d.range.end() <= end))
    {
        let Some(tag) = semantic_tag(look(d)) else {
            continue;
        };
        let mut range = d.range;
        if d.code == "PyUnusedImports" {
            if let Some(root) = &root {
                let node = match root.covering_element(d.range) {
                    NodeOrToken::Node(n) => Some(n),
                    NodeOrToken::Token(t) => t.parent(),
                };
                if let Some(alias) =
                    node.and_then(|n| n.ancestors().find(|a| a.kind() == SyntaxKind::IMPORT_ALIAS))
                {
                    range = alias.text_range();
                    if let Some(stmt) = alias.parent().filter(|p| {
                        matches!(
                            p.kind(),
                            SyntaxKind::IMPORT_STMT | SyntaxKind::IMPORT_FROM_STMT
                        )
                    }) {
                        let all_unused = stmt
                            .children()
                            .filter(|c| c.kind() == SyntaxKind::IMPORT_ALIAS)
                            .all(|a| {
                                unused_imports
                                    .iter()
                                    .any(|r| a.text_range().contains_range(*r))
                            });
                        if all_unused {
                            range = stmt.text_range();
                        }
                    }
                }
            }
        }
        if !range.is_empty() {
            ranges.push((range, tag));
        }
    }
    disjoint(ranges)
}

/// `ranges` sorted by start with overlaps resolved: same-tag neighbours
/// merge, otherwise the earlier range keeps its text.
fn disjoint(mut ranges: Vec<(TextRange, HighlightTag)>) -> Vec<(TextRange, HighlightTag)> {
    ranges.sort_by_key(|(r, _)| (r.start(), r.end()));
    let mut merged: Vec<(TextRange, HighlightTag)> = Vec::with_capacity(ranges.len());
    for (r, tag) in ranges {
        match merged.last_mut() {
            Some((last, last_tag)) if r.start() < last.end() => {
                if *last_tag == tag {
                    *last = last.cover(r);
                } else if r.end() > last.end() {
                    let rest = TextRange::new(last.end(), r.end());
                    merged.push((rest, tag));
                }
            }
            Some((last, last_tag)) if r.start() == last.end() && *last_tag == tag => {
                *last = last.cover(r);
            }
            _ => merged.push((r, tag)),
        }
    }
    merged
}

/// The text to gray out, sorted and disjoint (see [`semantic_ranges`]).
pub fn unused_ranges(diags: &[Diagnostic], parse: &Parse) -> Vec<TextRange> {
    semantic_ranges(diags, Some(parse))
        .into_iter()
        .filter(|(_, tag)| *tag == HighlightTag::Unused)
        .map(|(range, _)| range)
        .collect()
}

/// Background overlays (sorted, disjoint) that keep the lexical foreground.
pub fn overlay_ranges(diags: &[Diagnostic]) -> Vec<(TextRange, HighlightTag)> {
    disjoint(
        diags
            .iter()
            .filter(|d| !d.range.is_empty())
            .filter_map(|d| overlay_tag(look(d)).map(|tag| (d.range, tag)))
            .collect(),
    )
}

/// The overlay tag covering `offset`, if any (`overlays` sorted, disjoint).
pub fn overlay_at(
    overlays: &[(TextRange, HighlightTag)],
    offset: rustphp_core::TextSize,
) -> Option<HighlightTag> {
    let i = overlays.partition_point(|(r, _)| r.end() <= offset);
    overlays
        .get(i)
        .filter(|(r, _)| r.start() <= offset)
        .map(|(_, tag)| *tag)
}

/// `range` cut at every overlay boundary inside it, each piece with its
/// overlay tag (`overlays` sorted, disjoint).
pub fn overlay_segments(
    overlays: &[(TextRange, HighlightTag)],
    range: TextRange,
) -> Vec<(TextRange, Option<HighlightTag>)> {
    let mut cuts = vec![range.start(), range.end()];
    let first = overlays.partition_point(|(r, _)| r.end() <= range.start());
    for (r, _) in overlays[first..]
        .iter()
        .take_while(|(r, _)| r.start() < range.end())
    {
        cuts.push(r.start().max(range.start()));
        cuts.push(r.end().min(range.end()));
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|pair| {
            (
                TextRange::new(pair[0], pair[1]),
                overlay_at(overlays, pair[0]),
            )
        })
        .collect()
}

/// `spans` with the (sorted, disjoint) `ranges` re-tagged as
/// [`HighlightTag::Unused`].
pub fn with_unused(spans: Vec<Span>, ranges: &[TextRange]) -> Vec<Span> {
    let ranges: Vec<(TextRange, HighlightTag)> =
        ranges.iter().map(|r| (*r, HighlightTag::Unused)).collect();
    with_semantic(spans, &ranges)
}

/// `spans` with each of the (sorted, disjoint) `ranges` re-tagged.
pub fn with_semantic(spans: Vec<Span>, ranges: &[(TextRange, HighlightTag)]) -> Vec<Span> {
    if ranges.is_empty() {
        return spans;
    }
    let mut out = Vec::with_capacity(spans.len() + ranges.len() * 2);
    let mut first = 0;
    for s in spans {
        while first < ranges.len() && ranges[first].0.end() <= s.range.start() {
            first += 1;
        }
        let mut cursor = s.range.start();
        for (r, _) in ranges[first..]
            .iter()
            .take_while(|(r, _)| r.start() < s.range.end())
        {
            if r.start() > cursor {
                out.push(Span {
                    range: TextRange::new(cursor, r.start()),
                    tag: s.tag,
                });
            }
            cursor = cursor.max(r.end());
        }
        if cursor < s.range.end() {
            out.push(Span {
                range: TextRange::new(cursor, s.range.end()),
                tag: s.tag,
            });
        }
    }
    out.extend(ranges.iter().map(|(r, tag)| Span {
        range: *r,
        tag: *tag,
    }));
    out.sort_by_key(|s| s.range.start());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_core::{Severity, TextSize};

    /// A problem on the first `len` bytes of `needle` in `src`.
    fn diag(src: &str, needle: &str, len: usize, code: &str) -> Diagnostic {
        let start = src.find(needle).unwrap();
        Diagnostic::new(
            TextRange::at(TextSize::new(start as u32), TextSize::new(len as u32)),
            Severity::Warning,
            code,
            "",
        )
    }

    fn texts<'a>(src: &'a str, ranges: &[TextRange]) -> Vec<&'a str> {
        ranges.iter().map(|r| &src[*r]).collect()
    }

    #[cfg(feature = "python")]
    #[test]
    fn unused_imports_gray_their_alias_or_whole_statement() {
        let src = "import os\nfrom sys import argv as a, path\nx = 1\n";
        let parse = rustphp_syntax::parse(src);
        let os = diag(src, "os", 2, "PyUnusedImports");
        let a = diag(src, "a, path", 1, "PyUnusedImports");
        let x = diag(src, "x =", 1, "PyUnusedLocal");
        let other = diag(src, "path", 4, "PyTypeChecker");
        // `os` is its statement's only name; `argv as a` is one of two.
        assert_eq!(
            texts(
                src,
                &unused_ranges(&[a.clone(), os.clone(), x, other.clone()], &parse)
            ),
            vec!["import os", "argv as a", "x"]
        );
        // Every name unused: the whole statement.
        let path = diag(src, "path", 4, "PyUnusedImports");
        assert_eq!(
            texts(src, &unused_ranges(&[a, path], &parse)),
            vec!["from sys import argv as a, path"]
        );
        assert_eq!(look(&other), Look::Wave);
        assert_eq!(look(&diag(src, "os", 2, "PyDeprecation")), Look::StrikeOut);
        assert_eq!(
            look(&diag(src, "os", 2, "PhpUnusedAliasInspection")),
            Look::Unused
        );
        assert_eq!(
            look(&diag(src, "os", 2, "PhpDeprecationInspection")),
            Look::StrikeOut
        );
        assert_eq!(look(&os), Look::Unused);
    }

    #[test]
    fn php_unused_symbols_grey_and_deprecations_strike_out() {
        let src = "<?php\nuse App\\Unused;\n$x = 1;\n";
        let parse = rustphp_syntax::parse(src);
        let alias = diag(src, "App", 10, "PhpUnusedAliasInspection");
        let local = diag(src, "$x", 2, "PhpUnusedLocalVariableInspection");
        assert_eq!(look(&alias), Look::Unused);
        assert_eq!(look(&local), Look::Unused);
        assert_eq!(
            texts(src, &unused_ranges(&[alias.clone(), local.clone()], &parse)),
            vec!["App\\Unused", "$x"]
        );
        let highlighted = rustphp_highlight::php::highlight_php(src);
        let painted = with_unused(highlighted, &unused_ranges(&[alias, local], &parse));
        assert!(painted
            .iter()
            .any(|span| { span.tag == HighlightTag::Unused && &src[span.range] == "App\\Unused" }));
        assert!(painted
            .iter()
            .any(|span| { span.tag == HighlightTag::Unused && &src[span.range] == "$x" }));
        assert_eq!(
            look(&diag(src, "$x", 2, "PhpDeprecationInspection")),
            Look::StrikeOut
        );
        assert_eq!(
            look(&diag(src, "$x", 2, "PhpUndefinedVariableInspection")),
            Look::Unresolved
        );
        assert_eq!(
            look(&diag(src, "$x", 2, "PhpInternalEntityUsedInspection")),
            Look::Internal
        );
    }

    #[test]
    fn unused_ranges_retag_spans() {
        let sp = |a: u32, b: u32, tag| Span {
            range: TextRange::new(TextSize::new(a), TextSize::new(b)),
            tag,
        };
        let spans = vec![
            sp(0, 6, HighlightTag::Keyword),
            sp(10, 20, HighlightTag::String),
        ];
        let ranges = [
            TextRange::new(TextSize::new(0), TextSize::new(9)),
            TextRange::new(TextSize::new(12), TextSize::new(14)),
        ];
        let got: Vec<(u32, u32, HighlightTag)> = with_unused(spans, &ranges)
            .iter()
            .map(|s| (s.range.start().into(), s.range.end().into(), s.tag))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 9, HighlightTag::Unused),
                (10, 12, HighlightTag::String),
                (12, 14, HighlightTag::Unused),
                (14, 20, HighlightTag::String)
            ]
        );
    }
}

#[cfg(test)]
mod rustphp_deprecation_tests {
    use super::*;
    #[test]
    fn resolved_attribute_diagnostics_drive_native_strikeout_and_hover_messages() {
        use rustphp_semantic::php::{MemorySource, PhpDb};
        use std::{path::Path, sync::Arc};
        let source = MemorySource::new();
        source.insert(
            "/project/api.php",
            &format!(
                "<?php #[\\{}(reason:'Use modern')]function legacy(){{}}",
                crate::stub_names::attribute("Deprecated")
            ),
        );
        let text = "<?php legacy();";
        source.insert("/project/use.php", text);
        let db = PhpDb::new(Arc::new(source));
        let problems = rustphp_analysis::php::inspect(&db, Path::new("/project/use.php"));
        let diagnostic = problems
            .iter()
            .find(|p| p.diagnostic.code == "PhpDeprecationInspection")
            .unwrap()
            .diagnostic
            .clone();
        assert_eq!(look(&diagnostic), Look::StrikeOut);
        assert!(
            messages_at(std::slice::from_ref(&diagnostic), diagnostic.range.start())
                .iter()
                .any(|s| s.contains("Use modern"))
        );
    }
}

#[cfg(test)]
mod php_semantic_tests {
    use super::*;
    use rustphp_semantic::php::{MemorySource, PhpDb};
    use std::{path::Path, sync::Arc};

    const USE_PHP: &str = "<?php\nuse App\\Unused;\nuse Acme\\Lib\\Thing;\n\nfunction run(): void\n{\n    $x = 1;\n    legacy();\n    new Thing();\n    missing_fn();\n}\n";

    fn fixture() -> (Vec<Diagnostic>, Vec<Span>) {
        let source = MemorySource::new();
        source.insert(
            "/project/vendor/acme/lib/src/Thing.php",
            "<?php\nnamespace Acme\\Lib;\n/** @internal */\nclass Thing {}\n",
        );
        source.insert(
            "/project/src/api.php",
            "<?php\n/** @deprecated use modern() */\nfunction legacy(): void {}\nfunction modern(): void {}\n",
        );
        source.insert(
            "/project/src/Unused.php",
            "<?php\nnamespace App;\nclass Unused {}\n",
        );
        source.insert("/project/src/use.php", USE_PHP);
        let db = PhpDb::new(Arc::new(source));
        let diagnostics: Vec<Diagnostic> =
            rustphp_analysis::php::inspect(&db, Path::new("/project/src/use.php"))
                .into_iter()
                .map(|p| p.diagnostic)
                .collect();
        (diagnostics, rustphp_highlight::highlight_php(USE_PHP))
    }

    fn tagged(spans: &[Span], tag: HighlightTag) -> Vec<&'static str> {
        spans
            .iter()
            .filter(|s| s.tag == tag)
            .map(|s| &USE_PHP[s.range])
            .collect()
    }

    #[test]
    fn native_inspections_drive_unused_deprecated_internal_and_unknown_attributes() {
        let (diagnostics, lexical) = fixture();
        let codes: Vec<&str> = diagnostics.iter().map(|d| d.code.as_str()).collect();
        for code in [
            "PhpUnusedAliasInspection",
            "PhpUnusedLocalVariableInspection",
            "PhpDeprecationInspection",
            "PhpInternalEntityUsedInspection",
            "PhpUndefinedFunctionInspection",
        ] {
            assert!(codes.contains(&code), "{code} missing from {codes:?}");
        }
        let ranges = semantic_ranges(&diagnostics, None);
        let spans = with_semantic(lexical.clone(), &ranges);
        assert_eq!(
            tagged(&spans, HighlightTag::Unused),
            vec!["App\\Unused", "$x"]
        );
        assert_eq!(tagged(&spans, HighlightTag::Deprecated), vec!["legacy"]);
        assert_eq!(
            tagged(&spans, HighlightTag::UnknownSymbol),
            vec!["missing_fn"]
        );
        // The `@internal` class keeps its lexical color under the warning background.
        assert!(tagged(&spans, HighlightTag::Warning).is_empty());
        let overlays = overlay_ranges(&diagnostics);
        let internal: Vec<&str> = overlays
            .iter()
            .map(|(r, tag)| {
                assert_eq!(*tag, HighlightTag::Warning);
                &USE_PHP[*r]
            })
            .collect();
        assert!(internal.contains(&"Thing"), "{internal:?}");
        let thing = USE_PHP.rfind("Thing").unwrap() as u32;
        assert!(spans
            .iter()
            .any(|s| { s.range.start() == thing.into() && s.tag == HighlightTag::PhpClass }));
        assert_eq!(
            overlay_at(&overlays, (thing + 1).into()),
            Some(HighlightTag::Warning)
        );
        assert_eq!(overlay_at(&overlays, 0.into()), None);
        // Every re-tagged span still tiles the lexical text without gaps or overlaps.
        for pair in spans.windows(2) {
            assert!(pair[0].range.end() <= pair[1].range.start(), "{pair:?}");
        }
        let lexical_len: u32 = lexical.iter().map(|s| u32::from(s.range.len())).sum();
        let painted_len: u32 = spans.iter().map(|s| u32::from(s.range.len())).sum();
        assert!(painted_len >= lexical_len);
    }

    #[test]
    fn external_findings_never_become_semantic_attributes() {
        let (diagnostics, _) = fixture();
        let mut external: Vec<Diagnostic> = diagnostics
            .iter()
            .map(|d| {
                let mut d = d.clone();
                d.code = format!("intelephense:{}", d.code).into();
                d
            })
            .collect();
        assert!(external.iter().all(|d| look(d) == Look::Wave));
        assert!(semantic_ranges(&external, None).is_empty());
        assert!(overlay_ranges(&external).is_empty());
        external.push(Diagnostic::new(
            TextRange::new(6.into(), 9.into()),
            rustphp_core::Severity::Warning,
            "phpstan:PhpUnusedAliasInspection",
            "",
        ));
        assert!(semantic_ranges(&external, None).is_empty());
    }

    #[test]
    fn overlapping_attributes_stay_disjoint_and_segments_follow_overlays() {
        let r = |a: u32, b: u32| TextRange::new(a.into(), b.into());
        let got = disjoint(vec![
            (r(10, 20), HighlightTag::Deprecated),
            (r(0, 5), HighlightTag::Unused),
            (r(15, 25), HighlightTag::UnknownSymbol),
            (r(5, 8), HighlightTag::Unused),
            (r(30, 32), HighlightTag::Unused),
            (r(31, 33), HighlightTag::Unused),
        ]);
        assert_eq!(
            got,
            vec![
                (r(0, 8), HighlightTag::Unused),
                (r(10, 20), HighlightTag::Deprecated),
                (r(20, 25), HighlightTag::UnknownSymbol),
                (r(30, 33), HighlightTag::Unused),
            ]
        );
        let overlays = vec![
            (r(4, 8), HighlightTag::Warning),
            (r(12, 14), HighlightTag::Warning),
        ];
        assert_eq!(
            overlay_segments(&overlays, r(2, 13)),
            vec![
                (r(2, 4), None),
                (r(4, 8), Some(HighlightTag::Warning)),
                (r(8, 12), None),
                (r(12, 13), Some(HighlightTag::Warning)),
            ]
        );
        assert_eq!(
            overlay_segments(&overlays, r(20, 24)),
            vec![(r(20, 24), None)]
        );
        assert_eq!(semantic_tag(Look::Internal), None);
        assert_eq!(overlay_tag(Look::Internal), Some(HighlightTag::Warning));
        assert_eq!(overlay_tag(Look::Unresolved), None);
    }
}
