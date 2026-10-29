//! Closure-to-method extraction keeps the original Closure as a typed forwarding wrapper.
use super::super::members::insert_member;
use super::super::syntax::{decl_name, enclosing_class, kind, sig_tokens, tkind, trimmed_range};
use super::super::{is_identifier, EditSet, PhpRefactoring, PhpWorkspace};
use rustphp_core::TextSize;
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpTokenKind as T};
use std::collections::BTreeSet;
use std::path::Path;

/// Extract a closure's implementation while retaining its Closure value, signature,
/// binding, explicit use-list and invocation-time argument/default evaluation.
/// Rebinding/invocation introspection and generators need separate semantic support.
pub fn closure_to_method(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    method_name: &str,
) -> Result<PhpRefactoring, String> {
    if !is_identifier(method_name) || method_name.starts_with("__") {
        return Err("Choose a non-magic PHP method name".into());
    }
    let text = ws.text(path).ok_or("Cannot read the file")?;
    let parse = ws.db.parse(path).ok_or("Cannot parse the file")?;
    if !parse.errors().is_empty() {
        return Err("Fix syntax errors before converting a closure".into());
    }
    let root = parse.syntax_node();
    if sig_tokens(&root).any(|token| {
        ["bind", "bindTo", "call"]
            .iter()
            .any(|name| token.text().eq_ignore_ascii_case(name))
    }) {
        return Err("This file may rebind Closure objects; forwarding methods cannot preserve arbitrary rebinding".into());
    }

    let closure = significant_token_at(&root, offset)
        .and_then(|token| {
            token
                .parent_ancestors()
                .find(|node| matches!(kind(node), Some(N::Closure | N::ArrowFunction)))
        })
        .ok_or("Place the caret inside an anonymous function or arrow function")?;
    let class =
        enclosing_class(&closure).ok_or("A closure must be inside a class to extract a method")?;
    if !matches!(kind(&class), Some(N::ClassDecl | N::AnonymousClass)) {
        return Err("Only concrete class closures are supported".into());
    }
    if let Some(name) = decl_name(&class) {
        let context =
            rustphp_semantic::php::names::NameContext::at(&root, class.text_range().start());
        let fqn = if context.namespace.is_empty() {
            name.text().to_string()
        } else {
            format!("{}\\{}", context.namespace, name.text())
        };
        check_hierarchy(ws, &fqn, method_name)?;
    } else {
        if class
            .descendants()
            .any(|node| matches!(kind(&node), Some(N::ExtendsClause | N::TraitUse)))
        {
            return Err(
                "Cannot resolve this anonymous class's inherited/trait helper-name conflicts"
                    .into(),
            );
        }
        if class
            .descendants()
            .filter(|node| kind(node) == Some(N::MethodDecl))
            .filter_map(|node| decl_name(&node))
            .any(|name| name.text().eq_ignore_ascii_case(method_name))
        {
            return Err("A method with this name already exists".into());
        }
    }
    let params = closure
        .children()
        .find(|node| kind(node) == Some(N::ParamList))
        .ok_or("Missing closure parameters")?;
    let body = closure
        .children()
        .find(|node| kind(node) == Some(N::Block))
        .or_else(|| {
            (kind(&closure) == Some(N::ArrowFunction))
                .then(|| closure.children().last())
                .flatten()
        })
        .ok_or("Missing closure body")?;
    if body.descendants().any(|node| {
        matches!(
            kind(&node),
            Some(
                N::Closure | N::ArrowFunction | N::FunctionDecl | N::ClassDecl | N::AnonymousClass
            )
        )
    }) {
        return Err("Nested callable/class scopes require a separate capture proof".into());
    }
    let tokens: Vec<_> = sig_tokens(&body).collect();
    if tokens.iter().any(|token| {
        matches!(tkind(token), T::Yield | T::YieldFrom | T::Static)
            || token.text().starts_with("__")
            || [
                "eval",
                "get_defined_vars",
                "func_get_args",
                "func_get_arg",
                "func_num_args",
                "debug_backtrace",
                "debug_print_backtrace",
                "extract",
                "compact",
            ]
            .iter()
            .any(|name| token.text().eq_ignore_ascii_case(name))
    }) {
        return Err("Generators, static locals and lexical/introspection-sensitive bodies cannot be moved safely".into());
    }
    if tokens
        .iter()
        .any(|token| token.text() == "$" || token.text() == "${")
    {
        return Err("Dynamic variables require an explicit capture proof".into());
    }
    let start = usize::from(trimmed_range(&closure).start());
    let param_start = usize::from(trimmed_range(&params).start());
    if text[start..param_start].contains('&') {
        return Err("Reference-returning closures require a separate alias proof".into());
    }
    let mut param_names = BTreeSet::new();
    let mut forwarded = Vec::new();
    let mut declarations = Vec::new();
    let mut variadic = false;
    for param in params
        .children()
        .filter(|node| kind(node) == Some(N::Param))
    {
        let name = sig_tokens(&param)
            .find(|token| tkind(token) == T::Variable)
            .ok_or("Missing parameter name")?
            .text()
            .to_string();
        let spread = sig_tokens(&param).any(|token| token.text() == "...");
        variadic |= spread;
        param_names.insert(name.clone());
        forwarded.push(format!("{}{name}", if spread { "..." } else { "" }));
        declarations.push(param.text().to_string().trim().to_string());
    }
    let uses = closure
        .children()
        .find(|node| kind(node) == Some(N::ClosureUseList));
    let mut captures: BTreeSet<String> = if let Some(uses) = uses {
        sig_tokens(&uses)
            .filter(|token| tkind(token) == T::Variable)
            .map(|token| token.text().to_string())
            .collect()
    } else if kind(&closure) == Some(N::ArrowFunction) {
        tokens
            .iter()
            .filter(|token| tkind(token) == T::Variable)
            .map(|token| token.text().to_string())
            .filter(|name| !param_names.contains(name) && !superglobal(name) && name != "$this")
            .collect()
    } else {
        BTreeSet::new()
    };
    captures.retain(|name| !param_names.contains(name));
    if kind(&closure) == Some(N::ArrowFunction) && !captures.is_empty() {
        let enclosing = closure
            .ancestors()
            .skip(1)
            .find(|node| {
                matches!(
                    kind(node),
                    Some(N::MethodDecl | N::FunctionDecl | N::Closure | N::ArrowFunction)
                )
            })
            .ok_or("Cannot prove arrow capture initialization")?;
        let definitely_bound = definite_bindings(&closure, &enclosing)?;
        if captures.iter().any(|name| !definitely_bound.contains(name)) {
            return Err("Implicit arrow captures must be definitely initialized before creation; forwarding an undefined capture would change diagnostics".into());
        }
    }

    if variadic && !captures.is_empty() {
        return Err("Captured variadic closures need named-argument collision handling".into());
    }
    let wants_this = tokens
        .iter()
        .any(|token| tkind(token) == T::Variable && token.text() == "$this");
    // Even an implicit parent::method() may require the closure's instance.
    // Keep that dispatch available for every closure with a proven binding.
    let mut instance = false;
    for ancestor in closure.ancestors() {
        if matches!(kind(&ancestor), Some(N::Closure | N::ArrowFunction))
            && ancestor
                .children_with_tokens()
                .filter_map(|item| item.into_token())
                .any(|token| tkind(&token) == T::Static)
        {
            break;
        }
        if kind(&ancestor) == Some(N::FunctionDecl) {
            break;
        }
        if kind(&ancestor) == Some(N::MethodDecl) {
            instance = !ancestor
                .children()
                .filter(|node| kind(node) == Some(N::ModifierList))
                .any(|node| sig_tokens(&node).any(|token| tkind(&token) == T::Static));
            break;
        }
    }
    if wants_this && !instance {
        return Err("Cannot prove that this closure has an instance binding".into());
    }
    let return_type = closure
        .children()
        .find(|node| kind(node) == Some(N::ReturnType))
        .map(|node| node.text().to_string())
        .unwrap_or_default();
    let no_return = return_type
        .split(':')
        .last()
        .is_some_and(|ty| matches!(ty.trim(), "void" | "never"));
    let mut args: Vec<String> = captures.iter().cloned().collect();
    args.extend(forwarded);
    let call = format!(
        "{}{method_name}({})",
        if instance { "$this->" } else { "self::" },
        args.join(", ")
    );
    let forwarding = if no_return {
        format!("{{ {call}; }}")
    } else {
        format!("{{ return {call}; }}")
    };
    let original_body = body.text().to_string();
    let method_body = if kind(&closure) == Some(N::ArrowFunction) {
        format!("{{ return {}; }}", original_body.trim())
    } else {
        original_body
    };
    let mut method_params: Vec<String> = captures.iter().map(|name| format!("&{name}")).collect();
    method_params.extend(declarations);
    let member = format!(
        "private {}function {method_name}({}){} {}",
        if instance { "" } else { "static " },
        method_params.join(", "),
        return_type,
        method_body
    );
    let mut edits = EditSet::default();
    if kind(&closure) == Some(N::ArrowFunction) {
        // Keep fn itself: this also preserves automatic by-value capture and staticness.
        edits.add(path, trimmed_range(&body), call);
    } else {
        edits.add(path, trimmed_range(&body), forwarding);
    }
    insert_member(&mut edits, path, &text, &class, &member)?;
    Ok(PhpRefactoring { title: format!("Convert closure to method {method_name}"), ops: edits.into_ops()?, warnings: vec!["The forwarding Closure retains its signature and captures; arbitrary later Closure::bind/call rebinding and reflection of implementation details are not supported".into()] })
}
/// A deliberately bounded dominance proof. Only completed straight-line simple
/// assignments and bindings on the ancestor path count; branch/loop exits and
/// assignments in the containing expression never establish a binding.
fn definite_bindings(
    closure: &rustphp_syntax::php::PhpSyntaxNode,
    enclosing: &rustphp_syntax::php::PhpSyntaxNode,
) -> Result<BTreeSet<String>, String> {
    let mut budget = 0usize;
    for token in sig_tokens(enclosing) {
        budget += 1;
        if budget > 20_000 {
            return Err("Arrow capture binding proof exceeds 20000 tokens".into());
        }
        if matches!(
            tkind(&token),
            T::Include | T::IncludeOnce | T::Require | T::RequireOnce
        ) || token.text() == "$"
            || token.text() == "${"
            || ["unset", "eval", "extract", "goto"]
                .iter()
                .any(|name| token.text().eq_ignore_ascii_case(name))
        {
            return Err("Dynamic variables, unset/eval/extract or goto make arrow capture bindings ambiguous".into());
        }
    }
    let mut bound: BTreeSet<String> = enclosing
        .children()
        .filter(|node| matches!(kind(node), Some(N::ParamList | N::ClosureUseList)))
        .flat_map(|node| {
            sig_tokens(&node)
                .filter(|token| tkind(token) == T::Variable)
                .map(|token| token.text().to_string())
                .collect::<Vec<_>>()
        })
        .collect();
    let mut current = closure.clone();
    while current != *enclosing {
        let parent = current.parent().ok_or("Arrow capture scope was detached")?;
        match kind(&parent) {
            Some(N::Block | N::AltBlock) => {
                for sibling in parent.children().take_while(|node| *node != current) {
                    if kind(&sibling) != Some(N::ExprStmt) {
                        continue;
                    }
                    let Some(assignment) = sibling
                        .children()
                        .next()
                        .filter(|node| kind(node) == Some(N::AssignExpr))
                    else {
                        continue;
                    };
                    // A simple '=' initializes its target only once its entire
                    // statement completed. Compound/destructuring targets do not.
                    if assignment
                        .children_with_tokens()
                        .filter_map(|item| item.into_token())
                        .any(|token| tkind(&token) == T::Eq)
                    {
                        if let Some(target) = assignment
                            .children()
                            .next()
                            .filter(|node| kind(node) == Some(N::Variable))
                        {
                            if let Some(variable) =
                                sig_tokens(&target).find(|token| tkind(token) == T::Variable)
                            {
                                bound.insert(variable.text().to_string());
                            }
                        }
                    }
                }
            }
            Some(N::ForeachStmt) => {
                // Bindings exist only in the loop body, never while evaluating
                // its iterable or target expressions, nor after an empty loop.
                let body = parent.children().last();
                if body.as_ref() == Some(&current) {
                    let as_at = parent
                        .children_with_tokens()
                        .filter_map(|item| item.into_token())
                        .find(|token| tkind(token) == T::As)
                        .map(|token| token.text_range().end());
                    for target in parent.children().filter(|node| {
                        kind(node) == Some(N::Variable)
                            && as_at.is_some_and(|at| node.text_range().start() >= at)
                    }) {
                        if let Some(variable) =
                            sig_tokens(&target).find(|token| tkind(token) == T::Variable)
                        {
                            bound.insert(variable.text().to_string());
                        }
                    }
                }
            }
            Some(N::CatchClause) => {
                if parent
                    .children()
                    .find(|node| kind(node) == Some(N::Block))
                    .as_ref()
                    == Some(&current)
                {
                    if let Some(variable) = parent
                        .children_with_tokens()
                        .filter_map(|item| item.into_token())
                        .find(|token| tkind(token) == T::Variable)
                    {
                        bound.insert(variable.text().to_string());
                    }
                }
            }
            _ => {}
        }
        current = parent;
    }
    Ok(bound)
}

