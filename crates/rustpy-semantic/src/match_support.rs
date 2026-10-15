//! Pure, bounded syntactic coverage for an unchanged canonical finite Literal parameter.
//! This first slice handles integer Literal domains. It never calls inference.
use crate::{db::FileInfo, scope::BindingKind};
use rustpy_syntax::{
    ast::{self, AstNode},
    SyntaxKind, SyntaxNode,
};
use std::collections::BTreeSet;

pub fn pattern_at(file: &FileInfo, range: rustpy_core::TextRange) -> Option<SyntaxNode> {
    {
        let element = file.parse.syntax_node().covering_element(range);
        element.as_node().cloned().or_else(|| element.parent())?
    }
    .ancestors()
    .take(32)
    .find(|node| node.text_range() == range && node.kind().is_pattern())
}

pub fn integer_pattern(node: &SyntaxNode) -> Option<i64> {
    if node.kind() != SyntaxKind::MATCH_VALUE_PATTERN
        || node.text_range().len() > rustpy_core::TextSize::new(64)
    {
        return None;
    }
    let tokens: Vec<_> = node
        .children_with_tokens()
        .filter_map(|item| item.into_token())
        .filter(|token| !token.kind().is_trivia())
        .take(3)
        .collect();
    let text = match tokens.as_slice() {
        [number] if number.kind() == SyntaxKind::INT_NUMBER => number.text().to_owned(),
        [sign, number]
            if sign.kind() == SyntaxKind::MINUS && number.kind() == SyntaxKind::INT_NUMBER =>
        {
            format!("-{}", number.text())
        }
        _ => return None,
    };
    text.parse().ok()
}

/// Coverage after each case, only when the remaining domain is proven empty.
/// Unknown guards, patterns, annotations, mutations, sizes and aliases decline.
pub fn finite_integer_coverage(
    file: &FileInfo,
    statement: &ast::MatchStmt,
    canonical_literal: impl Fn(&str) -> bool,
) -> Option<Vec<bool>> {
    if !member_source_stable(file, "Literal") {
        return None;
    }
    let ast::Expr::Name(subject) = statement.subject()?.unparen() else {
        return None;
    };
    if !subject_name_stable(file, &subject.name_text()) {
        return None;
    }
    let scope = file.scopes.scope_at(subject.text_range().start());
    let ids = file.scopes.resolve(scope, &subject.name_text())?;
    if ids.len() != 1 {
        return None;
    }
    let binding = file.scopes.binding(ids[0]);
    if binding.kind != BindingKind::Param {
        return None;
    }
    let range = binding.annotation?;
    if range.len() > rustpy_core::TextSize::new(4096) {
        return None;
    }
    let root = file.parse.syntax_node();
    let element = root.covering_element(range);
    let node = element
        .as_node()
        .cloned()
        .or_else(|| element.parent())?
        .ancestors()
        .take(32)
        .find(|node| node.text_range() == range && ast::Expr::can_cast(node.kind()))?;
    let ast::Expr::Subscript(annotation) = ast::Expr::cast(node)?.unparen() else {
        return None;
    };
    let ast::Expr::Name(head) = annotation.object()?.unparen() else {
        return None;
    };
    let imports = file.scopes.resolve(
        file.scopes.scope_at(head.text_range().start()),
        &head.name_text(),
    )?;
    if imports.len() != 1 {
        return None;
    }
    let BindingKind::Import(import) = &file.scopes.binding(imports[0]).kind else {
        return None;
    };
    if import.level != 0
        || import.name.as_deref() != Some("Literal")
        || !matches!(import.module.as_str(), "typing" | "typing_extensions")
        || !canonical_literal(import.module.as_str())
    {
        return None;
    }
    let index = annotation.index()?;
    let values = if index.kind() == SyntaxKind::SLICE_LIST {
        // Comma-separated annotation arguments are a SLICE_LIST, not an Expr.
        // Keep every child and decline malformed/slice shapes instead of silently
        // filtering them into a smaller, apparently exhaustive domain.
        index
            .children()
            .take(33)
            .map(ast::Expr::cast)
            .collect::<Option<Vec<_>>>()?
    } else {
        match ast::Expr::cast(index)?.unparen() {
            ast::Expr::Tuple(tuple) => tuple.elements().take(33).collect::<Vec<_>>(),
            other => vec![other],
        }
    };
    if values.is_empty() || values.len() > 32 {
        return None;
    }
    let mut remaining = BTreeSet::new();
    for value in values {
        let ast::Expr::Literal(value) = value else {
            return None;
        };
        if value.kind() != Some(SyntaxKind::INT_NUMBER)
            || value.text_range().len() > rustpy_core::TextSize::new(64)
        {
            return None;
        }
        remaining.insert(value.syntax().text().to_string().parse::<i64>().ok()?);
    }
    let cases: Vec<_> = statement.cases().take(65).collect();
    if cases.len() > 64 {
        return None;
    }
    let mut output = Vec::new();
    for case in cases {
        let pattern = case.pattern()?;
        let known_true = case.guard().is_none() || case.guard().is_some_and(|guard| {
            matches!(guard.unparen(), ast::Expr::Literal(literal) if literal.kind() == Some(SyntaxKind::TRUE_KW))
        });
        if known_true {
            if let Some(value) = integer_pattern(&pattern) {
                remaining.remove(&value);
            } else if matches!(
                pattern.kind(),
                SyntaxKind::MATCH_WILDCARD_PATTERN | SyntaxKind::MATCH_CAPTURE_PATTERN
            ) {
                remaining.clear();
            }
        }
        output.push(remaining.is_empty());
    }
    Some(output)
}

