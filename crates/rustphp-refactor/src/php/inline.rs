//! Inline Variable / Constant / Method (Function) for PHP.

use std::collections::HashMap;
use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::MemberKind;
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{
    parse, PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T,
};

use super::occurrences::{call_sites, occurrences, symbol_at, OccurrenceKind, Search, Symbol};
use super::syntax::{
    child_token, indent_at, is_scope, kind, needs_parens, scope_of, sig_tokens, statement_deletion,
    statement_of, tkind, trimmed_range,
};
use super::{EditSet, PhpRefactoring, PhpWorkspace};

/// Whether a substituted expression must be parenthesized at `usage`.
fn wrap(value_node: &PhpSyntaxNode, value: &str, usage: &PhpSyntaxNode) -> String {
    if super::syntax::needs_parens_at(value_node, usage) {
        format!("({value})")
    } else {
        value.to_string()
    }
}

/// Inline Variable: replaces the reads of a local variable assigned once
/// with its value and removes the assignment.
pub fn inline_variable(
    path: &Path,
    text: &str,
    offset: TextSize,
) -> Result<PhpRefactoring, String> {
    let parsed = parse(text);
    if !parsed.ok() {
        return Err("The file has syntax errors".into());
    }
    let root = parsed.syntax_node();
    let token = significant_token_at(&root, offset)
        .filter(|t| tkind(t) == T::Variable)
        .ok_or("Place the caret on a variable")?;
    let name = token.text().to_string();
    if name == "$this" {
        return Err("'$this' cannot be inlined".into());
    }
    let scope = scope_of(&token.parent().ok_or("No variable")?);
    let uses: Vec<PhpSyntaxToken> = scope
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| {
            tkind(t) == T::Variable && t.text() == name && super::syntax::is_variable_use(t)
        })
        .filter(|t| {
            t.parent()
                .is_some_and(|p| scope_of(&p) == scope || kind(&p) == Some(N::ClosureUse))
        })
        .collect();
    let mut assignment = None;
    let mut reads = Vec::new();
    for t in &uses {
        let var = t.parent().unwrap();
        if kind(&var) == Some(N::ClosureUse) {
            return Err(format!("{name} is captured by a closure"));
        }
        if kind(&var) != Some(N::Variable) {
            return Err(format!(
                "{name} is a parameter or bound by the statement; it cannot be inlined"
            ));
        }
        let parent = var.parent();
        let is_assign_target = parent.as_ref().is_some_and(|p| {
            kind(p) == Some(N::AssignExpr) && p.first_child().as_ref() == Some(&var)
        });
        if is_assign_target {
            let assign = parent.unwrap();
            let plain = assign
                .children_with_tokens()
                .filter_map(|e| e.into_token())
                .any(|t| tkind(&t) == T::Eq)
                && !assign
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .any(|t| {
                        matches!(
                            tkind(&t),
                            T::AmpersandFollowedByVarOrVararg
                                | T::AmpersandNotFollowedByVarOrVararg
                        )
                    });
            let statement = assign.parent().filter(|s| kind(s) == Some(N::ExprStmt));
            if assignment.is_some() || !plain || statement.is_none() {
                return Err(format!(
                    "{name} is assigned more than once (or not by a plain statement)"
                ));
            }
            assignment = Some((assign, statement.unwrap()));
            continue;
        }
        if parent.as_ref().is_some_and(|p| {
            matches!(kind(p), Some(N::PostfixExpr | N::PrefixExpr))
                && sig_tokens(p).any(|t| matches!(tkind(&t), T::Inc | T::Dec))
                || matches!(
                    kind(p),
                    Some(
                        N::ForeachStmt | N::GlobalStmt | N::UnsetStmt | N::ArrayItem | N::ListExpr
                    )
                )
                || kind(p) == Some(N::AssignExpr) && p.first_child().as_ref() == Some(&var)
        }) {
            return Err(format!("{name} is modified after its assignment"));
        }
        if var
            .ancestors()
            .any(|a| matches!(kind(&a), Some(N::InterpolatedString | N::Heredoc)))
        {
            return Err(format!("{name} is used inside a string"));
        }
        if var.parent().is_some_and(|p| {
            matches!(kind(&p), Some(N::ArrayDimFetch | N::PropertyFetch))
                && p.first_child().as_ref() == Some(&var)
        }) && var.parent().and_then(|p| p.parent()).is_some_and(|g| {
            kind(&g) == Some(N::AssignExpr) && g.first_child().as_ref() == var.parent().as_ref()
        }) {
            return Err(format!("{name} is modified through an element or property"));
        }
        reads.push(var);
    }
    let (assign, statement) =
        assignment.ok_or_else(|| format!("{name} has no assignment to inline"))?;
    let value = assign
        .children()
        .nth(1)
        .ok_or("The assignment has no value")?;
    let value_text = &text[trimmed_range(&value)];
    if reads
        .iter()
        .any(|r| r.text_range().start() < assign.text_range().start())
    {
        return Err(format!("{name} is read before it is assigned"));
    }
    let mut edits = EditSet::default();
    edits.add(path, statement_deletion(text, &statement), "");
    for read in &reads {
        edits.add(path, trimmed_range(read), wrap(&value, value_text, read));
    }
    Ok(PhpRefactoring {
        title: format!("Inline variable {name}"),
        ops: edits.into_ops()?,
        warnings: Vec::new(),
    })
}

