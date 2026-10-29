//! Extract Variable / Constant / Field / Method (Function) for PHP.

use std::collections::BTreeSet;
use std::path::Path;

use rustphp_core::TextRange;
use rustphp_syntax::php::query::covering_node;
use rustphp_syntax::php::{parse, PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::syntax::{
    enclosing_class, indent_at, indent_unit, is_expr, is_scope, kind, line_start, range, scope_of,
    sig_tokens, statement_of, tkind, trimmed_range,
};
use super::{is_identifier, EditSet, PhpRefactoring};

fn parse_ok(text: &str) -> Result<PhpSyntaxNode, String> {
    let parsed = parse(text);
    if let Some(error) = parsed.errors().first() {
        return Err(format!("The file has syntax errors ({})", error.message));
    }
    Ok(parsed.syntax_node())
}

/// The selection without surrounding whitespace.
fn trim_selection(text: &str, selection: TextRange) -> TextRange {
    let s = usize::from(selection.start());
    let e = usize::from(selection.end()).min(text.len());
    let slice = &text[s..e];
    let start = s + (slice.len() - slice.trim_start().len());
    let end = e - (slice.len() - slice.trim_end().len());
    range(start, end.max(start))
}

/// Structural text of a node (tokens without whitespace/comments).
fn fingerprint(node: &PhpSyntaxNode) -> String {
    sig_tokens(node)
        .map(|t| t.text().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The expression selected (exactly), or the innermost non-trivial
/// expression at an empty selection.
pub fn selected_expression(
    root: &PhpSyntaxNode,
    text: &str,
    selection: TextRange,
) -> Option<PhpSyntaxNode> {
    let sel = trim_selection(text, selection);
    if sel.is_empty() {
        let token = rustphp_syntax::php::query::significant_token_at(root, sel.start())?;
        return token.parent_ancestors().find(is_expr);
    }
    let node = covering_node(root, sel);
    node.ancestors()
        .filter(|n| is_expr(n) && trimmed_range(n) == sel)
        .last()
}

/// Whether an expression can be moved before its statement without
/// changing when it is evaluated (not in a loop condition, an `elseif`
/// condition or a default value).
fn extraction_point(expr: &PhpSyntaxNode) -> Result<PhpSyntaxNode, String> {
    for a in expr.ancestors().skip(1) {
        match kind(&a) {
            Some(N::Param | N::PropertyItem | N::ConstItem | N::StaticVar | N::Attribute) => {
                return Err("Cannot extract from a declaration's default value".into())
            }
            Some(N::ElseIfClause) => return Err("Cannot extract from an 'elseif' condition".into()),
            Some(N::WhileStmt | N::DoWhileStmt | N::ForStmt) => {
                let body = a
                    .children()
                    .find(|c| matches!(kind(c), Some(N::Block | N::AltBlock)));
                if !body.is_some_and(|b| b.text_range().contains_range(expr.text_range())) {
                    return Err("Cannot extract from a loop condition".into());
                }
            }
            Some(N::ArrowFunction) => return Err("Cannot extract from an arrow function".into()),
            _ => {}
        }
        if is_scope(&a) {
            break;
        }
    }
    if let Some(parent) = expr.parent() {
        if kind(&parent) == Some(N::AssignExpr) && parent.first_child().as_ref() == Some(expr) {
            return Err("Cannot extract an assignment target".into());
        }
        if matches!(kind(&parent), Some(N::PostfixExpr | N::PrefixExpr))
            && sig_tokens(&parent).any(|t| matches!(tkind(&t), T::Inc | T::Dec))
        {
            return Err("Cannot extract an increment target".into());
        }
    }
    statement_of(expr).ok_or_else(|| "The expression is not inside a statement".into())
}

/// Extract Variable: `$name = <expr>;` before the statement, the selection
/// (and with `replace_all` its identical occurrences in the scope) replaced
/// by `$name`.
pub fn extract_variable(
    path: &Path,
    text: &str,
    selection: TextRange,
    name: &str,
    replace_all: bool,
) -> Result<PhpRefactoring, String> {
    let name = name.trim_start_matches('$');
    if !is_identifier(name) || name == "this" {
        return Err(format!("'{name}' is not a valid variable name"));
    }
    let root = parse_ok(text)?;
    let expr =
        selected_expression(&root, text, selection).ok_or("Select an expression to extract")?;
    let mut targets = vec![expr.clone()];
    if replace_all {
        let print = fingerprint(&expr);
        let scope = scope_of(&expr);
        for other in scope.descendants().filter(|n| is_expr(n) && *n != expr) {
            if scope_of(&other) == scope
                && fingerprint(&other) == print
                && !targets
                    .iter()
                    .any(|t| t.text_range().contains_range(other.text_range()))
                && extraction_point(&other).is_ok()
            {
                targets.push(other);
            }
        }
        targets.sort_by_key(|t| t.text_range().start());
    }
    let anchor = extraction_point(&targets[0])?;
    for t in &targets[1..] {
        extraction_point(t)?;
    }
    let dollar = format!("${name}");
    let scope = scope_of(&expr);
    let mut warnings = Vec::new();
    if scope
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| t.text() == dollar)
    {
        warnings.push(format!("{dollar} is already used in this scope"));
    }
    let start = usize::from(trimmed_range(&anchor).start());
    let indent = indent_at(text, start);
    let at_line_start = text[line_start(text, start)..start].trim().is_empty();
    let value = &text[trimmed_range(&expr)];
    let mut edits = EditSet::default();
    let declaration = if at_line_start {
        format!("{dollar} = {value};\n{indent}")
    } else {
        format!("{dollar} = {value}; ")
    };
    edits.add(path, range(start, start), declaration);
    for t in &targets {
        edits.add(path, trimmed_range(t), dollar.clone());
    }
    Ok(PhpRefactoring {
        title: format!("Extract variable {dollar}"),
        ops: edits.into_ops()?,
        warnings,
    })
}

/// Whether an expression is a compile-time constant expression.
fn is_constant_expr(node: &PhpSyntaxNode) -> bool {
    node.descendants().all(|n| {
        matches!(
            kind(&n),
            Some(
                N::Literal
                    | N::ConstFetch
                    | N::ClassConstFetch
                    | N::Name
                    | N::Identifier
                    | N::ArrayExpr
                    | N::ArrayItem
                    | N::BinaryExpr
                    | N::PrefixExpr
                    | N::TernaryExpr
                    | N::ParenExpr
                    | N::InterpolatedString
                    | N::Heredoc
            )
        )
    }) && !sig_tokens(node).any(|t| tkind(&t) == T::Variable)
}

/// The member list `{` of a class and the insertion offset for a new
/// member of `group` (constants after constants / trait uses, properties
/// after properties, methods at the end).
fn member_insertion(text: &str, class: &PhpSyntaxNode, group: N) -> Option<(usize, String)> {
    let list = class.children().find(|c| kind(c) == Some(N::MemberList))?;
    let open = super::syntax::child_token(&list, T::LBrace)?;
    let close = super::syntax::child_token(&list, T::RBrace)?;
    let class_indent = indent_at(text, usize::from(trimmed_range(class).start()));
    let unit = indent_unit(text);
    let member_indent = list
        .children()
        .next()
        .map(|m| indent_at(text, usize::from(trimmed_range(&m).start())))
        .unwrap_or_else(|| format!("{class_indent}{unit}"));
    let order = |k: Option<N>| match k {
        Some(N::TraitUse) => 0,
        Some(N::ClassConstDecl | N::EnumCase) => 1,
        Some(N::PropertyDecl) => 2,
        _ => 3,
    };
    let rank = order(Some(group));
    let last_before = list.children().filter(|m| order(kind(m)) <= rank).last();
    match last_before {
        Some(m) if rank < 3 => Some((usize::from(trimmed_range(&m).end()), member_indent)),
        _ if rank == 3 => {
            let end = usize::from(close.text_range().start());
            let _ = open;
            Some((
                line_start(text, end).max(usize::from(open.text_range().end())),
                member_indent,
            ))
        }
        _ => Some((usize::from(open.text_range().end()), member_indent)),
    }
}

/// Extract Constant: a class constant (`private const NAME = …;`, used as
/// `self::NAME`) inside a class, else a global `const NAME = …;`.
pub fn extract_constant(
    path: &Path,
    text: &str,
    selection: TextRange,
    name: &str,
    replace_all: bool,
) -> Result<PhpRefactoring, String> {
    if !is_identifier(name) {
        return Err(format!("'{name}' is not a valid constant name"));
    }
    let root = parse_ok(text)?;
    let expr =
        selected_expression(&root, text, selection).ok_or("Select an expression to extract")?;
    if !is_constant_expr(&expr) {
        return Err("Only constant expressions can be extracted to a constant".into());
    }
    let value = text[trimmed_range(&expr)].to_string();
    let print = fingerprint(&expr);
    let class = enclosing_class(&expr).filter(|c| kind(c) != Some(N::AnonymousClass));
    let container = class.clone().unwrap_or_else(|| root.clone());
    let mut targets: Vec<PhpSyntaxNode> = vec![expr.clone()];
    if replace_all {
        for other in container
            .descendants()
            .filter(|n| is_expr(n) && *n != expr && fingerprint(n) == print)
        {
            if !targets.iter().any(|t| {
                t.text_range().contains_range(other.text_range())
                    || other.text_range().contains_range(t.text_range())
            }) {
                targets.push(other);
            }
        }
    }
    let mut edits = EditSet::default();
    let mut warnings = Vec::new();
    let reference = match &class {
        Some(class) => {
            if class
                .children()
                .find(|c| kind(c) == Some(N::MemberList))
                .is_some_and(|l| {
                    l.descendants()
                        .filter(|d| kind(d) == Some(N::ConstItem))
                        .any(|c| super::syntax::decl_name(&c).is_some_and(|n| n.text() == name))
                })
            {
                warnings.push(format!("Constant {name} already exists in the class"));
            }
            let interface = kind(class) == Some(N::InterfaceDecl);
            let (at, indent) =
                member_insertion(text, class, N::ClassConstDecl).ok_or("No class body")?;
            let visibility = if interface { "public" } else { "private" };
            let decl = format!("{visibility} const {name} = {value};");
            let insertion = if text[..at].ends_with('{') {
                format!("\n{indent}{decl}\n")
            } else {
                format!("\n{indent}{decl}")
            };
            edits.add(path, range(at, at), insertion);
            format!("self::{name}")
        }
        None => {
            let at = global_insertion(text, &root);
            edits.add(path, range(at, at), format!("const {name} = {value};\n\n"));
            name.to_string()
        }
    };
    for t in &targets {
        edits.add(path, trimmed_range(t), reference.clone());
    }
    Ok(PhpRefactoring {
        title: format!("Extract constant {name}"),
        ops: edits.into_ops()?,
        warnings,
    })
}

/// Where top-level declarations go: after the namespace and `use`
/// statements (or the opening tag).
pub(crate) fn global_insertion(text: &str, root: &PhpSyntaxNode) -> usize {
    let mut at = None;
    for child in root.children() {
        match kind(&child) {
            Some(N::NamespaceDecl) if child.children().all(|c| kind(&c) != Some(N::Block)) => {
                at = Some(child)
            }
            Some(N::UseDecl | N::DeclareStmt) => at = Some(child),
            Some(N::InlineHtml) => {}
            _ => break,
        }
    }
    match at {
        Some(node) => {
            let end = usize::from(trimmed_range(&node).end());
            let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i + 1);
            // Keep one blank line after the block.
            if text[line_end..].starts_with('\n') {
                line_end + 1
            } else {
                line_end
            }
        }
        None => {
            let open = text.find("<?php").map_or(0, |i| i + 5);
            text[open..].find('\n').map_or(text.len(), |i| open + i + 1)
        }
    }
}

/// Where Extract Field initializes the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldInit {
    /// In the property declaration (constant expressions only).
    Declaration,
    /// Before the statement, in the current method.
    CurrentMethod,
    /// In the constructor (it must exist; no local variables).
    Constructor,
}

