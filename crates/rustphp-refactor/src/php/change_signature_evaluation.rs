//! Expression-safe source-order argument staging, with no caller variables or
//! captures. The normal path leaves the native receiver/callee/nullsafe chain
//! intact. PHP 5.6-compatible callback syntax avoids an implicit PHP7+ floor.
//! All existing expressions evaluate once in source order; added call-values
//! evaluate afterward in new-parameter order, in the original caller frame.
//! Reference-array cells forward writable arguments; the native call preserves
//! reference returns and strict_types. Removed non-scalar temporaries require a
//! whole-call envelope to keep them alive through the target invocation; only
//! unconditional non-reference-returning functions currently prove that form.
//! Receiver/constructor removals with unproven object lifetime are warned and
//! left untouched. Dynamic spreads remain under the existing explicit guards.
use super::*;
use rustphp_core::TextRange;
use rustphp_syntax::php::ast::{self, PhpAstNode};
use std::collections::BTreeSet;

fn numeric_literal(node: &PhpSyntaxNode, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    match kind(node) {
        Some(N::Literal) => {
            sig_tokens(node).all(|token| matches!(tkind(&token), T::LNumber | T::DNumber))
        }
        Some(N::ParenExpr) => node
            .children()
            .all(|node| numeric_literal(&node, depth + 1)),
        Some(N::PrefixExpr) => {
            sig_tokens(node)
                .next()
                .is_some_and(|token| matches!(tkind(&token), T::Plus | T::Minus))
                && node
                    .children()
                    .all(|node| numeric_literal(&node, depth + 1))
        }
        _ => false,
    }
}

pub(super) fn pack_evaluation_proven(list: &PhpSyntaxNode) -> bool {
    list.children()
        .filter_map(ast::Arg::cast)
        .filter(ast::Arg::is_spread)
        .all(|arg| {
            arg.syntax()
                .descendants()
                .filter(|node| kind(node) == Some(N::PrefixExpr))
                .all(|node| numeric_literal(&node, 0))
        })
}

fn pure_node(node: &PhpSyntaxNode) -> bool {
    pure_at(node, 0)
}
fn pure_at(node: &PhpSyntaxNode, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    match kind(node) {
        Some(N::Literal) => sig_tokens(node).all(|token| {
            matches!(
                tkind(&token),
                T::LNumber | T::DNumber | T::ConstantEncapsedString
            )
        }),
        // A plain variable read has no effect of its own: it can be rendered
        // in place without evaluation-order staging.
        Some(N::Variable) => {
            let mut tokens = sig_tokens(node);
            tokens
                .next()
                .is_some_and(|token| tkind(&token) == T::Variable)
                && tokens.next().is_none()
        }
        Some(N::ConstFetch) => matches!(
            node.text().to_string().trim().to_ascii_lowercase().as_str(),
            "true" | "false" | "null"
        ),
        Some(N::ArrayExpr) => ast::ArrayExpr::cast(node.clone()).is_some_and(|array| {
            array.items().all(|item| {
                !item.by_ref()
                    && !item.is_spread()
                    && item
                        .key()
                        .is_none_or(|key| pure_at(key.syntax(), depth + 1))
                    && item
                        .value()
                        .is_some_and(|value| pure_at(value.syntax(), depth + 1))
            })
        }),
        Some(N::ParenExpr) => node.children().all(|child| pure_at(&child, depth + 1)),
        Some(N::PrefixExpr) => numeric_literal(node, 0),
        _ => false,
    }
}
fn expression(text: &str) -> Option<PhpSyntaxNode> {
    let source = format!("<?php __rustphp_value({text});");
    let parsed = rustphp_syntax::php::parse(&source);
    if !parsed.ok() {
        return None;
    }
    let list = parsed
        .syntax_node()
        .descendants()
        .find(|node| kind(node) == Some(N::ArgList))?;
    let args: Vec<_> = list.children().filter_map(ast::Arg::cast).collect();
    if args.len() != 1 || args[0].is_spread() || args[0].name().is_some() {
        return None;
    }
    args[0].value().map(|value| value.syntax().clone())
}
fn pure(text: &str) -> bool {
    expression(text).is_some_and(|node| pure_node(&node))
}
fn writable(text: &str, originally_reference: bool) -> bool {
    let Some(node) = expression(text) else {
        return false;
    };
    match kind(&node) {
        Some(N::Variable) => {
            sig_tokens(&node).all(|token| token.text() != "$this" && token.text() != "$GLOBALS")
        }
        Some(N::ArrayDimFetch | N::PropertyFetch | N::StaticPropertyFetch) => {
            node.first_child().is_some_and(|base| {
                matches!(
                    kind(&base),
                    Some(
                        N::Variable
                            | N::Name
                            | N::ArrayDimFetch
                            | N::PropertyFetch
                            | N::StaticPropertyFetch
                    )
                )
            })
        }
        Some(N::FuncCall | N::MethodCall | N::StaticCall) => originally_reference,
        Some(N::ParenExpr) => node
            .first_child()
            .is_some_and(|inner| writable(&inner.text().to_string(), originally_reference)),
        _ => false,
    }
}

