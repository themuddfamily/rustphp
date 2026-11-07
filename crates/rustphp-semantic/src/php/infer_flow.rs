//! Structured abrupt edges and bounded labeled statement-list dataflow.
use super::*;
use std::collections::VecDeque;

pub(super) const MAX_STEPS: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Return(PhpType),
    Throw(PhpType),
    Break(u32),
    Continue(u32),
    Goto(String),
    Exit,
}
#[derive(Clone, Debug)]
pub(super) struct Edge {
    pub outcome: Outcome,
    pub env: Env,
}

#[derive(Hash, PartialEq, Eq)]
enum EdgeKey {
    Return,
    Throw,
    Break(u32),
    Continue(u32),
    Goto(String),
    Exit,
}
fn coalesce(edges: Vec<Edge>) -> Vec<Edge> {
    let mut result: Vec<Edge> = Vec::new();
    let mut slots = FxHashMap::default();
    for edge in edges {
        let key = match &edge.outcome {
            Outcome::Return(_) => EdgeKey::Return,
            Outcome::Throw(_) => EdgeKey::Throw,
            Outcome::Break(n) => EdgeKey::Break(*n),
            Outcome::Continue(n) => EdgeKey::Continue(*n),
            Outcome::Goto(name) => EdgeKey::Goto(name.clone()),
            Outcome::Exit => EdgeKey::Exit,
        };
        if let Some(index) = slots.get(&key).copied() {
            let prior: &mut Edge = &mut result[index];
            prior.env = join(std::mem::take(&mut prior.env), edge.env);
            match (&mut prior.outcome, edge.outcome) {
                (Outcome::Return(old), Outcome::Return(new))
                | (Outcome::Throw(old), Outcome::Throw(new)) => {
                    *old = PhpType::union([old.clone(), new])
                }
                _ => {}
            }
        } else {
            slots.insert(key, result.len());
            result.push(edge);
        }
    }
    result
}

pub(super) fn widen(mut env: Env) -> Env {
    // Type fixpoint widening cannot erase the independently finite binding lattice.
    env.invalidate_where(|_| true);
    env
}

/// A missing value at a label join is genuinely unknown, not evidence that
/// the variable always has the type of the branch where it was assigned.
pub(super) fn join(a: Env, b: Env) -> Env {
    let mut merged = merge([Some(a.clone()), Some(b.clone())]).unwrap_or_default();
    merged.invalidate_where(|key| !a.contains_key(key) || !b.contains_key(key));
    merged
}

fn label(node: &PhpSyntaxNode) -> Option<String> {
    (kind(node) == Some(N::LabelStmt))
        .then(|| {
            node.children()
                .find_map(ast::Identifier::cast)
                .map(|n| n.name())
        })
        .flatten()
}

/// PHP permits entry into plain blocks and conditional branches. Entering a
/// loop/switch or finally is illegal. Try/catch entry is legal and routes
/// through that statement's region worklist, retaining its finally context.
/// See PHP-8.4 Zend/zend_compile.c::zend_resolve_goto_label and
/// Zend/zend_opcode.c::zend_check_finally_breakout.
fn routes_label(node: &PhpSyntaxNode, target: &str) -> bool {
    let mut pending = vec![(node.clone(), 0usize)];
    let mut budget = MAX_STEPS;
    while let Some((node, depth)) = pending.pop() {
        if budget == 0 || depth > 400 {
            return false;
        }
        budget -= 1;
        if label(&node).as_deref() == Some(target) {
            return true;
        }
        if matches!(
            kind(&node),
            Some(
                N::Block
                    | N::AltBlock
                    | N::IfStmt
                    | N::ElseIfClause
                    | N::ElseClause
                    | N::TryStmt
                    | N::CatchClause
                    | N::CaseClause
            )
        ) {
            pending.extend(node.children().map(|child| (child, depth + 1)));
        }
    }
    false
}

fn push_state(
    queue: &mut VecDeque<(usize, Option<String>)>,
    states: &mut FxHashMap<(usize, Option<String>), (Env, usize)>,
    key: (usize, Option<String>),
    env: Env,
) {
    if let Some((old, visits)) = states.get_mut(&key) {
        let next = join(old.clone(), env);
        let next = if *visits >= 8 { widen(next) } else { next };
        if *old == next {
            return;
        }
        *old = next;
        *visits += 1;
    } else {
        states.insert(key.clone(), (env, 1));
    }
    queue.push_back(key);
}

