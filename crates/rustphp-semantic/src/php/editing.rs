//! Structure-aware PHP editing on the native CST (roadmap "PHP
//! structure-aware editing", "Complete Current Statement for PHP", "PHP
//! exit-point / exception highlighting"): Extend Selection, Move Statement
//! Up/Down, Move Element Left/Right, PHP-aware Join Lines, Complete Current
//! Statement and the exit-point / thrown-exception highlights.
//!
//! Everything works on the text alone (plus the semantic database for the
//! exception types of `catch`), so the editor can call it synchronously.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::PhpAstNode;
use rustphp_syntax::php::query::{doc_comment, documented_node, significant_token_at};
use rustphp_syntax::php::{
    parse, tokenize, PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T,
};
use rustphp_syntax::rowan::NodeOrToken;

use super::db::PhpDb;
use super::names::NameContext;

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

fn ts(n: usize) -> TextSize {
    TextSize::new(n as u32)
}

/// The range from the first to the last significant token of `node`.
fn significant_range(node: &PhpSyntaxNode) -> Option<TextRange> {
    let mut tokens = node
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia() || t.kind().token() == Some(T::DocComment));
    let first = tokens.next()?;
    let last = tokens.last().unwrap_or_else(|| first.clone());
    Some(TextRange::new(
        first.text_range().start(),
        last.text_range().end(),
    ))
}

/// The inside of a `{ … }` / `( … )` / `[ … ]` node, between its delimiters
/// (trimmed of whitespace).
fn inner_range(node: &PhpSyntaxNode) -> Option<TextRange> {
    let tokens: Vec<PhpSyntaxToken> = node
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .collect();
    let open = tokens
        .iter()
        .find(|t| matches!(t.kind().token(), Some(T::LBrace | T::LParen | T::LBracket)))?;
    let close = tokens
        .iter()
        .rev()
        .find(|t| matches!(t.kind().token(), Some(T::RBrace | T::RParen | T::RBracket)))?;
    if close.text_range().start() <= open.text_range().end() {
        return None;
    }
    // Trim to the significant content.
    let inner = node
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| {
            t.text_range().start() >= open.text_range().end()
                && t.text_range().end() <= close.text_range().start()
                && !t.kind().is_trivia()
        })
        .map(|t| t.text_range())
        .reduce(|a, b| a.cover(b))?;
    Some(inner)
}

/// Ctrl+W: the next larger syntactic range around `range` (string
/// content, token, expression, statement, block contents, block, member,
/// class, file).
pub fn extend_selection(text: &str, range: TextRange) -> Option<TextRange> {
    let parse = parse(text);
    let root = parse.syntax_node();
    let whole = TextRange::new(ts(0), ts(text.len()));
    let element = root.covering_element(range);
    let mut node = match element {
        NodeOrToken::Token(t) => {
            let r = t.text_range();
            // The inside of a string literal before the literal itself.
            if matches!(t.kind().token(), Some(T::ConstantEncapsedString)) && r.len() >= ts(2) {
                let inner = TextRange::new(r.start() + ts(1), r.end() - ts(1));
                if inner.contains_range(range) && inner != range && !inner.is_empty() {
                    return Some(inner);
                }
            }
            if !t.kind().is_trivia() && r.contains_range(range) && r != range {
                return Some(r);
            }
            t.parent()?
        }
        NodeOrToken::Node(n) => n,
    };
    loop {
        if matches!(
            kind(&node),
            Some(
                N::Block
                    | N::MemberList
                    | N::ArgList
                    | N::ParamList
                    | N::ArrayExpr
                    | N::MatchArmList
            )
        ) {
            if let Some(inner) = inner_range(&node) {
                if inner.contains_range(range) && inner != range {
                    return Some(inner);
                }
            }
        }
        if let Some(r) = significant_range(&node) {
            // A declaration with its doc comment.
            let r = doc_comment(&node)
                .map(|d| d.text_range().cover(r))
                .filter(|_| {
                    rustphp_syntax::php::query::is_declaration(&node)
                        && !matches!(kind(&node), Some(N::ExprStmt | N::ReturnStmt | N::Param))
                })
                .map_or(r, |with_doc| {
                    if r.contains_range(range) && r != range {
                        r
                    } else {
                        with_doc
                    }
                });
            if r.contains_range(range) && r != range {
                return Some(r);
            }
        }
        match node.parent() {
            Some(p) => node = p,
            None => return (whole != range).then_some(whole),
        }
    }
}

