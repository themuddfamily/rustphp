//! Flow-sensitive name lookup (roadmap §2.2 "Narrowing", "unbound/possibly
//! unbound flow analysis"): for every load of a name in a scope, which
//! bindings of that scope can reach it, and which conditions are known to
//! hold on the way (`if`/`elif`/`while` tests, early `return`/`raise`/
//! `continue`/`break`, `assert`).
//!
//! The walk is purely syntactic; `narrow.rs` turns the result into types.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use rustpy_core::{TextRange, TextSize};
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::{SyntaxKind, SyntaxNode};
use smol_str::SmolStr;

use crate::db::FileInfo;
use crate::scope::{BindingId, ScopeId, ScopeKind};

/// A condition known to be true (`positive`) or false on the way to a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pred {
    /// Range of the condition expression.
    pub cond: TextRange,
    pub positive: bool,
}

/// One way a value can reach a point: a binding of the analysed scope, or
/// (`None`) the value the name has in enclosing scopes, narrowed by `preds`
/// (applied in order).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reach {
    pub binding: Option<BindingId>,
    pub preds: Vec<Pred>,
}

/// Result of analysing one scope.
#[derive(Debug, Default)]
pub struct FlowInfo {
    /// Name loads (by name token start) → the values that can reach them.
    /// An empty list means the name is unbound at that point.
    pub refs: FxHashMap<TextSize, Vec<Reach>>,
    /// Binding targets (by name token start) → their binding.
    pub targets: FxHashMap<TextSize, BindingId>,
}

/// Per-file cache of analysed scopes (lives as long as the file version).
#[derive(Debug, Default)]
pub struct FlowCache(parking_lot::Mutex<FxHashMap<ScopeId, Arc<FlowInfo>>>);

/// Flow information for `scope` of `file`, computed once per file version.
/// Only module, class and function scopes are analysed.
pub fn flow_of(file: &FileInfo, scope: ScopeId) -> Arc<FlowInfo> {
    if let Some(f) = file.flow.0.lock().get(&scope) {
        return f.clone();
    }
    let info = Arc::new(analyze(file, scope));
    file.flow.0.lock().entry(scope).or_insert(info).clone()
}

/// The scope whose flow analysis covers references made in `scope`:
/// comprehensions run immediately, so they use their enclosing scope.
/// `None` inside lambdas and annotation scopes.
pub fn flow_scope(file: &FileInfo, scope: ScopeId) -> Option<ScopeId> {
    let mut cur = scope;
    loop {
        let s = file.scopes.scope(cur);
        match s.kind {
            ScopeKind::Module | ScopeKind::Class | ScopeKind::Function => return Some(cur),
            ScopeKind::Comprehension => cur = s.parent?,
            ScopeKind::Lambda | ScopeKind::TypeParams => return None,
        }
    }
}

/// More paths than this per name are collapsed per binding.
const MAX_REACH: usize = 8;
/// Conditions remembered per path.
const MAX_PREDS: usize = 12;
/// Loops nested deeper than this use one over-approximating pass.
const MAX_PRECISE_LOOP_DEPTH: usize = 3;

type State = FxHashMap<SmolStr, Vec<Reach>>;

#[derive(Default)]
struct LoopCtx {
    breaks: Vec<State>,
    continues: Vec<State>,
}

fn analyze(file: &FileInfo, scope: ScopeId) -> FlowInfo {
    let sc = file.scopes.scope(scope);
    let mut w = Walker::new(file, scope);
    let root = file.parse.syntax_node();
    match sc.kind {
        ScopeKind::Module => {
            if let Some(m) = ast::Module::cast(root) {
                w.stmts(m.statements(), Some(State::default()));
            }
        }
        ScopeKind::Function => {
            let Some(f) =
                node_at(&root, sc.range, SyntaxKind::FUNC_DEF).and_then(ast::FuncDef::cast)
            else {
                return w.info;
            };
            let mut st = State::default();
            for p in f.params().into_iter().flat_map(|p| p.params()) {
                if let Some(n) = p.name() {
                    w.bind_at(&mut st, n.text_range().start());
                }
            }
            w.block(f.body(), Some(st));
        }
        ScopeKind::Class => {
            let Some(c) =
                node_at(&root, sc.range, SyntaxKind::CLASS_DEF).and_then(ast::ClassDef::cast)
            else {
                return w.info;
            };
            w.block(c.body(), Some(State::default()));
        }
        _ => {}
    }
    w.info
}

fn node_at(root: &SyntaxNode, range: TextRange, kind: SyntaxKind) -> Option<SyntaxNode> {
    let start = match root.covering_element(range) {
        rustpy_syntax::rowan::NodeOrToken::Node(n) => n,
        rustpy_syntax::rowan::NodeOrToken::Token(t) => t.parent()?,
    };
    start
        .ancestors()
        .find(|a| a.text_range() == range && a.kind() == kind)
}