/// Extract Field: a `private $name;` property initialized per `init`; the
/// selection becomes `$this->name` (`self::$name` in static methods).
pub fn extract_field(
    path: &Path,
    text: &str,
    selection: TextRange,
    name: &str,
    init: FieldInit,
) -> Result<PhpRefactoring, String> {
    let name = name.trim_start_matches('$');
    if !is_identifier(name) {
        return Err(format!("'{name}' is not a valid property name"));
    }
    let root = parse_ok(text)?;
    let expr =
        selected_expression(&root, text, selection).ok_or("Select an expression to extract")?;
    let class = enclosing_class(&expr).ok_or("Extract Field needs a class")?;
    if kind(&class) == Some(N::InterfaceDecl) {
        return Err("Interfaces cannot have properties".into());
    }
    let method = expr
        .ancestors()
        .find(|a| kind(a) == Some(N::MethodDecl))
        .ok_or("Extract Field works inside methods")?;
    let is_static = method
        .children()
        .find(|c| kind(c) == Some(N::ModifierList))
        .is_some_and(|m| sig_tokens(&m).any(|t| tkind(&t) == T::Static));
    let value = text[trimmed_range(&expr)].to_string();
    let reference = if is_static {
        format!("self::${name}")
    } else {
        format!("$this->{name}")
    };
    let mut edits = EditSet::default();
    let (at, indent) = member_insertion(text, &class, N::PropertyDecl).ok_or("No class body")?;
    let static_kw = if is_static { "static " } else { "" };
    let declaration = match init {
        FieldInit::Declaration => {
            if !is_constant_expr(&expr) {
                return Err(
                    "Only constant expressions can initialize a property declaration".into(),
                );
            }
            format!("private {static_kw}${name} = {value};")
        }
        _ => format!("private {static_kw}${name};"),
    };
    let insertion = if text[..at].ends_with('{') {
        format!("\n{indent}{declaration}\n")
    } else {
        format!("\n{indent}{declaration}")
    };
    edits.add(path, range(at, at), insertion);
    match init {
        FieldInit::Declaration => {}
        FieldInit::CurrentMethod => {
            let anchor = extraction_point(&expr)?;
            let start = usize::from(trimmed_range(&anchor).start());
            let ind = indent_at(text, start);
            edits.add(
                path,
                range(start, start),
                format!("{reference} = {value};\n{ind}"),
            );
        }
        FieldInit::Constructor => {
            if sig_tokens(&expr).any(|t| tkind(&t) == T::Variable && t.text() != "$this") {
                return Err("The expression uses local variables; it cannot be initialized in the constructor".into());
            }
            let ctor = class
                .descendants()
                .filter(|d| kind(d) == Some(N::MethodDecl))
                .find(|m| {
                    super::syntax::decl_name(m)
                        .is_some_and(|n| n.text().eq_ignore_ascii_case("__construct"))
                })
                .ok_or("The class has no constructor")?;
            let body = ctor
                .children()
                .find(|c| kind(c) == Some(N::Block))
                .ok_or("The constructor has no body")?;
            let close =
                super::syntax::child_token(&body, T::RBrace).ok_or("Bad constructor body")?;
            let end = usize::from(close.text_range().start());
            let ls = line_start(text, end);
            let body_indent = format!(
                "{}{}",
                indent_at(text, usize::from(trimmed_range(&ctor).start())),
                indent_unit(text)
            );
            if text[ls..end].trim().is_empty() {
                edits.add(
                    path,
                    range(ls, ls),
                    format!("{body_indent}{reference} = {value};\n"),
                );
            } else {
                edits.add(
                    path,
                    range(end, end),
                    format!("\n{body_indent}{reference} = {value};\n"),
                );
            }
        }
    }
    edits.add(path, trimmed_range(&expr), reference);
    Ok(PhpRefactoring {
        title: format!("Extract field ${name}"),
        ops: edits.into_ops()?,
        warnings: Vec::new(),
    })
}

