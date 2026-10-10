//! Semantic fingerprint of a module, used to prove that formatting did not
//! change the program. It is the CST with everything a formatter may change
//! removed: whitespace, comments, line structure, redundant parentheses and
//! optional commas; strings are compared by value (docstrings with their
//! indentation normalized, as Black's own AST safety check does) and numbers
//! by their normalized spelling.

use rustpy_syntax::ast::decode_string_literal;
use rustpy_syntax::rowan::{NodeOrToken, WalkEvent};
use rustpy_syntax::SyntaxKind::{self, *};
use rustpy_syntax::{SyntaxNode, SyntaxToken};

use crate::black::{normalize_numeric_literal, normalize_unicode_escape_sequences, py_splitlines, py_strip};

/// Fingerprint of a parsed module (see the module docs).
pub fn fingerprint(root: &SyntaxNode) -> Vec<String> {
    let mut out = Vec::new();
    for event in root.preorder_with_tokens() {
        match event {
            WalkEvent::Enter(NodeOrToken::Node(n)) => {
                if n.kind() == GENERATOR_EXPR && is_bare_generator_with_siblings(&n) {
                    // `f(x for x in y, z)` is not valid Python (the CST parser accepts it).
                    out.push("!unparenthesized-generator".into());
                }
                if marked(&n) {
                    out.push(format!("({:?}", n.kind()));
                }
            }
            WalkEvent::Leave(NodeOrToken::Node(n)) => {
                if marked(&n) {
                    out.push(")".into());
                }
            }
            WalkEvent::Enter(NodeOrToken::Token(t)) => token(&t, &mut out),
            WalkEvent::Leave(NodeOrToken::Token(_)) => {}
        }
    }
    out
}

/// A generator expression without its own parentheses that is not the sole
/// argument of a call.
fn is_bare_generator_with_siblings(node: &SyntaxNode) -> bool {
    let first = node
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT | NL));
    if first.map(|t| t.kind() == L_PAREN).unwrap_or(false) {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    parent.kind() == ARG_LIST
        && (parent.children().count() > 1 || parent.children_with_tokens().any(|e| e.kind() == COMMA))
}

/// Parenthesized expressions and patterns and empty class argument lists
/// are transparent.
fn marked(node: &SyntaxNode) -> bool {
    let kind = node.kind();
    if kind == PAREN_EXPR || kind == MATCH_GROUP_PATTERN {
        return false;
    }
    !(kind == ARG_LIST
        && node.parent().map(|p| p.kind() == CLASS_DEF).unwrap_or(false)
        && node.children().next().is_none())
}

fn is_string_statement(t: &SyntaxToken) -> bool {
    let Some(se) = t.parent() else { return false };
    if se.kind() != STRING_EXPR {
        return false;
    }
    let Some(stmt) = se.parent() else { return false };
    stmt.kind() == EXPR_STMT && stmt.children().count() == 1
}

fn prefix_of(text: &str) -> String {
    let mut p: Vec<char> = text
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| *c != 'u')
        .collect();
    p.sort();
    p.into_iter().collect()
}

fn normalize_docstring(value: &str) -> String {
    let lines: Vec<String> = py_splitlines(value).iter().map(|s| py_strip(s).to_string()).collect();
    py_strip(&lines.join("\n")).to_string()
}

/// Decodes the escapes of an f-string literal fragment.
fn decode_fragment(text: &str) -> String {
    let decoded = decode_string_literal(&format!("'X{}'", normalize_unicode_escape_sequences(text)));
    decoded.strip_prefix('X').unwrap_or(&decoded).to_string()
}

fn token(t: &SyntaxToken, out: &mut Vec<String>) {
    let kind: SyntaxKind = t.kind();
    let text = t.text();
    match kind {
        WHITESPACE | COMMENT | NL | NEWLINE | INDENT | DEDENT | SEMICOLON | L_PAREN | R_PAREN | COMMA
        | FSTRING_END | TSTRING_END => {}
        STRING => {
            let prefix = prefix_of(text);
            let normalized = normalize_unicode_escape_sequences(text);
            let mut value = decode_string_literal(&normalized);
            if is_string_statement(t) && !prefix.contains('b') {
                value = normalize_docstring(&value);
            }
            let kind = if prefix.contains('b') { "bytes" } else { "str" };
            out.push(format!("{kind}:{value:?}"));
        }
        FSTRING_START | TSTRING_START => out.push(format!("fstart:{}", prefix_of(text))),
        FSTRING_MIDDLE | TSTRING_MIDDLE => {
            let raw = t
                .parent()
                .and_then(|p| p.ancestors().find(|a| a.kind() == FSTRING_EXPR))
                .and_then(|f| f.first_token())
                .map(|s| prefix_of(s.text()).contains('r'))
                .unwrap_or(false);
            let value = if raw { text.to_string() } else { decode_fragment(text) };
            out.push(format!("fmid:{value:?}"));
        }
        INT_NUMBER | FLOAT_NUMBER | COMPLEX_NUMBER => out.push(normalize_numeric_literal(text)),
        _ => out.push(text.to_string()),
    }
}
