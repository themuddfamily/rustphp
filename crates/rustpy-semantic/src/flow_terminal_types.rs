//! Bounded declared callable contracts; no inference, VM or body execution.
use super::*;

impl Walker<'_> {
    fn expression_at(&self, file: &FileInfo, range: rustpy_core::TextRange) -> Option<ast::Expr> {
        file.parse
            .syntax_node()
            .descendants()
            .filter_map(ast::Expr::cast)
            .find(|expression| expression.syntax().text_range() == range)
            .map(ast::Expr::unparen)
    }

    fn canonical_type_symbol(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        expression: &ast::Expr,
        expected: &[&str],
    ) -> bool {
        let (name, member) = match expression.clone().unparen() {
            ast::Expr::Name(name) => (name.name_text(), None),
            ast::Expr::Attribute(attribute) => {
                let Some(ast::Expr::Name(name)) = attribute.object().map(ast::Expr::unparen) else {
                    return false;
                };
                (name.name_text(), Some(attribute.attr_text()))
            }
            ast::Expr::String(string)
                if expected
                    .iter()
                    .all(|name| matches!(*name, "NoReturn" | "Never")) =>
            {
                let Ok(rustpy_syntax::string_literal::Decoded::Text(text, _)) =
                    rustpy_syntax::string_literal::string(&string.syntax().text().to_string())
                else {
                    return false;
                };
                match text.split_once('.') {
                    Some((name, member)) if !member.contains('.') => {
                        (name.to_owned(), Some(member.to_owned()))
                    }
                    None => (text, None),
                    _ => return false,
                }
            }
            _ => return false,
        };
        let Some(ids) = file.scopes.resolve(scope, &name) else {
            return false;
        };
        !ids.is_empty()
            && ids.iter().all(|id| {
                let binding = file.scopes.binding(*id);
                let BindingKind::Import(import) = &binding.kind else {
                    return false;
                };
                let symbol = match (member.as_deref(), import.name.as_deref()) {
                    (Some(name), None) | (None, Some(name)) => name,
                    _ => return false,
                };
                import.level == 0
                    && matches!(import.module.as_str(), "typing" | "typing_extensions")
                    && self.authority.modules.contains(import.module.as_str())
                    && expected.contains(&symbol)
                    && !self.authority.retired_members.contains(symbol)
                    && file.scopes.scope(binding.scope).star_imports.is_empty()
            })
    }

    pub(super) fn declared_parameter_contract(
        &self,
        file: &FileInfo,
        id: BindingId,
    ) -> Option<Contract> {
        let binding = file.scopes.binding(id);
        if !matches!(binding.kind, BindingKind::Param | BindingKind::Assignment) {
            return None;
        }
        let annotation = self.expression_at(file, binding.annotation?)?;
        let annotation_scope = if matches!(binding.kind, BindingKind::Param) {
            file.scopes.scope(binding.scope).parent?
        } else {
            binding.scope
        };
        // An eager header is evaluated in the actual class mapping, which
        // arbitrary bases/metaclasses can supply. Lexical module imports do
        // not establish the value read from an unknown mapping. Quoted and
        // future-deferred annotations are not evaluated by __prepare__.
        if !matches!(annotation, ast::Expr::String(_))
            && !Self::annotations_deferred(file)
            && Self::unknown_annotation_class(file, annotation_scope)
        {
            return None;
        }
        self.callable_annotation_contract(
            file,
            annotation_scope,
            annotation,
            &mut FxHashSet::default(),
            0,
            binding.range.start(),
        )
    }

    fn annotations_deferred(file: &FileInfo) -> bool {
        ast::Module::cast(file.parse.syntax_node()).is_some_and(|module| {
            module.statements().any(|statement| match statement {
                ast::Stmt::ImportFrom(import) => {
                    import.level() == 0
                        && import.module_path() == "__future__"
                        && import.aliases().any(|alias| alias.name() == "annotations")
                }
                _ => false,
            })
        })
    }

    fn unknown_annotation_class(file: &FileInfo, mut scope: ScopeId) -> bool {
        while file.scopes.scope(scope).kind == crate::scope::ScopeKind::TypeParams {
            let Some(parent) = file.scopes.scope(scope).parent else {
                return true;
            };
            scope = parent;
        }
        let scope = file.scopes.scope(scope);
        if scope.kind != crate::scope::ScopeKind::Class {
            return false;
        }
        // Match the flow parent's conservative namespace policy: any class
        // arguments may select an unknown metaclass/prepared dictionary.
        let Some(class) = node_at(
            &file.parse.syntax_node(),
            scope.range,
            SyntaxKind::CLASS_DEF,
        )
        .and_then(ast::ClassDef::cast) else {
            return true;
        };
        class
            .arguments()
            .is_some_and(|arguments| arguments.args().next().is_some())
    }

    // Resolve only bounded, static annotation aliases. No inference or execution.
    fn annotation_alias<'a>(
        &'a self,
        mut file: &'a FileInfo,
        scope: ScopeId,
        annotation: &ast::Expr,
        mut before: rustpy_core::TextSize,
    ) -> Option<(&'a FileInfo, ScopeId, ast::Expr, BindingId)> {
        let (name, member) = match annotation.clone().unparen() {
            ast::Expr::Name(name) => (name.name_text(), None),
            ast::Expr::Attribute(attribute) => {
                let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                    return None;
                };
                (name.name_text(), Some(attribute.attr_text()))
            }
            _ => return None,
        };
        let ids = file.scopes.resolve(scope, &name)?;
        if ids.len() != 1 {
            return None;
        }
        let mut id = ids[0];
        let mut member = member;
        let mut visited = FxHashSet::default();
        loop {
            if visited.len() >= 16 || !visited.insert((file.id, id)) {
                return None;
            }
            let binding = file.scopes.binding(id);
            if binding.range.start() >= before
                || !file.scopes.scope(binding.scope).star_imports.is_empty()
            {
                return None;
            }
            let root = file.parse.syntax_node();
            let node = match root.covering_element(binding.range) {
                rustpy_syntax::rowan::NodeOrToken::Node(node) => node,
                rustpy_syntax::rowan::NodeOrToken::Token(token) => token.parent()?,
            };
            if node
                .ancestors()
                .take_while(|node| node.text_range() != file.scopes.scope(binding.scope).range)
                .any(|node| {
                    matches!(
                        ast::Stmt::cast(node),
                        Some(
                            ast::Stmt::If(_)
                                | ast::Stmt::For(_)
                                | ast::Stmt::While(_)
                                | ast::Stmt::Try(_)
                                | ast::Stmt::Match(_)
                                | ast::Stmt::With(_)
                        )
                    )
                })
            {
                return None;
            }
            if let BindingKind::Import(import) = &binding.kind {
                let name = match (member.take(), import.name.as_deref()) {
                    (Some(name), None) => name,
                    (None, Some(name)) => name.to_owned(),
                    _ => return None,
                };
                if self.authority.retired_members.contains(name.as_str()) {
                    return None;
                }
                file = self.authority.project_imports.get(&(file.id, id))?;
                let ids = file.scopes.resolve(file.scopes.module_scope(), &name)?;
                if ids.len() != 1 {
                    return None;
                }
                id = ids[0];
                before = file.parse.syntax_node().text_range().end();
                continue;
            }
            if member.is_some() || !matches!(binding.kind, BindingKind::Assignment) {
                return None;
            }
            let expression = self.expression_at(file, binding.value?)?;
            return Some((file, binding.scope, expression, id));
        }
    }

    fn callable_annotation_contract(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        annotation: ast::Expr,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
        depth: usize,
        before: rustpy_core::TextSize,
    ) -> Option<Contract> {
        if depth >= 16 {
            return None;
        }
        match annotation.unparen() {
            annotation @ (ast::Expr::Name(_) | ast::Expr::Attribute(_)) => {
                let (file, scope, expression, id) =
                    self.annotation_alias(file, scope, &annotation, before)?;
                if !seen.insert((file.id, id)) {
                    return None;
                }
                self.callable_annotation_contract(
                    file,
                    scope,
                    expression,
                    seen,
                    depth + 1,
                    file.scopes.binding(id).range.start(),
                )
            }
            ast::Expr::String(string) => {
                if string.syntax().text_range().len() > rustpy_core::TextSize::new(4096) {
                    return None;
                }
                let Ok(rustpy_syntax::string_literal::Decoded::Text(text, _)) =
                    rustpy_syntax::string_literal::string(&string.syntax().text().to_string())
                else {
                    return None;
                };
                if text.len() > 4096 {
                    return None;
                }
                let parsed = rustpy_syntax::parse_expression(&text);
                if !parsed.errors().is_empty() {
                    return None;
                }
                let expression = parsed.syntax_node().children().find_map(ast::Expr::cast)?;
                self.callable_annotation_contract(file, scope, expression, seen, depth + 1, before)
            }
            ast::Expr::Subscript(subscript) => {
                if !self.canonical_type_symbol(file, scope, &subscript.object()?, &["Callable"]) {
                    return None;
                }
                let arguments = Self::type_arguments(&subscript)?;
                if arguments.len() != 2
                    || !self.callable_parameters(
                        file,
                        scope,
                        &arguments[0],
                        &mut FxHashSet::default(),
                        0,
                        before,
                    )
                {
                    return None;
                }
                if self.canonical_type_symbol(file, scope, &arguments[1], &["NoReturn", "Never"]) {
                    Some(Contract::Sync)
                } else {
                    self.awaitable_return_contract(file, scope, &arguments[1])
                }
            }
            _ => None,
        }
    }

    fn callable_parameters(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        parameters: &ast::Expr,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
        depth: usize,
        before: rustpy_core::TextSize,
    ) -> bool {
        if depth >= 16 {
            return false;
        }
        match parameters.clone().unparen() {
            ast::Expr::List(_) => true,
            ast::Expr::Literal(literal) => literal.kind() == Some(SyntaxKind::ELLIPSIS),
            annotation @ (ast::Expr::Name(_) | ast::Expr::Attribute(_)) => {
                let Some((file, scope, expression, id)) =
                    self.annotation_alias(file, scope, &annotation, before)
                else {
                    return false;
                };
                if !seen.insert((file.id, id)) {
                    return false;
                }
                if let ast::Expr::Call(call) = expression {
                    let Some(callee) = call.callee() else {
                        return false;
                    };
                    self.canonical_type_symbol(file, scope, &callee, &["ParamSpec"])
                        && Self::paramspec_arguments(&call)
                } else {
                    self.callable_parameters(
                        file,
                        scope,
                        &expression,
                        seen,
                        depth + 1,
                        file.scopes.binding(id).range.start(),
                    )
                }
            }
            _ => false,
        }
    }

    // CPython 3.12 ParamSpec(name, *, bound=None, covariant=False,
    // contravariant=False). Admit only inert literal option values here.
    fn paramspec_arguments(call: &ast::CallExpr) -> bool {
        let arguments: Vec<_> = call
            .arg_list()
            .into_iter()
            .flat_map(|list| list.args())
            .take(5)
            .collect();
        let Some(ast::AnyArg::Positional(first)) = arguments.first() else {
            return false;
        };
        if arguments.len() > 4 {
            return false;
        }
        let Some(ast::Expr::String(name)) = first.expr().map(ast::Expr::unparen) else {
            return false;
        };
        if name.syntax().text_range().len() > rustpy_core::TextSize::new(4096) {
            return false;
        }
        if !matches!(
            rustpy_syntax::string_literal::string(&name.syntax().text().to_string()),
            Ok(rustpy_syntax::string_literal::Decoded::Text(_, _))
        ) {
            return false;
        }
        let mut seen = FxHashSet::default();
        let mut covariant = false;
        let mut contravariant = false;
        for argument in arguments.iter().skip(1) {
            let ast::AnyArg::Keyword(argument) = argument else {
                return false;
            };
            let name = argument.name_text();
            if !seen.insert(name.clone()) {
                return false;
            }
            let Some(ast::Expr::Literal(value)) = argument.value().map(ast::Expr::unparen) else {
                return false;
            };
            match name.as_str() {
                "bound" if value.kind() == Some(SyntaxKind::NONE_KW) => {}
                "covariant" | "contravariant"
                    if matches!(
                        value.kind(),
                        Some(SyntaxKind::TRUE_KW | SyntaxKind::FALSE_KW)
                    ) =>
                {
                    let enabled = value.kind() == Some(SyntaxKind::TRUE_KW);
                    if name == "covariant" {
                        covariant = enabled;
                    } else {
                        contravariant = enabled;
                    }
                }
                _ => return false,
            }
        }
        !(covariant && contravariant)
    }

    fn type_arguments(subscript: &ast::SubscriptExpr) -> Option<Vec<ast::Expr>> {
        let index = subscript.index()?;
        if index.kind() == SyntaxKind::SLICE_LIST {
            Some(
                index
                    .children()
                    .filter_map(ast::Expr::cast)
                    .take(4)
                    .collect(),
            )
        } else {
            match ast::Expr::cast(index)?.unparen() {
                ast::Expr::Tuple(tuple) => Some(tuple.elements().take(4).collect()),
                _ => None,
            }
        }
    }

    pub(super) fn awaitable_return_contract(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        expression: &ast::Expr,
    ) -> Option<Contract> {
        let ast::Expr::Subscript(subscript) = expression.clone().unparen() else {
            return None;
        };
        let head = subscript.object()?;
        let arguments = Self::type_arguments(&subscript)
            .or_else(|| subscript.index_expr().map(|argument| vec![argument]))?;
        let valid_head = arguments.len() == 1
            && self.canonical_type_symbol(file, scope, &head, &["Awaitable"])
            || arguments.len() == 3
                && self.canonical_type_symbol(file, scope, &head, &["Coroutine"]);
        (valid_head
            && self.canonical_type_symbol(file, scope, arguments.last()?, &["NoReturn", "Never"]))
        .then_some(Contract::Async)
    }

    fn value_binding_ids(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        name: &ast::NameExpr,
        before: rustpy_core::TextSize,
    ) -> Option<Vec<BindingId>> {
        let start = name.name_token()?.text_range().start();
        if file.id == self.file.id {
            if let Some(reaches) = self.info.refs.get(&start) {
                if reaches.is_empty()
                    || reaches
                        .iter()
                        .any(|reach| reach.binding.is_none() || !reach.preds.is_empty())
                {
                    return None;
                }
                return Some(reaches.iter().filter_map(|reach| reach.binding).collect());
            }
        }
        let ids = file.scopes.resolve(scope, &name.name_text())?;
        if ids.len() != 1 || file.scopes.binding(ids[0]).range.start() >= before {
            return None;
        }
        Some(ids.to_vec())
    }

    fn class_from_binding<'a>(
        &'a self,
        file: &'a FileInfo,
        id: BindingId,
        member: Option<&str>,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
    ) -> Option<(&'a FileInfo, ast::ClassDef)> {
        if seen.len() >= 16 || !seen.insert((file.id, id)) {
            return None;
        }
        let result = (|| {
            let binding = file.scopes.binding(id);
            if !file.scopes.scope(binding.scope).star_imports.is_empty() {
                return None;
            }
            if let BindingKind::Import(import) = &binding.kind {
                let name = match (member, import.name.as_deref()) {
                    (Some(name), None) | (None, Some(name)) => name,
                    _ => return None,
                };
                if self.authority.retired_members.contains(name) {
                    return None;
                }
                let target = self.authority.project_imports.get(&(file.id, id))?.as_ref();
                let ids = target.scopes.resolve(target.scopes.module_scope(), name)?;
                if ids.len() != 1 {
                    return None;
                }
                return self.class_from_binding(target, ids[0], None, seen);
            }
            if matches!(binding.kind, BindingKind::Assignment) {
                let expression = self.expression_at(file, binding.value?)?;
                let (name, attribute) = match expression {
                    ast::Expr::Name(name) => (name, None),
                    ast::Expr::Attribute(attribute) => {
                        let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                            return None;
                        };
                        (name, Some(attribute.attr_text()))
                    }
                    _ => return None,
                };
                if member.is_some() && attribute.is_some() {
                    return None;
                }
                let ids =
                    self.value_binding_ids(file, binding.scope, &name, binding.range.start())?;
                if ids.len() != 1 {
                    return None;
                }
                return self.class_from_binding(
                    file,
                    ids[0],
                    member.or(attribute.as_deref()),
                    seen,
                );
            }
            if member.is_some() || !matches!(binding.kind, BindingKind::Class) {
                return None;
            }
            let root = file.parse.syntax_node();
            let class = node_at(&root, binding.node_range, SyntaxKind::CLASS_DEF)
                .and_then(ast::ClassDef::cast)?;
            if class
                .syntax()
                .ancestors()
                .skip(1)
                .take_while(|node| node.text_range() != file.scopes.scope(binding.scope).range)
                .any(|node| {
                    matches!(
                        ast::Stmt::cast(node),
                        Some(
                            ast::Stmt::If(_)
                                | ast::Stmt::For(_)
                                | ast::Stmt::While(_)
                                | ast::Stmt::Try(_)
                                | ast::Stmt::Match(_)
                                | ast::Stmt::With(_)
                        )
                    )
                })
            {
                return None;
            }
            Some((file, class))
        })();
        seen.remove(&(file.id, id));
        result
    }

    fn class_shape(&self, file: &FileInfo, class: &ast::ClassDef) -> Option<ScopeId> {
        if class.decorators().next().is_some() {
            return None;
        }
        if [
            "__call__",
            "__new__",
            "__init__",
            "__class__",
            "__getattr__",
            "__getattribute__",
            "__bases__",
            "__mro__",
            "__dict__",
        ]
        .iter()
        .any(|name| self.authority.retired_members.contains(*name))
        {
            return None;
        }
        let scope = file.scopes.scope_for_node(class.syntax().text_range())?;
        if !file.scopes.scope(scope).star_imports.is_empty()
            || ["__getattr__", "__getattribute__"]
                .iter()
                .any(|name| !file.scopes.bindings_in(scope, name).is_empty())
        {
            return None;
        }
        // No arbitrary class-suite execution/namespace construction in this
        // small proof. Other methods remain inert until their normal call.
        for statement in class.body()?.statements() {
            match statement {
                ast::Stmt::FuncDef(function) => {
                    if function.decorators().next().is_some()
                        && self
                            .builtin_method_decorator(file, scope, &function)
                            .is_none()
                    {
                        return None;
                    }
                    let mut headers: Vec<_> = function
                        .params()
                        .into_iter()
                        .flat_map(|parameters| parameters.params())
                        .flat_map(|parameter| {
                            parameter
                                .default()
                                .into_iter()
                                .chain(parameter.annotation())
                        })
                        .collect();
                    headers.extend(function.return_annotation());
                    if headers.iter().any(|expression| {
                        expression.syntax().descendants().any(|node| {
                            matches!(
                                ast::Expr::cast(node),
                                Some(
                                    ast::Expr::Call(_) | ast::Expr::Await(_) | ast::Expr::Named(_)
                                )
                            )
                        })
                    }) {
                        return None;
                    }
                }
                ast::Stmt::Pass(_) => {}
                ast::Stmt::Expr(expression)
                    if expression
                        .expr()
                        .is_some_and(|expression| matches!(expression, ast::Expr::String(_))) => {}
                _ => return None,
            }
        }
        Some(scope)
    }

    // Only the unchanged intrinsic decorators are transparent descriptor
    // construction. A same-spelled class/module/local binding is not one.
    fn builtin_method_decorator(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        function: &ast::FuncDef,
    ) -> Option<String> {
        let decorators: Vec<_> = function.decorators().take(2).collect();
        let [decorator] = decorators.as_slice() else {
            return None;
        };
        let ast::Expr::Name(name) = decorator.expr()?.unparen() else {
            return None;
        };
        let name = name.name_text();
        if !matches!(name.as_str(), "staticmethod" | "classmethod")
            || file.scopes.resolve(scope, &name).is_some()
            || self.authority.retired_members.contains(name.as_str())
        {
            return None;
        }
        let mut current = Some(scope);
        while let Some(id) = current {
            let scope = file.scopes.scope(id);
            if !scope.star_imports.is_empty() {
                return None;
            }
            current = scope.parent;
        }
        Some(name)
    }

    pub(super) fn declared_member_contract(
        &self,
        file: &FileInfo,
        id: BindingId,
        member: &str,
    ) -> Option<Contract> {
        if self.authority.retired_members.contains(member) {
            return None;
        }
        let binding = file.scopes.binding(id);
        let mut instance = false;
        let (class_file, class) = if matches!(binding.kind, BindingKind::Param) {
            instance = true;
            let scope = file.scopes.scope(binding.scope).parent?;
            let annotation = self.expression_at(file, binding.annotation?)?;
            if !matches!(annotation, ast::Expr::String(_))
                && !Self::annotations_deferred(file)
                && Self::unknown_annotation_class(file, scope)
            {
                return None;
            }
            self.annotated_receiver_class(file, scope, annotation, 0)?
        } else if matches!(binding.kind, BindingKind::Assignment) {
            let expression = self.expression_at(file, binding.value?)?;
            if let ast::Expr::Call(call) = expression {
                instance = true;
                let (name, attribute) = match call.callee()?.unparen() {
                    ast::Expr::Name(name) => (name, None),
                    ast::Expr::Attribute(attribute) => {
                        let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                            return None;
                        };
                        (name, Some(attribute.attr_text()))
                    }
                    _ => return None,
                };
                let ids =
                    self.value_binding_ids(file, binding.scope, &name, binding.range.start())?;
                if ids.len() != 1 {
                    return None;
                }
                self.class_from_binding(
                    file,
                    ids[0],
                    attribute.as_deref(),
                    &mut FxHashSet::default(),
                )?
            } else {
                self.class_from_binding(file, id, None, &mut FxHashSet::default())?
            }
        } else {
            self.class_from_binding(file, id, None, &mut FxHashSet::default())?
        };
        self.receiver_method_contract(class_file, class, member, instance)
    }

    fn annotated_receiver_class<'a>(
        &'a self,
        file: &'a FileInfo,
        scope: ScopeId,
        annotation: ast::Expr,
        depth: usize,
    ) -> Option<(&'a FileInfo, ast::ClassDef)> {
        if depth >= 16 {
            return None;
        }
        if let ast::Expr::String(string) = &annotation {
            if string.syntax().text_range().len() > rustpy_core::TextSize::new(4096) {
                return None;
            }
            let Ok(rustpy_syntax::string_literal::Decoded::Text(text, _)) =
                rustpy_syntax::string_literal::string(&string.syntax().text().to_string())
            else {
                return None;
            };
            if text.len() > 4096 {
                return None;
            }
            let parsed = rustpy_syntax::parse_expression(&text);
            if !parsed.errors().is_empty() {
                return None;
            }
            let expression = parsed.syntax_node().children().find_map(ast::Expr::cast)?;
            return self.annotated_receiver_class(file, scope, expression, depth + 1);
        }
        let (name, member) = match annotation.unparen() {
            ast::Expr::Name(name) => (name, None),
            ast::Expr::Attribute(attribute) => {
                let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                    return None;
                };
                (name, Some(attribute.attr_text()))
            }
            _ => return None,
        };
        let ids = file.scopes.resolve(scope, &name.name_text())?;
        if ids.len() != 1 {
            return None;
        }
        self.class_from_binding(file, ids[0], member.as_deref(), &mut FxHashSet::default())
    }

    pub(super) fn inline_receiver_member_contract(
        &self,
        call: &ast::CallExpr,
        member: &str,
        state: &State,
    ) -> Option<Contract> {
        // Admit only the direct empty construction form. Evaluated arguments
        // can rebind the class after its callable was captured; resolving that
        // again here would not prove the constructed receiver identity.
        if call
            .arg_list()
            .is_some_and(|arguments| arguments.args().next().is_some())
        {
            return None;
        }
        let ast::Expr::Name(name) = call.callee()?.unparen() else {
            return None;
        };
        let ids = if let Some(reaches) = self.reaching_name(&name.name_text(), state) {
            if reaches.is_empty()
                || reaches
                    .iter()
                    .any(|reach| reach.binding.is_none() || !reach.preds.is_empty())
            {
                return None;
            }
            reaches
                .iter()
                .filter_map(|reach| reach.binding)
                .take(17)
                .collect::<Vec<_>>()
        } else {
            self.file
                .scopes
                .resolve(self.scope, &name.name_text())?
                .iter()
                .copied()
                .take(17)
                .collect()
        };
        if ids.is_empty() || ids.len() > 16 {
            return None;
        }
        let mut contract = None;
        for id in ids {
            let (file, class) =
                self.class_from_binding(self.file, id, None, &mut FxHashSet::default())?;
            let current = self.receiver_method_contract(file, class, member, true)?;
            if contract.is_some_and(|old| {
                !matches!(
                    (old, current),
                    (Contract::Sync, Contract::Sync) | (Contract::Async, Contract::Async)
                )
            }) {
                return None;
            }
            contract = Some(current);
        }
        contract
    }

    fn receiver_method_contract(
        &self,
        class_file: &FileInfo,
        class: ast::ClassDef,
        member: &str,
        instance: bool,
    ) -> Option<Contract> {
        if self.authority.retired_members.contains(member) {
            return None;
        }
        let mro = self.class_mro(class_file, class, &mut FxHashSet::default(), &mut 0)?;
        if instance
            && mro.iter().any(|class| {
                !class.intrinsic
                    && !class
                        .file
                        .scopes
                        .bindings_in(class.scope, "__new__")
                        .is_empty()
            })
        {
            return None;
        }
        for class in &mro {
            if class.intrinsic {
                continue;
            }
            let ids = class.file.scopes.bindings_in(class.scope, member);
            if ids.is_empty() {
                continue;
            }
            if ids.len() != 1 {
                return None;
            }
            let binding = class.file.scopes.binding(ids[0]);
            if !matches!(binding.kind, BindingKind::Function) {
                return None;
            }
            let function = node_at(
                &class.file.parse.syntax_node(),
                binding.node_range,
                SyntaxKind::FUNC_DEF,
            )
            .and_then(ast::FuncDef::cast)?;
            let decorated = function.decorators().next().is_some();
            if decorated {
                self.builtin_method_decorator(class.file, class.scope, &function)?;
            }
            if function.syntax().descendants().any(|node| {
                matches!(
                    node.kind(),
                    SyntaxKind::YIELD_EXPR | SyntaxKind::YIELD_FROM_EXPR
                ) && node
                    .ancestors()
                    .find(|owner| {
                        matches!(
                            owner.kind(),
                            SyntaxKind::FUNC_DEF | SyntaxKind::LAMBDA_EXPR | SyntaxKind::CLASS_DEF
                        )
                    })
                    .is_some_and(|owner| owner.text_range() == function.syntax().text_range())
            }) {
                return None;
            }
            let annotation = function.return_annotation()?.unparen();
            if self.canonical_type_symbol(
                class.file,
                binding.scope,
                &annotation,
                &["Never", "NoReturn"],
            ) {
                return Some(if function.is_async() {
                    Contract::Async
                } else {
                    Contract::Sync
                });
            }
            return if function.is_async() {
                None
            } else {
                self.awaitable_return_contract(class.file, binding.scope, &annotation)
            };
        }
        None
    }

    fn context_instance_class<'a>(
        &'a self,
        file: &'a FileInfo,
        id: BindingId,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
    ) -> Option<(&'a FileInfo, ast::ClassDef, bool)> {
        if seen.len() >= 16 || !seen.insert((file.id, id)) {
            return None;
        }
        let binding = file.scopes.binding(id);
        if matches!(binding.kind, BindingKind::Param) {
            let scope = file.scopes.scope(binding.scope).parent?;
            let annotation = self.expression_at(file, binding.annotation?)?;
            if !matches!(annotation, ast::Expr::String(_))
                && !Self::annotations_deferred(file)
                && Self::unknown_annotation_class(file, scope)
            {
                return None;
            }
            return self
                .annotated_receiver_class(file, scope, annotation, 0)
                .map(|(file, class)| (file, class, false));
        }
        if !matches!(binding.kind, BindingKind::Assignment) {
            return None;
        }
        match self.expression_at(file, binding.value?)? {
            ast::Expr::Call(call) => {
                let ast::Expr::Name(name) = call.callee()?.unparen() else {
                    return None;
                };
                let ids =
                    self.value_binding_ids(file, binding.scope, &name, binding.range.start())?;
                if ids.len() != 1 {
                    return None;
                }
                let empty_arguments = call
                    .arg_list()
                    .is_none_or(|arguments| arguments.args().next().is_none());
                self.class_from_binding(file, ids[0], None, &mut FxHashSet::default())
                    .map(|(file, class)| (file, class, empty_arguments))
            }
            ast::Expr::Name(name) => {
                let ids =
                    self.value_binding_ids(file, binding.scope, &name, binding.range.start())?;
                if ids.len() != 1 {
                    return None;
                }
                self.context_instance_class(file, ids[0], seen)
            }
            _ => None,
        }
    }

    fn context_mro<'a>(
        &'a self,
        context: &ast::Expr,
        state: &State,
    ) -> Option<(Vec<KnownClass<'a>>, bool)> {
        let (name, inline) = match context.clone().unparen() {
            ast::Expr::Name(name) => (name, false),
            ast::Expr::Call(call) => {
                if call
                    .arg_list()
                    .is_some_and(|arguments| arguments.args().next().is_some())
                {
                    return None;
                }
                let ast::Expr::Name(name) = call.callee()?.unparen() else {
                    return None;
                };
                (name, true)
            }
            _ => return None,
        };
        let ids = if let Some(reaches) = self.reaching_name(&name.name_text(), state) {
            if reaches.is_empty()
                || reaches
                    .iter()
                    .any(|reach| reach.binding.is_none() || !reach.preds.is_empty())
            {
                return None;
            }
            reaches
                .iter()
                .filter_map(|reach| reach.binding)
                .take(17)
                .collect::<Vec<_>>()
        } else {
            self.file
                .scopes
                .resolve(self.scope, &name.name_text())?
                .iter()
                .copied()
                .take(17)
                .collect()
        };
        if ids.is_empty() || ids.len() > 16 {
            return None;
        }
        let mut result: Option<Vec<KnownClass<'a>>> = None;
        let mut exact = true;
        for id in ids {
            let (file, class, constructed) = if inline {
                let (file, class) =
                    self.class_from_binding(self.file, id, None, &mut FxHashSet::default())?;
                (file, class, true)
            } else {
                self.context_instance_class(self.file, id, &mut FxHashSet::default())?
            };
            let mro = self.class_mro(file, class, &mut FxHashSet::default(), &mut 0)?;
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
            if result.as_ref().is_some_and(|previous| {
                previous
                    .iter()
                    .map(KnownClass::identity)
                    .ne(mro.iter().map(KnownClass::identity))
            }) {
                return None;
            }
            exact &= constructed && self.inert_context_initializer(&mro);
            result = Some(mro);
        }
        result.map(|mro| (mro, exact))
    }

    // Exact construction must not expose the newly allocated object to
    // opaque initializer code that can change __class__ or exit dispatch.
    // Known default object initialization and a sole pass body are inert.
    fn inert_context_initializer(&self, mro: &[KnownClass<'_>]) -> bool {
        for class in mro {
            if class.intrinsic {
                return true;
            }
            let ids = class.file.scopes.bindings_in(class.scope, "__init__");
            if ids.is_empty() {
                continue;
            }
            if ids.len() != 1 || self.authority.retired_members.contains("__init__") {
                return false;
            }
            let binding = class.file.scopes.binding(ids[0]);
            if !matches!(binding.kind, BindingKind::Function) {
                return false;
            }
            let Some(function) = node_at(
                &class.file.parse.syntax_node(),
                binding.node_range,
                SyntaxKind::FUNC_DEF,
            )
            .and_then(ast::FuncDef::cast) else {
                return false;
            };
            if function.is_async() || function.decorators().next().is_some() {
                return false;
            }
            let statements: Vec<_> = function
                .body()
                .into_iter()
                .flat_map(|body| body.statements())
                .take(2)
                .collect();
            return matches!(statements.as_slice(), [ast::Stmt::Pass(_)]);
        }
        false
    }

    // The implicit ordinary exit invocation supplies self and three
    // exception arguments. A constant body alone cannot rule out binding
    // TypeError from an incompatible signature.
    fn ordinary_exit_accepts_arguments(function: &ast::FuncDef) -> bool {
        let parameters: Vec<_> = function
            .params()
            .into_iter()
            .flat_map(|parameters| parameters.params())
            .take(17)
            .collect();
        if parameters.len() > 16 {
            return false;
        }
        let mut required = 0;
        let mut positional = 0;
        let mut keyword_only = false;
        let mut variadic = false;
        for parameter in parameters {
            match parameter {
                ast::AnyParam::Plain(parameter) => {
                    if keyword_only {
                        if parameter.default().is_none() {
                            return false;
                        }
                    } else {
                        positional += 1;
                        if parameter.default().is_none() {
                            required += 1;
                        }
                    }
                }
                ast::AnyParam::Star(_) => {
                    variadic = true;
                    keyword_only = true;
                }
                ast::AnyParam::StarSep(_) => keyword_only = true,
                ast::AnyParam::StarStar(_) | ast::AnyParam::Slash(_) => {}
            }
        }
        required <= 4 && (variadic || positional >= 4)
    }

    fn context_literal_suppression(
        &self,
        mro: &[KnownClass<'_>],
        member: &str,
        async_with: bool,
    ) -> ContextSuppression {
        for class in mro {
            if class.intrinsic {
                continue;
            }
            let ids = class.file.scopes.bindings_in(class.scope, member);
            if ids.is_empty() {
                continue;
            }
            if ids.len() != 1 {
                return ContextSuppression::Unknown;
            }
            let binding = class.file.scopes.binding(ids[0]);
            if !matches!(binding.kind, BindingKind::Function) {
                return ContextSuppression::Unknown;
            }
            let Some(function) = node_at(
                &class.file.parse.syntax_node(),
                binding.node_range,
                SyntaxKind::FUNC_DEF,
            )
            .and_then(ast::FuncDef::cast) else {
                return ContextSuppression::Unknown;
            };
            if function.decorators().next().is_some()
                || function.is_async() != async_with
                || !Self::ordinary_exit_accepts_arguments(&function)
            {
                return ContextSuppression::Unknown;
            }
            let statements: Vec<_> = function
                .body()
                .into_iter()
                .flat_map(|body| body.statements())
                .take(2)
                .collect();
            let [ast::Stmt::Return(statement)] = statements.as_slice() else {
                return ContextSuppression::Unknown;
            };
            return match statement.value().map(ast::Expr::unparen) {
                Some(ast::Expr::Literal(value)) if value.kind() == Some(SyntaxKind::FALSE_KW) => {
                    ContextSuppression::False
                }
                Some(ast::Expr::Literal(value)) if value.kind() == Some(SyntaxKind::TRUE_KW) => {
                    ContextSuppression::True
                }
                _ => ContextSuppression::Unknown,
            };
        }
        ContextSuppression::Unknown
    }

    fn suppress_call(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        context: ast::Expr,
        before: rustpy_core::TextSize,
        seen: &mut FxHashSet<BindingId>,
    ) -> Option<(ast::CallExpr, ScopeId)> {
        match context.unparen() {
            ast::Expr::Call(call) => Some((call, scope)),
            ast::Expr::Name(name) => {
                let ids = self.value_binding_ids(file, scope, &name, before)?;
                if ids.len() != 1 || seen.len() >= 16 || !seen.insert(ids[0]) {
                    return None;
                }
                let binding = file.scopes.binding(ids[0]);
                if !matches!(binding.kind, BindingKind::Assignment) {
                    return None;
                }
                self.suppress_call(
                    file,
                    binding.scope,
                    self.expression_at(file, binding.value?)?,
                    binding.range.start(),
                    seen,
                )
            }
            _ => None,
        }
    }

    fn canonical_suppress_exceptions(&self, context: &ast::Expr) -> Option<Vec<SmolStr>> {
        let (call, scope) = self.suppress_call(
            self.file,
            self.scope,
            context.clone(),
            context.syntax().text_range().start(),
            &mut FxHashSet::default(),
        )?;
        let (name, member) = match call.callee()?.unparen() {
            ast::Expr::Name(name) => (name, None),
            ast::Expr::Attribute(attribute) => {
                let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                    return None;
                };
                (name, Some(attribute.attr_text()))
            }
            _ => return None,
        };
        let ids =
            self.value_binding_ids(self.file, scope, &name, call.syntax().text_range().start())?;
        if ids.len() != 1 || self.authority.retired_members.contains("suppress") {
            return None;
        }
        let binding = self.file.scopes.binding(ids[0]);
        let BindingKind::Import(import) = &binding.kind else {
            return None;
        };
        if !matches!(
            (member.as_deref(), import.name.as_deref()),
            (Some("suppress"), None) | (None, Some("suppress"))
        ) {
            return None;
        }
        let target = self
            .authority
            .project_imports
            .get(&(self.file.id, ids[0]))?;
        if !target.is_stub
            || target.module_name.as_deref() != Some("contextlib")
            || target.path != std::path::Path::new("<typeshed>/contextlib.pyi")
        {
            return None;
        }
        let arguments: Vec<_> = call
            .arg_list()
            .into_iter()
            .flat_map(|arguments| arguments.args())
            .take(17)
            .collect();
        if arguments.len() > 16 {
            return None;
        }
        let mut names = Vec::new();
        for argument in arguments {
            let ast::AnyArg::Positional(argument) = argument else {
                return None;
            };
            let ast::Expr::Name(name) = argument.expr()?.unparen() else {
                return None;
            };
            if name
                .name_token()
                .is_some_and(|token| self.info.refs.contains_key(&token.text_range().start()))
            {
                // Captured unknown prepared mappings/lexical bindings cannot
                // be substituted with builtin exception spelling.
                return None;
            }
            let name = name.name_text();
            // Deliberately finite builtin exception identities; shadowing or
            // star imports removes the canonical proof, never name-only trust.
            if !matches!(
                name.as_str(),
                "BaseException"
                    | "SystemExit"
                    | "KeyboardInterrupt"
                    | "GeneratorExit"
                    | "Exception"
                    | "RuntimeError"
                    | "ValueError"
                    | "TypeError"
                    | "NameError"
                    | "UnboundLocalError"
                    | "KeyError"
                    | "IndexError"
                    | "LookupError"
                    | "OSError"
                    | "ZeroDivisionError"
                    | "ArithmeticError"
                    | "AssertionError"
                    | "StopIteration"
            ) || self.file.scopes.resolve(scope, &name).is_some()
                || self
                    .file
                    .scopes
                    .scopes
                    .iter()
                    .any(|scope| !scope.star_imports.is_empty())
            {
                return None;
            }
            names.push(SmolStr::new(name));
        }
        Some(names)
    }

    pub(super) fn context_declared_contract(
        &self,
        context: &ast::Expr,
        state: &State,
        async_with: bool,
    ) -> ContextContract {
        if !async_with {
            if let Some(exceptions) = self.canonical_suppress_exceptions(context) {
                return ContextContract {
                    entry_terminal: false,
                    exit_terminal: false,
                    suppression: ContextSuppression::Exceptions(exceptions),
                    exit_may_raise: false,
                };
            }
        }
        let Some((mro, exact_receiver)) = self.context_mro(context, state) else {
            return ContextContract::default();
        };
        let entry = if async_with {
            "__aenter__"
        } else {
            "__enter__"
        };
        let exit = if async_with { "__aexit__" } else { "__exit__" };
        let (file, class) = (mro[0].file, mro[0].scope);
        let class = node_at(
            &file.parse.syntax_node(),
            file.scopes.scope(class).range,
            SyntaxKind::CLASS_DEF,
        )
        .and_then(ast::ClassDef::cast);
        let Some(class) = class else {
            return ContextContract::default();
        };
        let suppression = if !exact_receiver || self.authority.retired_members.contains(exit) {
            ContextSuppression::Unknown
        } else {
            self.context_literal_suppression(&mro, exit, async_with)
        };
        let exit_may_raise = matches!(suppression, ContextSuppression::Unknown);
        ContextContract {
            entry_terminal: self
                .receiver_method_contract(file, class.clone(), entry, true)
                .is_some_and(|contract| contract.terminates(async_with)),
            exit_terminal: self
                .receiver_method_contract(file, class, exit, true)
                .is_some_and(|contract| contract.terminates(async_with)),
            suppression,
            exit_may_raise,
        }
    }

    fn method_contract(
        &self,
        file: &FileInfo,
        scope: ScopeId,
        name: &str,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
    ) -> Option<Contract> {
        let ids = file.scopes.bindings_in(scope, name);
        if ids.len() != 1 || !matches!(file.scopes.binding(ids[0]).kind, BindingKind::Function) {
            return None;
        }
        self.contract(file, ids[0], None, seen)
    }

    fn class_mro<'a>(
        &'a self,
        file: &'a FileInfo,
        class: ast::ClassDef,
        seen: &mut FxHashSet<(rustpy_core::FileId, ScopeId)>,
        budget: &mut usize,
    ) -> Option<Vec<KnownClass<'a>>> {
        // Admit only a bounded direct argument prefix before collecting
        // MRO input sequences; repeated intrinsic object bases charge this
        // bound too, rather than bypassing the declared-class node budget.
        let arguments: Vec<_> = class
            .arguments()
            .into_iter()
            .flat_map(|arguments| arguments.args())
            .take(17)
            .collect();
        if arguments.len() > 16
            || arguments
                .iter()
                .any(|argument| !matches!(argument, ast::AnyArg::Positional(_)))
        {
            return None;
        }
        let scope = self.class_shape(file, &class)?;
        if *budget >= 16 || !seen.insert((file.id, scope)) {
            return None;
        }
        *budget += 1;
        let result = (|| {
            let mut bases = Vec::new();
            let mut sequences = Vec::new();
            let defining = file.scopes.scope(scope).parent?;
            for argument in arguments {
                let ast::AnyArg::Positional(argument) = argument else {
                    return None;
                };
                let base = argument.expr()?;
                let (name, attribute) = match base.unparen() {
                    ast::Expr::Name(name) => (name, None),
                    ast::Expr::Attribute(attribute) => {
                        let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                            return None;
                        };
                        (name, Some(attribute.attr_text()))
                    }
                    _ => return None,
                };
                // Include intrinsic object in C3 ordering, even though its
                // slots cannot supply a Never contract in this proof.
                if attribute.is_none()
                    && name.name_text() == "object"
                    && file.scopes.resolve(defining, "object").is_none()
                    && file
                        .scopes
                        .scopes
                        .iter()
                        .all(|scope| scope.star_imports.is_empty())
                {
                    let object = KnownClass {
                        file,
                        scope: ScopeId(0),
                        intrinsic: true,
                    };
                    bases.push(object.clone());
                    sequences.push(vec![object]);
                    continue;
                }
                let ids = self.value_binding_ids(
                    file,
                    defining,
                    &name,
                    class.syntax().text_range().start(),
                )?;
                if ids.len() != 1 {
                    return None;
                }
                let (base_file, base_class) = self.class_from_binding(
                    file,
                    ids[0],
                    attribute.as_deref(),
                    &mut FxHashSet::default(),
                )?;
                let base_mro = self.class_mro(base_file, base_class, seen, budget)?;
                let first = base_mro.first()?.clone();
                if bases
                    .iter()
                    .any(|base: &KnownClass<'_>| base.identity() == first.identity())
                {
                    return None;
                }
                bases.push(first);
                sequences.push(base_mro);
            }
            if bases.is_empty() {
                let object = KnownClass {
                    file,
                    scope: ScopeId(0),
                    intrinsic: true,
                };
                bases.push(object.clone());
                sequences.push(vec![object]);
            }
            sequences.push(bases);
            let mut mro = vec![KnownClass {
                file,
                scope,
                intrinsic: false,
            }];
            while sequences.iter().any(|sequence| !sequence.is_empty()) {
                let candidate = sequences
                    .iter()
                    .filter_map(|sequence| sequence.first())
                    .find(|candidate| {
                        sequences.iter().all(|sequence| {
                            !sequence
                                .iter()
                                .skip(1)
                                .any(|later| later.identity() == candidate.identity())
                        })
                    })?
                    .clone();
                mro.push(candidate.clone());
                if mro.len() > 16 {
                    return None;
                }
                for sequence in &mut sequences {
                    if sequence
                        .first()
                        .is_some_and(|first| first.identity() == candidate.identity())
                    {
                        sequence.remove(0);
                    }
                }
            }
            Some(mro)
        })();
        seen.remove(&(file.id, scope));
        result
    }

    fn mro_method_contract(
        &self,
        mro: &[KnownClass<'_>],
        name: &str,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
    ) -> Option<Contract> {
        for class in mro {
            if class.intrinsic {
                continue;
            }
            if !class.file.scopes.bindings_in(class.scope, name).is_empty() {
                return self.method_contract(class.file, class.scope, name, seen);
            }
        }
        None
    }

    // Narrow captured-source metaclass producer. No live inference or imports.
    // Only the exact single metaclass keyword and a direct unchanged type base
    // are admitted; inherited/dynamic metaclass selection remains unknown.
    fn direct_metaclass_constructor_contract(
        &self,
        file: &FileInfo,
        class: &ast::ClassDef,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
    ) -> Option<Contract> {
        let scope = self.class_shape(file, class)?;
        let defining = file.scopes.scope(scope).parent?;
        let mut arguments = class.arguments()?.args();
        let ast::AnyArg::Keyword(meta) = arguments.next()? else {
            return None;
        };
        if meta.name_text() != "metaclass" || arguments.next().is_some() {
            return None;
        }
        let (name, member) = match meta.value()?.unparen() {
            ast::Expr::Name(name) => (name, None),
            ast::Expr::Attribute(attribute) => {
                let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                    return None;
                };
                (name, Some(attribute.attr_text()))
            }
            _ => return None,
        };
        let ids = self.value_binding_ids(file, defining, &name, class.text_range().start())?;
        if ids.len() != 1 {
            return None;
        }
        let (meta_file, meta_class) =
            self.class_from_binding(file, ids[0], member.as_deref(), seen)?;
        let meta_scope = self.class_shape(meta_file, &meta_class)?;
        let outer = meta_file.scopes.scope(meta_scope).parent?;
        let mut bases = meta_class.arguments()?.args();
        let ast::AnyArg::Positional(base) = bases.next()? else {
            return None;
        };
        let ast::Expr::Name(base) = base.expr()?.unparen() else {
            return None;
        };
        if bases.next().is_some()
            || base.name_text() != "type"
            || meta_file.scopes.resolve(outer, "type").is_some()
            || meta_file
                .scopes
                .scopes
                .iter()
                .any(|scope| !scope.star_imports.is_empty())
            || self.authority.retired_members.contains("type")
        {
            return None;
        }
        // Namespace factories may replace the selected __call__ or its annotation.
        for member in ["__prepare__", "__new__", "__init__", "__init_subclass__"] {
            if self.authority.retired_members.contains(member)
                || !meta_file.scopes.bindings_in(meta_scope, member).is_empty()
            {
                return None;
            }
        }
        match self.method_contract(meta_file, meta_scope, "__call__", seen)? {
            Contract::Sync => Some(Contract::Sync),
            Contract::Async => None,
        }
    }

    pub(super) fn declared_constructor_contract(
        &self,
        file: &FileInfo,
        id: BindingId,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
    ) -> Option<Contract> {
        let class = node_at(
            &file.parse.syntax_node(),
            file.scopes.binding(id).node_range,
            SyntaxKind::CLASS_DEF,
        )
        .and_then(ast::ClassDef::cast)?;
        if class.arguments().is_some_and(|arguments| {
            arguments
                .keywords()
                .any(|keyword| keyword.name_text() == "metaclass")
        }) {
            return self.direct_metaclass_constructor_contract(file, &class, seen);
        }
        let mro = self.class_mro(file, class, &mut FxHashSet::default(), &mut 0)?;
        let custom_new = mro.iter().any(|class| {
            !class.intrinsic
                && !class
                    .file
                    .scopes
                    .bindings_in(class.scope, "__new__")
                    .is_empty()
        });
        // A custom __new__ may return a foreign object. Only its own
        // synchronous Never contract can terminate construction in this proof.
        let contract = if custom_new {
            self.mro_method_contract(&mro, "__new__", seen)?
        } else {
            self.mro_method_contract(&mro, "__init__", seen)?
        };
        match contract {
            Contract::Sync => Some(Contract::Sync),
            Contract::Async => None,
        }
    }

    pub(super) fn declared_instance_contract(
        &self,
        file: &FileInfo,
        id: BindingId,
        call: &ast::CallExpr,
        seen: &mut FxHashSet<(rustpy_core::FileId, BindingId)>,
    ) -> Option<Contract> {
        let binding = file.scopes.binding(id);
        let (name, attribute) = match call.callee()?.unparen() {
            ast::Expr::Name(name) => (name, None),
            ast::Expr::Attribute(attribute) => {
                let ast::Expr::Name(name) = attribute.object()?.unparen() else {
                    return None;
                };
                (name, Some(attribute.attr_text()))
            }
            _ => return None,
        };
        let ids = self.value_binding_ids(file, binding.scope, &name, binding.range.start())?;
        if ids.len() != 1 {
            return None;
        }
        let (class_file, class) = self.class_from_binding(
            file,
            ids[0],
            attribute.as_deref(),
            &mut FxHashSet::default(),
        )?;
        let mro = self.class_mro(class_file, class, &mut FxHashSet::default(), &mut 0)?;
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
        self.mro_method_contract(&mro, "__call__", seen)
    }
}

#[derive(Clone)]
struct KnownClass<'a> {
    file: &'a FileInfo,
    scope: ScopeId,
    intrinsic: bool,
}
impl KnownClass<'_> {
    fn identity(&self) -> (bool, rustpy_core::FileId, ScopeId) {
        if self.intrinsic {
            (true, rustpy_core::FileId(0), ScopeId(0))
        } else {
            (false, self.file.id, self.scope)
        }
    }
}