// ----- statements and members ---------------------------------------------------------

fn is_unit(node: &PhpSyntaxNode) -> bool {
    let Some(k) = kind(node) else {
        return false;
    };
    let member = matches!(
        k,
        N::MethodDecl | N::PropertyDecl | N::ClassConstDecl | N::EnumCase | N::TraitUse
    );
    let statement = rustphp_syntax::php::ast::Stmt::can_cast(node.kind()) || k == N::CaseClause;
    (member || statement)
        && node.parent().is_some_and(|p| {
            matches!(
                kind(&p),
                Some(
                    N::SourceFile
                        | N::Block
                        | N::MemberList
                        | N::AltBlock
                        | N::CaseList
                        | N::CaseClause
                        | N::NamespaceDecl
                )
            )
        })
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// The whole lines of a statement/member with the comment lines attached
/// above it; `None` when it shares a line with other code.
fn unit_lines(text: &str, node: &PhpSyntaxNode) -> Option<TextRange> {
    let r = significant_range(node)?;
    let r = doc_comment(node).map_or(r, |d| d.text_range().cover(r));
    let start = usize::from(r.start());
    let end = usize::from(r.end());
    let ls = line_start(text, start);
    let le = line_end(text, end);
    if !text[ls..start].trim().is_empty() || !text[end..le].trim().is_empty() {
        // Only a trailing line comment may follow.
        let rest = text[end..le].trim();
        if !text[ls..start].trim().is_empty() || !(rest.starts_with("//") || rest.starts_with('#'))
        {
            return None;
        }
    }
    // Attached comment lines above (no blank line in between).
    let mut first = ls;
    while first > 0 {
        let prev_start = line_start(text, first - 1);
        let prev = text[prev_start..first - 1].trim();
        if prev.starts_with("//")
            || prev.starts_with('#') && !prev.starts_with("#[")
            || prev.starts_with("/*")
            || prev.starts_with('*')
        {
            first = prev_start;
        } else {
            break;
        }
    }
    Some(TextRange::new(ts(first), ts(le)))
}

/// What Move Statement Up/Down does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatementMove {
    /// Swap the two line ranges: `(moved, neighbour)`.
    Swap(TextRange, TextRange),
    /// At the start/end of its block: nothing moves.
    Stay,
    /// No statement here (blank line, a line shared by several): move lines.
    Lines,
}

/// Ctrl+Shift+Up/Down at `sel`.
pub fn move_statement(text: &str, sel: TextRange, down: bool) -> StatementMove {
    let parse = parse(text);
    let root = parse.syntax_node();
    let at = |offset: usize| {
        let ls = line_start(text, offset.min(text.len()));
        let le = line_end(text, ls);
        let first_code = text[ls..le]
            .find(|c: char| !c.is_whitespace())
            .map(|i| ls + i)?;
        significant_token_at(&root, ts(first_code + 1).min(ts(text.len())))
    };
    let Some(token) = at(usize::from(sel.start())) else {
        return StatementMove::Lines;
    };
    // The outermost unit starting on this line (inside the selection's line).
    let line = TextRange::new(
        ts(line_start(text, usize::from(sel.start()))),
        ts(line_end(text, usize::from(sel.start()))),
    );
    let mut unit = None;
    for node in token.parent_ancestors() {
        // Statements that start on this line: keep the outermost.
        if significant_range(&node).is_some_and(|r| r.start() < line.start()) {
            break;
        }
        if is_unit(&node) {
            if let Some(lines) = unit_lines(text, &node) {
                unit = Some((node.clone(), lines));
            }
        }
    }
    let Some((node, lines)) = unit else {
        return StatementMove::Lines;
    };
    let mut sibling = if down {
        node.next_sibling()
    } else {
        node.prev_sibling()
    };
    while let Some(s) = &sibling {
        if is_unit(s) {
            break;
        }
        sibling = if down {
            s.next_sibling()
        } else {
            s.prev_sibling()
        };
    }
    let Some(sibling) = sibling else {
        return StatementMove::Stay;
    };
    match unit_lines(text, &sibling) {
        Some(other) => StatementMove::Swap(lines, other),
        None => StatementMove::Lines,
    }
}