pub(super) fn render_existing(
    edits: &EditSet,
    path: &Path,
    text: &str,
    node: &PhpSyntaxNode,
) -> Result<String, String> {
    let range = trimmed_range(node);
    let mut inner = edits
        .files
        .get(path)
        .into_iter()
        .flatten()
        .filter(|(edit, _)| range.contains_range(*edit))
        .cloned()
        .collect::<Vec<_>>();
    // Magic line numbers are lexical constants, not runtime reads. Preserve their
    // original physical line even when multiline arguments are rearranged.
    for token in sig_tokens(node).filter(|token| tkind(token) == T::Line) {
        if !inner
            .iter()
            .any(|(edit, _)| edit.contains_range(token.text_range()))
        {
            let line = text[..usize::from(token.text_range().start())]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1;
            inner.push((token.text_range(), line.to_string()));
        }
    }
    inner.sort_by_key(|(range, _)| range.start());
    if inner
        .windows(2)
        .any(|pair| pair[0].0.end() > pair[1].0.start())
    {
        return Err("Overlapping edits cannot be composed into an argument expression".into());
    }
    let mut source = text[range].to_string();
    for (edit, replacement) in inner.iter().rev() {
        let start = usize::from(edit.start() - range.start());
        let end = usize::from(edit.end() - range.start());
        source.replace_range(start..end, replacement);
    }
    Ok(source)
}
pub(super) fn add_composed(edits: &mut EditSet, path: &Path, range: TextRange, text: String) {
    if let Some(previous) = edits.files.get_mut(path) {
        previous.retain(|(edit, _)| !range.contains_range(*edit));
    }
    edits.add(path, range, text);
}

fn freeze_new_lines(value: &str, line: usize) -> String {
    let prefix = "<?php __rustphp_value(";
    let source = format!("{prefix}{value});");
    let parsed = rustphp_syntax::php::parse(&source);
    let mut result = value.to_string();
    let tokens: Vec<_> = sig_tokens(&parsed.syntax_node())
        .filter(|token| tkind(token) == T::Line)
        .collect();
    for token in tokens.iter().rev() {
        let start = usize::from(token.text_range().start()) - prefix.len();
        let end = usize::from(token.text_range().end()) - prefix.len();
        let actual = line + value[..start].bytes().filter(|byte| *byte == b'\n').count();
        result.replace_range(start..end, &actual.to_string());
    }
    result
}

fn scalar(ty: &rustphp_semantic::php::PhpType) -> bool {
    use rustphp_semantic::php::PhpType;
    match ty {
        PhpType::Int
        | PhpType::Float
        | PhpType::String
        | PhpType::Bool
        | PhpType::Null
        | PhpType::True
        | PhpType::False
        | PhpType::Never
        | PhpType::Void => true,
        PhpType::Union(types) => types.iter().all(scalar),
        _ => false,
    }
}

