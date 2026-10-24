//! Syntax tree queries (roadmap §2.1 "Syntax tree query API"): tokens and
//! nodes at an offset, the enclosing class/function/statement of a
//! position, and PHPDoc attachment to declarations.

use rowan::{NodeOrToken, TokenAtOffset};
use rustphp_core::{TextRange, TextSize};

use super::ast::{ClassLike, FunctionLike, PhpAstNode, Stmt};
use super::syntax_kind::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken};
use super::token::PhpTokenKind as T;

/// The token(s) touching `offset` (between two tokens: both).
pub fn token_at_offset(root: &PhpSyntaxNode, offset: TextSize) -> TokenAtOffset<PhpSyntaxToken> {
    let range = root.text_range();
    if offset < range.start() || offset > range.end() {
        return TokenAtOffset::None;
    }
    root.token_at_offset(offset)
}

/// The token at `offset`, preferring a significant token over trivia and an
/// identifier-like token over punctuation when two tokens touch the offset.
pub fn significant_token_at(root: &PhpSyntaxNode, offset: TextSize) -> Option<PhpSyntaxToken> {
    let score = |t: &PhpSyntaxToken| {
        let kind = t.kind();
        if kind.is_trivia() {
            0
        } else if matches!(
            kind.token(),
            Some(
                T::String
                    | T::Variable
                    | T::NameQualified
                    | T::NameFullyQualified
                    | T::NameRelative
            )
        ) {
            2
        } else {
            1
        }
    };
    match token_at_offset(root, offset) {
        TokenAtOffset::None => None,
        TokenAtOffset::Single(t) => Some(t),
        TokenAtOffset::Between(l, r) => Some(if score(&r) >= score(&l) { r } else { l }),
    }
}

/// The innermost node covering `range`.
pub fn covering_node(root: &PhpSyntaxNode, range: TextRange) -> PhpSyntaxNode {
    match root.covering_element(range) {
        NodeOrToken::Node(n) => n,
        NodeOrToken::Token(t) => t.parent().unwrap_or_else(|| root.clone()),
    }
}

/// The innermost node of type `A` at `offset`.
pub fn find_node_at_offset<A: PhpAstNode>(root: &PhpSyntaxNode, offset: TextSize) -> Option<A> {
    let token = significant_token_at(root, offset)?;
    token.parent_ancestors().find_map(A::cast)
}

/// The class, interface, trait or enum containing `offset`.
pub fn enclosing_class(root: &PhpSyntaxNode, offset: TextSize) -> Option<ClassLike> {
    find_node_at_offset(root, offset)
}

/// The function, method, closure, arrow function or hook containing `offset`.
pub fn enclosing_function(root: &PhpSyntaxNode, offset: TextSize) -> Option<FunctionLike> {
    find_node_at_offset(root, offset)
}

/// The innermost statement containing `offset`.
pub fn enclosing_statement(root: &PhpSyntaxNode, offset: TextSize) -> Option<Stmt> {
    find_node_at_offset(root, offset)
}

/// The PHPDoc (`/** … */`) attached to a declaration: the last doc comment
/// before it (or before its attributes) separated only by whitespace and
/// ordinary comments. Declarations are functions, class-likes, methods,
/// properties, class constants, enum cases, parameters and `const`s.
pub fn doc_comment(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    // The trivia before a node belongs to its parent, so walk back from the
    // node's first token.
    let first = node.first_token()?;
    let mut prev = first.prev_token();
    // Inside the node: attributes come first and the comment may sit
    // between them and the declaration keyword (`#[A] /** doc */ function`).
    if let Some(doc) = doc_inside(node) {
        return Some(doc);
    }
    while let Some(token) = prev {
        match token.kind().token() {
            Some(T::DocComment) => return Some(token),
            Some(T::Whitespace | T::Comment) => prev = token.prev_token(),
            _ => return None,
        }
    }
    None
}

/// A doc comment between a declaration's attributes and its keyword.
fn doc_inside(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    let mut last_doc = None;
    for el in node.children_with_tokens() {
        match el {
            NodeOrToken::Node(n) if n.kind() == N::AttributeGroup => {}
            NodeOrToken::Token(t) if t.kind() == T::DocComment => last_doc = Some(t),
            NodeOrToken::Token(t) if t.kind().is_trivia() => {}
            _ => break,
        }
    }
    last_doc
}

