//! Incremental re-parsing of PHP (roadmap §2.1 "Incremental re-parse").
//!
//! [`reparse`] turns the parse of `old_text` into the parse of `new_text`
//! after one edit. The result is always identical to `parse(new_text)`
//! (same green tree, same diagnostics); `reparse/tests.rs` checks this under
//! many random edits of real PHP files.
//!
//! 1. The tokens are re-lexed incrementally ([`PhpLexed::relex`]): only the
//!    region around the edit is scanned again.
//! 2. [`ReparseKind::Block`]: the innermost braced list around the edit — a
//!    `{ … }` statement block (function, method, closure, control-flow or
//!    nested block), a braced namespace or a class-like body — is re-parsed
//!    alone with the very loop the full parse uses for it, from its `{` to its
//!    `}`, and spliced into the old tree. This is exact because PHP's grammar
//!    parses the inside of these braces independently of what surrounds
//!    them: the list loop only looks at tokens between the braces and stops
//!    at the matching `}`. The attempt is abandoned (and an enclosing list
//!    tried) when the re-lexed tokens leave the braces, when the braces
//!    themselves changed, when the loop does not stop exactly at the final
//!    `}`, or when the nesting budget could be reached.
//! 3. [`ReparseKind::FileRun`]: a file-level statement run between two
//!    unchanged sibling guards. Both guards must parse identically, the lexer
//!    must resynchronize inside the run, and the run must be free of parser
//!    recovery. Unchanged siblings (including the guards) retain their greens.
//! 4. [`ReparseKind::FileTail`]: a file-level run from an unchanged sibling
//!    guard to the end of the file (typing at the end of a script). The end
//!    of the file is the run's other boundary: the run sees exactly the
//!    tokens the full parse sees from the guard on, so parser recovery inside
//!    it is allowed, provided every recovery of the old parse lay after the
//!    guard (an earlier one may depend on the whole file).
//! 5. [`ReparseKind::Full`]: otherwise, including unproven boundaries,
//!    lexical-state changes across guards, parser recovery and depth limits.

use std::sync::Arc;

use rowan::NodeOrToken;
use rustphp_core::{Diagnostic, TextRange, TextSize};

use super::lexer::PhpLexed;
use super::parser::{
    parse_file_run, parse_lexed, parse_statement_run, PhpParse, StatementList, MAX_DEPTH,
    MAX_TREE_DEPTH,
};
use super::syntax_kind::{PhpNodeKind as N, PhpSyntaxNode};
use super::token::PhpTokenKind as T;

pub use crate::reparse::diff_edit;

#[cfg(test)]
mod tests;

/// Which strategy [`reparse_with_kind`] used.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ReparseKind {
    /// Nothing changed.
    Unchanged,
    /// One braced list was re-parsed and spliced in.
    Block,
    /// A guarded file-level statement run was re-parsed.
    FileRun,
    /// The file-level statements from an unchanged guard to the end of the
    /// file were re-parsed.
    FileTail,
    /// The whole text was parsed again (after an incremental re-lex).
    Full,
}

/// Re-parses after `edit_range` of `old_text` (parsed as `old`) was
/// replaced by `inserted`, giving `new_text`. Equals `parse(new_text)`.
pub fn reparse(
    old: &PhpParse,
    old_text: &str,
    edit_range: TextRange,
    inserted: &str,
    new_text: &str,
) -> PhpParse {
    reparse_with_kind(old, old_text, edit_range, inserted, new_text).0
}

/// [`reparse`] for callers with both texts (the edit is derived by [`diff_edit`]).
pub fn reparse_text(old: &PhpParse, old_text: &str, new_text: &str) -> (PhpParse, ReparseKind) {
    let (range, inserted) = diff_edit(old_text, new_text);
    reparse_with_kind(old, old_text, range, inserted, new_text)
}

