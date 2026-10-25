//! Unwrap/Remove for PHP (Ctrl+Shift+Delete, roadmap "PHP surround /
//! unwrap"): the innermost `if`/`elseif`/`else`/`while`/`do`/`for`/
//! `foreach`/`try` around the caret is replaced by the body the caret is
//! in (one indentation level less); in a `catch`/`finally` the clause is
//! removed; plain braces are unwrapped.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::{parse, PhpNodeKind as N, PhpSyntaxNode};

/// One unwrap edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unwrap {
    /// `Unwrap 'if'`, `Remove 'catch'`, …
    pub label: String,
    pub range: TextRange,
    pub replacement: String,
}

fn kind(n: &PhpSyntaxNode) -> Option<N> {
    n.kind().node()
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

/// The statements inside `block` (between its braces), re-indented to the
/// indentation of the line `statement_start` is on.
fn body_text(text: &str, block: &PhpSyntaxNode, statement_start: usize) -> String {
    let range = block.text_range();
    let (start, end) = (usize::from(range.start()), usize::from(range.end()));
    let inner = &text[(start + 1).min(end)..end.saturating_sub(1).max(start + 1)];
    let mut lines: Vec<&str> = inner.lines().collect();
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let target = indent_of(&text[line_start(text, statement_start)..]);
    if lines.len() == 1 && !inner.contains('\n') {
        // `{ foo(); }` on one line.
        return format!(
            "{}{}",
            &text[line_start(text, statement_start)..][..target],
            lines[0].trim()
        );
    }
    let body = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| indent_of(l))
        .min()
        .unwrap_or(target);
    let shift = body.saturating_sub(target);
    lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                l.chars().skip(shift).collect()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whole lines covering `node` (when nothing else shares them), else the node.
fn statement_range(text: &str, node: &PhpSyntaxNode) -> (usize, usize) {
    let range = node.text_range();
    let (start, end) = (usize::from(range.start()), usize::from(range.end()));
    let ls = line_start(text, start);
    let le = line_end(text, end);
    let alone = text[ls..start].trim().is_empty() && text[end..le].trim().is_empty();
    if alone {
        (ls, le)
    } else {
        (start, end)
    }
}

/// The unwrap at `offset`, if the caret is inside a construct's body.
pub fn unwrap_at(text: &str, offset: usize) -> Option<Unwrap> {
    let parse = parse(text);
    let root = parse.syntax_node();
    let at = TextSize::new(offset.min(text.len()) as u32);
    let token = root.token_at_offset(at).left_biased()?;
    for block in token
        .parent_ancestors()
        .filter(|n| kind(n) == Some(N::Block))
    {
        let r = block.text_range();
        // Strictly inside the braces.
        if !(r.start() < at && at < r.end()) {
            continue;
        }
        let Some(parent) = block.parent() else {
            continue;
        };
        let (label, statement, body_block) = match kind(&parent) {
            Some(N::IfStmt) => ("Unwrap 'if'", parent.clone(), block.clone()),
            Some(N::ElseIfClause) => {
                let stmt = parent.ancestors().find(|n| kind(n) == Some(N::IfStmt))?;
                ("Unwrap 'elseif'", stmt, block.clone())
            }
            Some(N::ElseClause) => {
                let stmt = parent.ancestors().find(|n| kind(n) == Some(N::IfStmt))?;
                ("Unwrap 'else'", stmt, block.clone())
            }
            Some(N::WhileStmt) => ("Unwrap 'while'", parent.clone(), block.clone()),
            Some(N::DoWhileStmt) => ("Unwrap 'do'", parent.clone(), block.clone()),
            Some(N::ForStmt) => ("Unwrap 'for'", parent.clone(), block.clone()),
            Some(N::ForeachStmt) => ("Unwrap 'foreach'", parent.clone(), block.clone()),
            Some(N::TryStmt) => ("Unwrap 'try'", parent.clone(), block.clone()),
            Some(N::CatchClause | N::FinallyClause) => {
                let try_stmt = parent.ancestors().find(|n| kind(n) == Some(N::TryStmt))?;
                let handlers = try_stmt
                    .children()
                    .filter(|c| matches!(kind(c), Some(N::CatchClause | N::FinallyClause)))
                    .count();
                let what = if kind(&parent) == Some(N::CatchClause) {
                    "catch"
                } else {
                    "finally"
                };
                if handlers > 1 {
                    // Remove the clause (and the whitespace before it).
                    let r = parent.text_range();
                    let end = usize::from(r.end());
                    let mut start = usize::from(r.start());
                    while start > 0 && text.as_bytes()[start - 1].is_ascii_whitespace() {
                        start -= 1;
                    }
                    return Some(Unwrap {
                        label: format!("Remove '{what}'"),
                        range: TextRange::new(
                            TextSize::new(start as u32),
                            TextSize::new(end as u32),
                        ),
                        replacement: String::new(),
                    });
                }
                // The only handler: unwrap the `try` body.
                let try_block = try_stmt.children().find(|c| kind(c) == Some(N::Block))?;
                (
                    if what == "catch" {
                        "Remove 'catch' (unwrap 'try')"
                    } else {
                        "Remove 'finally' (unwrap 'try')"
                    },
                    try_stmt.clone(),
                    try_block,
                )
            }
            // Plain braces: a block statement.
            Some(N::Block | N::SourceFile) => ("Unwrap braces", block.clone(), block.clone()),
            _ => continue,
        };
        let (start, end) = statement_range(text, &statement);
        let replacement = body_text(
            text,
            &body_block,
            usize::from(statement.text_range().start()),
        );
        return Some(Unwrap {
            label: label.to_string(),
            range: TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32)),
            replacement,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, marker: &str) -> (String, String) {
        let offset = text.find(marker).unwrap();
        let u = unwrap_at(&text.replace('|', ""), offset).unwrap();
        let clean = text.replace('|', "");
        let mut out = clean.clone();
        out.replace_range(
            usize::from(u.range.start())..usize::from(u.range.end()),
            &u.replacement,
        );
        (u.label, out)
    }

    #[test]
    fn unwraps_if_else_loops_and_try() {
        let src = "<?php\nfunction f($a) {\n    if ($a) {\n        foo(|);\n        bar();\n    } else {\n        baz();\n    }\n}\n";
        let (label, out) = apply(src, "|");
        assert_eq!(label, "Unwrap 'if'");
        assert_eq!(out, "<?php\nfunction f($a) {\n    foo();\n    bar();\n}\n");
        let src = "<?php\nif ($a) {\n    foo();\n} else {\n    baz(|);\n}\n";
        let (label, out) = apply(src, "|");
        assert_eq!(label, "Unwrap 'else'");
        assert_eq!(out, "<?php\nbaz();\n");
        let src = "<?php\nforeach ($xs as $x) {\n    echo $x|;\n}\n";
        assert_eq!(
            apply(src, "|"),
            ("Unwrap 'foreach'".into(), "<?php\necho $x;\n".into())
        );
        let src =
            "<?php\ntry {\n    risky();\n} catch (A $e) {\n    log(|$e);\n} catch (B $e) {\n}\n";
        let (label, out) = apply(src, "|");
        assert_eq!(label, "Remove 'catch'");
        assert_eq!(out, "<?php\ntry {\n    risky();\n} catch (B $e) {\n}\n");
        let src = "<?php\ntry {\n    risky(|);\n} finally {\n    done();\n}\n";
        assert_eq!(
            apply(src, "|"),
            ("Unwrap 'try'".into(), "<?php\nrisky();\n".into())
        );
        // Function bodies are not unwrapped.
        let src = "<?php\nfunction g() {\n    return 1|;\n}\n";
        let offset = src.find('|').unwrap();
        assert!(unwrap_at(&src.replace('|', ""), offset).is_none());
    }
}
