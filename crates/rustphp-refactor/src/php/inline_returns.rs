//! Statement-context expansion of complete PHP bodies. A scoped callable keeps
//! local variables, parameter/default/return checks and class visibility intact;
//! ordinary returns lower to one structured exit. Exception regions and dynamic
//! local introspection retain native returns inside that isolated callable.
use super::{child_token, is_scope, kind, receiver_text, sig_tokens, tkind, trimmed_range};
use rustphp_core::TextRange;
use rustphp_semantic::php::names::NameContext;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use std::collections::HashSet;

fn fresh(used: &mut HashSet<String>, role: &str) -> String {
    for sequence in 1usize.. {
        let name = format!("__rustphp_inline_{role}_{sequence}");
        if used.insert(name.clone()) {
            return format!("${name}");
        }
    }
    unreachable!()
}
fn string(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}
fn strict(root: &PhpSyntaxNode) -> bool {
    root.children()
        .filter(|node| kind(node) == Some(N::DeclareStmt))
        .any(|node| {
            sig_tokens(&node)
                .collect::<Vec<_>>()
                .windows(3)
                .any(|tokens| {
                    tokens[0].text() == "strict_types"
                        && tokens[1].text() == "="
                        && tokens[2].text() == "1"
                })
        })
}
fn own(node: &PhpSyntaxNode, block: &PhpSyntaxNode) -> bool {
    !node
        .ancestors()
        .skip(1)
        .take_while(|ancestor| ancestor != block)
        .any(|ancestor| is_scope(&ancestor) || kind(&ancestor) == Some(N::ArrowFunction))
}
fn body_text(text: &str, block: &PhpSyntaxNode) -> Result<(TextRange, String), String> {
    let open = child_token(block, T::LBrace).ok_or("Missing function body opening brace")?;
    let close = child_token(block, T::RBrace).ok_or("Missing function body closing brace")?;
    let range = TextRange::new(open.text_range().end(), close.text_range().start());
    Ok((range, text[range].to_string()))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn expand(
    decl_text: &str,
    decl_root: &PhpSyntaxNode,
    decl: &PhpSyntaxNode,
    block: &PhpSyntaxNode,
    site_text: &str,
    call: &PhpSyntaxNode,
    declaring_class: Option<&str>,
    used: &mut HashSet<String>,
    allow_expression: bool,
) -> Result<(TextRange, String), String> {
    let site_root = call
        .ancestors()
        .last()
        .ok_or("Missing caller syntax tree")?;
    let a = NameContext::at(decl_root, decl.text_range().start());
    let b = NameContext::at(&site_root, call.text_range().start());
    if a.namespace != b.namespace
        || a.classes != b.classes
        || a.functions != b.functions
        || a.constants != b.constants
    {
        return Err("The caller has a different namespace or import context; qualify those names before inlining this body".into());
    }
    if strict(decl_root) != strict(&site_root) {
        return Err(
            "Different strict_types modes would change the copied parameter/return checks".into(),
        );
    }
    if sig_tokens(decl)
        .take_while(|token| tkind(token) != T::LParen)
        .any(|token| {
            matches!(
                tkind(&token),
                T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
            )
        })
    {
        return Err("Functions returning references cannot be inlined as values".into());
    }
    if decl
        .children()
        .any(|node| kind(&node) == Some(N::AttributeGroup))
    {
        return Err("Function/method attributes require their original declaration".into());
    }
    if block
        .descendants()
        .any(|node| kind(&node) == Some(N::StaticVarStmt) && own(&node, block))
    {
        return Err("Static local variables must keep their original function lifetime".into());
    }
    if sig_tokens(block).any(|token| tkind(&token).is_magic_constant()) {
        return Err("Magic constants depend on the original function/file context".into());
    }
    if sig_tokens(block)
        .collect::<Vec<_>>()
        .windows(2)
        .any(|tokens| {
            tokens[0].text().eq_ignore_ascii_case("static") && matches!(tokens[1].text(), "::")
        })
    {
        return Err(
            "Late static binding cannot be transferred to an anonymous callable safely".into(),
        );
    }
    let parent = call.parent().ok_or("The call has no statement context")?;
    let context = match kind(&parent) {
        Some(N::ExprStmt) => Some((parent.clone(), None)),
        Some(N::ReturnStmt) => Some((parent.clone(), Some("return".to_string()))),
        Some(N::AssignExpr) if parent.children().last().as_ref() == Some(call) => {
            let target = parent.first_child().ok_or("Missing assignment target")?;
            if kind(&target) == Some(N::Variable)
                && sig_tokens(&parent).any(|token| token.text() == "=")
            {
                parent
                    .parent()
                    .filter(|node| kind(node) == Some(N::ExprStmt))
                    .map(|statement| {
                        (
                            statement,
                            Some(site_text[trimmed_range(&target)].to_string()),
                        )
                    })
            } else {
                None
            }
        }
        _ => None,
    };
    let expression_context = context.is_none();
    let (statement, consumer) = match context {
        Some(context) => context,
        None if allow_expression => (call.clone(), None),
        None => return Err(
            "This body needs a standalone call, a plain assignment, or a direct return statement"
                .into(),
        ),
    };
    let parameter_node = decl
        .children()
        .find(|node| kind(node) == Some(N::ParamList))
        .ok_or("Missing parameter list")?;
    if sig_tokens(&parameter_node).any(|token| tkind(&token).is_magic_constant()) {
        return Err(
            "Magic constants in parameter defaults need their original declaration context".into(),
        );
    }
    let parameters = decl_text[trimmed_range(&parameter_node)].to_string();
    let return_node = decl
        .children()
        .find(|node| kind(node) == Some(N::ReturnType));
    let return_type = return_node
        .as_ref()
        .map(|node| decl_text[trimmed_range(node)].trim().to_string())
        .unwrap_or_default();
    let result_type = return_type.trim_start_matches(':').trim();
    if result_type
        .split(|character: char| !character.is_alphanumeric() && character != '_')
        .any(|word| word.eq_ignore_ascii_case("static"))
    {
        return Err("Late static return types must keep their original called-class scope".into());
    }

    let static_method = decl
        .children_with_tokens()
        .filter_map(|element| element.into_token())
        .any(|token| tkind(&token) == T::Static)
        || sig_tokens(decl)
            .take_while(|token| tkind(token) != T::Function)
            .any(|token| tkind(&token) == T::Static);
    if declaring_class.is_some()
        && !super::in_class(call, declaring_class.unwrap())
        && sig_tokens(decl)
            .take_while(|token| tkind(token) != T::Function)
            .any(|token| matches!(tkind(&token), T::Private | T::Protected))
    {
        return Err("A non-public method must be inlined inside its declaring class".into());
    }
    let static_class = if kind(call) == Some(N::StaticCall) {
        let class = call.first_child().ok_or("Missing static call class")?;
        let tokens: Vec<_> = sig_tokens(&class).collect();
        if tokens.len() != 1 || tkind(&tokens[0]) == T::Variable {
            return Err("A dynamic static-call class needs its original call resolution".into());
        }
        let name = tokens[0].text();
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "self" | "parent" | "static"
        ) {
            None
        } else {
            Some(b.resolve_class_name(name))
        }
    } else {
        None
    };
    if kind(call) == Some(N::MethodCall) {
        let mut receiver = call.first_child();
        while let Some(node) = receiver {
            if matches!(
                kind(&node),
                Some(N::NullsafeMethodCall | N::NullsafePropertyFetch)
            ) {
                return Err("An ordinary method call after an earlier nullsafe receiver chain must keep its original short-circuit boundary".into());
            }
            receiver = node.first_child();
        }
    }
    let receiver = receiver_text(site_text, call);
    if declaring_class.is_some() && !static_method && receiver.is_none() {
        return Err("An instance method needs an explicit object receiver".into());
    }
    if declaring_class.is_some() && !super::in_class(call, declaring_class.unwrap()) {
        let signature = format!("{parameters} {return_type}");
        if signature
            .split(|character: char| !character.is_alphanumeric() && character != '_')
            .any(|word| {
                matches!(
                    word.to_ascii_lowercase().as_str(),
                    "self" | "parent" | "static"
                )
            })
        {
            return Err(
                "Class-relative signature types must remain in their declaring class".into(),
            );
        }
    }
    for token in sig_tokens(&site_root).chain(sig_tokens(decl_root)) {
        if tkind(&token) == T::Variable {
            used.insert(token.text().trim_start_matches('$').into());
        }
    }
    if expression_context {
        return expression_invocation(
            decl_text,
            block,
            site_text,
            call,
            declaring_class,
            static_method,
            static_class.as_deref(),
            receiver.as_deref(),
            &parameters,
            &return_type,
            used,
        );
    }
    let result = fresh(used, "result");
    let function = fresh(used, "callable");
    let object = receiver.as_ref().map(|_| fresh(used, "receiver"));
    let mut cleanup = vec![result.clone(), function.clone()];
    if let Some(object) = &object {
        cleanup.push(object.clone());
    }
    let mut staged = Vec::new();
    let mut arguments = Vec::new();
    if let Some(list) = call.children().find(|node| kind(node) == Some(N::ArgList)) {
        for argument in list.children().filter(|node| kind(node) == Some(N::Arg)) {
            if sig_tokens(&argument).any(|token| tkind(&token) == T::Ellipsis) {
                return Err(
                    "Unpacked or first-class-callable arguments need their original call".into(),
                );
            }
            let value = argument
                .children()
                .find(super::super::syntax::is_expr)
                .ok_or("Missing call argument")?;
            let temp = fresh(used, "argument");
            staged.push(format!(
                "{temp} = ({});",
                site_text[trimmed_range(&value)].to_string()
            ));
            let named = argument
                .children()
                .find(|node| kind(node) == Some(N::Identifier))
                .filter(|_| child_token(&argument, T::Colon).is_some());
            arguments.push(named.map_or(temp.clone(), |name| {
                format!("{}: {temp}", name.text().to_string().trim())
            }));
            cleanup.push(temp);
        }
    }
    let (body_range, mut body) = body_text(decl_text, block)?;
    let inner_result = fresh(used, "return");
    for node in block.descendants().filter(|node| {
        own(node, block) && matches!(kind(node), Some(N::BreakStmt | N::ContinueStmt))
    }) {
        let loops = node
            .ancestors()
            .skip(1)
            .take_while(|ancestor| ancestor != block)
            .filter(|ancestor| {
                matches!(
                    kind(ancestor),
                    Some(
                        N::ForStmt | N::ForeachStmt | N::WhileStmt | N::DoWhileStmt | N::SwitchStmt
                    )
                )
            })
            .count();
        let level = sig_tokens(&node)
            .nth(1)
            .filter(|token| token.text() != ";")
            .map(|token| token.text().parse::<usize>())
            .transpose()
            .map_err(|_| "Non-literal loop exits cannot be transferred safely")?
            .unwrap_or(1);
        if level == 0 || level > loops {
            return Err("A loop exit would target outside the copied function body".into());
        }
    }
    let own_returns: Vec<_> = block
        .descendants()
        .filter(|node| kind(node) == Some(N::ReturnStmt) && own(node, block))
        .collect();
    let native_returns = block.descendants().any(|node| {
        own(&node, block)
            && (kind(&node) == Some(N::VariableVariable)
                || kind(&node) == Some(N::TryStmt)
                || kind(&node) == Some(N::GotoStmt)
                || kind(&node) == Some(N::LabelStmt))
    }) || own_returns.iter().any(|node| {
        node.ancestors()
            .take_while(|ancestor| ancestor != block)
            .any(|ancestor| kind(&ancestor) == Some(N::FinallyClause))
    }) || sig_tokens(block).any(|token| {
        matches!(
            token.text().to_ascii_lowercase().as_str(),
            "get_defined_vars" | "extract" | "compact" | "eval"
        )
    }) || result_type.eq_ignore_ascii_case("never");
    if !native_returns {
        let mut edits = Vec::new();
        for node in own_returns {
            let depth = node
                .ancestors()
                .skip(1)
                .take_while(|ancestor| ancestor != block)
                .filter(|ancestor| {
                    matches!(
                        kind(ancestor),
                        Some(
                            N::ForStmt
                                | N::ForeachStmt
                                | N::WhileStmt
                                | N::DoWhileStmt
                                | N::SwitchStmt
                        )
                    )
                })
                .count()
                + 1;
            let value = node
                .children()
                .find(super::super::syntax::is_expr)
                .map(|expression| decl_text[trimmed_range(&expression)].to_string())
                .unwrap_or_else(|| "null".into());
            edits.push((
                trimmed_range(&node),
                format!("{{ {inner_result} = ({value}); break {depth}; }}"),
            ));
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start()));
        for (range, replacement) in edits {
            let start = usize::from(range.start() - body_range.start());
            let end = usize::from(range.end() - body_range.start());
            body.replace_range(start..end, &replacement);
        }
        let last = if result_type.eq_ignore_ascii_case("void") {
            "return;".into()
        } else {
            format!("return {inner_result};")
        };
        body = format!("{inner_result} = null;\ndo {{{body}\n}} while (false);\n{last}");
    }
    let anonymous = format!(
        "{}function{parameters}{return_type} {{{body}\n}}",
        if declaring_class.is_none() || static_method {
            "static "
        } else {
            ""
        }
    );
    let callable = match declaring_class {
        Some(class) => format!(
            "\\Closure::bind({anonymous}, {}, {})",
            if static_method {
                "null"
            } else {
                object.as_deref().unwrap()
            },
            string(class)
        ),
        None => anonymous,
    };
    let mut execution = Vec::new();
    if let Some(class) = declaring_class {
        if receiver.is_none() {
            execution.push(format!("if (!\\class_exists({})) {{ throw new \\Error('The inlined declaring class is unavailable'); }}", string(static_class.as_deref().unwrap_or(class))));
        } else if !static_method {
            execution.push(format!("if (!\\is_object({})) {{ throw new \\Error('The inlined method receiver is not an object'); }}", object.as_deref().unwrap()));
        }
    }
    execution.push(format!("{function} = {callable};"));
    execution.extend(staged);
    execution.push(format!("{result} = {function}({});", arguments.join(", ")));
    let mut lines = vec![format!("{result} = null;")];
    if let (Some(receiver), Some(object)) = (&receiver, &object) {
        lines.push(format!("{object} = ({receiver});"));
    }
    if kind(call) == Some(N::NullsafeMethodCall) {
        lines.push(format!(
            "if ({} !== null) {{\n{}\n}}",
            object.as_ref().unwrap(),
            execution.join("\n")
        ));
    } else {
        lines.extend(execution);
    }
    // Drop the callable/receiver/argument staging references before the caller
    // consumes the result, including object arguments that were temporaries.
    lines.push(format!(
        "unset({});",
        cleanup
            .iter()
            .filter(|name| *name != &result)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    ));
    if let Some(consumer) = consumer {
        lines.push(if consumer == "return" {
            format!("return {result};")
        } else {
            format!("{consumer} = {result};")
        });
    }
    let content = format!(
        "try {{\n{}\n}} finally {{\nunset({});\n}}",
        lines.join("\n"),
        cleanup.join(", ")
    );
    let indent = super::indent_at(site_text, usize::from(trimmed_range(&statement).start()));
    let newline = if site_text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let content = content
        .replace("\r\n", "\n")
        .replace('\n', &format!("{newline}{indent}"));
    Ok((trimmed_range(&statement), content))
}

