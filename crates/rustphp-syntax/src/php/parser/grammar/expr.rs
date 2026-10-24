//! Expressions: a Pratt parser over Zend's precedence table
//! (`zend_language_parser.y`, PHP 8.5), plus the primary forms (variables,
//! names, literals, strings with interpolation, arrays, closures, `match`,
//! `new`, …) and the dereference chain (`->`, `?->`, `::`, `[]`, calls).

use super::super::{CompletedMarker, Parser, TokenSet};
use super::{block, decl, types};
use crate::php::syntax_kind::PhpNodeKind as N;
use crate::php::token::PhpTokenKind as T;

// Binding powers (higher binds tighter), from Zend's precedence table.
const BP_THROW: u8 = 1;
const BP_ARROW_FN: u8 = 2;
const BP_INCLUDE: u8 = 3;
const BP_LOGICAL_OR: u8 = 4;
const BP_LOGICAL_XOR: u8 = 5;
const BP_LOGICAL_AND: u8 = 6;
const BP_PRINT: u8 = 7;
const BP_YIELD: u8 = 8;
const BP_YIELD_FROM: u8 = 10;
const BP_ASSIGN: u8 = 11;
const BP_TERNARY: u8 = 12;
const BP_COALESCE: u8 = 13;
const BP_BOOLEAN_OR: u8 = 14;
const BP_BOOLEAN_AND: u8 = 15;
const BP_BIT_OR: u8 = 16;
const BP_BIT_XOR: u8 = 17;
const BP_BIT_AND: u8 = 18;
const BP_EQUALITY: u8 = 19;
const BP_COMPARISON: u8 = 20;
const BP_PIPE: u8 = 21;
const BP_CONCAT: u8 = 22;
const BP_SHIFT: u8 = 23;
const BP_ADDITIVE: u8 = 24;
const BP_MULTIPLICATIVE: u8 = 25;
const BP_NOT: u8 = 26;
const BP_INSTANCEOF: u8 = 27;
const BP_UNARY: u8 = 28;
const BP_POW: u8 = 29;
const BP_CLONE: u8 = 30;

/// Tokens where a missing expression is reported without consuming anything.
const EXPR_RECOVERY: TokenSet = TokenSet::new(&[
    T::Semicolon,
    T::RParen,
    T::RBracket,
    T::RBrace,
    T::LBrace,
    T::Comma,
    T::CloseTag,
    T::DoubleArrow,
    T::Colon,
    T::InlineHtml,
    T::EndIf,
    T::EndWhile,
    T::EndFor,
    T::EndForeach,
    T::EndSwitch,
    T::EndDeclare,
    T::Else,
    T::ElseIf,
    T::Case,
    T::Default,
    T::Function,
    T::Class,
    T::Abstract,
    T::Final,
    T::Interface,
    T::Trait,
    T::Enum,
    T::Public,
    T::Protected,
    T::Private,
    T::Return,
    T::If,
    T::While,
    T::For,
    T::Foreach,
    T::Switch,
    T::Try,
    T::Catch,
    T::Finally,
    T::Namespace,
    T::Use,
    T::Echo,
]);

/// Name tokens: `Foo`, `A\B`, `\A\B`, `namespace\A`.
pub(crate) const NAME_TOKENS: TokenSet = TokenSet::new(&[
    T::String,
    T::NameQualified,
    T::NameFullyQualified,
    T::NameRelative,
]);

/// Semi-reserved words: usable as identifiers after `->`, `::`, `function`
/// (methods), `const` (class constants) and in named arguments.
pub(crate) fn is_semi_reserved(kind: T) -> bool {
    kind.is_keyword() || matches!(kind, T::Exit)
}

/// Whether the current token can be an identifier (`T_STRING` or a
/// semi-reserved keyword).
pub(crate) fn at_identifier(p: &Parser<'_>) -> bool {
    p.current()
        .is_some_and(|k| k == T::String || is_semi_reserved(k))
}

pub(crate) fn nth_identifier(p: &Parser<'_>, n: usize) -> bool {
    p.nth(n)
        .is_some_and(|k| k == T::String || is_semi_reserved(k))
}

/// An `Identifier` node (declared or member name); reports an error when
/// the current token cannot be one.
pub(crate) fn identifier(p: &mut Parser<'_>) -> bool {
    if at_identifier(p) {
        let m = p.start();
        p.bump_any();
        m.complete(p, N::Identifier);
        true
    } else {
        p.error_expected("identifier");
        false
    }
}

