//! Callable values carry contracts; closure body analysis stays execution-free.
use super::*;
use crate::php::{
    model::ParamInfo,
    types::{CallableParameter, CallableSignature},
};

impl Analyzer<'_> {
    pub(super) fn closure_type(
        &mut self,
        node: &PhpSyntaxNode,
        env: &mut Env,
        expected: Option<&CallableSignature>,
    ) -> PhpType {
        let Some(function) = FunctionLike::cast(node.clone()) else {
            return PhpType::Mixed;
        };
        let is_static = match &function {
            FunctionLike::Closure(c) => c.is_static(),
            FunctionLike::ArrowFunction(a) => a.is_static(),
            _ => return PhpType::Mixed,
        };
        let mut inner = match &function {
            FunctionLike::ArrowFunction(_) => env.clone(),
            FunctionLike::Closure(c) => {
                let mut inner = Env::default();
                for capture in c.uses() {
                    if let Some(variable) =
                        ast::significant_tokens(capture.syntax()).find(|t| t.kind() == T::Variable)
                    {
                        let name = variable.text().trim_start_matches('$').to_string();
                        let by_ref = ast::significant_tokens(capture.syntax()).any(|t| {
                            matches!(
                                t.kind().token(),
                                Some(
                                    T::AmpersandFollowedByVarOrVararg
                                        | T::AmpersandNotFollowedByVarOrVararg
                                )
                            )
                        });
                        let definition = env.definition(&name);
                        self.variable_event(
                            capture.syntax(),
                            name.clone(),
                            if by_ref {
                                VariableAccessKind::Reference
                            } else {
                                VariableAccessKind::Read
                            },
                            definition,
                        );
                        // Capturing an absent cell by reference creates null in
                        // the enclosing scope; by-value capture reads it now.
                        let ty = if by_ref {
                            env.bind(
                                references::ReferencePlace::local(name.clone()),
                                references::ReferencePlace::local(name.clone()),
                            );
                            env.expose(name.clone());
                            env.get(&name).cloned().unwrap_or(PhpType::Mixed)
                        } else if definition == DefinitionState::Undefined {
                            PhpType::Null
                        } else {
                            env.get(&name).cloned().unwrap_or(PhpType::Mixed)
                        };
                        self.record_type(
                            (variable.text_range(), capture.syntax().kind().raw()),
                            ty.clone(),
                        );
                        // A reference capture observes the cell at invocation,
                        // not its value when the closure object is created.
                        // Keep the creation-site binding/type above, but do not
                        // freeze that unproven value into the callable result.
                        inner.insert(name, if by_ref { PhpType::Mixed } else { ty });
                    }
                }
                inner
            }
            _ => Env::default(),
        };
        if is_static {
            inner.remove("this");
        } else if let Some(this) = env.get("this") {
            inner.insert("this".into(), this.clone());
        }
        let saved_returns = std::mem::take(&mut self.out.returns);
        let saved_aliases = self.symbol_aliases;
        let saved_edges = self.abrupt.len();
        let inferred = self.function_with_context(&function, inner, expected);
        let names = self.function_names(node);
        let doc = doc_comment(node).map(|d| phpdoc::parse(d.text(), &names));
        let return_type = function
            .return_type()
            .map(|t| self.resolve_relative(&declared_type(&t, &names)))
            .or_else(|| doc.as_ref().and_then(|d| d.return_type.clone()))
            .unwrap_or(inferred);
        let params = function
            .params()
            .map(|p| {
                let mut ty = p
                    .variable()
                    .and_then(|v| {
                        v.parent().and_then(|parent| {
                            self.out
                                .exprs
                                .get(&(v.text_range(), parent.kind().raw()))
                                .cloned()
                        })
                    })
                    .unwrap_or(PhpType::Mixed);
                if p.is_variadic() {
                    if let PhpType::Array { value, .. } = ty {
                        ty = *value;
                    }
                }
                CallableParameter {
                    name: p.name(),
                    ty,
                    optional: p.default().is_some() || p.is_variadic(),
                    variadic: p.is_variadic(),
                    by_ref: p.by_ref(),
                }
            })
            .collect();
        self.abrupt.truncate(saved_edges);
        self.symbol_aliases = saved_aliases;
        self.out.returns = saved_returns;
        let signature = PhpType::CallableSignature(Box::new(CallableSignature {
            native_params: super::super::call_coercion::native_parameters(&function, &names),
            params,
            return_type: Box::new(return_type),
            is_closure: true,
            by_ref: crate::php::signature::returns_by_reference(node),
            defaults: function
                .params()
                .map(|parameter| {
                    parameter.default().map(|value| {
                        self.db.evaluate_constant_expression(
                            value.syntax(),
                            &names,
                            &super::super::types::DependentContext {
                                receiver: self.class.as_ref().map(|class| class.self_type()),
                                lexical_class: self.class.as_ref().map(|class| class.fqn.clone()),
                                ..Default::default()
                            },
                        )
                    })
                })
                .collect(),
            templates: doc.map(|d| d.template_declarations).unwrap_or_default(),
        }));
        self.db.evaluate_dependent_type(
            &signature,
            &super::super::types::DependentContext {
                receiver: self.class.as_ref().map(|c| c.self_type()),
                lexical_class: self.class.as_ref().map(|c| c.fqn.clone()),
                preserve_unbound: true,
                ..Default::default()
            },
        )
    }
    pub(super) fn first_class_callable(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        if let Some(receiver) = node.first_child() {
            match kind(node) {
                Some(N::MethodCall) => {
                    if self.expr(&receiver, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                Some(N::StaticCall) => {
                    if self.class_part(&receiver, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                Some(N::NullsafeMethodCall) => return PhpType::Mixed, // illegal PHP first-class nullsafe syntax
                Some(N::FuncCall) if kind(&receiver) != Some(N::Name) => {
                    let value = self.expr(&receiver, env);
                    if value == PhpType::Never {
                        return PhpType::Never;
                    }
                    if let PhpType::CallableSignature(mut signature) = value {
                        signature.is_closure = true;
                        return PhpType::CallableSignature(signature);
                    }
                }
                _ => {}
            }
        }
        let unit = super::super::query::Unit {
            types: self.out.clone(),
            class: self.class.clone(),
            names: self.names.clone(),
        };
        let Some(callee) = super::super::signature::callee_of(self.db, &unit, node) else {
            return PhpType::named("Closure");
        };
        let receiver = node.first_child().and_then(|receiver| {
            if kind(node) == Some(N::StaticCall) {
                super::super::signature::static_receiver(&unit, &receiver)
            } else {
                self.out.type_of(&receiver).cloned()
            }
        });
        let mut signature =
            super::super::signature::callable_contract(self.db, &callee, receiver.as_ref(), true);
        if signature.return_type.is_mixed() && signature.templates.is_empty() {
            if let Some(location) = &callee.location {
                let owner = self.db.file_model(&location.path).and_then(|model| {
                    model
                        .classes
                        .iter()
                        .chain(&model.anonymous_classes)
                        .find(|class| {
                            class
                                .methods
                                .iter()
                                .any(|method| method.location == *location)
                        })
                        .cloned()
                });
                let fixed = matches!(receiver.as_ref(), Some(PhpType::AnonymousClass(_)))
                    || kind(node) == Some(N::FuncCall)
                        && node
                            .first_child()
                            .is_some_and(|n| kind(&n) == Some(N::Name))
                    || owner.as_ref().is_some_and(|class| {
                        class.is_final
                            || class.methods.iter().any(|method| {
                                method.location == *location
                                    && (method.is_final
                                        || method.visibility
                                            == crate::php::model::Visibility::Private)
                            })
                    });
                if fixed {
                    signature.return_type =
                        Box::new(self.inferred_function_return(location, owner, receiver.as_ref()));
                }
            }
        }
        PhpType::CallableSignature(Box::new(signature))
    }
    pub(super) fn invalidate_callable_references(
        &self,
        ty: &PhpType,
        call: &PhpSyntaxNode,
        env: &mut Env,
    ) {
        let Some(list) = call.children().find_map(ast::ArgList::cast) else {
            return;
        };
        for alternative in ty.members() {
            let Some(signature) = alternative.callable_signature() else {
                continue;
            };
            for (index, argument) in list.args().enumerate() {
                let parameter = if let Some(name) = argument.name() {
                    signature
                        .params
                        .iter()
                        .find(|p| p.name.as_deref() == Some(name.name().as_str()))
                } else {
                    signature
                        .params
                        .get(index)
                        .or_else(|| signature.params.last().filter(|p| p.variadic))
                };
                if parameter.is_some_and(|p| p.by_ref) {
                    if let Some(value) = argument.value() {
                        if let Some(places) = self.variable_places(value.syntax(), env) {
                            for place in places {
                                env.invalidate_place(&place);
                            }
                        } else {
                            env.unknown_binding();
                        }
                    }
                }
            }
        }
    }
    pub(super) fn invoke_callable(
        &self,
        ty: &PhpType,
        call: &PhpSyntaxNode,
        args: &[PhpType],
    ) -> PhpType {
        match ty {
            PhpType::CallableSignature(signature) => {
                let context =
                    super::super::signature::callable_call_context(self.db, signature, call, args);
                self.db
                    .evaluate_dependent_type(&signature.return_type, &context)
                    .erase_templates()
            }
            PhpType::Union(alternatives) => PhpType::union(
                alternatives
                    .iter()
                    .map(|t| self.invoke_callable(t, call, args)),
            ),
            _ => PhpType::Mixed,
        }
    }
    pub(super) fn refine_callback_args(
        &mut self,
        call: &PhpSyntaxNode,
        env: &mut Env,
        params: &[ParamInfo],
        bindings: &[(String, PhpType)],
        args: &mut [PhpType],
    ) {
        let inferred = bindings
            .iter()
            .filter(|(_, ty)| ty.is_known())
            .cloned()
            .collect::<Vec<_>>();
        let Some(list) = call.children().find_map(ast::ArgList::cast) else {
            return;
        };
        for (index, argument) in list.args().enumerate() {
            let parameter = if let Some(name) = argument.name() {
                params.iter().find(|p| p.name == name.name())
            } else {
                params.get(index)
            };
            let Some(parameter) = parameter else { continue };
            let wanted = parameter.ty.substitute(Some(&PhpType::SelfType), &inferred);
            // `(callable(V, K): bool)|null` and `callable|string` unions still
            // carry one callable contract for the closure argument.
            let expected = match wanted.callable_signature() {
                Some(expected) => expected,
                None => match &wanted {
                    PhpType::Union(items) => {
                        let mut callables = items.iter().filter_map(PhpType::callable_signature);
                        match (callables.next(), callables.next()) {
                            (Some(expected), None) => expected,
                            _ => continue,
                        }
                    }
                    _ => continue,
                },
            };
            let Some(value) = argument.value() else {
                continue;
            };
            let mut node = value.syntax().clone();
            while kind(&node) == Some(N::ParenExpr) {
                let Some(child) = node.first_child() else {
                    break;
                };
                node = child;
            }
            if matches!(kind(&node), Some(N::Closure | N::ArrowFunction)) {
                // The contextual pass supersedes the context-free one: its
                // parameter and body types replace the earlier `mixed` records
                // instead of widening them.
                let range = node.text_range();
                self.out
                    .exprs
                    .retain(|(key, _), _| !range.contains_range(*key));
                let ty = self.closure_type(&node, env, Some(expected));
                self.record_type((node.text_range(), node.kind().raw()), ty.clone());
                if let Some(argument) = args.get_mut(index) {
                    *argument = ty;
                }
            }
        }
    }
}
pub(crate) fn collect_templates(ty: &PhpType, out: &mut Vec<String>) {
    match ty {
        PhpType::Collection(facts) => {
            collect_templates(&facts.array, out);
            if let Some((k, v)) = &facts.tail {
                collect_templates(k, out);
                collect_templates(v, out);
            }
        }
        PhpType::Dependent(operator) => {
            for operand in operator.operands() {
                collect_templates(operand, out);
            }
        }
        PhpType::Template(name) => {
            if !out.contains(name) {
                out.push(name.clone());
            }
        }
        PhpType::CallableSignature(signature) => {
            for p in &signature.params {
                collect_templates(&p.ty, out);
            }
            collect_templates(&signature.return_type, out);
        }
        PhpType::Array { key, value } | PhpType::Iterable { key, value } => {
            collect_templates(key, out);
            collect_templates(value, out);
        }
        PhpType::Named { args, .. } | PhpType::Union(args) | PhpType::Intersection(args) => {
            for t in args {
                collect_templates(t, out);
            }
        }
        PhpType::Shape(fields) | PhpType::ObjectShape(fields) => {
            for (_, t, _) in fields {
                collect_templates(t, out);
            }
        }
        PhpType::ClassString(Some(t)) => collect_templates(t, out),
        _ => {}
    }
}
