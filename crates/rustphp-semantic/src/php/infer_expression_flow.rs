//! Expression-local normal/abrupt paths. Values describe continuing paths only;
//! abrupt environments feed the existing statement try/catch/finally worklist.
use super::*;
/// Truthy/falsey environments a lazy boolean operator produced while it was
/// evaluated, tagged with that evaluation's serial.
#[derive(Clone)]
pub(super) struct LazyPaths {
    pub(super) serial: u64,
    pub(super) truthy: Option<Env>,
    pub(super) falsey: Option<Env>,
}
#[derive(Clone)]
pub(super) struct ChainState {
    pub active: Option<(PhpType, Env)>,
    pub skipped: Option<Env>,
}
fn unset_local(node: &PhpSyntaxNode, env: &Env) -> bool {
    var_name(node).is_some_and(|name| {
        name != "this"
            && !SUPERGLOBALS.contains(&name.as_str())
            && env.definition(&name) == DefinitionState::Undefined
    })
}
fn key(node: &PhpSyntaxNode) -> (TextRange, u16) {
    (node.text_range(), node.kind().raw())
}
fn frontier(node: &PhpSyntaxNode, out: &mut Vec<PhpSyntaxNode>) {
    for child in node.children() {
        if ast::Expr::can_cast(child.kind()) {
            out.push(child);
        } else if !matches!(kind(&child), Some(N::Block | N::MemberList | N::ParamList)) {
            frontier(&child, out);
        }
    }
}
impl Analyzer<'_> {
    pub(super) fn expression_abrupt(&mut self, node: &PhpSyntaxNode, env: &Env, serial: u64) {
        if !self.completed_abrupt.insert(key(node)) {
            return;
        }
        let mut children = Vec::new();
        frontier(node, &mut children);
        if children.iter().any(|child| {
            self.evaluated
                .get(&key(child))
                .is_some_and(|(at, ty)| *at > serial && *ty == PhpType::Never)
        }) {
            return;
        }
        let outcome = match kind(node) {
            Some(N::ExitExpr) => Outcome::Exit,
            Some(N::ThrowExpr) => Outcome::Throw(
                exprs(node)
                    .first()
                    .and_then(|operand| self.evaluated.get(&key(operand)))
                    .map(|(_, ty)| ty.clone())
                    .unwrap_or(PhpType::Mixed),
            ),
            _ => Outcome::Throw(PhpType::Mixed),
        };
        self.abrupt.push(Edge {
            outcome,
            env: env.clone(),
        });
        // An opaque never-returning call can throw or terminate the process.
        // Only explicit throw/exit carries a stronger terminal-kind proof.
        if matches!(
            kind(node),
            Some(
                N::FuncCall
                    | N::MethodCall
                    | N::NullsafeMethodCall
                    | N::StaticCall
                    | N::NewExpr
                    | N::ArrayDimFetch
            )
        ) {
            self.abrupt.push(Edge {
                outcome: Outcome::Exit,
                env: env.clone(),
            });
        }
    }
    pub(super) fn declared_no_return(
        &self,
        location: &super::super::model::Location,
        called: &super::super::meta::Called,
    ) -> bool {
        if self.db.meta().is_exit_point(self.db, called) {
            return true;
        }
        let Some(parse) = self.db.parse(&location.path) else {
            return false;
        };
        let root = parse.syntax_node();
        let covering = rustphp_syntax::php::query::covering_node(&root, location.range);
        let Some(declaration) = covering
            .ancestors()
            .find(|node| matches!(kind(node), Some(N::FunctionDecl | N::MethodDecl)))
        else {
            return false;
        };
        let names = NameContext::at(&root, declaration.text_range().start());
        ast::children::<ast::AttributeGroup>(&declaration)
            .flat_map(|group| group.attributes().collect::<Vec<_>>())
            .any(|attribute| {
                attribute.name().is_some_and(|name| {
                    rustphp_core::php_names::is_stub_attribute(
                        &names.resolve_class_name(&super::super::names::compact_text(
                            name.syntax(),
                        )),
                        "NoReturn",
                    )
                })
            })
    }
    pub(super) fn chain_expression(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let serial = self.expression_serial;
        let Some(receiver) = node.first_child() else {
            return PhpType::Mixed;
        };
        let receiver_type = if kind(&receiver) == Some(N::Name) {
            self.class_part(&receiver, env)
        } else {
            self.expr(&receiver, env)
        };
        if receiver_type == PhpType::Never {
            return PhpType::Never;
        }
        let state = self
            .chain_states
            .get(&key(&receiver))
            .cloned()
            .unwrap_or_else(|| ChainState {
                active: Some((receiver_type, env.clone())),
                skipped: None,
            });
        let mut skipped = state.skipped;
        let mut active = state.active;
        if matches!(
            kind(node),
            Some(N::NullsafeMethodCall | N::NullsafePropertyFetch)
        ) {
            if let Some((ty, mut normal)) = active.take() {
                if ty.is_nullable() {
                    let mut null = normal.clone();
                    if let Some(place) = place_key(&receiver) {
                        null.refine(place, PhpType::Null);
                    }
                    skipped = merge([skipped, Some(null)]);
                }
                let nonnull = ty.without_null();
                if nonnull != PhpType::Never {
                    if let Some(place) = place_key(&receiver) {
                        normal.refine(place, nonnull.clone());
                    }
                    active = Some((nonnull, normal));
                }
            }
        }
        let mut result = PhpType::Never;
        if matches!(
            kind(node),
            Some(N::MethodCall | N::StaticCall | N::StaticPropertyFetch | N::ClassConstFetch)
        ) {
            if let Some((ty, normal)) = active.take() {
                if ty.members().iter().any(|ty| **ty == PhpType::Null) {
                    self.abrupt.push(Edge {
                        outcome: Outcome::Throw(PhpType::named("Error")),
                        env: normal.clone(),
                    });
                    if ty.without_null() == PhpType::Never {
                        self.completed_abrupt.insert(key(node));
                    } else {
                        active = Some((ty.without_null(), normal));
                    }
                } else {
                    active = Some((ty, normal));
                }
            }
        }
        if let Some((receiver_type, mut normal)) = active.take() {
            self.cached_expressions
                .insert(key(&receiver), receiver_type);
            result = self.expr_inner_eager(node, &mut normal);
            if result == PhpType::Void
                && matches!(
                    kind(node),
                    Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
                )
            {
                result = PhpType::Null;
            }
            self.cached_expressions.remove(&key(&receiver));
            if result == PhpType::Never {
                self.expression_abrupt(node, &normal, serial);
                self.operation_envs.insert(key(node), None);
            } else {
                self.operation_envs.insert(key(node), Some(normal.clone()));
                active = Some((result.clone(), normal));
            }
        } else {
            self.operation_envs.insert(key(node), None);
        }
        let normal = merge([active.as_ref().map(|(_, env)| env.clone()), skipped.clone()]);
        if let Some(normal) = normal {
            *env = normal;
        }
        let ty = if skipped.is_some() {
            PhpType::union([result, PhpType::Null])
        } else {
            result
        };
        self.chain_states
            .insert(key(node), ChainState { active, skipped });
        ty
    }
    pub(super) fn conditional_expression(
        &mut self,
        node: &PhpSyntaxNode,
        env: &mut Env,
    ) -> PhpType {
        let parts = exprs(node);
        let Some(condition) = parts.first() else {
            return PhpType::Mixed;
        };
        let condition_type = self.expr(condition, env);
        if condition_type == PhpType::Never {
            return PhpType::Never;
        }
        let (yes, no) = self.narrow(condition, env.clone());
        let mut exits = Vec::new();
        let mut types = Vec::new();
        if condition_type.truthy() != PhpType::Never {
            let mut branch = yes;
            let value = if parts.len() == 2 {
                condition_type.truthy()
            } else {
                parts
                    .get(1)
                    .map_or(PhpType::Mixed, |value| self.expr(value, &mut branch))
            };
            if value != PhpType::Never {
                types.push(value);
                exits.push(Some(branch));
            }
        }
        if condition_type.falsey() != PhpType::Never {
            let mut branch = no;
            let value = parts
                .last()
                .filter(|_| parts.len() >= 2)
                .map_or(PhpType::Mixed, |value| self.expr(value, &mut branch));
            if value != PhpType::Never {
                types.push(value);
                exits.push(Some(branch));
            }
        }
        if let Some(normal) = merge(exits) {
            *env = normal;
        }
        PhpType::union(types)
    }
    pub(super) fn lazy_binary(
        &mut self,
        node: &PhpSyntaxNode,
        left: &PhpSyntaxNode,
        right: &PhpSyntaxNode,
        operator: T,
        env: &mut Env,
    ) -> PhpType {
        self.operation_envs.insert(key(node), None);
        let serial = self.expression_serial;
        let unset_local = unset_local(left, env);
        let lhs = self.expr(left, env);
        let lhs = if operator == T::Coalesce && unset_local {
            PhpType::Null
        } else {
            lhs
        };
        if lhs == PhpType::Never {
            return PhpType::Never;
        }
        let mut types = Vec::new();
        let mut exits = Vec::new();
        let coalesce = operator == T::Coalesce;
        let and = matches!(operator, T::BooleanAnd | T::LogicalAnd);
        let (evaluate, skip) = if coalesce {
            (lhs.is_nullable(), lhs.without_null() != PhpType::Never)
        } else if and {
            (
                lhs.truthy() != PhpType::Never,
                lhs.falsey() != PhpType::Never,
            )
        } else {
            (
                lhs.falsey() != PhpType::Never,
                lhs.truthy() != PhpType::Never,
            )
        };
        let (yes, no) = self.narrow(left, env.clone());
        let mut truthy = Vec::new();
        let mut falsey = Vec::new();
        if skip {
            if and {
                falsey.push(Some(no.clone()));
            } else if !coalesce {
                truthy.push(Some(yes.clone()));
            }
            exits.push(Some(if coalesce {
                let mut normal = env.clone();
                if let Some(place) = place_key(left).filter(|place| normal.contains_key(place)) {
                    normal.refine(place.clone(), lhs.without_null());
                    normal.set_definition(place, DefinitionState::Defined);
                }
                normal
            } else if and {
                no.clone()
            } else {
                yes.clone()
            }));
            types.push(if coalesce {
                lhs.without_null()
            } else if and {
                PhpType::False
            } else {
                PhpType::True
            });
        }
        if evaluate {
            let mut branch = if coalesce {
                env.clone()
            } else if and {
                yes
            } else {
                no
            };
            if coalesce {
                if let Some(place) = place_key(left).filter(|place| branch.contains_key(place)) {
                    branch.refine(place, PhpType::Null);
                }
            }
            let rhs = self.expr(right, &mut branch);
            if rhs != PhpType::Never {
                if !coalesce {
                    let (yes, no) = self.evaluated_paths(right, &branch, serial);
                    if rhs.truthy() != PhpType::Never {
                        truthy.push(Some(yes));
                    }
                    if rhs.falsey() != PhpType::Never {
                        falsey.push(Some(no));
                    }
                }
                exits.push(Some(branch));
                types.push(if coalesce {
                    rhs
                } else if rhs.truthy() == PhpType::Never {
                    PhpType::False
                } else if rhs.falsey() == PhpType::Never {
                    PhpType::True
                } else {
                    PhpType::Bool
                });
            }
        }
        if !coalesce {
            self.lazy_paths.insert(
                key(node),
                LazyPaths {
                    serial,
                    truthy: merge(truthy),
                    falsey: merge(falsey),
                },
            );
        }
        if let Some(normal) = merge(exits) {
            *env = normal;
        }
        PhpType::union(types)
    }
    /// Truthy/falsey environments of a condition that has already been
    /// evaluated (its writes and lazy effects are in `env`), reusing the paths
    /// recorded by lazy operators and the operand types evaluated after
    /// `since` instead of evaluating any operand a second time.
    pub(super) fn evaluated_paths(
        &mut self,
        condition: &PhpSyntaxNode,
        env: &Env,
        since: u64,
    ) -> (Env, Env) {
        let parts = exprs(condition);
        match kind(condition) {
            Some(N::ParenExpr) => {
                if let Some(inner) = parts.first() {
                    return self.evaluated_paths(inner, env, since);
                }
            }
            Some(N::PrefixExpr)
                if first_token(condition).is_some_and(|token| token.kind() == T::Bang) =>
            {
                if let Some(inner) = parts.first() {
                    let (yes, no) = self.evaluated_paths(inner, env, since);
                    return (no, yes);
                }
            }
            Some(N::BinaryExpr)
                if matches!(
                    first_token(condition).and_then(|token| token.kind().token()),
                    Some(T::BooleanAnd | T::LogicalAnd | T::BooleanOr | T::LogicalOr)
                ) =>
            {
                let key = key(condition);
                if let Some(paths) = self.lazy_paths.get(&key) {
                    // Only paths recorded by this very evaluation apply.
                    if paths.serial > since
                        && self
                            .evaluated
                            .get(&key)
                            .is_some_and(|(serial, _)| *serial == paths.serial)
                    {
                        return (
                            paths.truthy.clone().unwrap_or_else(|| env.clone()),
                            paths.falsey.clone().unwrap_or_else(|| env.clone()),
                        );
                    }
                }
            }
            _ => {}
        }
        // The predicate has already executed. Reapplying a pre-write test after
        // a nested assignment/increment could invent stale facts. Keep its
        // actual effects while withholding only that additional narrowing.
        // Calls never write locals here (narrowing reads their contracts and
        // operands without evaluating them again), so they keep narrowing.
        let writes = |node: &PhpSyntaxNode| {
            node.descendants().any(|node| {
                matches!(kind(&node), Some(N::AssignExpr | N::PostfixExpr))
                    || kind(&node) == Some(N::PrefixExpr)
                        && ast::significant_tokens(&node)
                            .any(|token| matches!(token.kind().token(), Some(T::Inc | T::Dec)))
            })
        };
        // `if ($x = f())` narrows the target after its own write, which is
        // exactly the state the condition leaves behind.
        let withheld = if kind(condition) == Some(N::AssignExpr) {
            exprs(condition).iter().any(writes)
        } else {
            writes(condition)
        };
        if withheld {
            return (env.clone(), env.clone());
        }
        // Narrowing helpers may inspect subexpressions. Reuse their evaluated
        // values instead of evaluating any predicate operand a second time.
        let saved = condition
            .descendants()
            .filter_map(|node| {
                let key = key(&node);
                self.evaluated
                    .get(&key)
                    .filter(|(serial, _)| *serial > since)
                    .map(|(_, ty)| (key, ty.clone()))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(key, ty)| {
                let previous = self.cached_expressions.insert(key, ty);
                (key, previous)
            })
            .collect::<Vec<_>>();
        let paths = self.narrow(condition, env.clone());
        for (key, previous) in saved {
            if let Some(previous) = previous {
                self.cached_expressions.insert(key, previous);
            } else {
                self.cached_expressions.remove(&key);
            }
        }
        paths
    }
    pub(super) fn match_expression(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let Some(expression) = ast::MatchExpr::cast(node.clone()) else {
            return PhpType::Mixed;
        };
        let Some(subject) = exprs(node).first().cloned() else {
            return PhpType::Mixed;
        };
        let subject_type = self.expr(&subject, env);
        if subject_type == PhpType::Never {
            return PhpType::Never;
        }
        let match_true = subject_type == PhpType::True;
        let mut remaining = Some((subject_type, env.clone()));
        let mut default = None;
        let mut exits = Vec::new();
        let mut types = Vec::new();
        for arm in expression.arms().take(256) {
            let parts = arm.exprs();
            let Some(body) = parts.last() else {
                continue;
            };
            if arm.is_default() {
                default = Some(body.syntax().clone());
                continue;
            }
            for condition in parts.iter().take(parts.len().saturating_sub(1)) {
                let Some((subject_type, mut pending)) = remaining.take() else {
                    break;
                };
                let since = self.expression_serial;
                let compared = self.expr(condition.syntax(), &mut pending);
                if compared == PhpType::Never {
                    continue;
                }
                // `match (true) { cond => … }`: a boolean arm matches exactly
                // when its condition is truthy, so the condition narrows the
                // arm like an `if` and its negation narrows the later arms.
                // Non-boolean arms fall through to strict comparison below:
                // `1` or `'yes'` never match `true`. The predicate has already
                // run, so its narrowing reuses the evaluated operands and is
                // withheld when re-reading them could invent stale facts.
                if match_true
                    && compared
                        .members()
                        .iter()
                        .all(|m| matches!(m, PhpType::Bool | PhpType::True | PhpType::False))
                {
                    let (yes, no) = self.evaluated_paths(condition.syntax(), &pending, since);
                    if compared.truthy() != PhpType::Never {
                        let mut branch = yes;
                        let result = self.expr(body.syntax(), &mut branch);
                        if result != PhpType::Never {
                            types.push(result);
                            exits.push(Some(branch));
                        }
                    }
                    if compared.falsey() != PhpType::Never {
                        remaining = Some((subject_type, no));
                    }
                    continue;
                }
                let mut matched = Vec::new();
                let mut unmatched = Vec::new();
                for candidate in subject_type.members() {
                    match strict_equal(candidate, &compared) {
                        Some(true) => matched.push(candidate.clone()),
                        Some(false) => unmatched.push(candidate.clone()),
                        None => {
                            matched.push(candidate.clone());
                            unmatched.push(candidate.clone());
                        }
                    }
                }
                let yes = PhpType::union(matched);
                let no = PhpType::union(unmatched);
                if yes != PhpType::Never {
                    let mut branch = pending.clone();
                    if let Some(place) = place_key(&subject) {
                        branch.refine(place, yes);
                    }
                    let result = self.expr(body.syntax(), &mut branch);
                    if result != PhpType::Never {
                        types.push(result);
                        exits.push(Some(branch));
                    }
                }
                if no != PhpType::Never {
                    if let Some(place) = place_key(&subject) {
                        pending.refine(place, no.clone());
                    }
                    remaining = Some((no, pending));
                }
            }
        }
        if let Some((ty, mut pending)) = remaining {
            if expression.arms().take(257).count() > 256 {
                types.push(PhpType::Mixed);
                exits.push(Some(flow::widen(pending)));
            } else if let Some(default) = default {
                if let Some(place) = place_key(&subject) {
                    pending.refine(place, ty);
                }
                let result = self.expr(&default, &mut pending);
                if result != PhpType::Never {
                    types.push(result);
                    exits.push(Some(pending));
                }
            } else {
                self.abrupt.push(Edge {
                    outcome: Outcome::Throw(PhpType::named("UnhandledMatchError")),
                    env: pending,
                });
                self.completed_abrupt.insert(key(node));
            }
        }
        if let Some(normal) = merge(exits) {
            *env = normal;
        }
        PhpType::union(types)
    }
}
pub(super) fn strict_equal(left: &PhpType, right: &PhpType) -> Option<bool> {
    if let Some(result) = enums::enum_compare(left, right, T::IsIdentical) {
        return match result {
            PhpType::True => Some(true),
            PhpType::False => Some(false),
            _ => None,
        };
    }
    let literal = |ty: &PhpType| {
        matches!(
            ty,
            PhpType::Null
                | PhpType::True
                | PhpType::False
                | PhpType::IntLiteral(_)
                | PhpType::FloatLiteral(_)
                | PhpType::StringLiteral(_)
                | PhpType::EnumCase { .. }
        )
    };
    if literal(left) && literal(right) {
        Some(left == right)
    } else {
        None
    }
}