#[path = "extract_method_options.rs"]
mod method_options;
pub use method_options::{DuplicateStrategy, ExtractMethodOptions, MethodKind, OutputStrategy};

// ----- Extract Method ----------------------------------------------------

/// The analysis of a fragment for Extract Method.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FragmentInfo {
    /// Variables read in the fragment that exist before it (parameters of
    /// the new method), in order of first use.
    pub inputs: Vec<String>,
    /// Variables written in the fragment and read after it (returned).
    pub outputs: Vec<String>,
    pub uses_this: bool,
}

/// Variable tokens of the scope (not of nested scopes) in a node.
fn scope_variables(
    node: &PhpSyntaxNode,
    scope: &PhpSyntaxNode,
) -> Vec<rustphp_syntax::php::PhpSyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| {
            tkind(t) == T::Variable
                && super::syntax::is_variable_use(t)
                && t.parent().is_some_and(|p| {
                    let s = scope_of(&p);
                    s == *scope
                        || kind(&s) == Some(N::Closure)
                            && t.parent().is_some_and(|q| kind(&q) == Some(N::ClosureUse))
                })
        })
        .collect()
}

fn is_write(token: &rustphp_syntax::php::PhpSyntaxToken) -> bool {
    let Some(var) = token.parent() else {
        return false;
    };
    if matches!(kind(&var), Some(N::Param | N::CatchClause | N::StaticVar)) {
        return true;
    }
    let mut node = var;
    // Walk out of list / array destructuring.
    while let Some(parent) = node.parent() {
        match kind(&parent) {
            Some(N::ArrayItem | N::ArrayExpr | N::ListExpr) => node = parent,
            Some(N::AssignExpr) => return parent.first_child().as_ref() == Some(&node),
            Some(N::ForeachStmt) => return true,
            Some(N::PrefixExpr | N::PostfixExpr) => {
                return sig_tokens(&parent).any(|t| matches!(tkind(&t), T::Inc | T::Dec))
            }
            Some(N::GlobalStmt) => return true,
            _ => return false,
        }
    }
    false
}

