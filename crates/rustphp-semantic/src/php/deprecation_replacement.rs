//! A replacement is a bounded expression template, never evaluated. Arguments
//! and receiver must occur once, in original evaluation order; reference modes
//! and named-parameter binding must match the resolved replacement callee.
use super::*;
use crate::php::{db::MemberKind, model::ParamInfo, names::NameRole, signature, types::PhpType};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacementEdit {
    pub range: TextRange,
    pub replacement: String,
}
const ARG: &str = "__rustphp_deprecated_arg_";
const RECEIVER: &str = "__rustphp_deprecated_receiver";
const NAME: &str = "__rustphp_deprecated_name";
struct Plan<'a> {
    db: &'a PhpDb,
    names: NameContext,
    original: signature::Callee,
    receiver: Option<(String, PhpType)>,
    old_name: String,
    values: Vec<String>,
    argument_names: Vec<Option<String>>,
    old_refs: Vec<bool>,
    order: Vec<usize>,
    edits: Vec<(TextRange, String)>,
    calls: usize,
}
impl Plan<'_> {
    fn callee(&mut self, node: &PhpSyntaxNode) -> Option<(Vec<ParamInfo>, bool)> {
        match node.kind().node()? {
            N::FuncCall => {
                let call = ast::FuncCall::cast(node.clone())?;
                let name = call.name()?;
                let raw = name.syntax().text().to_string();
                if raw == NAME {
                    self.edits
                        .push((name.syntax().text_range(), self.old_name.clone()));
                    let contract =
                        signature::callable_contract(self.db, &self.original, None, false);
                    return Some((self.original.params.clone(), contract.by_ref));
                }
                let candidates = self
                    .names
                    .resolve_function_or_constant(&raw, NameRole::Function);
                let function = self.db.first_function(&candidates)?;
                self.edits
                    .push((name.syntax().text_range(), format!("\\{}", function.fqn)));
                Some((function.params.clone(), function.by_ref))
            }
            N::MethodCall | N::NullsafeMethodCall | N::StaticCall => {
                let object = node.first_child()?;
                let identifier = node.children().find(|n| n.kind() == N::Identifier)?;
                let raw = identifier.text().to_string();
                let method = if raw == NAME {
                    self.edits
                        .push((identifier.text_range(), self.old_name.clone()));
                    self.original.name.clone()
                } else {
                    raw
                };
                let ty = if object.text().to_string() == format!("${RECEIVER}") {
                    let (receiver, ty) = self.receiver.clone()?;
                    self.order.push(usize::MAX);
                    self.edits.push((object.text_range(), receiver));
                    ty
                } else {
                    if node.kind() != N::StaticCall || object.kind() != N::Name {
                        return None;
                    }
                    let fqn = self.names.resolve_class_name(&object.text().to_string());
                    self.db.class(&fqn)?;
                    self.edits.push((object.text_range(), format!("\\{fqn}")));
                    PhpType::named(fqn)
                };
                if !matches!(ty, PhpType::Named { .. }) {
                    return None;
                }
                let member = self.db.member(&ty, MemberKind::Method, &method)?;
                let info = member.method?;
                if member.visibility != crate::php::model::Visibility::Public
                    || member.is_static != (node.kind() == N::StaticCall)
                {
                    return None;
                }
                Some((info.params, info.by_ref))
            }
            _ => None,
        }
    }
    fn expression(&mut self, node: &PhpSyntaxNode, by_ref: bool, depth: usize) -> Option<bool> {
        if depth > 16 {
            return None;
        }
        if node.kind() == N::ParenExpr {
            if by_ref {
                return None;
            }
            let value = node.children().find_map(ast::Expr::cast)?;
            return self.expression(value.syntax(), false, depth + 1);
        }
        if let Some(prefix) = ast::PrefixExpr::cast(node.clone()) {
            if by_ref || prefix.op()?.text() != "!" {
                return None;
            }
            let value = prefix.operand()?;
            self.expression(value.syntax(), false, depth + 1)?;
            return Some(false);
        }
        if node.kind() == N::Variable {
            let raw = node.text().to_string();
            if raw == format!("${RECEIVER}") {
                if by_ref {
                    return None;
                }
                let (receiver, _) = self.receiver.clone()?;
                self.order.push(usize::MAX);
                self.edits.push((node.text_range(), receiver));
                return Some(false);
            }

            let index = raw
                .strip_prefix(&format!("${ARG}"))?
                .parse::<usize>()
                .ok()?;
            if index >= self.values.len() || self.old_refs[index] != by_ref {
                return None;
            }
            self.order.push(index);
            let text = if node.parent().is_some_and(|p| p.kind() == N::Arg) {
                self.values[index].clone()
            } else {
                format!("({})", self.values[index])
            };
            self.edits.push((node.text_range(), text));
            return Some(false);
        }
        if matches!(node.kind().node(), Some(N::Literal | N::ConstFetch)) {
            if by_ref {
                return None;
            }
            let raw = node.text().to_string();
            if crate::php::types::decode_string(&raw).is_some()
                || raw.parse::<i64>().is_ok()
                || matches!(raw.as_str(), "true" | "false" | "null")
            {
                return Some(false);
            }
            return None;
        }
        if !matches!(
            node.kind().node(),
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
        ) {
            return None;
        }
        self.calls += 1;
        if self.calls > 32 {
            return None;
        }
        let (params, returns_ref) = self.callee(node)?;
        if by_ref && !returns_ref {
            return None;
        }
        let args = node.children().find_map(ast::ArgList::cast)?;
        if args.is_first_class_callable() || args.is_partial_application() {
            return None;
        }
        let mut supplied = std::collections::BTreeSet::new();
        let mut seen_named = false;
        for (index, arg) in args.args().enumerate() {
            if arg.is_spread() {
                return None;
            }
            let name = arg.name().map(|n| n.name());
            if name.is_some() {
                seen_named = true
            } else if seen_named {
                return None;
            }
            let param_index = signature::active_param(&params, index, name.as_deref())?;
            let parameter = params.get(param_index)?;
            if !supplied.insert(param_index) && !parameter.variadic {
                return None;
            }
            let value = arg.value()?;
            self.expression(value.syntax(), parameter.by_ref, depth + 1)?;
            if let Some(original) = value
                .syntax()
                .text()
                .to_string()
                .strip_prefix(&format!("${ARG}"))
            {
                let original = original.parse::<usize>().ok()?;
                if let Some(old_name) = &self.argument_names[original] {
                    if name.as_ref() != Some(old_name) {
                        return None;
                    }
                }
            }
        }
        if params
            .iter()
            .enumerate()
            .any(|(i, p)| !p.has_default && !p.variadic && !supplied.contains(&i))
        {
            return None;
        }
        Some(returns_ref)
    }
}
fn expand(
    template: &str,
    argument_list: &str,
    values: &[String],
    old_name: &str,
    receiver: bool,
) -> Option<String> {
    if template.len() > 16 * 1024 || template.contains("__rustphp_deprecated") {
        return None;
    }
    let mut out = String::new();
    let mut at = 0;
    let mut quote = None;
    let mut escape = false;
    while at < template.len() {
        let c = template[at..].chars().next()?;
        if let Some(q) = quote {
            if template[at..].starts_with("%parameter")
                || template[at..].starts_with("%class%")
                || template[at..].starts_with("%name%")
            {
                return None;
            }
            out.push(c);
            at += c.len_utf8();
            if escape {
                escape = false
            } else if c == '\\' {
                escape = true
            } else if c == q {
                quote = None
            }
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            out.push(c);
            at += 1;
            continue;
        }
        if c != '%' {
            out.push(c);
            at += c.len_utf8();
            continue;
        }
        let end = template[at + 1..].find('%')? + at + 1;
        let placeholder = &template[at + 1..end];
        match placeholder {
            "parametersList" => out.push_str(argument_list),
            "name" => {
                let _ = old_name;
                out.push_str(NAME)
            }
            "class" if receiver => out.push_str(&format!("${RECEIVER}")),
            name => {
                let index = name.strip_prefix("parameter")?.parse::<usize>().ok()?;
                values.get(index)?;
                out.push_str(&format!("${ARG}{index}"));
            }
        }
        at = end + 1;
    }
    if quote.is_some() {
        return None;
    }
    Some(out)
}
fn stable_literal(value: &str) -> bool {
    let parse = rustphp_syntax::php::parse(&format!("<?php {value};"));
    parse.ok()
        && parse
            .syntax_node()
            .children()
            .find(|n| n.kind() == N::ExprStmt)
            .and_then(|n| n.children().find_map(ast::Expr::cast))
            .is_some_and(|expr| {
                expr.syntax().kind() == N::Literal || matches!(value, "true" | "false" | "null")
            })
}
pub fn replacement_edit(
    db: &PhpDb,
    path: &Path,
    call: &PhpSyntaxNode,
    metadata: &Deprecation,
    level: (u8, u8),
) -> Option<ReplacementEdit> {
    if !metadata.active_at(level) || metadata.kind != Kind::Rustphp {
        return None;
    }
    let template = metadata.replacement.as_ref()?;
    if !matches!(
        call.kind().node(),
        Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
    ) {
        return None;
    }
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let unit = query::unit_at(db, path, &root, call.text_range().start());
    let original = signature::callee_of(db, &unit, call)?;
    if original.location.as_ref() != Some(&metadata.location) {
        return None;
    }
    let args = call.children().find_map(ast::ArgList::cast)?;
    if args.args().count() > 256 || usize::from(args.syntax().text_range().len()) > 1024 * 1024 {
        return None;
    }
    if args.is_first_class_callable() || args.is_partial_application() {
        return None;
    }
    let raw = args.syntax().text().to_string();
    let mut list = raw[1..raw.len().checked_sub(1)?].to_string();
    let (mut values, mut names, mut old_refs) = (Vec::new(), Vec::new(), Vec::new());
    let mut replacements = Vec::new();
    for (index, arg) in args.args().enumerate() {
        if arg.is_spread() {
            return None;
        }
        let value = arg.value()?;
        let name = arg.name().map(|n| n.name());
        if name.is_some() && level < (8, 0) {
            return None;
        }
        let param = signature::active_param(&original.params, index, name.as_deref())?;
        old_refs.push(original.params.get(param)?.by_ref);
        names.push(name);
        values.push(value.syntax().text().to_string());
        let base = usize::from(args.syntax().text_range().start()) + 1;
        let range = value.syntax().text_range();
        replacements.push((
            usize::from(range.start()) - base..usize::from(range.end()) - base,
            format!("${ARG}{index}"),
        ));
    }
    if names.iter().any(Option::is_some)
        && template.contains("%parameter")
        && !template.contains("%parametersList%")
    {
        return None;
    }
    for (range, text) in replacements.into_iter().rev() {
        list.replace_range(range, &text)
    }
    let old_name = call
        .children()
        .filter(|n| matches!(n.kind().node(), Some(N::Name | N::Identifier)))
        .last()?
        .text()
        .to_string();
    let receiver = if call.kind() == N::FuncCall {
        None
    } else {
        let receiver = call.first_child()?;
        let ty = if call.kind() == N::StaticCall {
            let ctx = NameContext::at(&root, receiver.text_range().start());
            let written = receiver.text().to_string();
            let fqn = match written.to_ascii_lowercase().as_str() {
                "self" => unit.class.as_ref()?.fqn.clone(),
                "parent" => unit.class.as_ref()?.parent.clone()?,
                "static" => return None,
                _ => ctx.resolve_class_name(&written),
            };
            PhpType::named(fqn)
        } else {
            unit.types.type_of(&receiver)?.without_null()
        };
        Some((receiver.text().to_string(), ty))
    };
    let skeleton = expand(template, &list, &values, &old_name, receiver.is_some())?;
    let source = format!("<?php {skeleton};");
    let parsed = rustphp_syntax::php::parse(&source);
    if !parsed.ok() {
        return None;
    }
    let root = parsed.syntax_node();
    if level < (8, 0)
        && root.descendants().any(|n| {
            n.kind() == N::NullsafeMethodCall
                || ast::Arg::cast(n).is_some_and(|a| a.name().is_some())
        })
    {
        return None;
    }
    let statements: Vec<_> = root.children().collect();
    if statements.len() != 1 || statements[0].kind() != N::ExprStmt {
        return None;
    }
    let expression = statements[0].children().find_map(ast::Expr::cast)?;
    let decl_parse = db.parse(&metadata.location.path)?;
    let decl_names = NameContext::at(&decl_parse.syntax_node(), metadata.location.range.start());
    let mut plan = Plan {
        db,
        names: decl_names,
        original,
        receiver,
        old_name,
        values,
        argument_names: names,
        old_refs,
        order: Vec::new(),
        edits: Vec::new(),
        calls: 0,
    };
    let returns_ref = plan.expression(expression.syntax(), false, 0)?;
    let expected: Vec<_> = if plan.receiver.is_some() {
        std::iter::once(usize::MAX)
            .chain(0..plan.values.len())
            .collect()
    } else {
        (0..plan.values.len()).collect()
    };
    if plan.order != expected {
        let mut actual = plan.order.clone();
        actual.sort_unstable();
        let stable = plan.receiver.is_none()
            && plan.old_refs.iter().all(|r| !*r)
            && plan.values.iter().all(|value| stable_literal(value));
        if !stable || actual != expected {
            return None;
        }
    }
    if call.kind() == N::NullsafeMethodCall {
        // Keep the conditional receiver as the outermost call, so arguments
        // and added wrapper calls are still skipped when the receiver is null.
        if expression.syntax().kind() != N::NullsafeMethodCall {
            return None;
        }
    } else if expression.syntax().kind() == N::NullsafeMethodCall {
        return None;
    }
    if signature::callable_contract(db, &plan.original, None, false).by_ref && !returns_ref {
        return None;
    }
    let mut output = source;
    plan.edits
        .sort_by_key(|(range, _)| std::cmp::Reverse(range.start()));
    for (range, text) in plan.edits {
        output.replace_range(usize::from(range.start())..usize::from(range.end()), &text);
    }
    Some(ReplacementEdit {
        range: call.text_range(),
        replacement: output
            .strip_prefix("<?php ")?
            .strip_suffix(';')?
            .to_string(),
    })
}