impl Analyzer<'_> {
    pub(super) fn isset_expression(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let args = call_args(node);
        let mut pending = Some(env.clone());
        let mut exits = Vec::new();
        let mut types = Vec::new();
        for argument in args {
            let Some(mut normal) = pending.take() else {
                break;
            };
            let unset_local = unset_local(&argument, &normal);
            let ty = self.expr(&argument, &mut normal);
            let ty = if unset_local { PhpType::Null } else { ty };
            if ty == PhpType::Never {
                continue;
            }
            if kind(node) == Some(N::EmptyExpr) {
                *env = normal;
                return if ty.truthy() == PhpType::Never {
                    PhpType::True
                } else if ty.falsey() == PhpType::Never {
                    PhpType::False
                } else {
                    PhpType::Bool
                };
            }
            if ty.is_nullable() {
                types.push(PhpType::False);
                exits.push(Some(normal.clone()));
            }
            if ty.without_null() != PhpType::Never {
                if let Some(place) = place_key(&argument) {
                    normal.refine(place.clone(), ty.without_null());
                    normal.set_definition(place, DefinitionState::Defined);
                }
                pending = Some(normal);
            }
        }
        if let Some(normal) = pending {
            types.push(PhpType::True);
            exits.push(Some(normal));
        }
        if let Some(normal) = merge(exits) {
            *env = normal;
        }
        PhpType::union(types)
    }
    /// Prepare assignment address operands once; cache only until the current
    /// assignment is committed. A write to a simple local never reads it first.
    pub(super) fn prepare_target(
        &mut self,
        target: &PhpSyntaxNode,
        env: &mut Env,
        cache: &mut Vec<(TextRange, u16)>,
    ) -> bool {
        match kind(target) {
            Some(N::Variable) => true,
            Some(N::VariableVariable) => {
                for expression in exprs(target) {
                    let ty = self.expr(&expression, env);
                    if ty == PhpType::Never {
                        return false;
                    }
                    self.cached_expressions.insert(key(&expression), ty);
                    cache.push(key(&expression));
                }
                true
            }
            Some(N::ArrayDimFetch) => {
                let parts = exprs(target);
                if let Some(base) = parts.first() {
                    if matches!(
                        kind(base),
                        Some(N::Variable | N::VariableVariable | N::ArrayDimFetch)
                    ) {
                        if !self.prepare_target(base, env, cache) {
                            return false;
                        }
                    } else {
                        let ty = self.expr(base, env);
                        if ty == PhpType::Never {
                            return false;
                        }
                        self.cached_expressions.insert(key(base), ty);
                        cache.push(key(base));
                    }
                }
                // Capture the actual place receiver for writes, reference
                // binding and unset alike. Reuse prepared values and the
                // current environment; never evaluate an effectful base twice
                // or report a write-only root as an ordinary variable read.
                if let Some(base) = parts.first() {
                    let before = self
                        .cached_expressions
                        .get(&key(base))
                        .cloned()
                        .or_else(|| {
                            references::place(base).map(|place| env.reference_value(&place))
                        })
                        .or_else(|| self.out.type_of(base).cloned());
                    if let Some(before) = before.filter(|ty| !ty.is_mixed()) {
                        self.record_type(key(base), before.clone());
                        self.out
                            .offset_receivers
                            .entry(target.text_range())
                            .and_modify(|prior| {
                                *prior = PhpType::union([prior.clone(), before.clone()])
                            })
                            .or_insert(before);
                    }
                }
                if let Some(index) = parts.get(1) {
                    let ty = self.expr(index, env);
                    if ty == PhpType::Never {
                        return false;
                    }
                    self.cached_expressions.insert(key(index), ty);
                    cache.push(key(index));
                }
                true
            }
            Some(N::PropertyFetch | N::StaticPropertyFetch) => {
                let mut children = target.children();
                if let Some(receiver) = children.next() {
                    let ty = if kind(&receiver) == Some(N::Name) {
                        self.class_part(&receiver, env)
                    } else {
                        self.expr(&receiver, env)
                    };
                    if ty == PhpType::Never {
                        return false;
                    }
                    self.cached_expressions.insert(key(&receiver), ty);
                    cache.push(key(&receiver));
                }
                if let Some(member) = children
                    .next()
                    .filter(|member| !matches!(kind(member), Some(N::Identifier | N::Variable)))
                {
                    let ty = self.expr(&member, env);
                    if ty == PhpType::Never {
                        return false;
                    }
                    self.cached_expressions.insert(key(&member), ty);
                    cache.push(key(&member));
                }
                self.cached_expressions.insert(key(target), PhpType::Mixed);
                cache.push(key(target));
                true
            }
            Some(N::ArrayExpr | N::ListExpr) => true,
            _ => {
                let ty = self.expr(target, env);
                if ty == PhpType::Never {
                    return false;
                }
                self.cached_expressions.insert(key(target), ty);
                cache.push(key(target));
                true
            }
        }
    }
    pub(super) fn coalesce_assign(
        &mut self,
        node: &PhpSyntaxNode,
        target: &PhpSyntaxNode,
        value: &PhpSyntaxNode,
        env: &mut Env,
    ) -> PhpType {
        let mut cache = Vec::new();
        if !self.prepare_target(target, env, &mut cache) {
            self.completed_abrupt.insert(key(node));
            for key in cache {
                self.cached_expressions.remove(&key);
            }
            return PhpType::Never;
        }
        let current = if unset_local(target, env) {
            PhpType::Null
        } else {
            self.target_type(target, env)
        };
        let mut exits = Vec::new();
        let mut types = Vec::new();
        if current.without_null() != PhpType::Never {
            types.push(current.without_null());
            let mut normal = env.clone();
            if let Some(place) = place_key(target).filter(|place| normal.contains_key(place)) {
                normal.refine(place.clone(), current.without_null());
                normal.set_definition(place, DefinitionState::Defined);
            }
            exits.push(Some(normal));
        }
        if current.is_nullable() {
            let mut normal = env.clone();
            let ty = self.expr(value, &mut normal);
            if ty != PhpType::Never {
                if self.assign_to(target, ty.clone(), &mut normal) {
                    types.push(ty);
                    exits.push(Some(normal));
                } else {
                    self.completed_abrupt.insert(key(node));
                }
            }
        }
        for key in cache {
            self.cached_expressions.remove(&key);
        }
        self.operation_envs.insert(key(node), None);
        if let Some(normal) = merge(exits) {
            *env = normal;
        }
        PhpType::union(types)
    }
}

