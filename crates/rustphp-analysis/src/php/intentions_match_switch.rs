//! Lower match expressions to switch statements without inventing callbacks or
//! exception classes. PHP 8's compiler keeps the subject alive through the arm,
//! then releases it before the enclosing assignment/return (zend_compile_match).
use super::*;

#[derive(Clone)]
enum Context {
    Return,
    Assign(String),
    Statement,
}
struct Arm {
    conditions: Vec<PhpSyntaxNode>,
    value: PhpSyntaxNode,
    default: bool,
}

pub(super) fn convert(cx: &Cx<'_>, node: &PhpSyntaxNode) -> Option<PhpIntention> {
    if cx.options.level() < (8, 0) {
        return None;
    }
    let matched = ast::MatchExpr::cast(node.clone())?;
    let subject = matched.subject()?;
    let mut expression = node.clone();
    while expression
        .parent()
        .is_some_and(|n| kind(&n) == Some(N::ParenExpr))
    {
        expression = expression.parent()?;
    }
    let parent = expression.parent()?;
    let (statement, context, target_range) = match kind(&parent)? {
        N::ReturnStmt => (parent, Context::Return, None),
        N::ExprStmt => (parent, Context::Statement, None),
        N::AssignExpr => {
            let assignment = ast::AssignExpr::cast(parent.clone())?;
            if assignment.op()?.kind().token() != Some(T::Eq)
                || assignment.by_ref()
                || assignment.value()?.syntax() != &expression
            {
                return None;
            }
            let target = assignment.target()?;
            // Arbitrary lvalues may be evaluated before the match. Delaying a
            // receiver/key lookup until after its arm would change that order.
            if kind(target.syntax()) != Some(N::Variable)
                || tokens(target.syntax())
                    .any(|t| t.kind().token() != Some(T::Variable) && !t.kind().is_trivia())
            {
                return None;
            }
            let mut outer = parent;
            while outer
                .parent()
                .is_some_and(|n| kind(&n) == Some(N::ParenExpr))
            {
                outer = outer.parent()?;
            }
            let statement = outer.parent().filter(|n| kind(n) == Some(N::ExprStmt))?;
            (
                statement,
                Context::Assign(trimmed(target.syntax()).1),
                Some(target.syntax().text_range()),
            )
        }
        _ => return None, // Embedded calls/short-circuiting/arrow bodies need a larger plan.
    };
    let owner = node
        .ancestors()
        .find(|n| {
            matches!(
                kind(n),
                Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
            )
        })
        .unwrap_or_else(|| node.ancestors().last().unwrap());
    if matches!(context, Context::Return)
        && ast::FunctionLike::cast(owner.clone()).is_some_and(|f| f.by_ref())
    {
        return None;
    }
    if node
        .descendants()
        .any(|n| matches!(kind(&n), Some(N::YieldExpr | N::YieldFromExpr)))
    {
        return None;
    }
    let mut arms = Vec::new();
    let mut defaults = 0;
    for arm in matched.arms() {
        let mut expressions = arm.exprs();
        let value = expressions.pop()?.syntax().clone();
        if arm.is_default() {
            defaults += 1;
            if !expressions.is_empty() {
                return None;
            }
        } else if expressions.is_empty() {
            return None;
        }
        arms.push(Arm {
            conditions: expressions
                .into_iter()
                .map(|n| n.syntax().clone())
                .collect(),
            value,
            default: arm.is_default(),
        });
    }
    if defaults > 1 {
        return None;
    }
    // Literal subjects and homogeneous labels allow ordinary switch equality
    // without weakening match's identity contract, and need no staging at all.
    let direct = defaults == 1
        && domain(subject.syntax()).is_some_and(|d| {
            arms.iter()
                .flat_map(|a| &a.conditions)
                .all(|n| domain(n) == Some(d))
        });
    if !direct && volatile_variable_subject(subject.syntax(), node, &owner) {
        return None;
    }
    if !direct && (kind(&owner) == Some(N::SourceFile) || observable_scope(&owner)) {
        return None;
    }
    let indent = line_indent(cx.text, statement.text_range().start());
    let mut reused = vec![subject.syntax().text_range()];
    if let Some(r) = target_range {
        reused.push(r);
    }
    for arm in &arms {
        reused.push(arm.value.text_range());
        reused.extend(arm.conditions.iter().map(|n| n.text_range()));
    }
    let comments = tokens(&statement)
        .filter(|t| {
            matches!(t.kind().token(), Some(T::Comment | T::DocComment))
                && !reused.iter().any(|r| r.contains_range(t.text_range()))
        })
        .map(|t| t.text().to_string())
        .collect::<Vec<_>>();
    let subject_var = unique(cx.text, "$__rustphp_match_subject");
    let result_var = unique(cx.text, "$__rustphp_match_result");
    let mut cases = Vec::new();
    let case_indent = if direct {
        format!("{indent}    ")
    } else {
        format!("{indent}            ")
    };
    for arm in &arms {
        if arm.default {
            cases.push(format!("{case_indent}default:"));
        } else {
            for condition in &arm.conditions {
                let condition = trimmed(condition).1;
                cases.push(if direct {
                    format!("{case_indent}case {condition}:")
                } else {
                    format!("{case_indent}case ({subject_var} === ({condition})):")
                });
            }
        }
        let value = trimmed(&arm.value).1;
        if direct {
            let body = match &context {
                Context::Return => format!("return {value};"),
                Context::Assign(target) => format!("{target} = {value};"),
                Context::Statement => format!("{value};"),
            };
            cases.push(format!("{case_indent}    {body}"));
            if !matches!(context, Context::Return) {
                cases.push(format!("{case_indent}    break;"));
            }
        } else {
            cases.push(format!("{case_indent}    {result_var} = {value};"));
            cases.push(format!("{case_indent}    break;"));
        }
    }
    if defaults == 0 {
        // Do not construct UnhandledMatchError: its name may be shadowed and
        // its exact message/value formatting depends on the running PHP version.
        // The empty native match invokes precisely the engine's own failure.
        cases.push(format!(
            "{case_indent}default:\n{case_indent}    match ({subject_var}) {{}};"
        ));
    }
    let comment_text = comments
        .iter()
        .map(|c| format!("{indent}    {c}\n"))
        .collect::<String>();
    let replacement = if direct {
        let comments = if comment_text.is_empty() {
            String::new()
        } else {
            format!("{comment_text}{indent}")
        };
        format!(
            "{comments}switch ({}) {{\n{}\n{indent}}}",
            trimmed(subject.syntax()).1,
            cases.join("\n")
        )
    } else {
        let tail = match &context {
            Context::Return => format!("{indent}    return {result_var};"),
            Context::Assign(target) => format!("{indent}    {target} = {result_var};"),
            Context::Statement => String::new(),
        };
        // Scope result staging separately from subject staging. The subject is
        // released after the selected value but before return type verification
        // or the enclosing assignment, just as the original match expression.
        // Result cleanup is also before any surrounding user finally block.
        format!(
            "{{\n{comment_text}{indent}    {subject_var} = {};\n{indent}    try {{\n{indent}        try {{\n{indent}            switch (true) {{\n{}\n{indent}            }}\n{indent}        }} finally {{\n{indent}            unset({subject_var});\n{indent}        }}\n{tail}\n{indent}    }} finally {{\n{indent}        unset({result_var});\n{indent}    }}\n{indent}}}",
            trimmed(subject.syntax()).1,
            cases.join("\n")
        )
    };
    Some(edit(
        "Convert 'match' to 'switch'",
        vec![(statement.text_range(), replacement)],
    ))
}

