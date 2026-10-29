//! Confirmed callable literals for Rename. Runtime strings are fully qualified
//! names: unlike `SomeClass::class`, they never expand namespace/use aliases.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::model::Visibility;
use rustphp_semantic::php::names::{NameContext, NameRole};
use rustphp_semantic::php::{MemberKind, PhpType};
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

use super::super::occurrences::{Occurrence, OccurrenceKind, Symbol};
use super::super::syntax::{kind, sig_tokens, tkind};
use super::super::{is_identifier, PhpWorkspace};

#[derive(Default)]
pub(super) struct References {
    pub edits: Vec<Occurrence>,
    literals: BTreeMap<PathBuf, Vec<TextRange>>,
    classes: BTreeMap<String, usize>,
    functions: BTreeMap<String, usize>,
}

impl References {
    fn record(&mut self, path: &Path, range: TextRange) {
        self.literals.entry(path.into()).or_default().push(range);
    }
    pub(super) fn covers(&self, path: &Path, range: TextRange) -> bool {
        self.literals.get(path).is_some_and(|ranges| {
            let index = ranges.partition_point(|candidate| candidate.start() <= range.start());
            index > 0 && ranges[index - 1].contains_range(range)
        })
    }
}

pub(super) fn collect(ws: &PhpWorkspace, symbol: &Symbol) -> References {
    let mut result = References::default();
    if !matches!(
        symbol,
        Symbol::Class { .. }
            | Symbol::Function { .. }
            | Symbol::Member {
                kind: MemberKind::Method,
                ..
            }
    ) {
        return result;
    }
    // Build ambiguity evidence once, rather than re-scanning the project for every call.
    for path in ws.files {
        if let Some(model) = ws.db.file_model(path) {
            for class in &model.classes {
                *result
                    .classes
                    .entry(class.fqn.to_ascii_lowercase())
                    .or_default() += 1;
            }
            for function in &model.functions {
                *result
                    .functions
                    .entry(function.fqn.to_ascii_lowercase())
                    .or_default() += 1;
            }
        }
    }
    for path in ws.files {
        let Some(parse) = ws.db.parse(path) else {
            continue;
        };
        let root = parse.syntax_node();
        for node in root.descendants() {
            if let Some(call) = ast::FuncCall::cast(node.clone()) {
                if let Some(callee) = call.callee() {
                    inspect(ws, path, &root, &callee, symbol, &mut result);
                }
                let (Some(callee), Some(args)) = (call.name(), call.args()) else {
                    continue;
                };
                let written: String = sig_tokens(callee.syntax())
                    .map(|t| t.text().to_string())
                    .collect();
                let context = NameContext::at(&root, node.text_range().start());
                let candidates = context.resolve_function_or_constant(&written, NameRole::Function);
                let resolved = candidates
                    .iter()
                    .find(|name| ws.db.function(name).is_some())
                    .or_else(|| candidates.last());
                let Some(name) = resolved else { continue };
                // A user declaration with a builtin name is not evidence of a callback contract.
                if name.contains('\\') || result.functions.contains_key(&name.to_ascii_lowercase())
                {
                    continue;
                }
                let arguments: Vec<_> = args.args().collect();
                if arguments.iter().any(|a| a.is_spread()) {
                    continue;
                }
                for (index, argument) in arguments.iter().enumerate() {
                    let named = argument.name().map(|n| n.text());
                    if callback_argument(name, index, arguments.len(), named.as_deref()) {
                        if let Some(value) = argument.value() {
                            if name.eq_ignore_ascii_case("preg_replace_callback_array") {
                                if let Some(map) =
                                    ast::ArrayExpr::cast(unparen(value.syntax().clone()))
                                {
                                    for item in map.items().filter(|item| {
                                        item.key().is_some() && !item.is_spread() && !item.by_ref()
                                    }) {
                                        if let Some(callback) = item.value() {
                                            inspect(
                                                ws,
                                                path,
                                                &root,
                                                callback.syntax(),
                                                symbol,
                                                &mut result,
                                            );
                                        }
                                    }
                                }
                            } else {
                                inspect(ws, path, &root, value.syntax(), symbol, &mut result);
                            }
                        }
                    }
                }
            } else if let Some(call) = ast::StaticCall::cast(node.clone()) {
                let (Some(class), Some(name), Some(args)) =
                    (call.class(), call.name(), call.args())
                else {
                    continue;
                };
                let written: String = sig_tokens(&class).map(|t| t.text().to_string()).collect();
                let context = NameContext::at(&root, node.text_range().start());
                if !context
                    .resolve_class_name(&written)
                    .eq_ignore_ascii_case("Closure")
                    || !name.text().eq_ignore_ascii_case("fromCallable")
                {
                    continue;
                }
                let arguments: Vec<_> = args.args().collect();
                if arguments.len() == 1
                    && !arguments[0].is_spread()
                    && arguments[0].name().is_none_or(|n| n.text() == "callback")
                {
                    if let Some(value) = arguments[0].value() {
                        inspect(ws, path, &root, value.syntax(), symbol, &mut result);
                    }
                }
            }
        }
    }
    for ranges in result.literals.values_mut() {
        ranges.sort_by_key(|range| (range.start(), range.end()));
        ranges.dedup();
    }
    result
}