struct Walker<'a> {
    file: &'a FileInfo,
    is_class: bool,
    /// Names bound in the scope (minus `global`/`nonlocal` declarations).
    tracked: FxHashSet<SmolStr>,
    /// Name token start → binding of the scope.
    by_pos: FxHashMap<TextSize, BindingId>,
    loops: Vec<LoopCtx>,
    /// Names bound by the comprehensions being walked (they shadow ours).
    shadowed: Vec<FxHashSet<SmolStr>>,
    info: FlowInfo,
}

impl<'a> Walker<'a> {
    fn new(file: &'a FileInfo, scope: ScopeId) -> Self {
        let sc = file.scopes.scope(scope);
        let mut tracked = FxHashSet::default();
        let mut by_pos = FxHashMap::default();
        for (name, ids) in &sc.bindings {
            if sc.globals.iter().any(|g| g == name) || sc.nonlocals.iter().any(|g| g == name) {
                continue;
            }
            for id in ids {
                let b = file.scopes.binding(*id);
                if b.is_definition() {
                    tracked.insert(name.clone());
                    by_pos.insert(b.range.start(), *id);
                }
            }
        }
        Self {
            file,
            is_class: sc.kind == ScopeKind::Class,
            tracked,
            by_pos,
            loops: Vec::new(),
            shadowed: Vec::new(),
            info: FlowInfo::default(),
        }
    }

    // ----- state helpers -------------------------------------------------------

    /// Binds the binding whose name token starts at `start` (if it belongs to the scope).
    fn bind_at(&mut self, st: &mut State, start: TextSize) {
        let Some(&id) = self.by_pos.get(&start) else {
            return;
        };
        let name = &self.file.scopes.binding(id).name;
        if !self.tracked.contains(name) {
            return;
        }
        self.info.targets.insert(start, id);
        st.insert(
            name.clone(),
            vec![Reach {
                binding: Some(id),
                preds: Vec::new(),
            }],
        );
    }

    fn record(&mut self, st: &State, name: &str, start: TextSize) {
        if self.shadowed.iter().any(|s| s.contains(name)) {
            return;
        }
        // Class bodies are invisible from inside comprehensions.
        if self.is_class && !self.shadowed.is_empty() {
            return;
        }
        if self.tracked.contains(name) {
            self.info
                .refs
                .insert(start, st.get(name).cloned().unwrap_or_default());
        } else if let Some(r) = st.get(name) {
            self.info.refs.insert(start, r.clone());
        }
    }

    /// Records that `cond` evaluated to `positive` for every name it can narrow.
    fn narrow(&self, st: &mut State, cond: &ast::Expr, positive: bool) {
        let pred = Pred {
            cond: cond.text_range(),
            positive,
        };
        let mut names = Vec::new();
        subjects(cond, &mut names, 0);
        names.dedup();
        for name in names {
            if self.tracked.contains(&name) {
                if let Some(rs) = st.get_mut(&name) {
                    for r in rs.iter_mut() {
                        push_pred(r, pred);
                    }
                    compact(rs);
                }
            } else {
                let rs = st.entry(name).or_insert_with(|| {
                    vec![Reach {
                        binding: None,
                        preds: Vec::new(),
                    }]
                });
                for r in rs.iter_mut() {
                    push_pred(r, pred);
                }
                compact(rs);
            }
        }
    }

    /// Joins the states of paths meeting at one point (`None`: unreachable).
    fn merge(&self, states: Vec<Option<State>>) -> Option<State> {
        let mut live: Vec<State> = states.into_iter().flatten().collect();
        match live.len() {
            0 => return None,
            1 => return live.pop(),
            _ => {}
        }
        let mut keys: Vec<SmolStr> = Vec::new();
        let mut seen: FxHashSet<SmolStr> = FxHashSet::default();
        for s in &live {
            for k in s.keys() {
                if seen.insert(k.clone()) {
                    keys.push(k.clone());
                }
            }
        }
        let plain = Reach {
            binding: None,
            preds: Vec::new(),
        };
        let mut out = State::default();
        for k in keys {
            let tracked = self.tracked.contains(&k);
            let mut rs: Vec<Reach> = Vec::new();
            for s in &live {
                match s.get(&k) {
                    Some(v) => {
                        for r in v {
                            if !rs.contains(r) {
                                rs.push(r.clone());
                            }
                        }
                    }
                    // An enclosing-scope name without conditions on this path.
                    None if !tracked && !rs.contains(&plain) => rs.push(plain.clone()),
                    None => {}
                }
            }
            compact(&mut rs);
            if !tracked && rs.len() == 1 && rs[0] == plain {
                continue;
            }
            out.insert(k, rs);
        }
        Some(out)
    }