pub(super) struct Prepared {
    pub values: Vec<(Option<String>, String)>,
    pub params: Vec<ParamSpec>,
    formals: Vec<String>,
    evaluations: Vec<String>,
    references: BTreeSet<String>,
    head: String,
    hold_removed: bool,
}

// These are the original call's immutable components, kept explicit so no
// reconstructed offset can accidentally be queried against the source model.
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    ws: &PhpWorkspace,
    path: &Path,
    text: &str,
    call: &PhpSyntaxNode,
    list: &PhpSyntaxNode,
    current: &Signature,
    params: &[ParamSpec],
    values: &[(Option<String>, String)],
    edits: &EditSet,
) -> Result<Option<Prepared>, String> {
    if values.len()
        + params
            .iter()
            .filter(|param| param.old_index.is_none() && !param.call_value.is_empty())
            .count()
        > 256
    {
        return Err("Argument evaluation staging is limited to 256 values".into());
    }
    if values.iter().map(|(_, value)| value.len()).sum::<usize>()
        + params
            .iter()
            .map(|param| param.call_value.len())
            .sum::<usize>()
        > 128 * 1024
    {
        return Err("Argument evaluation staging exceeds 128 KiB of expression text".into());
    }
    let old_variadic = current
        .params
        .last()
        .filter(|param| param.variadic)
        .map(|_| current.params.len() - 1);
    let source_args: Vec<_> = list.children().filter_map(ast::Arg::cast).collect();
    let has_spreads = source_args.iter().any(ast::Arg::is_spread);
    let mut prepared = Prepared {
        values: Vec::new(),
        params: params.to_vec(),
        formals: Vec::new(),
        evaluations: Vec::new(),
        references: BTreeSet::new(),
        head: String::new(),
        hold_removed: false,
    };
    let mut position = 0;
    for (index, (name, value)) in values.iter().enumerate() {
        let old = if let Some(name) = name {
            current
                .params
                .iter()
                .position(|param| param.name == *name)
                .or(old_variadic)
        } else {
            let old = Some(position)
                .filter(|position| *position < current.params.len())
                .or(old_variadic);
            position += 1;
            old
        };
        let next = old.and_then(|old| params.iter().find(|param| param.old_index == Some(old)));
        let old_reference = old
            .and_then(|old| current.params.get(old))
            .is_some_and(|param| param.by_ref);
        let reference = next.map(|param| param.by_ref).unwrap_or(old_reference);
        if reference && !writable(value, old_reference) {
            return Err("A reference argument has no proven writable binding".into());
        }
        if next.is_none()
            && !pure(value)
            && (has_spreads
                || !source_args
                    .get(index)
                    .and_then(|argument| argument.value())
                    .and_then(|value| {
                        rustphp_semantic::php::query::type_at(
                            ws.db,
                            path,
                            trimmed_range(value.syntax()).start(),
                        )
                    })
                    .as_ref()
                    .is_some_and(scalar))
        {
            prepared.hold_removed = true;
        }
        let variable = format!("$__rustphp_signature_arg{index}");
        prepared
            .formals
            .push(format!("{}{variable}", if reference { "&" } else { "" }));
        prepared
            .evaluations
            .push(format!("{}{value}", if reference { "&" } else { "" }));
        if reference {
            prepared.references.insert(variable.clone());
        }
        prepared.values.push((name.clone(), variable));
    }
    for (index, param) in prepared.params.iter_mut().enumerate() {
        if param.old_index.is_some() || param.call_value.is_empty() {
            continue;
        }
        if expression(&param.call_value).is_none() {
            return Err("A new parameter value must be one PHP expression".into());
        }
        if param.by_ref && !writable(&param.call_value, false) {
            return Err("A new reference parameter needs a writable caller expression".into());
        }
        let variable = format!("$__rustphp_signature_new{index}");
        prepared
            .formals
            .push(format!("{}{variable}", if param.by_ref { "&" } else { "" }));
        let line = text[..usize::from(call.text_range().start())]
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count()
            + 1;
        prepared.evaluations.push(format!(
            "{}{}",
            if param.by_ref { "&" } else { "" },
            freeze_new_lines(&param.call_value, line)
        ));
        if param.by_ref {
            prepared.references.insert(variable.clone());
        }
        param.call_value = variable;
    }
    if values.iter().all(|(_, value)| pure(value))
        && params
            .iter()
            .filter(|param| param.old_index.is_none())
            .all(|param| param.call_value.is_empty() || pure(&param.call_value))
        && params
            .iter()
            .all(|param| param.default.is_empty() || pure(&param.default))
    {
        return Ok(None);
    }
    if prepared.hold_removed {
        if kind(call) != Some(N::FuncCall) {
            return Err("Removed object/unknown-valued arguments need a callable lifetime envelope; this receiver form requires manual review".into());
        }
        let declarations = super::declarations(ws, &current.symbol);
        if declarations.is_empty()
            || declarations.iter().any(|(_, declaration)| {
                sig_tokens(declaration)
                    .take_while(|token| tkind(token) != T::LParen)
                    .any(|token| {
                        matches!(
                            tkind(&token),
                            T::AmpersandFollowedByVarOrVararg
                                | T::AmpersandNotFollowedByVarOrVararg
                        )
                    })
                    || declaration
                        .ancestors()
                        .skip(1)
                        .any(|ancestor| match kind(&ancestor) {
                            Some(N::SourceFile | N::NamespaceDecl) => false,
                            Some(N::Block) => !ancestor
                                .parent()
                                .is_some_and(|parent| kind(&parent) == Some(N::NamespaceDecl)),
                            _ => true,
                        })
            })
        {
            return Err("Reference-returning or conditional functions cannot use a removed-value lifetime envelope".into());
        }
        let callee = call.first_child().ok_or("The callable target is missing")?;
        prepared.head = render_existing(edits, path, text, &callee)?;
    }
    Ok(Some(prepared))
}

