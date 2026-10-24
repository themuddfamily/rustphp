//! Declarations: attributes, functions, parameters, classes, interfaces,
//! traits, enums and their members (methods, properties with hooks,
//! constants, enum cases, trait uses).

use super::super::{Marker, Parser, TokenSet};
use super::expr::{self, arg_list, at_ampersand, at_identifier, identifier, name, NAME_TOKENS};
use super::{block, types};
use crate::php::syntax_kind::PhpNodeKind as N;
use crate::php::token::PhpTokenKind as T;

/// Member and parameter modifiers.
pub(crate) const MODIFIERS: TokenSet = TokenSet::new(&[
    T::Public,
    T::Protected,
    T::Private,
    T::PublicSet,
    T::ProtectedSet,
    T::PrivateSet,
    T::Static,
    T::Abstract,
    T::Final,
    T::Readonly,
    T::Var,
]);

/// `#[A, B(1)] #[C]`: one or more attribute groups.
pub(crate) fn attribute_groups(p: &mut Parser<'_>) {
    while p.at(T::Attribute) {
        p.step();
        let g = p.start();
        p.bump(T::Attribute);
        while !p.at_eof() && !p.at(T::RBracket) {
            p.step();
            let a = p.start();
            if !name(p) {
                a.abandon(p);
                if !p.at(T::RBracket) {
                    p.error_and_bump("unexpected token in the attribute");
                }
                continue;
            }
            if p.at(T::LParen) {
                arg_list(p);
            }
            a.complete(p, N::Attribute);
            if !p.at(T::RBracket) && !p.expect(T::Comma) {
                break;
            }
        }
        p.expect(T::RBracket);
        g.complete(p, N::AttributeGroup);
    }
}

/// Modifiers (if any) as a `ModifierList` node.
fn modifiers(p: &mut Parser<'_>, allowed: TokenSet) -> bool {
    if !p.at_ts(allowed) {
        return false;
    }
    let m = p.start();
    while p.at_ts(allowed) {
        p.step();
        p.bump_any();
    }
    m.complete(p, N::ModifierList);
    true
}

/// `function [&] name(params) [: type] { … }` (the marker may hold attributes).
pub(crate) fn function_decl(p: &mut Parser<'_>, m: Marker) {
    // `expect`, not `bump`: after attributes that failed to parse the
    // keyword may be elsewhere.
    p.expect(T::Function);
    if at_ampersand(p) {
        p.bump_any();
    }
    // `exit`/`die` parse as names (PHP 8.4 rejects them when compiling).
    if p.at(T::String) || p.at(T::Readonly) || p.at(T::Exit) {
        identifier(p);
    } else if at_identifier(p) {
        p.push_error(format!(
            "cannot use reserved word {} as a function name",
            p.found()
        ));
        identifier(p);
    } else {
        p.error_expected("function name");
    }
    param_list(p);
    types::return_type(p);
    block(p);
    m.complete(p, N::FunctionDecl);
}

/// `(params)`.
pub(crate) fn param_list(p: &mut Parser<'_>) {
    let m = p.start();
    if !p.expect(T::LParen) {
        m.complete(p, N::ParamList);
        return;
    }
    while !p.at_eof() && !p.at(T::RParen) {
        p.step();
        if p.at_ts(TokenSet::new(&[
            T::LBrace,
            T::Semicolon,
            T::RBrace,
            T::DoubleArrow,
        ])) {
            break;
        }
        param(p);
        if !p.at(T::RParen) && !p.expect(T::Comma) {
            if p.at_ts(TokenSet::new(&[
                T::LBrace,
                T::Semicolon,
                T::DoubleArrow,
                T::Colon,
            ])) {
                break;
            }
            p.error_and_bump("unexpected token in the parameter list");
        }
    }
    p.expect(T::RParen);
    m.complete(p, N::ParamList);
}

/// `#[A] public readonly ?int &...$x = 1 { get => … }`
fn param(p: &mut Parser<'_>) {
    let m = p.start();
    attribute_groups(p);
    modifiers(p, MODIFIERS);
    if types::at_type_start(p) && !p.at(T::Variable) {
        types::type_expr(p);
    }
    if at_ampersand(p) {
        p.bump_any();
    }
    p.eat(T::Ellipsis);
    if !p.expect(T::Variable) {
        // Skip a stray token so that the list makes progress.
        if !p.at_ts(TokenSet::new(&[T::Comma, T::RParen])) && !p.at_eof() {
            p.error_and_bump("unexpected token in the parameter");
        }
    }
    if p.eat(T::Eq) {
        expr::expr(p);
    }
    if p.at(T::LBrace) {
        property_hooks(p);
    }
    m.complete(p, N::Param);
}