/// Ctrl+Alt+Shift+Left/Right: the list element at `offset` (argument,
/// parameter, array item, `implements` name, `use` clause, match
/// condition) and its neighbour.
pub fn element_swap(text: &str, offset: TextSize, right: bool) -> Option<(TextRange, TextRange)> {
    let parse = parse(text);
    let root = parse.syntax_node();
    let token = significant_token_at(&root, offset)?;
    for node in token.parent_ancestors() {
        let Some(parent) = node.parent() else { break };
        let element = match kind(&parent) {
            Some(N::ArgList) => kind(&node) == Some(N::Arg),
            Some(N::ParamList) => kind(&node) == Some(N::Param),
            Some(N::ArrayExpr | N::ListExpr) => kind(&node) == Some(N::ArrayItem),
            Some(N::NameList) => kind(&node) == Some(N::Name),
            Some(N::UseDecl | N::UseClauseList) => kind(&node) == Some(N::UseClause),
            _ => false,
        };
        if !element {
            continue;
        }
        let siblings: Vec<PhpSyntaxNode> = parent
            .children()
            .filter(|c| kind(c) == kind(&node))
            .collect();
        let i = siblings.iter().position(|s| *s == node)?;
        let j = if right { i + 1 } else { i.checked_sub(1)? };
        let other = siblings.get(j)?;
        return Some((significant_range(&node)?, significant_range(other)?));
    }
    None
}

/// PHP-aware Join Lines of `current` and `next` (both whole lines):
/// adjacent string literals are merged (`'a' .` + `'b'`), `use` statements
/// become one, a chained call keeps no space before `->`. `None`: the
/// generic join applies.
pub fn join_lines(current: &str, next: &str) -> Option<String> {
    let cur = current.trim_end();
    let nxt = next.trim_start();
    // `'abc' .` + `'def';` / `'abc'` + `. 'def'`.
    let (left, right) = if let Some(left) = cur.strip_suffix('.') {
        (left.trim_end(), nxt)
    } else if let Some(right) = nxt.strip_prefix('.') {
        (cur, right.trim_start())
    } else {
        ("", "")
    };
    if !left.is_empty() {
        for q in ['\'', '"'] {
            if left.ends_with(q) && right.starts_with(q) && left.len() >= 2 {
                let head = &left[..left.len() - 1];
                let tail = &right[1..];
                // The closing quote must end a literal of that quote.
                if head.chars().filter(|c| *c == q).count() % 2 == 1 {
                    return Some(format!("{head}{tail}"));
                }
            }
        }
        if cur.ends_with('.') {
            return Some(format!("{cur} {nxt}"));
        }
    }
    // `use A\B;` + `use A\C;` → `use A\B, A\C;`.
    if let (Some(a), Some(b)) = (
        cur.trim_start().strip_prefix("use "),
        nxt.strip_prefix("use "),
    ) {
        let kind_of = |s: &str| {
            if s.starts_with("function ") {
                "function"
            } else if s.starts_with("const ") {
                "const"
            } else {
                ""
            }
        };
        if let (Some(a), Some(b)) = (a.strip_suffix(';'), b.strip_suffix(';')) {
            if kind_of(a) == kind_of(b) && !a.contains('{') && !b.contains('{') {
                let k = kind_of(b);
                let b = b.strip_prefix(k).unwrap_or(b).trim_start();
                let indent = &current[..current.len() - current.trim_start().len()];
                return Some(format!("{indent}use {a}, {b};"));
            }
        }
    }
    // A chained call continues without a space.
    if nxt.starts_with("->") || nxt.starts_with("?->") || nxt.starts_with("::") {
        return Some(format!("{cur}{nxt}"));
    }
    None
}

// ----- Complete Current Statement ----------------------------------------------------------