/// PHP does not define a universal eager operand order. Explore both bounded
/// orders where state reads/effects can make it observable; pure operands need
/// no duplicated evaluation. Lazy operators never enter this path.
pub(super) fn order_sensitive(left: &PhpSyntaxNode, right: &PhpSyntaxNode) -> bool {
    let effect = |node: &PhpSyntaxNode| {
        node.descendants().any(|node| {
            matches!(
                kind(&node),
                Some(
                    N::FuncCall
                        | N::MethodCall
                        | N::NullsafeMethodCall
                        | N::StaticCall
                        | N::NewExpr
                        | N::AssignExpr
                        | N::ThrowExpr
                        | N::ExitExpr
                        | N::IncludeExpr
                        | N::EvalExpr
                        | N::PostfixExpr
                )
            ) || kind(&node) == Some(N::PrefixExpr)
                && first_token(&node)
                    .is_some_and(|token| matches!(token.kind().token(), Some(T::Inc | T::Dec)))
        })
    };
    let read = |node: &PhpSyntaxNode| {
        node.descendants().any(|node| {
            matches!(
                kind(&node),
                Some(N::Variable | N::VariableVariable | N::PropertyFetch | N::ArrayDimFetch)
            )
        })
    };
    effect(left) && (effect(right) || read(right)) || effect(right) && (effect(left) || read(left))
}