/// A `Name` node for a class/function/constant reference (also `static`).
pub(crate) fn name(p: &mut Parser<'_>) -> bool {
    if p.at_ts(NAME_TOKENS) || p.at(T::Static) {
        let m = p.start();
        p.bump_any();
        m.complete(p, N::Name);
        true
    } else {
        p.error_expected("name");
        false
    }
}

/// A full expression.
pub(crate) fn expr(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    expr_bp(p, 0)
}

/// An expression whose operators all bind tighter than `min_bp`.
pub(crate) fn expr_bp(p: &mut Parser<'_>, min_bp: u8) -> Option<CompletedMarker> {
    if !p.enter() {
        recover_deep(p);
        return None;
    }
    let result = unary(p).map(|lhs| expr_continue(p, lhs, min_bp));
    p.leave();
    result
}

/// After too deep nesting: skip to a statement boundary.
fn recover_deep(p: &mut Parser<'_>) {
    if p.at_eof() {
        return;
    }
    let m = p.start();
    while !p.at_eof() && !p.at(T::Semicolon) && !p.at(T::CloseTag) {
        p.bump_any();
    }
    m.complete(p, N::Error);
}

/// Continues a binary/ternary/assignment chain after an operand `lhs`.
pub(crate) fn expr_continue(
    p: &mut Parser<'_>,
    mut lhs: CompletedMarker,
    min_bp: u8,
) -> CompletedMarker {
    while let Some(op) = p.current() {
        // Ternary: left-associative.
        if op == T::Question {
            if BP_TERNARY <= min_bp {
                break;
            }
            let m = lhs.precede(p);
            p.bump(T::Question);
            if !p.eat(T::Colon) {
                expr(p);
                p.expect(T::Colon);
            }
            expr_or_error(p, BP_TERNARY);
            lhs = m.complete(p, N::TernaryExpr);
            continue;
        }
        if op == T::InstanceOf {
            if BP_INSTANCEOF <= min_bp {
                break;
            }
            let m = lhs.precede(p);
            p.bump(T::InstanceOf);
            class_name_reference(p);
            lhs = m.complete(p, N::InstanceofExpr);
            continue;
        }
        let Some((bp, right_assoc)) = binary_bp(op) else {
            break;
        };
        if bp <= min_bp {
            break;
        }
        let m = lhs.precede(p);
        p.bump_any();
        let rhs_bp = if right_assoc { bp - 1 } else { bp };
        expr_or_error(p, rhs_bp);
        lhs = m.complete(p, N::BinaryExpr);
    }
    lhs
}

/// Binding power and associativity of an infix operator.
fn binary_bp(op: T) -> Option<(u8, bool)> {
    Some(match op {
        T::LogicalOr => (BP_LOGICAL_OR, false),
        T::LogicalXor => (BP_LOGICAL_XOR, false),
        T::LogicalAnd => (BP_LOGICAL_AND, false),
        T::Coalesce => (BP_COALESCE, true),
        T::BooleanOr => (BP_BOOLEAN_OR, false),
        T::BooleanAnd => (BP_BOOLEAN_AND, false),
        T::Bar => (BP_BIT_OR, false),
        T::Caret => (BP_BIT_XOR, false),
        T::AmpersandNotFollowedByVarOrVararg | T::AmpersandFollowedByVarOrVararg => {
            (BP_BIT_AND, false)
        }
        T::IsEqual | T::IsNotEqual | T::IsIdentical | T::IsNotIdentical | T::Spaceship => {
            (BP_EQUALITY, false)
        }
        T::Lt | T::Gt | T::IsSmallerOrEqual | T::IsGreaterOrEqual => (BP_COMPARISON, false),
        T::Pipe => (BP_PIPE, false),
        T::Dot => (BP_CONCAT, false),
        T::Sl | T::Sr => (BP_SHIFT, false),
        T::Plus | T::Minus => (BP_ADDITIVE, false),
        T::Star | T::Slash | T::Percent => (BP_MULTIPLICATIVE, false),
        T::Pow => (BP_POW, true),
        _ => return None,
    })
}

fn is_assign_op(kind: T) -> bool {
    matches!(
        kind,
        T::Eq
            | T::PlusEqual
            | T::MinusEqual
            | T::MulEqual
            | T::DivEqual
            | T::ConcatEqual
            | T::ModEqual
            | T::AndEqual
            | T::OrEqual
            | T::XorEqual
            | T::SlEqual
            | T::SrEqual
            | T::PowEqual
            | T::CoalesceEqual
    )
}

/// Node kinds that can be assigned to.
fn is_assignable(kind: N) -> bool {
    matches!(
        kind,
        N::Variable
            | N::VariableVariable
            | N::ArrayDimFetch
            | N::PropertyFetch
            | N::NullsafePropertyFetch
            | N::StaticPropertyFetch
            | N::ListExpr
            | N::ArrayExpr
            // `foo() = 1` parses (PHP rejects it when compiling).
            | N::FuncCall
            | N::MethodCall
            | N::NullsafeMethodCall
            | N::StaticCall
    )
}

