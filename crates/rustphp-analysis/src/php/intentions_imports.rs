//! Comment-preserving `use` block rewrites (split a group `use`, group
//! single statements, optimize imports). Comments are assigned by source
//! position: a comment on the line where a statement/clause ends trails it;
//! a comment on its own line leads the next statement/clause. Nothing is
//! dropped: comments that belong to no clause are emitted after the block.
use super::*;

/// A statement or group clause with the comments attached to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Commented {
    pub(super) leading: Vec<String>,
    pub(super) text: String,
    pub(super) trailing: Option<String>,
    /// The source range the item and its comments occupy (whole lines of
    /// leading comments; through the trailing comment).
    pub(super) range: TextRange,
}

impl Commented {
    /// The item on one line with its trailing comment, preceded by its
    /// leading comment lines, each indented by `indent`.
    pub(super) fn render(&self, indent: &str) -> String {
        let mut out = String::new();
        for comment in &self.leading {
            out.push_str(indent);
            out.push_str(comment);
            out.push('\n');
        }
        out.push_str(indent);
        out.push_str(&self.text);
        if let Some(trailing) = &self.trailing {
            out.push(' ');
            out.push_str(trailing);
        }
        out
    }
}

fn comment_tokens(scope: &PhpSyntaxNode, within: TextRange) -> Vec<PhpSyntaxToken> {
    scope
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .filter(|token| {
            matches!(token.kind().token(), Some(T::Comment | T::DocComment))
                && within.contains_range(token.text_range())
        })
        .collect()
}

/// Attaches the comments of `scope` between `block.start()` and the end of
/// the last item's line to `items` (significant ranges, in source order).
/// `barriers` are ranges of other statements: a comment never crosses one to
/// lead a later item. Returns one entry per item plus the orphan comments.
pub(super) fn attach_comments(
    text: &str,
    scope: &PhpSyntaxNode,
    from: Option<TextSize>,
    items: &[(TextRange, String)],
    barriers: &[TextRange],
) -> (Vec<Commented>, Vec<String>) {
    let Some(first) = items.first() else {
        return (Vec::new(), Vec::new());
    };
    let from = from.unwrap_or(first.0.start()).min(first.0.start());
    let last_end = usize::from(items.last().map_or(first.0, |i| i.0).end());
    let line_end = text[last_end..]
        .find('\n')
        .map_or(text.len(), |i| last_end + i);
    let within = TextRange::new(from, TextSize::from(line_end as u32));
    let mut out: Vec<Commented> = items
        .iter()
        .map(|(range, text)| Commented {
            text: text.clone(),
            range: *range,
            ..Default::default()
        })
        .collect();
    let mut orphans = Vec::new();
    for comment in comment_tokens(scope, within) {
        let range = comment.text_range();
        if items.iter().any(|(r, _)| r.contains_range(range)) {
            continue;
        }
        let same_line = |from: TextSize, to: TextSize| {
            from <= to && !text[usize::from(from)..usize::from(to)].contains('\n')
        };
        if let Some(index) = items
            .iter()
            .rposition(|(r, _)| same_line(r.end(), range.start()))
        {
            let item = &mut out[index];
            item.trailing = Some(match item.trailing.take() {
                Some(existing) => format!("{existing} {}", comment.text().trim_end()),
                None => comment.text().trim_end().to_string(),
            });
            item.range = TextRange::new(item.range.start(), range.end());
            continue;
        }
        let crossing = |r: &TextRange| {
            barriers
                .iter()
                .any(|b| b.start() >= range.end() && b.end() <= r.start())
        };
        match items
            .iter()
            .position(|(r, _)| r.start() > range.end() && !crossing(r))
        {
            Some(index) => {
                let item = &mut out[index];
                let line_start = text[..usize::from(range.start())]
                    .rfind('\n')
                    .map_or(0, |i| i + 1);
                if text[line_start..usize::from(range.start())]
                    .trim()
                    .is_empty()
                {
                    item.leading.push(comment.text().trim_end().to_string());
                    if item.leading.len() == 1 {
                        item.range =
                            TextRange::new(TextSize::from(line_start as u32), item.range.end());
                    }
                } else {
                    orphans.push(comment.text().trim_end().to_string());
                }
            }
            None => orphans.push(comment.text().trim_end().to_string()),
        }
    }
    (out, orphans)
}

/// The group clauses of a group `use`, with their comments.
pub(super) fn group_clauses(
    text: &str,
    decl: &ast::UseDecl,
    group: &ast::GroupUse,
) -> (Vec<(ast::UseClause, Commented)>, Vec<String>) {
    let clauses: Vec<ast::UseClause> = group.clauses().collect();
    let items: Vec<(TextRange, String)> = clauses
        .iter()
        .map(|clause| trimmed(clause.syntax()))
        .collect();
    let (commented, orphans) = attach_comments(
        text,
        decl.syntax(),
        Some(decl.syntax().text_range().start()),
        &items,
        &[],
    );
    (clauses.into_iter().zip(commented).collect(), orphans)
}

/// The `use` statements of `scope` (in source order) with their comments;
/// statements of other kinds are barriers.
pub(super) fn statements(
    text: &str,
    scope: &PhpSyntaxNode,
    uses: &[PhpSyntaxNode],
) -> (Vec<Commented>, Vec<String>) {
    let items: Vec<(TextRange, String)> = uses.iter().map(trimmed).collect();
    let barriers: Vec<TextRange> = scope
        .children()
        .filter(|child| kind(child) != Some(N::UseDecl))
        .map(|child| trimmed(&child).0)
        .collect();
    attach_comments(text, scope, None, &items, &barriers)
}

/// The whole-line range of `item` (from the newline before its first line
/// to the end of its trailing comment), for deleting it.
pub(super) fn line_range(text: &str, item: &Commented) -> TextRange {
    let start = usize::from(item.range.start());
    let line_start = text[..start].rfind('\n').unwrap_or(start);
    TextRange::new(TextSize::from(line_start as u32), item.range.end())
}