/// Like [`reparse`], also telling which strategy was taken.
pub fn reparse_with_kind(
    old: &PhpParse,
    old_text: &str,
    edit_range: TextRange,
    inserted: &str,
    new_text: &str,
) -> (PhpParse, ReparseKind) {
    let consistent = usize::from(edit_range.end()) <= old_text.len()
        && old_text.len() - usize::from(edit_range.len()) + inserted.len() == new_text.len()
        && usize::from(old.green().text_len()) == old_text.len()
        && new_text
            .get(usize::from(edit_range.start())..usize::from(edit_range.start()) + inserted.len())
            == Some(inserted);
    if !consistent {
        return (
            super::parse_with(new_text, old.lexed().options()),
            ReparseKind::Full,
        );
    }
    if &old_text[edit_range] == inserted {
        return (old.clone(), ReparseKind::Unchanged);
    }
    let inserted_len = TextSize::new(inserted.len() as u32);
    let (lexed, relexed) = old.lexed().relex(new_text, edit_range, inserted_len);
    if let Some(parse) = reparse_block(
        old,
        &lexed,
        relexed.clone(),
        edit_range,
        inserted_len,
        new_text,
    ) {
        return (parse, ReparseKind::Block);
    }
    if let Some(parse) = reparse_file_run(
        old,
        &lexed,
        relexed.clone(),
        edit_range,
        inserted_len,
        new_text,
    ) {
        return (parse, ReparseKind::FileRun);
    }
    if let Some(parse) = reparse_file_tail(old, &lexed, relexed, edit_range, new_text) {
        return (parse, ReparseKind::FileTail);
    }
    (parse_lexed(new_text, lexed), ReparseKind::Full)
}

/// Strategy 2: re-parse the innermost braced list containing the edit.
fn reparse_block(
    old: &PhpParse,
    lexed: &PhpLexed,
    relexed: std::ops::Range<usize>,
    edit: TextRange,
    inserted: TextSize,
    new_text: &str,
) -> Option<PhpParse> {
    let root = old.syntax_node();
    let delta = i64::from(u32::from(inserted)) - i64::from(u32::from(edit.len()));
    let shift = |offset: TextSize| TextSize::new((i64::from(u32::from(offset)) + delta) as u32);
    let tokens = lexed.tokens();
    let start = root.token_at_offset(edit.start()).left_biased()?;
    for list in start.parent_ancestors() {
        let Some((kind, list_kind)) = braced_list(&list) else {
            continue;
        };
        let (Some(open), Some(close)) = (
            brace(&list, T::LBrace, true),
            brace(&list, T::RBrace, false),
        ) else {
            continue;
        };
        // The edit must lie strictly between the braces.
        if edit.start() < open.end() || edit.end() > close.start() {
            continue;
        }
        let ancestors = list.ancestors().count();
        if ancestors * 8 >= MAX_DEPTH as usize || ancestors + 64 >= MAX_TREE_DEPTH {
            return None;
        }
        // The braces keep their positions in the new tokens: `{` before the
        // edit, `}` shifted by the edit.
        let first = tokens.partition_point(|t| t.range.start() < open.start());
        let new_close = shift(close.start());
        let last = tokens.partition_point(|t| t.range.start() < new_close);
        let (Some(o), Some(c)) = (tokens.get(first), tokens.get(last)) else {
            continue;
        };
        if o.kind != T::LBrace
            || o.range != open
            || c.kind != T::RBrace
            || c.range.start() != new_close
        {
            continue;
        }
        // Outside the braces the tokens must be the old ones: the re-lex
        // contract makes everything outside `relexed` identical (shifted
        // after the edit), so only re-scanned tokens beyond the braces are
        // compared.
        let old_tokens = old.tokens();
        let old_last = old_tokens.partition_point(|t| t.range.start() < close.start());
        let same_before =
            (relexed.start..first.min(relexed.end)).all(|i| old_tokens.get(i) == tokens.get(i));
        let same_after = (last + 1..relexed.end).all(|i| {
            let j = i - last + old_last;
            match (old_tokens.get(j), tokens.get(i)) {
                (Some(a), Some(b)) => {
                    a.kind == b.kind
                        && shift(a.range.start()) == b.range.start()
                        && a.range.len() == b.range.len()
                }
                _ => false,
            }
        });
        if !same_before || !same_after {
            continue;
        }
        let (green, errors, depth_used) =
            parse_statement_run(new_text, &tokens[first..=last], list_kind, kind)?;
        if depth_used as usize + ancestors * 8 >= MAX_DEPTH as usize
            || errors
                .iter()
                .any(|e| e.message.starts_with("too many nested"))
        {
            return None;
        }
        // Splice the list and the diagnostics.
        let new_root = list.replace_with(green);
        let mut parse_errors: Vec<Diagnostic> = old
            .parse_errors()
            .iter()
            .filter_map(|e| {
                // Errors up to the `{` (an empty one exactly at it comes
                // from before the list) and from the `}` on stay.
                if e.range.start() <= open.start() {
                    Some(e.clone())
                } else if e.range.start() >= close.end() {
                    let mut e = e.clone();
                    e.range = TextRange::new(shift(e.range.start()), shift(e.range.end()));
                    Some(e)
                } else {
                    None
                }
            })
            .collect();
        parse_errors.extend(errors);
        let parse = PhpParse::new(new_root, parse_errors, Arc::new(lexed.clone()));
        debug_assert_eq!(usize::from(parse.green().text_len()), new_text.len());
        return Some(parse);
    }
    None
}