/// Ctrl+Shift+Enter on the line at `caret`: the edits and the caret after
/// them.
pub fn complete_statement(
    text: &str,
    caret: TextSize,
    indent_unit: &str,
) -> Option<(Vec<(TextRange, String)>, TextSize)> {
    let at = usize::from(caret).min(text.len());
    let ls = line_start(text, at);
    let le = line_end(text, at);
    let line = &text[ls..le];
    let trimmed = line.trim();
    let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
    let code_end = ls + line.trim_end().len();
    let (tokens, _) = tokenize(&format!("<?php {line}"));
    let mut parens: Vec<char> = Vec::new();
    let mut last = None;
    for t in &tokens {
        if t.kind.is_trivia() || t.kind == T::OpenTag {
            continue;
        }
        match t.kind {
            T::LParen => parens.push(')'),
            T::LBracket => parens.push(']'),
            T::RParen | T::RBracket => {
                parens.pop();
            }
            _ => {}
        }
        last = Some(t.kind);
    }
    if trimmed.is_empty() {
        return None;
    }
    let closers: String = parens.iter().rev().collect();
    let first_word: String = trimmed
        .trim_start_matches('}')
        .trim_start()
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect::<String>()
        .to_ascii_lowercase();
    let block_keyword = matches!(
        first_word.as_str(),
        "if" | "elseif"
            | "while"
            | "for"
            | "foreach"
            | "switch"
            | "catch"
            | "else"
            | "try"
            | "do"
            | "finally"
    );
    let declaration = {
        let words: Vec<String> = trimmed
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty())
            .map(|w| w.to_ascii_lowercase())
            .collect();
        let decl = words
            .iter()
            .take_while(|w| {
                matches!(
                    w.as_str(),
                    "public"
                        | "protected"
                        | "private"
                        | "static"
                        | "abstract"
                        | "final"
                        | "readonly"
                        | "function"
                        | "class"
                        | "interface"
                        | "trait"
                        | "enum"
                )
            })
            .any(|w| {
                matches!(
                    w.as_str(),
                    "function" | "class" | "interface" | "trait" | "enum"
                )
            });
        decl.then(|| {
            words
                .iter()
                .find(|w| {
                    matches!(
                        w.as_str(),
                        "function" | "class" | "interface" | "trait" | "enum"
                    )
                })
                .cloned()
                .unwrap_or_default()
        })
    };
    let next_line_start = (le + 1).min(text.len());
    let body_indent = format!("{indent}{indent_unit}");
    let ends_with_brace = trimmed.ends_with('{');
    let end = ts(code_end);
    if block_keyword
        || declaration.as_deref() == Some("function") && !abstract_or_interface(text, at, trimmed)
        || matches!(
            declaration.as_deref(),
            Some("class" | "interface" | "trait" | "enum")
        )
    {
        if ends_with_brace {
            // Already open: go to (or create) the body line.
            let next = &text[next_line_start..line_end(text, next_line_start)];
            if le < text.len() && next.trim().is_empty() {
                let pos = next_line_start + next.len();
                return Some((
                    vec![(
                        TextRange::new(ts(next_line_start), ts(pos)),
                        body_indent.clone(),
                    )],
                    ts(next_line_start + body_indent.len()),
                ));
            }
            let insert = format!("\n{body_indent}");
            return Some((
                vec![(TextRange::empty(end), insert.clone())],
                end + ts(insert.len()),
            ));
        }
        let header = closers.clone();
        let needs_parens = matches!(
            first_word.as_str(),
            "if" | "elseif" | "while" | "for" | "foreach" | "switch" | "catch"
        ) && !trimmed.contains('(');
        let header = if needs_parens {
            " ()".to_string()
        } else {
            header
        };
        let brace_on_next_line = declaration.is_some();
        let insert = if brace_on_next_line {
            format!("{header}\n{indent}{{\n{body_indent}\n{indent}}}")
        } else {
            format!("{header} {{\n{body_indent}\n{indent}}}")
        };
        let caret_in = if needs_parens {
            usize::from(end) + 2
        } else if brace_on_next_line {
            usize::from(end) + header.len() + 1 + indent.len() + 2 + body_indent.len()
        } else {
            usize::from(end) + header.len() + 3 + body_indent.len()
        };
        let suffix = if first_word == "do" { " while ();" } else { "" };
        return Some((
            vec![(TextRange::new(end, ts(le)), format!("{insert}{suffix}"))],
            ts(caret_in),
        ));
    }
    let complete = matches!(
        last,
        Some(T::Semicolon | T::LBrace | T::RBrace | T::Colon | T::Comma)
    ) && closers.is_empty();
    if complete || trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*')
    {
        // Already complete: a new line below.
        let insert = format!("\n{indent}");
        let at_end = ts(le);
        return Some((
            vec![(TextRange::empty(at_end), insert.clone())],
            at_end + ts(insert.len()),
        ));
    }
    let insert = format!("{closers};");
    Some((
        vec![(TextRange::new(end, ts(le)), insert.clone())],
        end + ts(insert.len()),
    ))
}

/// A method declaration without a body: in an interface or `abstract`.
fn abstract_or_interface(text: &str, at: usize, line: &str) -> bool {
    if line.split_whitespace().any(|w| w == "abstract") {
        return true;
    }
    let parse = parse(text);
    let root = parse.syntax_node();
    significant_token_at(&root, ts(at))
        .and_then(|t| {
            t.parent_ancestors().find(|a| {
                matches!(
                    kind(a),
                    Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl)
                )
            })
        })
        .is_some_and(|d| kind(&d) == Some(N::InterfaceDecl))
}

