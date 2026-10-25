//! Small CST helpers shared by the PHP refactorings.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

pub(crate) fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

pub(crate) fn tkind(token: &PhpSyntaxToken) -> T {
    token.kind().token().unwrap_or(T::BadCharacter)
}

pub(crate) fn parent_kind(token: &PhpSyntaxToken) -> Option<N> {
    token.parent().and_then(|p| kind(&p))
}

/// Significant (non-trivia) tokens of a node.
pub(crate) fn sig_tokens(node: &PhpSyntaxNode) -> impl Iterator<Item = PhpSyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia() && t.kind() != T::Whitespace)
}

/// The range of a node without leading/trailing trivia.
pub(crate) fn trimmed_range(node: &PhpSyntaxNode) -> TextRange {
    let mut tokens = sig_tokens(node);
    let Some(first) = tokens.next() else {
        return node.text_range();
    };
    let last = tokens.last().unwrap_or_else(|| first.clone());
    TextRange::new(first.text_range().start(), last.text_range().end())
}

/// Function-like nodes that open a variable scope (arrow functions do not).
pub(crate) fn is_scope(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::PropertyHook)
    )
}

/// The innermost variable scope containing a node (the root for top-level
/// code).
pub(crate) fn scope_of(node: &PhpSyntaxNode) -> PhpSyntaxNode {
    node.ancestors()
        .find(is_scope)
        .unwrap_or_else(|| node.ancestors().last().expect("root"))
}

/// Offset of the start of the line containing `offset`.
pub(crate) fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |i| i + 1)
}

/// The indentation of the line containing `offset`.
pub(crate) fn indent_at(text: &str, offset: usize) -> String {
    let start = line_start(text, offset);
    text[start..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// One indentation unit guessed from the file (4 spaces by default).
pub(crate) fn indent_unit(text: &str) -> String {
    for line in text.lines() {
        if line.starts_with('\t') {
            return "\t".into();
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        if spaces > 0 && !line.trim().is_empty() && !line.trim_start().starts_with('*') {
            return " ".repeat(spaces.min(8));
        }
    }
    "    ".into()
}

pub(crate) fn range(start: usize, end: usize) -> TextRange {
    TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32))
}

/// The statement node (child of a block / file) containing `node`.
pub(crate) fn statement_of(node: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    node.ancestors().find(|n| {
        n.parent().is_some_and(|p| {
            matches!(
                kind(&p),
                Some(N::Block | N::SourceFile | N::AltBlock | N::CaseClause)
            )
        }) && !matches!(kind(n), Some(N::CaseClause))
    })
}

/// Deletion range of a whole statement line(s): from the line start to
/// after the line break when the statement is alone on its lines.
pub(crate) fn statement_deletion(text: &str, node: &PhpSyntaxNode) -> TextRange {
    let r = trimmed_range(node);
    let start = usize::from(r.start());
    let end = usize::from(r.end());
    let ls = line_start(text, start);
    let before_blank = text[ls..start].trim().is_empty();
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    let after_blank = text[end..line_end].trim().is_empty();
    if before_blank && after_blank {
        let mut end = (line_end + 1).min(text.len());
        // A blank line on both sides: drop one of them too.
        let prev_blank = ls >= 1
            && text[..ls - 1]
                .rsplit('\n')
                .next()
                .is_some_and(|l| l.trim().is_empty())
            && ls >= 2;
        let next_end = text[end..].find('\n').map(|i| end + i + 1);
        if let Some(next_end) = next_end {
            if prev_blank && text[end..next_end].trim().is_empty() {
                end = next_end;
            }
        }
        range(ls, end)
    } else {
        r
    }
}

/// Whether an expression text needs parentheses when substituted into
/// another expression.
pub(crate) fn needs_parens(expr: &PhpSyntaxNode) -> bool {
    !matches!(
        kind(expr),
        Some(
            N::Variable
                | N::Literal
                | N::ConstFetch
                | N::ClassConstFetch
                | N::FuncCall
                | N::MethodCall
                | N::NullsafeMethodCall
                | N::StaticCall
                | N::PropertyFetch
                | N::NullsafePropertyFetch
                | N::StaticPropertyFetch
                | N::ArrayDimFetch
                | N::ArrayExpr
                | N::ParenExpr
                | N::InterpolatedString
                | N::Name
                | N::IssetExpr
                | N::EmptyExpr
        )
    )
}

/// Binding strength of a binary / ternary / assignment expression (higher
/// binds tighter); `None` for atoms.
pub(crate) fn precedence(node: &PhpSyntaxNode) -> Option<u8> {
    let op = || {
        node.children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| !t.kind().is_trivia() && t.kind() != T::Whitespace)
            .map(|t| tkind(&t))
    };
    Some(match kind(node)? {
        N::AssignExpr => 1,
        N::TernaryExpr => 2,
        N::BinaryExpr => match op()? {
            T::LogicalOr => 0,
            T::LogicalXor => 0,
            T::LogicalAnd => 0,
            T::Coalesce => 3,
            T::BooleanOr => 4,
            T::BooleanAnd => 5,
            T::Bar => 6,
            T::Caret => 7,
            T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg => 8,
            T::IsEqual | T::IsNotEqual | T::IsIdentical | T::IsNotIdentical | T::Spaceship => 9,
            T::Lt | T::Gt | T::IsSmallerOrEqual | T::IsGreaterOrEqual => 10,
            T::Dot => 11,
            T::Sl | T::Sr => 12,
            T::Plus | T::Minus => 13,
            T::Star | T::Slash | T::Percent => 14,
            T::Pow => 16,
            T::Pipe => 3,
            _ => 3,
        },
        N::InstanceofExpr => 15,
        N::PrefixExpr | N::CastExpr => 15,
        _ => return None,
    })
}

