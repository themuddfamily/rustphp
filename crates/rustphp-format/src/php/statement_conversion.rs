//! Bounded modifier/brace conversions before whitespace layout. The verifier
//! compares control-flow ASTs modulo only single-statement body blocks and
//! modifier ordering; dangling-else ownership remains part of the fingerprint.
use super::*;
use std::collections::{BTreeMap, HashSet};

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}
fn control(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(
            N::IfStmt
                | N::ElseIfClause
                | N::ElseClause
                | N::ForStmt
                | N::ForeachStmt
                | N::WhileStmt
                | N::DoWhileStmt
        )
    )
}
fn statement(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(
            N::Block
                | N::AltBlock
                | N::ExprStmt
                | N::EchoStmt
                | N::IfStmt
                | N::ForStmt
                | N::ForeachStmt
                | N::WhileStmt
                | N::DoWhileStmt
                | N::SwitchStmt
                | N::BreakStmt
                | N::ContinueStmt
                | N::ReturnStmt
                | N::GlobalStmt
                | N::StaticVarStmt
                | N::UnsetStmt
                | N::DeclareStmt
                | N::TryStmt
                | N::GotoStmt
                | N::LabelStmt
                | N::EmptyStmt
                | N::FunctionDecl
                | N::ClassDecl
        )
    )
}
fn tokens(node: &PhpSyntaxNode) -> impl Iterator<Item = rustphp_syntax::php::PhpSyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia() && t.kind() != T::Whitespace)
}
pub(super) fn plain_modifiers(node: &PhpSyntaxNode) -> bool {
    kind(node) == Some(N::ModifierList)
        && node.children().next().is_none()
        && node
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .all(|t| {
                t.kind() == T::Whitespace
                    || matches!(
                        t.kind().token(),
                        Some(
                            T::Static
                                | T::Public
                                | T::Protected
                                | T::Private
                                | T::Final
                                | T::Abstract
                                | T::Readonly
                                | T::Var
                        )
                    )
            })
}
fn optional_block(node: &PhpSyntaxNode) -> bool {
    kind(node) == Some(N::Block)
        && node.parent().is_some_and(|p| control(&p))
        && node.children().count() == 1
}

/// Structural equivalence seam used only for these explicit conversions.
fn identity(node: &PhpSyntaxNode, out: &mut Vec<String>) {
    let flatten = optional_block(node);
    if !flatten {
        out.push(format!("({:?}", kind(node)));
    }
    if plain_modifiers(node) {
        let mut modifiers: Vec<_> = tokens(node).map(|t| t.text().to_string()).collect();
        modifiers.sort();
        out.extend(modifiers);
    } else {
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Node(child) => identity(&child, out),
                NodeOrToken::Token(token) => {
                    if token.kind().is_trivia() || token.kind() == T::Whitespace {
                        continue;
                    }
                    if flatten && matches!(token.kind().token(), Some(T::LBrace | T::RBrace)) {
                        continue;
                    }
                    out.push(format!("{:?}:{}", token.kind().token(), token.text()));
                }
            }
        }
    }
    if !flatten {
        out.push(")".into());
    }
}
fn equivalent(before: &PhpSyntaxNode, after: &PhpSyntaxNode) -> bool {
    let mut old = Vec::new();
    let mut new = Vec::new();
    identity(before, &mut old);
    identity(after, &mut new);
    let comments = |root: &PhpSyntaxNode| {
        root.descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| matches!(t.kind().token(), Some(T::Comment | T::DocComment)))
            .map(|t| t.text().to_string())
            .collect::<Vec<_>>()
    };
    old == new && comments(before) == comments(after)
}