    /// Adds every binding made inside `range` as a possible value (used where
    /// precise ordering is unknown: exception handlers, deeply nested loops).
    fn with_bindings_in(&self, mut st: State, range: TextRange) -> State {
        for (pos, id) in &self.by_pos {
            if !range.contains(*pos) {
                continue;
            }
            let name = &self.file.scopes.binding(*id).name;
            if !self.tracked.contains(name) {
                continue;
            }
            let r = Reach {
                binding: Some(*id),
                preds: Vec::new(),
            };
            let rs = st.entry(name.clone()).or_default();
            if !rs.contains(&r) {
                rs.push(r);
            }
            compact(rs);
        }
        st
    }

    // ----- statements ------------------------------------------------------------

    fn block(&mut self, block: Option<ast::Block>, st: Option<State>) -> Option<State> {
        match block {
            Some(b) => self.stmts(b.statements(), st),
            None => st,
        }
    }

    fn stmts(
        &mut self,
        stmts: impl Iterator<Item = ast::Stmt>,
        st: Option<State>,
    ) -> Option<State> {
        let mut cur = st;
        for s in stmts {
            // Code after `return`/`raise`/… is not analysed.
            let state = cur?;
            cur = self.stmt(&s, state);
        }
        cur
    }

    fn stmt(&mut self, s: &ast::Stmt, mut st: State) -> Option<State> {
        match s {
            ast::Stmt::Expr(e) => {
                let x = e.expr()?;
                self.visit(x.syntax(), &mut st);
                if is_no_return_call(&x) {
                    return None;
                }
                Some(st)
            }
            ast::Stmt::Assign(a) => {
                if let Some(v) = a.value() {
                    self.visit(v.syntax(), &mut st);
                }
                for t in a.targets() {
                    self.target(&t, &mut st);
                }
                Some(st)
            }
            ast::Stmt::AugAssign(a) => {
                // The target is read before it is written.
                if let Some(t) = a.target() {
                    self.visit(t.syntax(), &mut st);
                }
                if let Some(v) = a.value() {
                    self.visit(v.syntax(), &mut st);
                }
                if let Some(ast::Expr::Name(n)) = a.target() {
                    if let Some(tok) = n.name_token() {
                        self.bind_at(&mut st, tok.text_range().start());
                    }
                }
                Some(st)
            }
            ast::Stmt::AnnAssign(a) => {
                if let Some(ann) = a.annotation() {
                    self.visit(ann.syntax(), &mut st);
                }
                if let Some(v) = a.value() {
                    self.visit(v.syntax(), &mut st);
                }
                if let Some(t) = a.target() {
                    if a.value().is_some() {
                        self.target(&t, &mut st);
                    } else if !matches!(t.clone().unparen(), ast::Expr::Name(_)) {
                        // Annotation-only declarations do not store a value.
                        // Expression targets still evaluate their object/index.
                        self.visit(t.syntax(), &mut st);
                    }
                }
                Some(st)
            }
            ast::Stmt::Return(r) => {
                if let Some(v) = r.value() {
                    self.visit(v.syntax(), &mut st);
                }
                None
            }
            ast::Stmt::Raise(r) => {
                for e in [r.exception(), r.cause()].into_iter().flatten() {
                    self.visit(e.syntax(), &mut st);
                }
                None
            }
            ast::Stmt::Pass(_) | ast::Stmt::Global(_) | ast::Stmt::Nonlocal(_) => Some(st),
            ast::Stmt::Break(_) => {
                if let Some(l) = self.loops.last_mut() {
                    l.breaks.push(st);
                }
                None
            }
            ast::Stmt::Continue(_) => {
                if let Some(l) = self.loops.last_mut() {
                    l.continues.push(st);
                }
                None
            }
            ast::Stmt::Del(d) => {
                for t in d.targets() {
                    self.del_target(&t, &mut st);
                }
                Some(st)
            }
            ast::Stmt::Assert(a) => {
                let test = a.test();
                if let Some(t) = &test {
                    self.visit(t.syntax(), &mut st);
                }
                if let Some(m) = a.message() {
                    self.visit(m.syntax(), &mut st);
                }
                match test {
                    Some(t) if is_constant(&t) == Some(false) => None,
                    Some(t) => {
                        self.narrow(&mut st, &t, true);
                        Some(st)
                    }
                    None => Some(st),
                }
            }
            ast::Stmt::Import(i) => {
                for alias in i.aliases() {
                    if let Some(tok) = alias.alias().or_else(|| alias.name_token()) {
                        self.bind_at(&mut st, tok.text_range().start());
                    }
                }
                Some(st)
            }
            ast::Stmt::ImportFrom(f) => {
                for alias in f.aliases() {
                    if let Some(tok) = alias.alias().or_else(|| alias.name_token()) {
                        self.bind_at(&mut st, tok.text_range().start());
                    }
                }
                Some(st)
            }
            ast::Stmt::If(i) => self.if_stmt(i, st),
            ast::Stmt::While(w) => self.while_stmt(w, st),
            ast::Stmt::For(f) => self.for_stmt(f, st),
            ast::Stmt::Try(t) => self.try_stmt(t, st),
            ast::Stmt::With(w) => {
                for item in w.items() {
                    if let Some(c) = item.context_expr() {
                        self.visit(c.syntax(), &mut st);
                    }
                    if let Some(t) = item.target() {
                        self.target(&t, &mut st);
                    }
                }
                self.block(w.body(), Some(st))
            }
            ast::Stmt::FuncDef(f) => {
                // Decorators, defaults and annotations run when `def` executes.
                for d in f.decorators() {
                    if let Some(e) = d.expr() {
                        self.visit(e.syntax(), &mut st);
                    }
                }
                for p in f.params().into_iter().flat_map(|p| p.params()) {
                    for e in [p.default(), p.annotation()].into_iter().flatten() {
                        self.visit(e.syntax(), &mut st);
                    }
                }
                if let Some(r) = f.return_annotation() {
                    self.visit(r.syntax(), &mut st);
                }
                if let Some(n) = f.name() {
                    self.bind_at(&mut st, n.text_range().start());
                }
                Some(st)
            }
            ast::Stmt::ClassDef(c) => {
                for d in c.decorators() {
                    if let Some(e) = d.expr() {
                        self.visit(e.syntax(), &mut st);
                    }
                }
                if let Some(args) = c.arguments() {
                    self.visit(args.syntax(), &mut st);
                }
                if let Some(n) = c.name() {
                    self.bind_at(&mut st, n.text_range().start());
                }
                Some(st)
            }
            ast::Stmt::TypeAlias(t) => {
                if let Some(n) = t.name() {
                    self.bind_at(&mut st, n.text_range().start());
                }
                Some(st)
            }
            ast::Stmt::Match(m) => self.match_stmt(m, st),
        }
    }

