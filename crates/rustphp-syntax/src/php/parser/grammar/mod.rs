//! The PHP grammar (Zend's `zend_language_parser.y`, PHP 5.6–8.5): files
//! and statements here, expressions in [`expr`], declarations in [`decl`],
//! types in [`types`].

pub(crate) mod decl;
pub(crate) mod expr;
pub(crate) mod types;

pub(crate) use expr::expr;

use super::{Parser, TokenSet};
use crate::php::syntax_kind::PhpNodeKind as N;
use crate::php::token::PhpTokenKind as T;
use decl::expect_semicolon;
use expr::{at_ampersand, identifier, name, NAME_TOKENS};

/// The statement list a statement run belongs to (incremental re-parsing).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum StatementList {
    /// File level: `namespace`, `use`, `const` and `__halt_compiler` allowed.
    TopLevel,
    /// A `{ … }` block.
    Inner,
    /// A class-like body.
    Members,
}

/// The whole file.
pub(crate) fn source_file(p: &mut Parser<'_>) {
    let m = p.start();
    while !p.at_eof() {
        p.step();
        if p.at(T::RBrace) {
            p.error_and_bump("unexpected '}'");
            continue;
        }
        statement(p, true);
    }
    m.complete(p, N::SourceFile);
}

/// `{` and the statements of `list` up to the closing `}` (not consumed):
/// re-parsing a block exactly as [`block`], a braced namespace or a class
/// body parse it.
pub(crate) fn statement_run(p: &mut Parser<'_>, list: StatementList) {
    p.bump(T::LBrace);
    match list {
        StatementList::Members => decl::members(p),
        StatementList::TopLevel => top_level_body(p),
        StatementList::Inner => block_body(p),
    }
}

/// The statements of a braced namespace up to its `}`.
fn top_level_body(p: &mut Parser<'_>) {
    while !p.at_eof() && !p.at(T::RBrace) {
        p.step();
        statement(p, true);
    }
}

/// Keywords that end an alternative-syntax block.
const ALT_ENDS: TokenSet = TokenSet::new(&[
    T::EndIf,
    T::Else,
    T::ElseIf,
    T::EndWhile,
    T::EndFor,
    T::EndForeach,
    T::EndSwitch,
    T::EndDeclare,
    T::Case,
    T::Default,
]);

/// `{ statements }`.
pub(crate) fn block(p: &mut Parser<'_>) {
    let m = p.start();
    if !p.expect(T::LBrace) {
        m.complete(p, N::Block);
        return;
    }
    block_body(p);
    p.expect(T::RBrace);
    m.complete(p, N::Block);
}