pub(super) fn prepare(
    root: &PhpSyntaxNode,
    text: &str,
    style: &PhpStyle,
    range: Option<TextRange>,
) -> Result<Option<String>, PhpFormatError> {
    // Cross-language bodies and alternative syntax retain their existing form.
    if root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| {
            matches!(
                t.kind().token(),
                Some(T::InlineHtml | T::CloseTag | T::OpenTagWithEcho)
            )
        })
    {
        return Ok(None);
    }
    if root
        .descendants()
        .filter(|n| control(n) || plain_modifiers(n))
        .take(1025)
        .count()
        > 1024
    {
        return Ok(None);
    }
    let mut disabled = Vec::new();
    let mut start = None;
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if !matches!(token.kind().token(), Some(T::Comment | T::DocComment)) {
            continue;
        }
        if start.is_none() && token.text().contains("@formatter:off") {
            start = Some(token.text_range().start());
        }
        if let Some(begin) = start {
            if token.text().contains("@formatter:on") {
                disabled.push(TextRange::new(begin, token.text_range().end()));
                start = None;
            }
        }
    }
    if let Some(begin) = start {
        disabled.push(TextRange::new(begin, TextSize::of(text)));
    }
    let allowed = |span: TextRange| {
        range.is_none_or(|r| r.contains_range(span))
            && !disabled
                .iter()
                .any(|r| r.start() < span.end() && span.start() < r.end())
    };
    let mut replacements = Vec::new();
    let mut insertions: BTreeMap<TextSize, String> = BTreeMap::new();
    let mut bodies = HashSet::new();
    for node in root.descendants() {
        if plain_modifiers(&node) && allowed(node.text_range()) {
            let modifiers: Vec<_> = tokens(&node).collect();
            let static_index = modifiers.iter().position(|t| t.kind() == T::Static);
            let visibility = modifiers.iter().position(|t| {
                matches!(
                    t.kind().token(),
                    Some(T::Public | T::Protected | T::Private)
                )
            });
            if let (Some(s), Some(v)) = (static_index, visibility) {
                if (s < v) != style.flag("STATIC_BEFORE_VISIBILITY") {
                    replacements.push(PhpEdit {
                        range: modifiers[s].text_range(),
                        text: modifiers[v].text().to_string(),
                    });
                    replacements.push(PhpEdit {
                        range: modifiers[v].text_range(),
                        text: modifiers[s].text().to_string(),
                    });
                }
            }
        }
        if !control(&node) || !allowed(node.text_range()) {
            continue;
        }
        let key = match kind(&node) {
            Some(N::IfStmt | N::ElseIfClause | N::ElseClause) => "IF_BRACE_FORCE",
            Some(N::ForStmt | N::ForeachStmt) => "FOR_BRACE_FORCE",
            Some(N::WhileStmt) => "WHILE_BRACE_FORCE",
            _ => "DOWHILE_BRACE_FORCE",
        };
        let mode = style.choice(key);
        if mode == "never" {
            continue;
        }
        let Some(body) = node.children().find(statement) else {
            continue;
        };
        if kind(&node) == Some(N::ElseClause)
            && kind(&body) == Some(N::IfStmt)
            && style.flag("SPECIAL_ELSE_IF_TREATMENT")
        {
            continue;
        }
        if matches!(kind(&body), Some(N::Block | N::AltBlock)) || !bodies.insert(body.text_range())
        {
            continue;
        }
        let Some(first) = tokens(&body).next() else {
            continue;
        };
        let Some(last) = tokens(&body).last() else {
            continue;
        };
        let owner_start = tokens(&node)
            .next()
            .map_or(node.text_range().start(), |t| t.text_range().start());
        let header = &text[TextRange::new(owner_start, first.text_range().start())];
        let body_text = &text[TextRange::new(first.text_range().start(), last.text_range().end())];
        if mode == "if_multiline" && !header.contains('\n') && !body_text.contains('\n') {
            continue;
        }
        // Insert before the entire leading trivia, preserving declaration docs.
        let mut previous = first.prev_token();
        let mut open = first.text_range().start();
        while let Some(token) = previous {
            if !token.kind().is_trivia() && token.kind() != T::Whitespace {
                open = token.text_range().end();
                break;
            }
            previous = token.prev_token();
        }
        let mut close = last.text_range().end();
        let mut next = last.next_token();
        while let Some(token) = next {
            if token.kind() == T::Whitespace {
                if token.text().contains('\n') {
                    break;
                }
            } else if matches!(token.kind().token(), Some(T::Comment | T::DocComment)) {
                close = token.text_range().end();
                if token.text().contains('\n') || !token.text().starts_with("/*") {
                    break;
                }
            } else {
                break;
            }
            next = token.next_token();
        }
        let span = TextRange::new(open, close);
        if !allowed(span) {
            continue;
        }
        insertions.entry(open).or_default().push_str(" {");
        insertions.entry(close).or_default().push_str("\n}");
    }
    for (at, text) in insertions {
        replacements.push(PhpEdit {
            range: TextRange::empty(at),
            text,
        });
    }
    if replacements.is_empty() {
        return Ok(None);
    }
    replacements.sort_by_key(|e| (e.range.start(), e.range.end()));
    let converted = apply(text, &replacements);
    let after = check_syntax(&converted)?;
    if !equivalent(root, &after) {
        return Err(PhpFormatError::Unsafe(
            "control body or modifier conversion changed PHP semantics".into(),
        ));
    }
    Ok(Some(converted))
}

#[cfg(test)]
#[path = "statement_conversion_tests.rs"]
mod tests;