// A compiled CV subject can be rebound by case expressions or aliases. Taking a
// new value snapshot must not change its comparison/destructor behavior.
fn volatile_variable_subject(
    subject: &PhpSyntaxNode,
    matched: &PhpSyntaxNode,
    owner: &PhpSyntaxNode,
) -> bool {
    let mut subject = subject.clone();
    while kind(&subject) == Some(N::ParenExpr) {
        let Some(inner) = subject.first_child() else {
            return true;
        };
        subject = inner;
    }
    if kind(&subject) != Some(N::Variable) {
        return false;
    }
    let name = subject.text().to_string();
    let parameter = ast::FunctionLike::cast(owner.clone()).is_some_and(|f| {
        f.params()
            .any(|p| p.variable().is_some_and(|t| t.text() == name))
    });
    let captured = ast::Closure::cast(owner.clone()).is_some_and(|c| {
        c.uses().any(|capture| {
            tokens(capture.syntax())
                .any(|t| t.kind().token() == Some(T::Variable) && t.text() == name)
        })
    });
    let assigned = owner
        .descendants()
        .filter_map(ast::AssignExpr::cast)
        .any(|a| {
            a.syntax().text_range().end() < matched.text_range().start()
                && a.op().is_some_and(|t| t.kind().token() == Some(T::Eq))
                && !a.by_ref()
                && a.target().is_some_and(|v| {
                    kind(v.syntax()) == Some(N::Variable) && v.syntax().text().to_string() == name
                })
                && a.syntax().parent().is_some_and(|p| {
                    kind(&p) == Some(N::ExprStmt)
                        && p.parent()
                            .is_some_and(|p| p.parent().as_ref() == Some(owner))
                })
        });
    if !parameter && !captured && !assigned {
        return true;
    }

    let significant = tokens(owner)
        .filter(|t| !t.kind().is_trivia())
        .collect::<Vec<_>>();
    if significant.windows(2).any(|pair| {
        matches!(
            pair[0].kind().token(),
            Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
        ) && pair[1].text() == name
    }) {
        return true;
    }
    for variable in owner.descendants().filter(|n| {
        kind(n) == Some(N::Variable)
            && n.text().to_string() == name
            && !subject.text_range().contains_range(n.text_range())
    }) {
        let before = variable.text_range().start() < matched.text_range().start();
        let within = matched.text_range().contains_range(variable.text_range());
        if !before && !within {
            continue;
        }
        if variable
            .ancestors()
            .take_while(|n| n != owner)
            .any(|n| kind(&n) == Some(N::Arg))
        {
            return true;
        }
        if let Some(assignment) = variable
            .ancestors()
            .take_while(|n| n != owner)
            .find_map(ast::AssignExpr::cast)
        {
            if assignment.by_ref()
                || (within
                    && assignment.target().is_some_and(|t| {
                        t.syntax()
                            .text_range()
                            .contains_range(variable.text_range())
                    }))
            {
                return true;
            }
        }
        if within
            && variable.ancestors().take_while(|n| n != matched).any(|n| {
                matches!(
                    kind(&n),
                    Some(N::PrefixExpr | N::PostfixExpr | N::UnsetStmt | N::ForeachStmt)
                )
            })
        {
            return true;
        }
    }
    false
}