/// The statements of a block up to its `}` (not consumed).
pub(crate) fn block_body(p: &mut Parser<'_>) {
    if p.enter() {
        while !p.at_eof() && !p.at(T::RBrace) {
            p.step();
            if p.at_ts(ALT_ENDS) {
                let found = p.found();
                p.error_and_bump(format!("unexpected {found}"));
                continue;
            }
            statement(p, false);
        }
        p.leave();
    } else {
        // Too deep: keep the rest of the block flat.
        let mut depth = 1usize;
        while !p.at_eof() {
            if p.at(T::LBrace) {
                depth += 1;
            } else if p.at(T::RBrace) {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            p.bump_any();
        }
    }
}

/// The statements of an alternative-syntax body, up to one of `ends`.
fn alt_block(p: &mut Parser<'_>, ends: TokenSet) {
    let m = p.start();
    if p.enter() {
        while !p.at_eof() && !p.at_ts(ends) {
            p.step();
            if p.at(T::RBrace) || p.at_ts(ALT_ENDS) {
                let found = p.found();
                p.error_and_bump(format!("unexpected {found}"));
                continue;
            }
            statement(p, false);
        }
        p.leave();
    }
    m.complete(p, N::AltBlock);
}

/// A statement body: `stmt` or (when `alt` is given and `:` follows) the
/// alternative syntax `: … end;`. Returns whether the alternative form was used.
fn body(p: &mut Parser<'_>, alt_end: Option<T>) -> bool {
    if let (Some(end), true) = (alt_end, p.at(T::Colon)) {
        p.bump(T::Colon);
        alt_block(p, TokenSet::new(&[end]));
        p.expect(end);
        expect_semicolon(p);
        true
    } else {
        statement(p, false);
        false
    }
}

/// `(expr)` of a control statement.
fn paren_expr(p: &mut Parser<'_>) {
    p.expect(T::LParen);
    expr(p);
    p.expect(T::RParen);
}

/// One statement (`top`: file-level statements are allowed).
pub(crate) fn statement(p: &mut Parser<'_>, top: bool) {
    let Some(kind) = p.current() else { return };
    if !p.enter() {
        let m = p.start();
        while !p.at_eof() {
            p.bump_any();
        }
        m.complete(p, N::Error);
        return;
    }
    statement_inner(p, top, kind);
    p.leave();
}

fn statement_inner(p: &mut Parser<'_>, top: bool, kind: T) {
    match kind {
        T::LBrace => block(p),
        T::Semicolon => {
            let m = p.start();
            p.bump(T::Semicolon);
            m.complete(p, N::EmptyStmt);
        }
        T::CloseTag => {
            let m = p.start();
            p.bump(T::CloseTag);
            m.complete(p, N::EmptyStmt);
        }
        T::InlineHtml => {
            let m = p.start();
            p.bump(T::InlineHtml);
            m.complete(p, N::InlineHtml);
        }
        T::OpenTagWithEcho => {
            let m = p.start();
            p.bump(T::OpenTagWithEcho);
            expr_list(p);
            expect_semicolon(p);
            m.complete(p, N::EchoStmt);
        }
        T::Echo => {
            let m = p.start();
            p.bump(T::Echo);
            expr_list(p);
            expect_semicolon(p);
            m.complete(p, N::EchoStmt);
        }
        T::If => if_stmt(p),
        T::While => {
            let m = p.start();
            p.bump(T::While);
            paren_expr(p);
            body(p, Some(T::EndWhile));
            m.complete(p, N::WhileStmt);
        }
        T::Do => {
            let m = p.start();
            p.bump(T::Do);
            statement(p, false);
            p.expect(T::While);
            paren_expr(p);
            expect_semicolon(p);
            m.complete(p, N::DoWhileStmt);
        }
        T::For => for_stmt(p),
        T::Foreach => foreach_stmt(p),
        T::Switch => switch_stmt(p),
        T::Break | T::Continue | T::Return => {
            let m = p.start();
            p.bump_any();
            if !p.at(T::Semicolon) && !p.at(T::CloseTag) && !p.at_eof() {
                expr(p);
            }
            expect_semicolon(p);
            m.complete(
                p,
                match kind {
                    T::Break => N::BreakStmt,
                    T::Continue => N::ContinueStmt,
                    _ => N::ReturnStmt,
                },
            );
        }
        T::Global => {
            let m = p.start();
            p.bump(T::Global);
            loop {
                p.step();
                expr::simple_variable(p);
                if !p.eat(T::Comma) {
                    break;
                }
            }
            expect_semicolon(p);
            m.complete(p, N::GlobalStmt);
        }
        T::Static if p.nth_at(1, T::Variable) => {
            let m = p.start();
            p.bump(T::Static);
            loop {
                p.step();
                let v = p.start();
                if !p.expect(T::Variable) {
                    v.abandon(p);
                    break;
                }
                if p.eat(T::Eq) {
                    expr(p);
                }
                v.complete(p, N::StaticVar);
                if !p.eat(T::Comma) {
                    break;
                }
            }
            expect_semicolon(p);
            m.complete(p, N::StaticVarStmt);
        }
        T::Unset => {
            let m = p.start();
            p.bump(T::Unset);
            if p.at(T::LParen) {
                expr::arg_list(p);
            } else {
                p.error_expected("'('");
            }
            expect_semicolon(p);
            m.complete(p, N::UnsetStmt);
        }
        T::Declare => {
            let m = p.start();
            p.bump(T::Declare);
            p.expect(T::LParen);
            while !p.at_eof() && !p.at(T::RParen) {
                p.step();
                let d = p.start();
                identifier(p);
                if p.expect(T::Eq) {
                    expr(p);
                }
                d.complete(p, N::DeclareItem);
                if !p.eat(T::Comma) {
                    break;
                }
            }
            p.expect(T::RParen);
            body(p, Some(T::EndDeclare));
            m.complete(p, N::DeclareStmt);
        }
        T::Try => try_stmt(p),
        T::Goto => {
            let m = p.start();
            p.bump(T::Goto);
            identifier(p);
            expect_semicolon(p);
            m.complete(p, N::GotoStmt);
        }
        T::String if p.nth_at(1, T::Colon) => {
            let m = p.start();
            identifier(p);
            p.bump(T::Colon);
            m.complete(p, N::LabelStmt);
        }
        T::HaltCompiler => {
            let m = p.start();
            p.bump(T::HaltCompiler);
            p.expect(T::LParen);
            p.expect(T::RParen);
            expect_semicolon(p);
            // The rest of the file is data (the lexer makes it inline HTML).
            while !p.at_eof() {
                p.bump_any();
            }
            m.complete(p, N::HaltCompilerStmt);
        }
        T::Namespace if !p.nth_at(1, T::NsSeparator) => namespace_decl(p, top),
        T::Use => use_decl(p, top),
        T::Const => {
            let m = p.start();
            p.bump(T::Const);
            if !top {
                p.push_error("'const' declarations are only allowed at the top level of a file");
            }
            loop {
                p.step();
                let c = p.start();
                identifier(p);
                if p.expect(T::Eq) {
                    expr(p);
                }
                c.complete(p, N::ConstItem);
                if !p.eat(T::Comma) {
                    break;
                }
            }
            expect_semicolon(p);
            m.complete(p, N::ConstDecl);
        }
        T::Function if is_function_decl(p, 0) => {
            let m = p.start();
            decl::function_decl(p, m);
        }
        T::Abstract | T::Final | T::Class | T::Interface | T::Trait | T::Enum
            if is_class_decl(p, 0) =>
        {
            let m = p.start();
            decl::class_like(p, m);
        }
        T::Readonly if is_class_decl(p, 0) => {
            let m = p.start();
            decl::class_like(p, m);
        }
        T::Attribute => attributed_statement(p),
        _ => expr_stmt(p),
    }
}

/// Whether `function` at `n` starts a declaration (`function [&] name`).
fn is_function_decl(p: &Parser<'_>, n: usize) -> bool {
    let mut n = n + 1;
    if matches!(
        p.nth(n),
        Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
    ) {
        n += 1;
    }
    p.nth(n)
        .is_some_and(|k| k != T::LParen && (k == T::String || k.is_keyword()))
}

/// Whether the tokens at `n` start a class-like declaration.
fn is_class_decl(p: &Parser<'_>, n: usize) -> bool {
    let mut n = n;
    while matches!(p.nth(n), Some(T::Abstract | T::Final | T::Readonly)) {
        n += 1;
    }
    match p.nth(n) {
        // `class {` is a declaration that lacks its name.
        Some(T::Class) => !p.nth_at(n + 1, T::LParen) && p.nth(n + 1).is_some(),
        Some(T::Interface | T::Trait | T::Enum) => true,
        _ => false,
    }
}

/// `#[…]` before a function/class declaration or a closure expression.
fn attributed_statement(p: &mut Parser<'_>) {
    // Find what follows the attribute groups.
    let mut n = 0;
    let mut depth = 0usize;
    while let Some(k) = p.nth(n) {
        match k {
            T::Attribute | T::LBracket | T::LParen => depth += 1,
            T::RBracket | T::RParen => depth = depth.saturating_sub(1),
            _ if depth == 0 => break,
            _ => {}
        }
        n += 1;
    }
    let m = p.start();
    match p.nth(n) {
        Some(T::Function) if is_function_decl(p, n) => {
            decl::attribute_groups(p);
            decl::function_decl(p, m);
        }
        Some(
            T::Abstract | T::Final | T::Readonly | T::Class | T::Interface | T::Trait | T::Enum,
        ) if is_class_decl(p, n) => {
            decl::attribute_groups(p);
            decl::class_like(p, m);
        }
        Some(T::Const) => {
            decl::attribute_groups(p);
            p.expect(T::Const);
            loop {
                p.step();
                let c = p.start();
                identifier(p);
                if p.expect(T::Eq) {
                    expr(p);
                }
                c.complete(p, N::ConstItem);
                if !p.eat(T::Comma) {
                    break;
                }
            }
            expect_semicolon(p);
            m.complete(p, N::ConstDecl);
        }
        _ => {
            // An attributed closure / arrow function expression.
            m.abandon(p);
            expr_stmt(p);
        }
    }
}

/// `expr;`
fn expr_stmt(p: &mut Parser<'_>) {
    let m = p.start();
    let start = p.pos;
    if expr(p).is_none() {
        // `expr` reported the problem; a token that starts nothing here is
        // skipped so that the statement loop makes progress.
        if p.at(T::Semicolon) || p.at(T::CloseTag) {
            p.bump_any();
        } else if p.pos == start && !p.at_eof() {
            let e = p.start();
            p.bump_any();
            e.complete(p, N::Error);
        }
        m.complete(p, N::ExprStmt);
        return;
    }
    expect_semicolon(p);
    m.complete(p, N::ExprStmt);
}

/// `a, b, c` (echo).
fn expr_list(p: &mut Parser<'_>) {
    loop {
        p.step();
        expr(p);
        if !p.eat(T::Comma) {
            break;
        }
    }
}

fn if_stmt(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::If);
    paren_expr(p);
    if p.at(T::Colon) {
        // Alternative syntax.
        p.bump(T::Colon);
        let ends = TokenSet::new(&[T::ElseIf, T::Else, T::EndIf]);
        alt_block(p, ends);
        while p.at(T::ElseIf) {
            p.step();
            let c = p.start();
            p.bump(T::ElseIf);
            paren_expr(p);
            p.expect(T::Colon);
            alt_block(p, ends);
            c.complete(p, N::ElseIfClause);
        }
        if p.at(T::Else) {
            let c = p.start();
            p.bump(T::Else);
            p.expect(T::Colon);
            alt_block(p, TokenSet::new(&[T::EndIf]));
            c.complete(p, N::ElseClause);
        }
        p.expect(T::EndIf);
        expect_semicolon(p);
    } else {
        statement(p, false);
        while p.at(T::ElseIf) {
            p.step();
            let c = p.start();
            p.bump(T::ElseIf);
            paren_expr(p);
            statement(p, false);
            c.complete(p, N::ElseIfClause);
        }
        if p.at(T::Else) {
            let c = p.start();
            p.bump(T::Else);
            statement(p, false);
            c.complete(p, N::ElseClause);
        }
    }
    m.complete(p, N::IfStmt);
}

