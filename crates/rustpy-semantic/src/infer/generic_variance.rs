//! Automatic generic variance from maintained declaration/member contracts.
//! No program execution; opaque shapes and exhausted/cyclic proofs are invariant.
use super::*;

#[derive(Clone, Copy, Default)]
struct Polarity {
    positive: bool,
    negative: bool,
}
impl Polarity {
    fn unknown() -> Self {
        Self {
            positive: true,
            negative: true,
        }
    }
    fn merge(&mut self, other: Self) {
        self.positive |= other.positive;
        self.negative |= other.negative;
    }
    fn reverse(self) -> Self {
        Self {
            positive: self.negative,
            negative: self.positive,
        }
    }
    fn invariant(self) -> Self {
        Self {
            positive: self.positive || self.negative,
            negative: self.positive || self.negative,
        }
    }
    fn variance(self) -> Variance {
        match (self.positive, self.negative) {
            (true, false) | (false, false) => Variance::Covariant,
            (false, true) => Variance::Contravariant,
            _ => Variance::Invariant,
        }
    }
}
struct Budget {
    steps: usize,
    classes: FxHashSet<(ClassRef, SmolStr)>,
}
impl Budget {
    fn charge(&mut self) -> bool {
        if self.steps == 0 {
            false
        } else {
            self.steps -= 1;
            true
        }
    }
}
impl Inferer<'_> {
    pub(super) fn inferred_generic_variance(&self, class: &ClassRef, key: &str) -> Variance {
        self.class_usage(
            class,
            key,
            &mut Budget {
                steps: 512,
                classes: FxHashSet::default(),
            },
        )
        .variance()
    }
    fn class_usage(&self, class: &ClassRef, key: &str, budget: &mut Budget) -> Polarity {
        let identity = (class.clone(), SmolStr::new(key));
        if !budget.charge()
            || budget.classes.len() >= 32
            || !budget.classes.insert(identity.clone())
        {
            return Polarity::unknown();
        }
        let result = self
            .class_usage_inner(class, key, budget)
            .unwrap_or_else(Polarity::unknown);
        budget.classes.remove(&identity);
        result
    }
    fn class_usage_inner(
        &self,
        class: &ClassRef,
        key: &str,
        budget: &mut Budget,
    ) -> Option<Polarity> {
        let file = self.db.file(class.file)?;
        let definition = node_with_range(&file.parse.syntax_node(), class.range, |node| {
            node.kind() == SyntaxKind::CLASS_DEF
        })
        .and_then(ast::ClassDef::cast)?;
        let info = self.class_info(class)?;
        // Decorators/metaclass construction can replace a declaration/interface.
        if !info.decorators.is_empty() || !info.keywords.is_empty() {
            return None;
        }
        let defining = file.scopes.scope(info.scope).parent.unwrap_or(info.scope);
        let mut result = Polarity::default();
        // Evaluate base type arguments in the maintained annotation namespace,
        // preserving PEP695 keys, then compose the base's actual parameter variance.
        for base in definition.bases() {
            if !budget.charge() {
                return None;
            }
            let head = match &base {
                ast::Expr::Subscript(s) => s.object()?,
                _ => base.clone(),
            };
            if self.variance_marker(&file, defining, &head) {
                continue;
            }
            let ty = self.annotation_type_in_scope(&file, &base, defining);
            let Type::Instance(base_class, _) = &ty else {
                return None;
            };
            if base_class == class {
                return None;
            }
            result.merge(self.type_usage(&ty, key, budget));
        }
        let own_args = self.class_parameter_types(class);
        let receiver = Type::Instance(class.clone(), own_args);
        for member in info.members.values() {
            if !budget.charge() {
                return None;
            }
            if !matches!(member.kind, MemberKind::ClassVar | MemberKind::InstanceVar) {
                continue;
            }
            let ty = self.member_type(class, member, true, &receiver)?;
            let polarity = self.type_usage(&ty, key, budget);
            // Python's public assignability contract treats private storage as
            // implementation detail. Public methods writing it contribute their
            // input polarity below; public writable fields are invariant.
            result.merge(
                if member.name.starts_with('_') || self.variance_final_member(member) {
                    polarity
                } else {
                    polarity.invariant()
                },
            );
        }
        let body = definition.body()?;
        let mut properties: FxHashSet<String> = FxHashSet::default();
        for statement in body.statements() {
            if !budget.charge() {
                return None;
            }
            let function = match statement {
                ast::Stmt::FuncDef(f) => f,
                ast::Stmt::Pass(_) => continue,
                ast::Stmt::Assign(assignment) => {
                    for target in assignment.targets() {
                        for name in target
                            .syntax()
                            .descendants()
                            .filter_map(ast::NameExpr::cast)
                        {
                            properties.remove(name.name_text().as_str());
                        }
                    }
                    // An arbitrary evaluated callback can replace descriptors.
                    if assignment.value().is_some_and(|value| {
                        value.syntax().descendants().any(|node| {
                            matches!(node.kind(), SyntaxKind::CALL_EXPR | SyntaxKind::NAMED_EXPR)
                        })
                    }) {
                        properties.clear();
                    }
                    continue;
                }
                ast::Stmt::AnnAssign(assignment) => {
                    if assignment.value().is_some() {
                        if let Some(target) = assignment.target() {
                            for name in target
                                .syntax()
                                .descendants()
                                .filter_map(ast::NameExpr::cast)
                            {
                                properties.remove(name.name_text().as_str());
                            }
                        }
                        properties.clear();
                    }
                    continue;
                }
                ast::Stmt::Expr(e) if matches!(e.expr(), Some(ast::Expr::String(_))) => continue,
                _ => return None,
            };
            if matches!(
                function.name_text().as_str(),
                "__getattr__" | "__getattribute__" | "__setattr__"
            ) {
                return None;
            }
            if matches!(function.name_text().as_str(), "__init__" | "__new__") {
                continue;
            }
            let mut is_static = false;
            let mut retains_property = false;
            if function.decorators().count() > 1 {
                return None;
            }
            for decorator in function.decorators() {
                let expression = decorator.expr()?.unparen();
                match expression {
                    ast::Expr::Name(name)
                        if matches!(
                            name.name_text().as_str(),
                            "property" | "staticmethod" | "classmethod"
                        ) =>
                    {
                        let binding = self.resolve_name(&file, defining, &name.name_text())?;
                        if !binding.file.is_stub
                            || binding.file.module_name.as_deref() != Some("builtins")
                        {
                            return None;
                        }
                        if name.name_text() == "staticmethod" {
                            is_static = true;
                        }
                        if name.name_text() == "property" {
                            retains_property = true;
                        }
                    }
                    ast::Expr::Attribute(a)
                        if matches!(a.attr_text().as_str(), "setter" | "deleter") =>
                    {
                        let ast::Expr::Name(name) = a.object()?.unparen() else {
                            return None;
                        };
                        if name.name_text() != function.name_text()
                            || !properties.contains(name.name_text().as_str())
                        {
                            return None;
                        }
                        retains_property = true;
                    }
                    // Unknown/overload/custom wrappers can alter signatures;
                    // they need their own declared authority before inference.
                    _ => return None,
                }
            }
            // Only a previously established own canonical property can supply
            // setter/deleter identity. Global/custom/inherited unknown descriptors
            // and intervening replacements never establish this authority.
            if retains_property {
                properties.insert(function.name_text());
            } else {
                properties.remove(function.name_text().as_str());
            }
            let signature = self.signature(&file, &function, Some(class));
            let skip = usize::from(!is_static);
            if skip == 1 {
                let receiver = signature.params.first()?;
                if !matches!(&receiver.ty,Type::Instance(c,_)|Type::Class(c,_)|Type::SelfType(c) if c==class)
                {
                    return None;
                }
            }
            for parameter in signature.params.iter().skip(skip) {
                result.merge(self.type_usage(&parameter.ty, key, budget).reverse());
            }
            result.merge(self.type_usage(&signature.ret, key, budget));
        }
        Some(result)
    }
    // Preserve readonly authority before member_type unwraps Final[T].
    // Imported aliases are followed to the actual maintained typing stub;
    // similarly-spelled classes/parameters and late ambiguous bindings refuse.
    fn variance_final_member(&self, member: &Member) -> bool {
        let Some(file) = self.db.file(member.file) else {
            return false;
        };
        let Some(range) = member.annotation else {
            return false;
        };
        let Some(annotation) = node_with_range(&file.parse.syntax_node(), range, |node| {
            ast::Expr::can_cast(node.kind())
        })
        .and_then(ast::Expr::cast) else {
            return false;
        };
        let ast::Expr::Subscript(subscript) = annotation.unparen() else {
            return false;
        };
        if subscript
            .index_expr()
            .is_none_or(|index| matches!(index.unparen(), ast::Expr::Tuple(_)))
        {
            return false;
        }
        let Some(head) = subscript.object().map(ast::Expr::unparen) else {
            return false;
        };
        let scope = file.scopes.scope_at(range.start());
        let definition = match head {
            ast::Expr::Name(name) => {
                if !self.variance_single_prior_name(&file, scope, &name.name_text(), range.start())
                {
                    return false;
                }
                self.resolve_name(&file, scope, &name.name_text())
                    .map(|definition| self.follow_imports(definition))
            }
            ast::Expr::Attribute(attribute) => {
                let Some(ast::Expr::Name(name)) = attribute.object().map(ast::Expr::unparen) else {
                    return false;
                };
                if !self.variance_single_prior_name(&file, scope, &name.name_text(), range.start())
                {
                    return false;
                }
                let Some(definition) = self.resolve_name(&file, scope, &name.name_text()) else {
                    return false;
                };
                let BindingKind::Import(import) = &definition.binding().kind else {
                    return false;
                };
                if import.name.is_some() {
                    return false;
                }
                self.import_target_module(&definition)
                    .and_then(|module| self.resolve_in_module(&module, &attribute.attr_text(), 0))
                    .map(|definition| self.follow_imports(definition))
            }
            _ => None,
        };
        definition.is_some_and(|definition| {
            definition.file.is_stub
                && definition.file.path.to_string_lossy().contains("typeshed")
                && matches!(
                    definition.file.module_name.as_deref(),
                    Some("typing" | "typing_extensions")
                )
                && definition.binding().name == "Final"
        })
    }
    fn variance_single_prior_name(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        name: &str,
        before: TextSize,
    ) -> bool {
        file.scopes
            .resolve(scope, name)
            .is_some_and(|ids| ids.len() == 1 && file.scopes.binding(ids[0]).range.start() < before)
    }
    fn variance_marker(&self, file: &Arc<FileInfo>, scope: ScopeId, head: &ast::Expr) -> bool {
        let binding = match head.clone().unparen() {
            ast::Expr::Name(name) => self.resolve_name(file, scope, &name.name_text()),
            ast::Expr::Attribute(attribute) => {
                let Some(object) = attribute.object() else {
                    return false;
                };
                let Type::Module(id) = self.type_of_expr(file, &object) else {
                    return false;
                };
                self.db
                    .file(id)
                    .and_then(|module| self.resolve_in_module(&module, &attribute.attr_text(), 0))
            }
            _ => None,
        };
        binding
            .map(|binding| self.follow_imports(binding))
            .is_some_and(|binding| {
                binding.file.is_stub
                    && binding.file.path.to_string_lossy().contains("typeshed")
                    && matches!(
                        binding.file.module_name.as_deref(),
                        Some("typing" | "typing_extensions")
                    )
                    && matches!(binding.binding().name.as_str(), "Generic" | "Protocol")
            })
    }
    fn type_usage(&self, ty: &Type, key: &str, budget: &mut Budget) -> Polarity {
        if !budget.charge() {
            return Polarity::unknown();
        }
        match ty {
            Type::DeclaredTypeVar(definition) => Polarity {
                positive: definition.key == key,
                negative: false,
            },
            // Unknown metadata might conceal the target parameter. Invariance
            // prevents opaque declarations from granting subtype conversions.
            Type::Unknown | Type::TypeVar(_) => Polarity::unknown(),
            Type::Tuple(types) | Type::Union(types) => {
                let mut result = Polarity::default();
                for ty in types {
                    result.merge(self.type_usage(ty, key, budget));
                }
                result
            }
            Type::Instance(class, args) | Type::Class(class, args) => {
                let parameters = self.class_parameter_types(class);
                if args.len() > parameters.len() {
                    return Polarity::unknown();
                }
                let mut result = Polarity::default();
                for (parameter, argument) in parameters.iter().zip(args) {
                    let polarity = self.type_usage(argument, key, budget);
                    if !polarity.positive && !polarity.negative {
                        continue;
                    }
                    let variance = match parameter {
                        Type::DeclaredTypeVar(definition)
                            if definition.variance == Variance::Inferred =>
                        {
                            self.class_usage(class, &definition.key, budget).variance()
                        }
                        Type::DeclaredTypeVar(definition) => definition.variance,
                        _ => Variance::Invariant,
                    };
                    result.merge(match variance {
                        Variance::Covariant => polarity,
                        Variance::Contravariant => polarity.reverse(),
                        _ => polarity.invariant(),
                    });
                }
                result
            }
            Type::Function(signature)
            | Type::Callable(signature)
            | Type::BoundMethod(signature, _) => self.signature_usage(signature, key, budget),
            Type::Overloaded(signatures) => {
                let mut result = Polarity::default();
                for signature in signatures {
                    result.merge(self.signature_usage(signature, key, budget));
                }
                result
            }
            Type::SelfType(_) => Polarity::unknown(),
            _ => Polarity::default(),
        }
    }
    fn signature_usage(&self, signature: &Signature, key: &str, budget: &mut Budget) -> Polarity {
        let mut result = self.type_usage(&signature.ret, key, budget);
        for parameter in &signature.params {
            result.merge(self.type_usage(&parameter.ty, key, budget).reverse());
        }
        result
    }
}