/// Analyses the statements or expression of `fragment` in `scope`.
pub fn analyse_fragment(scope: &PhpSyntaxNode, fragment: TextRange) -> FragmentInfo {
    let all = scope_variables(scope, scope);
    let mut info = FragmentInfo::default();
    let mut seen = BTreeSet::new();
    let mut written = BTreeSet::new();
    for t in &all {
        let name = t.text()[1..].to_string();
        let r = t.text_range();
        if name == "this" {
            if fragment.contains_range(r) {
                info.uses_this = true;
            }
            continue;
        }
        if fragment.contains_range(r) {
            if is_write(t) {
                written.insert(name.clone());
            }
            let before = all
                .iter()
                .any(|o| o.text_range().end() <= fragment.start() && o.text() == t.text());
            if before && seen.insert(name.clone()) {
                info.inputs.push(name);
            }
        }
    }
    for name in &written {
        let dollar = format!("${name}");
        if all
            .iter()
            .any(|o| o.text_range().start() >= fragment.end() && o.text() == dollar)
        {
            info.outputs.push(name.clone());
        }
    }
    // Loops: a variable written in the fragment inside a loop that wraps it
    // and read before it is an output too (next iteration).
    if fragment_in_loop(scope, fragment) {
        for name in &written {
            if info.inputs.contains(name) && !info.outputs.contains(name) {
                info.outputs.push(name.clone());
            }
        }
    }
    info
}