fn callback_argument(function: &str, index: usize, count: usize, named: Option<&str>) -> bool {
    let function = function.to_ascii_lowercase();
    if matches!(
        function.as_str(),
        "array_udiff_uassoc" | "array_uintersect_uassoc"
    ) {
        return count >= 4
            && named.map_or(index >= count.saturating_sub(2), |name| {
                matches!(name, "data_compare_func" | "key_compare_func")
            });
    }
    if matches!(
        function.as_str(),
        "array_udiff"
            | "array_udiff_assoc"
            | "array_uintersect"
            | "array_uintersect_assoc"
            | "array_diff_uassoc"
            | "array_diff_ukey"
            | "array_intersect_uassoc"
            | "array_intersect_ukey"
    ) && count < 3
    {
        return false;
    }
    let (position, parameter) = match function.as_str() {
        "call_user_func"
        | "call_user_func_array"
        | "forward_static_call"
        | "forward_static_call_array"
        | "register_shutdown_function"
        | "register_tick_function"
        | "set_error_handler"
        | "set_exception_handler"
        | "spl_autoload_register"
        | "ob_start"
        | "is_callable"
        | "array_map" => (0, "callback"),
        "array_filter"
        | "array_reduce"
        | "array_find"
        | "array_find_key"
        | "array_any"
        | "array_all"
        | "iterator_apply"
        | "array_walk"
        | "array_walk_recursive"
        | "preg_replace_callback" => (1, "callback"),
        "usort" | "uasort" | "uksort" => (1, "callback"),
        "preg_replace_callback_array" => (0, "pattern"),
        "array_udiff" | "array_udiff_assoc" | "array_uintersect" | "array_uintersect_assoc" => {
            (count.saturating_sub(1), "data_compare_func")
        }
        "array_diff_uassoc"
        | "array_diff_ukey"
        | "array_intersect_uassoc"
        | "array_intersect_ukey" => (count.saturating_sub(1), "key_compare_func"),
        _ => return false,
    };
    named.map_or(index == position, |name| name == parameter)
}

fn unparen(mut node: PhpSyntaxNode) -> PhpSyntaxNode {
    while kind(&node) == Some(N::ParenExpr) {
        let Some(child) = node.first_child() else {
            break;
        };
        node = child;
    }
    node
}

