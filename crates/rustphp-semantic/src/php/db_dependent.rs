//! Bounded evaluation of dependent PHPDoc against the current indexed snapshot.
use super::*;
use crate::php::{
    model::{ParamInfo, Visibility},
    names::{NameContext, NameRole},
    signature::CallParameterContext,
    types::{scalar_compatible, scalar_disjoint, DependentContext, DependentType},
};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
use std::collections::HashSet;
const STEPS: usize = 8192;
struct Evaluation<'a> {
    db: &'a PhpDb,
    steps: usize,
    files: HashSet<PathBuf>,
    bytes: usize,
    active: HashSet<Location>,
}
impl PhpDb {
    pub fn evaluate_dependent_type(&self, ty: &PhpType, context: &DependentContext) -> PhpType {
        Evaluation {
            db: self,
            steps: 0,
            files: HashSet::new(),
            bytes: 0,
            active: HashSet::new(),
        }
        .ty(ty, context, 0)
    }
    pub fn evaluate_constant_value(
        &self,
        location: &Location,
        lexical_class: Option<&str>,
    ) -> PhpType {
        let context = DependentContext {
            lexical_class: lexical_class.map(str::to_owned),
            ..Default::default()
        };
        Evaluation {
            db: self,
            steps: 0,
            files: HashSet::new(),
            bytes: 0,
            active: HashSet::new(),
        }
        .constant_value(location, lexical_class, &context, 0)
    }
    pub fn evaluate_constant_expression(
        &self,
        node: &PhpSyntaxNode,
        names: &NameContext,
        context: &DependentContext,
    ) -> PhpType {
        Evaluation {
            db: self,
            steps: 0,
            files: HashSet::new(),
            bytes: 0,
            active: HashSet::new(),
        }
        .expression(node, names, context, 0)
    }
    pub fn dependent_parameter_defaults(
        &self,
        origin: Option<&Location>,
        receiver: Option<&PhpType>,
        params: &[ParamInfo],
    ) -> Vec<Option<PhpType>> {
        let context = self.dependent_context(origin, receiver);
        let names = origin
            .and_then(|origin| {
                self.parse(&origin.path)
                    .map(|parse| NameContext::at(&parse.syntax_node(), origin.range.start()))
            })
            .unwrap_or_default();
        params
            .iter()
            .take(256)
            .map(|param| {
                param.default.as_ref().map(|default| {
                    let source = format!("<?php {default};");
                    let parse = rustphp_syntax::php::parse(&source);
                    parse
                        .syntax_node()
                        .descendants()
                        .find(|n| n.kind().node() == Some(N::ExprStmt))
                        .and_then(|n| n.children().find_map(ast::Expr::cast))
                        .map_or(PhpType::Mixed, |expression| {
                            self.evaluate_constant_expression(expression.syntax(), &names, &context)
                        })
                })
            })
            .collect()
    }
    pub fn dependent_context(
        &self,
        origin: Option<&Location>,
        receiver: Option<&PhpType>,
    ) -> DependentContext {
        let mut context = DependentContext {
            receiver: receiver.cloned(),
            origin: origin.cloned(),
            ..Default::default()
        };
        let owner = origin.and_then(|origin| {
            self.file_model(&origin.path).and_then(|model| {
                model
                    .classes
                    .iter()
                    .find(|class| {
                        class
                            .methods
                            .iter()
                            .any(|method| method.location == *origin)
                    })
                    .cloned()
            })
        });
        context.lexical_class = owner.as_ref().map(|class| class.fqn.clone());
        if let (Some(owner), Some(receiver)) = (owner, receiver) {
            let bindings = self
                .hierarchy(receiver)
                .into_iter()
                .filter(|(class, _)| class.fqn.eq_ignore_ascii_case(&owner.fqn))
                .map(|(_, bindings)| bindings)
                .collect::<Vec<_>>();
            if let Some(first) = bindings
                .first()
                .filter(|first| bindings.iter().all(|next| next == *first))
            {
                context.bindings = first.clone();
                if let Some(method) = owner
                    .methods
                    .iter()
                    .find(|method| Some(&method.location) == origin)
                {
                    context
                        .bindings
                        .retain(|(name, _)| !method.templates.contains(name));
                }
            }
            if owner.kind == ClassKind::Trait {
                context.lexical_class = self
                    .hierarchy(receiver)
                    .iter()
                    .filter(|(class, _)| matches!(class.kind, ClassKind::Class | ClassKind::Enum))
                    .find(|(class, _)| {
                        class.traits.iter().any(|name| {
                            self.hierarchy(&PhpType::named(name))
                                .iter()
                                .any(|(class, _)| class.fqn == owner.fqn)
                        })
                    })
                    .map(|(class, _)| class.fqn.clone());
            }
        }
        context
    }
    pub fn dependent_call_context_at(
        &self,
        origin: &Location,
        receiver: Option<&PhpType>,
        call: &PhpSyntaxNode,
        args: &[PhpType],
    ) -> DependentContext {
        if let Some(model) = self.file_model(&origin.path) {
            if let Some(function) = model
                .functions
                .iter()
                .find(|function| function.location == *origin)
            {
                return self.dependent_call_context(
                    Some(origin),
                    receiver,
                    &function.params,
                    &function.templates,
                    call,
                    args,
                );
            }
            if let Some(method) = model
                .classes
                .iter()
                .flat_map(|class| &class.methods)
                .find(|method| method.location == *origin)
            {
                return self.dependent_call_context(
                    Some(origin),
                    receiver,
                    &method.params,
                    &method.templates,
                    call,
                    args,
                );
            }
        }
        self.dependent_context(Some(origin), receiver)
    }
    /// Actual arguments have priority over declared parameter types. Defaults
    /// are interpreted as bounded constant expressions in their original file.
    pub fn dependent_call_context(
        &self,
        origin: Option<&Location>,
        receiver: Option<&PhpType>,
        params: &[ParamInfo],
        templates: &[String],
        call: &PhpSyntaxNode,
        args: &[PhpType],
    ) -> DependentContext {
        let native = self.dependent_native_parameters(origin, params);
        self.dependent_call_context_with_native(
            origin,
            receiver,
            CallParameterContext {
                params,
                templates,
                native: &native,
                defaults: &[],
                declarations: &[],
            },
            call,
            args,
        )
    }
    pub(crate) fn dependent_call_context_with_native(
        &self,
        origin: Option<&Location>,
        receiver: Option<&PhpType>,
        parameters: CallParameterContext<'_>,
        call: &PhpSyntaxNode,
        args: &[PhpType],
    ) -> DependentContext {
        let CallParameterContext {
            params,
            templates,
            native,
            defaults,
            declarations: value_declarations,
        } = parameters;
        let mut context = self.dependent_context(origin, receiver);
        // Method-local templates shadow class templates. Class arguments are
        // receiver contracts, never inferred afresh from a conflicting input.
        context
            .bindings
            .retain(|(name, _)| !templates.contains(name));
        let strict = crate::php::call_coercion::strict_call(call);
        let mut converted_args = args.to_vec();
        let mut values: Vec<Option<PhpType>> = vec![None; params.len()];
        let mut variadic: Vec<Vec<(String, PhpType, bool)>> = vec![Vec::new(); params.len()];
        let mut position = 0;
        let mut spread = false;
        if let Some(list) = call.children().find_map(ast::ArgList::cast) {
            for (arg_index, (argument, value)) in list.args().zip(args).enumerate() {
                if argument.is_spread() {
                    spread = true;
                    continue;
                }
                let name = argument.name().map(|name| name.name());
                let index = if let Some(name) = &name {
                    params
                        .iter()
                        .position(|p| p.name == *name)
                        .or_else(|| params.iter().position(|p| p.variadic))
                } else {
                    let index = (position < params.len())
                        .then_some(position)
                        .or_else(|| params.iter().position(|p| p.variadic));
                    if !index.is_some_and(|index| params[index].variadic) {
                        position += 1
                    }
                    index
                };
                if let Some(index) = index {
                    let documented = if params[index].variadic {
                        match &params[index].ty {
                            PhpType::Array { value, .. } => value.as_ref(),
                            t => t,
                        }
                    } else {
                        &params[index].ty
                    };
                    let value = crate::php::call_coercion::argument(
                        value,
                        native.get(index).and_then(Option::as_ref),
                        documented,
                        strict,
                    );
                    converted_args[arg_index] = value.clone();
                    if params[index].variadic {
                        let key = name.unwrap_or_else(|| variadic[index].len().to_string());
                        variadic[index].push((key, value.clone(), false));
                    } else {
                        values[index] = Some(value.clone());
                    }
                }
            }
        }
        let names = origin
            .and_then(|origin| {
                self.parse(&origin.path)
                    .map(|parse| NameContext::at(&parse.syntax_node(), origin.range.start()))
            })
            .unwrap_or_default();
        let supplied = values.iter().map(Option::is_some).collect::<Vec<_>>();
        for (index, param) in params.iter().enumerate() {
            let value = if param.variadic {
                if spread {
                    PhpType::mixed_array()
                } else {
                    PhpType::Shape(std::mem::take(&mut variadic[index]))
                }
            } else if let Some(value) = values[index].take() {
                value
            } else if spread {
                PhpType::Mixed
            } else if let Some(Some(default)) = defaults.get(index) {
                default.clone()
            } else if let Some(default) = &param.default {
                let source = format!("<?php {default};");
                let parse = rustphp_syntax::php::parse(&source);
                let expression = parse
                    .syntax_node()
                    .descendants()
                    .find(|n| n.kind().node() == Some(N::ExprStmt))
                    .and_then(|n| n.children().find_map(ast::Expr::cast));
                expression.map_or(PhpType::Mixed, |expression| {
                    Evaluation {
                        db: self,
                        steps: 0,
                        files: HashSet::new(),
                        bytes: 0,
                        active: HashSet::new(),
                    }
                    .expression(expression.syntax(), &names, &context, 0)
                })
            } else {
                PhpType::Mixed
            };
            let value = if !param.variadic && !supplied[index] && !spread {
                // An integer default on native float is converted even in a
                // strict caller; invalid scalar defaults are never invented.
                crate::php::call_coercion::argument(
                    &value,
                    native.get(index).and_then(Option::as_ref),
                    &param.ty,
                    true,
                )
            } else {
                value
            };
            context.parameters.push((param.name.clone(), value));
        }
        context
            .bindings
            .extend(crate::php::infer::template_calls::call_bindings(
                templates,
                params,
                call,
                &converted_args,
            ));
        let declarations = origin
            .map(|origin| self.call_template_declarations(origin, receiver))
            .unwrap_or_default();
        if !spread {
            for (index, param) in params.iter().enumerate() {
                if !supplied[index]
                    && !param.variadic
                    && (param.default.is_some() || defaults.get(index).is_some_and(Option::is_some))
                {
                    if let Some((_, value)) = context
                        .parameters
                        .iter()
                        .find(|(name, _)| *name == param.name)
                    {
                        // `$default = null` widened the documented `T` to
                        // `T|null`; the omitted argument binds `T` to null
                        // itself rather than being stripped as a nullable,
                        // unless the template declares its own default.
                        let null_default = matches!(value, PhpType::Null);
                        let documented = if null_default {
                            param.ty.without_null()
                        } else {
                            param.ty.clone()
                        };
                        for (name, ty) in crate::php::infer::bind_templates(
                            templates,
                            std::iter::once(&documented),
                            std::slice::from_ref(value),
                        ) {
                            let declared_default = declarations
                                .iter()
                                .chain(value_declarations)
                                .any(|d| d.name == name && d.default.is_some());
                            if !(null_default && declared_default)
                                && !context.bindings.iter().any(|(bound, _)| *bound == name)
                            {
                                context.bindings.push((name, ty));
                            }
                        }
                    }
                }
            }
        }
        let mut symbolic = context.clone();
        symbolic.preserve_unbound = true;
        let declarations = declarations
            .into_iter()
            .map(|declaration| crate::php::phpdoc::TemplateDeclaration {
                name: declaration.name,
                variance: declaration.variance,
                bound: declaration
                    .bound
                    .map(|t| self.evaluate_dependent_type(&t, &symbolic)),
                default: declaration
                    .default
                    .map(|t| self.evaluate_dependent_type(&t, &symbolic)),
            })
            .collect::<Vec<_>>();
        context.bindings = crate::php::phpdoc::complete_template_bindings(
            &declarations,
            &context.bindings,
            |value, bound| self.template_default_compatible(value, bound),
        );
        context
    }
}
impl Evaluation<'_> {
    fn step(&mut self, depth: usize) -> bool {
        self.steps += 1;
        self.steps <= STEPS && depth <= 64
    }
    fn ty(&mut self, ty: &PhpType, context: &DependentContext, depth: usize) -> PhpType {
        if !self.step(depth) {
            return PhpType::Mixed;
        }
        use PhpType as P;
        match ty {
            P::Template(name) => match context.bindings.iter().find(|(n, _)| n == name) {
                Some((_, value)) if value != ty => self.ty(value, context, depth + 1),
                _ => {
                    if context.preserve_unbound {
                        ty.clone()
                    } else {
                        P::Mixed
                    }
                }
            },
            P::SelfType | P::Static => context.receiver.clone().unwrap_or_else(|| {
                if context.preserve_unbound {
                    ty.clone()
                } else {
                    P::Mixed
                }
            }),
            P::Parent => context
                .lexical_class
                .as_deref()
                .and_then(|name| self.db.class(name))
                .and_then(|class| class.parent.clone())
                .map_or(P::Mixed, P::named),
            P::Dependent(operator) => {
                if let DependentType::Parameter(name) = operator.as_ref() {
                    return context
                        .parameters
                        .iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, value)| value.clone())
                        .unwrap_or_else(|| {
                            if context.preserve_unbound {
                                ty.clone()
                            } else {
                                P::Mixed
                            }
                        });
                }
                if let DependentType::ClassConstant { class, member } = operator.as_ref() {
                    return crate::php::types::float_doc_constraint(&self.class_constant(
                        class,
                        member,
                        context,
                        depth + 1,
                    ));
                }
                if let DependentType::Opaque { .. } = operator.as_ref() {
                    return ty.clone();
                }
                let mapped = match operator.as_ref() {
                    DependentType::Instance { receiver, args } => DependentType::Instance {
                        receiver: self.ty(receiver, context, depth + 1),
                        args: args
                            .iter()
                            .map(|argument| self.ty(argument, context, depth + 1))
                            .collect(),
                    },
                    DependentType::KeyOf(value) => {
                        DependentType::KeyOf(self.ty(value, context, depth + 1))
                    }
                    DependentType::ValueOf(value) => {
                        DependentType::ValueOf(self.ty(value, context, depth + 1))
                    }
                    DependentType::Offset { container, key } => DependentType::Offset {
                        container: self.ty(container, context, depth + 1),
                        key: self.ty(key, context, depth + 1),
                    },
                    DependentType::Conditional {
                        subject,
                        target,
                        then_type,
                        else_type,
                        negated,
                    } => {
                        let raw_subject = subject.clone();
                        let subject = self.ty(subject, context, depth + 1);
                        let target = self.ty(target, context, depth + 1);
                        if context.preserve_unbound
                            && (subject.has_unbound_dependent() || target.has_unbound_dependent())
                        {
                            return P::dependent(DependentType::Conditional {
                                subject,
                                target,
                                then_type: then_type.clone(),
                                else_type: else_type.clone(),
                                negated: *negated,
                            });
                        }
                        let values = subject
                            .members()
                            .into_iter()
                            .map(|member| {
                                let mut branch_context = context.clone();
                                if let P::Template(name) = &raw_subject {
                                    branch_context.bindings.retain(|(n, _)| n != name);
                                    branch_context.bindings.push((name.clone(), member.clone()));
                                }
                                if let P::Dependent(operator) = &raw_subject {
                                    if let DependentType::Parameter(name) = operator.as_ref() {
                                        branch_context.parameters.retain(|(n, _)| n != name);
                                        branch_context
                                            .parameters
                                            .push((name.clone(), member.clone()));
                                    }
                                }
                                let yes = crate::php::types::replace_type(
                                    then_type,
                                    &raw_subject,
                                    member,
                                );
                                let yes = crate::php::types::replace_type(&yes, &subject, member);
                                let no = crate::php::types::replace_type(
                                    else_type,
                                    &raw_subject,
                                    member,
                                );
                                let no = crate::php::types::replace_type(&no, &subject, member);
                                match self.relation(member, &target, depth + 1) {
                                    Some(result) => self.ty(
                                        if result ^ *negated { &yes } else { &no },
                                        &branch_context,
                                        depth + 1,
                                    ),
                                    None => P::union([
                                        self.ty(&yes, &branch_context, depth + 1),
                                        self.ty(&no, &branch_context, depth + 1),
                                    ]),
                                }
                            })
                            .collect::<Vec<_>>();
                        return P::union(values);
                    }
                    _ => return P::Mixed,
                };
                if let DependentType::ValueOf(P::Union(items)) = &mapped {
                    return P::union(items.iter().map(|item| {
                        self.ty(
                            &P::dependent(DependentType::ValueOf(item.clone())),
                            context,
                            depth + 1,
                        )
                    }));
                }
                if let DependentType::ValueOf(P::EnumCase { fqn, case }) = &mapped {
                    if let Some(class) = self.db.class(fqn) {
                        if class.kind == ClassKind::Enum && class.backing.is_some() {
                            if let Some(constant) = class
                                .constants
                                .iter()
                                .find(|c| c.is_case && c.name == *case)
                            {
                                return self.constant_value(
                                    &constant.location,
                                    Some(&class.fqn),
                                    context,
                                    depth + 1,
                                );
                            }
                        }
                    }
                    return P::Mixed;
                }
                if let DependentType::ValueOf(P::Named { fqn, .. }) = &mapped {
                    if let Some(class) = self.db.class(fqn) {
                        if class.kind == ClassKind::Enum && class.backing.is_some() {
                            if class.constants.iter().filter(|c| c.is_case).count() > 256 {
                                return P::Mixed;
                            }
                            let mut values = Vec::new();
                            for case in class.constants.iter().filter(|c| c.is_case).take(256) {
                                values.push(self.constant_value(
                                    &case.location,
                                    Some(&class.fqn),
                                    context,
                                    depth + 1,
                                ));
                            }
                            return P::union(values);
                        }
                    }
                }
                mapped.reduce().unwrap_or_else(|| {
                    if context.preserve_unbound
                        && mapped.operands().iter().any(|t| t.has_unbound_dependent())
                    {
                        P::dependent(mapped)
                    } else {
                        P::Mixed
                    }
                })
            }
            P::Collection(facts) => {
                let mut mapped = (**facts).clone();
                mapped.array = Box::new(self.ty(&facts.array, context, depth + 1));
                mapped.tail = facts.tail.as_ref().map(|(k, v)| {
                    (
                        self.ty(k, context, depth + 1),
                        self.ty(v, context, depth + 1),
                    )
                });
                mapped.into_type()
            }
            P::Array { key, value } => P::array(
                self.ty(key, context, depth + 1),
                self.ty(value, context, depth + 1),
            ),
            P::Iterable { key, value } => P::Iterable {
                key: Box::new(self.ty(key, context, depth + 1)),
                value: Box::new(self.ty(value, context, depth + 1)),
            },
            P::Shape(fields) | P::ObjectShape(fields) => {
                if fields.len() > 256 {
                    return if matches!(ty, P::Shape(_)) {
                        P::mixed_array()
                    } else {
                        P::Object
                    };
                }
                let values = fields
                    .iter()
                    .take(256)
                    .map(|(name, value, optional)| {
                        (name.clone(), self.ty(value, context, depth + 1), *optional)
                    })
                    .collect();
                if matches!(ty, P::Shape(_)) {
                    P::Shape(values)
                } else {
                    P::ObjectShape(values)
                }
            }
            P::Named { fqn, args } => P::Named {
                fqn: fqn.clone(),
                args: args
                    .iter()
                    .map(|t| self.ty(t, context, depth + 1))
                    .collect(),
            },
            P::ClassString(Some(inner)) => {
                P::ClassString(Some(Box::new(self.ty(inner, context, depth + 1))))
            }
            P::Union(items) => P::union(items.iter().map(|t| self.ty(t, context, depth + 1))),
            P::Intersection(items) => P::Intersection(
                items
                    .iter()
                    .map(|t| self.ty(t, context, depth + 1))
                    .collect(),
            ),
            P::CallableSignature(signature) => {
                let mut signature = (**signature).clone();
                let mut inner = context.clone();
                inner
                    .bindings
                    .retain(|(name, _)| !signature.templates.iter().any(|t| t.name == *name));
                inner.parameters.retain(|(name, _)| {
                    !signature
                        .params
                        .iter()
                        .any(|p| p.name.as_deref() == Some(name))
                });
                inner.preserve_unbound = true;
                for parameter in &mut signature.params {
                    parameter.ty = self.ty(&parameter.ty, &inner, depth + 1)
                }
                signature.return_type =
                    Box::new(self.ty(&signature.return_type, &inner, depth + 1));
                for value in signature.defaults.iter_mut().flatten() {
                    *value = self.ty(value, &inner, depth + 1);
                }
                for declaration in &mut signature.templates {
                    declaration.bound = declaration
                        .bound
                        .as_ref()
                        .map(|t| self.ty(t, &inner, depth + 1));
                    declaration.default = declaration
                        .default
                        .as_ref()
                        .map(|t| self.ty(t, &inner, depth + 1));
                }
                P::CallableSignature(Box::new(signature))
            }
            _ => ty.clone(),
        }
    }
    fn relation(&mut self, value: &PhpType, target: &PhpType, depth: usize) -> Option<bool> {
        if !self.step(depth) {
            return None;
        }
        use PhpType as P;
        if let Some(result) = self.db.enum_case_compatible(value, target) {
            return Some(result);
        }
        if matches!(target, P::Mixed) {
            return Some(true);
        }
        if value.collection_view().is_some() && target.collection_view().is_some() {
            return crate::php::types::collection_compatible(value, target, |v, t| {
                self.relation(v, t, depth + 1)
            });
        }
        if matches!(value, P::Mixed | P::Template(_) | P::Dependent(_))
            || matches!(target, P::Dependent(_) | P::Template(_))
        {
            return None;
        }
        if value == target || matches!(target, P::Mixed) {
            return Some(true);
        }
        if let P::Union(items) = target {
            let mut unknown = false;
            for item in items {
                match self.relation(value, item, depth + 1) {
                    Some(true) => return Some(true),
                    None => unknown = true,
                    _ => {}
                }
            }
            return if unknown { None } else { Some(false) };
        }
        if let P::Intersection(items) = target {
            let mut unknown = false;
            for item in items {
                match self.relation(value, item, depth + 1) {
                    Some(false) => return Some(false),
                    None => unknown = true,
                    _ => {}
                }
            }
            return if unknown { None } else { Some(true) };
        }
        if matches!((value, target), (P::Bool, P::True | P::False)) {
            return None;
        }
        if value.integer_bounds().is_some() && matches!(target.base_type(), P::Float)
            || matches!(value.base_type(), P::Float) && target.integer_bounds().is_some()
        {
            return Some(false);
        }
        if scalar_compatible(value, target) == Some(true) {
            return Some(true);
        }
        if scalar_disjoint(value, target) == Some(true) {
            return Some(false);
        }
        if matches!(value, P::AnonymousClass(_)) || matches!(target, P::AnonymousClass(_)) {
            return self.db.generic_compatible(value, target);
        }
        if matches!((value, target), (P::Named { .. }, P::Named { .. }))
            && self.db.generic_compatible(value, target) == Some(true)
        {
            return Some(true);
        }
        match (value, target) {
            (P::Null, _) | (_, P::Null) => Some(false),
            (P::Named { .. } | P::ObjectShape(_) | P::CallableSignature(_), P::Object) => {
                Some(true)
            }
            (
                P::Shape(fields),
                P::Array {
                    key,
                    value: expected,
                },
            ) => {
                let mut unknown = false;
                for (name, value, optional) in fields {
                    for relation in [
                        self.relation(&crate::php::types::shape_key(name), key, depth + 1),
                        self.relation(value, expected, depth + 1),
                    ] {
                        match relation {
                            Some(false) if !optional => return Some(false),
                            Some(true) => {}
                            _ => unknown = true,
                        }
                    }
                }
                if unknown {
                    None
                } else {
                    Some(true)
                }
            }
            (
                P::Array { key, value },
                P::Array {
                    key: expected_key,
                    value: expected,
                },
            ) => {
                if self.relation(key, expected_key, depth + 1) == Some(true)
                    && self.relation(value, expected, depth + 1) == Some(true)
                {
                    Some(true)
                } else {
                    None
                }
            }
            (P::Shape(fields), P::Shape(required)) => {
                let mut unknown = fields
                    .iter()
                    .any(|(name, _, _)| !required.iter().any(|(key, _, _)| key == name));
                for (name, wanted, optional) in required {
                    match fields.iter().find(|(key, _, _)| key == name) {
                        None if !optional => return Some(false),
                        None => {}
                        Some((_, value, absent)) => {
                            if *absent && !*optional {
                                unknown = true
                            }
                            match self.relation(value, wanted, depth + 1) {
                                Some(false) if !absent => return Some(false),
                                Some(true) => {}
                                _ => unknown = true,
                            }
                        }
                    }
                }
                if unknown {
                    None
                } else {
                    Some(true)
                }
            }
            (P::CallableSignature(value), P::CallableSignature(target)) => {
                crate::php::types::callable_compatible(value, target, |value, target| {
                    self.relation(value, target, depth + 1)
                })
            }
            (P::Array { .. } | P::Shape(_), P::Object | P::Named { .. }) => Some(false),
            (P::CallableSignature(_), P::Callable) => Some(true),
            (P::CallableSignature(signature), P::Named { fqn, .. })
                if fqn.eq_ignore_ascii_case("Closure") =>
            {
                Some(signature.is_closure)
            }
            (
                P::Named { fqn: a, .. },
                P::Named {
                    fqn: b,
                    args: expected_args,
                },
            ) => {
                let a = self.db.class(a)?;
                let b = self.db.class(b)?;
                if a.kind == ClassKind::Trait || b.kind == ClassKind::Trait {
                    return None;
                }
                if self.db.is_subclass(&a.fqn, &b.fqn) {
                    if expected_args.is_empty() {
                        return Some(true);
                    }
                    let hierarchy = self.db.hierarchy(value);
                    let (_, bindings) = hierarchy.iter().find(|(class, _)| class.fqn == b.fqn)?;
                    return if expected_args.len() <= b.templates.len()
                        && expected_args
                            .iter()
                            .zip(&b.templates)
                            .all(|(expected, (name, _))| {
                                bindings
                                    .iter()
                                    .any(|(key, actual)| key == name && actual == expected)
                            })
                    {
                        Some(true)
                    } else {
                        None
                    };
                }
                if self.db.is_subclass(&b.fqn, &a.fqn) {
                    return None;
                }
                if a.is_final
                    || a.kind == ClassKind::Enum
                    || matches!(
                        (a.kind, b.kind),
                        (ClassKind::Class, ClassKind::Class) | (ClassKind::Class, ClassKind::Enum)
                    )
                {
                    Some(false)
                } else {
                    None
                }
            }
            (P::Named { fqn, .. }, P::Callable) => {
                let class = self.db.class(fqn)?;
                if self
                    .db
                    .member(value, MemberKind::Method, "__invoke")
                    .is_some()
                {
                    Some(true)
                } else if class.is_final || class.kind == ClassKind::Enum {
                    Some(false)
                } else {
                    None
                }
            }
            (P::StringLiteral(value), P::ClassString(bound)) => {
                let class = self.db.class(value)?;
                if let Some(bound) = bound {
                    self.relation(&P::named(&class.fqn), bound, depth + 1)
                } else {
                    Some(true)
                }
            }
            (P::ClassString(Some(value)), P::ClassString(Some(target))) => {
                self.relation(value, target, depth + 1)
            }
            (P::ClassString(_), P::ClassString(None) | P::String) => Some(true),
            _ => None,
        }
    }
    fn root(&mut self, path: &Path) -> Option<PhpSyntaxNode> {
        if !self.files.contains(path) {
            let text = self.db.text(path)?;
            if self.files.len() >= 32
                || text.len() > 1024 * 1024
                || self.bytes + text.len() > 8 * 1024 * 1024
            {
                return None;
            }
            self.bytes += text.len();
            self.files.insert(path.into());
        }
        self.db.parse(path).map(|p| p.syntax_node())
    }
    fn class_constant(
        &mut self,
        class: &PhpType,
        member: &str,
        context: &DependentContext,
        depth: usize,
    ) -> PhpType {
        let fqn = match class {
            PhpType::SelfType => context.lexical_class.clone(),
            PhpType::Parent => context
                .lexical_class
                .as_deref()
                .and_then(|name| self.db.class(name))
                .and_then(|c| c.parent.clone()),
            PhpType::Static => context
                .receiver
                .as_ref()
                .and_then(|ty| {
                    let names = ty.class_names();
                    if names.len() == 1 {
                        Some(names[0].to_string())
                    } else {
                        None
                    }
                })
                .filter(|name| {
                    self.db
                        .class(name)
                        .is_some_and(|class| class.is_final || class.kind == ClassKind::Enum)
                }),
            _ => self
                .ty(class, context, depth + 1)
                .class_names()
                .as_slice()
                .first()
                .map(|name| name.to_string()),
        };
        let Some(fqn) = fqn else {
            return if context.preserve_unbound && class.has_unbound_dependent() {
                PhpType::dependent(DependentType::ClassConstant {
                    class: class.clone(),
                    member: member.into(),
                })
            } else {
                PhpType::Mixed
            };
        };
        if member.eq_ignore_ascii_case("class") {
            return PhpType::ClassString(Some(Box::new(PhpType::named(fqn))));
        }
        let names = if let Some(prefix) = member.strip_suffix('*') {
            let Some(class) = self.db.class(&fqn) else {
                return PhpType::Mixed;
            };
            self.db
                .hierarchy(&class.self_type())
                .iter()
                .flat_map(|(class, _)| {
                    class
                        .constants
                        .iter()
                        .filter(|c| c.name.starts_with(prefix))
                        .map(|c| c.name.clone())
                        .collect::<Vec<_>>()
                })
                .take(257)
                .collect::<Vec<_>>()
        } else {
            vec![member.to_string()]
        };
        if names.len() > 256 {
            return PhpType::Mixed;
        }
        let mut values = Vec::new();
        for name in names {
            if !self.step(depth) {
                return PhpType::Mixed;
            }
            let Some(constant) = self
                .db
                .member(&PhpType::named(&fqn), MemberKind::Constant, &name)
            else {
                return PhpType::Mixed;
            };
            let accessible = match constant.visibility {
                Visibility::Public => true,
                Visibility::Private => {
                    context.lexical_class.as_deref() == Some(constant.class.fqn.as_str())
                }
                Visibility::Protected => context
                    .lexical_class
                    .as_deref()
                    .is_some_and(|class| self.db.is_subclass(class, &constant.class.fqn)),
            };
            if !accessible {
                return PhpType::Mixed;
            }
            if constant.kind == MemberKind::EnumCase {
                values.push(constant.ty);
            } else {
                values.push(self.constant_value(
                    &constant.location,
                    Some(&constant.class.fqn),
                    context,
                    depth + 1,
                ));
            }
        }
        if values.is_empty() {
            PhpType::Mixed
        } else {
            PhpType::union(values)
        }
    }
    fn constant_value(
        &mut self,
        location: &Location,
        owner: Option<&str>,
        context: &DependentContext,
        depth: usize,
    ) -> PhpType {
        if !self.step(depth) || !self.active.insert(location.clone()) {
            return PhpType::Mixed;
        }
        let result = (|| {
            let root = self.root(&location.path)?;
            let declaration = root
                .covering_element(location.range)
                .ancestors()
                .find(|n| matches!(n.kind().node(), Some(N::ConstItem | N::EnumCase)))?;
            let expression = declaration.children().find_map(ast::Expr::cast)?;
            let names = NameContext::at(&root, declaration.text_range().start());
            let mut lexical = context.clone();
            lexical.lexical_class = owner.map(str::to_owned);
            Some(self.expression(expression.syntax(), &names, &lexical, depth + 1))
        })();
        self.active.remove(location);
        result.unwrap_or(PhpType::Mixed)
    }
    fn expression(
        &mut self,
        node: &PhpSyntaxNode,
        names: &NameContext,
        context: &DependentContext,
        depth: usize,
    ) -> PhpType {
        if !self.step(depth) {
            return PhpType::Mixed;
        }
        match node.kind().node() {
            Some(N::ParenExpr) => node.children().next().map_or(PhpType::Mixed, |node| {
                self.expression(&node, names, context, depth + 1)
            }),
            Some(N::ClassConstFetch) => {
                let mut children = node.children();
                let Some(class) = children.next() else {
                    return PhpType::Mixed;
                };
                let Some(member) = children.next() else {
                    return PhpType::Mixed;
                };
                let written = class.text().to_string().trim().to_string();
                let class = match written.to_ascii_lowercase().as_str() {
                    "self" => PhpType::SelfType,
                    "parent" => PhpType::Parent,
                    "static" => PhpType::Static,
                    _ => PhpType::named(names.resolve_class_name(&written)),
                };
                self.class_constant(&class, member.text().to_string().trim(), context, depth + 1)
            }
            Some(N::ConstFetch) => {
                let written = node.text().to_string();
                let written = written.trim();
                match written.to_ascii_lowercase().as_str() {
                    "true" => PhpType::True,
                    "false" => PhpType::False,
                    "null" => PhpType::Null,
                    _ => self
                        .db
                        .first_constant(
                            &names.resolve_function_or_constant(written, NameRole::Constant),
                        )
                        .map_or(PhpType::Mixed, |constant| {
                            self.constant_value(&constant.location, None, context, depth + 1)
                        }),
                }
            }
            Some(N::BinaryExpr) => {
                let Some(expression) = ast::BinaryExpr::cast(node.clone()) else {
                    return PhpType::Mixed;
                };
                let left = expression.lhs().map_or(PhpType::Mixed, |e| {
                    self.expression(e.syntax(), names, context, depth + 1)
                });
                let right = expression.rhs().map_or(PhpType::Mixed, |e| {
                    self.expression(e.syntax(), names, context, depth + 1)
                });
                expression
                    .op()
                    .and_then(|op| {
                        crate::php::types::float_operation(&left, op.text(), &right).or_else(|| {
                            crate::php::infer::integer_arithmetic(&left, &right, op.kind().token()?)
                        })
                    })
                    .unwrap_or_else(|| {
                        ast::Expr::cast(node.clone())
                            .map_or(PhpType::Mixed, |e| model::literal_type(&e))
                    })
            }
            Some(N::ArrayExpr) => {
                let mut facts = crate::php::types::ArrayFacts::empty();
                for (index, item) in node.children().filter_map(ast::ArrayItem::cast).enumerate() {
                    if index >= 256 {
                        return PhpType::mixed_array();
                    }
                    let value = item.value().map_or(PhpType::Mixed, |value| {
                        self.expression(value.syntax(), names, context, depth + 1)
                    });
                    if item.is_spread() {
                        if let Some(other) = value.collection_view() {
                            facts = facts.spread(&other);
                        } else {
                            return PhpType::mixed_array();
                        }
                    } else {
                        let key = item
                            .key()
                            .map(|key| self.expression(key.syntax(), names, context, depth + 1));
                        facts = facts.write(key.as_ref(), value);
                    }
                }
                facts.into_type()
            }
            Some(N::PrefixExpr) => {
                let Some(expression) = ast::PrefixExpr::cast(node.clone()) else {
                    return PhpType::Mixed;
                };
                let value = expression.operand().map_or(PhpType::Mixed, |value| {
                    self.expression(value.syntax(), names, context, depth + 1)
                });
                match expression.op().and_then(|t| t.kind().token()) {
                    Some(rustphp_syntax::php::PhpTokenKind::Minus) => value.negate_integer(),
                    Some(rustphp_syntax::php::PhpTokenKind::Plus) => value,
                    _ => PhpType::Mixed,
                }
            }
            _ => ast::Expr::cast(node.clone()).map_or(PhpType::Mixed, |expression| {
                model::literal_type(&expression)
            }),
        }
    }
}