fn fragment_in_loop(scope: &PhpSyntaxNode, fragment: TextRange) -> bool {
    scope.descendants().any(|d| {
        matches!(
            kind(&d),
            Some(N::WhileStmt | N::DoWhileStmt | N::ForStmt | N::ForeachStmt)
        ) && d.text_range().contains_range(fragment)
            && scope_of(&d) == *scope
    })
}

/// Statements fully selected, in one block.
fn selected_statements(
    root: &PhpSyntaxNode,
    text: &str,
    selection: TextRange,
) -> Option<Vec<PhpSyntaxNode>> {
    let sel = trim_selection(text, selection);
    let node = covering_node(root, sel);
    let block = node.ancestors().find(|n| {
        matches!(
            kind(n),
            Some(N::Block | N::SourceFile | N::AltBlock | N::CaseClause)
        )
    })?;
    let stmts: Vec<PhpSyntaxNode> = block
        .children()
        .filter(|c| sel.contains_range(trimmed_range(c)))
        .filter(|c| {
            !matches!(
                kind(c),
                Some(
                    N::FunctionDecl
                        | N::ClassDecl
                        | N::InterfaceDecl
                        | N::TraitDecl
                        | N::EnumDecl
                        | N::NamespaceDecl
                        | N::UseDecl
                )
            )
        })
        .collect();
    let first = stmts.first()?;
    let last = stmts.last()?;
    (trimmed_range(first).start() == sel.start() && trimmed_range(last).end() == sel.end())
        .then_some(stmts)
}