fn for_stmt(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::For);
    p.expect(T::LParen);
    for (i, end) in [T::Semicolon, T::Semicolon, T::RParen]
        .into_iter()
        .enumerate()
    {
        let l = p.start();
        while !p.at_eof() && !p.at(end) {
            p.step();
            if p.at_ts(TokenSet::new(&[T::LBrace, T::Colon])) && i == 2 {
                break;
            }
            if expr(p).is_none() && !p.at(T::Comma) {
                break;
            }
            if !p.eat(T::Comma) {
                break;
            }
        }
        l.complete(p, N::ForExprList);
        p.expect(end);
    }
    body(p, Some(T::EndFor));
    m.complete(p, N::ForStmt);
}

fn foreach_stmt(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::Foreach);
    p.expect(T::LParen);
    expr(p);
    if p.expect(T::As) {
        if at_ampersand(p) {
            p.bump_any();
        }
        expr(p);
        if p.eat(T::DoubleArrow) {
            if at_ampersand(p) {
                p.bump_any();
            }
            expr(p);
        }
    }
    p.expect(T::RParen);
    body(p, Some(T::EndForeach));
    m.complete(p, N::ForeachStmt);
}

fn switch_stmt(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::Switch);
    paren_expr(p);
    let list = p.start();
    let alt = p.at(T::Colon);
    let end = if alt { T::EndSwitch } else { T::RBrace };
    if alt {
        p.bump(T::Colon);
    } else {
        p.expect(T::LBrace);
    }
    p.eat(T::Semicolon);
    while !p.at_eof() && !p.at(end) {
        p.step();
        let c = p.start();
        if p.eat(T::Case) {
            expr(p);
        } else if p.eat(T::Default) {
        } else {
            c.abandon(p);
            let found = p.found();
            p.error_and_bump(format!("expected 'case' or 'default', found {found}"));
            continue;
        }
        if !p.eat(T::Colon) && !p.eat(T::Semicolon) {
            p.error_expected("':'");
        }
        while !p.at_eof()
            && !p.at(end)
            && !p.at(T::Case)
            && !p.at(T::Default)
            && !(alt && p.at(T::RBrace))
        {
            p.step();
            if p.at_ts(ALT_ENDS) || p.at(T::RBrace) {
                let found = p.found();
                p.error_and_bump(format!("unexpected {found}"));
                continue;
            }
            statement(p, false);
        }
        c.complete(p, N::CaseClause);
    }
    p.expect(end);
    if alt {
        expect_semicolon(p);
    }
    list.complete(p, N::CaseList);
    m.complete(p, N::SwitchStmt);
}