// ----- exit points and exceptions -------------------------------------------------------------

fn is_function_like(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction | N::PropertyHook)
    )
}

/// Nodes inside `body` that belong to it (not to nested functions or classes).
fn own_descendants(body: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    let mut out = Vec::new();
    let mut stack: Vec<PhpSyntaxNode> = body.children().collect();
    while let Some(n) = stack.pop() {
        if is_function_like(&n) || matches!(kind(&n), Some(N::AnonymousClass | N::ClassDecl)) {
            continue;
        }
        stack.extend(n.children());
        out.push(n);
    }
    out.sort_by_key(|n| n.text_range().start());
    out
}

fn first_token_range(node: &PhpSyntaxNode) -> Option<TextRange> {
    node.first_token().map(|t| t.text_range())
}

/// The exit points of a function: `return`, `throw`, `yield`, `exit`/`die`.
fn exit_points_of(func: &PhpSyntaxNode) -> Vec<TextRange> {
    let mut out = Vec::new();
    for n in own_descendants(func) {
        if matches!(
            kind(&n),
            Some(N::ReturnStmt | N::ThrowExpr | N::YieldExpr | N::YieldFromExpr | N::ExitExpr)
        ) {
            if let Some(r) = first_token_range(&n) {
                out.push(r);
            }
        }
    }
    out
}

/// The class a `throw new X(...)` throws (resolved), and the throw's range.
fn thrown_classes(body: &PhpSyntaxNode, names: &NameContext) -> Vec<(TextRange, Option<String>)> {
    own_descendants(body)
        .into_iter()
        .filter(|n| kind(n) == Some(N::ThrowExpr))
        .map(|n| {
            let class = n
                .children()
                .find(|c| kind(c) == Some(N::NewExpr))
                .and_then(|new| new.children().find(|c| kind(c) == Some(N::Name)))
                .and_then(|name| name.first_token())
                .map(|t| names.resolve_class_name(t.text()));
            (
                significant_range(&n).unwrap_or_else(|| n.text_range()),
                class,
            )
        })
        .collect()
}

/// The highlights for the caret at `offset`: on `function`/`fn`/`return`/
/// `throw`/`yield` the function's exit points; on `catch (X $e)` the throws
/// of `X` (or a subclass) in the `try` block; on `@throws X` in a doc
/// comment the documented function's throws of `X`. `None`: no such
/// context (the usual usage highlighting applies).
pub fn exit_point_highlights(
    text: &str,
    offset: TextSize,
    db: Option<&PhpDb>,
) -> Option<Vec<TextRange>> {
    exit_point_highlights_in(text, offset, db, None)
}

