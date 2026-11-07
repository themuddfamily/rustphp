//! Binding existence is independent of value precision and reference cells.
use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefinitionState {
    Defined,
    MaybeUndefined,
    Undefined,
    Unknown,
}
impl DefinitionState {
    pub fn join(self, other: Self) -> Self {
        use DefinitionState::*;
        match (self, other) {
            (a, b) if a == b => a,
            (Unknown, _) | (_, Unknown) => Unknown,
            _ => MaybeUndefined,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VariableAccessKind {
    Read,
    QuietRead,
    Write,
    Unset,
    Reference,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableAccess {
    pub name: String,
    pub kind: VariableAccessKind,
    pub definition: DefinitionState,
}
/// Finite runtime symbol names; broad strings/objects and precision-dependent
/// float conversions remain unknown. Bound both fanout and total name bytes.
pub fn finite_variable_names(ty: &PhpType) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut bytes = 0;
    for ty in ty.members() {
        let candidates = match ty {
            PhpType::StringLiteral(value) => vec![value.clone()],
            PhpType::IntLiteral(value) => vec![value.to_string()],
            PhpType::True => vec!["1".into()],
            PhpType::False | PhpType::Null => vec![String::new()],
            PhpType::Bool => vec![String::new(), "1".into()],
            _ => return None,
        };
        for name in candidates {
            // Cached object-place paths use this separator. Do not conflate a
            // deliberately unusual PHP symbol with a cached property place.
            if name == "this" || name.contains("->") {
                return None;
            }
            bytes += name.len();
            if bytes > 64 * 1024 || names.len() >= 256 {
                return None;
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    (!names.is_empty()).then_some(names)
}
impl Analyzer<'_> {
    pub(super) fn indirect_names(&self, node: &PhpSyntaxNode, env: &Env) -> Option<Vec<String>> {
        let expression = exprs(node).into_iter().next()?;
        let ty = self
            .out
            .type_of(&expression)
            .cloned()
            .or_else(|| var_name(&expression).and_then(|name| env.get(&name).cloned()))
            .unwrap_or_else(|| {
                ast::Expr::cast(expression).map_or(PhpType::Mixed, |expr| {
                    super::super::model::literal_type(&expr)
                })
            });
        finite_variable_names(&ty)
    }
    pub(super) fn variable_event(
        &mut self,
        node: &PhpSyntaxNode,
        name: String,
        kind: VariableAccessKind,
        definition: DefinitionState,
    ) {
        let accesses = self
            .out
            .variable_accesses
            .entry(node.text_range())
            .or_default();
        if let Some(old) = accesses
            .iter_mut()
            .find(|access| access.name == name && access.kind == kind)
        {
            old.definition = old.definition.join(definition);
        } else {
            accesses.push(VariableAccess {
                name,
                kind,
                definition,
            });
        }
    }
    pub(super) fn read_variable(
        &mut self,
        node: &PhpSyntaxNode,
        name: &str,
        env: &mut Env,
    ) -> PhpType {
        let kind = access_kind(node);
        let definition = if superglobal(name) && kind != VariableAccessKind::Reference {
            DefinitionState::Defined
        } else {
            env.definition(name)
        };
        self.variable_event(node, name.into(), kind, definition);
        if kind == VariableAccessKind::Reference {
            self.materialize_reference(node, env);
        }
        if definition == DefinitionState::Undefined
            && matches!(
                kind,
                VariableAccessKind::QuietRead | VariableAccessKind::Reference
            )
        {
            return PhpType::Null;
        }
        let ty = env.get(name).cloned().unwrap_or(PhpType::Mixed);
        if definition == DefinitionState::MaybeUndefined {
            PhpType::nullable(ty)
        } else {
            ty
        }
    }
    pub(super) fn read_indirect_variable(
        &mut self,
        node: &PhpSyntaxNode,
        env: &mut Env,
    ) -> PhpType {
        for expression in exprs(node) {
            if self.expr(&expression, env) == PhpType::Never {
                return PhpType::Never;
            }
        }
        let Some(names) = self.indirect_names(node, env) else {
            if access_kind(node) == VariableAccessKind::Reference {
                env.unknown_symbols(false);
                env.unknown_binding();
            }
            self.out
                .symbol_calls
                .entry(node.text_range())
                .or_default()
                .dynamic_reads = true;
            return PhpType::Mixed;
        };
        let mut values = Vec::new();
        for name in names {
            let kind = access_kind(node);
            let definition = env.definition(&name);
            self.variable_event(node, name.clone(), kind, definition);
            self.out
                .symbol_calls
                .entry(node.text_range())
                .or_default()
                .reads
                .push((name.clone(), node.text_range()));
            values.push(
                if definition == DefinitionState::Undefined
                    && matches!(
                        kind,
                        VariableAccessKind::QuietRead | VariableAccessKind::Reference
                    )
                {
                    PhpType::Null
                } else {
                    let ty = env.get(&name).cloned().unwrap_or(PhpType::Mixed);
                    if definition == DefinitionState::MaybeUndefined {
                        PhpType::nullable(ty)
                    } else {
                        ty
                    }
                },
            );
        }
        if access_kind(node) == VariableAccessKind::Reference {
            self.materialize_reference(node, env);
        }
        PhpType::union(values)
    }
    pub(super) fn write_indirect(
        &mut self,
        node: &PhpSyntaxNode,
        value: &PhpType,
        env: &mut Env,
    ) -> bool {
        let Some(names) = self.indirect_names(node, env) else {
            env.unknown_symbols(false);
            self.out
                .symbol_calls
                .entry(node.text_range())
                .or_default()
                .dynamic_writes = true;
            return true;
        };
        let before = env.clone();
        let mut branches = Vec::new();
        for name in names {
            self.variable_event(
                node,
                name.clone(),
                VariableAccessKind::Write,
                before.definition(&name),
            );
            self.out
                .symbol_calls
                .entry(node.text_range())
                .or_default()
                .writes
                .push(name.clone());
            let mut branch = before.clone();
            branch.replace(name, value.clone());
            branches.push(Some(branch));
        }
        if let Some(merged) = merge(branches) {
            *env = merged;
        }
        true
    }
    pub(super) fn unset_indirect(&mut self, node: &PhpSyntaxNode, env: &mut Env) {
        let Some(names) = self.indirect_names(node, env) else {
            env.unknown_symbols(true);
            self.out
                .symbol_calls
                .entry(node.text_range())
                .or_default()
                .dynamic_writes = true;
            return;
        };
        let before = env.clone();
        let mut branches = Vec::new();
        for name in names {
            self.variable_event(
                node,
                name.clone(),
                VariableAccessKind::Unset,
                before.definition(&name),
            );
            let mut branch = before.clone();
            branch.remove(&name);
            branches.push(Some(branch));
        }
        if let Some(merged) = merge(branches) {
            *env = merged;
        }
    }
}
pub(super) fn superglobal(name: &str) -> bool {
    matches!(
        name,
        "GLOBALS"
            | "_SERVER"
            | "_GET"
            | "_POST"
            | "_FILES"
            | "_COOKIE"
            | "_SESSION"
            | "_REQUEST"
            | "_ENV"
            | "argc"
            | "argv"
            | "http_response_header"
    )
}
/// Quiet/reference contexts apply to the cell receiver, never to expressions
/// computing an indirect name or an array index.
fn access_kind(node: &PhpSyntaxNode) -> VariableAccessKind {
    let mut current = node.clone();
    for _ in 0..32 {
        let Some(parent) = current.parent() else {
            break;
        };
        match kind(&parent) {
            Some(N::ParenExpr) => current = parent,
            Some(N::ArrayDimFetch | N::PropertyFetch | N::NullsafePropertyFetch)
                if parent.first_child().as_ref() == Some(&current) =>
            {
                current = parent
            }
            Some(N::Arg) => current = parent,
            Some(N::ArgList) => current = parent,
            Some(N::IssetExpr | N::EmptyExpr | N::UnsetStmt) => {
                return VariableAccessKind::QuietRead
            }
            Some(N::BinaryExpr)
                if ast::BinaryExpr::cast(parent.clone()).is_some_and(|binary| {
                    binary.op().is_some_and(|op| op.kind() == T::Coalesce)
                        && binary.lhs().is_some_and(|left| left.syntax() == &current)
                }) =>
            {
                return VariableAccessKind::QuietRead
            }
            Some(N::ReturnStmt) => {
                if parent
                    .ancestors()
                    .find_map(FunctionLike::cast)
                    .is_some_and(|function| function.by_ref())
                {
                    return VariableAccessKind::Reference;
                }
                break;
            }
            Some(N::AssignExpr) => {
                if let Some(assignment) = ast::AssignExpr::cast(parent) {
                    if assignment.by_ref()
                        && assignment
                            .value()
                            .is_some_and(|value| value.syntax() == &current)
                    {
                        return VariableAccessKind::Reference;
                    }
                    if assignment
                        .op()
                        .is_some_and(|op| op.kind() == T::CoalesceEqual)
                        && assignment
                            .target()
                            .is_some_and(|target| target.syntax() == &current)
                    {
                        return VariableAccessKind::QuietRead;
                    }
                }
                break;
            }
            _ => break,
        }
    }
    VariableAccessKind::Read
}

impl Analyzer<'_> {
    /// Retain completion types in dead code without inventing reportable reads
    /// or allowing its symbol-table mutations/abrupt edges into live paths.
    pub(super) fn unreachable_variable_body(&mut self, node: &PhpSyntaxNode, env: Env) {
        let reachability = std::mem::take(&mut self.out.statement_reachability);
        let accesses = std::mem::take(&mut self.out.variable_accesses);
        let symbols = std::mem::take(&mut self.out.symbol_calls);
        let prior = self.abrupt.len();
        let aliases = self.symbol_aliases;
        let _ = self.body(node, env);
        self.abrupt.truncate(prior);
        self.symbol_aliases = aliases;
        self.out.variable_accesses = accesses;
        self.out.symbol_calls = symbols;
        self.out.statement_reachability = reachability;
        self.out
            .statement_reachability
            .entry(node.text_range())
            .or_insert(false);
    }
    pub(super) fn require_present_root(&self, node: &PhpSyntaxNode, env: &mut Env) {
        let mut root = node.clone();
        for _ in 0..16 {
            match kind(&root) {
                Some(
                    N::ArrayDimFetch | N::PropertyFetch | N::NullsafePropertyFetch | N::ParenExpr,
                ) => {
                    let Some(child) = root.first_child() else {
                        return;
                    };
                    root = child;
                }
                Some(N::Variable) => {
                    if let Some(name) = var_name(&root) {
                        env.set_definition(name, DefinitionState::Defined);
                    }
                    return;
                }
                Some(N::VariableVariable) => {
                    if let Some(mut names) = self.indirect_names(&root, env) {
                        if names.len() == 1 {
                            env.set_definition(names.remove(0), DefinitionState::Defined);
                        }
                    }
                    return;
                }
                _ => return,
            }
        }
    }
    pub(super) fn variable_place_key(&self, node: &PhpSyntaxNode, env: &Env) -> Option<String> {
        place_key(node).or_else(|| {
            if let Some(key) = assertions::method_place_key(node) {
                return Some(key);
            }
            if kind(node) == Some(N::VariableVariable) {
                let mut names = self.indirect_names(node, env)?;
                (names.len() == 1).then(|| names.remove(0))
            } else {
                None
            }
        })
    }
    /// Resolve cells without evaluating their address twice. Name/index operands
    /// have already been prepared by the assignment/call evaluator.
    pub(super) fn variable_places(
        &self,
        node: &PhpSyntaxNode,
        env: &Env,
    ) -> Option<Vec<references::ReferencePlace>> {
        fn resolve(
            a: &Analyzer<'_>,
            node: &PhpSyntaxNode,
            env: &Env,
            depth: usize,
        ) -> Option<Vec<references::ReferencePlace>> {
            if depth > 16 {
                return None;
            }
            match kind(node) {
                Some(N::Variable) => Some(vec![references::ReferencePlace::local(var_name(node)?)]),
                Some(N::VariableVariable) => Some(
                    a.indirect_names(node, env)?
                        .into_iter()
                        .map(references::ReferencePlace::local)
                        .collect(),
                ),
                Some(N::ParenExpr) => resolve(a, &node.first_child()?, env, depth + 1),
                Some(N::ArrayDimFetch) => {
                    let parts = exprs(node);
                    let mut places = resolve(a, parts.first()?, env, depth + 1)?;
                    let key = parts
                        .get(1)
                        .and_then(|part| {
                            a.out.type_of(part).cloned().or_else(|| {
                                ast::Expr::cast(part.clone())
                                    .map(|e| super::super::model::literal_type(&e))
                            })
                        })
                        .and_then(|ty| super::super::types::array_key(&ty))
                        .map(references::ReferenceKey::Literal)
                        .unwrap_or_else(|| {
                            if parts.len() == 1 {
                                references::ReferenceKey::Append
                            } else {
                                references::ReferenceKey::Any
                            }
                        });
                    for place in &mut places {
                        place.keys.push(key.clone());
                    }
                    Some(places)
                }
                _ => None,
            }
        }
        let places = resolve(self, node, env, 0)?;
        (!places.iter().any(|place| place.root == "GLOBALS")).then_some(places)
    }
    pub(super) fn materialize_reference(&mut self, node: &PhpSyntaxNode, env: &mut Env) {
        let Some(places) = self.variable_places(node, env) else {
            if kind(node) == Some(N::VariableVariable)
                || node
                    .descendants()
                    .any(|part| kind(&part) == Some(N::VariableVariable))
            {
                env.unknown_symbols(false);
                env.unknown_binding();
                self.out
                    .symbol_calls
                    .entry(node.text_range())
                    .or_default()
                    .dynamic_writes = true;
            }
            return;
        };
        let mut base = node.clone();
        while matches!(kind(&base), Some(N::ArrayDimFetch | N::ParenExpr)) {
            let Some(parent) = base.first_child() else {
                break;
            };
            base = parent;
        }
        if let Some(name) = var_name(&base).filter(|name| superglobal(name)) {
            if env.definition(&name) == DefinitionState::Undefined {
                env.declare(name, PhpType::array(PhpType::String, PhpType::Mixed));
            }
        }
        let before = env.clone();
        let mut branches = Vec::new();
        for place in places {
            self.variable_event(
                node,
                place.root.clone(),
                VariableAccessKind::Reference,
                before.definition(&place.root),
            );
            let mut branch = before.clone();
            // Binding a reference creates a previously absent cell with null.
            branch.bind(place.clone(), place);
            branches.push(Some(branch));
        }
        if let Some(joined) = merge(branches) {
            *env = joined;
        }
    }
    pub(super) fn argument_is_reference(
        &self,
        call: &PhpSyntaxNode,
        argument: &PhpSyntaxNode,
    ) -> bool {
        let Some(arg) = ast::Arg::cast(argument.clone()) else {
            return false;
        };
        if arg.is_spread() {
            return false;
        }
        let Some(list) = call.children().find_map(ast::ArgList::cast) else {
            return false;
        };
        let index = list
            .args()
            .position(|a| a.syntax() == argument)
            .unwrap_or(usize::MAX);
        let name = arg.name().map(|n| n.name());
        let select = |params: &[(Option<String>, bool, bool)]| {
            let parameter = if let Some(name) = &name {
                params
                    .iter()
                    .find(|p| p.0.as_ref() == Some(name))
                    .or_else(|| params.last().filter(|p| p.2))
            } else {
                params.get(index).or_else(|| params.last().filter(|p| p.2))
            };
            parameter.is_some_and(|p| p.1)
        };
        let model_params = |params: &[super::super::model::ParamInfo]| {
            params
                .iter()
                .map(|p| (Some(p.name.clone()), p.by_ref, p.variadic))
                .collect::<Vec<_>>()
        };
        if kind(call) == Some(N::AnonymousClass) {
            return self
                .path
                .as_deref()
                .and_then(|path| self.db.anonymous_type_at(path, call.text_range()))
                .and_then(|ty| self.db.member(&ty, MemberKind::Method, "__construct"))
                .and_then(|member| member.method)
                .is_some_and(|method| select(&model_params(&method.params)));
        }
        // Named callees/class receivers are Name nodes, not Expr nodes.
        let Some(receiver) = call.first_child() else {
            return false;
        };
        if kind(call) == Some(N::FuncCall) && kind(&receiver) == Some(N::Name) {
            let candidates = self
                .names
                .resolve_function_or_constant(&name_text(&receiver), NameRole::Function);
            if let Some(function) = self.db.first_function(&candidates) {
                return select(&model_params(&function.params));
            }
            // Runtime stubs may be unavailable in a small workspace; only the
            // unshadowed native fallback supplies known output parameters.
            let builtin = candidates
                .last()
                .map(|n| n.trim_start_matches('\\').to_ascii_lowercase())
                .unwrap_or_default();
            return match builtin.as_str() {
                "preg_match" | "preg_match_all" => {
                    name.as_deref() == Some("matches") || name.is_none() && index == 2
                }
                "parse_str" | "mb_parse_str" => {
                    name.as_deref() == Some("result") || name.is_none() && index == 1
                }
                _ => false,
            };
        }
        let receiver_type = if kind(&receiver) == Some(N::Name) {
            self.class_name_type(&receiver)
        } else {
            self.out
                .type_of(&receiver)
                .cloned()
                .unwrap_or(PhpType::Mixed)
        };
        if kind(call) == Some(N::FuncCall) {
            return receiver_type.members().iter().all(|ty| {
                if let Some(member) = self
                    .db
                    .member(ty, MemberKind::Method, "__invoke")
                    .and_then(|member| member.method)
                {
                    return select(&model_params(&member.params));
                }
                ty.callable_signature().is_some_and(|signature| {
                    select(
                        &signature
                            .params
                            .iter()
                            .map(|p| (p.name.clone(), p.by_ref, p.variadic))
                            .collect::<Vec<_>>(),
                    )
                })
            });
        }
        let method = if kind(call) == Some(N::NewExpr) {
            Some("__construct".to_string())
        } else {
            call.children()
                .find_map(ast::Identifier::cast)
                .map(|id| id.name())
        };
        method.is_some_and(|name| {
            self.db
                .member(&receiver_type, MemberKind::Method, &name)
                .and_then(|member| member.method)
                .is_some_and(|method| select(&model_params(&method.params)))
        })
    }
}

#[cfg(test)]
#[path = "infer_variables_tests.rs"]
mod tests;