/// A source-file loop has no inherited namespace or declaration state. Its
/// only context is token lookahead and the depth budget. Parse one unchanged
/// statement on either side of the edit to prove that no clause, expression,
/// attribute or recovery has crossed either boundary. Require a clean old
/// parse and a clean run: diagnostic recovery can otherwise depend on EOF or
/// tokens beyond the guard. Lexical diagnostics are supplied by the complete
/// incrementally re-lexed stream, exactly as with a full parse.
fn reparse_file_run(
    old: &PhpParse,
    lexed: &PhpLexed,
    relexed: std::ops::Range<usize>,
    edit: TextRange,
    inserted: TextSize,
    text: &str,
) -> Option<PhpParse> {
    if !old.parse_errors().is_empty() {
        return None;
    }
    let root = old.syntax_node();
    let children = root.children_with_tokens().collect::<Vec<_>>();
    let (left_index, left) = children.iter().enumerate().rev().find_map(|(i, child)| {
        let node = child.as_node()?;
        (node.text_range().end() <= edit.start()).then_some((i, node))
    })?;
    let (right_index, right) = children.iter().enumerate().find_map(|(i, child)| {
        let node = child.as_node()?;
        (node.text_range().start() >= edit.end() && i > left_index).then_some((i, node))
    })?;
    let start = left.text_range().start();
    let end = right.text_range().end();
    let delta = i64::from(u32::from(inserted)) - i64::from(u32::from(edit.len()));
    let shift = |offset: TextSize| -> Option<TextSize> {
        let value = i64::from(u32::from(offset)) + delta;
        Some(TextSize::new(u32::try_from(value).ok()?))
    };
    let new_end = shift(end)?;
    let tokens = lexed.tokens();
    let first = tokens.partition_point(|t| t.range.start() < start);
    let last = tokens.partition_point(|t| t.range.start() < new_end);
    // Re-lex's unchanged prefix/suffix guarantee the outside token stream.
    // A changed string/comment/tag/halt state escaping a guard is rejected.
    if first >= last
        || tokens.get(first)?.range.start() != start
        || tokens.get(last - 1)?.range.end() != new_end
        || relexed.start < first
        || relexed.end > last
    {
        return None;
    }
    let (run, errors, depth) = parse_file_run(text, &tokens[first..last]);
    if !errors.is_empty() || depth >= MAX_DEPTH || run.text_len() != new_end - start {
        return None;
    }
    let parsed = PhpSyntaxNode::new_root(run.clone());
    let first_node = parsed.children().next()?;
    let last_node = parsed.children().last()?;
    if first_node.text_range().start() != TextSize::new(0)
        || first_node.green() != left.green()
        || last_node.text_range().end() != run.text_len()
        || last_node.text_range().start() != shift(right.text_range().start())? - start
        || last_node.green() != right.green()
        || first_node == last_node
    {
        return None;
    }
    // Splice only the interior, preserving the original guard greens as well
    // as every node/token before and after them (including parent trivia).
    let count = run.children().len();
    let green = root.green().splice_children(
        left_index + 1..right_index,
        run.children()
            .skip(1)
            .take(count.checked_sub(2)?)
            .map(|c| c.to_owned()),
    );
    Some(PhpParse::new(green, Vec::new(), Arc::new(lexed.clone())))
}