    fn target(&mut self, t: &ast::Expr, st: &mut State) {
        match t {
            ast::Expr::Name(n) => {
                if let Some(tok) = n.name_token() {
                    self.bind_at(st, tok.text_range().start());
                }
            }
            ast::Expr::Tuple(x) => {
                for e in x.elements() {
                    self.target(&e, st);
                }
            }
            ast::Expr::List(x) => {
                for e in x.elements() {
                    self.target(&e, st);
                }
            }
            ast::Expr::Paren(p) => {
                if let Some(i) = p.inner() {
                    self.target(&i, st);
                }
            }
            ast::Expr::Star(s) => {
                if let Some(i) = s.expr() {
                    self.target(&i, st);
                }
            }
            // Attribute / subscript targets read their object and index.
            other => self.visit(other.syntax(), st),
        }
    }

    fn del_target(&mut self, t: &ast::Expr, st: &mut State) {
        match t {
            ast::Expr::Name(n) => {
                if let Some(tok) = n.name_token() {
                    if self.tracked.contains(tok.text()) {
                        st.insert(SmolStr::new(tok.text()), Vec::new());
                    } else {
                        st.remove(tok.text());
                    }
                }
            }
            ast::Expr::Tuple(x) => {
                for e in x.elements() {
                    self.del_target(&e, st);
                }
            }
            ast::Expr::List(x) => {
                for e in x.elements() {
                    self.del_target(&e, st);
                }
            }
            ast::Expr::Paren(p) => {
                if let Some(i) = p.inner() {
                    self.del_target(&i, st);
                }
            }
            other => self.visit(other.syntax(), st),
        }
    }

    fn if_stmt(&mut self, i: &ast::IfStmt, mut st: State) -> Option<State> {
        let mut ends: Vec<Option<State>> = Vec::new();
        let cond = i.condition();
        if let Some(c) = &cond {
            self.visit(c.syntax(), &mut st);
        }
        let constant = cond.as_ref().and_then(is_constant);
        let mut then_st = st.clone();
        if let Some(c) = &cond {
            self.narrow(&mut then_st, c, true);
        }
        let then_end = self.block(i.body(), Some(then_st));
        if constant != Some(false) {
            ends.push(then_end);
        }
        let mut rest = st;
        if let Some(c) = &cond {
            self.narrow(&mut rest, c, false);
        }
        let mut rest = if constant == Some(true) {
            None
        } else {
            Some(rest)
        };
        for e in i.elif_clauses() {
            let Some(mut r) = rest.take() else {
                // Unreachable `elif`s are still walked for their references.
                self.block(e.body(), None);
                continue;
            };
            let c = e.condition();
            if let Some(c) = &c {
                self.visit(c.syntax(), &mut r);
            }
            let mut t = r.clone();
            if let Some(c) = &c {
                self.narrow(&mut t, c, true);
                self.narrow(&mut r, c, false);
            }
            ends.push(self.block(e.body(), Some(t)));
            rest = Some(r);
        }
        match i.else_clause() {
            Some(e) => ends.push(self.block(e.body(), rest)),
            None => ends.push(rest),
        }
        self.merge(ends)
    }