/// Runtime operations may throw despite a normal return type. Their actual
/// evaluation environment is captured only while an unwind context is active.
pub(super) fn may_throw(node: &PhpSyntaxNode) -> bool {
    matches!(
        kind(node),
        Some(
            N::FuncCall
                | N::MethodCall
                | N::NullsafeMethodCall
                | N::StaticCall
                | N::NewExpr
                | N::IncludeExpr
                | N::EvalExpr
                | N::BinaryExpr
                | N::PropertyFetch
                | N::NullsafePropertyFetch
                | N::ArrayDimFetch
                | N::ClassConstFetch
                | N::StaticPropertyFetch
                | N::CastExpr
        )
    ) || kind(node) == Some(N::ConstFetch) && const_literal(node).is_none()
        || kind(node) == Some(N::AssignExpr)
            && exprs(node)
                .first()
                .is_some_and(|n| kind(n) != Some(N::Variable))
}

fn known_hierarchy(db: &PhpDb, name: &str) -> bool {
    let mut pending = vec![name.to_string()];
    let mut seen = Vec::new();
    while let Some(name) = pending.pop() {
        if seen.contains(&name) {
            continue;
        }
        if seen.len() >= 64 {
            return false;
        }
        seen.push(name.clone());
        let Some(class) = db.class(&name) else {
            return false;
        };
        pending.extend(class.parent.iter().chain(class.interfaces.iter()).cloned());
    }
    true
}

