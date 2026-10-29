//! Saved PHP structural templates share native diagnostic/profile/quick-fix handling.
use crate::inspections::{Problem, QuickFix};
use rustphp_core::{CancellationToken, Diagnostic, Severity, TextRange};
use rustphp_search::{php_structural, structural::Template};
use rustphp_semantic::php::db::PhpDb;
use rustphp_syntax::{
    php::{
        ast::{PhpAstNode, Stmt},
        PhpNodeKind as N,
    },
    rowan::NodeOrToken,
};
use std::path::Path;

pub fn inspect(
    db: &PhpDb,
    path: &Path,
    rules: &[Template],
    cancellation: Option<&CancellationToken>,
) -> Vec<Problem> {
    let Some(text) = db.text(path) else {
        return Vec::new();
    };
    let suppressed = suppressions(&text);
    let mut problems = Vec::new();
    for rule in rules
        .iter()
        .filter(|rule| rule.inspection && rule.options.language.as_deref() == Some("php"))
        .take(128)
    {
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return Vec::new();
        }
        let Ok(pattern) = php_structural::compile(&rule.pattern, &rule.options) else {
            continue;
        };
        for matched in
            php_structural::search_with_db_cancellable(&pattern, &text, db, path, cancellation)
        {
            if cancellation.is_some_and(CancellationToken::is_cancelled) {
                return Vec::new();
            }
            if suppressed
                .iter()
                .any(|range| range.contains_range(matched.range))
            {
                continue;
            }
            let replacement = php_structural::expand(&rule.replacement, &matched);
            problems.push(Problem {
                diagnostic: Diagnostic::new(
                    matched.range,
                    Severity::WeakWarning,
                    "StructuralSearchInspection",
                    format!("Structural search: {}", rule.name),
                ),
                fixes: if rule.replace {
                    vec![QuickFix {
                        title: format!("Replace: {}", rule.name),
                        edits: vec![(matched.range, replacement)],
                    }]
                } else {
                    Vec::new()
                },
            });
            if problems.len() >= 2000 {
                return problems;
            }
        }
    }
    problems
}

/// PHP comments only: string literals containing marker text never suppress findings.
fn suppressions(text: &str) -> Vec<TextRange> {
    let root = rustphp_syntax::php::parse(text).syntax_node();
    let mut ranges = Vec::new();
    for token in root
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|token| token.kind().token().is_some_and(|kind| kind.is_comment()))
    {
        let comment = token.text();
        let Some((_, marker)) = comment.split_once("noinspection") else {
            continue;
        };
        let marker = marker.trim().trim_end_matches("*/").trim();
        let (file, ids) = marker
            .strip_prefix("file:")
            .map_or((false, marker), |ids| (true, ids.trim()));
        if !ids
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|id| matches!(id, "ALL" | "StructuralSearchInspection"))
        {
            continue;
        }
        if file {
            return vec![root.text_range()];
        }
        let start = usize::from(token.text_range().start());
        let end = usize::from(token.text_range().end());
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        if !text[line_start..start].trim().is_empty() {
            let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
            ranges.push(TextRange::new(
                (line_start as u32).into(),
                (line_end as u32).into(),
            ));
            continue;
        }
        let next = root
            .descendants()
            .filter(|node| Stmt::can_cast(node.kind()) && node.kind().node() != Some(N::Block))
            .filter_map(|node| {
                let first = node
                    .descendants_with_tokens()
                    .filter_map(NodeOrToken::into_token)
                    .find(|token| !token.kind().is_trivia())?;
                (usize::from(first.text_range().start()) >= end)
                    .then_some((first.text_range().start(), node.text_range()))
            })
            .min_by_key(|(start, range)| (*start, std::cmp::Reverse(range.len())));
        if let Some((_, range)) = next {
            ranges.push(range);
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_search::structural::{Constraint, PatternOptions};
    use rustphp_semantic::php::db::MemorySource;
    use std::sync::Arc;
    #[test]
    fn native_inspection_filters_fixes_deletion_and_suppression() {
        let source = Arc::new(MemorySource::new());
        let path = Path::new("/inspect.php");
        source.insert(path, "<?php\nlegacy('π');\nlegacy(42);\n// noinspection StructuralSearchInspection\nlegacy('hidden');\n");
        let db = PhpDb::new(source);
        let mut options = PatternOptions {
            language: Some("php".into()),
            ..Default::default()
        };
        options.constraints.insert(
            "value".into(),
            Constraint {
                type_regex: Some("^string$".into()),
                ..Default::default()
            },
        );
        let rule = Template {
            name: "Remove legacy string calls".into(),
            pattern: "legacy($value$);".into(),
            replacement: String::new(),
            replace: true,
            options,
            inspection: true,
        };
        let problems = inspect(&db, path, &[rule], None);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].diagnostic.code, "StructuralSearchInspection");
        assert_eq!(problems[0].fixes[0].edits[0].1, "");
        assert_eq!(
            db.text(path).unwrap()[problems[0].diagnostic.range].to_string(),
            "legacy('π');"
        );
    }
}