    fn while_stmt(&mut self, w: &ast::WhileStmt, st: State) -> Option<State> {
        let cond = w.condition();
        let infinite = cond.as_ref().and_then(is_constant) == Some(true);
        let precise = self.loops.len() < MAX_PRECISE_LOOP_DEPTH;
        let passes = if precise { 2 } else { 1 };
        let mut head = if precise {
            st.clone()
        } else {
            self.with_bindings_in(st.clone(), w.syntax().text_range())
        };
        let mut cond_state = head.clone();
        let mut last = LoopCtx::default();
        for pass in 0..passes {
            let mut h = head.clone();
            if let Some(c) = &cond {
                self.visit(c.syntax(), &mut h);
            }
            let mut body_in = h.clone();
            if let Some(c) = &cond {
                self.narrow(&mut body_in, c, true);
            }
            self.loops.push(LoopCtx::default());
            let end = self.block(w.body(), Some(body_in));
            let ctx = self.loops.pop().unwrap_or_default();
            cond_state = h;
            if pass + 1 < passes {
                let mut all = vec![Some(st.clone()), end];
                all.extend(ctx.continues.into_iter().map(Some));
                head = self.merge(all).unwrap_or_else(|| st.clone());
            } else {
                last = ctx;
            }
        }
        // The loop ends normally when its condition is false.
        let exit = if infinite {
            None
        } else {
            let mut e = cond_state;
            if let Some(c) = &cond {
                self.narrow(&mut e, c, false);
            }
            Some(e)
        };
        let after = match w.else_clause() {
            Some(e) => self.block(e.body(), exit),
            None => exit,
        };
        let mut ends = vec![after];
        ends.extend(last.breaks.into_iter().map(Some));
        self.merge(ends)
    }

    fn for_stmt(&mut self, f: &ast::ForStmt, mut st: State) -> Option<State> {
        if let Some(it) = f.iter() {
            self.visit(it.syntax(), &mut st);
        }
        let precise = self.loops.len() < MAX_PRECISE_LOOP_DEPTH;
        let passes = if precise { 2 } else { 1 };
        let mut head = if precise {
            st.clone()
        } else {
            self.with_bindings_in(st.clone(), f.syntax().text_range())
        };
        let mut exit = None;
        let mut last = LoopCtx::default();
        for pass in 0..passes {
            let mut body_in = head.clone();
            if let Some(t) = f.target() {
                self.target(&t, &mut body_in);
            }
            self.loops.push(LoopCtx::default());
            let end = self.block(f.body(), Some(body_in));
            let ctx = self.loops.pop().unwrap_or_default();
            let mut all = vec![
                Some(if pass + 1 < passes {
                    st.clone()
                } else {
                    head.clone()
                }),
                end,
            ];
            all.extend(ctx.continues.iter().cloned().map(Some));
            let merged = self.merge(all);
            if pass + 1 < passes {
                head = merged.unwrap_or_else(|| st.clone());
            } else {
                // The iterable may be exhausted before any (further) iteration.
                exit = merged;
                last = ctx;
            }
        }
        let after = match f.else_clause() {
            Some(e) => self.block(e.body(), exit),
            None => exit,
        };
        let mut ends = vec![after];
        ends.extend(last.breaks.into_iter().map(Some));
        self.merge(ends)
    }

