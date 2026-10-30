//! Native type proposals from existing semantic evidence. No value or control
//! flow is rewritten: an incomplete/unknown inference produces no proposal.
use super::*;
use rustphp_semantic::php::infer::{Analyzer, Env};

#[derive(Clone, Copy, PartialEq)]
enum Position {
    Parameter,
    Property,
    Return,
}

fn native_type(
    db: &PhpDb,
    ty: &PhpType,
    names: &NameContext,
    level: (u8, u8),
    position: Position,
    union_member: bool,
) -> Option<String> {
    use PhpType as P;
    let base = ty.base_type();
    if &base != ty {
        return native_type(db, &base, names, level, position, union_member);
    }
    let word = match ty {
        P::Mixed | P::Resource | P::Template(_) => return None,
        P::Never if position == Position::Return && level >= (8, 1) => "never",
        P::Void if position == Position::Return && level >= (7, 1) => "void",
        P::Null if union_member && level >= (8, 0) || level >= (8, 2) => "null",
        P::True if union_member && level >= (8, 2) => "true",
        P::False if union_member && level >= (8, 0) => "false",
        P::Bool | P::True | P::False if level >= (7, 0) => "bool",
        P::Int if level >= (7, 0) => "int",
        P::Float if level >= (7, 0) => "float",
        P::String | P::ClassString(_) if level >= (7, 0) => "string",
        P::Array { .. } | P::Shape(_) => "array",
        P::Iterable { .. } if level >= (7, 1) => "iterable",
        P::Object if level >= (7, 2) => "object",
        P::Callable if position != Position::Property => "callable",
        P::CallableSignature(signature) if signature.is_closure => {
            return Some(rustphp_semantic::php::signature::short_type(
                &P::named("Closure"),
                names,
            ));
        }
        P::CallableSignature(_) if position != Position::Property => "callable",
        P::Static if position == Position::Return && level >= (8, 0) => "static",
        P::SelfType => "self",
        P::Parent => "parent",
        P::Named { fqn, .. } => {
            if fqn.eq_ignore_ascii_case("Closure") {
                return Some(rustphp_semantic::php::signature::short_type(
                    &P::named(fqn),
                    names,
                ));
            }
            let class = db.class(fqn)?;
            if class.kind == ClassKind::Trait || class.kind == ClassKind::Enum && level < (8, 1) {
                return None;
            }
            return Some(rustphp_semantic::php::signature::short_type(
                &P::named(fqn),
                names,
            ));
        }
        P::Intersection(items) if level >= (8, 1) && items.len() >= 2 => {
            if !items.iter().all(|t| matches!(t, P::Named { .. })) {
                return None;
            }
            return items
                .iter()
                .map(|t| native_type(db, t, names, level, position, false))
                .collect::<Option<Vec<_>>>()
                .map(|parts| parts.join("&"));
        }
        P::Union(items) => {
            let object = items.contains(&P::Object);
            let iterable = items.iter().any(|t| matches!(t, P::Iterable { .. }));
            let items = items.iter().filter(|item| {
                if object && (matches!(item,P::Named{..}|P::Intersection(_)|P::SelfType|P::Static|P::Parent) || matches!(item, P::CallableSignature(signature) if signature.is_closure)) {return false;}
                if iterable && matches!(item,P::Array{..}|P::Shape(_)) {return false;}
                if iterable && matches!(item,P::Named{fqn,..} if fqn.eq_ignore_ascii_case("Traversable") || db.is_subclass(fqn,"Traversable")) {return false;}
                if let P::Intersection(members)=item {
                    if members.iter().any(|member|items.contains(member)) {return false;}
                }
                true
            }).cloned().collect::<Vec<_>>();
            let mut projected = Vec::new();
            for item in items {
                let item = match item {
                    P::Array { .. } | P::Shape(_) => P::mixed_array(),
                    P::Iterable { .. } => P::Iterable {
                        key: Box::new(P::Mixed),
                        value: Box::new(P::Mixed),
                    },
                    P::Named { fqn, .. } => P::named(fqn),
                    P::CallableSignature(signature) if signature.is_closure => P::named("Closure"),
                    P::CallableSignature(_) => P::Callable,
                    item => item,
                };
                if !projected.contains(&item) {
                    projected.push(item);
                }
            }
            let items = projected;
            if items.len() == 1 {
                return native_type(db, &items[0], names, level, position, false);
            }
            if items
                .iter()
                .any(|t| matches!(t, P::Mixed | P::Never | P::Void))
            {
                return None;
            }
            let not_null = items.iter().filter(|t| **t != P::Null).collect::<Vec<_>>();
            if items.len() == 2
                && not_null.len() == 1
                && !matches!(not_null[0], P::Intersection(_))
                && level >= (7, 1)
            {
                let inner = native_type(db, not_null[0], names, level, position, false)?;
                return Some(format!("?{inner}"));
            }
            if level < (8, 0) {
                return None;
            }
            let mut parts = Vec::new();
            for item in &items {
                let text = native_type(db, item, names, level, position, true)?;
                if matches!(item, P::Intersection(_)) {
                    if level < (8, 2) {
                        return None;
                    }
                    parts.push(format!("({text})"));
                } else if !parts.contains(&text) {
                    parts.push(text);
                }
            }
            // PHP requires bool instead of the redundant true|false union.
            if parts.iter().any(|p| p == "true") && parts.iter().any(|p| p == "false") {
                parts.push("bool".into());
            }
            if parts.iter().any(|p| p == "bool") {
                parts.retain(|p| p != "false" && p != "true");
            }
            parts.sort();
            parts.dedup();
            return Some(parts.join("|"));
        }
        _ => return None,
    };
    if position == Position::Return && level < (7, 0)
        || position == Position::Property && level < (7, 4)
    {
        return None;
    }
    Some(word.into())
}

