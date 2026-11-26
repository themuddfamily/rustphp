//! Redundant code and code smells (roadmap "Redundant / code smell (P4)"):
//! redundant casts, `?? null` on a call, unnecessary fully qualified names,
//! parentheses around a returned value, `else` after an exiting branch,
//! `isset() && isset()` chains, single-element `array_push()`, `count()` in
//! a loop condition, `in_array()` without the strict flag, and nested
//! ternaries without parentheses.

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::PhpType;
use rustphp_syntax::php::ast::{self, Expr, PhpAstNode, Stmt};
use rustphp_syntax::php::{PhpSyntaxNode, PhpTokenKind as T};

use super::registry::*;
use super::{first_token, kind, name_text, Cx, N};

/// The text of `node` without leading/trailing trivia.
pub(super) fn trimmed(node: &PhpSyntaxNode) -> (TextRange, String) {
    let tokens: Vec<_> = node
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia())
        .collect();
    match (tokens.first(), tokens.last()) {
        (Some(first), Some(last)) => {
            let range = TextRange::new(first.text_range().start(), last.text_range().end());
            let start = node.text_range().start();
            let text = node.text().to_string();
            let from = usize::from(range.start() - start);
            let to = usize::from(range.end() - start);
            (range, text[from..to].to_string())
        }
        _ => (node.text_range(), node.text().to_string()),
    }
}