/// Value expressions keep raw arguments outside the receiver-binding factory.
/// PHP itself evaluates each argument once, in the caller's original lexical
/// context, then enforces the copied parameter and return signature.
#[allow(clippy::too_many_arguments)]
fn expression_invocation(
    decl_text: &str,
    block: &PhpSyntaxNode,
    site_text: &str,
    call: &PhpSyntaxNode,
    class: Option<&str>,
    static_method: bool,
    static_class: Option<&str>,
    receiver: Option<&str>,
    parameters: &str,
    return_type: &str,
    used: &mut HashSet<String>,
) -> Result<(TextRange, String), String> {
    let list = call
        .children()
        .find(|node| kind(node) == Some(N::ArgList))
        .ok_or("Missing argument list")?;
    if sig_tokens(&list).any(|token| tkind(&token) == T::Ellipsis) {
        return Err("Unpacked or first-class-callable arguments need their original call".into());
    }
    let arguments = &site_text[trimmed_range(&list)];
    let (_, body) = body_text(decl_text, block)?;
    let anonymous = format!(
        "{}function{parameters}{return_type} {{{body}}}",
        if class.is_none() || static_method {
            "static "
        } else {
            ""
        }
    );
    let value = match class {
        None => format!("({anonymous}){arguments}"),
        Some(class) => {
            let object = fresh(used, "receiver");
            let nullable = kind(call) == Some(N::NullsafeMethodCall);
            let binding = format!(
                "\\Closure::bind({anonymous}, {}, {})",
                if static_method { "null" } else { &object },
                string(class)
            );
            let (factory_parameter, actual_receiver, checks) = match receiver {
                Some(receiver) => {
                    let mut checks = if nullable { format!("if ({object} === null) {{ return null; }} ") } else { String::new() };
                    checks.push_str(&format!("if (!\\is_object({object})) {{ throw new \\Error('The inlined method receiver is not an object'); }} "));
                    (object.clone(), receiver.to_string(), checks)
                }
                None => (String::new(), String::new(), format!("if (!\\class_exists({})) {{ throw new \\Error('The inlined declaring class is unavailable'); }} ", string(static_class.unwrap_or(class)))),
            };
            let factory = format!("(static function({factory_parameter}) {{ {checks}return {binding}; }})({actual_receiver})");
            if nullable {
                format!("({factory})?->__invoke{arguments}")
            } else {
                format!("({factory}){arguments}")
            }
        }
    };
    Ok((trimmed_range(call), format!("({value})")))
}
