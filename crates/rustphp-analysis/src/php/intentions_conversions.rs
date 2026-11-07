//! Semantic guards and evaluation-order-preserving conversion plans.
//! Contracts: php.net/manual/en/control-structures.switch.php,
//! control-structures.match.php and functions.arguments.php.
use std::collections::BTreeSet;

use super::super::signature::Signature;
use super::*;

fn tokens(node: &PhpSyntaxNode) -> impl Iterator<Item = PhpSyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
}
fn scope(node: &PhpSyntaxNode) -> PhpSyntaxNode {
    node.ancestors()
        .find(|n| {
            matches!(
                kind(n),
                Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
            )
        })
        .unwrap_or_else(|| node.ancestors().last().unwrap())
}
fn introspection(node: &PhpSyntaxNode) -> bool {
    node.descendants()
        .any(|n| kind(&n) == Some(N::VariableVariable))
        || tokens(node).any(|t| {
            matches!(
                t.kind().token(),
                Some(
                    T::Eval | T::Global | T::Include | T::IncludeOnce | T::Require | T::RequireOnce
                )
            ) || matches!(
                t.text().to_ascii_lowercase().as_str(),
                "get_defined_vars" | "extract" | "compact"
            )
        })
}
fn comments_outside(node: &PhpSyntaxNode, reused: &[TextRange]) -> String {
    tokens(node)
        .filter(|t| {
            matches!(t.kind().token(), Some(T::Comment | T::DocComment))
                && !reused.iter().any(|r| r.contains_range(t.text_range()))
        })
        .map(|t| format!("{}\n", t.text()))
        .collect()
}
fn plain_break(statement: &Stmt) -> bool {
    matches!(statement, Stmt::BreakStmt(_))
        && tokens(statement.syntax())
            .filter(|t| !t.kind().is_trivia())
            .map(|t| t.text().to_string())
            .collect::<String>()
            == "break;"
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Return,
    Statement,
}
struct Arm {
    conditions: Vec<PhpSyntaxNode>,
    default: bool,
    value: PhpSyntaxNode,
}