/// Strategy 4: the file-level statements from the last unchanged sibling
/// before the edit (the guard) to the end of the file. The guard must parse
/// identically and no old parser diagnostic may lie before its end; the
/// run's own diagnostics (recovery included) are the full parse's from the
/// guard on, since the run reaches the same end of file.
fn reparse_file_tail(
    old: &PhpParse,
    lexed: &PhpLexed,
    relexed: std::ops::Range<usize>,
    edit: TextRange,
    text: &str,
) -> Option<PhpParse> {
    let root = old.syntax_node();
    let children = root.children_with_tokens().collect::<Vec<_>>();
    let (left_index, left) = children.iter().enumerate().rev().find_map(|(i, child)| {
        let node = child.as_node()?;
        (node.text_range().end() <= edit.start()).then_some((i, node))
    })?;
    let start = left.text_range().start();
    if old
        .parse_errors()
        .iter()
        .any(|error| error.range.start() < left.text_range().end())
    {
        return None;
    }
    let tokens = lexed.tokens();
    let first = tokens.partition_point(|t| t.range.start() < start);
    if first >= tokens.len() || tokens[first].range.start() != start || relexed.start < first {
        return None;
    }
    let (run, errors, depth) = parse_file_run(text, &tokens[first..]);
    let end = TextSize::new(text.len() as u32);
    if depth >= MAX_DEPTH || run.text_len() != end - start {
        return None;
    }
    let parsed = PhpSyntaxNode::new_root(run.clone());
    let first_node = parsed.children().next()?;
    if first_node.text_range().start() != TextSize::new(0) || first_node.green() != left.green() {
        return None;
    }
    // The guard itself parsed cleanly (its diagnostics would be the old ones).
    if errors
        .iter()
        .any(|error| error.range.start() < left.text_range().end())
    {
        return None;
    }
    let green = root.green().splice_children(
        left_index + 1..children.len(),
        run.children().skip(1).map(|c| c.to_owned()),
    );
    Some(PhpParse::new(green, errors, Arc::new(lexed.clone())))
}

/// The braced lists that can be re-parsed alone: node kind and loop.
fn braced_list(node: &PhpSyntaxNode) -> Option<(N, StatementList)> {
    match node.kind().node()? {
        N::Block => {
            let top = node.parent().is_some_and(|p| p.kind() == N::NamespaceDecl);
            Some((
                N::Block,
                if top {
                    StatementList::TopLevel
                } else {
                    StatementList::Inner
                },
            ))
        }
        N::MemberList => Some((N::MemberList, StatementList::Members)),
        _ => None,
    }
}

/// The range of the list's own opening (`first`) or closing brace.
fn brace(node: &PhpSyntaxNode, kind: T, first: bool) -> Option<TextRange> {
    let mut tokens = node
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia());
    let token = if first { tokens.next() } else { tokens.last() }?;
    (token.kind() == kind).then(|| token.text_range())
}
