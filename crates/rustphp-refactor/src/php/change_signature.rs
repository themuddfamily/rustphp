//! Change Signature (Ctrl+F6) for PHP functions and methods: add, remove,
//! reorder and rename parameters, change their types and defaults and the
//! return type; overriding / overridden methods and every call site
//! (positional and named arguments) follow.

use std::collections::HashMap;
use std::path::Path;

use rustphp_core::TextSize;
use rustphp_semantic::php::MemberKind;
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{ast::PhpAstNode, PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::occurrences::{call_sites, occurrences, symbol_at, OccurrenceKind, Search, Symbol};
use super::syntax::{child_token, kind, scope_of, sig_tokens, tkind, trimmed_range};
use super::{is_identifier, EditSet, PhpRefactoring, PhpWorkspace};

#[path = "change_signature_args.rs"]
mod arguments;
#[path = "change_signature_evaluation.rs"]
mod evaluation;

/// One parameter of the new signature.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParamSpec {
    /// Index in the old signature (`None`: a new parameter).
    pub old_index: Option<usize>,
    /// Name without `$`.
    pub name: String,
    /// Type as written (`?int`, `Foo|null`; empty: none).
    pub ty: String,
    /// Default value as written (empty: none).
    pub default: String,
    /// Value passed at existing call sites for a new parameter (empty: the
    /// default is relied on).
    pub call_value: String,
    pub by_ref: bool,
    pub variadic: bool,
}

/// The current signature of the function or method at `offset`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub symbol: Symbol,
    pub name: String,
    pub params: Vec<ParamSpec>,
    /// Return type as written (empty: none).
    pub return_type: String,
}

fn declarations(ws: &PhpWorkspace, symbol: &Symbol) -> Vec<(std::path::PathBuf, PhpSyntaxNode)> {
    let mut out = Vec::new();
    for o in occurrences(ws, symbol, Search::default())
        .into_iter()
        .filter(|o| o.kind == OccurrenceKind::Declaration)
    {
        let Some(parse) = ws.db.parse(&o.path) else {
            continue;
        };
        let root = parse.syntax_node();
        if let Some(decl) = significant_token_at(&root, o.range.start()).and_then(|t| {
            t.parent_ancestors()
                .find(|a| matches!(kind(a), Some(N::FunctionDecl | N::MethodDecl)))
        }) {
            out.push((o.path.clone(), decl));
        }
    }
    out
}

fn read_params(text: &str, decl: &PhpSyntaxNode) -> Vec<ParamSpec> {
    let Some(list) = decl.children().find(|c| kind(c) == Some(N::ParamList)) else {
        return Vec::new();
    };
    list.children()
        .filter(|p| kind(p) == Some(N::Param))
        .enumerate()
        .map(|(i, p)| {
            let ty = p
                .children()
                .find(|c| {
                    matches!(
                        kind(c),
                        Some(N::NamedType | N::NullableType | N::UnionType | N::IntersectionType)
                    )
                })
                .map(|t| text[trimmed_range(&t)].to_string())
                .unwrap_or_default();
            let default = p
                .children()
                .find(super::syntax::is_expr)
                .map(|d| text[trimmed_range(&d)].to_string())
                .unwrap_or_default();
            let name = sig_tokens(&p)
                .find(|t| tkind(t) == T::Variable)
                .map(|t| t.text()[1..].to_string())
                .unwrap_or_default();
            ParamSpec {
                old_index: Some(i),
                name,
                ty,
                default,
                call_value: String::new(),
                by_ref: sig_tokens(&p).any(|t| {
                    matches!(
                        tkind(&t),
                        T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg
                    )
                }),
                variadic: sig_tokens(&p).any(|t| tkind(&t) == T::Ellipsis),
            }
        })
        .collect()
}