#[derive(Default)]
struct Flow {
    fall: bool,
    returns: Vec<PhpType>,
    bare: bool,
    uncertain: bool,
}
impl Flow {
    fn continuing() -> Self {
        Self {
            fall: true,
            ..Self::default()
        }
    }
    fn alternatives(mut self, other: Self) -> Self {
        self.fall |= other.fall;
        self.returns.extend(other.returns);
        self.bare |= other.bare;
        self.uncertain |= other.uncertain;
        self
    }
}

impl Cx<'_> {
    fn inferred_native(
        &mut self,
        node: &PhpSyntaxNode,
        ty: &PhpType,
        position: Position,
    ) -> Option<String> {
        let level = self.options.level();
        if position == Position::Property && level < (7, 4)
            || position == Position::Return && level < (7, 0)
        {
            return None;
        }
        let names = self.names(node);
        native_type(self.db, ty, &names, level, position, false)
    }

    fn isolated_type(&mut self, expr: &PhpSyntaxNode) -> PhpType {
        let mut analyzer = Analyzer::new(
            self.db,
            self.names(expr).as_ref().clone(),
            self.enclosing_class(expr),
        );
        analyzer.expr(expr, &mut Env::default())
    }

    fn inherited_contract(&self, node: &PhpSyntaxNode, kind: MemberKind, name: &str) -> bool {
        let Some(class) = self.enclosing_class(node) else {
            return false;
        };
        class
            .parent
            .iter()
            .chain(class.interfaces.iter())
            .chain(class.traits.iter())
            .any(|parent| {
                self.db.class(parent).is_none()
                    || self
                        .db
                        .member(&PhpType::named(parent), kind, name)
                        .is_some()
            })
    }

    pub(super) fn inferred_parameter(&mut self, param: &ast::Param, out: &mut Vec<PhpIntention>) {
        if param.ty().is_some() || param.by_ref() || param.is_variadic() {
            return;
        }
        let Some(function) = param.syntax().ancestors().find_map(FunctionLike::cast) else {
            return;
        };
        // Magic method signatures impose their own parameter contracts.
        if matches!(function, FunctionLike::MethodDecl(_))
            && function.name().is_some_and(|n| {
                let name = n.name().to_ascii_lowercase();
                name.starts_with("__") && name != "__construct" && name != "__invoke"
            })
        {
            return;
        }
        if matches!(function, FunctionLike::MethodDecl(_))
            && function.name().is_some_and(|n| {
                self.inherited_contract(function.syntax(), MemberKind::Method, &n.name())
            })
        {
            return;
        }
        let Some(default) = param.default() else {
            return;
        };
        if self.options.level() < (8, 1)
            && default
                .syntax()
                .descendants()
                .any(|n| kind(&n) == Some(N::NewExpr))
        {
            return;
        }
        let ty = self.isolated_type(default.syntax());
        if matches!(
            ty,
            PhpType::Null | PhpType::Mixed | PhpType::Never | PhpType::Void
        ) {
            return;
        }
        let position = if param.is_promoted() {
            Position::Property
        } else {
            Position::Parameter
        };
        let Some(written) = self.inferred_native(param.syntax(), &ty, position) else {
            return;
        };
        let Some(variable) = param.variable() else {
            return;
        };
        out.push(edit(
            format!("Add declared type '{written}' from default (inferred)"),
            vec![(
                TextRange::empty(variable.text_range().start()),
                format!("{written} "),
            )],
        ));
    }

    fn flow_list(&mut self, list: &PhpSyntaxNode, depth: usize) -> Flow {
        if depth > 64 {
            return Flow {
                uncertain: true,
                ..Flow::continuing()
            };
        }
        let mut flow = Flow::continuing();
        for statement in list.children().filter(|c| Stmt::can_cast(c.kind())) {
            if !flow.fall {
                break;
            }
            let next = self.flow_statement(&statement, depth + 1);
            flow.fall = next.fall;
            flow.returns.extend(next.returns);
            flow.bare |= next.bare;
            flow.uncertain |= next.uncertain;
        }
        flow
    }
    fn flow_statement(&mut self, node: &PhpSyntaxNode, depth: usize) -> Flow {
        if depth > 64 {
            return Flow {
                uncertain: true,
                ..Flow::continuing()
            };
        }
        match kind(node) {
            Some(N::Block | N::AltBlock) => self.flow_list(node, depth + 1),
            Some(N::ReturnStmt) => {
                let Some(statement) = ast::ReturnStmt::cast(node.clone()) else {
                    return Flow::continuing();
                };
                match statement.expr() {
                    Some(expr) => {
                        let ty = self.type_of(expr.syntax()).unwrap_or(PhpType::Mixed);
                        if ty == PhpType::Never {
                            Flow::default()
                        } else {
                            Flow {
                                returns: vec![ty],
                                ..Flow::default()
                            }
                        }
                    }
                    None => Flow {
                        bare: true,
                        ..Flow::default()
                    },
                }
            }
            Some(N::ExprStmt) => {
                let Some(expr) = ast::ExprStmt::cast(node.clone()).and_then(|s| s.expr()) else {
                    return Flow::continuing();
                };
                if matches!(expr, Expr::ThrowExpr(_) | Expr::ExitExpr(_))
                    || self.type_of(expr.syntax()) == Some(PhpType::Never)
                    || self.terminating_call(expr.syntax())
                {
                    Flow::default()
                } else {
                    Flow::continuing()
                }
            }
            Some(N::IfStmt) => {
                let Some(statement) = ast::IfStmt::cast(node.clone()) else {
                    return Flow::continuing();
                };
                let body = node
                    .children()
                    .find(|n| Stmt::can_cast(n.kind()) || kind(n) == Some(N::AltBlock));
                let mut flow =
                    body.map_or_else(Flow::continuing, |b| self.flow_statement(&b, depth + 1));
                for clause in statement
                    .else_ifs()
                    .map(|c| c.syntax().clone())
                    .chain(statement.else_clause().map(|c| c.syntax().clone()))
                {
                    let next = clause
                        .children()
                        .find(|n| Stmt::can_cast(n.kind()) || kind(n) == Some(N::AltBlock))
                        .map_or_else(Flow::continuing, |b| self.flow_statement(&b, depth + 1));
                    flow = flow.alternatives(next);
                }
                if statement.else_clause().is_none() {
                    flow.fall = true;
                }
                flow
            }
            Some(N::TryStmt) => {
                let Some(statement) = ast::TryStmt::cast(node.clone()) else {
                    return Flow::continuing();
                };
                let mut flow = statement
                    .body()
                    .map_or_else(Flow::continuing, |b| self.flow_list(b.syntax(), depth + 1));
                for catch in statement.catches() {
                    let next = catch
                        .syntax()
                        .children()
                        .find(|n| kind(n) == Some(N::Block))
                        .map_or_else(Flow::continuing, |b| self.flow_list(&b, depth + 1));
                    flow = flow.alternatives(next);
                }
                if let Some(finally) = statement.finally() {
                    let final_flow = finally
                        .syntax()
                        .children()
                        .find(|n| kind(n) == Some(N::Block))
                        .map_or_else(Flow::continuing, |b| self.flow_list(&b, depth + 1));
                    if !final_flow.fall {
                        return final_flow;
                    }
                    flow.returns.extend(final_flow.returns);
                    flow.bare |= final_flow.bare;
                    flow.uncertain |= final_flow.uncertain;
                }
                flow
            }
            Some(N::WhileStmt | N::ForStmt) => {
                let infinite = if kind(node) == Some(N::WhileStmt) {
                    node.children().find_map(Expr::cast).is_some_and(|e| {
                        e.syntax()
                            .text()
                            .to_string()
                            .trim()
                            .eq_ignore_ascii_case("true")
                    })
                } else {
                    node.children()
                        .filter(|n| kind(n) == Some(N::ForExprList))
                        .nth(1)
                        .is_some_and(|n| {
                            n.children().next().is_none()
                                && ast::significant_tokens(&n).next().is_none()
                        })
                };
                let body = node.children().filter(|n| Stmt::can_cast(n.kind())).last();
                if infinite
                    && body.as_ref().is_some_and(|b| {
                        !own_descendants(b).any(|n| {
                            matches!(kind(&n), Some(N::BreakStmt | N::GotoStmt | N::ReturnStmt))
                        })
                    })
                {
                    Flow::default()
                } else {
                    Flow {
                        uncertain: true,
                        ..Flow::continuing()
                    }
                }
            }
            Some(
                N::SwitchStmt
                | N::ForeachStmt
                | N::DoWhileStmt
                | N::GotoStmt
                | N::BreakStmt
                | N::ContinueStmt,
            ) => Flow {
                uncertain: true,
                ..Flow::continuing()
            },
            _ => Flow::continuing(),
        }
    }

    pub(super) fn inferred_function_return(&mut self, func: &FunctionLike) -> Option<PhpType> {
        let body = func.body()?;
        if own_descendants(body.syntax()).any(|n| {
            matches!(
                kind(&n),
                Some(N::YieldExpr | N::YieldFromExpr | N::GotoStmt)
            )
        }) {
            return None;
        }
        let flow = self.flow_list(body.syntax(), 0);
        if flow.uncertain {
            return None;
        }
        if flow.returns.is_empty() && !flow.bare && !flow.fall {
            return Some(PhpType::Never);
        }
        if flow.returns.is_empty() {
            return Some(PhpType::Void);
        }
        if flow.fall || flow.bare || flow.returns.iter().any(|t| !t.is_known()) {
            return None;
        }
        Some(PhpType::union(flow.returns))
    }

    pub(super) fn inferred_return_action(
        &mut self,
        func: &FunctionLike,
        ty: PhpType,
        at: TextSize,
        out: &mut Vec<PhpIntention>,
    ) -> bool {
        if matches!(ty, PhpType::Void) {
            return false;
        }
        let Some(written) = self.inferred_native(func.syntax(), &ty, Position::Return) else {
            return false;
        };
        out.push(edit(
            format!("Add declared return type '{written}' (inferred)"),
            vec![(TextRange::empty(at), format!(": {written}"))],
        ));
        true
    }

    pub(super) fn inferred_property(
        &mut self,
        property: &ast::PropertyDecl,
        out: &mut Vec<PhpIntention>,
    ) {
        if property.ty().is_some()
            || property.hooks().next().is_some()
            || self.options.level() < (7, 4)
        {
            return;
        }
        let Some(modifiers) = property.modifiers() else {
            return;
        };
        if modifiers.has(ast::Modifier::Static) {
            return;
        }
        let Some(class_node) = property.syntax().ancestors().find_map(ClassLike::cast) else {
            return;
        };
        let items = property.items().collect::<Vec<_>>();
        let mut types = Vec::new();
        for item in items {
            let Some(name) = item.name() else {
                return;
            };
            if self.inherited_contract(property.syntax(), MemberKind::Property, &name) {
                return;
            }
            if let Some(default) = item.default() {
                types.push(self.isolated_type(default.syntax()));
            } else {
                // No implicit-null property becomes uninitialized merely from
                // a write elsewhere: require an unconditional constructor prefix.
                let Some(constructor) = class_node
                    .members()
                    .filter_map(|m| match m {
                        Member::MethodDecl(m)
                            if m.name()
                                .is_some_and(|n| n.name().eq_ignore_ascii_case("__construct")) =>
                        {
                            Some(m)
                        }
                        _ => None,
                    })
                    .next()
                else {
                    return;
                };
                let Some(body) = constructor.body() else {
                    return;
                };
                let mut initialized = false;
                for statement in body.statements() {
                    let Some(assignment) = (match statement {
                        Stmt::ExprStmt(s) => s
                            .expr()
                            .and_then(|e| ast::AssignExpr::cast(e.syntax().clone())),
                        _ => None,
                    }) else {
                        break;
                    };
                    let Some(Expr::PropertyFetch(target)) = assignment.target() else {
                        break;
                    };
                    if target
                        .object()
                        .is_none_or(|o| o.syntax().text().to_string().trim() != "$this")
                        || assignment.by_ref()
                        || assignment
                            .op()
                            .is_none_or(|o| o.kind().token() != Some(T::Eq))
                    {
                        break;
                    }
                    let Some(value) = assignment.value() else {
                        break;
                    };
                    if value.syntax().descendants().any(|n| {
                        kind(&n) == Some(N::Variable) && n.text().to_string().trim() == "$this"
                    }) {
                        break;
                    }
                    if target.name().is_some_and(|n| n.name() == name) {
                        types.push(self.type_of(value.syntax()).unwrap_or(PhpType::Mixed));
                        initialized = true;
                        break;
                    }
                }
                if !initialized {
                    return;
                }
            }
            // Include known later assignments instead of choosing only the
            // initializer's narrow type. Indirect/compound writes are refused.
            for target in class_node
                .syntax()
                .descendants()
                .filter_map(ast::PropertyFetch::cast)
                .filter(|p| {
                    p.name().is_some_and(|n| n.name() == name)
                        && p.object()
                            .is_some_and(|o| o.syntax().text().to_string().trim() == "$this")
                })
            {
                if target
                    .syntax()
                    .ancestors()
                    .find_map(ClassLike::cast)
                    .as_ref()
                    != Some(&class_node)
                {
                    continue;
                }
                let Some(parent) = target.syntax().parent() else {
                    continue;
                };
                if let Some(assignment) = ast::AssignExpr::cast(parent.clone()) {
                    if assignment.by_ref() {
                        return;
                    }
                    if assignment
                        .target()
                        .is_some_and(|t| t.syntax() == target.syntax())
                    {
                        if assignment.by_ref()
                            || assignment
                                .op()
                                .is_none_or(|o| o.kind().token() != Some(T::Eq))
                        {
                            return;
                        }
                        let Some(value) = assignment.value() else {
                            return;
                        };
                        types.push(self.type_of(value.syntax()).unwrap_or(PhpType::Mixed));
                    }
                } else if matches!(
                    kind(&parent),
                    Some(N::PrefixExpr | N::PostfixExpr | N::Arg | N::UnsetStmt | N::ForeachStmt)
                ) {
                    return;
                }
            }
        }
        if types.is_empty()
            || types
                .iter()
                .any(|t| !t.is_known() || matches!(t, PhpType::Void | PhpType::Never))
        {
            return;
        }
        let ty = PhpType::union(types);
        if ty == PhpType::Null {
            return;
        }
        let Some(written) = self.inferred_native(property.syntax(), &ty, Position::Property) else {
            return;
        };
        out.push(edit(
            format!("Add declared property type '{written}' (inferred)"),
            vec![(
                TextRange::empty(modifiers.syntax().text_range().end()),
                format!(" {written}"),
            )],
        ));
    }
}

#[cfg(test)]
mod scalar_native_tests {
    use super::*;
    use rustphp_semantic::php::MemorySource;
    use std::{path::Path, sync::Arc};
    #[test]
    fn live_native_intention_projects_literals_to_legal_declarations() {
        let source = MemorySource::new();
        let code = "<?php function answer(){return 42;} function text(){return 'ready';}";
        source.insert("/p/native.php", code);
        let db = PhpDb::new(Arc::new(source));
        for (name, native) in [("answer", "int"), ("text", "string")] {
            let actions = crate::php::intentions::intentions_at(
                &db,
                Path::new("/p/native.php"),
                TextSize::new(code.find(name).unwrap() as u32),
                &Options::default(),
                &|_| Vec::new(),
            );
            let action = actions
                .iter()
                .find(|action| {
                    action.title == format!("Add declared return type '{native}' (inferred)")
                })
                .unwrap();
            assert!(action
                .edits
                .iter()
                .any(|(_, replacement)| replacement == &format!(": {native}")));
            assert!(!action.edits.iter().any(
                |(_, replacement)| replacement.contains("42") || replacement.contains("ready")
            ));
        }
    }
}