    fn try_stmt(&mut self, t: &ast::TryStmt, st: State) -> Option<State> {
        // An exception can leave the body before any of its statements.
        let mut snaps: Vec<Option<State>> = vec![Some(st.clone())];
        let mut cur = Some(st.clone());
        if let Some(b) = t.body() {
            for s in b.statements() {
                let Some(state) = cur else { break };
                cur = self.stmt(&s, state);
                snaps.push(cur.clone());
            }
        }
        let body_end = cur;
        let mut handler_in = self.merge(snaps).unwrap_or_else(|| st.clone());
        if let Some(b) = t.body() {
            handler_in = self.with_bindings_in(handler_in, b.syntax().text_range());
        }
        let normal = match t.else_clause() {
            Some(e) => self.block(e.body(), body_end),
            None => body_end,
        };
        let mut ends = vec![normal];
        for h in t.except_clauses() {
            let mut hs = handler_in.clone();
            if let Some(ty) = h.exception_type() {
                self.visit(ty.syntax(), &mut hs);
            }
            let name = h.name();
            if let Some(n) = &name {
                self.bind_at(&mut hs, n.text_range().start());
            }
            let mut end = self.block(h.body(), Some(hs));
            // `except E as e` unbinds `e` when the handler ends.
            if let (Some(e), Some(n)) = (end.as_mut(), &name) {
                if self.tracked.contains(n.text()) {
                    e.insert(SmolStr::new(n.text()), Vec::new());
                }
            }
            ends.push(end);
        }
        let after = self.merge(ends);
        match t.finally_clause() {
            Some(fin) => {
                // Only the normal path continues after the statement (an
                // unhandled exception leaves through `finally`) …
                let cont = if after.is_some() {
                    self.block(fin.body(), after.clone())
                } else {
                    None
                };
                // … but `finally` also runs after exceptions and early exits:
                // walked last, its references see every path.
                let fin_in = self.merge(vec![after, Some(handler_in)]);
                let _ = self.block(fin.body(), fin_in);
                cont
            }
            None => after,
        }
    }

    fn match_stmt(&mut self, m: &ast::MatchStmt, mut st: State) -> Option<State> {
        if let Some(s) = m.subject() {
            self.visit(s.syntax(), &mut st);
        }
        let mut ends = Vec::new();
        let mut exhaustive = false;
        for case in m.cases() {
            let mut cs = st.clone();
            if let Some(p) = case.pattern() {
                for tok in p
                    .descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(|t| t.kind() == SyntaxKind::IDENT)
                {
                    self.bind_at(&mut cs, tok.text_range().start());
                }
                if case.guard().is_none() && is_irrefutable(&p) {
                    exhaustive = true;
                }
            }
            if let Some(g) = case.guard() {
                self.visit(g.syntax(), &mut cs);
                self.narrow(&mut cs, &g, true);
            }
            ends.push(self.block(case.body(), Some(cs)));
            if exhaustive {
                break;
            }
        }
        if !exhaustive {
            ends.push(Some(st));
        }
        self.merge(ends)
    }

    // ----- expressions -------------------------------------------------------------

    /// Visits an expression in evaluation order: records name loads and
    /// applies walrus bindings.
    fn visit(&mut self, node: &SyntaxNode, st: &mut State) {
        match node.kind() {
            SyntaxKind::NAME_EXPR => {
                if let Some(tok) = ast::NameExpr::cast(node.clone()).and_then(|n| n.name_token()) {
                    self.record(st, tok.text(), tok.text_range().start());
                }
            }
            SyntaxKind::NAMED_EXPR => {
                let Some(n) = ast::NamedExpr::cast(node.clone()) else {
                    return;
                };
                if let Some(v) = n.value() {
                    self.visit(v.syntax(), st);
                }
                if let Some(t) = n.target().and_then(|t| t.name_token()) {
                    self.bind_at(st, t.text_range().start());
                }
            }
            SyntaxKind::LAMBDA_EXPR => {
                // Only the defaults run now; the body is a scope of its own.
                let params = ast::LambdaExpr::cast(node.clone()).and_then(|l| l.params());
                for p in params.into_iter().flat_map(|p| p.params()) {
                    if let Some(d) = p.default() {
                        self.visit(d.syntax(), st);
                    }
                }
            }
            SyntaxKind::LIST_COMP
            | SyntaxKind::SET_COMP
            | SyntaxKind::GENERATOR_EXPR
            | SyntaxKind::DICT_COMP => self.comprehension(node, st),
            SyntaxKind::CONDITIONAL_EXPR => {
                let Some(c) = ast::ConditionalExpr::cast(node.clone()) else {
                    return;
                };
                for e in [c.condition(), c.true_expr(), c.false_expr()]
                    .into_iter()
                    .flatten()
                {
                    self.visit(e.syntax(), st);
                }
            }
            _ => {
                for child in node.children() {
                    self.visit(&child, st);
                }
            }
        }
    }