/// The signature of the function / method at `offset`.
pub fn signature_at(ws: &PhpWorkspace, path: &Path, offset: TextSize) -> Option<Signature> {
    let symbol = symbol_at(ws, path, offset, true)?;
    if !matches!(
        symbol,
        Symbol::Function { .. }
            | Symbol::Member {
                kind: MemberKind::Method,
                ..
            }
    ) {
        return None;
    }
    let (decl_path, decl) = declarations(ws, &symbol).into_iter().next()?;
    let text = ws.text(&decl_path)?;
    let return_type = decl
        .children()
        .find(|c| kind(c) == Some(N::ReturnType))
        .and_then(|r| r.children().next())
        .map(|t| text[trimmed_range(&t)].to_string())
        .unwrap_or_default();
    Some(Signature {
        name: symbol.name(),
        params: read_params(&text, &decl),
        return_type,
        symbol,
    })
}

fn render_param(p: &ParamSpec, promoted: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(m) = promoted {
        s.push_str(m);
        s.push(' ');
    }
    if !p.ty.is_empty() {
        s.push_str(&p.ty);
        s.push(' ');
    }
    if p.by_ref {
        s.push('&');
    }
    if p.variadic {
        s.push_str("...");
    }
    s.push('$');
    s.push_str(&p.name);
    if !p.default.is_empty() {
        s.push_str(" = ");
        s.push_str(&p.default);
    }
    s
}