impl Analyzer<'_> {
    pub(super) fn record_type(&mut self, key: (TextRange, u16), ty: PhpType) {
        self.out
            .exprs
            .entry(key)
            .and_modify(|old| *old = PhpType::union([old.clone(), ty.clone()]))
            .or_insert(ty);
    }

    pub(super) fn widen_region(&mut self, range: TextRange) {
        for (at, accesses) in &mut self.out.variable_accesses {
            if range.contains_range(*at) {
                for access in accesses {
                    access.definition = DefinitionState::Unknown;
                }
            }
        }
        for ((at, _), ty) in self.out.exprs.iter_mut() {
            if range.contains_range(*at) {
                *ty = PhpType::Mixed;
            }
        }
        self.out.scopes.unknown_symbols_in(range);
    }

    pub(super) fn eval_flow(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> bool {
        self.expr(node, env) != PhpType::Never
    }

    pub(super) fn flow_statements(
        &mut self,
        list: &PhpSyntaxNode,
        env: Option<Env>,
        target: Option<&str>,
    ) -> Option<Env> {
        let statements = list
            .children()
            .filter(|node| ast::Stmt::can_cast(node.kind()) || kind(node) == Some(N::AltBlock))
            .collect::<Vec<_>>();
        let mut queue = VecDeque::new();
        let mut states = FxHashMap::default();
        let mut reached = vec![false; statements.len()];
        let first = target
            .and_then(|name| statements.iter().position(|n| routes_label(n, name)))
            .unwrap_or(0);
        if let Some(env) = env {
            push_state(
                &mut queue,
                &mut states,
                (first, target.map(str::to_string)),
                env,
            );
        }
        // Without labels every state is queued once: hand it over instead of
        // keeping a copy per statement (quadratic in a long script). Goto
        // targets may be revisited and keep their state for the join.
        let labelled = list
            .descendants()
            .any(|node| kind(&node) == Some(N::LabelStmt));
        let mut exits = Vec::new();
        while let Some(key) = queue.pop_front() {
            let env = if labelled {
                states.get(&key).unwrap().0.clone()
            } else {
                states.remove(&key).unwrap().0
            };
            let Some(statement) = statements.get(key.0) else {
                exits.push(Some(env));
                continue;
            };
            if self.flow_steps >= MAX_STEPS {
                self.widen_region(list.text_range());
                self.abrupt.push(Edge {
                    outcome: Outcome::Return(PhpType::Mixed),
                    env: env.clone(),
                });
                break;
            }
            reached[key.0] = true;
            self.out
                .statement_reachability
                .insert(statement.text_range(), true);
            let prior = self.abrupt.len();
            let normal = match key.1.as_deref() {
                Some(target) => self.resume_statement(statement, target, env),
                None => self.stmt(statement, env),
            };
            let edges = self.abrupt.split_off(prior);
            for edge in edges {
                if let Outcome::Goto(name) = &edge.outcome {
                    if let Some(index) = statements.iter().position(|n| routes_label(n, name)) {
                        push_state(
                            &mut queue,
                            &mut states,
                            (index, Some(name.clone())),
                            edge.env,
                        );
                        continue;
                    }
                }
                self.abrupt.push(edge);
            }
            if let Some(env) = normal {
                push_state(&mut queue, &mut states, (key.0 + 1, None), env);
            }
        }
        // Retain completion/type information in unreachable code, but never
        // let its returns or jumps contribute to reachable control flow.
        if self.flow_steps < MAX_STEPS {
            for (statement, reached) in statements.iter().zip(reached) {
                if !reached {
                    self.unreachable_variable_body(statement, Env::default());
                }
            }
        }
        merge(exits)
    }

    fn resume_statement(&mut self, node: &PhpSyntaxNode, target: &str, env: Env) -> Option<Env> {
        self.depth += 1;
        if self.depth > 400 {
            self.depth -= 1;
            self.widen_region(node.text_range());
            self.abrupt.push(Edge {
                outcome: Outcome::Return(PhpType::Mixed),
                env: env.clone(),
            });
            return None;
        }
        let result = self.resume_inner(node, target, env);
        self.depth -= 1;
        result
    }

    fn resume_inner(&mut self, node: &PhpSyntaxNode, target: &str, env: Env) -> Option<Env> {
        if label(node).as_deref() == Some(target) {
            return self.stmt(node, env);
        }
        if matches!(kind(node), Some(N::Block | N::AltBlock)) {
            return self.flow_statements(node, Some(env), Some(target));
        }
        if kind(node) == Some(N::TryStmt) {
            return self.try_flow_target(node, env, Some(target));
        }
        // Entry into one conditional branch does not evaluate its condition
        // or execute the other branches; normal completion rejoins after if.
        if kind(node) == Some(N::IfStmt) {
            if let Some(branch) = node.children().find(|n| routes_label(n, target)) {
                if matches!(kind(&branch), Some(N::ElseClause | N::ElseIfClause)) {
                    if let Some(body) = Self::body_child(&branch) {
                        return self.resume_statement(&body, target, env);
                    }
                } else {
                    return self.resume_statement(&branch, target, env);
                }
            }
        }
        self.abrupt.push(Edge {
            outcome: Outcome::Goto(target.into()),
            env,
        });
        None
    }

    fn capture(&mut self, node: &PhpSyntaxNode, env: Env) -> (Option<Env>, Vec<Edge>) {
        let start = self.abrupt.len();
        let normal = self.body(node, env);
        let edges = self.abrupt.split_off(start);
        (normal, edges)
    }

    pub(super) fn loop_flow(&mut self, node: &PhpSyntaxNode, mut env: Env) -> Option<Env> {
        let lists = node
            .children()
            .filter(|n| kind(n) == Some(N::ForExprList))
            .collect::<Vec<_>>();
        let expressions = exprs(node);
        let is_do = kind(node) == Some(N::DoWhileStmt);
        let is_for = kind(node) == Some(N::ForStmt);
        let is_foreach = kind(node) == Some(N::ForeachStmt);
        if is_for {
            if let Some(init) = lists.first() {
                for e in exprs(init) {
                    if !self.eval_flow(&e, &mut env) {
                        return None;
                    }
                }
            }
        }
        let condition = if is_for {
            lists.get(1).and_then(|l| exprs(l).last().cloned())
        } else if is_foreach {
            None
        } else {
            expressions.last().cloned()
        };
        let mut foreach_nonempty = false;
        let mut foreach_empty = false;
        let iteration = if is_foreach {
            let subject = expressions.first()?;
            let ty = self.expr(subject, &mut env);
            if ty == PhpType::Never {
                return None;
            }
            foreach_empty = ty.members().iter().all(|member| {
                member
                    .collection_view()
                    .is_some_and(|facts| facts.max_len == Some(0))
            });
            foreach_nonempty = ty.members().iter().all(|member| {
                member
                    .collection_view()
                    .is_some_and(|facts| facts.min_len > 0)
            });
            Some(self.iteration(&ty))
        } else {
            None
        };
        let body = Self::body_child(node);
        if foreach_empty {
            if let Some(body) = &body {
                self.unreachable_variable_body(body, env.clone());
            }
            return Some(env);
        }
        let initial = env.clone();
        let mut head = env;
        let mut exits = Vec::new();
        for pass in 0..12 {
            if self.flow_steps >= MAX_STEPS {
                head.unknown_symbols(true);
                exits.push(Some(head));
                self.abrupt.push(Edge {
                    outcome: Outcome::Return(PhpType::Mixed),
                    env: Env::default(),
                });
                break;
            }
            let mut entry = head.clone();
            if !is_do && !is_foreach {
                if is_for {
                    if let Some(list) = lists.get(1) {
                        for e in exprs(list) {
                            if !self.eval_flow(&e, &mut entry) {
                                return merge(exits);
                            }
                        }
                    }
                } else if let Some(condition) = &condition {
                    if !self.eval_flow(condition, &mut entry) {
                        return merge(exits);
                    }
                }
                if let Some(condition) = &condition {
                    let ty = self
                        .out
                        .type_of(condition)
                        .cloned()
                        .unwrap_or(PhpType::Mixed);
                    let (yes, no) = self.narrow(condition, entry);
                    if ty.falsey() != PhpType::Never {
                        exits.push(Some(no));
                    }
                    if ty.truthy() == PhpType::Never {
                        break;
                    }
                    entry = yes;
                }
            }
            if is_foreach {
                if !foreach_nonempty {
                    exits.push(Some(entry.clone()));
                }
                if let Some((key, value)) = &iteration {
                    let keyed = tok(node, T::DoubleArrow);
                    if keyed {
                        if let Some(target) = expressions.get(1) {
                            if !self.assign_to(target, key.clone(), &mut entry) {
                                return merge(exits);
                            }
                        }
                    }
                    if let Some(target) = expressions.get(if keyed { 2 } else { 1 }) {
                        let by_reference = tok(node, T::AmpersandFollowedByVarOrVararg)
                            || tok(node, T::AmpersandNotFollowedByVarOrVararg);
                        if by_reference {
                            match (
                                references::place(target),
                                expressions.first().and_then(references::place),
                            ) {
                                (Some(left), Some(mut source)) => {
                                    source.keys.push(references::ReferenceKey::Any);
                                    entry.bind(left.clone(), source);
                                    entry.write_place(&left, value.clone());
                                }
                                _ => entry.unknown_binding(),
                            }
                        } else if !self.assign_to(target, value.clone(), &mut entry) {
                            return merge(exits);
                        }
                    }
                }
                self.apply_doc_vars(node, &mut entry);
            }
            let (normal, edges) = body
                .as_ref()
                .map_or((Some(entry.clone()), Vec::new()), |b| {
                    self.capture(b, entry)
                });
            let mut backs = vec![normal];
            for mut edge in edges {
                match edge.outcome {
                    Outcome::Break(1) => exits.push(Some(edge.env)),
                    Outcome::Continue(1) => backs.push(Some(edge.env)),
                    Outcome::Break(n) => {
                        edge.outcome = Outcome::Break(n - 1);
                        self.abrupt.push(edge);
                    }
                    Outcome::Continue(n) => {
                        edge.outcome = Outcome::Continue(n - 1);
                        self.abrupt.push(edge);
                    }
                    _ => self.abrupt.push(edge),
                }
            }
            let Some(mut back) = merge(backs) else {
                break;
            };
            if is_for {
                if let Some(step) = lists.get(2) {
                    for e in exprs(step) {
                        if !self.eval_flow(&e, &mut back) {
                            return merge(exits);
                        }
                    }
                }
            }
            if is_do {
                if let Some(condition) = &condition {
                    if !self.eval_flow(condition, &mut back) {
                        return merge(exits);
                    }
                    let ty = self
                        .out
                        .type_of(condition)
                        .cloned()
                        .unwrap_or(PhpType::Mixed);
                    let (yes, no) = self.narrow(condition, back);
                    if ty.falsey() != PhpType::Never {
                        exits.push(Some(no));
                    }
                    if ty.truthy() == PhpType::Never {
                        break;
                    }
                    back = yes;
                } else {
                    exits.push(Some(back.clone()));
                }
            }
            if foreach_nonempty {
                exits.push(Some(back.clone()));
            }
            let next = join(initial.clone(), back);
            let next = if pass >= 7 { widen(next) } else { next };
            if next == head {
                break;
            }
            head = next;
        }
        merge(exits)
    }

    pub(super) fn switch_flow(&mut self, node: &PhpSyntaxNode, mut env: Env) -> Option<Env> {
        if let Some(subject) = exprs(node).first() {
            if !self.eval_flow(subject, &mut env) {
                return None;
            }
        }
        let cases = node
            .children()
            .find(|n| kind(n) == Some(N::CaseList))
            .map(|n| {
                n.children()
                    .filter(|n| kind(n) == Some(N::CaseClause))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut queue = VecDeque::new();
        let mut states = FxHashMap::default();
        let mut exits = Vec::new();
        let mut has_default = false;
        for (index, case) in cases.iter().enumerate() {
            has_default |= case
                .children_with_tokens()
                .filter_map(|e| e.into_token())
                .any(|t| t.kind() == T::Default);
            let mut entry = env.clone();
            let mut live = true;
            for value in exprs(case) {
                if !self.eval_flow(&value, &mut entry) {
                    live = false;
                    break;
                }
            }
            if live {
                push_state(&mut queue, &mut states, (index, None), entry);
            }
        }
        if !has_default {
            exits.push(Some(env));
        }
        while let Some(key) = queue.pop_front() {
            let env = states.get(&key).unwrap().0.clone();
            let Some(case) = cases.get(key.0) else {
                exits.push(Some(env));
                continue;
            };
            if self.flow_steps >= MAX_STEPS {
                self.abrupt.push(Edge {
                    outcome: Outcome::Return(PhpType::Mixed),
                    env,
                });
                break;
            }
            let prior = self.abrupt.len();
            let normal = self.flow_statements(case, Some(env), key.1.as_deref());
            for mut edge in self.abrupt.split_off(prior) {
                match &edge.outcome {
                    Outcome::Break(1) | Outcome::Continue(1) => exits.push(Some(edge.env)),
                    Outcome::Break(n) => {
                        edge.outcome = Outcome::Break(n - 1);
                        self.abrupt.push(edge);
                    }
                    Outcome::Continue(n) => {
                        edge.outcome = Outcome::Continue(n - 1);
                        self.abrupt.push(edge);
                    }
                    Outcome::Goto(name) => {
                        if let Some(index) = cases.iter().position(|case| routes_label(case, name))
                        {
                            push_state(
                                &mut queue,
                                &mut states,
                                (index, Some(name.clone())),
                                edge.env,
                            );
                        } else {
                            self.abrupt.push(edge);
                        }
                    }
                    _ => self.abrupt.push(edge),
                }
            }
            if let Some(env) = normal {
                push_state(&mut queue, &mut states, (key.0 + 1, None), env);
            }
        }
        merge(exits)
    }

    pub(super) fn try_flow(&mut self, node: &PhpSyntaxNode, env: Env) -> Option<Env> {
        self.try_flow_target(node, env, None)
    }

    fn try_flow_target(
        &mut self,
        node: &PhpSyntaxNode,
        env: Env,
        target: Option<&str>,
    ) -> Option<Env> {
        self.unwind_depth += 1;
        let result = self.try_inner(node, env, target);
        self.unwind_depth -= 1;
        result
    }

    fn try_inner(&mut self, node: &PhpSyntaxNode, env: Env, target: Option<&str>) -> Option<Env> {
        let body = node.children().find(|n| kind(n) == Some(N::Block))?;
        let catches = node
            .children()
            .filter(|n| kind(n) == Some(N::CatchClause))
            .collect::<Vec<_>>();
        let mut regions = vec![body];
        for catch in &catches {
            regions.push(catch.children().find(|n| kind(n) == Some(N::Block))?);
        }
        let mut queue = VecDeque::new();
        let mut states = FxHashMap::default();
        let first = target
            .and_then(|name| regions.iter().position(|region| routes_label(region, name)))
            .unwrap_or(0);
        push_state(
            &mut queue,
            &mut states,
            (first, target.map(str::to_string)),
            env,
        );
        let mut normals = Vec::new();
        let mut outgoing = Vec::new();
        while let Some(key) = queue.pop_front() {
            let env = states.get(&key).unwrap().0.clone();
            if self.flow_steps >= MAX_STEPS {
                outgoing.push(Edge {
                    outcome: Outcome::Return(PhpType::Mixed),
                    env,
                });
                break;
            }
            let prior = self.abrupt.len();
            let normal = self.flow_statements(&regions[key.0], Some(env), key.1.as_deref());
            normals.push(normal);
            for edge in coalesce(self.abrupt.split_off(prior)) {
                if let Outcome::Goto(name) = &edge.outcome {
                    if let Some(index) =
                        regions.iter().position(|region| routes_label(region, name))
                    {
                        push_state(
                            &mut queue,
                            &mut states,
                            (index, Some(name.clone())),
                            edge.env,
                        );
                        continue;
                    }
                }
                // Only throws from the try region enter these handlers.
                // A handler's own throws propagate to an enclosing try.
                if key.0 == 0 {
                    if let Outcome::Throw(ty) = &edge.outcome {
                        let names = ty.class_names();
                        let mut definitely_handled = false;
                        for (index, catch) in catches.iter().enumerate() {
                            let caught = ast::CatchClause::cast(catch.clone())
                                .map(|c| {
                                    c.types()
                                        .iter()
                                        .map(|n| self.names.resolve_class_name(&n.text_name()))
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            let matches = |name: &&str| {
                                caught.iter().any(|c| {
                                    name.eq_ignore_ascii_case(c) || self.db.is_subclass(name, c)
                                })
                            };
                            let definite = caught
                                .iter()
                                .any(|name| name.eq_ignore_ascii_case("Throwable"))
                                || !names.is_empty() && names.iter().all(matches);
                            let possible = definite
                                || names.iter().any(matches)
                                || !ty.is_known()
                                || names.is_empty()
                                || names.iter().any(|name| !known_hierarchy(self.db, name));
                            if possible {
                                let mut entry = edge.env.clone();
                                if let Some(var) =
                                    ast::significant_tokens(catch).find(|t| t.kind() == T::Variable)
                                {
                                    entry.insert(
                                        var.text().trim_start_matches('$').into(),
                                        PhpType::union(caught.iter().map(PhpType::named)),
                                    );
                                }
                                push_state(&mut queue, &mut states, (index + 1, None), entry);
                            }
                            if definite {
                                definitely_handled = true;
                                break;
                            }
                        }
                        if definitely_handled {
                            continue;
                        }
                    }
                }
                outgoing.push(edge);
            }
        }
        let normal = merge(normals);
        let Some(finally) = node
            .children()
            .find(|n| kind(n) == Some(N::FinallyClause))
            .and_then(|n| n.children().find(|n| kind(n) == Some(N::Block)))
        else {
            self.abrupt.extend(coalesce(outgoing));
            return normal;
        };
        let mut incoming = coalesce(outgoing)
            .into_iter()
            .map(|edge| (Some(edge.outcome), edge.env))
            .collect::<Vec<_>>();
        if let Some(env) = normal {
            incoming.push((None, env));
        }
        if incoming.is_empty()
            || incoming
                .iter()
                .all(|(outcome, _)| *outcome == Some(Outcome::Exit))
        {
            let aliases = self.symbol_aliases;
            let _ = self.capture(&finally, Env::default());
            self.symbol_aliases = aliases;
        }
        let mut exits = Vec::new();
        for (outcome, env) in incoming {
            // exit/die terminate immediately; finally does not run.
            if outcome == Some(Outcome::Exit) {
                self.abrupt.push(Edge {
                    outcome: Outcome::Exit,
                    env,
                });
                continue;
            }
            let (after, replacements) = self.capture(&finally, env);
            for edge in replacements {
                if matches!(
                    edge.outcome,
                    Outcome::Break(_) | Outcome::Continue(_) | Outcome::Goto(_)
                ) {
                    // PHP rejects jumps out of finally. Local finally labels
                    // and loops already consumed their legal jumps internally.
                    self.widen_region(finally.text_range());
                    self.abrupt.push(Edge {
                        outcome: Outcome::Return(PhpType::Mixed),
                        env: widen(edge.env),
                    });
                } else {
                    self.abrupt.push(edge);
                }
            }
            if let Some(env) = after {
                if let Some(outcome) = outcome {
                    self.abrupt.push(Edge { outcome, env });
                } else {
                    exits.push(Some(env));
                }
            }
        }
        merge(exits)
    }
}

#[cfg(test)]
#[path = "infer_flow_tests.rs"]
mod tests;