/// The leading whitespace of the line containing `offset`.
pub(super) fn line_indent(text: &str, offset: TextSize) -> String {
    let at = usize::from(offset).min(text.len());
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    text[start..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn exits(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::ReturnStmt(_) | Stmt::BreakStmt(_) | Stmt::ContinueStmt(_) => true,
        Stmt::ExprStmt(e) => matches!(e.expr(), Some(Expr::ThrowExpr(_) | Expr::ExitExpr(_))),
        _ => false,
    }
}

impl Cx<'_> {
    pub(super) fn smells(&mut self, node: &PhpSyntaxNode) {
        match kind(node) {
            Some(N::CastExpr) => self.redundant_cast(node),
            Some(N::BinaryExpr) => {
                self.redundant_coalesce(node);
                self.isset_chain(node);
            }
            Some(N::Name) => self.unnecessary_fqn(node),
            Some(N::ReturnStmt) => self.return_parentheses(node),
            Some(N::IfStmt) => self.redundant_else(node),
            Some(N::FuncCall) => self.call_smells(node),
            Some(N::ForStmt | N::WhileStmt) => self.count_in_loop(node),
            Some(N::TernaryExpr) => self.nested_ternary(node),
            _ => {}
        }
    }

    fn redundant_cast(&mut self, node: &PhpSyntaxNode) {
        let Some(cast) = ast::CastExpr::cast(node.clone()) else {
            return;
        };
        let (Some(op), Some(operand)) = (cast.op(), cast.operand()) else {
            return;
        };
        let Some(ty) = self.type_of(operand.syntax()) else {
            return;
        };
        // Literal/range refinements retain the same runtime scalar kind.
        // Compare that kind without discarding the original array facts below.
        let scalar = ty.base_type();
        let same = match op.kind().token() {
            Some(T::IntCast) => scalar == PhpType::Int,
            Some(T::DoubleCast) => scalar == PhpType::Float,
            Some(T::StringCast) => scalar == PhpType::String,
            Some(T::BoolCast) => matches!(scalar, PhpType::Bool | PhpType::True | PhpType::False),
            Some(T::ArrayCast) => matches!(
                ty,
                PhpType::Collection(_) | PhpType::Array { .. } | PhpType::Shape(_)
            ),
            _ => false,
        };
        // Only for values whose type is certain: literals, typed parameters
        // and locals are inferred precisely; PHPDoc-typed values may lie.
        let certain = matches!(
            kind(operand.syntax()),
            Some(N::Literal | N::InterpolatedString | N::ArrayExpr | N::CastExpr)
        ) || (kind(operand.syntax()) == Some(N::ConstFetch)
            && matches!(
                operand
                    .syntax()
                    .text()
                    .to_string()
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "true" | "false" | "null" | "\\true" | "\\false" | "\\null"
            ))
            || (kind(operand.syntax()) == Some(N::BinaryExpr)
                && ast::BinaryExpr::cast(operand.syntax().clone())
                    .and_then(|b| b.op())
                    .is_some_and(|o| o.kind().token() == Some(T::Dot)));
        if same && certain {
            let cast_kind = match op.kind().token() {
                Some(T::IntCast) => "int",
                Some(T::DoubleCast) => "float",
                Some(T::StringCast) => "string",
                Some(T::BoolCast) => "bool",
                Some(T::ArrayCast) => "array",
                _ => return,
            };
            let (_, text) = trimmed(operand.syntax());
            let range = node.text_range();
            self.fix(
                REDUNDANT_CAST,
                op.text_range(),
                format!("Redundant cast: the value is already '{cast_kind}'"),
                "Remove the cast",
                vec![(range, text)],
            );
        }
    }

    fn redundant_coalesce(&mut self, node: &PhpSyntaxNode) {
        let Some(binary) = ast::BinaryExpr::cast(node.clone()) else {
            return;
        };
        if binary.op().map(|o| o.kind().token()) != Some(Some(T::Coalesce)) {
            return;
        }
        let (Some(lhs), Some(rhs)) = (binary.lhs(), binary.rhs()) else {
            return;
        };
        let null = matches!(&rhs, Expr::ConstFetch(c) if c.name().is_some_and(|n| name_text(n.syntax()).eq_ignore_ascii_case("null")));
        let call = matches!(
            lhs,
            Expr::FuncCall(_) | Expr::MethodCall(_) | Expr::StaticCall(_) | Expr::NewExpr(_)
        );
        if null && call {
            let (_, text) = trimmed(lhs.syntax());
            self.fix(
                REDUNDANT_NULL_COALESCE,
                TextRange::new(lhs.syntax().text_range().end(), node.text_range().end()),
                "'?? null' is redundant: the left side is never undefined".into(),
                "Remove '?? null'",
                vec![(node.text_range(), text)],
            );
        }
    }

    fn unnecessary_fqn(&mut self, node: &PhpSyntaxNode) {
        let Some(token) = first_token(node) else {
            return;
        };
        if token.kind().token() != Some(T::NameFullyQualified) {
            return;
        }
        let Some(parent) = node.parent() else { return };
        let class_context = matches!(
            kind(&parent),
            Some(
                N::NewExpr
                    | N::StaticCall
                    | N::ClassConstFetch
                    | N::StaticPropertyFetch
                    | N::InstanceofExpr
                    | N::NamedType
                    | N::NameList
                    | N::ExtendsClause
                    | N::ImplementsClause
            )
        );
        if !class_context || node.ancestors().any(|a| kind(&a) == Some(N::UseDecl)) {
            return;
        }
        let written = token.text().to_string();
        let fqn = written.trim_start_matches('\\');
        let short = fqn.rsplit('\\').next().unwrap_or(fqn);
        if short == fqn {
            // `\Exception` in a namespace: needed unless imported; the reference IDE keeps it.
            return;
        }
        let names = self.names(node);
        if names.resolve_class_name(short).eq_ignore_ascii_case(fqn) {
            self.fix(
                UNNECESSARY_FQN,
                token.text_range(),
                format!("Unnecessary fully qualified name: '{short}' already refers to '{fqn}'"),
                &format!("Replace with '{short}'"),
                vec![(token.text_range(), short.to_string())],
            );
        }
    }

    fn return_parentheses(&mut self, node: &PhpSyntaxNode) {
        let Some(expr) = ast::ReturnStmt::cast(node.clone()).and_then(|r| r.expr()) else {
            return;
        };
        let Expr::ParenExpr(paren) = &expr else {
            return;
        };
        let Some(inner) = paren.syntax().children().next() else {
            return;
        };
        let (_, text) = trimmed(&inner);
        self.fix(
            UNNECESSARY_PARENTHESES,
            paren.syntax().text_range(),
            "Unnecessary parentheses".into(),
            "Remove the parentheses",
            vec![(paren.syntax().text_range(), text)],
        );
    }

    fn redundant_else(&mut self, node: &PhpSyntaxNode) {
        let Some(stmt) = ast::IfStmt::cast(node.clone()) else {
            return;
        };
        if stmt.is_alternative() || stmt.else_ifs().next().is_some() {
            return;
        }
        let Some(else_clause) = stmt.else_clause() else {
            return;
        };
        let Some(then) = node.children().find_map(ast::Block::cast) else {
            return;
        };
        if !then.statements().last().is_some_and(|s| exits(&s)) {
            return;
        }
        let Some(body) = else_clause.syntax().children().find_map(ast::Block::cast) else {
            return;
        };
        let Some(else_kw) = ast::token(else_clause.syntax(), T::Else) else {
            return;
        };
        // The block's inner text, dedented one level.
        let block_text = body.syntax().text().to_string();
        let inner = block_text
            .trim()
            .strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .unwrap_or("")
            .trim_matches('\n')
            .trim_end();
        let indent = line_indent(self.text, node.text_range().start());
        let mut lines = Vec::new();
        for line in inner.lines() {
            let stripped = line
                .strip_prefix(&format!("{indent}    "))
                .or_else(|| line.strip_prefix(&format!("{indent}\t")))
                .map(|l| format!("{indent}{l}"))
                .unwrap_or_else(|| line.to_string());
            lines.push(stripped);
        }
        let replacement = if lines.iter().all(|l| l.trim().is_empty()) {
            String::new()
        } else {
            format!("\n{}", lines.join("\n"))
        };
        let range = TextRange::new(
            then.syntax().text_range().end(),
            else_clause.syntax().text_range().end(),
        );
        self.fix(
            REDUNDANT_ELSE,
            else_kw.text_range(),
            "Redundant 'else': the 'if' branch always exits".into(),
            "Remove 'else' and unwrap its block",
            vec![(range, replacement)],
        );
    }

    fn isset_chain(&mut self, node: &PhpSyntaxNode) {
        let Some(binary) = ast::BinaryExpr::cast(node.clone()) else {
            return;
        };
        if binary.op().map(|o| o.kind().token()) != Some(Some(T::BooleanAnd)) {
            return;
        }
        let (Some(Expr::IssetExpr(a)), Some(Expr::IssetExpr(b))) = (binary.lhs(), binary.rhs())
        else {
            return;
        };
        let args = |e: &ast::IssetExpr| {
            let (_, text) = trimmed(e.syntax());
            text.trim()
                .strip_prefix("isset")
                .map(|t| t.trim())
                .and_then(|t| t.strip_prefix('('))
                .and_then(|t| t.strip_suffix(')'))
                .map(|t| t.trim().trim_end_matches(',').to_string())
        };
        let (Some(x), Some(y)) = (args(&a), args(&b)) else {
            return;
        };
        self.fix(
            ISSET_CHAIN,
            node.text_range(),
            "'isset(…) && isset(…)' can be merged".into(),
            "Merge into one 'isset()'",
            vec![(node.text_range(), format!("isset({x}, {y})"))],
        );
    }

    fn call_smells(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            return;
        };
        let Some(name) = call.name() else { return };
        let lower = name_text(name.syntax())
            .trim_start_matches('\\')
            .to_ascii_lowercase();
        let Some(args) = call.args() else { return };
        let list: Vec<ast::Arg> = args.args().collect();
        if list.iter().any(|a| a.is_spread() || a.name().is_some()) {
            return;
        }
        match lower.as_str() {
            "array_push" if list.len() == 2 => {
                let statement = node.parent().is_some_and(|p| kind(&p) == Some(N::ExprStmt));
                if !statement {
                    return;
                }
                let (Some(array), Some(value)) = (list[0].value(), list[1].value()) else {
                    return;
                };
                let (_, array) = trimmed(array.syntax());
                let (_, value) = trimmed(value.syntax());
                self.fix(
                    ARRAY_PUSH_SINGLE,
                    name.syntax().text_range(),
                    "'array_push()' with one element: '$array[] = …' is simpler and faster".into(),
                    "Replace with '[] ='",
                    vec![(node.text_range(), format!("{array}[] = {value}"))],
                );
            }
            "in_array" | "array_search" if list.len() == 2 => {
                let close = ast::token(args.syntax(), T::RParen);
                let edits = close
                    .map(|c| {
                        vec![(
                            TextRange::empty(c.text_range().start()),
                            ", true".to_string(),
                        )]
                    })
                    .unwrap_or_default();
                self.fix(
                    IN_ARRAY_STRICT,
                    name.syntax().text_range(),
                    format!("'{lower}()' compares loosely; pass 'true' as the strict flag"),
                    "Add 'true' (strict comparison)",
                    edits,
                );
            }
            _ => {}
        }
    }

    fn count_in_loop(&mut self, node: &PhpSyntaxNode) {
        let condition = if kind(node) == Some(N::WhileStmt) {
            // The condition is the first child that is not the loop body.
            node.children()
                .find(|c| !matches!(kind(c), Some(N::Block | N::AltBlock)))
        } else {
            node.children()
                .filter(|c| kind(c) == Some(N::ForExprList))
                .nth(1)
        };
        let Some(condition) = condition else {
            return;
        };
        for call in condition.descendants().filter_map(ast::FuncCall::cast) {
            let Some(name) = call.name() else { continue };
            let lower = name_text(name.syntax())
                .trim_start_matches('\\')
                .to_ascii_lowercase();
            if lower != "count" && lower != "sizeof" {
                continue;
            }
            // The counted array must not change inside the loop.
            let Some(arg) = call
                .args()
                .and_then(|a| a.args().next())
                .and_then(|a| a.value())
            else {
                continue;
            };
            let (_, counted) = trimmed(arg.syntax());
            let body_changes = node.children().any(|c| {
                matches!(kind(&c), Some(N::Block | N::ExprStmt | N::AltBlock))
                    && c.descendants().any(|d| {
                        (kind(&d) == Some(N::AssignExpr)
                            && d.first_child()
                                .is_some_and(|t| trimmed(&t).1.starts_with(counted.as_str())))
                            || (kind(&d) == Some(N::FuncCall)
                                && d.text().to_string().contains(counted.as_str()))
                            || kind(&d) == Some(N::UnsetStmt)
                    })
            });
            if !body_changes {
                self.problem(
                    COUNT_IN_LOOP,
                    call.syntax().text_range(),
                    format!(
                        "'{lower}()' is evaluated on every iteration; compute it before the loop"
                    ),
                );
            }
        }
    }

    fn nested_ternary(&mut self, node: &PhpSyntaxNode) {
        let Some(ternary) = ast::TernaryExpr::cast(node.clone()) else {
            return;
        };
        let parts = ternary.parts();
        let outer_short = ternary.is_short();
        let nested = |e: &Expr| match e {
            Expr::TernaryExpr(inner) => !(outer_short && inner.is_short()),
            _ => false,
        };
        let first = parts.first();
        let last = if parts.len() > 1 { parts.last() } else { None };
        if first.is_some_and(nested) || last.is_some_and(nested) {
            self.problem(
                NESTED_TERNARY,
                node.text_range(),
                "Nested ternary operators need explicit parentheses (a fatal error since PHP 8.0)"
                    .into(),
            );
        }
    }
}

#[cfg(test)]
#[path = "smells_cast_tests.rs"]
mod cast_tests;