/// Inline Constant: replaces the references of a global or class constant
/// with its value and removes the declaration.
pub fn inline_constant(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
) -> Result<PhpRefactoring, String> {
    let symbol = symbol_at(ws, path, offset, false).ok_or("Place the caret on a constant")?;
    let (decl_path, decl_class) = match &symbol {
        Symbol::Constant { fqn } => (ws.db.constant(fqn).map(|c| c.location.path.clone()), None),
        Symbol::Member {
            kind: MemberKind::Constant,
            declaring,
            ..
        } => (
            ws.db.class(declaring).map(|c| c.location.path.clone()),
            Some(declaring.clone()),
        ),
        _ => return Err("Place the caret on a constant".into()),
    };
    let decl_path = decl_path.ok_or("The constant's declaration was not found")?;
    if !ws.files.contains(&decl_path) {
        return Err("Library constants cannot be inlined".into());
    }
    let found = occurrences(ws, &symbol, Search::default());
    let decl = found
        .iter()
        .find(|o| o.kind == OccurrenceKind::Declaration)
        .ok_or("The declaration was not found")?;
    let decl_text = ws.text(&decl.path).ok_or("Cannot read the declaration")?;
    let decl_parse = ws
        .db
        .parse(&decl.path)
        .ok_or("Cannot parse the declaration")?;
    let decl_root = decl_parse.syntax_node();
    let name_token =
        significant_token_at(&decl_root, decl.range.start()).ok_or("No declaration")?;
    let item = name_token
        .parent_ancestors()
        .find(|a| kind(a) == Some(N::ConstItem))
        .ok_or("No constant item")?;
    let value = item
        .children()
        .find(super::syntax::is_expr)
        .ok_or("The constant has no value")?;
    let mut value_text = decl_text[trimmed_range(&value)].to_string();
    let mut edits = EditSet::default();
    // Remove the declaration (or just its item).
    let decl_node = item.parent().ok_or("No declaration")?;
    let items = decl_node
        .children()
        .filter(|c| kind(c) == Some(N::ConstItem))
        .count();
    if items == 1 {
        edits.add(&decl.path, statement_deletion(&decl_text, &decl_node), "");
    } else {
        let r = trimmed_range(&item);
        let after = &decl_text[usize::from(r.end())..];
        let comma = after.find(',').filter(|i| after[..*i].trim().is_empty());
        let end = comma.map_or(usize::from(r.end()), |i| {
            usize::from(r.end())
                + i
                + 1
                + (after[i + 1..].len() - after[i + 1..].trim_start().len())
        });
        edits.add(
            &decl.path,
            TextRange::new(r.start(), TextSize::from(end as u32)),
            "",
        );
    }
    for occurrence in found.iter().filter(|o| o.kind == OccurrenceKind::Reference) {
        let Some(parse) = ws.db.parse(&occurrence.path) else {
            continue;
        };
        let root = parse.syntax_node();
        let Some(token) = significant_token_at(&root, occurrence.range.start()) else {
            continue;
        };
        let fetch = token
            .parent_ancestors()
            .find(|a| matches!(kind(a), Some(N::ConstFetch | N::ClassConstFetch)))
            .ok_or("Unexpected constant reference")?;
        let mut v = value_text.clone();
        if let Some(class) = &decl_class {
            // `self::X` in the value means the declaring class elsewhere.
            let same_class = super::syntax::enclosing_class(&fetch)
                .and_then(|c| super::syntax::decl_name(&c))
                .is_some_and(|n| {
                    class
                        .rsplit('\\')
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(n.text()))
                });
            if !same_class {
                v = v
                    .replace("self::", &format!("\\{class}::"))
                    .replace("static::", &format!("\\{class}::"));
            }
        }
        edits.add(
            &occurrence.path,
            trimmed_range(&fetch),
            wrap(&value, &v, &fetch),
        );
    }
    value_text.clear();
    Ok(PhpRefactoring {
        title: format!("Inline constant {}", symbol.name()),
        ops: edits.into_ops()?,
        warnings: Vec::new(),
    })
}

