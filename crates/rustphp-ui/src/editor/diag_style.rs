//! How problems look in the editor, after PyCharm's text attributes: unused
//! imports and local variables are grayed out with no underline, uses of
//! deprecated APIs are struck through, and every other problem gets a wavy
//! underline in its severity's color.

use rustphp_core::{Diagnostic, TextRange};
use rustphp_highlight::{HighlightTag, Span};
use rustphp_syntax::rowan::NodeOrToken;
use rustphp_syntax::{Parse, SyntaxKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Wave,
    /// Gray text ([`HighlightTag::Unused`]), no underline.
    Unused,
    /// A line through the text.
    StrikeOut,
}

pub fn look(d: &Diagnostic) -> Look {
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
        _ => Look::Wave,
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

/// The text to gray out, sorted and disjoint: unused locals, and unused
/// imports widened to their alias (`path as p`) or, when no name of the
/// statement is used, to the whole `import` statement.
pub fn unused_ranges(diags: &[Diagnostic], parse: &Parse) -> Vec<TextRange> {
    let root = parse.syntax_node();
    let end = root.text_range().end();
    let unused_imports: Vec<TextRange> = diags
        .iter()
        .filter(|d| d.code == "PyUnusedImports")
        .map(|d| d.range)
        .collect();
    let mut ranges: Vec<TextRange> = Vec::new();
    for d in diags
        .iter()
        .filter(|d| look(d) == Look::Unused && d.range.end() <= end)
    {
        let mut range = d.range;
        if d.code == "PyUnusedImports" {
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
        ranges.push(range);
    }
    ranges.sort_by_key(|r| r.start());
    let mut merged: Vec<TextRange> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start() <= last.end() => *last = last.cover(r),
            _ => merged.push(r),
        }
    }
    merged
}

/// `spans` with the (sorted, disjoint) `ranges` re-tagged as
/// [`HighlightTag::Unused`].
pub fn with_unused(spans: Vec<Span>, ranges: &[TextRange]) -> Vec<Span> {
    if ranges.is_empty() {
        return spans;
    }
    let mut out = Vec::with_capacity(spans.len() + ranges.len() * 2);
    let mut first = 0;
    for s in spans {
        while first < ranges.len() && ranges[first].end() <= s.range.start() {
            first += 1;
        }
        let mut cursor = s.range.start();
        for r in ranges[first..]
            .iter()
            .take_while(|r| r.start() < s.range.end())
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
    out.extend(ranges.iter().map(|r| Span {
        range: *r,
        tag: HighlightTag::Unused,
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
            Look::Wave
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
            "<?php #[\\rustphp\\rustphp\\Deprecated(reason:'Use modern')]function legacy(){}",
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
