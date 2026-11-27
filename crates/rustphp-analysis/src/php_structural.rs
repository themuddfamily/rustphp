//! Saved PHP structural templates share native diagnostic/profile/quick-fix handling.
use crate::inspections::{Problem, QuickFix};
use rustphp_core::{CancellationToken, Diagnostic, TextRange};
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
    let php_rules: Vec<&Template> = rules
        .iter()
        .filter(|rule| rule.inspection && rule.options.language.as_deref() == Some("php"))
        .take(128)
        .collect();
    // No rules (the usual case): nothing to search, and no suppression
    // comments to find in the whole file.
    if php_rules.is_empty() || cancellation.is_some_and(CancellationToken::is_cancelled) {
        return Vec::new();
    }
    let Some(text) = db.text(path) else {
        return Vec::new();
    };
    // The database's cached parse of this text (else a parse of it).
    let parse = db
        .parse(path)
        .filter(|parse| usize::from(parse.syntax_node().text_range().len()) == text.len())
        .unwrap_or_else(|| rustphp_syntax::php::parse(&text));
    let suppressed = suppressions(&text, &parse.syntax_node());
    let mut problems = Vec::new();
    for rule in php_rules {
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
                    rule.inspection_severity(),
                    "StructuralSearchInspection",
                    rule.inspection_message(),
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
fn suppressions(text: &str, root: &rustphp_syntax::php::PhpSyntaxNode) -> Vec<TextRange> {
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
    use rustphp_core::Severity;
    use rustphp_search::structural::{Constraint, PatternOptions};
    use rustphp_semantic::php::db::MemorySource;
    use std::sync::Arc;

    /// `tests/fixtures/php-structural/<name>.{php,json,expected}`: the saved
    /// library is run as an inspection over the PHP file and the problems are
    /// compared line by line (`line:column Code [Severity] message [=> fix]`).
    #[test]
    fn saved_library_fixture_reports_subtype_count_filters_severity_and_messages() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/php-structural");
        let text = std::fs::read_to_string(fixtures.join("subtype_rules.php")).unwrap();
        let rules =
            rustphp_search::structural::load_library(&fixtures.join("subtype_rules.json")).unwrap();
        assert_eq!(rules.len(), 4);
        let source = Arc::new(MemorySource::new());
        let path = Path::new("/subtype_rules.php");
        source.insert(path, &text);
        let db = PhpDb::new(source);
        let mut problems = inspect(&db, path, &rules, None);
        problems.sort_by_key(|problem| {
            (
                problem.diagnostic.range.start(),
                problem.diagnostic.message.clone(),
            )
        });
        let actual: Vec<String> = problems
            .iter()
            .map(|problem| {
                let start = usize::from(problem.diagnostic.range.start());
                let line = text[..start].matches('\n').count() + 1;
                let column = start - text[..start].rfind('\n').map_or(0, |i| i + 1) + 1;
                let fix = problem
                    .fixes
                    .first()
                    .map(|fix| format!(" => {}", fix.edits[0].1))
                    .unwrap_or_default();
                format!(
                    "{line}:{column} {} [{:?}] {}{fix}",
                    problem.diagnostic.code,
                    problem.diagnostic.severity,
                    problem.diagnostic.message
                )
            })
            .collect();
        let expected = std::fs::read_to_string(fixtures.join("subtype_rules.expected"))
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(actual.join("\n"), expected.trim_end());
    }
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
            severity: Some(Severity::Warning),
            message: "Legacy string call".into(),
        };
        let problems = inspect(&db, path, &[rule], None);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].diagnostic.code, "StructuralSearchInspection");
        assert_eq!(problems[0].diagnostic.severity, Severity::Warning);
        assert_eq!(problems[0].diagnostic.message, "Legacy string call");
        assert_eq!(problems[0].fixes[0].edits[0].1, "");
        assert_eq!(
            db.text(path).unwrap()[problems[0].diagnostic.range].to_string(),
            "legacy('π');"
        );
    }
}
