//! PHP-only adapter for the shared parser event machinery. The disabled
//! tokenizer supplies an explicit diagnostic; preserve its source bytes in
//! ERROR nodes without compiling the Python statement/expression grammar.

use super::Parser;
use crate::syntax_kind::SyntaxKind::{EOF, ERROR, MODULE};

pub(super) mod stmt {
    use super::*;

    pub(in crate::parser) fn module(p: &mut Parser<'_>) {
        let module = p.start();
        while !p.at(EOF) {
            module_item(p);
        }
        module.complete(p, MODULE);
    }

    pub(in crate::parser) fn module_item(p: &mut Parser<'_>) {
        let error = p.start();
        p.bump_any();
        error.complete(p, ERROR);
    }

    pub(in crate::parser) fn block_item(p: &mut Parser<'_>) {
        module_item(p);
    }
}

pub(super) mod expr {
    use super::*;

    pub(in crate::parser) fn expressions(p: &mut Parser<'_>) {
        while !p.at(EOF) {
            let error = p.start();
            p.bump_any();
            error.complete(p, ERROR);
        }
    }
}