fn tokens(node: &PhpSyntaxNode) -> impl Iterator<Item = PhpSyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
}
fn unique(text: &str, prefix: &str) -> String {
    let mut name = prefix.to_string();
    while text.contains(&name) {
        name.push('_');
    }
    name
}
fn observable_scope(scope: &PhpSyntaxNode) -> bool {
    scope
        .descendants()
        .any(|n| kind(&n) == Some(N::VariableVariable))
        || tokens(scope).any(|t| {
            matches!(
                t.kind().token(),
                Some(
                    T::Eval | T::Global | T::Include | T::IncludeOnce | T::Require | T::RequireOnce
                )
            ) || matches!(
                t.text()
                    .trim_start_matches('\\')
                    .to_ascii_lowercase()
                    .as_str(),
                "get_defined_vars" | "extract" | "compact"
            )
        })
}
#[derive(Clone, Copy, PartialEq)]
enum Domain {
    Int,
    Bool,
    String,
}
fn domain(node: &PhpSyntaxNode) -> Option<Domain> {
    let text = node.text().to_string();
    if matches!(text.to_ascii_lowercase().as_str(), "true" | "false") {
        return Some(Domain::Bool);
    }
    let literal = ast::Literal::cast(node.clone())?;
    let token = literal.token()?;
    match token.kind().token()? {
        T::LNumber
            if token.text().chars().all(|c| c.is_ascii_digit())
                && token.text().parse::<i32>().is_ok() =>
        {
            Some(Domain::Int)
        }
        T::ConstantEncapsedString => {
            let raw = token.text();
            let inner = raw.get(1..raw.len().checked_sub(1)?)?;
            // Exclude every potentially numeric string rather than relying on
            // Rust's float parser to implement PHP's numeric-string grammar.
            if inner.contains('\\') || inner.chars().any(|c| c.is_ascii_digit()) {
                None
            } else {
                Some(Domain::String)
            }
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "intentions_match_switch_tests.rs"]
mod tests;