/// The body of a function-like suitable for inlining.
enum Body {
    /// `return <expr>;`
    Expression(PhpSyntaxNode),
    /// Statements without `return` (only for calls used as statements).
    Statements(Vec<PhpSyntaxNode>),
}

/// Inline Method / Function: replaces calls with the body. Bodies made of a
/// single `return expr;` inline anywhere; bodies without `return` inline at
/// calls used as statements. `this_call_only` keeps the declaration.
pub fn inline_method(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    this_call_only: bool,
) -> Result<PhpRefactoring, String> {
    let symbol =
        symbol_at(ws, path, offset, false).ok_or("Place the caret on a function or method")?;
    let (decl_path, method_name) = match &symbol {
        Symbol::Function { fqn } => (ws.db.function(fqn).map(|f| f.location.path.clone()), None),
        Symbol::Member {
            kind: MemberKind::Method,
            declaring,
            name,
            ..
        } => (
            ws.db.class(declaring).map(|c| c.location.path.clone()),
            Some(name.clone()),
        ),
        _ => return Err("Place the caret on a function or method".into()),
    };
    let decl_path = decl_path.ok_or("The declaration was not found")?;
    if !ws.files.contains(&decl_path) {
        return Err("Library functions cannot be inlined".into());
    }
    let decl_text = ws.text(&decl_path).ok_or("Cannot read the declaration")?;
    let decl_root = ws.db.parse(&decl_path).ok_or("Cannot parse")?.syntax_node();
    let found = occurrences(ws, &symbol, Search::default());
    let decl_occ = found
        .iter()
        .find(|o| o.kind == OccurrenceKind::Declaration && o.path == decl_path)
        .ok_or("The declaration was not found")?;
    let decl = significant_token_at(&decl_root, decl_occ.range.start())
        .and_then(|t| {
            t.parent_ancestors()
                .find(|a| matches!(kind(a), Some(N::FunctionDecl | N::MethodDecl)))
        })
        .ok_or("The declaration was not found")?;
    if let Some(name) = &method_name {
        let overridden = match &symbol {
            Symbol::Member {
                declaring, kind, ..
            } => super::occurrences::member_family(ws, declaring, *kind, name).len() > 1,
            _ => false,
        };
        if overridden {
            return Err(
                "The method is overridden or overrides another; it cannot be inlined".into(),
            );
        }
    }
    let params: Vec<(String, Option<String>)> = decl
        .children()
        .find(|c| kind(c) == Some(N::ParamList))
        .map(|l| {
            l.children()
                .filter(|p| kind(p) == Some(N::Param))
                .map(|p| {
                    let name = sig_tokens(&p)
                        .find(|t| tkind(t) == T::Variable)
                        .map(|t| t.text()[1..].to_string())
                        .unwrap_or_default();
                    let default = p
                        .children()
                        .find(super::syntax::is_expr)
                        .map(|d| decl_text[trimmed_range(&d)].to_string());
                    (name, default)
                })
                .collect()
        })
        .unwrap_or_default();
    if decl
        .descendants()
        .filter(|d| kind(d) == Some(N::Param))
        .any(|p| {
            sig_tokens(&p).any(|t| {
                matches!(
                    tkind(&t),
                    T::Ellipsis
                        | T::AmpersandFollowedByVarOrVararg
                        | T::AmpersandNotFollowedByVarOrVararg
                )
            })
        })
    {
        return Err("Variadic or by-reference parameters cannot be inlined".into());
    }
    let block = decl
        .children()
        .find(|c| kind(c) == Some(N::Block))
        .ok_or("Abstract methods cannot be inlined")?;
    let stmts: Vec<PhpSyntaxNode> = block.children().collect();
    let returns = block
        .descendants()
        .filter(|d| {
            kind(d) == Some(N::ReturnStmt)
                && !d
                    .ancestors()
                    .take_while(|a| *a != block)
                    .any(|a| is_scope(&a) || kind(&a) == Some(N::ArrowFunction))
        })
        .count();
    let body = match stmts.as_slice() {
        [only] if kind(only) == Some(N::ReturnStmt) => {
            Body::Expression(only.children().find(super::syntax::is_expr).ok_or("'return;' without a value")?)
        }
        _ if returns == 0 => Body::Statements(stmts.clone()),
        _ => return Err("Only functions whose body is one 'return' expression, or has no 'return', can be inlined".into()),
    };
    // Parameters written in a statement body would change the caller's variables.
    if let Body::Statements(stmts) = &body {
        for s in stmts {
            for t in s.descendants_with_tokens().filter_map(|e| e.into_token()) {
                if tkind(&t) == T::Variable && params.iter().any(|(p, _)| t.text()[1..] == *p) {
                    let var = t.parent().unwrap();
                    if var.parent().is_some_and(|p| {
                        kind(&p) == Some(N::AssignExpr) && p.first_child().as_ref() == Some(&var)
                    }) {
                        return Err("A parameter is assigned in the body".into());
                    }
                }
            }
        }
    }
    let declaring_class = match &symbol {
        Symbol::Member { declaring, .. } => Some(declaring.clone()),
        _ => None,
    };
    let mut sites = call_sites(ws, &symbol);
    if this_call_only {
        sites.retain(|(p, call)| p == path && trimmed_range(call).contains(offset));
        if sites.is_empty() {
            return Err("Place the caret on a call to inline it".into());
        }
    }
    let mut edits = EditSet::default();
    let mut warnings = Vec::new();
    let mut inlined_all = true;
    for (site_path, call) in &sites {
        let Some(site_text) = ws.text(site_path) else {
            continue;
        };
        if site_path == &decl_path && decl.text_range().contains_range(call.text_range()) {
            warnings.push("A recursive call was not inlined".into());
            inlined_all = false;
            continue;
        }
        let args = call_arguments(&site_text, call);
        let mut subst: HashMap<String, String> = HashMap::new();
        for (i, (name, default)) in params.iter().enumerate() {
            let value = args
                .named
                .get(name)
                .cloned()
                .or_else(|| args.positional.get(i).cloned())
                .or_else(|| default.clone());
            match value {
                Some(v) => {
                    subst.insert(name.clone(), v);
                }
                None => return Err(format!("A call does not pass ${name}")),
            }
        }
        if let Some(receiver) = receiver_text(&site_text, call) {
            subst.insert("this".into(), receiver);
        }
        match &body {
            Body::Expression(expr) => {
                let mut replaced = substitute(&decl_text, expr, &subst);
                if let Some(class) = &declaring_class {
                    if !in_class(call, class) {
                        replaced = replaced
                            .replace("self::", &format!("\\{class}::"))
                            .replace("static::", &format!("\\{class}::"));
                    }
                }
                let node_for_wrap = expr.clone();
                edits.add(
                    site_path,
                    trimmed_range(call),
                    wrap(&node_for_wrap, &replaced, call),
                );
            }
            Body::Statements(stmts) => {
                let Some(statement) = call.parent().filter(|p| kind(p) == Some(N::ExprStmt)) else {
                    warnings.push(format!(
                        "A call in {} is used as a value and was not inlined",
                        site_path.display()
                    ));
                    inlined_all = false;
                    continue;
                };
                let indent = indent_at(&site_text, usize::from(trimmed_range(&statement).start()));
                let lines: Vec<String> = stmts
                    .iter()
                    .map(|s| {
                        let mut t = substitute(&decl_text, s, &subst);
                        if let Some(class) = &declaring_class {
                            if !in_class(call, class) {
                                t = t
                                    .replace("self::", &format!("\\{class}::"))
                                    .replace("static::", &format!("\\{class}::"));
                            }
                        }
                        t
                    })
                    .collect();
                let joined = lines
                    .iter()
                    .map(|l| {
                        super::extract::reindent(l, "", &indent)
                            .trim_start()
                            .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join(&format!("\n{indent}"));
                edits.add(site_path, trimmed_range(&statement), joined);
            }
        }
    }
    if !this_call_only && inlined_all {
        edits.add(&decl_path, statement_deletion(&decl_text, &decl), "");
    }
    let _ = statement_of;
    let _ = child_token;
    Ok(PhpRefactoring {
        title: format!(
            "Inline {} {}()",
            if method_name.is_some() {
                "method"
            } else {
                "function"
            },
            symbol.name()
        ),
        ops: edits.into_ops()?,
        warnings,
    })
}

/// Whether `node` is inside the declaration of class `fqn` (short-name match).
fn in_class(node: &PhpSyntaxNode, fqn: &str) -> bool {
    let short = fqn.rsplit('\\').next().unwrap_or(fqn);
    super::syntax::enclosing_class(node)
        .and_then(|c| super::syntax::decl_name(&c))
        .is_some_and(|n| n.text().eq_ignore_ascii_case(short))
}

struct CallArgs {
    positional: Vec<String>,
    named: HashMap<String, String>,
}

fn call_arguments(text: &str, call: &PhpSyntaxNode) -> CallArgs {
    let mut out = CallArgs {
        positional: Vec::new(),
        named: HashMap::new(),
    };
    let Some(list) = call.children().find(|c| kind(c) == Some(N::ArgList)) else {
        return out;
    };
    for arg in list.children().filter(|c| kind(c) == Some(N::Arg)) {
        let value = arg.children().find(super::syntax::is_expr);
        let Some(value) = value else { continue };
        let value_text = text[trimmed_range(&value)].to_string();
        let wrapped = if needs_parens(&value) {
            format!("({value_text})")
        } else {
            value_text
        };
        match arg.children().find(|c| kind(c) == Some(N::Identifier)) {
            Some(id) if child_token(&arg, T::Colon).is_some() => {
                out.named
                    .insert(id.text().to_string().trim().to_string(), wrapped);
            }
            _ => out.positional.push(wrapped),
        }
    }
    out
}

fn receiver_text(text: &str, call: &PhpSyntaxNode) -> Option<String> {
    match kind(call) {
        Some(N::MethodCall | N::NullsafeMethodCall) => {
            let receiver = call.first_child()?;
            let t = text[trimmed_range(&receiver)].to_string();
            Some(if needs_parens(&receiver) {
                format!("({t})")
            } else {
                t
            })
        }
        _ => None,
    }
}

/// The text of `node` with variables replaced (`$this` → receiver).
fn substitute(text: &str, node: &PhpSyntaxNode, subst: &HashMap<String, String>) -> String {
    let range = trimmed_range(node);
    let base = usize::from(range.start());
    let mut out = String::new();
    let mut last = base;
    for t in node
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        if tkind(&t) != T::Variable || !range.contains_range(t.text_range()) {
            continue;
        }
        let Some(v) = subst.get(&t.text()[1..]) else {
            continue;
        };
        let start = usize::from(t.text_range().start());
        out.push_str(&text[last..start]);
        out.push_str(v);
        last = usize::from(t.text_range().end());
    }
    out.push_str(&text[last..usize::from(range.end())]);
    out
}