/// Class-like declaration after its attributes (in `m`): `class`,
/// `interface`, `trait` or `enum`, with leading modifiers.
pub(crate) fn class_like(p: &mut Parser<'_>, m: Marker) {
    modifiers(p, TokenSet::new(&[T::Abstract, T::Final, T::Readonly]));
    let kind = match p.current() {
        Some(T::Class) => N::ClassDecl,
        Some(T::Interface) => N::InterfaceDecl,
        Some(T::Trait) => N::TraitDecl,
        Some(T::Enum) => N::EnumDecl,
        _ => {
            p.error_expected("'class'");
            m.complete(p, N::Error);
            return;
        }
    };
    p.bump_any();
    if p.at(T::String) || (kind == N::EnumDecl && at_identifier(p)) {
        identifier(p);
    } else if at_identifier(p) {
        p.push_error(format!(
            "cannot use reserved word {} as a class name",
            p.found()
        ));
        identifier(p);
    } else {
        p.error_expected("class name");
    }
    if kind == N::EnumDecl && p.at(T::Colon) {
        let b = p.start();
        p.bump(T::Colon);
        types::type_expr(p);
        b.complete(p, N::EnumBackingType);
    }
    if p.at(T::Extends) {
        let e = p.start();
        p.bump(T::Extends);
        name_list(p, false);
        e.complete(p, N::ExtendsClause);
    }
    if p.at(T::Implements) {
        let i = p.start();
        p.bump(T::Implements);
        name_list(p, false);
        i.complete(p, N::ImplementsClause);
    }
    member_list(p);
    m.complete(p, kind);
}

/// `[modifiers] class [(args)] [extends B] [implements I] { … }` after `new`.
pub(crate) fn anonymous_class(p: &mut Parser<'_>) {
    let m = p.start();
    attribute_groups(p);
    modifiers(p, TokenSet::new(&[T::Abstract, T::Final, T::Readonly]));
    p.expect(T::Class);
    if p.at(T::LParen) {
        arg_list(p);
    }
    if p.at(T::Extends) {
        let e = p.start();
        p.bump(T::Extends);
        name_list(p, false);
        e.complete(p, N::ExtendsClause);
    }
    if p.at(T::Implements) {
        let i = p.start();
        p.bump(T::Implements);
        name_list(p, false);
        i.complete(p, N::ImplementsClause);
    }
    member_list(p);
    m.complete(p, N::AnonymousClass);
}

/// `A, B\C` (or `A | B` for catch types).
pub(crate) fn name_list(p: &mut Parser<'_>, bar_separated: bool) {
    let m = p.start();
    loop {
        p.step();
        if !name(p) {
            break;
        }
        let sep = if bar_separated { T::Bar } else { T::Comma };
        if !p.eat(sep) {
            break;
        }
    }
    m.complete(p, N::NameList);
}

/// `{ members }` of a class-like declaration.
pub(crate) fn member_list(p: &mut Parser<'_>) {
    let m = p.start();
    if p.expect(T::LBrace) {
        members(p);
        p.expect(T::RBrace);
    }
    m.complete(p, N::MemberList);
}

/// Members up to the closing `}` (not consumed).
pub(crate) fn members(p: &mut Parser<'_>) {
    while !p.at_eof() && !p.at(T::RBrace) {
        p.step();
        member(p);
    }
}

/// Tokens that can start a member (recovery stops at them).
const MEMBER_START: TokenSet = MODIFIERS.union(TokenSet::new(&[
    T::Function,
    T::Const,
    T::Use,
    T::Case,
    T::Attribute,
    T::RBrace,
    T::Variable,
]));