impl Prepared {
    pub fn finish(
        self,
        rendered: &str,
        call: &PhpSyntaxNode,
        list: &PhpSyntaxNode,
    ) -> Result<(TextRange, String), String> {
        let formals = self.formals.join(", ");
        let evaluations = self.evaluations.join(", ");
        let source = format!("<?php __rustphp_result({rendered});");
        let parsed = rustphp_syntax::php::parse(&source);
        if !parsed.ok() {
            return Err("Cannot render staged signature arguments".into());
        }
        let args = parsed
            .syntax_node()
            .descendants()
            .find(|node| kind(node) == Some(N::ArgList))
            .ok_or("Missing staged argument list")?;
        let mut items = Vec::new();
        for arg in args.children().filter_map(ast::Arg::cast) {
            let value = arg.value().ok_or("Missing staged argument")?;
            let value = source[trimmed_range(value.syntax())].to_string();
            if !self
                .formals
                .iter()
                .any(|formal| formal.trim_start_matches('&') == value)
                && !pure(&value)
            {
                return Err("A nonliteral inserted default needs lexical-context review".into());
            }
            let key = arg
                .name()
                .map(|name| format!("'{}' => ", name.name()))
                .unwrap_or_default();
            let reference = if self.references.contains(&value) {
                "&"
            } else {
                ""
            };
            items.push(format!("{key}{reference}{value}"));
        }
        if self.hold_removed {
            let replacement = format!("\\call_user_func_array(function({formals}) {{ return {}({rendered}); }}, [{evaluations}])", self.head);
            return Ok((trimmed_range(call), replacement));
        }
        let open = child_token(list, T::LParen).ok_or("Missing argument opener")?;
        let close = child_token(list, T::RParen).ok_or("Missing argument closer")?;
        let replacement = format!(
            "...\\call_user_func_array(function({formals}) {{ return [{}]; }}, [{evaluations}])",
            items.join(", ")
        );
        Ok((
            TextRange::new(open.text_range().end(), close.text_range().start()),
            replacement,
        ))
    }
}