/// An operand that must be present: reports "expected expression" otherwise.
pub(crate) fn expr_or_error(p: &mut Parser<'_>, min_bp: u8) -> Option<CompletedMarker> {
    let r = expr_bp(p, min_bp);
    if r.is_none() {
        // `unary` already reported.
    }
    r
}

/// Prefix operators: binding power of the operand and node kind.
fn prefix_op(kind: T) -> Option<(u8, N)> {
    Some(match kind {
        T::Bang => (BP_NOT, N::PrefixExpr),
        T::Tilde | T::Minus | T::Plus | T::At | T::Inc | T::Dec => (BP_UNARY, N::PrefixExpr),
        T::IntCast
        | T::DoubleCast
        | T::StringCast
        | T::ArrayCast
        | T::ObjectCast
        | T::BoolCast
        | T::UnsetCast
        | T::VoidCast => (BP_UNARY, N::CastExpr),
        T::Throw => (BP_THROW, N::ThrowExpr),
        T::Print => (BP_PRINT, N::PrintExpr),
        T::YieldFrom => (BP_YIELD_FROM, N::YieldFromExpr),
        T::Include | T::IncludeOnce | T::Require | T::RequireOnce => (BP_INCLUDE, N::IncludeExpr),
        _ => return None,
    })
}

/// A prefix-operator expression or a primary with its dereference chain,
/// followed by an assignment when one applies. Chains of prefix operators
/// (`!!~~-$a`) are parsed in a loop, without recursion.
fn unary(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let mut prefixes = Vec::new();
    while let Some((bp, node)) = p.current().and_then(prefix_op) {
        let m = p.start();
        p.bump_any();
        prefixes.push((m, bp, node));
    }
    let mut operand = unary_core(p);
    while let Some((m, bp, node)) = prefixes.pop() {
        if let Some(lhs) = operand {
            expr_continue(p, lhs, bp);
        }
        operand = Some(m.complete(p, node));
    }
    operand
}

fn unary_core(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let Some(kind) = p.current() else {
        p.error_expected("expression");
        return None;
    };
    match kind {
        T::Clone => clone_expr(p),
        T::Yield => {
            let m = p.start();
            p.bump(T::Yield);
            if at_expr_start(p) {
                expr_bp(p, BP_YIELD);
                if p.eat(T::DoubleArrow) {
                    expr_or_error(p, BP_YIELD);
                }
            }
            Some(m.complete(p, N::YieldExpr))
        }
        T::Function | T::Fn => Some(closure(p, None)),
        T::Static if matches!(p.nth(1), Some(T::Function | T::Fn)) => Some(closure(p, None)),
        T::Attribute => {
            let m = p.start();
            decl::attribute_groups(p);
            if p.at(T::Function) || p.at(T::Fn) || p.at(T::Static) {
                Some(closure(p, Some(m)))
            } else {
                p.error_expected("closure after attributes");
                Some(m.complete(p, N::Error))
            }
        }
        _ => {
            let primary = postfix(p)?;
            Some(maybe_assign(p, primary))
        }
    }
}

/// Whether the current token can start an expression (a bare `yield` is
/// followed by something that cannot: `yield * -1` is `(yield) * -1`).
fn at_expr_start(p: &Parser<'_>) -> bool {
    let Some(k) = p.current() else { return false };
    !(binary_bp(k).is_some() && !matches!(k, T::Plus | T::Minus)
        || is_assign_op(k)
        || matches!(
            k,
            T::Semicolon
                | T::RParen
                | T::RBracket
                | T::RBrace
                | T::Comma
                | T::CloseTag
                | T::Colon
                | T::DoubleArrow
                | T::Question
                | T::InstanceOf
                | T::ObjectOperator
                | T::NullsafeObjectOperator
                | T::DoubleColon
                | T::InlineHtml
        ))
}

/// `lhs = rhs` (and compound assignments) when `lhs` is assignable.
fn maybe_assign(p: &mut Parser<'_>, lhs: CompletedMarker) -> CompletedMarker {
    let Some(op) = p.current() else { return lhs };
    if !is_assign_op(op) || !is_assignable(lhs.kind()) {
        return lhs;
    }
    // `[$a, $b] = …`: an array literal used as a destructuring target.
    let m = lhs.precede(p);
    p.bump_any();
    if op == T::Eq
        && matches!(
            p.current(),
            Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
        )
    {
        // `$a = &$b`: the right side is a variable (Zend's
        // `variable '=' ampersand variable`), not a whole expression.
        p.bump_any();
        if !p.enter() {
            recover_deep(p);
        } else {
            postfix(p);
            p.leave();
        }
        return m.complete(p, N::AssignExpr);
    }
    expr_or_error(p, BP_ASSIGN - 1);
    m.complete(p, N::AssignExpr)
}