fn member(p: &mut Parser<'_>) {
    let m = p.start();
    attribute_groups(p);
    let has_modifiers = modifiers(p, MODIFIERS);
    match p.current() {
        Some(T::Use) if !has_modifiers => {
            p.bump(T::Use);
            name_list(p, false);
            if p.at(T::LBrace) {
                trait_adaptations(p);
            } else {
                expect_semicolon(p);
            }
            m.complete(p, N::TraitUse);
        }
        Some(T::Case) => {
            p.bump(T::Case);
            identifier(p);
            if p.eat(T::Eq) {
                expr::expr(p);
            }
            expect_semicolon(p);
            m.complete(p, N::EnumCase);
        }
        Some(T::Const) => {
            p.bump(T::Const);
            // `const int A = 1` (PHP 8.3): a type when the identifier is not
            // directly followed by `=`.
            if !(at_identifier(p) && p.nth_at(1, T::Eq)) && types::at_type_start(p) {
                types::type_expr(p);
            }
            loop {
                p.step();
                let c = p.start();
                identifier(p);
                if p.expect(T::Eq) {
                    expr::expr(p);
                }
                c.complete(p, N::ConstItem);
                if !p.eat(T::Comma) {
                    break;
                }
            }
            expect_semicolon(p);
            m.complete(p, N::ClassConstDecl);
        }
        Some(T::Function) => {
            p.bump(T::Function);
            if at_ampersand(p) {
                p.bump_any();
            }
            identifier(p);
            param_list(p);
            types::return_type(p);
            if p.at(T::LBrace) {
                block(p);
            } else {
                expect_semicolon(p);
            }
            m.complete(p, N::MethodDecl);
        }
        Some(_) if p.at(T::Variable) || types::at_type_start(p) => {
            if !p.at(T::Variable) {
                types::type_expr(p);
            }
            if !has_modifiers {
                p.push_error(
                    "property declarations need a modifier (public, protected, private, var, …)",
                );
            }
            property_items(p);
            m.complete(p, N::PropertyDecl);
        }
        _ => {
            if has_modifiers {
                p.error_expected("member declaration");
                m.complete(p, N::Error);
            } else {
                m.abandon(p);
                let found = p.found();
                p.push_error(format!("unexpected {found} in the class body"));
                let e = p.start();
                p.bump_any();
                while !p.at_eof() && !p.at_ts(MEMBER_START) {
                    p.bump_any();
                }
                e.complete(p, N::Error);
            }
        }
    }
}

/// `$a = 1, $b;` or a hooked `$a { get => … }`.
fn property_items(p: &mut Parser<'_>) {
    loop {
        p.step();
        let item = p.start();
        if !p.expect(T::Variable) {
            item.abandon(p);
            break;
        }
        if p.eat(T::Eq) {
            expr::expr(p);
        }
        item.complete(p, N::PropertyItem);
        if p.at(T::LBrace) {
            property_hooks(p);
            return;
        }
        if !p.eat(T::Comma) {
            break;
        }
    }
    expect_semicolon(p);
}

/// `{ get { … } set($v) => …; }` (PHP 8.4).
fn property_hooks(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::LBrace);
    while !p.at_eof() && !p.at(T::RBrace) {
        p.step();
        let h = p.start();
        attribute_groups(p);
        modifiers(p, MODIFIERS);
        if at_ampersand(p) {
            p.bump_any();
        }
        if !at_identifier(p) {
            h.abandon(p);
            let found = p.found();
            p.error_and_bump(format!("expected property hook, found {found}"));
            continue;
        }
        identifier(p);
        if p.at(T::LParen) {
            param_list(p);
        }
        match p.current() {
            Some(T::LBrace) => block(p),
            Some(T::DoubleArrow) => {
                p.bump(T::DoubleArrow);
                expr::expr(p);
                expect_semicolon(p);
            }
            _ => {
                expect_semicolon(p);
            }
        }
        h.complete(p, N::PropertyHook);
    }
    p.expect(T::RBrace);
    m.complete(p, N::PropertyHookList);
}

/// `{ A::foo insteadof B; bar as protected baz; }`
fn trait_adaptations(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::LBrace);
    while !p.at_eof() && !p.at(T::RBrace) {
        p.step();
        let a = p.start();
        // The method reference: `Name::method` or `method`.
        let r = p.start();
        if p.at_ts(NAME_TOKENS) && p.nth_at(1, T::DoubleColon) {
            name(p);
            p.bump(T::DoubleColon);
            identifier(p);
        } else if !identifier(p) {
            r.abandon(p);
            a.abandon(p);
            p.error_and_bump("unexpected token in the trait adaptations");
            continue;
        }
        r.complete(p, N::TraitMethodRef);
        if p.eat(T::InsteadOf) {
            name_list(p, false);
            expect_semicolon(p);
            a.complete(p, N::TraitPrecedence);
        } else if p.eat(T::As) {
            if p.at_ts(TokenSet::new(&[
                T::Public,
                T::Protected,
                T::Private,
                T::Static,
                T::Abstract,
                T::Final,
                T::Readonly,
            ])) {
                modifiers(p, MODIFIERS);
            }
            if at_identifier(p) {
                identifier(p);
            }
            expect_semicolon(p);
            a.complete(p, N::TraitAlias);
        } else {
            p.error_expected("'as' or 'insteadof'");
            a.complete(p, N::Error);
            if !p.at(T::RBrace) {
                p.eat(T::Semicolon);
            }
        }
    }
    p.expect(T::RBrace);
    m.complete(p, N::TraitAdaptationList);
}

/// `;` (or `?>`, which ends a statement too).
pub(crate) fn expect_semicolon(p: &mut Parser<'_>) -> bool {
    if p.eat(T::Semicolon) || p.eat(T::CloseTag) {
        return true;
    }
    if p.at_eof() {
        // PHP accepts a missing `;` before the end of the file only after `?>`.
    }
    p.error_expected("';'");
    false
}
