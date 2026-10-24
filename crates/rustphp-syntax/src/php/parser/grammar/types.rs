//! Type declarations: `?T`, unions, intersections and DNF types
//! (`(A&B)|null`), `static`, `array`, `callable` and named types.

use super::super::Parser;
use super::expr::NAME_TOKENS;
use crate::php::syntax_kind::PhpNodeKind as N;
use crate::php::token::PhpTokenKind as T;

/// Whether the current token can start a type.
pub(crate) fn at_type_start(p: &Parser<'_>) -> bool {
    p.at_ts(NAME_TOKENS)
        || matches!(
            p.current(),
            Some(T::Question | T::Array | T::Callable | T::Static | T::LParen)
        )
}

/// `: T` of a function, method, closure or hook.
pub(crate) fn return_type(p: &mut Parser<'_>) {
    if !p.at(T::Colon) {
        return;
    }
    let m = p.start();
    p.bump(T::Colon);
    type_expr(p);
    m.complete(p, N::ReturnType);
}

/// A full type expression.
pub(crate) fn type_expr(p: &mut Parser<'_>) {
    if p.at(T::Question) {
        let m = p.start();
        p.bump(T::Question);
        single_type(p);
        m.complete(p, N::NullableType);
        return;
    }
    let first = p.start();
    let first_is_group = p.at(T::LParen);
    union_element(p);
    match p.current() {
        Some(T::Bar) => {
            while p.eat(T::Bar) {
                union_element(p);
            }
            first.complete(p, N::UnionType);
        }
        Some(T::AmpersandNotFollowedByVarOrVararg) if !first_is_group => {
            while p.at(T::AmpersandNotFollowedByVarOrVararg) {
                p.bump_any();
                single_type(p);
            }
            first.complete(p, N::IntersectionType);
        }
        _ => first.abandon(p),
    }
}

/// A union member: a type or a parenthesized intersection.
fn union_element(p: &mut Parser<'_>) {
    if p.at(T::LParen) {
        let m = p.start();
        p.bump(T::LParen);
        single_type(p);
        while p.at(T::AmpersandNotFollowedByVarOrVararg) || p.at(T::AmpersandFollowedByVarOrVararg)
        {
            p.bump_any();
            single_type(p);
        }
        p.expect(T::RParen);
        m.complete(p, N::IntersectionType);
    } else {
        single_type(p);
    }
}

/// `int`, `Foo\Bar`, `static`, `array`, `callable`, …
fn single_type(p: &mut Parser<'_>) {
    if p.at_ts(NAME_TOKENS) || matches!(p.current(), Some(T::Array | T::Callable | T::Static)) {
        let m = p.start();
        let n = p.start();
        p.bump_any();
        n.complete(p, N::Name);
        m.complete(p, N::NamedType);
    } else {
        p.error_expected("type");
    }
}