/// `clone $a` or, from PHP 8.5, `clone($a, ['p' => 1])`.
fn clone_expr(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let m = p.start();
    p.bump(T::Clone);
    // PHP 8.5 `clone($x, [...])`, `clone(...)`, `clone(object: $x)`,
    // `clone(?)`.
    let call_like = p.at(T::LParen)
        && (paren_has_top_level_comma(p)
            || p.nth_at(1, T::Ellipsis)
            || (p.nth_at(1, T::Question) && p.nth_at(2, T::RParen))
            || (nth_identifier(p, 1) && p.nth_at(2, T::Colon)));
    if call_like {
        arg_list(p);
    } else {
        expr_or_error(p, BP_CLONE);
    }
    Some(m.complete(p, N::CloneExpr))
}

/// Whether the parenthesis at the current token contains a top-level `,`.
fn paren_has_top_level_comma(p: &Parser<'_>) -> bool {
    let mut depth = 0usize;
    let mut n = 0;
    while let Some(k) = p.nth(n) {
        match k {
            T::LParen | T::LBracket | T::LBrace | T::CurlyOpen | T::DollarOpenCurlyBraces => {
                depth += 1
            }
            T::RParen | T::RBracket | T::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return false;
                }
            }
            T::Comma if depth == 1 => return true,
            T::Semicolon => return false,
            _ => {}
        }
        n += 1;
    }
    false
}

/// A primary expression followed by its dereference chain and postfix
/// `++`/`--`.
fn postfix(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let mut lhs = primary(p)?;
    while let Some(k) = p.current() {
        lhs = match k {
            T::LBracket => {
                let m = lhs.precede(p);
                p.bump(T::LBracket);
                if !p.at(T::RBracket) {
                    expr(p);
                }
                p.expect(T::RBracket);
                m.complete(p, N::ArrayDimFetch)
            }
            T::LBrace
                if matches!(
                    lhs.kind(),
                    N::Variable | N::ArrayDimFetch | N::PropertyFetch
                ) && !p.has_trivia_before_current() =>
            {
                // Legacy `$s{0}` string offset (removed in PHP 8).
                let m = lhs.precede(p);
                p.push_error("curly brace offset access is not supported since PHP 8.0; use []");
                p.bump(T::LBrace);
                expr(p);
                p.expect(T::RBrace);
                m.complete(p, N::ArrayDimFetch)
            }
            T::ObjectOperator | T::NullsafeObjectOperator => {
                let nullsafe = k == T::NullsafeObjectOperator;
                let m = lhs.precede(p);
                p.bump_any();
                member_name(p, false);
                if p.at(T::LParen) {
                    arg_list(p);
                    m.complete(
                        p,
                        if nullsafe {
                            N::NullsafeMethodCall
                        } else {
                            N::MethodCall
                        },
                    )
                } else {
                    m.complete(
                        p,
                        if nullsafe {
                            N::NullsafePropertyFetch
                        } else {
                            N::PropertyFetch
                        },
                    )
                }
            }
            T::DoubleColon => {
                let m = lhs.precede(p);
                p.bump(T::DoubleColon);
                static_member(p, m)
            }
            T::LParen => {
                let m = lhs.precede(p);
                arg_list(p);
                m.complete(p, N::FuncCall)
            }
            T::Inc | T::Dec => {
                let m = lhs.precede(p);
                p.bump_any();
                m.complete(p, N::PostfixExpr)
            }
            _ => break,
        };
    }
    Some(lhs)
}

/// After `X::`: `$var` (static property, or a call through it), `name`
/// (constant, `class`, or a static call), `{expr}`.
fn static_member(p: &mut Parser<'_>, m: super::super::Marker) -> CompletedMarker {
    match p.current() {
        Some(T::Variable) | Some(T::Dollar) => {
            simple_variable(p);
            if p.at(T::LParen) {
                arg_list(p);
                m.complete(p, N::StaticCall)
            } else {
                m.complete(p, N::StaticPropertyFetch)
            }
        }
        Some(T::LBrace) => {
            p.bump(T::LBrace);
            expr(p);
            p.expect(T::RBrace);
            if p.at(T::LParen) {
                arg_list(p);
                m.complete(p, N::StaticCall)
            } else {
                m.complete(p, N::ClassConstFetch)
            }
        }
        _ => {
            identifier(p);
            if p.at(T::LParen) {
                arg_list(p);
                m.complete(p, N::StaticCall)
            } else {
                m.complete(p, N::ClassConstFetch)
            }
        }
    }
}