impl Analyzer<'_> {
    pub(super) fn write_evaluated(
        &mut self,
        target: &PhpSyntaxNode,
        ty: PhpType,
        env: &mut Env,
        serial: u64,
    ) -> bool {
        let captured: Vec<_> = self
            .evaluated
            .iter()
            .filter(|((range, _), (at, _))| {
                target.text_range().contains_range(*range) && *at > serial
            })
            .map(|(key, (_, ty))| (*key, ty.clone()))
            .collect();
        let mut owned = Vec::new();
        for (key, ty) in captured {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.cached_expressions.entry(key)
            {
                entry.insert(ty);
                owned.push(key);
            }
        }
        let written = self.assign_to(target, ty, env);
        for key in owned {
            self.cached_expressions.remove(&key);
        }
        written
    }
}

#[cfg(test)]
#[path = "infer_expression_flow_tests.rs"]
mod tests;

impl Analyzer<'_> {
    pub(super) fn builtin_exception_env(
        &mut self,
        call: &PhpSyntaxNode,
        candidates: &[String],
        before: Option<Env>,
        normal: &Env,
    ) {
        let Some(mut before) = before else {
            return;
        };
        // A by-reference callee may have changed its inputs before throwing;
        // successful builtin summaries cannot prove those exceptional values.
        if let Some(function) = self.db.first_function(candidates) {
            self.invalidate_argument_references(call, &function.params, &mut before);
        }
        self.operation_envs
            .insert(key(call), Some(flow::join(before, normal.clone())));
    }
}