/// Control flow that cannot leave an extracted method.
fn check_control_flow(stmts: &[PhpSyntaxNode]) -> Result<(), String> {
    for stmt in stmts {
        for node in std::iter::once(stmt.clone()).chain(stmt.descendants()) {
            let in_nested_scope = node
                .ancestors()
                .take_while(|a| a != stmt)
                .any(|a| is_scope(&a) || kind(&a) == Some(N::ArrowFunction));
            if in_nested_scope {
                continue;
            }
            match kind(&node) {
                Some(N::ReturnStmt) => return Err("The fragment contains 'return'".into()),
                Some(N::YieldExpr | N::YieldFromExpr) => {
                    return Err("The fragment contains 'yield'".into())
                }
                Some(N::GotoStmt | N::LabelStmt) => {
                    return Err("The fragment contains 'goto' or a label".into())
                }
                Some(N::BreakStmt | N::ContinueStmt) => {
                    let inside_loop = node.ancestors().take_while(|a| a != stmt).any(|a| {
                        matches!(
                            kind(&a),
                            Some(
                                N::WhileStmt
                                    | N::DoWhileStmt
                                    | N::ForStmt
                                    | N::ForeachStmt
                                    | N::SwitchStmt
                            )
                        )
                    }) || matches!(
                        kind(stmt),
                        Some(
                            N::WhileStmt
                                | N::DoWhileStmt
                                | N::ForStmt
                                | N::ForeachStmt
                                | N::SwitchStmt
                        )
                    );
                    if !inside_loop {
                        return Err("The fragment contains 'break' or 'continue' leaving it".into());
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Re-indents a block of lines: removes their common indentation and
/// prefixes `indent`.
pub(crate) fn reindent(fragment: &str, first_line_indent: &str, indent: &str) -> String {
    let lines: Vec<&str> = fragment.split('\n').collect();
    let common = lines
        .iter()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .chain(std::iter::once(first_line_indent.len()))
        .min()
        .unwrap_or(0);
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if line.trim().is_empty() {
            continue;
        }
        out.push_str(indent);
        if i == 0 {
            out.push_str(&first_line_indent[common.min(first_line_indent.len())..]);
            out.push_str(line);
        } else {
            out.push_str(&line[common.min(line.len() - line.trim_start().len())..]);
        }
    }
    out
}

/// Extract Method / Function: moves the selected statements (or
/// expression) into a new private method (static when `$this` is not used
/// in a static-capable context) or, outside classes, a new function.
pub fn extract_method(
    path: &Path,
    text: &str,
    selection: TextRange,
    name: &str,
) -> Result<PhpRefactoring, String> {
    extract_method_with_options(path, text, selection, name, ExtractMethodOptions::default())
}

/// Explicit output, duplicate and static/instance choices. Reference output
/// mode preserves caller bindings through reference parameters; see options.
pub fn extract_method_with_options(
    path: &Path,
    text: &str,
    selection: TextRange,
    name: &str,
    options: ExtractMethodOptions,
) -> Result<PhpRefactoring, String> {
    let start = usize::from(selection.start());
    let end = usize::from(selection.end());
    if start > end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return Err("Extraction selection must be a valid UTF-8 byte range".into());
    }
    if !is_identifier(name) {
        return Err(format!("'{name}' is not a valid function name"));
    }
    let root = parse_ok(text)?;
    let (fragment, expr, statements) = match selected_statements(&root, text, selection) {
        Some(stmts) => {
            check_control_flow(&stmts)?;
            let r = TextRange::new(
                trimmed_range(&stmts[0]).start(),
                trimmed_range(stmts.last().unwrap()).end(),
            );
            (r, None, Some(stmts))
        }
        None => {
            let expr = selected_expression(&root, text, selection)
                .ok_or("Select whole statements or an expression")?;
            extraction_point(&expr)?;
            (trimmed_range(&expr), Some(expr), None)
        }
    };
    let anchor = covering_node(&root, fragment);
    let scope = scope_of(&anchor);
    let info = analyse_fragment(&scope, fragment);
    if expr.is_some() && !info.outputs.is_empty() && options.outputs == OutputStrategy::ReturnValues
    {
        return Err("The expression assigns variables used later".into());
    }
    let method = scope.ancestors().find(|a| kind(a) == Some(N::MethodDecl));
    let class = method.as_ref().and_then(enclosing_class);
    let in_static = method.as_ref().is_some_and(|m| {
        m.children()
            .find(|c| kind(c) == Some(N::ModifierList))
            .is_some_and(|l| sig_tokens(&l).any(|t| tkind(&t) == T::Static))
    });
    if info.uses_this && class.is_none() {
        return Err("'$this' is used outside a class".into());
    }
    if kind(&scope) == Some(N::Closure)
        && class.is_none()
        && scope.ancestors().skip(1).any(|a| is_scope(&a))
    {
        // A closure inside a function: the new function goes after it.
    }
    if options.duplicates != DuplicateStrategy::None
        && (options.outputs != OutputStrategy::ByReference || statements.is_none())
    {
        return Err(
            "Duplicate statement replacement requires the by-reference output strategy".into(),
        );
    }
    let by_reference = options.outputs == OutputStrategy::ByReference;
    let formals = if by_reference {
        if usize::from(fragment.len()) > 128 * 1024 {
            return Err("Reference extraction is limited to a 128 KiB fragment".into());
        }
        method_options::validate_reference_fragment(&scope, fragment)?;
        method_options::bindings(&scope, fragment)
    } else {
        info.inputs.clone()
    };
    if formals.len() > 128 {
        return Err("Extracted helpers are limited to 128 parameters".into());
    }
    let static_closure = scope
        .ancestors()
        .take_while(|node| kind(node) != Some(N::MethodDecl))
        .any(|node| {
            kind(&node) == Some(N::Closure)
                && sig_tokens(&node)
                    .take_while(|token| tkind(token) != T::LBrace)
                    .any(|token| tkind(&token) == T::Static)
        });
    let instance = match options.method_kind {
        MethodKind::Auto => info.uses_this,
        MethodKind::Static if info.uses_this => {
            return Err("A static helper cannot use $this".into())
        }
        MethodKind::Static => false,
        MethodKind::Instance => true,
    };
    if instance && (class.is_none() || in_static || static_closure) {
        return Err("An instance helper requires an instance method context".into());
    }
    if class.is_none() && options.method_kind != MethodKind::Auto {
        return Err("Static/instance selection applies only to extracted methods".into());
    }
    let container = class.as_ref().unwrap_or(&root);
    if container
        .descendants()
        .filter(|node| {
            if class.is_some() {
                kind(node) == Some(N::MethodDecl)
            } else {
                kind(node) == Some(N::FunctionDecl)
            }
        })
        .filter_map(|node| {
            node.children()
                .find(|child| kind(child) == Some(N::Identifier))
        })
        .any(|identifier| identifier.text().to_string().eq_ignore_ascii_case(name))
    {
        return Err(format!(
            "A {} named {name} already exists",
            if class.is_some() {
                "method"
            } else {
                "function"
            }
        ));
    }
    let parameters = formals
        .iter()
        .map(|name| format!("{}{name}", if by_reference { "&$" } else { "$" }))
        .collect::<Vec<_>>()
        .join(", ");
    let arguments = formals
        .iter()
        .map(|name| format!("${name}"))
        .collect::<Vec<_>>()
        .join(", ");
    let unit = indent_unit(text);
    let mut edits = EditSet::default();
    let target = if class.is_none() {
        name.to_string()
    } else if instance {
        format!("$this->{name}")
    } else {
        format!("self::{name}")
    };
    let call_target = format!("{target}({arguments})");
    let start = usize::from(fragment.start());
    let call = match (
        expr.is_some(),
        if by_reference {
            &[][..]
        } else {
            info.outputs.as_slice()
        },
    ) {
        (true, _) => call_target.clone(),
        (false, []) => format!("{call_target};"),
        (false, [one]) => format!("${one} = {call_target};"),
        (false, many) => format!(
            "[{}] = {call_target};",
            many.iter()
                .map(|n| format!("${n}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    edits.add(path, fragment, call);
    let mut warnings = Vec::new();
    if options.duplicates != DuplicateStrategy::None {
        for duplicate in method_options::duplicates(
            &scope,
            statements.as_deref().unwrap_or_default(),
            fragment,
            options.duplicates,
            &mut warnings,
        ) {
            let arguments = formals
                .iter()
                .map(|name| {
                    duplicate
                        .names
                        .get(name)
                        .map(|name| format!("${name}"))
                        .ok_or_else(|| "Duplicate binding mapping is incomplete".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            edits.add(path, duplicate.range, format!("{target}({arguments});"));
        }
    }
    // The body.
    let body_text = &text[fragment];
    let first_indent = String::new();
    let (decl_indent, insert_at) = match (&class, &method) {
        (Some(_), Some(m)) => {
            let end = usize::from(trimmed_range(m).end());
            (indent_at(text, usize::from(trimmed_range(m).start())), end)
        }
        _ => {
            // After the enclosing named function, else at the end of the file.
            let func = scope
                .ancestors()
                .filter(|a| kind(a) == Some(N::FunctionDecl))
                .last();
            match func {
                Some(f) => (
                    indent_at(text, usize::from(trimmed_range(&f).start())),
                    usize::from(trimmed_range(&f).end()),
                ),
                None => (String::new(), text.trim_end().len()),
            }
        }
    };
    let body_indent = format!("{decl_indent}{unit}");
    let mut body = match &expr {
        Some(_) => format!("{body_indent}return {body_text};"),
        None => {
            let fragment_indent = indent_at(text, start);
            let mut b = reindent(body_text, &fragment_indent, &body_indent);
            match if by_reference {
                &[][..]
            } else {
                info.outputs.as_slice()
            } {
                [] => {}
                [one] => b.push_str(&format!("\n\n{body_indent}return ${one};")),
                many => b.push_str(&format!(
                    "\n\n{body_indent}return [{}];",
                    many.iter()
                        .map(|n| format!("${n}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
            b
        }
    };
    let _ = &first_indent;
    if body.trim().is_empty() {
        body = format!("{body_indent}// empty");
    }
    let header = match &class {
        Some(_) if instance => format!("private function {name}({parameters})"),
        Some(_) => format!("private static function {name}({parameters})"),
        None => format!("function {name}({parameters})"),
    };
    let declaration =
        format!("\n\n{decl_indent}{header}\n{decl_indent}{{\n{body}\n{decl_indent}}}");
    let declaration = if insert_at >= text.trim_end().len() && class.is_none() && method.is_none() {
        format!("{declaration}\n")
    } else {
        declaration
    };
    edits.add(path, range(insert_at, insert_at), declaration);
    let result = PhpRefactoring {
        title: format!(
            "Extract {} {name}()",
            if class.is_some() {
                "method"
            } else {
                "function"
            }
        ),
        ops: edits.into_ops()?,
        warnings,
    };
    let mut changed = text.to_string();
    let edits = result.edits_for(path);
    for (range, replacement) in edits.iter().rev() {
        changed.replace_range(
            usize::from(range.start())..usize::from(range.end()),
            replacement,
        );
    }
    parse_ok(&changed).map_err(|error| format!("Extracted result is not valid PHP: {error}"))?;
    Ok(result)
}

#[cfg(test)]
#[path = "extract_method_tests.rs"]
mod method_tests;