/// A property/method name after `->`: identifier, `$var`, or `{expr}`.
fn member_name(p: &mut Parser<'_>, in_string: bool) {
    match p.current() {
        Some(T::Variable) | Some(T::Dollar) if !in_string => {
            simple_variable(p);
        }
        Some(T::LBrace) if !in_string => {
            let m = p.start();
            p.bump(T::LBrace);
            expr(p);
            p.expect(T::RBrace);
            m.complete(p, N::ParenExpr);
        }
        _ => {
            identifier(p);
        }
    }
}

/// `$a`, `$$a`, `${expr}`.
pub(crate) fn simple_variable(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    match p.current() {
        Some(T::Variable) => {
            let m = p.start();
            p.bump(T::Variable);
            Some(m.complete(p, N::Variable))
        }
        Some(T::Dollar) => {
            if !p.enter() {
                recover_deep(p);
                return None;
            }
            let m = p.start();
            p.bump(T::Dollar);
            if p.at(T::LBrace) {
                p.bump(T::LBrace);
                expr(p);
                p.expect(T::RBrace);
            } else if p.at(T::Variable) || p.at(T::Dollar) {
                simple_variable(p);
            } else {
                p.error_expected("variable");
            }
            p.leave();
            Some(m.complete(p, N::VariableVariable))
        }
        _ => {
            p.error_expected("variable");
            None
        }
    }
}

/// The class after `new` / `instanceof` (Zend's `class_name_reference`): a
/// name, `static`, `(expr)`, or a `new_variable` — a variable or
/// `Class::$prop` followed by `[…]`, `->prop`, `?->prop`, `::$prop` (no calls).
pub(crate) fn class_name_reference(p: &mut Parser<'_>) {
    let mut lhs = match p.current() {
        Some(T::LParen) => {
            let m = p.start();
            p.bump(T::LParen);
            expr(p);
            p.expect(T::RParen);
            m.complete(p, N::ParenExpr);
            return;
        }
        Some(T::Variable) | Some(T::Dollar) => match simple_variable(p) {
            Some(v) => v,
            None => return,
        },
        _ if p.at_ts(NAME_TOKENS) || p.at(T::Static) => {
            let m = p.start();
            p.bump_any();
            let name = m.complete(p, N::Name);
            if p.at(T::DoubleColon) && matches!(p.nth(1), Some(T::Variable | T::Dollar)) {
                let sm = name.precede(p);
                p.bump(T::DoubleColon);
                simple_variable(p);
                sm.complete(p, N::StaticPropertyFetch)
            } else {
                return;
            }
        }
        _ => {
            p.error_expected("class name");
            return;
        }
    };
    loop {
        lhs = match p.current() {
            Some(T::LBracket) => {
                let m = lhs.precede(p);
                p.bump(T::LBracket);
                if !p.at(T::RBracket) {
                    expr(p);
                }
                p.expect(T::RBracket);
                m.complete(p, N::ArrayDimFetch)
            }
            Some(k @ (T::ObjectOperator | T::NullsafeObjectOperator)) => {
                let m = lhs.precede(p);
                p.bump_any();
                member_name(p, false);
                m.complete(
                    p,
                    if k == T::NullsafeObjectOperator {
                        N::NullsafePropertyFetch
                    } else {
                        N::PropertyFetch
                    },
                )
            }
            Some(T::DoubleColon) if matches!(p.nth(1), Some(T::Variable | T::Dollar)) => {
                let m = lhs.precede(p);
                p.bump(T::DoubleColon);
                simple_variable(p);
                m.complete(p, N::StaticPropertyFetch)
            }
            _ => break,
        };
    }
}

/// `(…)` call arguments.
pub(crate) fn arg_list(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::LParen);
    if !p.enter() {
        recover_deep(p);
        m.complete(p, N::ArgList);
        return;
    }
    {
        while !p.at_eof() && !p.at(T::RParen) {
            p.step();
            if p.at_ts(TokenSet::new(&[T::Semicolon, T::RBrace, T::CloseTag])) {
                break;
            }
            argument(p);
            if !p.at(T::RParen) && !p.expect(T::Comma) {
                // `f(1 2)`: a missing comma; the next argument follows.
                if at_expr_start(p) && !p.at_ts(EXPR_RECOVERY) {
                    continue;
                }
                if !p.at_ts(EXPR_RECOVERY) {
                    p.error_and_bump("unexpected token in the argument list");
                    continue;
                }
                break;
            }
        }
    }
    p.leave();
    p.expect(T::RParen);
    m.complete(p, N::ArgList);
}