/// [`exit_point_highlights`] for the file `path` of `db` (its overlay holds
/// `text`): a `catch (X $e)` also highlights the calls in the `try` block
/// whose callee declares `@throws X` (or a subclass).
pub fn exit_point_highlights_in(
    text: &str,
    offset: TextSize,
    db: Option<&PhpDb>,
    path: Option<&std::path::Path>,
) -> Option<Vec<TextRange>> {
    // The file's overlay holds `text`: its parse is cached (no whole-file
    // parse per caret move).
    let parse = db
        .zip(path)
        .filter(|(db, path)| db.text(path).as_deref() == Some(text))
        .and_then(|(db, path)| db.parse(path))
        .unwrap_or_else(|| parse(text));
    let root = parse.syntax_node();
    let token = significant_token_at(&root, offset)?;
    let names = NameContext::at(&root, offset);
    let is_subclass = |class: &str, of: &str| {
        class.eq_ignore_ascii_case(of)
            || of.eq_ignore_ascii_case("Throwable")
            || db.is_some_and(|db| db.is_subclass(class, of))
    };
    match token.kind().token()? {
        T::Function | T::Fn => {
            let func = token.parent().filter(is_function_like)?;
            let mut out = vec![token.text_range()];
            out.extend(exit_points_of(&func));
            Some(out)
        }
        T::Return | T::Throw | T::Yield | T::YieldFrom | T::Exit => {
            let func = token.parent_ancestors().find(is_function_like)?;
            let keyword = func
                .children_with_tokens()
                .filter_map(NodeOrToken::into_token)
                .find(|t| matches!(t.kind().token(), Some(T::Function | T::Fn)))?;
            let mut out = vec![keyword.text_range()];
            out.extend(exit_points_of(&func));
            Some(out)
        }
        T::DocComment => {
            let doc_text = token.text();
            let rel = usize::from(offset - token.text_range().start());
            let ls = doc_text[..rel.min(doc_text.len())]
                .rfind('\n')
                .map_or(0, |i| i + 1);
            let le = doc_text[ls..].find('\n').map_or(doc_text.len(), |i| ls + i);
            let line = doc_text[ls..le]
                .trim_start_matches(|c: char| c.is_whitespace() || c == '*' || c == '/');
            let rest = line.strip_prefix("@throws")?;
            let class = rest
                .split_whitespace()
                .next()
                .map(|c| names.resolve_class_name(c));
            let func = documented_node(&token).filter(is_function_like)?;
            let mut out: Vec<TextRange> = thrown_classes(&func, &names)
                .into_iter()
                .filter(|(_, thrown)| match (&class, thrown) {
                    (Some(c), Some(t)) => is_subclass(t, c),
                    _ => true,
                })
                .map(|(r, _)| r)
                .collect();
            let start = token.text_range().start() + ts(ls);
            out.insert(0, TextRange::new(start, start + ts(le - ls)));
            Some(out)
        }
        _ => {
            let catch = token
                .parent_ancestors()
                .take_while(|a| kind(a) != Some(N::Block))
                .find(|a| kind(a) == Some(N::CatchClause))?;
            let types: Vec<String> = catch
                .descendants()
                .filter(|n| kind(n) == Some(N::Name))
                .filter_map(|n| n.first_token())
                .map(|t| names.resolve_class_name(t.text()))
                .collect();
            let try_stmt = catch.parent().filter(|p| kind(p) == Some(N::TryStmt))?;
            let body = try_stmt.children().find(|c| kind(c) == Some(N::Block))?;
            let mut out = vec![significant_range(&catch)?];
            for (range, thrown) in thrown_classes(&body, &names) {
                let matches = match &thrown {
                    Some(t) => types.iter().any(|c| is_subclass(t, c)),
                    None => true,
                };
                if matches {
                    out.push(range);
                }
            }
            // Calls declaring `@throws` of a caught type.
            if let (Some(db), Some(path)) = (db, path) {
                let unit = super::query::unit_at(db, path, &root, body.text_range().start());
                for call in body.descendants().filter(|n| {
                    matches!(
                        kind(n),
                        Some(
                            N::FuncCall
                                | N::MethodCall
                                | N::NullsafeMethodCall
                                | N::StaticCall
                                | N::NewExpr
                        )
                    )
                }) {
                    // Not inside a nested closure or function.
                    if call
                        .ancestors()
                        .take_while(|a| a != &body)
                        .any(|a| is_function_like(&a))
                    {
                        continue;
                    }
                    let Some(callee) = super::signature::callee_of(db, &unit, &call) else {
                        continue;
                    };
                    if callee
                        .throws
                        .iter()
                        .any(|thrown| types.iter().any(|c| is_subclass(thrown, c)))
                    {
                        let range = significant_range(&call).unwrap_or_else(|| call.text_range());
                        if !out
                            .iter()
                            .any(|r| r.contains_range(range) || range.contains_range(*r))
                        {
                            out.push(range);
                        }
                    }
                }
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(text: &str, from: &str, to: &str) -> TextRange {
        let a = text.find(from).unwrap();
        let b = text.find(to).unwrap() + to.len();
        TextRange::new(ts(a), ts(b))
    }

    fn slice(text: &str, r: TextRange) -> &str {
        &text[r]
    }

    #[test]
    fn extend_selection_grows_through_the_syntax() {
        let text = "<?php\nclass A {\n    public function f($x) {\n        $y = foo($x + 1, 'abc');\n        return $y;\n    }\n}\n";
        let at = text.find("$x + 1").unwrap() + 1;
        let mut r = TextRange::empty(ts(at));
        let mut steps = Vec::new();
        for _ in 0..10 {
            match extend_selection(text, r) {
                Some(next) => {
                    steps.push(slice(text, next).to_string());
                    r = next;
                }
                None => break,
            }
        }
        assert_eq!(steps[0], "$x");
        assert_eq!(steps[1], "$x + 1");
        assert_eq!(steps[2], "$x + 1, 'abc'");
        assert_eq!(steps[3], "($x + 1, 'abc')");
        assert_eq!(steps[4], "foo($x + 1, 'abc')");
        assert_eq!(steps[5], "$y = foo($x + 1, 'abc')");
        assert_eq!(steps[6], "$y = foo($x + 1, 'abc');");
        assert!(steps[7].starts_with("$y = foo") && steps[7].ends_with("return $y;"));
        assert!(
            steps[8].starts_with("{") || steps[8].starts_with("public function"),
            "{:?}",
            steps[8]
        );
        let s = text.find("abc").unwrap();
        assert_eq!(
            extend_selection(text, TextRange::empty(ts(s + 1))).map(|r| slice(text, r)),
            Some("abc")
        );
        assert_eq!(
            extend_selection(text, sel(text, "abc", "abc")).map(|r| slice(text, r)),
            Some("'abc'")
        );
    }

    #[test]
    fn move_statements_and_members() {
        let text = "<?php\nfunction f() {\n    $a = 1;\n    // about b\n    $b = 2;\n}\nclass C {\n    public $x;\n\n    /** Doc. */\n    public function m() {}\n}\n";
        let at = sel(text, "$b", "$b");
        match move_statement(text, at, false) {
            StatementMove::Swap(moved, other) => {
                assert_eq!(slice(text, moved), "    // about b\n    $b = 2;");
                assert_eq!(slice(text, other), "    $a = 1;");
            }
            m => panic!("{m:?}"),
        }
        assert_eq!(
            move_statement(text, sel(text, "$a", "$a"), false),
            StatementMove::Stay
        );
        match move_statement(text, sel(text, "public function", "public function"), false) {
            StatementMove::Swap(moved, other) => {
                assert_eq!(
                    slice(text, moved),
                    "    /** Doc. */\n    public function m() {}"
                );
                assert_eq!(slice(text, other), "    public $x;");
            }
            m => panic!("{m:?}"),
        }
        assert_eq!(
            move_statement("<?php\n\n$a = 1;\n", TextRange::empty(ts(6)), true),
            StatementMove::Lines
        );
    }

    #[test]
    fn swaps_arguments_parameters_items_and_names() {
        let text = "<?php\nfoo($a, bar(1), $c);\nfunction g(int $x, string $y) {}\n$r = ['k' => 1, 'm' => 2];\nclass Z implements A, B {}\n";
        let at = ts(text.find("bar").unwrap() as u32 as usize);
        let (e, o) = element_swap(text, at, true).unwrap();
        assert_eq!((slice(text, e), slice(text, o)), ("bar(1)", "$c"));
        let (e, o) = element_swap(text, at, false).unwrap();
        assert_eq!((slice(text, e), slice(text, o)), ("bar(1)", "$a"));
        let (e, o) = element_swap(text, ts(text.find("string").unwrap()), false).unwrap();
        assert_eq!((slice(text, e), slice(text, o)), ("string $y", "int $x"));
        let (e, o) = element_swap(text, ts(text.find("'m'").unwrap()), false).unwrap();
        assert_eq!((slice(text, e), slice(text, o)), ("'m' => 2", "'k' => 1"));
        let (e, o) = element_swap(text, ts(text.find(" A,").unwrap() + 1), true).unwrap();
        assert_eq!((slice(text, e), slice(text, o)), ("A", "B"));
        assert!(element_swap(text, ts(text.find("$c").unwrap()), true).is_none());
    }

    #[test]
    fn php_join_lines() {
        assert_eq!(
            join_lines("    $s = 'abc' .", "        'def';").as_deref(),
            Some("    $s = 'abcdef';")
        );
        assert_eq!(
            join_lines("    $s = \"a\"", "        . \"b\";").as_deref(),
            Some("    $s = \"ab\";")
        );
        assert_eq!(
            join_lines("$s = $a .", "    $b;").as_deref(),
            Some("$s = $a . $b;")
        );
        assert_eq!(
            join_lines("use App\\A;", "use App\\B;").as_deref(),
            Some("use App\\A, App\\B;")
        );
        assert_eq!(
            join_lines("use function f;", "use function g;").as_deref(),
            Some("use function f, g;")
        );
        assert_eq!(join_lines("use A;", "use function g;"), None);
        assert_eq!(
            join_lines("$q = $db->table('x')", "    ->where('a');").as_deref(),
            Some("$q = $db->table('x')->where('a');")
        );
        assert_eq!(join_lines("$a = 1;", "$b = 2;"), None);
    }

    fn complete(text: &str) -> String {
        let at = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let (edits, caret) = complete_statement(&text, ts(at), "    ").unwrap();
        let mut out = text.clone();
        let mut edits = edits;
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
        for (r, s) in edits {
            out.replace_range(std::ops::Range::<usize>::from(r), &s);
        }
        out.insert(usize::from(caret), '|');
        out
    }

    #[test]
    fn completes_current_statements() {
        assert_eq!(
            complete("<?php\n$a = foo(bar(1|\n"),
            "<?php\n$a = foo(bar(1));|\n"
        );
        assert_eq!(complete("<?php\n$x = [1, 2|\n"), "<?php\n$x = [1, 2];|\n");
        assert_eq!(
            complete("<?php\n    $a = 1;|\n"),
            "<?php\n    $a = 1;\n    |\n"
        );
        assert_eq!(
            complete("<?php\nif ($a > (1|\n"),
            "<?php\nif ($a > (1)) {\n    |\n}\n"
        );
        assert_eq!(
            complete("<?php\nforeach| \n"),
            "<?php\nforeach (|) {\n    \n}\n"
        );
        assert_eq!(
            complete("<?php\nclass A {\n    public function f(int $x|\n}\n"),
            "<?php\nclass A {\n    public function f(int $x)\n    {\n        |\n    }\n}\n"
        );
        assert_eq!(
            complete("<?php\ninterface I {\n    public function f(int $x|\n}\n"),
            "<?php\ninterface I {\n    public function f(int $x);|\n}\n"
        );
        assert_eq!(
            complete("<?php\nfinal class B extends A|\n"),
            "<?php\nfinal class B extends A\n{\n    |\n}\n"
        );
        assert_eq!(complete("<?php\n} else|\n"), "<?php\n} else {\n    |\n}\n");
        assert_eq!(
            complete("<?php\nif ($a) {|\n}\n"),
            "<?php\nif ($a) {\n    |\n}\n"
        );
    }

    #[test]
    fn exit_points_and_thrown_exceptions() {
        let text = "<?php\nnamespace App;\nclass NotFound extends \\Exception {}\nfunction f($a) {\n    if ($a) {\n        return 1;\n    }\n    $g = function () { return 2; };\n    try {\n        throw new NotFound();\n        throw new \\LogicException();\n    } catch (NotFound $e) {\n        exit(1);\n    }\n    yield 3;\n}\n/**\n * @throws NotFound\n */\nfunction g() { throw new NotFound(); }\n";
        let words = |ranges: Vec<TextRange>| {
            ranges
                .iter()
                .map(|r| text[*r].split_whitespace().next().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        let f =
            exit_point_highlights(text, ts(text.find("function f").unwrap() + 2), None).unwrap();
        assert_eq!(
            words(f),
            vec!["function", "return", "throw", "throw", "exit", "yield"]
        );
        let r = exit_point_highlights(text, ts(text.find("return 1").unwrap() + 1), None).unwrap();
        assert_eq!(r.len(), 6);
        let c =
            exit_point_highlights(text, ts(text.find("NotFound $e").unwrap() + 1), None).unwrap();
        assert_eq!(c.len(), 2, "{:?}", words(c.clone()));
        assert_eq!(&text[c[1]], "throw new NotFound()");
        let d = exit_point_highlights(text, ts(text.find("@throws").unwrap() + 2), None).unwrap();
        assert_eq!(&text[d[1]], "throw new NotFound()");
        assert!(exit_point_highlights(text, ts(text.find("$g").unwrap()), None).is_none());
    }

    #[test]
    fn catch_highlights_calls_declaring_the_caught_exception() {
        let source = super::super::db::MemorySource::new();
        source.insert(
            "/p/Repo.php",
            "<?php\nnamespace App;\nclass NotFound extends \\Exception {}\nclass Repo {\n    /** @throws NotFound */\n    public function find(int $id) {}\n    public function all() {}\n}\n/** @throws \\RuntimeException */\nfunction risky() {}\n",
        );
        let db = PhpDb::new(std::sync::Arc::new(source));
        let path = std::path::Path::new("/p/main.php");
        let text = "<?php\nnamespace App;\nfunction f(Repo $repo) {\n    try {\n        $repo->find(1);\n        $repo->all();\n        risky();\n    } catch (NotFound $e) {\n    }\n}\n";
        db.set_overlay(path, text);
        let ranges = exit_point_highlights_in(
            text,
            ts(text.find("NotFound $e").unwrap() + 1),
            Some(&db),
            Some(path),
        )
        .unwrap();
        let hits: Vec<&str> = ranges.iter().map(|r| &text[*r]).collect();
        assert_eq!(hits, ["catch (NotFound $e) {\n    }", "$repo->find(1)"]);
    }
}
