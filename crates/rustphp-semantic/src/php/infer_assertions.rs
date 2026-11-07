//! Source-only PHPStan/Psalm call contracts. No predicate/body is executed.
//! https://phpstan.org/writing-php-code/narrowing-types#custom-type-checking-functions-and-methods
//! https://psalm.dev/docs/annotating_code/adding_assertions/
use super::*;
use crate::php::{
    model::{Location, ParamInfo},
    phpdoc::{assertion_target, AssertionSegment, AssertionWhen, DocAssertion},
};

struct Contract {
    assertions: Vec<DocAssertion>,
    params: Vec<ParamInfo>,
    templates: Vec<String>,
    location: Location,
    receiver: Option<(PhpSyntaxNode, PhpType)>,
    lexical: Option<String>,
    /// Invoked through a first-class callable: `$this` targets name the
    /// creating receiver expression, which may since have been rebound.
    indirect: bool,
}
impl Analyzer<'_> {
    /// Invoke only after the call's normal completion, following argument effects
    /// and reference invalidation. Never apply to an exceptional/never path.
    pub(super) fn apply_call_assertions(&mut self, call: &PhpSyntaxNode, env: &mut Env) {
        if let Some(contract) = self.assertion_contract(call, env) {
            self.apply_assertion_contract(call, &contract, AssertionWhen::Always, env);
        }
    }
    /// `env` is the already evaluated condition environment. This only consults
    /// recorded argument/receiver types; it must not execute the call again.
    pub(super) fn assertion_branches(
        &mut self,
        call: &PhpSyntaxNode,
        env: &Env,
    ) -> Option<(Env, Env)> {
        let contract = self.assertion_contract(call, env)?;
        if !contract
            .assertions
            .iter()
            .any(|a| a.when != AssertionWhen::Always)
        {
            return None;
        }
        let mut yes = env.clone();
        let mut no = env.clone();
        if kind(call) == Some(N::NullsafeMethodCall) {
            // `$x?->isReady()` is truthy only when `$x` was non-null and the
            // method ran; its falsey outcome may be the short-circuit null.
            if let Some(receiver) = call.first_child() {
                if let Some(key) = self.variable_place_key(&receiver, env) {
                    if let Some(ty) = env.get(&key).or_else(|| self.out.type_of(&receiver)) {
                        yes.refine(key, ty.without_null());
                    }
                }
            }
            self.apply_assertion_contract(call, &contract, AssertionWhen::IfTrue, &mut yes);
            return Some((yes, no));
        }
        self.apply_assertion_contract(call, &contract, AssertionWhen::IfTrue, &mut yes);
        self.apply_assertion_contract(call, &contract, AssertionWhen::IfFalse, &mut no);
        Some((yes, no))
    }
    /// A condition that cannot hold (or fail) when its subject is `null`
    /// proves every nullsafe receiver of that subject's chain non-null on
    /// that branch: `$a?->b()` short-circuits the whole chain to `null`.
    pub(super) fn narrow_nullsafe_receivers(
        &mut self,
        cond: &PhpSyntaxNode,
        yes: &mut Env,
        no: &mut Env,
    ) {
        let parts = exprs(cond);
        let null_literal = |node: &PhpSyntaxNode| const_literal(node).is_some_and(|l| l == "null");
        let (subject, truthy_branch) = match kind(cond) {
            Some(N::MethodCall | N::NullsafeMethodCall | N::PropertyFetch)
            | Some(N::NullsafePropertyFetch | N::ArrayDimFetch) => (cond.clone(), true),
            Some(N::BinaryExpr) => {
                let op = first_token(cond).and_then(|t| t.kind().token());
                let (Some(a), Some(b)) = (parts.first(), parts.get(1)) else {
                    return;
                };
                let subject = if null_literal(b) {
                    a.clone()
                } else if null_literal(a) {
                    b.clone()
                } else {
                    return;
                };
                match op {
                    Some(T::IsNotIdentical | T::IsNotEqual) => (subject, true),
                    Some(T::IsIdentical | T::IsEqual) => (subject, false),
                    _ => return,
                }
            }
            Some(N::InstanceofExpr) => match cond.first_child() {
                Some(subject) => (subject, true),
                None => return,
            },
            Some(N::IssetExpr) => {
                for argument in call_args(cond) {
                    self.refine_nullsafe_chain(&argument, yes);
                }
                return;
            }
            Some(N::FuncCall) => {
                let Some(name) = call_name(cond) else {
                    return;
                };
                let lower = name.trim_start_matches('\\').to_ascii_lowercase();
                if !lower.starts_with("is_")
                    || cond.first_child().is_none_or(|n| kind(&n) != Some(N::Name))
                {
                    return;
                }
                let candidates = self
                    .names
                    .resolve_function_or_constant(&name, NameRole::Function);
                if self
                    .db
                    .first_function(&candidates)
                    .is_none_or(|function| !symbols::runtime(&function.location.path))
                {
                    return;
                }
                match call_args(cond).into_iter().next() {
                    Some(subject) => (subject, lower != "is_null"),
                    None => return,
                }
            }
            _ => return,
        };
        self.refine_nullsafe_chain(&subject, if truthy_branch { yes } else { no });
    }
    fn refine_nullsafe_chain(&mut self, subject: &PhpSyntaxNode, env: &mut Env) {
        let mut node = subject.clone();
        for _ in 0..16 {
            while kind(&node) == Some(N::ParenExpr) {
                let Some(inner) = node.first_child() else {
                    return;
                };
                node = inner;
            }
            let Some(receiver) = node.first_child() else {
                return;
            };
            match kind(&node) {
                Some(N::NullsafeMethodCall | N::NullsafePropertyFetch) => {
                    if let Some(key) = self.variable_place_key(&receiver, env) {
                        let current = env
                            .get(&key)
                            .cloned()
                            .or_else(|| self.out.type_of(&receiver).cloned());
                        if let Some(current) = current.filter(|ty| ty.is_nullable()) {
                            let nonnull = current.without_null();
                            if nonnull != PhpType::Never {
                                env.refine(key, nonnull);
                            }
                        }
                    }
                }
                Some(N::MethodCall | N::PropertyFetch | N::ArrayDimFetch) => {}
                _ => return,
            }
            node = receiver;
        }
    }
    fn assertion_contract(&self, call: &PhpSyntaxNode, env: &Env) -> Option<Contract> {
        let (params, templates, location, receiver, lexical) = match kind(call)? {
            // `$check($value)` where `$check = assertString(...)`.
            N::FuncCall
                if call
                    .first_child()
                    .is_some_and(|n| kind(&n) == Some(N::Variable)) =>
            {
                let name = var_name(&call.first_child()?)?;
                let range = env.callable_origin(&name)?;
                let origin = call
                    .ancestors()
                    .last()?
                    .covering_element(range)
                    .ancestors()
                    .find(|node| node.text_range() == range)?;
                let mut contract = self.assertion_contract(&origin, &Env::default())?;
                contract.indirect = true;
                return Some(contract);
            }
            N::FuncCall => {
                let name = call.first_child().filter(|n| kind(n) == Some(N::Name))?;
                let candidates = self
                    .names
                    .resolve_function_or_constant(&name_text(&name), NameRole::Function);
                let function = self.db.first_function(&candidates)?;
                (
                    function.params.clone(),
                    function.templates.clone(),
                    function.location.clone(),
                    None,
                    None,
                )
            }
            N::MethodCall | N::NullsafeMethodCall | N::StaticCall => {
                let object = call.first_child()?;
                let name = call.children().find_map(ast::Identifier::cast)?.name();
                let ty = if kind(call) == Some(N::StaticCall) && kind(&object) == Some(N::Name) {
                    self.class_name_type(&object)
                } else {
                    self.out.type_of(&object)?.without_null()
                };
                if ty.members().len() != 1 {
                    return None;
                }
                let member = self.db.member(&ty, MemberKind::Method, &name)?;
                let method = member.method.as_ref().filter(|method| !method.magic)?;
                (
                    method.params.clone(),
                    method.templates.clone(),
                    method.location.clone(),
                    Some((object, ty)),
                    Some(member.class.fqn.clone()),
                )
            }
            _ => return None,
        };
        let parsed = self.db.parse(&location.path)?;
        let assertions =
            super::super::model::declaration_assertions(&parsed.syntax_node(), location.range);
        if assertions.is_empty() {
            return None;
        }
        Some(Contract {
            assertions,
            params,
            templates,
            location,
            receiver,
            lexical,
            indirect: false,
        })
    }
    fn apply_assertion_contract(
        &mut self,
        call: &PhpSyntaxNode,
        contract: &Contract,
        when: AssertionWhen,
        env: &mut Env,
    ) {
        let Some(list) = call.children().find_map(ast::ArgList::cast) else {
            return;
        };
        let args: Vec<_> = list.args().collect();
        if args.len() > 64
            || args.iter().any(|arg| {
                arg.is_spread()
                    || arg
                        .value()
                        .is_none_or(|value| !stable_expression(value.syntax()))
            })
        {
            return;
        }
        // Later argument evaluation must not change an earlier captured place.
        // Effectful/dynamic argument forms remain deliberately unsupported.
        let mut mapped = std::collections::HashMap::new();
        let mut types = Vec::new();
        let mut named = false;
        for (index, arg) in args.iter().enumerate() {
            let Some(value) = arg.value() else {
                return;
            };
            let parameter = if let Some(name) = arg.name() {
                named = true;
                contract.params.iter().find(|p| p.name == name.name())
            } else if named {
                return;
            } else {
                contract.params.get(index)
            };
            let Some(parameter) = parameter.filter(|p| !p.variadic) else {
                return;
            };
            if mapped
                .insert(parameter.name.clone(), value.syntax().clone())
                .is_some()
            {
                return;
            }
            types.push(
                self.out
                    .type_of(value.syntax())
                    .cloned()
                    .unwrap_or(PhpType::Mixed),
            );
        }
        let receiver_type = contract.receiver.as_ref().map(|(_, ty)| ty);
        let mut context = self.db.dependent_call_context(
            Some(&contract.location),
            receiver_type,
            &contract.params,
            &contract.templates,
            call,
            &types,
        );
        context.lexical_class = contract.lexical.clone();
        for assertion in &contract.assertions {
            let inverse = assertion.when != when;
            if when == AssertionWhen::Always && inverse
                || when != AssertionWhen::Always && assertion.when == AssertionWhen::Always
            {
                continue;
            }
            if inverse
                && contract
                    .assertions
                    .iter()
                    .any(|other| other.when == when && other.target == assertion.target)
            {
                continue;
            }
            let negative = assertion.negated ^ inverse;
            // A failed equality (`=T`) or a holding inequality (`!=T`) says
            // nothing about the type: only the proving direction narrows.
            if assertion.equality && negative {
                continue;
            }
            let Some((root, segments)) = assertion_target(&assertion.target) else {
                continue;
            };
            let source = if root == "this" {
                if contract.indirect {
                    continue;
                }
                contract.receiver.as_ref().map(|(node, _)| node)
            } else {
                mapped.get(root.as_str())
            };
            let Some(source) = source.filter(|node| stable_expression(node)) else {
                continue;
            };
            let Some(mut key) = self.variable_place_key(source, env) else {
                continue;
            };
            let mut current = env
                .get(&key)
                .cloned()
                .or_else(|| self.out.type_of(source).cloned())
                .unwrap_or(PhpType::Mixed);
            let asserted = self.db.evaluate_dependent_type(&assertion.ty, &context);
            if asserted.is_mixed()
                || asserted.has_unbound_dependent()
                || asserted.erase_templates() != asserted
            {
                continue;
            }
            // `$options['key']`: refine the literal cell of a proven array.
            if segments
                .first()
                .is_some_and(|s| matches!(s, AssertionSegment::Offset(_)))
            {
                if key.contains("->")
                    || current.is_mixed()
                    || current
                        .members()
                        .iter()
                        .any(|member| member.collection_view().is_none())
                {
                    continue;
                }
                let mut place = references::ReferencePlace::local(key);
                for segment in &segments {
                    let AssertionSegment::Offset(raw) = segment else {
                        unreachable!("offsets precede every other segment");
                    };
                    let Some(literal) =
                        super::super::types::array_key(&super::super::types::shape_key(raw))
                    else {
                        place.keys.clear();
                        break;
                    };
                    place.keys.push(references::ReferenceKey::Literal(literal));
                }
                if place.keys.is_empty() {
                    continue;
                }
                // A plain `array<K, V>` has no cell for the key: open a shape
                // with the asserted field over the original iteration.
                if let [references::ReferenceKey::Literal(literal)] = place.keys.as_slice() {
                    if current.members().iter().all(|m| {
                        m.collection_view()
                            .is_some_and(|f| f.array.shape_fields().is_none())
                    }) {
                        let opened =
                            PhpType::union(current.members().into_iter().filter_map(|m| {
                                let mut facts = m.collection_view()?;
                                if facts.list == super::super::types::ArrayListness::List
                                    && literal.parse::<i64>().is_err()
                                {
                                    return None;
                                }
                                let (k, v) = facts.array.iteration();
                                let cell = PhpType::union([v.clone(), PhpType::Null]);
                                let narrowed = assertion_type(self.db, &cell, &asserted, negative);
                                if negative {
                                    // Without a cell there is nothing to remove from.
                                    return Some(m.clone());
                                }
                                facts.array = Box::new(PhpType::Shape(vec![(
                                    literal.clone(),
                                    narrowed,
                                    false,
                                )]));
                                facts.tail = Some((k, v));
                                facts.min_len = facts.min_len.max(1);
                                Some(facts.into_type())
                            }));
                        if opened != PhpType::Never {
                            env.refine(place.root.clone(), opened);
                        }
                        continue;
                    }
                }
                let cell = env.reference_value(&place);
                let narrowed = assertion_type(self.db, &cell, &asserted, negative);
                env.refine_place(&place, narrowed);
                continue;
            }
            let mut valid = true;
            for segment in &segments {
                match segment {
                    AssertionSegment::Property(property) => {
                        let Some(member) = self
                            .db
                            .member(&current, MemberKind::Property, property)
                            .filter(|m| !m.magic && !m.is_static)
                        else {
                            valid = false;
                            break;
                        };
                        let Some(parsed) = self.db.parse(&member.location.path) else {
                            valid = false;
                            break;
                        };
                        let parsed = parsed.syntax_node();
                        let declaration = parsed
                            .covering_element(member.location.range)
                            .ancestors()
                            .find(|n| kind(n) == Some(N::PropertyDecl));
                        if declaration.is_none_or(|n| {
                            n.descendants().any(|n| kind(&n) == Some(N::PropertyHook))
                        }) {
                            valid = false;
                            break;
                        }
                        key.push_str("->");
                        key.push_str(property);
                        current = env.get(&key).cloned().unwrap_or(member.ty);
                    }
                    // `$this->getFoo()`: the remembered result of a later
                    // argument-free call on the same receiver (see
                    // `method_place_key`), forgotten on any other call on it.
                    AssertionSegment::Method(method) => {
                        let Some(member) = self
                            .db
                            .member(&current, MemberKind::Method, method)
                            .filter(|m| !m.magic && !m.is_static)
                        else {
                            valid = false;
                            break;
                        };
                        if member.method.as_ref().is_none_or(|m| {
                            m.magic || m.params.iter().any(|p| !p.has_default && !p.variadic)
                        }) {
                            valid = false;
                            break;
                        }
                        key.push_str("->");
                        key.push_str(&method.to_ascii_lowercase());
                        key.push_str("()");
                        current = match env.get(&key).filter(|ty| !ty.is_mixed()) {
                            Some(ty) => ty.clone(),
                            None => {
                                let ty = self.db.evaluate_dependent_type(
                                    &member.ty,
                                    &self
                                        .db
                                        .dependent_context(Some(&member.location), Some(&current)),
                                );
                                if ty.has_unbound_dependent() {
                                    valid = false;
                                    break;
                                }
                                ty
                            }
                        };
                    }
                    AssertionSegment::Offset(_) => {
                        valid = false;
                        break;
                    }
                }
            }
            if !valid {
                continue;
            }
            let narrowed = assertion_type(self.db, &current, &asserted, negative);
            env.refine(key, narrowed);
        }
    }
}
/// `$x->getFoo()` / `$this->a->getFoo()` (no arguments): the env key under
/// which an asserted or compared result is remembered until the receiver's
/// root is written or another call may have changed it.
pub(super) fn method_place_key(node: &PhpSyntaxNode) -> Option<String> {
    if !matches!(kind(node), Some(N::MethodCall | N::NullsafeMethodCall)) {
        return None;
    }
    let mut children = node.children();
    let object = children.next()?;
    let member = children.next().filter(|m| kind(m) == Some(N::Identifier))?;
    let list = node.children().find_map(ast::ArgList::cast)?;
    if list.is_first_class_callable() || list.args().next().is_some() {
        return None;
    }
    let root = place_key(&object)?;
    Some(format!(
        "{root}->{}()",
        member.text().to_string().trim().to_ascii_lowercase()
    ))
}
/// Forget remembered method results that a call may have changed: those on
/// the receiver root `root` (or every one, when `root` is `None`).
pub(super) fn forget_method_results(env: &mut Env, root: Option<&str>) {
    let prefix = root.map(|root| format!("{root}->"));
    env.forget_where(|name| {
        name.ends_with("()") && prefix.as_ref().is_none_or(|p| name.starts_with(p))
    });
}
/// `$f = name(...)` / `$f = $obj->m(...)` / `$f = Cls::m(...)`: the
/// first-class callable creation assigned to `target`, if any.
pub(super) fn callable_origin_of(target: &PhpSyntaxNode) -> Option<TextRange> {
    let assign = target.parent().filter(|n| kind(n) == Some(N::AssignExpr))?;
    if assign.first_child().as_ref() != Some(target)
        || !first_token(&assign).is_some_and(|t| t.kind().token() == Some(T::Eq))
        || tok(&assign, T::AmpersandFollowedByVarOrVararg)
        || tok(&assign, T::AmpersandNotFollowedByVarOrVararg)
    {
        return None;
    }
    let mut value = exprs(&assign).into_iter().nth(1)?;
    while kind(&value) == Some(N::ParenExpr) {
        value = value.first_child()?;
    }
    let callable = matches!(
        kind(&value),
        Some(N::FuncCall | N::MethodCall | N::StaticCall)
    ) && value
        .children()
        .find_map(ast::ArgList::cast)
        .is_some_and(|list| list.is_first_class_callable());
    callable.then(|| value.text_range())
}
/// After a call that may have run arbitrary code: forget the remembered
/// results on its receiver (`$this` for static calls) and on objects passed
/// to it.
pub(super) fn forget_after_call(call: &PhpSyntaxNode, env: &mut Env) {
    if !env.keys().any(|key| key.ends_with("()")) {
        return;
    }
    let root = |node: &PhpSyntaxNode| {
        place_key(node).map(|key| key.split("->").next().unwrap_or_default().to_owned())
    };
    let mut roots = Vec::new();
    match kind(call) {
        Some(N::MethodCall | N::NullsafeMethodCall) => {
            match call.first_child().as_ref().and_then(root) {
                Some(receiver) => roots.push(receiver),
                // A receiver computed by another expression may be any
                // object, including one with remembered results.
                None => return forget_method_results(env, None),
            }
        }
        Some(N::StaticCall) => roots.push("this".to_owned()),
        _ => {}
    }
    for argument in call_args(call) {
        match root(&argument) {
            Some(argument) => roots.push(argument),
            None if !matches!(
                kind(&argument),
                Some(N::Literal | N::ConstFetch | N::ClassConstFetch | N::BinaryExpr)
            ) =>
            {
                return forget_method_results(env, None)
            }
            None => {}
        }
    }
    for root in roots {
        forget_method_results(env, Some(&root));
    }
}
fn stable_expression(node: &PhpSyntaxNode) -> bool {
    match kind(node) {
        Some(N::Variable | N::Literal | N::ConstFetch | N::Name) => true,
        Some(N::ParenExpr) => node.first_child().is_some_and(|n| stable_expression(&n)),
        // Property/offset reads may invoke magic methods; contracts never turn
        // a speculative read into a proven storage location.
        _ => false,
    }
}
/// Mirrors `instanceof` narrowing: proven members survive, broader members
/// collapse to the asserted type, and nothing provable falls back to it.
/// Unrelated members never become speculative intersections.
fn assertion_type(db: &PhpDb, current: &PhpType, target: &PhpType, negative: bool) -> PhpType {
    let subtype = |value: &PhpType, target: &PhpType| {
        if value == target {
            Some(true)
        } else {
            crate::php::types::scalar_compatible(value, target)
                .or_else(|| db.generic_compatible(value, target))
        }
    };
    if negative {
        if current.is_mixed() {
            return current.clone();
        }
        return PhpType::union(
            current
                .members()
                .into_iter()
                .filter(|member| subtype(member, target) != Some(true))
                .cloned(),
        );
    }
    if current.is_mixed() {
        return target.clone();
    }
    let narrowed = PhpType::union(current.members().into_iter().filter_map(|member| {
        if subtype(member, target) == Some(true) {
            Some(member.clone())
        } else if subtype(target, member) == Some(true) {
            Some(target.clone())
        } else {
            None
        }
    }));
    if narrowed == PhpType::Never {
        target.clone()
    } else {
        narrowed
    }
}

#[cfg(test)]
#[path = "infer_assertion_targets_tests.rs"]
mod tests;