/// Plans changing the signature to `params` / `return_type` (and the name,
/// when `new_name` differs).
pub fn change_signature(
    ws: &PhpWorkspace,
    path: &Path,
    offset: TextSize,
    new_name: &str,
    params: &[ParamSpec],
    return_type: &str,
) -> Result<PhpRefactoring, String> {
    let current =
        signature_at(ws, path, offset).ok_or("Place the caret on a function or method")?;
    for p in params {
        if !is_identifier(&p.name) {
            return Err(format!("'{}' is not a valid parameter name", p.name));
        }
        if p.old_index.is_none() && !p.variadic && p.default.is_empty() && p.call_value.is_empty() {
            return Err(format!(
                "New parameter ${} needs a default or a value for existing calls",
                p.name
            ));
        }
    }
    let mut origins = std::collections::HashSet::new();
    for (index, p) in params.iter().enumerate() {
        if let Some(origin) = p.old_index {
            if origin >= current.params.len() || !origins.insert(origin) {
                return Err("A parameter must refer to a unique original parameter".into());
            }
        }
        if p.variadic && (index + 1 != params.len() || !p.default.trim().is_empty()) {
            return Err("A variadic parameter must be last and cannot have a default".into());
        }
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(dup) = params.iter().find(|p| !seen.insert(p.name.clone())) {
        return Err(format!("Duplicate parameter ${}", dup.name));
    }
    let mut edits = EditSet::default();
    let mut warnings = Vec::new();
    // Declarations (the whole family for methods).
    for (decl_path, decl) in declarations(ws, &current.symbol) {
        let Some(text) = ws.text(&decl_path) else {
            continue;
        };
        if let Some((range, new_doc)) = rewrite_doc_params(&text, &decl, &current.params, params) {
            edits.add(&decl_path, range, new_doc);
        }
        let Some(list) = decl.children().find(|c| kind(c) == Some(N::ParamList)) else {
            continue;
        };
        let old: Vec<PhpSyntaxNode> = list
            .children()
            .filter(|p| kind(p) == Some(N::Param))
            .collect();
        let rendered: Vec<String> = params
            .iter()
            .map(|p| {
                let promoted = p.old_index.and_then(|i| old.get(i)).and_then(|o| {
                    o.children()
                        .find(|c| kind(c) == Some(N::ModifierList))
                        .map(|m| text[trimmed_range(&m)].to_string())
                });
                render_param(p, promoted.as_deref())
            })
            .collect();
        let open = child_token(&list, T::LParen).ok_or("Bad parameter list")?;
        let close = child_token(&list, T::RParen).ok_or("Bad parameter list")?;
        let multiline = text[list.text_range()].contains('\n');
        let inner = if multiline && !rendered.is_empty() {
            let indent = super::syntax::indent_at(&text, usize::from(trimmed_range(&decl).start()));
            let unit = super::syntax::indent_unit(&text);
            format!(
                "\n{indent}{unit}{}\n{indent}",
                rendered.join(&format!(",\n{indent}{unit}"))
            )
        } else {
            rendered.join(", ")
        };
        edits.add(
            &decl_path,
            rustphp_core::TextRange::new(open.text_range().end(), close.text_range().start()),
            inner,
        );
        // Return type.
        let old_return = decl.children().find(|c| kind(c) == Some(N::ReturnType));
        match (old_return, return_type.trim()) {
            (Some(r), "") => edits.add(
                &decl_path,
                rustphp_core::TextRange::new(close.text_range().end(), trimmed_range(&r).end()),
                "",
            ),
            (Some(r), new) if new != current.return_type => {
                if let Some(t) = r.children().next() {
                    edits.add(&decl_path, trimmed_range(&t), new.to_string());
                }
            }
            (None, new) if !new.is_empty() => {
                let at = close.text_range().end();
                edits.add(
                    &decl_path,
                    rustphp_core::TextRange::empty(at),
                    format!(": {new}"),
                );
            }
            _ => {}
        }
        // Renamed parameters inside the body.
        let scope = decl.clone();
        for p in params {
            let Some(i) = p.old_index else { continue };
            let Some(old_param) = current.params.get(i) else {
                continue;
            };
            if old_param.name == p.name {
                continue;
            }
            let dollar = format!("${}", old_param.name);
            for t in decl
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
            {
                if tkind(&t) == T::Variable
                    && t.text() == dollar
                    && t.parent()
                        .is_some_and(|q| kind(&q) == Some(N::Variable) && scope_of(&q) == scope)
                {
                    edits.add(&decl_path, t.text_range(), format!("${}", p.name));
                }
            }
        }
        // Removed parameters still used in the body.
        for (i, old_param) in current.params.iter().enumerate() {
            if params.iter().any(|p| p.old_index == Some(i)) {
                continue;
            }
            let dollar = format!("${}", old_param.name);
            if decl
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .any(|t| {
                    t.text() == dollar && t.parent().is_some_and(|q| kind(&q) == Some(N::Variable))
                })
            {
                warnings.push(format!(
                    "Removed parameter {dollar} is still used in {}",
                    decl_path.display()
                ));
            }
        }
    }
    // The name.
    if !new_name.is_empty() && new_name != current.name {
        let renamed = super::rename::rename_symbol(
            ws,
            &current.symbol,
            new_name,
            super::rename::RenameOptions {
                rename_file: false,
                ..Default::default()
            },
        )?;
        for op in renamed.ops {
            if let super::FileOp::Edit(p, list) = op {
                for (r, t) in list {
                    edits.add(&p, r, t);
                }
            }
        }
    }
    // Call sites.
    let mut sites = call_sites(ws, &current.symbol);
    sites.sort_by_key(|(path, call)| (path.clone(), call.text_range().len()));
    for (site_path, call) in sites {
        let Some(text) = ws.text(&site_path) else {
            continue;
        };
        let Some(list) = call.children().find(|c| kind(c) == Some(N::ArgList)) else {
            continue;
        };
        // A first-class callable keeps its placeholder; renaming the target
        // still follows the ordinary semantic occurrence edits above.
        if rustphp_syntax::php::ast::ArgList::cast(list.clone())
            .is_some_and(|args| args.is_first_class_callable())
        {
            continue;
        }
        let effective_list = evaluation::render_existing(&edits, &site_path, &text, &list)?;
        let fake = format!("<?php __rustphp_call{effective_list};");
        let parsed = rustphp_syntax::php::parse(&fake);
        let Some(effective_args) = parsed
            .syntax_node()
            .descendants()
            .find(|node| kind(node) == Some(N::ArgList))
        else {
            return Err("Cannot compose nested argument edits".into());
        };
        if !evaluation::pack_evaluation_proven(&effective_args) {
            warnings.push(format!(
                "{}: An unpacked unary expression may throw; the call was not updated",
                site_path.display()
            ));
            continue;
        }
        let values = match arguments::read(&effective_args, &fake) {
            Ok(values) => values,
            Err(reason) => {
                warnings.push(format!(
                    "{}: {reason}; the call was not updated",
                    site_path.display()
                ));
                continue;
            }
        };
        let direct = render_arguments(&current, params, &values)?;
        let open = child_token(&list, T::LParen);
        let close = child_token(&list, T::RParen);
        if let (Some(open), Some(close)) = (open, close) {
            let range =
                rustphp_core::TextRange::new(open.text_range().end(), close.text_range().start());
            let reference_change = params.iter().any(|param| {
                param
                    .old_index
                    .and_then(|index| current.params.get(index))
                    .is_some_and(|old| old.by_ref != param.by_ref)
            });
            if effective_list[1..effective_list.len() - 1].trim() == direct && !reference_change {
                continue;
            }
            let staged = evaluation::prepare(
                ws, &site_path, &text, &call, &list, &current, params, &values, &edits,
            );
            let (rewrite_range, rendered) = match staged {
                Ok(Some(prepared)) => {
                    let rendered = render_arguments(&current, &prepared.params, &prepared.values)?;
                    match prepared.finish(&rendered, &call, &list) {
                        Ok(result) => result,
                        Err(reason) => {
                            warnings.push(format!(
                                "{}: {reason}; the call was not updated",
                                site_path.display()
                            ));
                            continue;
                        }
                    }
                }
                Ok(None) => (range, direct),
                Err(reason) => {
                    warnings.push(format!(
                        "{}: {reason}; the call was not updated",
                        site_path.display()
                    ));
                    continue;
                }
            };
            evaluation::add_composed(&mut edits, &site_path, rewrite_range, rendered);
        }
    }

    let result = PhpRefactoring {
        title: format!("Change signature of {}()", current.name),
        ops: edits.into_ops()?,
        warnings,
    };
    for operation in &result.ops {
        if let super::FileOp::Edit(path, edits) = operation {
            let Some(original) = ws.text(path) else {
                continue;
            };
            let mut changed = original.to_string();
            for (range, replacement) in edits.iter().rev() {
                changed.replace_range(
                    usize::from(range.start())..usize::from(range.end()),
                    replacement,
                );
            }
            if !rustphp_syntax::php::parse(&changed).ok() {
                return Err(format!(
                    "Change Signature would produce invalid PHP in {}",
                    path.display()
                ));
            }
        }
    }
    Ok(result)
}

fn render_arguments(
    current: &Signature,
    params: &[ParamSpec],
    values: &[(Option<String>, String)],
) -> Result<String, String> {
    let mut positional: Vec<String> = Vec::new();
    let mut named: HashMap<String, String> = HashMap::new();
    for (name, value) in values {
        if let Some(name) = name {
            if named.insert(name.clone(), value.clone()).is_some() {
                return Err("A call contains duplicate named arguments".into());
            }
        } else if named.is_empty() {
            positional.push(value.clone());
        } else {
            return Err("A call has positional arguments after named arguments".into());
        }
    }
    // Variadic tail of the old signature.
    let old_variadic = current
        .params
        .last()
        .filter(|p| p.variadic)
        .map(|_| current.params.len() - 1);
    let mut out: Vec<String> = Vec::new();
    let mut pending_defaults = 0;
    let mut use_named = false;
    for p in params {
        let value = match p.old_index {
            Some(i) => {
                let old_name = &current.params[i].name;
                if Some(i) == old_variadic {
                    let rest: Vec<String> = positional.iter().skip(i).cloned().collect();
                    if rest.is_empty() {
                        None
                    } else {
                        Some(rest.join(", "))
                    }
                } else if let Some(v) = named.get(old_name) {
                    use_named = true;
                    Some(format!("{}: {v}", p.name))
                } else {
                    positional.get(i).cloned().map(|v| {
                        if use_named {
                            format!("{}: {v}", p.name)
                        } else {
                            v
                        }
                    })
                }
            }
            None => (!p.call_value.is_empty()).then(|| {
                if use_named {
                    format!("{}: {}", p.name, p.call_value)
                } else {
                    p.call_value.clone()
                }
            }),
        };
        match value {
            Some(v) => {
                if pending_defaults > 0 && !use_named {
                    // A skipped optional parameter before this one: pass its default.
                    let start = out.len();
                    let skipped: Vec<&ParamSpec> =
                        params.iter().skip(start).take(pending_defaults).collect();
                    for s in skipped {
                        out.push(if s.default.is_empty() {
                            "null".into()
                        } else {
                            s.default.clone()
                        });
                    }
                    pending_defaults = 0;
                }
                out.push(v);
            }
            None => pending_defaults += 1,
        }
    }
    if let Some(old_variadic) = old_variadic {
        if params
            .iter()
            .any(|p| p.old_index == Some(old_variadic) && p.variadic)
        {
            for (key, value) in values {
                let Some(key) = key else {
                    continue;
                };
                if current.params.iter().any(|p| p.name == *key) {
                    continue;
                }
                if params.iter().any(|p| p.name == *key) {
                    return Err(format!(
                        "Named variadic argument '{key}' would bind to a different parameter"
                    ));
                }
                out.push(format!("{key}: {value}"));
            }
        }
    }
    Ok(out.join(", "))
}

/// The `@param` lines of a declaration's PHPDoc rewritten for the new
/// parameter list (renamed, reordered, removed; new ones added).
fn rewrite_doc_params(
    text: &str,
    decl: &PhpSyntaxNode,
    old: &[ParamSpec],
    new: &[ParamSpec],
) -> Option<(rustphp_core::TextRange, String)> {
    let doc = rustphp_syntax::php::query::doc_comment(decl)?;
    let doc_text = doc.text();
    let base = usize::from(doc.text_range().start());
    let lines: Vec<(usize, &str)> = {
        let mut out = Vec::new();
        let mut offset = 0;
        for line in doc_text.split_inclusive('\n') {
            out.push((offset, line));
            offset += line.len();
        }
        out
    };
    let param_lines: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].1.contains("@param"))
        .collect();
    let (&first, &last) = (param_lines.first()?, param_lines.last()?);
    if param_lines.len() != last - first + 1 {
        return None; // interleaved text: left alone
    }
    let prefix: String = {
        let line = lines[first].1;
        let at = line.find("@param")?;
        line[..at].to_string()
    };
    let by_name = |name: &str| {
        param_lines.iter().find_map(|&i| {
            let line = lines[i].1.trim_end_matches(['\n', '\r']);
            let dollar = format!("${name}");
            line.split_whitespace()
                .any(|w| w == dollar || w == format!("...{dollar}") || w == format!("&{dollar}"))
                .then(|| line.to_string())
        })
    };
    let mut out = String::new();
    for p in new {
        let line = match p.old_index.and_then(|i| old.get(i)) {
            Some(o) => match by_name(&o.name) {
                Some(l) if o.name != p.name => {
                    l.replace(&format!("${}", o.name), &format!("${}", p.name))
                }
                Some(l) => l,
                None => format!(
                    "{prefix}@param {} ${}",
                    if p.ty.is_empty() { "mixed" } else { &p.ty },
                    p.name
                ),
            },
            None => format!(
                "{prefix}@param {} ${}",
                if p.ty.is_empty() { "mixed" } else { &p.ty },
                p.name
            ),
        };
        out.push_str(&line);
        out.push('\n');
    }
    let start = base + lines[first].0;
    let end = base + lines[last].0 + lines[last].1.len();
    let had_newline = lines[last].1.ends_with('\n');
    if !had_newline {
        out.pop();
    }
    if text[start..end] == out {
        return None;
    }
    Some((super::syntax::range(start, end), out))
}

#[cfg(test)]
#[path = "change_signature_args_tests.rs"]
mod argument_tests;

#[cfg(test)]
#[path = "change_signature_evaluation_tests.rs"]
mod evaluation_tests;