fn try_stmt(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(T::Try);
    block(p);
    while p.at(T::Catch) {
        p.step();
        let c = p.start();
        p.bump(T::Catch);
        p.expect(T::LParen);
        decl::name_list(p, true);
        p.eat(T::Variable);
        p.expect(T::RParen);
        block(p);
        c.complete(p, N::CatchClause);
    }
    if p.at(T::Finally) {
        let f = p.start();
        p.bump(T::Finally);
        block(p);
        f.complete(p, N::FinallyClause);
    }
    m.complete(p, N::TryStmt);
}

/// `namespace A;` / `namespace A { … }` / `namespace { … }`.
fn namespace_decl(p: &mut Parser<'_>, top: bool) {
    let m = p.start();
    p.bump(T::Namespace);
    if !top {
        p.push_error("namespace declarations are only allowed at the top level of a file");
    }
    if p.at_ts(NAME_TOKENS) || expr::at_identifier(p) && !p.at(T::LBrace) {
        let n = p.start();
        p.bump_any();
        n.complete(p, N::Name);
    }
    if p.at(T::LBrace) {
        let b = p.start();
        p.bump(T::LBrace);
        top_level_body(p);
        p.expect(T::RBrace);
        b.complete(p, N::Block);
    } else {
        expect_semicolon(p);
    }
    m.complete(p, N::NamespaceDecl);
}

