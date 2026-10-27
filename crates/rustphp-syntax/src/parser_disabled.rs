//! Explicit unsupported Python parse in PHP-only builds. PHP has its own
//! lexer, parser, AST and CST in [`crate::php`].

use rowan::{GreenNode, GreenNodeBuilder, NodeOrToken};
use rustphp_core::Diagnostic;

use crate::syntax_kind::{SyntaxKind, SyntaxNode, SyntaxToken};

/// The lossless unsupported-source tree and its diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parse {
    green: GreenNode,
    errors: Vec<Diagnostic>,
}

impl Parse {
    pub fn syntax_node(&self) -> SyntaxNode {
        SyntaxNode::new_root(self.green.clone())
    }

    pub fn green(&self) -> &GreenNode {
        &self.green
    }

    pub fn errors(&self) -> &[Diagnostic] {
        &self.errors
    }

    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

fn unsupported(source: &str) -> Parse {
    let (_, errors) = crate::lexer::tokenize(source);
    let mut builder = GreenNodeBuilder::new();
    builder.start_node(SyntaxKind::MODULE.into());
    if !source.is_empty() {
        builder.start_node(SyntaxKind::ERROR.into());
        builder.token(SyntaxKind::ERROR_TOKEN.into(), source);
        builder.finish_node();
    }
    builder.finish_node();
    Parse {
        green: builder.finish(),
        errors,
    }
}

/// Python syntax is unavailable without the `python` feature. The result
/// retains every input byte in an ERROR node and reports that limitation.
pub fn parse(source: &str) -> Parse {
    unsupported(source)
}

/// Python expression parsing is likewise unavailable without `python`.
pub fn parse_expression(source: &str) -> Parse {
    unsupported(source)
}

/// Debug rendering of the unsupported Python tree, without compiling its parser.
pub fn debug_tree(node: &SyntaxNode) -> String {
    fn walk(element: NodeOrToken<SyntaxNode, SyntaxToken>, depth: usize, output: &mut String) {
        let pad = "  ".repeat(depth);
        match element {
            NodeOrToken::Node(node) => {
                output.push_str(&format!("{pad}{:?}@{:?}\n", node.kind(), node.text_range()));
                for child in node.children_with_tokens() {
                    walk(child, depth + 1, output);
                }
            }
            NodeOrToken::Token(token) => {
                if !token.kind().is_trivia() {
                    output.push_str(&format!(
                        "{pad}{:?}@{:?} {:?}\n",
                        token.kind(),
                        token.text_range(),
                        token.text()
                    ));
                }
            }
        }
    }
    let mut output = String::new();
    walk(NodeOrToken::Node(node.clone()), 0, &mut output);
    output
}

/// Compact S-expression for clients displaying unsupported Python syntax.
pub fn sexp(node: &SyntaxNode) -> String {
    fn walk(element: NodeOrToken<SyntaxNode, SyntaxToken>, output: &mut String) {
        match element {
            NodeOrToken::Node(node) => {
                output.push('(');
                output.push_str(&format!("{:?}", node.kind()));
                for child in node.children_with_tokens() {
                    if let NodeOrToken::Token(token) = &child {
                        if token.kind().is_trivia() {
                            continue;
                        }
                    }
                    output.push(' ');
                    walk(child, output);
                }
                output.push(')');
            }
            NodeOrToken::Token(token) => output.push_str(token.text()),
        }
    }
    let mut output = String::new();
    walk(NodeOrToken::Node(node.clone()), &mut output);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_python_parse_preserves_utf8_bytes_and_error_tree() {
        for source in ["", "def greet(name):\n    return 'π🙂'\n"] {
            for parsed in [parse(source), parse_expression(source)] {
                let root = parsed.syntax_node();
                assert_eq!(root.kind(), SyntaxKind::MODULE);
                assert_eq!(root.text().to_string(), source);
                assert_eq!(parsed.errors().len(), 1);
                assert!(parsed.errors()[0]
                    .message
                    .contains("Python tokenization requires the python feature"));
                if !source.is_empty() {
                    let child = root.first_child().unwrap();
                    assert_eq!(child.kind(), SyntaxKind::ERROR);
                    assert_eq!(child.first_token().unwrap().kind(), SyntaxKind::ERROR_TOKEN);
                    assert!(debug_tree(&root).contains("ERROR_TOKEN"));
                    assert!(sexp(&root).starts_with("(MODULE (ERROR "));
                }
            }
        }
        let php = "<?php function greet(): void {}";
        assert!(crate::php::parse(php).errors().is_empty());
    }
}