fn literal(node: &PhpSyntaxNode) -> Option<(PhpSyntaxToken, String)> {
    let node = unparen(node.clone());
    if kind(&node) != Some(N::Literal) {
        return None;
    }
    let token = sig_tokens(&node)
        .next()
        .filter(|t| tkind(t) == T::ConstantEncapsedString)?;
    let raw = token.text();
    let quote = raw.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"') || raw.as_bytes().last() != Some(&quote) {
        return None;
    }
    let mut decoded = String::new();
    let mut chars = raw[1..raw.len() - 1].chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let next = *chars.peek()?;
            if next == '\\' || next == quote as char {
                decoded.push(chars.next()?);
                continue;
            }
            // Reject interpreted/encoded escapes: they cannot be edited by a source-name range.
            if quote == b'"' && ("nrtvef$xXuU".contains(next) || next.is_ascii_digit()) {
                return None;
            }
        }
        decoded.push(ch);
    }
    Some((token, decoded))
}

fn valid_fqn(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    !name.is_empty() && name.split('\\').all(is_identifier)
}

fn unique(result: &References, fqn: &str, class: bool) -> bool {
    let counts = if class {
        &result.classes
    } else {
        &result.functions
    };
    counts
        .get(&fqn.trim_start_matches('\\').to_ascii_lowercase())
        .copied()
        .unwrap_or(0)
        <= 1
}

fn current_class(root: &PhpSyntaxNode, at: &PhpSyntaxNode) -> Option<String> {
    let class = super::super::syntax::enclosing_class(at)?;
    let name = super::super::syntax::decl_name(&class)?;
    let context = NameContext::at(root, class.text_range().start());
    Some(if context.namespace.is_empty() {
        name.text().to_string()
    } else {
        format!("{}\\{}", context.namespace, name.text())
    })
}

fn receiver(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
) -> Option<(PhpType, bool)> {
    let node = unparen(node.clone());
    if let Some((_, value)) = literal(&node) {
        return valid_fqn(&value).then(|| (PhpType::named(value.trim_start_matches('\\')), true));
    }
    if kind(&node) == Some(N::ClassConstFetch) {
        if !sig_tokens(&node)
            .last()?
            .text()
            .eq_ignore_ascii_case("class")
        {
            return None;
        }
        let class = node.first_child()?;
        let written: String = sig_tokens(&class).map(|t| t.text().to_string()).collect();
        let context = NameContext::at(root, class.text_range().start());
        let fqn = match written.to_ascii_lowercase().as_str() {
            "self" => current_class(root, &node)?,
            "parent" => ws.db.class(&current_class(root, &node)?)?.parent.clone()?,
            // Late static binding can select an overriding declaration outside the rename family.
            "static" => return None,
            _ => context.resolve_class_name(&written),
        };
        return Some((PhpType::named(fqn), true));
    }
    rustphp_semantic::php::type_at(ws.db, path, node.text_range().start()).map(|ty| (ty, false))
}

fn method_matches(
    ws: &PhpWorkspace,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
    receiver: (&PhpType, bool),
    method: &str,
    symbol: &Symbol,
    proof: &References,
) -> bool {
    let (ty, static_receiver) = receiver;
    let Symbol::Member {
        kind: MemberKind::Method,
        name,
        family,
        ..
    } = symbol
    else {
        return false;
    };
    if !method.eq_ignore_ascii_case(name) {
        return false;
    }
    let alternatives: Vec<&PhpType> = match ty {
        PhpType::Union(items) => items.iter().collect(),
        _ => vec![ty],
    };
    !alternatives.is_empty()
        && alternatives.into_iter().all(|ty| {
            let PhpType::Named { fqn, .. } = ty else {
                return false;
            };
            if !unique(proof, fqn, true) {
                return false;
            }
            let Some(member) = ws.db.member(ty, MemberKind::Method, method) else {
                return false;
            };
            if member.magic
                || static_receiver && !member.is_static
                || !family.contains(&member.class.fqn.to_ascii_lowercase())
            {
                return false;
            }
            match member.visibility {
                Visibility::Public => true,
                Visibility::Private => current_class(root, node)
                    .is_some_and(|c| c.eq_ignore_ascii_case(&member.class.fqn)),
                Visibility::Protected => current_class(root, node).is_some_and(|c| {
                    ws.db.is_subclass(&c, &member.class.fqn)
                        || ws.db.is_subclass(&member.class.fqn, &c)
                }),
            }
        })
}

