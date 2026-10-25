//! Code › Unwrap/Remove for PHP (roadmap "PHP surround / unwrap", P4
//! part): the innermost `if`/`elseif`/`else`/`while`/`do-while`/`for`/
//! `foreach`/`switch`-free `try` or plain `{ }` block around the caret is
//! replaced by its statements (dedented one level); on an `else` the
//! `else` branch is removed instead.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |i| i + 1)
}

fn indent_of(text: &str, offset: usize) -> String {
    let start = line_start(text, offset);
    text[start..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// The statements of `block` (`{ … }`) re-indented to `indent`.
fn inner(text: &str, block: &PhpSyntaxNode, indent: &str) -> String {
    let range = block.text_range();
    let body = &text[usize::from(range.start())..usize::from(range.end())];
    let body = body.trim();
    let body = body
        .strip_prefix('{')
        .and_then(|b| b.strip_suffix('}'))
        .unwrap_or(body);
    let lines: Vec<&str> = body.trim_matches('\n').trim_end().lines().collect();
    let common = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if l.trim().is_empty() {
                String::new()
            } else {
                let stripped = &l[common.min(l.len() - l.trim_start().len())..];
                if i == 0 {
                    stripped.to_string()
                } else {
                    format!("{indent}{stripped}")
                }
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The unwrap or remove edit at `offset`: a title and the replacement.
pub fn unwrap_at(
    text: &str,
    root: &PhpSyntaxNode,
    offset: TextSize,
) -> Option<(String, TextRange, String)> {
    let token = rustphp_syntax::php::query::token_at_offset(root, offset)
        .right_biased()
        .or_else(|| rustphp_syntax::php::query::token_at_offset(root, offset).left_biased())?;
    for node in token.parent()?.ancestors() {
        match kind(&node)? {
            N::ElseClause => {
                // Remove the else branch (from the end of the previous block).
                let start = node
                    .prev_sibling()
                    .map(|p| p.text_range().end())
                    .unwrap_or(node.text_range().start());
                return Some((
                    "Remove 'else'".into(),
                    TextRange::new(start, node.text_range().end()),
                    String::new(),
                ));
            }
            N::IfStmt
            | N::WhileStmt
            | N::ForStmt
            | N::ForeachStmt
            | N::DoWhileStmt
            | N::TryStmt => {
                let stmt = ast::IfStmt::cast(node.clone());
                if stmt.as_ref().is_some_and(|s| s.is_alternative()) {
                    return None;
                }
                let block = node.children().find(|c| kind(c) == Some(N::Block))?;
                let indent = indent_of(text, usize::from(node.text_range().start()));
                let keyword = ast::significant_tokens(&node)
                    .next()
                    .map(|t| t.text().to_string())
                    .unwrap_or_default();
                let mut body = inner(text, &block, &indent);
                // `if … else …`: keep the else branch's statements after the if's.
                if let Some(s) = &stmt {
                    if s.else_ifs().next().is_some() {
                        return None;
                    }
                    if let Some(else_block) = s
                        .else_clause()
                        .and_then(|e| e.syntax().children().find(|c| kind(c) == Some(N::Block)))
                    {
                        let rest = inner(text, &else_block, &indent);
                        if !rest.is_empty() {
                            body = format!("{body}\n{indent}{rest}");
                        }
                    }
                }
                return Some((format!("Unwrap '{keyword}'"), node.text_range(), body));
            }
            N::Block => {
                let parent = node.parent()?;
                if matches!(
                    kind(&parent),
                    Some(N::Block | N::SourceFile | N::CaseClause | N::AltBlock)
                ) {
                    let indent = indent_of(text, usize::from(node.text_range().start()));
                    return Some((
                        "Unwrap braces".into(),
                        node.text_range(),
                        inner(text, &node, &indent),
                    ));
                }
            }
            N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction | N::ClassDecl => {
                return None
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(source: &str) -> Option<(String, String)> {
        let at = source.find("<|>").unwrap();
        let text = source.replace("<|>", "");
        let parse = rustphp_syntax::php::parse(&text);
        let (title, range, new) =
            unwrap_at(&text, &parse.syntax_node(), TextSize::from(at as u32))?;
        let mut out = text.clone();
        out.replace_range(usize::from(range.start())..usize::from(range.end()), &new);
        Some((title, out))
    }

    #[test]
    fn unwraps_statements_and_removes_else() {
        let (title, out) = apply("<?php\nfunction f($a) {\n    if ($a) {\n        echo <|>1;\n        echo 2;\n    }\n}\n").unwrap();
        assert_eq!(title, "Unwrap 'if'");
        assert_eq!(
            out,
            "<?php\nfunction f($a) {\n    echo 1;\n    echo 2;\n}\n"
        );
        let (title, out) = apply("<?php\nif ($a) {\n    x();\n} else {\n    <|>y();\n}\n").unwrap();
        assert_eq!(title, "Remove 'else'");
        assert_eq!(out, "<?php\nif ($a) {\n    x();\n}\n");
        let (title, out) = apply("<?php\nforeach ($xs as $x) {\n    <|>echo $x;\n}\n").unwrap();
        assert_eq!(title, "Unwrap 'foreach'");
        assert_eq!(out, "<?php\necho $x;\n");
        let (title, out) =
            apply("<?php\ntry {\n    <|>run();\n} catch (\\Exception $e) {\n    log();\n}\n")
                .unwrap();
        assert_eq!(title, "Unwrap 'try'");
        assert_eq!(out, "<?php\nrun();\n");
        let (title, out) = apply("<?php\nif ($a) {\n    <|>x();\n} else {\n    y();\n}\n").unwrap();
        assert_eq!(title, "Unwrap 'if'");
        assert_eq!(out, "<?php\nx();\ny();\n");
    }
}