/// One argument: `expr`, `...expr`, `name: expr`, or a placeholder: `...`
/// (first-class callable / partial application), `?`, `name: ?`.
fn argument(p: &mut Parser<'_>) {
    let ends_arg = |p: &Parser<'_>, n: usize| matches!(p.nth(n), Some(T::Comma | T::RParen));
    let m = p.start();
    if p.at(T::Ellipsis) && ends_arg(p, 1) {
        p.bump(T::Ellipsis);
        m.complete(p, N::VariadicPlaceholder);
        return;
    }
    if p.at(T::Question) && ends_arg(p, 1) {
        p.bump(T::Question);
        m.complete(p, N::ArgPlaceholder);
        return;
    }
    if nth_identifier(p, 0) && p.nth_at(1, T::Colon) {
        identifier(p);
        p.bump(T::Colon);
        if p.at(T::Question) && ends_arg(p, 1) {
            p.bump(T::Question);
            m.complete(p, N::ArgPlaceholder);
            return;
        }
        expr(p);
    } else {
        // `...$spread` or a plain value.
        p.eat(T::Ellipsis);
        expr(p);
    }
    m.complete(p, N::Arg);
}

/// A primary expression (without its dereference chain).
fn primary(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let Some(kind) = p.current() else {
        p.error_expected("expression");
        return None;
    };
    let m = p.start();
    let node = match kind {
        T::Variable | T::Dollar => {
            m.abandon(p);
            return simple_variable(p);
        }
        T::LNumber
        | T::DNumber
        | T::ConstantEncapsedString
        | T::Line
        | T::File
        | T::Dir
        | T::ClassC
        | T::TraitC
        | T::MethodC
        | T::FuncC
        | T::NsC
        | T::PropertyC
        // An unterminated single-quoted string (the lexer reported it).
        | T::EncapsedAndWhitespace => {
            p.bump_any();
            N::Literal
        }
        T::DoubleQuote => {
            p.bump(T::DoubleQuote);
            encaps_list(p, T::DoubleQuote);
            p.expect(T::DoubleQuote);
            N::InterpolatedString
        }
        T::Backtick => {
            p.bump(T::Backtick);
            encaps_list(p, T::Backtick);
            p.expect(T::Backtick);
            N::ShellExec
        }
        T::StartHeredoc => {
            p.bump(T::StartHeredoc);
            encaps_list(p, T::EndHeredoc);
            p.expect(T::EndHeredoc);
            N::Heredoc
        }
        T::LBracket => {
            array_items(p, T::LBracket, T::RBracket);
            N::ArrayExpr
        }
        T::Array if p.nth_at(1, T::LParen) => {
            p.bump(T::Array);
            array_items(p, T::LParen, T::RParen);
            N::ArrayExpr
        }
        T::List => {
            p.bump(T::List);
            if p.at(T::LParen) {
                array_items(p, T::LParen, T::RParen);
            } else {
                p.error_expected("'('");
            }
            N::ListExpr
        }
        T::LParen => {
            if !p.enter() {
                m.abandon(p);
                recover_deep(p);
                return None;
            }
            p.bump(T::LParen);
            expr(p);
            p.expect(T::RParen);
            p.leave();
            N::ParenExpr
        }
        T::Isset => {
            p.bump(T::Isset);
            arg_list_strict(p);
            N::IssetExpr
        }
        T::Empty => {
            p.bump(T::Empty);
            arg_list_strict(p);
            N::EmptyExpr
        }
        T::Eval => {
            p.bump(T::Eval);
            arg_list_strict(p);
            N::EvalExpr
        }
        T::Exit => {
            p.bump(T::Exit);
            if p.at(T::LParen) {
                arg_list(p);
            }
            N::ExitExpr
        }
        T::New => {
            m.abandon(p);
            return Some(new_expr(p));
        }
        T::Match => {
            m.abandon(p);
            return Some(match_expr(p));
        }
        // `static::…`, `readonly(...)` (Zend's `T_READONLY argument_list`),
        // names, and `array::`/`callable::` (errors in PHP, parsed alike).
        T::Static if p.nth_at(1, T::DoubleColon) => {
            m.abandon(p);
            return Some(name_then(p));
        }
        T::Readonly if p.nth_at(1, T::LParen) => {
            m.abandon(p);
            return Some(name_then(p));
        }
        T::String | T::NameQualified | T::NameFullyQualified | T::NameRelative => {
            m.abandon(p);
            return Some(name_then(p));
        }
        T::Array | T::Callable if p.nth_at(1, T::DoubleColon) => {
            m.abandon(p);
            return Some(name_then(p));
        }
        _ => {
            m.abandon(p);
            if p.at_ts(EXPR_RECOVERY) {
                p.error_expected("expression");
            } else if kind.is_keyword() && p.nth_at(1, T::DoubleColon) {
                // A keyword misused as a class name: `list::foo()`.
                let n = p.start();
                p.error_and_bump(format!("unexpected {}", p.found()));
                n.abandon(p);
            } else {
                let found = p.found();
                p.error_and_bump(format!("expected expression, found {found}"));
            }
            return None;
        }
    };
    Some(m.complete(p, node))
}