fn push(path: &Path, token: &PhpSyntaxToken, suffix: &str, result: &mut References) {
    let raw = token.text();
    let Some(inner) = raw.get(1..raw.len() - 1) else {
        return;
    };
    if inner.len() < suffix.len()
        || !inner[inner.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    {
        return;
    }
    let end = token.text_range().end() - TextSize::from(1);
    result.edits.push(Occurrence {
        path: path.into(),
        range: TextRange::new(end - TextSize::of(suffix), end),
        kind: OccurrenceKind::String,
    });
}

fn inspect(
    ws: &PhpWorkspace,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
    symbol: &Symbol,
    result: &mut References,
) {
    let node = unparen(node.clone());
    // Once an expression is known to occupy a callable position, ordinary FQN
    // text matching must not override failed/ambiguous callable resolution.
    if matches!(kind(&node), Some(N::Literal | N::ArrayExpr)) {
        for token in node
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
        {
            if tkind(&token) == T::ConstantEncapsedString {
                result.record(path, token.text_range());
            }
        }
    }
    if let Some((token, value)) = literal(&node) {
        if let Some((class, method)) = value.rsplit_once("::") {
            if !valid_fqn(class) || !is_identifier(method) || !unique(result, class, true) {
                return;
            }
            let ty = PhpType::named(class.trim_start_matches('\\'));
            if method_matches(ws, root, &node, (&ty, true), method, symbol, result) {
                push(path, &token, method, result);
            }
            if let Symbol::Class { fqn } = symbol {
                if class.trim_start_matches('\\').eq_ignore_ascii_case(fqn)
                    && ws.db.class(fqn).is_some()
                {
                    // Class segment precedes ::method; keep all original escaping and qualification.
                    let raw = token.text();
                    if let Some(at) = raw.rfind("::") {
                        let short = fqn.rsplit('\\').next().unwrap_or(fqn);
                        if at >= short.len()
                            && raw[at - short.len()..at].eq_ignore_ascii_case(short)
                        {
                            let start = token.text_range().start()
                                + TextSize::from((at - short.len()) as u32);
                            result.edits.push(Occurrence {
                                path: path.into(),
                                range: TextRange::at(start, TextSize::of(short)),
                                kind: OccurrenceKind::String,
                            });
                        }
                    }
                }
            }
        } else if let Symbol::Function { fqn } = symbol {
            if valid_fqn(&value)
                && value.trim_start_matches('\\').eq_ignore_ascii_case(fqn)
                && unique(result, fqn, false)
                && ws.db.function(fqn).is_some()
            {
                push(path, &token, fqn.rsplit('\\').next().unwrap_or(fqn), result);
            }
        }
        return;
    }
    let Some(array) = ast::ArrayExpr::cast(node.clone()) else {
        return;
    };
    let items: Vec<_> = array.items().collect();
    if items.len() != 2
        || items
            .iter()
            .any(|i| i.key().is_some() || i.is_spread() || i.by_ref())
    {
        return;
    }
    let (Some(first), Some(second)) = (items[0].value(), items[1].value()) else {
        return;
    };
    if let (Symbol::Class { fqn }, Some((token, value))) = (symbol, literal(first.syntax())) {
        if valid_fqn(&value)
            && value.trim_start_matches('\\').eq_ignore_ascii_case(fqn)
            && unique(result, fqn, true)
            && ws.db.class(fqn).is_some()
        {
            push(path, &token, fqn.rsplit('\\').next().unwrap_or(fqn), result);
        }
    }
    if !matches!(
        symbol,
        Symbol::Member {
            kind: MemberKind::Method,
            ..
        }
    ) {
        return;
    }
    let Some((token, method)) = literal(second.syntax()) else {
        return;
    };
    let Some((ty, static_receiver)) = receiver(ws, path, root, first.syntax()) else {
        return;
    };
    if method_matches(
        ws,
        root,
        &node,
        (&ty, static_receiver),
        &method,
        symbol,
        result,
    ) {
        push(path, &token, &method, result);
    }
}