/// Whether `value` must be parenthesized when it replaces `usage`.
pub(crate) fn needs_parens_at(value: &PhpSyntaxNode, usage: &PhpSyntaxNode) -> bool {
    if !needs_parens(value) {
        return false;
    }
    let Some(parent) = usage.parent() else {
        return false;
    };
    match kind(&parent) {
        Some(
            N::Arg
            | N::ArrayItem
            | N::ExprStmt
            | N::ReturnStmt
            | N::EchoStmt
            | N::ParenExpr
            | N::MatchArm,
        ) => false,
        Some(N::AssignExpr) if parent.first_child().as_ref() != Some(usage) => false,
        Some(N::BinaryExpr) => match (precedence(value), precedence(&parent)) {
            (Some(v), Some(p)) => {
                let left = parent.first_child().as_ref() == Some(usage);
                v < p || v == p && !left || v == p && p == 16
            }
            _ => true,
        },
        _ => true,
    }
}

/// Expression node kinds.
pub(crate) fn is_expr(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(
            N::Variable
                | N::VariableVariable
                | N::ParenExpr
                | N::Literal
                | N::InterpolatedString
                | N::Heredoc
                | N::ShellExec
                | N::ConstFetch
                | N::ArrayExpr
                | N::ListExpr
                | N::ArrayDimFetch
                | N::PropertyFetch
                | N::NullsafePropertyFetch
                | N::StaticPropertyFetch
                | N::ClassConstFetch
                | N::FuncCall
                | N::MethodCall
                | N::NullsafeMethodCall
                | N::StaticCall
                | N::NewExpr
                | N::CloneExpr
                | N::InstanceofExpr
                | N::TernaryExpr
                | N::BinaryExpr
                | N::PrefixExpr
                | N::PostfixExpr
                | N::CastExpr
                | N::AssignExpr
                | N::Closure
                | N::ArrowFunction
                | N::MatchExpr
                | N::ThrowExpr
                | N::YieldExpr
                | N::YieldFromExpr
                | N::PrintExpr
                | N::IssetExpr
                | N::EmptyExpr
                | N::IncludeExpr
                | N::EvalExpr
                | N::ExitExpr
        )
    )
}

/// The enclosing class-like declaration.
pub(crate) fn enclosing_class(node: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    node.ancestors().find(|n| {
        matches!(
            kind(n),
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl | N::AnonymousClass)
        )
    })
}

/// The first direct child token of a kind.
pub(crate) fn child_token(node: &PhpSyntaxNode, k: T) -> Option<PhpSyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| tkind(t) == k)
}

/// The name token of a declaration (`Identifier` child).
pub(crate) fn decl_name(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    node.children()
        .find(|c| kind(c) == Some(N::Identifier))
        .and_then(|id| sig_tokens(&id).next())
}

/// The namespace declared at the top of a file (the first one).
pub(crate) fn file_namespace(root: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    root.children().find(|c| kind(c) == Some(N::NamespaceDecl))
}

/// Whether a variable token is a real variable (not a property
/// declaration or a static property name).
pub(crate) fn is_variable_use(token: &PhpSyntaxToken) -> bool {
    match token.parent() {
        Some(p) => match kind(&p) {
            Some(N::PropertyItem) => false,
            Some(N::Variable) => !p.parent().is_some_and(|pp| {
                kind(&pp) == Some(N::StaticPropertyFetch) && pp.first_child().as_ref() != Some(&p)
            }),
            _ => true,
        },
        None => false,
    }
}