/// The declaration a doc comment documents (inverse of [`doc_comment`]).
pub fn documented_node(doc: &PhpSyntaxToken) -> Option<PhpSyntaxNode> {
    if doc.kind() != T::DocComment {
        return None;
    }
    let mut next = doc.next_token();
    while let Some(t) = next {
        if t.kind().is_trivia() && t.kind() != T::DocComment {
            next = t.next_token();
            continue;
        }
        if t.kind() == T::DocComment {
            return None;
        }
        return t.parent_ancestors().find(|n| {
            is_declaration(n) && n.text_range().start() >= doc.text_range().start()
                || is_declaration(n) && doc_comment(n).as_ref() == Some(doc)
        });
    }
    None
}

/// Nodes that PHPDoc documents.
pub fn is_declaration(node: &PhpSyntaxNode) -> bool {
    matches!(
        node.kind().node(),
        Some(
            N::FunctionDecl
                | N::ClassDecl
                | N::InterfaceDecl
                | N::TraitDecl
                | N::EnumDecl
                | N::MethodDecl
                | N::PropertyDecl
                | N::ClassConstDecl
                | N::EnumCase
                | N::Param
                | N::ConstDecl
                | N::Closure
                | N::ArrowFunction
                | N::ExprStmt
                | N::StaticVarStmt
                | N::GlobalStmt
                | N::ReturnStmt
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::ast::{Identifier, MethodDecl, Variable};
    use crate::php::parse;

    const SRC: &str = "<?php\n/** File doc */\n\nnamespace A;\n\n/**\n * The user.\n */\n#[Entity]\nfinal class User {\n    /** @var int */\n    // plain comment\n    private int $id;\n\n    #[Pure]\n    /** Name. */\n    public function name(): string {\n        $x = fn($y) => $y + 1;\n        return $this->n;\n    }\n}\n";

    fn at(needle: &str) -> TextSize {
        TextSize::new(SRC.find(needle).unwrap() as u32)
    }

    #[test]
    fn enclosing_nodes_and_lookups() {
        let root = parse(SRC).syntax_node();
        let offset = at("$y + 1");
        let class = enclosing_class(&root, offset).unwrap();
        assert_eq!(class.name().unwrap().name(), "User");
        let func = enclosing_function(&root, offset).unwrap();
        assert!(matches!(func, FunctionLike::ArrowFunction(_)));
        let outer = func
            .syntax()
            .parent()
            .and_then(|p| p.ancestors().find_map(FunctionLike::cast));
        assert!(matches!(outer, Some(FunctionLike::MethodDecl(_))));
        let stmt = enclosing_statement(&root, offset).unwrap();
        assert!(matches!(stmt, Stmt::ExprStmt(_)));
        let var: Variable = find_node_at_offset(&root, offset).unwrap();
        assert_eq!(var.name(), "y");
        // Between `$this` and `->`: the variable wins over punctuation.
        let end_of_this = at("$this") + TextSize::new(5);
        assert_eq!(
            significant_token_at(&root, end_of_this).unwrap().text(),
            "$this"
        );
        let ident: Identifier = find_node_at_offset(&root, at("name(")).unwrap();
        assert_eq!(ident.name(), "name");
        assert!(enclosing_class(&root, at("namespace")).is_none());
    }

    #[test]
    fn phpdoc_attaches_to_declarations() {
        let root = parse(SRC).syntax_node();
        let class = enclosing_class(&root, at("User")).unwrap();
        let doc = doc_comment(class.syntax()).unwrap();
        assert!(doc.text().contains("The user."));
        assert_eq!(documented_node(&doc).as_ref(), Some(class.syntax()));
        let prop = root
            .descendants()
            .find(|n| n.kind() == N::PropertyDecl)
            .unwrap();
        assert_eq!(doc_comment(&prop).unwrap().text(), "/** @var int */");
        let method: MethodDecl = find_node_at_offset(&root, at("name(")).unwrap();
        assert_eq!(doc_comment(method.syntax()).unwrap().text(), "/** Name. */");
        // The file doc is followed by `namespace`, not a declaration.
        let file_doc = root
            .descendants_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .find(|t| t.text() == "/** File doc */")
            .unwrap();
        assert!(documented_node(&file_doc).is_none());
    }
}
