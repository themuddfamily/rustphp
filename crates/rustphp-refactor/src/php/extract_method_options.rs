//! Explicit reference-preserving extraction and conservative duplicate proofs.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// ReturnValues preserves the existing extraction API. ByReference preserves
/// every fragment binding, including aliased inputs and non-live-out writes.
/// New bindings require an initial non-throwing literal/defined-variable prefix;
/// otherwise initialize them before selection. Rebinding and dynamic variable
/// tables are refused rather than approximated.
pub enum OutputStrategy {
    #[default]
    ReturnValues,
    ByReference,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Duplicate proofs are scoped to one statement list and require ByReference.
pub enum DuplicateStrategy {
    #[default]
    None,
    Exact,
    Renamed,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MethodKind {
    #[default]
    Auto,
    Static,
    Instance,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtractMethodOptions {
    pub outputs: OutputStrategy,
    pub duplicates: DuplicateStrategy,
    pub method_kind: MethodKind,
}

fn shared(name: &str) -> bool {
    matches!(
        name,
        "this"
            | "GLOBALS"
            | "_SERVER"
            | "_GET"
            | "_POST"
            | "_FILES"
            | "_COOKIE"
            | "_SESSION"
            | "_REQUEST"
            | "_ENV"
    )
}

pub(super) fn bindings(scope: &PhpSyntaxNode, fragment: TextRange) -> Vec<String> {
    let mut names = Vec::new();
    for token in scope_variables(scope, scope)
        .into_iter()
        .filter(|token| fragment.contains_range(token.text_range()))
    {
        let name = token.text()[1..].to_string();
        if !shared(&name) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn read_write(token: &rustphp_syntax::php::PhpSyntaxToken) -> (bool, bool) {
    let Some(mut node) = token.parent() else {
        return (true, false);
    };
    while let Some(parent) = node.parent() {
        match kind(&parent) {
            Some(N::ArrayDimFetch) if parent.first_child().as_ref() == Some(&node) => {
                node = parent;
            }
            Some(N::AssignExpr) if parent.first_child().as_ref() == Some(&node) => {
                let simple = sig_tokens(&parent).any(|token| tkind(&token) == T::Equal);
                return (!simple || kind(&node) == Some(N::ArrayDimFetch), true);
            }
            Some(N::PrefixExpr | N::PostfixExpr)
                if sig_tokens(&parent).any(|token| matches!(tkind(&token), T::Inc | T::Dec)) =>
            {
                return (true, true)
            }
            _ => return (true, false),
        }
    }
    (true, false)
}

fn direct_assignment(statement: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
    if kind(statement) != Some(N::ExprStmt) {
        return None;
    }
    statement
        .children()
        .find(|node| kind(node) == Some(N::AssignExpr))
}

fn bound_before(scope: &PhpSyntaxNode, fragment: TextRange) -> BTreeSet<String> {
    let mut bound = BTreeSet::new();
    for node in scope
        .children()
        .filter(|node| matches!(kind(node), Some(N::ParamList | N::ClosureUse)))
    {
        for token in sig_tokens(&node).filter(|token| tkind(token) == T::Variable) {
            bound.insert(token.text()[1..].to_string());
        }
    }
    // Only unconditional direct assignments in enclosing statement lists prove
    // availability. Conditional definitions are deliberately not guessed.
    let anchor = covering_node(scope, fragment);
    for block in anchor
        .ancestors()
        .take_while(|node| *node != *scope)
        .filter(|node| matches!(kind(node), Some(N::Block | N::AltBlock)))
    {
        for statement in block
            .children()
            .filter(|statement| trimmed_range(statement).end() <= fragment.start())
        {
            if let Some(assignment) = direct_assignment(&statement) {
                if let Some(lhs) = assignment
                    .first_child()
                    .filter(|lhs| kind(lhs) == Some(N::Variable))
                {
                    if let Some(token) = sig_tokens(&lhs).find(|token| tkind(token) == T::Variable)
                    {
                        bound.insert(token.text()[1..].to_string());
                    }
                }
            }
        }
    }
    bound
}

fn initial_assignment(statement: &PhpSyntaxNode, bound: &BTreeSet<String>) -> Option<String> {
    let assignment = direct_assignment(statement)?;
    if !sig_tokens(&assignment).any(|token| tkind(&token) == T::Equal) {
        return None;
    }
    let mut children = assignment.children();
    let lhs = children
        .next()
        .filter(|lhs| kind(lhs) == Some(N::Variable))?;
    let name = sig_tokens(&lhs)
        .find(|token| tkind(token) == T::Variable)?
        .text()[1..]
        .to_string();
    let rhs = children.next()?;
    let safe = match kind(&rhs) {
        Some(N::Literal) => true,
        Some(N::ConstFetch) => matches!(
            rhs.text().to_string().to_ascii_lowercase().as_str(),
            "true" | "false" | "null"
        ),
        Some(N::ArrayExpr) => rhs.children().next().is_none(),
        Some(N::Variable) => sig_tokens(&rhs)
            .find(|token| tkind(token) == T::Variable)
            .is_some_and(|token| bound.contains(&token.text()[1..])),
        _ => false,
    };
    safe.then_some(name)
}

pub(super) fn validate_reference_fragment(
    scope: &PhpSyntaxNode,
    fragment: TextRange,
) -> Result<(), String> {
    if !matches!(
        kind(scope),
        Some(N::FunctionDecl | N::MethodDecl | N::Closure)
    ) {
        return Err("Reference outputs require a function, method or closure scope".into());
    }
    if kind(scope) == Some(N::Closure)
        && !scope
            .ancestors()
            .skip(1)
            .any(|node| matches!(kind(&node), Some(N::FunctionDecl | N::MethodDecl)))
    {
        return Err(
            "Reference extraction of a file-scope closure has no safe named helper insertion point"
                .into(),
        );
    }
    let scope_tokens: Vec<_> = sig_tokens(scope)
        .filter(|token| {
            token
                .parent()
                .is_some_and(|parent| scope_of(&parent) == *scope)
        })
        .collect();
    let sensitive = [
        "get_defined_vars",
        "extract",
        "compact",
        "parse_str",
        "mb_parse_str",
        "func_get_args",
        "func_get_arg",
        "func_num_args",
        "debug_backtrace",
        "debug_print_backtrace",
        "debug_zval_dump",
        "xdebug_debug_zval",
        "call_user_func",
        "call_user_func_array",
        "forward_static_call",
        "forward_static_call_array",
        "assert",
    ];
    if scope_tokens.iter().any(|token| {
        matches!(
            tkind(token),
            T::Eval
                | T::Include
                | T::IncludeOnce
                | T::Require
                | T::RequireOnce
                | T::Unset
                | T::Dollar
                | T::DollarOpenCurlyBraces
                | T::StringVarname
        ) || sensitive.iter().any(|name| {
            token
                .text()
                .trim_start_matches('\\')
                .eq_ignore_ascii_case(name)
        })
    }) || scope.descendants().any(|node| {
        scope_of(&node) == *scope
            && matches!(
                kind(&node),
                Some(
                    N::GlobalStmt
                        | N::StaticVarStmt
                        | N::VariableVariable
                        | N::GotoStmt
                        | N::LabelStmt
                )
            )
    }) {
        return Err("Reference extraction cannot preserve dynamic variable tables, unset/global/static bindings or frame introspection".into());
    }
    let root = scope.ancestors().last().unwrap_or_else(|| scope.clone());
    if root
        .descendants()
        .filter(|node| kind(node) == Some(N::UseDecl))
        .any(|import| {
            let tokens: Vec<_> = sig_tokens(&import).collect();
            tokens.iter().any(|token| tkind(token) == T::Function)
                && tokens.iter().any(|token| {
                    sensitive.iter().any(|name| {
                        token
                            .text()
                            .trim_start_matches('\\')
                            .eq_ignore_ascii_case(name)
                    })
                })
        })
    {
        return Err(
            "Imported frame-sensitive function aliases cannot be extracted by reference".into(),
        );
    }

    let nodes = selected_statements(&root, &root.text().to_string(), fragment)
        .unwrap_or_else(|| vec![covering_node(scope, fragment)]);
    for node in &nodes {
        if node
            .descendants()
            .any(|child| is_scope(&child) || kind(&child) == Some(N::ArrowFunction))
        {
            return Err(
                "Reference extraction does not move nested function or closure captures".into(),
            );
        }
        for control in node
            .descendants()
            .filter(|control| matches!(kind(control), Some(N::BreakStmt | N::ContinueStmt)))
        {
            let values: Vec<_> = sig_tokens(&control)
                .skip(1)
                .filter(|token| tkind(token) != T::Semicolon)
                .collect();
            let level = if values.is_empty() {
                1
            } else if values.len() == 1 {
                values[0]
                    .text()
                    .parse::<usize>()
                    .map_err(|_| "Reference extraction requires a literal break/continue level")?
            } else {
                return Err("Reference extraction requires a literal break/continue level".into());
            };
            let local = control
                .ancestors()
                .filter(|ancestor| {
                    fragment.contains_range(trimmed_range(ancestor))
                        && matches!(
                            kind(ancestor),
                            Some(
                                N::WhileStmt
                                    | N::DoWhileStmt
                                    | N::ForStmt
                                    | N::ForeachStmt
                                    | N::SwitchStmt
                            )
                        )
                })
                .count();
            if level == 0 || level > local {
                return Err("Break/continue escapes the extracted fragment".into());
            }
        }
        if node.descendants().any(|call| {
            kind(&call) == Some(N::FuncCall)
                && !call
                    .first_child()
                    .is_some_and(|callee| matches!(kind(&callee), Some(N::Name | N::Identifier)))
        }) {
            return Err("Dynamic function calls cannot prove caller-scope semantics for reference extraction".into());
        }
        let tokens: Vec<_> = sig_tokens(node).collect();
        if tokens.iter().any(|token| {
            matches!(
                tkind(token),
                T::FuncC | T::MethodC | T::ClassC | T::TraitC | T::NsC | T::Line | T::PropertyC
            )
        }) {
            return Err("The fragment observes its original declaration or source line".into());
        }
        if tokens.windows(2).any(|tokens| {
            tkind(&tokens[0]) == T::Equal
                && matches!(
                    tkind(&tokens[1]),
                    T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
                )
        }) || node.descendants().any(|node| {
            kind(&node) == Some(N::ForeachStmt)
                && sig_tokens(&node).any(|token| {
                    matches!(
                        tkind(&token),
                        T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
                    )
                })
        }) {
            return Err(
                "Reference rebinding and by-reference foreach cannot cross a helper boundary"
                    .into(),
            );
        }
    }
    let mut available = bound_before(scope, fragment);
    let mut pending: BTreeSet<_> = bindings(scope, fragment)
        .into_iter()
        .filter(|name| !available.contains(name))
        .collect();
    for node in nodes {
        // Passing a new binding by reference creates null at call admission.
        // All such bindings must be initialized by a non-throwing prefix before
        // any operation could escape and expose a formerly-undefined variable.
        if !pending.is_empty() {
            let initialized = initial_assignment(&node, &available).filter(|name| pending.contains(name))
                .ok_or("New reference outputs need an initial literal/defined-variable assignment prefix; initialize other bindings before extracting")?;
            pending.remove(&initialized);
        }
        let vars = scope_variables(&node, scope);
        let simple = direct_assignment(&node).is_some();
        for token in &vars {
            let name = &token.text()[1..];
            if shared(name) {
                continue;
            }
            let (read, _) = read_write(token);
            if !available.contains(name) && (read || !simple) {
                return Err(format!(
                    "Cannot prove ${name} is initialized before the extracted fragment reads it"
                ));
            }
        }
        if simple {
            for token in vars {
                if read_write(&token).1 {
                    available.insert(token.text()[1..].to_string());
                }
            }
        }
    }
    Ok(())
}

pub(super) struct Duplicate {
    pub range: TextRange,
    pub names: BTreeMap<String, String>,
}

fn alpha_match(
    selected: &[PhpSyntaxNode],
    candidate: &[PhpSyntaxNode],
    renamed: bool,
) -> Option<BTreeMap<String, String>> {
    let tokens = |nodes: &[PhpSyntaxNode]| nodes.iter().flat_map(sig_tokens).collect::<Vec<_>>();
    let left = tokens(selected);
    let right = tokens(candidate);
    if left.len() != right.len() {
        return None;
    }
    let mut names = BTreeMap::new();
    let mut reverse = BTreeMap::new();
    for (left, right) in left.iter().zip(right.iter()) {
        if left.kind() != right.kind() {
            return None;
        }
        if tkind(left) == T::Variable
            && super::super::syntax::is_variable_use(left)
            && super::super::syntax::is_variable_use(right)
        {
            let a = &left.text()[1..];
            let b = &right.text()[1..];
            if shared(a) || shared(b) || !renamed {
                if a != b {
                    return None;
                }
            }
            if names.get(a).is_some_and(|mapped| mapped != b)
                || reverse.get(b).is_some_and(|mapped| mapped != a)
            {
                return None;
            }
            names.insert(a.to_string(), b.to_string());
            reverse.insert(b.to_string(), a.to_string());
        } else if left.text() != right.text() {
            return None;
        }
    }
    Some(names)
}

pub(super) fn duplicates(
    scope: &PhpSyntaxNode,
    selected: &[PhpSyntaxNode],
    original: TextRange,
    strategy: DuplicateStrategy,
    warnings: &mut Vec<String>,
) -> Vec<Duplicate> {
    let Some(block) = selected.first().and_then(PhpSyntaxNode::parent) else {
        return Vec::new();
    };
    if selected
        .iter()
        .any(|node| !matches!(kind(node), Some(N::ExprStmt | N::EchoStmt)))
    {
        warnings.push(
            "Duplicate replacement only considers straight-line expression/echo statements".into(),
        );
        return Vec::new();
    }
    if selected.len() > 64 || usize::from(original.len()) > 64 * 1024 {
        warnings.push("Duplicate matching is limited to 64 statements and 64 KiB".into());
        return Vec::new();
    }
    if block.children().count() > 2048 {
        warnings.push("Duplicate search is limited to the first 2048 sibling statements".into());
    }
    let statements: Vec<_> = block.children().take(2048).collect();
    let mut matches = Vec::new();
    let original_roles: Vec<_> = selected
        .iter()
        .flat_map(|node| scope_variables(node, scope))
        .map(|token| (token.text().to_string(), read_write(&token)))
        .collect();
    for window in statements.windows(selected.len()) {
        let candidate = TextRange::new(
            trimmed_range(&window[0]).start(),
            trimmed_range(window.last().unwrap()).end(),
        );
        if candidate == original
            || candidate
                .intersect(original)
                .is_some_and(|overlap| !overlap.is_empty())
            || matches.iter().any(|other: &Duplicate| {
                other
                    .range
                    .intersect(candidate)
                    .is_some_and(|overlap| !overlap.is_empty())
            })
        {
            continue;
        }
        if window.iter().any(|node| {
            scope_of(node) != *scope || !matches!(kind(node), Some(N::ExprStmt | N::EchoStmt))
        }) {
            continue;
        }
        let Some(names) = alpha_match(selected, window, strategy == DuplicateStrategy::Renamed)
        else {
            continue;
        };
        let roles: Vec<_> = window
            .iter()
            .flat_map(|node| scope_variables(node, scope))
            .map(|token| (token.text().to_string(), read_write(&token)))
            .collect();
        let roles_match =
            original_roles
                .iter()
                .zip(roles.iter())
                .all(|((name, role), (other, other_role))| {
                    names
                        .get(&name[1..])
                        .is_some_and(|mapped| format!("${mapped}") == *other)
                        && role == other_role
                })
                && original_roles.len() == roles.len();
        let comments = window
            .iter()
            .flat_map(|node| node.descendants_with_tokens())
            .filter_map(|element| element.into_token())
            .any(|token| matches!(tkind(&token), T::Comment | T::DocComment));
        if !roles_match || comments || validate_reference_fragment(scope, candidate).is_err() {
            if warnings.len() < 16 {
                warnings.push(format!("Skipped a similar fragment at byte {}: dataflow, comments or binding safety differs", u32::from(candidate.start())));
            }
            continue;
        }
        matches.push(Duplicate {
            range: candidate,
            names,
        });
        if matches.len() >= 128 {
            warnings.push("Duplicate replacement stopped at 128 safe matches".into());
            break;
        }
    }
    matches
}
