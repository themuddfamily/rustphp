//! Source-only PHPStan/Psalm call contracts. No predicate/body is executed.
//! https://phpstan.org/writing-php-code/narrowing-types#custom-type-checking-functions-and-methods
//! https://psalm.dev/docs/annotating_code/adding_assertions/
use super::*;
use crate::php::{
    model::{Location, ParamInfo},
    phpdoc::{AssertionWhen, DocAssertion},
};

struct Contract {
    assertions: Vec<DocAssertion>,
    params: Vec<ParamInfo>,
    templates: Vec<String>,
    location: Location,
    receiver: Option<(PhpSyntaxNode, PhpType)>,
    lexical: Option<String>,
}
impl Analyzer<'_> {
    /// Invoke only after the call's normal completion, following argument effects
    /// and reference invalidation. Never apply to an exceptional/never path.
    pub(super) fn apply_call_assertions(&mut self, call: &PhpSyntaxNode, env: &mut Env) {
        if let Some(contract) = self.assertion_contract(call) {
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
        let contract = self.assertion_contract(call)?;
        if !contract
            .assertions
            .iter()
            .any(|a| a.when != AssertionWhen::Always)
        {
            return None;
        }
        let mut yes = env.clone();
        let mut no = env.clone();
        self.apply_assertion_contract(call, &contract, AssertionWhen::IfTrue, &mut yes);
        self.apply_assertion_contract(call, &contract, AssertionWhen::IfFalse, &mut no);
        Some((yes, no))
    }
    fn assertion_contract(&self, call: &PhpSyntaxNode) -> Option<Contract> {
        let (params, templates, location, receiver, lexical) = match kind(call)? {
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
            N::MethodCall | N::StaticCall => {
                let object = call.first_child()?;
                let name = call.children().find_map(ast::Identifier::cast)?.name();
                let ty = if kind(call) == Some(N::StaticCall) && kind(&object) == Some(N::Name) {
                    self.class_name_type(&object)
                } else {
                    self.out.type_of(&object)?.clone()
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
            let mut target = assertion.target.split("->");
            let Some(root) = target.next() else {
                continue;
            };
            let source = if root == "this" {
                contract.receiver.as_ref().map(|(node, _)| node)
            } else {
                mapped.get(root)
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
            let mut valid = true;
            for property in target {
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
                if declaration
                    .is_none_or(|n| n.descendants().any(|n| kind(&n) == Some(N::PropertyHook)))
                {
                    valid = false;
                    break;
                }
                key.push_str("->");
                key.push_str(property);
                current = env.get(&key).cloned().unwrap_or(member.ty);
            }
            if !valid {
                continue;
            }
            let asserted = self.db.evaluate_dependent_type(&assertion.ty, &context);
            if asserted.is_mixed()
                || asserted.has_unbound_dependent()
                || asserted.erase_templates() != asserted
            {
                continue;
            }
            let negative = assertion.negated ^ inverse;
            let narrowed = assertion_type(self.db, &current, &asserted, negative);
            env.refine(key, narrowed);
        }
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
