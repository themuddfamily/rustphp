//! Captured compound receiver authority, without inference or executing callbacks.
use super::*;
impl Walker<'_> {
    pub(in super::super) fn compound_receiver_contract(
        &self,
        attribute: &ast::AttributeExpr,
        state: &State,
    ) -> Option<Contract> {
        let object = attribute.object()?.unparen();
        let member = attribute.attr_text();
        match object {
            ast::Expr::Call(call) => self.intrinsic_super_contract(&call, &member, state),
            ast::Expr::Attribute(field) => self.initialized_field_contract(&field, &member, state),
            _ => None,
        }
    }
    fn intrinsic_super_contract(
        &self,
        call: &ast::CallExpr,
        member: &str,
        state: &State,
    ) -> Option<Contract> {
        let ast::Expr::Name(name) = call.callee()?.unparen() else {
            return None;
        };
        if name.name_text() != "super"
            || call
                .arg_list()
                .is_some_and(|args| args.args().next().is_some())
            || self.file.scopes.resolve(self.scope, "super").is_some()
            || self.authority.retired_members.contains("super")
        {
            return None;
        }
        let mut cursor = Some(self.scope);
        while let Some(scope) = cursor {
            let info = self.file.scopes.scope(scope);
            if !info.star_imports.is_empty() {
                return None;
            }
            cursor = info.parent;
        }
        let function_scope = self.file.scopes.scope(self.scope);
        if function_scope.kind != crate::scope::ScopeKind::Function {
            return None;
        }
        let class_scope = function_scope.parent?;
        if self.file.scopes.scope(class_scope).kind != crate::scope::ScopeKind::Class {
            return None;
        }
        let class = node_at(
            &self.file.parse.syntax_node(),
            self.file.scopes.scope(class_scope).range,
            SyntaxKind::CLASS_DEF,
        )
        .and_then(ast::ClassDef::cast)?;
        let function = node_at(
            &self.file.parse.syntax_node(),
            function_scope.range,
            SyntaxKind::FUNC_DEF,
        )
        .and_then(ast::FuncDef::cast)?;
        if function.decorators().next().is_some() {
            return None;
        }
        let first = function.params()?.params().next()?;
        let receiver = first.name()?;
        // A reassigned first parameter or alternate runtime receiver cannot
        // provide zero-arg super's lexical class/instance authority.
        let ids = self.file.scopes.bindings_in(self.scope, receiver.text());
        if ids.len() != 1 || !matches!(self.file.scopes.binding(ids[0]).kind, BindingKind::Param) {
            return None;
        }
        if self
            .reaching_name(receiver.text(), state)
            .is_some_and(|values| {
                values
                    .iter()
                    .any(|value| value.binding != Some(ids[0]) || !value.preds.is_empty())
            })
        {
            return None;
        }
        let mro = self.class_mro(self.file, class, &mut FxHashSet::default(), &mut 0)?;
        if mro.iter().any(|class| {
            !class.intrinsic
                && !class
                    .file
                    .scopes
                    .bindings_in(class.scope, "__new__")
                    .is_empty()
        }) {
            return None;
        }
        if self.authority.retired_members.contains(member) {
            return None;
        }
        self.mro_method_contract(mro.get(1..)?, member, &mut FxHashSet::default())
    }
    fn initialized_field_contract(
        &self,
        field: &ast::AttributeExpr,
        member: &str,
        state: &State,
    ) -> Option<Contract> {
        let field_name = field.attr_text();
        let object = field.object()?.unparen();
        let (mro, _) = self.context_mro(&object, state)?;
        if ["__setattr__", "__delattr__"].iter().any(|name| {
            self.authority.retired_members.contains(*name)
                || mro.iter().any(|class| {
                    !class.intrinsic && !class.file.scopes.bindings_in(class.scope, name).is_empty()
                })
        }) {
            return None;
        }
        // Properties/class descriptors win over instance initialization proof.
        if mro.iter().any(|class| {
            !class
                .file
                .scopes
                .bindings_in(class.scope, &field_name)
                .is_empty()
        }) {
            return None;
        }
        let initializer = mro.iter().find(|class| {
            !class.intrinsic
                && !class
                    .file
                    .scopes
                    .bindings_in(class.scope, "__init__")
                    .is_empty()
        })?;
        let ids = initializer
            .file
            .scopes
            .bindings_in(initializer.scope, "__init__");
        if ids.len() != 1 {
            return None;
        }
        let binding = initializer.file.scopes.binding(ids[0]);
        let function = node_at(
            &initializer.file.parse.syntax_node(),
            binding.node_range,
            SyntaxKind::FUNC_DEF,
        )
        .and_then(ast::FuncDef::cast)?;
        if function.is_async() || function.decorators().next().is_some() {
            return None;
        }
        let params: Vec<_> = function.params()?.params().take(3).collect();
        if params.len() != 1 {
            return None;
        }
        let receiver = params[0].name()?.text().to_string();
        let statements: Vec<_> = function.body()?.statements().take(2).collect();
        let [ast::Stmt::Assign(assign)] = statements.as_slice() else {
            return None;
        };
        let targets = assign.targets();
        let [target] = targets.as_slice() else {
            return None;
        };
        let ast::Expr::Attribute(target) = target.clone().unparen() else {
            return None;
        };
        if target.attr_text() != field_name
            || !matches!(target.object().map(ast::Expr::unparen),Some(ast::Expr::Name(name)) if name.name_text()==receiver)
        {
            return None;
        }
        // Every other visible store/delete to this spelling retires authority,
        // including writes in callbacks; never infer mutable container contents.
        let mut scanned_files = FxHashSet::default();
        let mut scanned_nodes = 0usize;
        for file in std::iter::once(self.file)
            .chain(self.authority.project_imports.values().map(Arc::as_ref))
        {
            if !scanned_files.insert(file.id) {
                continue;
            }
            if scanned_files.len() > 16 {
                return None;
            }
            for node in file.parse.syntax_node().descendants() {
                scanned_nodes += 1;
                if scanned_nodes > 16_384 {
                    return None;
                }
                let targets = match ast::Stmt::cast(node) {
                    Some(ast::Stmt::Assign(statement)) => statement.targets(),
                    Some(ast::Stmt::AnnAssign(statement)) if statement.value().is_some() => {
                        statement.target().into_iter().collect()
                    }
                    Some(ast::Stmt::AugAssign(statement)) => {
                        statement.target().into_iter().collect()
                    }
                    Some(ast::Stmt::Del(statement)) => statement.targets(),
                    _ => Vec::new(),
                };
                if targets.len() > 16 {
                    return None;
                }
                for written in targets {
                    for raw_node in written.syntax().descendants() {
                        scanned_nodes += 1;
                        if scanned_nodes > 16_384 {
                            return None;
                        }
                        let Some(attribute) = ast::AttributeExpr::cast(raw_node) else {
                            continue;
                        };
                        if attribute.attr_text() == field_name
                            && !(file.id == initializer.file.id
                                && attribute.text_range() == target.text_range())
                        {
                            return None;
                        }
                    }
                }
            }
        }
        let ast::Expr::Call(construction) = assign.value()?.unparen() else {
            return None;
        };
        if construction
            .arg_list()
            .is_some_and(|args| args.args().next().is_some())
        {
            return None;
        }
        let ast::Expr::Name(name) = construction.callee()?.unparen() else {
            return None;
        };
        let ids = self.value_binding_ids(
            initializer.file,
            binding.scope,
            &name,
            assign.text_range().start(),
        )?;
        if ids.len() != 1 {
            return None;
        }
        let (file, class) =
            self.class_from_binding(initializer.file, ids[0], None, &mut FxHashSet::default())?;
        let inner_mro = self.class_mro(file, class.clone(), &mut FxHashSet::default(), &mut 0)?;
        if !self.inert_context_initializer(&inner_mro) {
            return None;
        }
        self.receiver_method_contract(file, class, member, true)
    }
}