/// Bounded explicit member-retirement refusal. Unknown/oversized source cannot
/// certify a stored builtin/type-form member. False positives only lose proof.
pub fn member_source_stable(file: &FileInfo, member: &str) -> bool {
    if file.text.len() > 1024 * 1024 {
        return false;
    }
    let mut count = 0usize;
    for node in file.parse.syntax_node().descendants() {
        count += 1;
        if count > 4096 {
            return false;
        }
        let targets = match ast::Stmt::cast(node) {
            Some(ast::Stmt::Assign(assign)) => assign.targets(),
            Some(ast::Stmt::AugAssign(assign)) => assign.target().into_iter().collect(),
            Some(ast::Stmt::AnnAssign(assign)) if assign.value().is_some() => {
                assign.target().into_iter().collect()
            }
            Some(ast::Stmt::Del(delete)) => delete.targets(),
            _ => continue,
        };
        let mut work = targets;
        let mut target_count = 0usize;
        while let Some(target) = work.pop() {
            target_count += 1;
            if target_count > 256 {
                return false;
            }
            match target.unparen() {
                ast::Expr::Attribute(attribute) if attribute.attr_text() == member => return false,
                ast::Expr::Tuple(tuple) => work.extend(tuple.elements().take(257)),
                ast::Expr::List(list) => work.extend(list.elements().take(257)),
                _ => {}
            }
            if work.len() > 256 {
                return false;
            }
        }
    }
    true
}

/// A pattern describes the acquired subject, not a name rebound by a guard.
/// Any visible same-name store (including nested global/nonlocal writers)
/// retires current-name projection. This deliberately admits fewer proofs.
pub fn subject_name_stable(file: &FileInfo, name: &str) -> bool {
    if file.text.len() > 1024 * 1024 || file.scopes.bindings.len() > 4096 {
        return false;
    }
    !file.scopes.bindings.iter().any(|binding| {
        binding.name == name
            && matches!(
                binding.kind,
                BindingKind::Assignment
                    | BindingKind::AugAssignment
                    | BindingKind::Walrus
                    | BindingKind::For
                    | BindingKind::With
                    | BindingKind::Except
                    | BindingKind::Del
                    | BindingKind::MatchCapture
                    | BindingKind::Function
                    | BindingKind::Class
                    | BindingKind::Import(_)
                    | BindingKind::Global
                    | BindingKind::Nonlocal
            )
    })
}