    fn comprehension(&mut self, node: &SyntaxNode, st: &mut State) {
        let own: FxHashSet<SmolStr> = self
            .file
            .scopes
            .scope_for_node(node.text_range())
            .map(|s| self.file.scopes.scope(s).bindings.keys().cloned().collect())
            .unwrap_or_default();
        let mut first = true;
        // Clauses run before the element.
        for c in node
            .children()
            .filter(|c| matches!(c.kind(), SyntaxKind::COMP_FOR | SyntaxKind::COMP_IF))
        {
            if c.kind() == SyntaxKind::COMP_FOR {
                let Some(f) = ast::CompFor::cast(c.clone()) else {
                    continue;
                };
                if let Some(it) = f.iter() {
                    // The first iterable is evaluated in the enclosing scope.
                    if first {
                        self.visit(it.syntax(), st);
                    } else {
                        self.shadowed.push(own.clone());
                        self.visit(it.syntax(), st);
                        self.shadowed.pop();
                    }
                }
                first = false;
            } else {
                self.shadowed.push(own.clone());
                for e in c.children() {
                    self.visit(&e, st);
                }
                self.shadowed.pop();
            }
        }
        self.shadowed.push(own);
        for e in node
            .children()
            .filter(|c| !matches!(c.kind(), SyntaxKind::COMP_FOR | SyntaxKind::COMP_IF))
        {
            self.visit(&e, st);
        }
        self.shadowed.pop();
    }
}

fn push_pred(r: &mut Reach, p: Pred) {
    if r.preds.len() < MAX_PREDS && !r.preds.contains(&p) {
        r.preds.push(p);
    }
}

/// Drops paths implied by a less narrowed path of the same binding and
/// collapses long lists.
fn compact(rs: &mut Vec<Reach>) {
    let mut i = 0;
    while i < rs.len() {
        let subsumed = rs.iter().enumerate().any(|(j, o)| {
            j != i
                && o.binding == rs[i].binding
                && o.preds.len() < rs[i].preds.len()
                && o.preds.iter().all(|p| rs[i].preds.contains(p))
        });
        if subsumed {
            rs.remove(i);
        } else {
            i += 1;
        }
    }
    if rs.len() > MAX_REACH {
        // Keep one path per binding with the conditions common to all of them.
        let mut out: Vec<Reach> = Vec::new();
        for r in rs.drain(..) {
            match out.iter_mut().find(|o| o.binding == r.binding) {
                Some(o) => o.preds.retain(|p| r.preds.contains(p)),
                None => out.push(r),
            }
        }
        *rs = out;
    }
}

/// Names a condition can narrow: tested names, `isinstance`/`callable`
/// subjects, compared names, walrus targets.
fn subjects(cond: &ast::Expr, out: &mut Vec<SmolStr>, depth: usize) {
    if depth > 16 {
        return;
    }
    match cond.clone().unparen() {
        ast::Expr::Not(n) => {
            if let Some(o) = n.operand() {
                subjects(&o, out, depth + 1);
            }
        }
        ast::Expr::BoolOp(b) => {
            for o in b.operands() {
                subjects(&o, out, depth + 1);
            }
        }
        ast::Expr::Name(n) => out.push(SmolStr::new(n.name_text())),
        ast::Expr::Named(w) => {
            if let Some(t) = w.target() {
                out.push(SmolStr::new(t.name_text()));
            }
        }
        ast::Expr::Call(c) => {
            let callee = match c.callee() {
                Some(ast::Expr::Name(n)) => n.name_text(),
                _ => return,
            };
            if matches!(
                callee.as_str(),
                "isinstance" | "issubclass" | "callable" | "type"
            ) {
                if let Some(a) = c.arg_list().and_then(|a| a.positional().next()) {
                    subject_name(&a, out);
                }
            }
        }
        ast::Expr::Compare(c) => {
            for o in c.operands() {
                match o.clone().unparen() {
                    ast::Expr::Call(call) => subjects(&ast::Expr::Call(call), out, depth + 1),
                    other => subject_name(&other, out),
                }
            }
        }
        _ => {}
    }
}

fn subject_name(e: &ast::Expr, out: &mut Vec<SmolStr>) {
    match e.clone().unparen() {
        ast::Expr::Name(n) => out.push(SmolStr::new(n.name_text())),
        ast::Expr::Named(w) => {
            if let Some(t) = w.target() {
                out.push(SmolStr::new(t.name_text()));
            }
        }
        _ => {}
    }
}

/// `True`/`1` → `Some(true)`, `False`/`0` → `Some(false)`.
fn is_constant(e: &ast::Expr) -> Option<bool> {
    match e.clone().unparen() {
        ast::Expr::Literal(l) => match l.kind()? {
            SyntaxKind::TRUE_KW => Some(true),
            SyntaxKind::FALSE_KW => Some(false),
            SyntaxKind::INT_NUMBER => Some(l.syntax().text() != "0"),
            _ => None,
        },
        _ => None,
    }
}

/// Calls that never return (`sys.exit()`, `exit()`, `os._exit()`, `assert_never()`).
fn is_no_return_call(e: &ast::Expr) -> bool {
    let ast::Expr::Call(c) = e else { return false };
    let Some(callee) = c.callee() else {
        return false;
    };
    let text = callee.syntax().text().to_string();
    matches!(
        text.as_str(),
        "sys.exit"
            | "exit"
            | "quit"
            | "os._exit"
            | "os.abort"
            | "assert_never"
            | "typing.assert_never"
            | "typing_extensions.assert_never"
    )
}

