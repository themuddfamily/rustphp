//! Expand statically known literal argument packs without executing PHP.
use super::*;
use rustphp_syntax::php::ast::{self, PhpAstNode};
type Arguments = Vec<(Option<String>, String)>;

fn pure(node: &PhpSyntaxNode, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    match kind(node) {
        Some(N::Literal) => sig_tokens(node).all(|token| {
            matches!(
                tkind(&token),
                T::LNumber | T::DNumber | T::ConstantEncapsedString
            )
        }),
        Some(N::ConstFetch) => matches!(
            node.text().to_string().trim().to_ascii_lowercase().as_str(),
            "null" | "true" | "false"
        ),
        Some(N::PrefixExpr) => {
            sig_tokens(node)
                .next()
                .is_some_and(|token| matches!(tkind(&token), T::Plus | T::Minus))
                && node
                    .children()
                    .filter(super::super::syntax::is_expr)
                    .all(|child| pure(&child, depth + 1))
        }
        Some(N::ParenExpr) => node
            .children()
            .filter(super::super::syntax::is_expr)
            .all(|child| pure(&child, depth + 1)),
        Some(N::ArrayExpr) => ast::ArrayExpr::cast(node.clone()).is_some_and(|array| {
            array.items().all(|item| {
                !item.by_ref()
                    && !item.is_spread()
                    && item.key().is_none_or(|key| pure(key.syntax(), depth + 1))
                    && item
                        .value()
                        .is_some_and(|value| pure(value.syntax(), depth + 1))
            })
        }),
        _ => false,
    }
}

pub(super) fn read(list: &PhpSyntaxNode, text: &str) -> Result<Arguments, String> {
    let mut out = Vec::new();
    for arg in list.children().filter_map(ast::Arg::cast) {
        if out.len() > 256 {
            return Err("The argument pack exceeds the refactoring limit".into());
        }
        let value = arg.value().ok_or("The argument value is incomplete")?;
        if !arg.is_spread() {
            out.push((
                arg.name().map(|name| name.name()),
                text[trimmed_range(value.syntax())].into(),
            ));
            continue;
        }
        if arg
            .syntax()
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
            .any(|token| token.kind().token().is_some_and(|kind| kind.is_comment()))
        {
            return Err(
                "An unpacked argument contains comments that need manual preservation".into(),
            );
        }
        let mut node = value.syntax().clone();
        while kind(&node) == Some(N::ParenExpr) {
            node = node
                .children()
                .find(super::super::syntax::is_expr)
                .ok_or("The argument pack is incomplete")?;
        }
        let array = ast::ArrayExpr::cast(node)
            .ok_or("The unpacked argument list is not statically known")?;
        let mut named = std::collections::HashSet::new();
        for item in array.items() {
            if out.len() >= 256 || item.is_spread() || item.by_ref() {
                return Err("Nested or reference argument unpacking needs manual review".into());
            }
            let value = item
                .value()
                .filter(|value| pure(value.syntax(), 0))
                .ok_or("Unpacked values with runtime evaluation need manual review")?;
            let name = match item.key() {
                None => None,
                Some(key) => {
                    let written = text[trimmed_range(key.syntax())].trim();
                    if written.len() < 2
                        || !matches!(written.as_bytes()[0], b'\'' | b'"')
                        || written.as_bytes().last() != written.as_bytes().first()
                    {
                        return Err("Unpacked numeric or computed keys need manual review".into());
                    }
                    let name = &written[1..written.len() - 1];
                    if !is_identifier(name) || !named.insert(name.to_string()) {
                        return Err(
                            "Unpacked named keys must be unique plain parameter names".into()
                        );
                    }
                    Some(name.to_string())
                }
            };
            out.push((name, text[trimmed_range(value.syntax())].into()));
        }
    }
    Ok(out)
}