/// `use A\B as C, D;`, `use function f;`, `use A\{B, function c};`.
fn use_decl(p: &mut Parser<'_>, top: bool) {
    let m = p.start();
    p.bump(T::Use);
    if !top {
        p.push_error("'use' imports are only allowed at the top level of a file or namespace");
    }
    if p.at(T::Function) || p.at(T::Const) {
        p.bump_any();
    }
    loop {
        p.step();
        if p.at_ts(NAME_TOKENS) && p.nth_at(1, T::NsSeparator) && p.nth_at(2, T::LBrace) {
            // Group use.
            let g = p.start();
            name(p);
            p.bump(T::NsSeparator);
            let l = p.start();
            p.bump(T::LBrace);
            while !p.at_eof() && !p.at(T::RBrace) {
                p.step();
                let c = p.start();
                if p.at(T::Function) || p.at(T::Const) {
                    p.bump_any();
                }
                if !name(p) {
                    c.abandon(p);
                    if !p.at(T::RBrace) {
                        p.error_and_bump("unexpected token in the group use");
                    }
                    continue;
                }
                use_alias(p);
                c.complete(p, N::UseClause);
                if !p.at(T::RBrace) && !p.expect(T::Comma) {
                    break;
                }
            }
            p.expect(T::RBrace);
            l.complete(p, N::UseClauseList);
            g.complete(p, N::GroupUse);
        } else {
            let c = p.start();
            if !name(p) {
                c.abandon(p);
                break;
            }
            use_alias(p);
            c.complete(p, N::UseClause);
        }
        if !p.eat(T::Comma) {
            break;
        }
    }
    expect_semicolon(p);
    m.complete(p, N::UseDecl);
}

fn use_alias(p: &mut Parser<'_>) {
    if p.at(T::As) {
        let a = p.start();
        p.bump(T::As);
        identifier(p);
        a.complete(p, N::UseAlias);
    }
}