/// Patterns that match every subject (`_`, a capture, `x as y`, alternatives containing one).
fn is_irrefutable(p: &SyntaxNode) -> bool {
    match p.kind() {
        SyntaxKind::MATCH_WILDCARD_PATTERN | SyntaxKind::MATCH_CAPTURE_PATTERN => true,
        SyntaxKind::MATCH_AS_PATTERN => p
            .children()
            .find(|c| c.kind().is_pattern())
            .is_none_or(|c| is_irrefutable(&c)),
        SyntaxKind::MATCH_OR_PATTERN => p.children().any(|c| is_irrefutable(&c)),
        SyntaxKind::MATCH_GROUP_PATTERN => p.children().next().is_some_and(|c| is_irrefutable(&c)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::db::Analysis;

    /// Names of the bindings (as `name@line`) reaching the `nth` load of `name`.
    fn reaching(src: &str, name: &str, nth: usize) -> Vec<String> {
        let db = Analysis::for_project(Path::new("/proj"));
        let id = db.set_file_text(Path::new("/proj/m.py"), src);
        let file = db.file(id).unwrap();
        let loads: Vec<&crate::scope::Reference> = file
            .scopes
            .references
            .iter()
            .filter(|r| r.name == name && !r.is_write)
            .collect();
        let r = loads[nth];
        let scope = flow_scope(&file, r.scope).unwrap();
        let info = flow_of(&file, scope);
        let line = |off: TextSize| src[..usize::from(off)].matches('\n').count() + 1;
        let mut out: Vec<String> = info
            .refs
            .get(&r.range.start())
            .map(|rs| {
                rs.iter()
                    .map(|x| match x.binding {
                        Some(b) => format!(
                            "{}@{}{}",
                            name,
                            line(file.scopes.binding(b).range.start()),
                            if x.preds.is_empty() { "" } else { "?" }
                        ),
                        None => format!("outer{}", if x.preds.is_empty() { "" } else { "?" }),
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }

    #[test]
    fn sequential_assignments_kill_earlier_ones() {
        let src = "parts = 'a,b'.split(',')\nparts.append('c')\nparts = ','.join(parts)\nparts\n";
        assert_eq!(reaching(src, "parts", 0), vec!["parts@1"]);
        // The right-hand side still sees the old binding.
        assert_eq!(reaching(src, "parts", 1), vec!["parts@1"]);
        assert_eq!(reaching(src, "parts", 2), vec!["parts@3"]);
    }

    #[test]
    fn branches_merge_and_early_exits_drop_paths() {
        let src = "def f(c):\n    x = None\n    if c:\n        x = 1\n    x\n    y = 1\n    if c:\n        y = 'a'\n        return\n    y\n";
        assert_eq!(reaching(src, "x", 0), vec!["x@2", "x@4"]);
        assert_eq!(reaching(src, "y", 0), vec!["y@6"]);
    }

    #[test]
    fn loops_carry_bindings_around() {
        let src = "x = 0\nfor i in range(3):\n    x\n    x = 'a'\nx\nwhile True:\n    z = 1\n    break\nz\n";
        assert_eq!(reaching(src, "x", 0), vec!["x@1", "x@4"]);
        assert_eq!(reaching(src, "x", 1), vec!["x@1", "x@4"]);
        assert_eq!(reaching(src, "z", 0), vec!["z@7"]);
    }

    #[test]
    fn try_handlers_and_del() {
        let src = "try:\n    v = int('1')\nexcept ValueError:\n    v = None\nv\nw = 1\ndel w\nw\n";
        assert_eq!(reaching(src, "v", 0), vec!["v@2", "v@4"]);
        assert!(reaching(src, "w", 0).is_empty());
    }

    #[test]
    fn conditions_narrow_outer_names_and_walrus_targets() {
        let src = "g = None\ndef f():\n    if g is not None:\n        g\n    if (m := len('')) and m:\n        m\n";
        assert_eq!(reaching(src, "g", 1), vec!["outer?"]);
        assert_eq!(reaching(src, "m", 1), vec!["m@5?"]);
    }

    #[test]
    fn comprehension_targets_shadow_and_class_scope_is_skipped() {
        let src = "x = 1\nys = [x for x in 'ab']\nx\n";
        // `x` inside the comprehension is its own target: not recorded for the module.
        assert!(reaching(src, "x", 0).is_empty());
        assert_eq!(reaching(src, "x", 1), vec!["x@1"]);
    }
}