fn check_hierarchy(ws: &PhpWorkspace, fqn: &str, method_name: &str) -> Result<(), String> {
    let mut pending = vec![fqn.to_string()];
    let mut seen = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(name.to_ascii_lowercase()) {
            continue;
        }
        if seen.len() > 128 {
            return Err("Method conflict hierarchy exceeds the 128-type planning bound".into());
        }
        let class = ws
            .db
            .class(&name)
            .ok_or_else(|| format!("Cannot resolve {name} for helper-name conflict checking"))?;
        if class
            .methods
            .iter()
            .any(|method| method.name.eq_ignore_ascii_case(method_name))
            || class.trait_aliases.iter().any(|alias| {
                alias
                    .alias
                    .as_ref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(method_name))
            })
        {
            return Err(format!(
                "Method {method_name} conflicts with a declared/inherited/trait member of {name}"
            ));
        }
        pending.extend(class.parent.iter().cloned());
        pending.extend(class.interfaces.iter().cloned());
        pending.extend(class.traits.iter().cloned());
    }
    Ok(())
}

fn superglobal(name: &str) -> bool {
    matches!(
        name,
        "$GLOBALS"
            | "$_SERVER"
            | "$_GET"
            | "$_POST"
            | "$_FILES"
            | "$_COOKIE"
            | "$_SESSION"
            | "$_REQUEST"
            | "$_ENV"
    )
}

#[cfg(test)]
#[path = "other_closure_tests.rs"]
mod tests;