pub(super) fn switch_to_match(cx: &mut Cx<'_>, node: &PhpSyntaxNode) -> Option<PhpIntention> {
    if cx.options.level() < (8, 0) {
        return None;
    }
    let subject = node.children().find_map(Expr::cast)?;
    let list = node.children().find(|n| kind(n) == Some(N::CaseList))?;
    let clauses = list
        .children()
        .filter(|n| kind(n) == Some(N::CaseClause))
        .collect::<Vec<_>>();
    if clauses
        .iter()
        .filter(|n| ast::token(n, T::Default).is_some())
        .count()
        > 1
    {
        return None;
    }
    let last_nonempty = clauses
        .iter()
        .rposition(|n| n.children().any(|c| Stmt::cast(c).is_some()))?;
    let mut pending = Vec::new();
    let mut default = false;
    let mut arms = Vec::new();
    let mut mode = None;
    for (index, clause) in clauses.iter().enumerate() {
        if ast::token(clause, T::Default).is_some() {
            if default {
                return None;
            }
            default = true;
        } else {
            pending.push(clause.children().find_map(Expr::cast)?.syntax().clone());
        }
        let statements = clause.children().filter_map(Stmt::cast).collect::<Vec<_>>();
        if statements.is_empty() {
            continue;
        }
        let (branch_mode, value) = match statements.as_slice() {
            [Stmt::ReturnStmt(r)] => (Some(Mode::Return), r.expr()?.syntax().clone()),
            [Stmt::ExprStmt(expr), rest] if plain_break(rest) => {
                (Some(Mode::Statement), expr.expr()?.syntax().clone())
            }
            [Stmt::ExprStmt(expr)] => {
                let value = expr.expr()?;
                if kind(value.syntax()) == Some(N::ThrowExpr) {
                    (None, value.syntax().clone())
                } else if index == last_nonempty {
                    (Some(Mode::Statement), value.syntax().clone())
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        if let Some(branch_mode) = branch_mode {
            if mode.is_some_and(|m| m != branch_mode) {
                return None;
            }
            mode = Some(branch_mode);
        }
        // Combining default with another label would duplicate an expression's
        // program identity (e.g. an anonymous class), so leave it untouched.
        if default && !pending.is_empty() {
            return None;
        }
        arms.push(Arm {
            conditions: std::mem::take(&mut pending),
            default,
            value,
        });
        default = false;
    }
    let mode = mode.unwrap_or(Mode::Statement);
    if !pending.is_empty() || default {
        return None;
    }
    if mode == Mode::Return && !arms.iter().any(|a| a.default) {
        return None;
    }
    let local_scope = scope(node);
    if mode == Mode::Return
        && ast::FunctionLike::cast(local_scope.clone()).is_some_and(|f| f.by_ref())
    {
        return None;
    }
    // Match compares strictly. The normal conversion uses true/loose predicates
    // and freezes the subject once, preserving mixed values and effectful cases.
    // A literal subject, or one whose type is known to be exactly the
    // labels' scalar domain (`int $x` with integer labels), compares the
    // same strictly and loosely.
    let subject_domain =
        strict_literal_domain(subject.syntax()).or_else(|| match cx.type_of(subject.syntax())? {
            PhpType::Int => Some(Domain::Int),
            PhpType::Bool | PhpType::True | PhpType::False => Some(Domain::Bool),
            PhpType::String => Some(Domain::String),
            _ => None,
        });
    let direct = subject_domain.is_some_and(|domain| {
        arms.iter()
            .flat_map(|a| &a.conditions)
            .all(|n| strict_literal_domain(n) == Some(domain))
    });
    let staged = !direct;
    if staged && (kind(&local_scope) == Some(N::SourceFile) || introspection(node)) {
        return None;
    }
    if staged
        && node
            .descendants()
            .any(|n| matches!(kind(&n), Some(N::YieldExpr | N::YieldFromExpr)))
    {
        return None;
    }
    let indent = line_indent(cx.text, node.text_range().start());
    let inner = if staged {
        format!("{indent}        ")
    } else {
        format!("{indent}    ")
    };
    let temp = unique_variable(cx.text, "$__rustphp_switch_subject");
    let bool_temp = unique_variable(cx.text, "$__rustphp_switch_bool");
    let bool_case = staged
        && arms.iter().flat_map(|a| &a.conditions).any(|n| {
            matches!(
                n.text().to_string().to_ascii_lowercase().as_str(),
                "true" | "false"
            )
        });

    let mut reused = vec![subject.syntax().text_range()];
    let mut lines = Vec::new();
    for arm in &arms {
        reused.push(arm.value.text_range());
        reused.extend(arm.conditions.iter().map(|n| n.text_range()));
        let labels = if arm.default {
            "default".into()
        } else {
            arm.conditions
                .iter()
                .map(|condition| {
                    let text = trimmed(condition).1;
                    if staged {
                        if matches!(text.to_ascii_lowercase().as_str(), "true" | "false") {
                            format!("({temp} == ({bool_temp} = ({text})))")
                        } else {
                            format!("({temp} == ({text}))")
                        }
                    } else {
                        text
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!("{inner}{labels} => {},", trimmed(&arm.value).1));
    }
    if mode == Mode::Statement && !arms.iter().any(|a| a.default) {
        lines.push(format!("{inner}default => null,"));
    }
    let comments = comments_outside(node, &reused);
    let comments = if comments.is_empty() {
        comments
    } else {
        comments
            .lines()
            .map(|s| format!("{indent}    {s}\n"))
            .collect()
    };
    let prefix = if mode == Mode::Return { "return " } else { "" };
    let bool_setup = if bool_case {
        format!("{indent}    {bool_temp} = false;\n")
    } else {
        String::new()
    };
    let cleanup = if bool_case {
        format!("{temp}, {bool_temp}")
    } else {
        temp.clone()
    };
    let replacement = if staged {
        format!(
            "{{\n{comments}{indent}    {temp} = {};\n{bool_setup}{indent}    try {{\n{indent}        {prefix}match (true) {{\n{}\n{indent}        }};\n{indent}    }} finally {{\n{indent}        unset({cleanup});\n{indent}    }}\n{indent}}}",
            trimmed(subject.syntax()).1,
            lines.join("\n")
        )
    } else {
        // No temporary is required for homogeneous literal domains. No-match
        // statement arms still get an inert fallback rather than throwing.
        format!(
            "{comments}{prefix}match ({}) {{\n{}\n{indent}}};",
            trimmed(subject.syntax()).1,
            lines.join("\n")
        )
    };
    Some(edit(
        "Convert 'switch' to 'match'",
        vec![(node.text_range(), replacement)],
    ))
}

#[derive(Clone, Copy, PartialEq)]
enum Domain {
    Int,
    Bool,
    String,
}
fn strict_literal_domain(node: &PhpSyntaxNode) -> Option<Domain> {
    if let Some(Expr::Literal(literal)) = Expr::cast(node.clone()) {
        let token = literal.token()?;
        return match token.kind().token()? {
            T::LNumber if small_integer(token.text()) => Some(Domain::Int),
            T::ConstantEncapsedString => {
                let raw = token.text();
                let inner = raw.get(1..raw.len().checked_sub(1)?)?;
                if inner.contains('\\') || numeric_string(inner) {
                    None
                } else {
                    Some(Domain::String)
                }
            }
            _ => None,
        };
    }
    let text = node.text().to_string();
    matches!(text.to_ascii_lowercase().as_str(), "true" | "false").then_some(Domain::Bool)
}
fn numeric_string(text: &str) -> bool {
    let bytes = text.trim().as_bytes();
    let mut i = 0;
    if bytes.first().is_some_and(|c| matches!(c, b'+' | b'-')) {
        i += 1;
    }
    let mut digits = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        digits += 1;
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            digits += 1;
            i += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if bytes.get(i).is_some_and(|c| matches!(c, b'e' | b'E')) {
        i += 1;
        if bytes.get(i).is_some_and(|c| matches!(c, b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == bytes.len()
}

fn small_integer(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_digit()) && text.parse::<i32>().is_ok()
}
fn unique_variable(text: &str, prefix: &str) -> String {
    let mut name = prefix.to_string();
    while text.contains(&name) {
        name.push('_');
    }
    name
}

/// Direct dispatch must have the same parameter-name contract at runtime.
pub(super) fn closed_dispatch(cx: &mut Cx<'_>, call: &PhpSyntaxNode) -> bool {
    match kind(call) {
        Some(N::FuncCall) => {
            call.first_child()
                .is_some_and(|n| kind(&n) == Some(N::Name))
                && cx.callee(call).is_some()
        }
        Some(N::NewExpr | N::StaticCall) => {
            call.first_child().is_some_and(|n| {
                kind(&n) == Some(N::Name) && !n.text().to_string().eq_ignore_ascii_case("static")
            }) && cx.callee(call).is_some()
        }
        Some(N::MethodCall) => {
            let Some(mut receiver) = call.first_child() else {
                return false;
            };
            while kind(&receiver) == Some(N::ParenExpr) {
                let Some(inner) = receiver.children().find_map(Expr::cast) else {
                    return false;
                };
                receiver = inner.syntax().clone();
            }
            if kind(&receiver) == Some(N::NewExpr)
                && receiver.first_child().is_some_and(|n| {
                    kind(&n) == Some(N::Name)
                        && !n.text().to_string().eq_ignore_ascii_case("static")
                })
            {
                return cx.callee(call).is_some();
            }
            if receiver.text() != "$this" {
                return false;
            }
            let Some(callee) = cx.callee(call) else {
                return false;
            };
            cx.db
                .file_model(&callee.location.path)
                .is_some_and(|model| {
                    model.classes.iter().any(|c| {
                        c.methods
                            .iter()
                            .any(|m| m.location == callee.location && (c.is_final || m.is_final))
                    })
                })
        }
        _ => false,
    }
}

pub(super) fn named_to_positional(
    cx: &Cx<'_>,
    args: &ast::ArgList,
    signature: &Signature,
) -> Option<PhpIntention> {
    if cx.options.level() < (8, 0) {
        return None;
    }
    let arguments = args.args().collect::<Vec<_>>();
    if arguments.is_empty()
        || arguments.iter().any(|a| a.is_spread())
        || !arguments.iter().any(|a| a.name().is_some())
    {
        return None;
    }
    let mut seen_named = false;
    let mut indices = Vec::new();
    let mut occupied = BTreeSet::new();
    for (position, argument) in arguments.iter().enumerate() {
        let index = if let Some(name) = argument.name() {
            seen_named = true;
            signature
                .params
                .iter()
                .position(|p| p.name == name.name())?
        } else {
            if seen_named {
                return None;
            }
            position
        };
        if !occupied.insert(index) || signature.params.get(index)?.variadic {
            return None;
        }
        indices.push(index);
    }
    // Filling holes would copy a default into a different scope or change the
    // callee's func_num_args()/func_get_args() contract. Never synthesize them.
    if occupied.iter().copied().ne(0..arguments.len()) {
        return None;
    }
    let values = arguments
        .iter()
        .map(|a| a.value().map(|v| v.syntax().clone()))
        .collect::<Option<Vec<_>>>()?;
    let ordered = indices.iter().copied().eq(0..arguments.len());
    let pure_reorder =
        !indices.iter().any(|i| signature.params[*i].by_ref) && values.iter().all(pure_literal);
    let mut reuse = values.iter().map(|n| n.text_range()).collect::<Vec<_>>();
    reuse.push(TextRange::new(
        args.syntax().text_range().start(),
        arguments.first()?.syntax().text_range().start(),
    ));
    reuse.push(TextRange::new(
        arguments.last()?.syntax().text_range().end(),
        args.syntax().text_range().end(),
    ));
    let comments = comments_outside(args.syntax(), &reuse);
    let comments = if comments.is_empty() {
        comments
    } else {
        format!("{comments}\n")
    };
    let replacement = if ordered || pure_reorder {
        let mut reordered = vec![String::new(); values.len()];
        for (source, target) in indices.iter().enumerate() {
            reordered[*target] = trimmed(&values[source]).1;
        }
        format!("{comments}{}", reordered.join(", "))
    } else {
        // The source expressions remain arguments in the caller's own scope and
        // original order. The capture-free closure only permutes their values;
        // by-reference parameters stay references through the returned array.
        if args
            .syntax()
            .ancestors()
            .skip(1)
            .take_while(|n| {
                !matches!(
                    kind(n),
                    Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
                )
            })
            .any(|n| {
                matches!(
                    kind(&n),
                    Some(
                        N::Attribute
                            | N::AttributeGroup
                            | N::Param
                            | N::PropertyItem
                            | N::ConstItem
                    )
                )
            })
        {
            return None;
        }
        let names = (0..values.len())
            .map(|i| format!("$__rustphp_argument_{i}"))
            .collect::<Vec<_>>();
        let mut parameters = Vec::new();
        let mut output = vec![String::new(); values.len()];
        for (source, target) in indices.iter().enumerate() {
            let reference = signature.params[*target].by_ref;
            if reference && kind(&values[source]) != Some(N::Variable) {
                return None;
            }
            let amp = if reference { "&" } else { "" };
            parameters.push(format!("{amp}{}", names[source]));
            output[*target] = format!("{amp}{}", names[source]);
        }
        format!(
            "{comments}...(static function ({}) {{ return [{}]; }})({})",
            parameters.join(", "),
            output.join(", "),
            values
                .iter()
                .map(|n| trimmed(n).1)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let first = arguments.first()?.syntax().text_range().start();
    let last = arguments.last()?.syntax().text_range().end();
    // A trailing comma may stay in place; it belongs to the outer argument list.
    Some(edit(
        "Use positional arguments",
        vec![(TextRange::new(first, last), replacement)],
    ))
}

fn pure_literal(node: &PhpSyntaxNode) -> bool {
    match Expr::cast(node.clone()) {
        Some(Expr::Literal(l)) => matches!(
            l.kind(),
            Some(ast::LiteralKind::Int | ast::LiteralKind::Float | ast::LiteralKind::String)
        ),
        Some(Expr::ConstFetch(_)) => matches!(
            node.text().to_string().to_ascii_lowercase().as_str(),
            "true" | "false" | "null"
        ),
        Some(Expr::ArrayExpr(a)) => a.items().all(|item| {
            !item.by_ref()
                && !item.is_spread()
                && item.key().is_none_or(|v| stable_key(v.syntax()))
                && item.value().is_some_and(|v| pure_literal(v.syntax()))
        }),
        Some(Expr::PrefixExpr(p)) => {
            p.op()
                .is_some_and(|t| matches!(t.kind().token(), Some(T::Plus | T::Minus)))
                && p.operand().is_some_and(|v| {
                    ast::Literal::cast(v.syntax().clone()).is_some_and(|l| {
                        matches!(
                            l.kind(),
                            Some(ast::LiteralKind::Int | ast::LiteralKind::Float)
                        )
                    })
                })
        }
        _ => false,
    }
}

pub(super) fn coalesce_assign(cx: &mut Cx<'_>, node: &PhpSyntaxNode) -> Option<PhpIntention> {
    if cx.options.level() < (7, 4) {
        return None;
    }
    let assignment = ast::AssignExpr::cast(node.clone())?;
    if assignment.op()?.kind().token() != Some(T::Eq) || assignment.by_ref() {
        return None;
    }
    let target = assignment.target()?;
    let value = assignment.value()?;
    let Expr::BinaryExpr(coalesce) = value else {
        return None;
    };
    if coalesce.op()?.kind().token() != Some(T::Coalesce) {
        return None;
    }
    let lhs = coalesce.lhs()?;
    let rhs = coalesce.rhs()?;
    if significant(target.syntax()) != significant(lhs.syntax()) {
        return None;
    }
    let allowed = match kind(target.syntax()) {
        Some(N::Variable) => {
            !target.syntax().text().to_string().starts_with("$_")
                && !matches!(
                    target.syntax().text().to_string().as_str(),
                    "$this" | "$GLOBALS" | "$_SESSION"
                )
        }
        Some(N::ArrayDimFetch) => {
            let base = target.syntax().first_child()?;
            let index = target.syntax().children().nth(1)?;
            kind(&base) == Some(N::Variable)
                && stable_key(&index)
                // Writes need not record an expression type for their target.
                // The identical coalescing read is evaluated and carries the
                // actual pre-write collection fact.
                && lhs.syntax().first_child().is_some_and(|read_base| {
                    array_variable(cx, &read_base, node)
                })
        }
        _ => false, // hooks, magic access, readonly, ArrayAccess and effectful lvalues
    };
    if !allowed {
        return None;
    }
    let comments = comments_outside(
        node,
        &[target.syntax().text_range(), rhs.syntax().text_range()],
    );
    Some(edit(
        "Replace with '??='",
        vec![(
            node.text_range(),
            format!(
                "{comments}{} ??= {}",
                trimmed(target.syntax()).1,
                trimmed(rhs.syntax()).1
            ),
        )],
    ))
}
fn significant(node: &PhpSyntaxNode) -> String {
    tokens(node)
        .filter(|t| !t.kind().is_trivia())
        .map(|t| t.text().to_string())
        .collect()
}
fn stable_key(node: &PhpSyntaxNode) -> bool {
    ast::Literal::cast(node.clone())
        .and_then(|n| n.token())
        .is_some_and(|t| match t.kind().token() {
            Some(T::LNumber) => small_integer(t.text()),
            Some(T::ConstantEncapsedString) => true,
            _ => false,
        })
}
fn array_variable(cx: &mut Cx<'_>, base: &PhpSyntaxNode, at: &PhpSyntaxNode) -> bool {
    if !matches!(
        cx.type_of(base),
        Some(PhpType::Collection(_) | PhpType::Array { .. } | PhpType::Shape(_))
    ) {
        return false;
    }
    let owner = scope(at);
    if introspection(&owner) {
        return false;
    }
    if kind(&owner) == Some(N::SourceFile)
        && owner.descendants().any(|n| {
            n.text_range().start() < at.text_range().start()
                && matches!(
                    kind(&n),
                    Some(N::FuncCall | N::MethodCall | N::StaticCall | N::NewExpr)
                )
        })
    {
        return false;
    }
    let variable = base.text().to_string();
    if variable.starts_with("$_") || variable == "$GLOBALS" {
        return false;
    }
    if tokens(&owner).any(|t| {
        t.text_range().start() < at.text_range().start()
            && t.text() == variable
            && t.parent()
                .is_some_and(|p| p.ancestors().any(|n| kind(&n) == Some(N::ClosureUse)))
    }) {
        return false;
    }
    let mut proven = ast::FunctionLike::cast(owner.clone()).is_some_and(|f| {
        f.params().any(|p| {
            p.variable().is_some_and(|t| t.text() == variable)
                && !p.by_ref()
                && p.ty().is_some_and(|t| t.syntax().text() == "array")
        })
    });
    for use_node in owner.descendants().filter(|n| {
        kind(n) == Some(N::Variable)
            && n.text_range().start() < at.text_range().start()
            && n.text().to_string() == variable
            && scope(n) == owner
    }) {
        if use_node
            .ancestors()
            .take_while(|n| n != &owner)
            .any(|n| matches!(kind(&n), Some(N::Arg | N::ForeachStmt | N::ClosureUse)))
        {
            return false;
        }
        if let Some(assignment) = use_node.parent().and_then(ast::AssignExpr::cast) {
            if assignment.by_ref() {
                return false;
            }
            if assignment.target().is_some_and(|v| v.syntax() == &use_node) {
                if assignment
                    .op()
                    .is_none_or(|t| t.kind().token() != Some(T::Eq))
                    || assignment
                        .value()
                        .is_none_or(|v| kind(v.syntax()) != Some(N::ArrayExpr))
                {
                    return false;
                }
                if assignment.syntax().parent().is_some_and(|p| {
                    kind(&p) == Some(N::ExprStmt)
                        && p.parent().is_some_and(|p| {
                            kind(&p) == Some(N::SourceFile) || p.parent().as_ref() == Some(&owner)
                        })
                }) {
                    proven = true;
                }
            }
        }
    }
    proven
}

#[cfg(test)]
#[path = "intentions_conversions_tests.rs"]
mod tests;