/// A `Name` (the current token) and what follows it: `(` call, `::` member
/// (built by the postfix loop), or a constant fetch.
fn name_then(p: &mut Parser<'_>) -> CompletedMarker {
    let n = p.start();
    p.bump_any();
    let name = n.complete(p, N::Name);
    if p.at(T::LParen) {
        let m = name.precede(p);
        arg_list(p);
        m.complete(p, N::FuncCall)
    } else if p.at(T::DoubleColon) {
        // The postfix loop builds the static access from the bare name.
        name
    } else {
        let m = name.precede(p);
        m.complete(p, N::ConstFetch)
    }
}

/// `isset(…)`, `empty(…)`, `eval(…)` argument lists (plain expressions).
fn arg_list_strict(p: &mut Parser<'_>) {
    if p.at(T::LParen) {
        arg_list(p);
    } else {
        p.error_expected("'('");
    }
}

/// `[ … ]` / `( … )` array or list items.
fn array_items(p: &mut Parser<'_>, open: T, close: T) {
    p.bump(open);
    if !p.enter() {
        recover_deep(p);
        return;
    }
    while !p.at_eof() && !p.at(close) {
        p.step();
        if p.at(T::Comma) {
            // An empty slot (`[, $b] = …` / `list(, $b)`).
            p.bump(T::Comma);
            continue;
        }
        if p.at_ts(TokenSet::new(&[T::Semicolon, T::RBrace, T::CloseTag])) {
            break;
        }
        array_item(p);
        if p.at(close) {
            break;
        }
        if p.at(T::Eq) {
            p.error_and_bump("unexpected '=' in the array; did you mean '=>'?");
            expr(p);
            continue;
        }
        if !p.expect(T::Comma) {
            if p.at_ts(EXPR_RECOVERY) {
                break;
            }
            p.error_and_bump("unexpected token in the array");
        }
    }
    p.leave();
    p.expect(close);
}

/// `v`, `&v`, `...v`, `k => v`, `k => &v`, `list(…)`.
fn array_item(p: &mut Parser<'_>) {
    let m = p.start();
    if p.eat(T::Ellipsis) {
        expr(p);
    } else if at_ampersand(p) {
        p.bump_any();
        expr(p);
    } else {
        expr(p);
        if p.eat(T::DoubleArrow) {
            if at_ampersand(p) {
                p.bump_any();
            }
            expr(p);
        }
    }
    m.complete(p, N::ArrayItem);
}

pub(crate) fn at_ampersand(p: &Parser<'_>) -> bool {
    matches!(
        p.current(),
        Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
    )
}

/// The parts of an interpolated string up to `end` (not consumed).
fn encaps_list(p: &mut Parser<'_>, end: T) {
    while !p.at_eof() && !p.at(end) {
        p.step();
        match p.current() {
            Some(T::EncapsedAndWhitespace) => p.bump_any(),
            Some(T::Variable) => {
                let m = p.start();
                let v = p.start();
                p.bump(T::Variable);
                let mut var = v.complete(p, N::Variable);
                match p.current() {
                    Some(T::LBracket) => {
                        let d = var.precede(p);
                        p.bump(T::LBracket);
                        let o = p.start();
                        match p.current() {
                            Some(T::Minus) => {
                                p.bump(T::Minus);
                                p.expect(T::NumString);
                                o.complete(p, N::Literal);
                            }
                            Some(T::NumString | T::String) => {
                                p.bump_any();
                                o.complete(p, N::Literal);
                            }
                            Some(T::Variable) => {
                                p.bump(T::Variable);
                                o.complete(p, N::Variable);
                            }
                            _ => {
                                o.abandon(p);
                                p.error_expected("array offset");
                            }
                        }
                        p.expect(T::RBracket);
                        var = d.complete(p, N::ArrayDimFetch);
                    }
                    Some(k @ (T::ObjectOperator | T::NullsafeObjectOperator))
                        if p.nth_at(1, T::String) =>
                    {
                        let f = var.precede(p);
                        p.bump_any();
                        identifier(p);
                        var = f.complete(
                            p,
                            if k == T::NullsafeObjectOperator {
                                N::NullsafePropertyFetch
                            } else {
                                N::PropertyFetch
                            },
                        );
                    }
                    _ => {}
                }
                let _ = var;
                m.complete(p, N::StringInterpolation);
            }
            Some(T::CurlyOpen) => {
                let m = p.start();
                p.bump(T::CurlyOpen);
                expr(p);
                p.expect(T::RBrace);
                m.complete(p, N::StringInterpolation);
            }
            Some(T::DollarOpenCurlyBraces) => {
                let m = p.start();
                p.bump(T::DollarOpenCurlyBraces);
                if p.at(T::StringVarname) {
                    let v = p.start();
                    p.bump(T::StringVarname);
                    let var = v.complete(p, N::Variable);
                    if p.at(T::LBracket) {
                        let d = var.precede(p);
                        p.bump(T::LBracket);
                        expr(p);
                        p.expect(T::RBracket);
                        d.complete(p, N::ArrayDimFetch);
                    }
                } else {
                    expr(p);
                }
                p.expect(T::RBrace);
                m.complete(p, N::StringInterpolation);
            }
            _ => {
                let found = p.found();
                p.error_and_bump(format!("unexpected {found} in a string"));
            }
        }
    }
}

/// `new …`
fn new_expr(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump(T::New);
    let anonymous = match p.current() {
        Some(T::Class) => true,
        Some(T::Attribute) => true,
        Some(T::Readonly | T::Final | T::Abstract) => {
            let mut n = 0;
            while matches!(p.nth(n), Some(T::Readonly | T::Final | T::Abstract)) {
                n += 1;
            }
            p.nth_at(n, T::Class)
        }
        _ => false,
    };
    if anonymous {
        decl::anonymous_class(p);
    } else {
        class_name_reference(p);
        if p.at(T::LParen) {
            arg_list(p);
        }
    }
    m.complete(p, N::NewExpr)
}

/// `match (x) { a, b => c, default => d }`
fn match_expr(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump(T::Match);
    p.expect(T::LParen);
    expr(p);
    p.expect(T::RParen);
    let arms = p.start();
    if p.expect(T::LBrace) {
        while !p.at_eof() && !p.at(T::RBrace) {
            p.step();
            let arm = p.start();
            if p.at(T::Default) {
                p.bump(T::Default);
                p.eat(T::Comma);
            } else {
                loop {
                    p.step();
                    expr(p);
                    if !p.eat(T::Comma) || p.at(T::DoubleArrow) {
                        break;
                    }
                }
            }
            if p.expect(T::DoubleArrow) {
                expr(p);
            }
            arm.complete(p, N::MatchArm);
            if !p.at(T::RBrace) && !p.expect(T::Comma) {
                if p.at_ts(TokenSet::new(&[T::Semicolon, T::CloseTag])) || p.at_eof() {
                    break;
                }
                p.error_and_bump("unexpected token in the match arms");
            }
        }
        p.expect(T::RBrace);
    }
    arms.complete(p, N::MatchArmList);
    m.complete(p, N::MatchExpr)
}

/// `[static] function [&] (params) [use (…)] [: type] { … }` or
/// `[static] fn [&] (params) [: type] => expr`, after optional attributes
/// (already parsed into `m`).
pub(crate) fn closure(p: &mut Parser<'_>, m: Option<super::super::Marker>) -> CompletedMarker {
    let m = m.unwrap_or_else(|| p.start());
    p.eat(T::Static);
    let arrow = p.at(T::Fn);
    p.bump_any(); // `function` / `fn`
    if at_ampersand(p) {
        p.bump_any();
    }
    decl::param_list(p);
    if !arrow && p.at(T::Use) {
        let u = p.start();
        p.bump(T::Use);
        p.expect(T::LParen);
        while !p.at_eof() && !p.at(T::RParen) {
            p.step();
            let c = p.start();
            if at_ampersand(p) {
                p.bump_any();
            }
            if !p.expect(T::Variable) {
                c.abandon(p);
                break;
            }
            c.complete(p, N::ClosureUse);
            if !p.at(T::RParen) && !p.expect(T::Comma) {
                break;
            }
        }
        p.expect(T::RParen);
        u.complete(p, N::ClosureUseList);
    }
    types::return_type(p);
    if arrow {
        p.expect(T::DoubleArrow);
        expr_or_error(p, BP_ARROW_FN);
        m.complete(p, N::ArrowFunction)
    } else {
        block(p);
        m.complete(p, N::Closure)
    }
}
