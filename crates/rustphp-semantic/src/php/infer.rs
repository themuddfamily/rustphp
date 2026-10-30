//! Type inference for PHP (roadmap "Type inference"): a forward,
//! flow-sensitive walk over a function body (or a file's top-level code)
//! that records the type of every expression it evaluates.
//!
//! * Variables get the types of their assignments, parameters (declared and
//!   `@param`), `foreach` elements, `catch` variables, closure `use` captures,
//!   inline `/** @var T $x */` and `global`/`static` declarations.
//! * Expressions get types from literals, operators, `new`, `clone`, calls
//!   (functions, methods, static methods, through the [`PhpDb`] across
//!   files, with `static`/`self`/templates resolved), properties, constants,
//!   array access, `match`, ternaries and `??`.
//! * Conditions narrow: `instanceof`, `is_*()`, `=== null`/`!== null`,
//!   truthiness, `isset`/`empty`, `&&`/`||`/`!`, `assert()`, and early
//!   `return`/`throw`/`continue`/`exit` (the `else` env continues).
//!   Narrowing also tracks `$var->prop` paths.
//! * Branches merge (union per variable); loops run their body twice so
//!   types assigned in the body reach the loop head.
//!
//! The recorded types answer "type of the expression at offset"
//! ([`super::query`]).

#[path = "infer_arrays.rs"]
mod arrays;
#[path = "infer_callable.rs"]
pub(crate) mod callable;
#[path = "infer_enums.rs"]
mod enums;
#[path = "infer_scalar.rs"]
mod scalar_inference;
#[path = "infer_templates.rs"]
pub(crate) mod template_calls;

use std::sync::Arc;

use rustc_hash::FxHashMap;
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::{self, FunctionLike, PhpAstNode, Type};
use rustphp_syntax::php::query::doc_comment;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

use super::db::{Callee, MemberKind, PhpDb};
use super::model::{declared_type, ClassInfo};
use super::names::{NameContext, NameRole};
use super::phpdoc;
use super::types::PhpType;

#[path = "infer_flow.rs"]
mod flow;
use flow::{Edge, Outcome};

#[path = "infer_symbols.rs"]
mod symbols;
pub use symbols::SymbolEffects;

/// Variable (and `$var->prop` path) types.
pub type Env = FxHashMap<String, PhpType>;

/// What the walk of one body found.
#[derive(Clone, Debug, Default)]
pub struct BodyTypes {
    /// The type of each evaluated expression node, by range and kind.
    pub exprs: FxHashMap<(TextRange, u16), PhpType>,
    /// The types of `return` statements.
    pub returns: Vec<PhpType>,
    /// The environment at the end of each statement (for completion of
    /// variables): statement range → variables in scope after it.
    pub scopes: Vec<(TextRange, Env)>,
    /// Indirect local reads/writes from resolved native compact()/extract().
    pub symbol_calls: FxHashMap<TextRange, SymbolEffects>,
}

impl BodyTypes {
    pub fn type_of(&self, node: &PhpSyntaxNode) -> Option<&PhpType> {
        self.exprs.get(&(node.text_range(), node.kind().raw()))
    }
}

/// Walks one body.
pub struct Analyzer<'a> {
    db: &'a PhpDb,
    names: NameContext,
    class: Option<Arc<ClassInfo>>,
    pub out: BodyTypes,
    depth: u32,
    /// Infer the return types of untyped functions/methods called (bounded).
    pub infer_calls: u32,
    symbol_aliases: bool,
    abrupt: Vec<Edge>,
    flow_steps: usize,
    unwind_depth: usize,
    flow_scopes: FxHashMap<TextRange, usize>,
}

const SUPERGLOBALS: &[&str] = &[
    "GLOBALS", "_SERVER", "_GET", "_POST", "_FILES", "_COOKIE", "_SESSION", "_REQUEST", "_ENV",
];

fn kind(n: &PhpSyntaxNode) -> Option<N> {
    n.kind().node()
}

fn first_token(n: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    ast::significant_tokens(n).next()
}

fn tok(n: &PhpSyntaxNode, k: T) -> bool {
    ast::significant_tokens(n).any(|t| t.kind() == k)
}

fn exprs(n: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    n.children()
        .filter(|c| ast::Expr::can_cast(c.kind()))
        .collect()
}

/// The name of a `$var` node (without `$`).
fn var_name(n: &PhpSyntaxNode) -> Option<String> {
    if kind(n) != Some(N::Variable) {
        return None;
    }
    let t = first_token(n)?;
    Some(t.text().trim_start_matches('$').to_string())
}

/// The env key of a narrowable place: `x` for `$x`, `x->p` for `$x->p`.
fn place_key(n: &PhpSyntaxNode) -> Option<String> {
    match kind(n)? {
        N::Variable => var_name(n),
        N::ParenExpr => place_key(&exprs(n).into_iter().next()?),
        N::PropertyFetch | N::NullsafePropertyFetch => {
            let mut c = n.children();
            let obj = var_name(&c.next()?)?;
            let member = c.next()?;
            (kind(&member) == Some(N::Identifier))
                .then(|| format!("{obj}->{}", member.text().to_string().trim()))
        }
        _ => None,
    }
}

/// Merges branch environments (`None`: the branch does not continue).
pub fn merge(envs: impl IntoIterator<Item = Option<Env>>) -> Option<Env> {
    let envs: Vec<Env> = envs.into_iter().flatten().collect();
    if envs.is_empty() {
        return None;
    }
    if envs.len() == 1 {
        return envs.into_iter().next();
    }
    let mut out = Env::default();
    let keys: std::collections::BTreeSet<&String> = envs.iter().flat_map(|e| e.keys()).collect();
    for k in keys {
        let types: Vec<PhpType> = envs.iter().filter_map(|e| e.get(k).cloned()).collect();
        // A variable missing in a branch may be undefined there: keep the
        // types it has where it is defined.
        out.insert(k.clone(), PhpType::union(types));
    }
    Some(out)
}

impl<'a> Analyzer<'a> {
    pub fn new(db: &'a PhpDb, names: NameContext, class: Option<Arc<ClassInfo>>) -> Self {
        Analyzer {
            db,
            names,
            class,
            out: BodyTypes::default(),
            depth: 0,
            infer_calls: 2,
            symbol_aliases: false,
            abrupt: Vec::new(),
            flow_steps: 0,
            unwind_depth: 0,
            flow_scopes: FxHashMap::default(),
        }
    }

    // ----- entry points -------------------------------------------------------------

    /// Walks a function-like body: parameters, then the statements (arrow
    /// functions: the expression). Returns the inferred return type.
    pub fn function(&mut self, func: &FunctionLike, env: Env) -> PhpType {
        self.function_with_context(func, env, None)
    }
    fn function_with_context(
        &mut self,
        func: &FunctionLike,
        mut env: Env,
        expected: Option<&super::types::CallableSignature>,
    ) -> PhpType {
        self.bind_params(func, &mut env);
        if let Some(expected) = expected {
            for (index, param) in func.params().enumerate() {
                if let (Some(name), Some(wanted)) = (param.name(), expected.params.get(index)) {
                    if env.get(&name).is_some_and(PhpType::is_mixed) && param.ty().is_none() {
                        let ty = if param.is_variadic() {
                            PhpType::array(PhpType::Int, wanted.ty.clone())
                        } else {
                            wanted.ty.clone()
                        };
                        if let Some(variable) = param.variable() {
                            if let Some(parent) = variable.parent() {
                                self.record_type(
                                    (variable.text_range(), parent.kind().raw()),
                                    ty.clone(),
                                );
                            }
                        }
                        env.insert(name, ty);
                    }
                }
            }
        }
        match func {
            FunctionLike::ArrowFunction(f) => {
                if let Some(body) = f.body() {
                    let t = self.expr(body.syntax(), &mut env);
                    self.out.returns.push(t);
                }
            }
            _ => {
                if let Some(body) = func.body() {
                    // The parameters are in scope from the body's start.
                    let start = body.syntax().text_range().start() + TextSize::new(1);
                    self.out.scopes.push((TextRange::empty(start), env.clone()));
                    let before = self.out.returns.len();
                    let normal = self.statements(body.syntax(), Some(env));
                    if normal.is_some() {
                        if self.out.returns.len() == before {
                            self.out.returns.push(PhpType::Void);
                        } else if matches!(func, FunctionLike::Closure(_)) {
                            self.out.returns.push(PhpType::Null);
                        }
                    }
                }
            }
        }
        PhpType::union(self.out.returns.iter().cloned())
    }

    /// Walks the statements of a list node (a file, a block).
    pub fn statements(&mut self, list: &PhpSyntaxNode, env: Option<Env>) -> Option<Env> {
        let saved = std::mem::take(&mut self.abrupt);
        let result = self.flow_statements(list, env, None);
        let edges = std::mem::replace(&mut self.abrupt, saved);
        let unresolved = edges.iter().any(|edge| {
            matches!(
                edge.outcome,
                Outcome::Goto(_) | Outcome::Break(_) | Outcome::Continue(_)
            )
        });
        for edge in edges {
            if let Outcome::Return(ty) = edge.outcome {
                self.out.returns.push(ty);
            }
        }
        if unresolved {
            self.widen_region(list.text_range());
            self.out.returns.push(PhpType::Mixed);
        }
        result
    }

    fn bind_params(&mut self, func: &FunctionLike, env: &mut Env) {
        let names = self.function_names(func.syntax());
        let doc = doc_comment(func.syntax()).map(|d| phpdoc::parse(d.text(), &names));
        let bounds: Vec<_> = doc
            .as_ref()
            .map(|d| {
                d.template_declarations
                    .iter()
                    .map(|declaration| phpdoc::TemplateDeclaration {
                        name: declaration.name.clone(),
                        variance: declaration.variance,
                        bound: declaration.bound.clone(),
                        default: None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let body_bindings = phpdoc::complete_template_bindings(&bounds, &[], |_, _| true);
        for p in func.params() {
            let Some(name) = p.name() else { continue };
            let declared = p.ty().map(|t| declared_type(&t, &names));
            let doc_ty = doc.as_ref().and_then(|d| {
                d.params
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, t)| t.clone())
            });
            let mut ty = match (declared, doc_ty) {
                (_, Some(d)) if d.is_known() => d,
                (Some(d), _) => d,
                _ => PhpType::Mixed,
            };
            ty = ty.substitute(Some(&PhpType::SelfType), &body_bindings);
            ty = super::meta::refine_shapes(
                ty,
                super::meta::shape_metadata_on_node(p.syntax(), &names),
            );
            if p.default()
                .is_some_and(|d| super::model::literal_type(&d) == PhpType::Null)
                && ty.is_known()
            {
                ty = PhpType::nullable(ty);
            }
            if p.is_variadic() {
                ty = PhpType::array(PhpType::Int, ty);
            }
            let ty = self.resolve_relative(&ty);
            let context = super::types::DependentContext {
                receiver: self.class.as_ref().map(|class| class.self_type()),
                lexical_class: self.class.as_ref().map(|class| class.fqn.clone()),
                preserve_unbound: true,
                ..Default::default()
            };
            let ty = self.db.evaluate_dependent_type(&ty, &context);
            if let Some(v) = p.variable() {
                if let Some(parent) = v.parent() {
                    self.record_type((v.text_range(), parent.kind().raw()), ty.clone());
                }
            }
            env.insert(name, ty);
        }
        if let Some(class) = &self.class {
            let is_static = match func {
                FunctionLike::MethodDecl(m) => {
                    m.modifiers().is_some_and(|l| l.has(ast::Modifier::Static))
                }
                FunctionLike::Closure(c) => c.is_static(),
                FunctionLike::ArrowFunction(a) => a.is_static(),
                _ => false,
            };
            if !is_static {
                env.insert("this".into(), class.self_type());
            }
        }
    }

    /// The name context of a function (its templates included).
    fn function_names(&self, node: &PhpSyntaxNode) -> NameContext {
        let mut names = self.names.clone();
        if let Some(doc) = doc_comment(node) {
            names.templates.extend(phpdoc::template_names(doc.text()));
        }
        names
    }

    /// `self`/`static` → the current class; `parent` → its parent.
    fn resolve_relative(&self, ty: &PhpType) -> PhpType {
        let class_ty = self.class.as_ref().map(|c| c.self_type());
        let resolved = ty.substitute(class_ty.as_ref(), &[]);
        match (&resolved, &self.class) {
            (PhpType::Parent, Some(c)) => {
                c.parent.as_deref().map_or(PhpType::Object, PhpType::named)
            }
            _ => resolved,
        }
    }

    // ----- statements ------------------------------------------------------------------

    fn body(&mut self, node: &PhpSyntaxNode, env: Env) -> Option<Env> {
        match kind(node) {
            Some(N::Block | N::AltBlock) => self.flow_statements(node, Some(env), None),
            _ => self.stmt(node, env),
        }
    }

    /// The statement-like body child of a control statement (the last one).
    fn body_child(n: &PhpSyntaxNode) -> Option<PhpSyntaxNode> {
        n.children()
            .filter(|c| ast::Stmt::can_cast(c.kind()) || kind(c) == Some(N::AltBlock))
            .last()
    }

    fn stmt(&mut self, node: &PhpSyntaxNode, env: Env) -> Option<Env> {
        self.depth += 1;
        self.flow_steps += 1;
        if self.flow_steps > flow::MAX_STEPS {
            self.depth -= 1;
            self.widen_region(node.text_range());
            self.abrupt.push(Edge {
                outcome: Outcome::Return(PhpType::Mixed),
                env: env.clone(),
            });
            return None;
        }
        if self.depth > 400 {
            self.depth -= 1;
            self.abrupt.push(Edge {
                outcome: Outcome::Return(PhpType::Mixed),
                env,
            });
            return None;
        }
        let range = node.text_range();
        let result = self.stmt_inner(node, env);
        let result = result.map(|mut env| {
            self.apply_doc_vars(node, &mut env);
            if self.symbol_aliases {
                for (name, ty) in env.iter_mut() {
                    if name != "this" {
                        *ty = PhpType::Mixed;
                    }
                }
            }
            env
        });
        if let Some(env) = &result {
            if let Some(index) = self.flow_scopes.get(&range).copied() {
                let prior = &mut self.out.scopes[index].1;
                *prior = flow::join(prior.clone(), env.clone());
            } else {
                self.flow_scopes.insert(range, self.out.scopes.len());
                self.out.scopes.push((range, env.clone()));
            }
        }
        self.depth -= 1;
        result
    }

    /// `/** @var T $x */` before a statement types `$x` (or, without a name,
    /// the statement's assignment target).
    fn apply_doc_vars(&mut self, node: &PhpSyntaxNode, env: &mut Env) {
        if !matches!(
            kind(node),
            Some(N::ExprStmt | N::ForeachStmt | N::GlobalStmt | N::StaticVarStmt | N::ReturnStmt)
        ) {
            return;
        }
        let Some(doc) = doc_comment(node) else { return };
        if !doc.text().contains("@var") && !doc.text().contains("-var") {
            return;
        }
        let block = phpdoc::parse(doc.text(), &self.names);
        for (name, ty) in block.vars {
            let ty = self.resolve_relative(&ty);
            let name = name.or_else(|| {
                node.descendants()
                    .find(|d| kind(d) == Some(N::AssignExpr))
                    .and_then(|a| a.first_child())
                    .and_then(|t| var_name(&t))
            });
            if let Some(name) = name {
                env.insert(name, ty);
            }
        }
    }

    fn stmt_inner(&mut self, node: &PhpSyntaxNode, mut env: Env) -> Option<Env> {
        match kind(node)? {
            N::ExprStmt => {
                let e = exprs(node).into_iter().next()?;
                // `assert($x instanceof Foo)`.
                if kind(&e) == Some(N::FuncCall)
                    && call_name(&e).is_some_and(|n| n.eq_ignore_ascii_case("assert"))
                {
                    let t = self.expr(&e, &mut env);
                    let _ = t;
                    if let Some(cond) = call_args(&e).into_iter().next() {
                        let (truthy, _) = self.narrow(&cond, env);
                        return Some(truthy);
                    }
                    return Some(Env::default());
                }
                let t = self.expr(&e, &mut env);
                if t == PhpType::Never {
                    self.abrupt.push(Edge {
                        outcome: self.expression_outcome(Some(&e)),
                        env,
                    });
                    None
                } else {
                    Some(env)
                }
            }
            N::EchoStmt => {
                for e in exprs(node) {
                    if !self.eval_flow(&e, &mut env) {
                        return None;
                    }
                }
                Some(env)
            }
            N::ReturnStmt => {
                let t = match exprs(node).into_iter().next() {
                    Some(e) => self.expr(&e, &mut env),
                    None => PhpType::Void,
                };
                let outcome = if t == PhpType::Never {
                    self.expression_outcome(exprs(node).first())
                } else {
                    Outcome::Return(t)
                };
                self.abrupt.push(Edge { outcome, env });
                None
            }
            N::Block | N::AltBlock => self.flow_statements(node, Some(env), None),
            N::IfStmt => self.if_stmt(node, env),
            N::WhileStmt | N::DoWhileStmt | N::ForStmt | N::ForeachStmt => {
                self.loop_flow(node, env)
            }
            N::SwitchStmt => self.switch_flow(node, env),
            N::TryStmt => self.try_flow(node, env),
            N::BreakStmt | N::ContinueStmt => {
                let level = exprs(node).first().map_or(1, |node| {
                    node.text()
                        .to_string()
                        .trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .unwrap_or(u32::MAX)
                });
                self.abrupt.push(Edge {
                    outcome: if kind(node) == Some(N::BreakStmt) {
                        Outcome::Break(level)
                    } else {
                        Outcome::Continue(level)
                    },
                    env,
                });
                None
            }
            N::GotoStmt => {
                let label = node
                    .children()
                    .find_map(ast::Identifier::cast)
                    .map(|n| n.name())
                    .unwrap_or_default();
                self.abrupt.push(Edge {
                    outcome: Outcome::Goto(label),
                    env,
                });
                None
            }
            N::GlobalStmt => {
                for e in exprs(node) {
                    if let Some(name) = var_name(&e) {
                        env.insert(name, PhpType::Mixed);
                    }
                }
                Some(env)
            }
            N::StaticVarStmt => {
                for v in node.children().filter(|c| kind(c) == Some(N::StaticVar)) {
                    let ty = exprs(&v)
                        .into_iter()
                        .next()
                        .map_or(PhpType::Mixed, |d| self.expr(&d, &mut env));
                    if let Some(t) = ast::significant_tokens(&v).find(|t| t.kind() == T::Variable) {
                        // A static keeps values across calls: its type is
                        // only a hint.
                        let ty = if ty == PhpType::Null {
                            PhpType::Mixed
                        } else {
                            ty
                        };
                        env.insert(t.text().trim_start_matches('$').to_string(), ty);
                    }
                }
                Some(env)
            }
            N::UnsetStmt => {
                if let Some(args) = node.children().find(|c| kind(c) == Some(N::ArgList)) {
                    for a in args.children() {
                        if let Some(e) = exprs(&a).into_iter().next() {
                            if self.unset_array(&e, &mut env) {
                                continue;
                            }
                            if let Some(key) = place_key(&e) {
                                env.remove(&key);
                            } else {
                                self.expr(&e, &mut env);
                            }
                        }
                    }
                }
                Some(env)
            }
            N::DeclareStmt => match Self::body_child(node) {
                Some(b) if kind(&b) != Some(N::EmptyStmt) => self.body(&b, env),
                _ => Some(env),
            },
            N::NamespaceDecl => match node.children().find(|c| kind(c) == Some(N::Block)) {
                Some(b) => self.flow_statements(&b, Some(env), None),
                None => Some(env),
            },
            N::HaltCompilerStmt => {
                self.abrupt.push(Edge {
                    outcome: Outcome::Exit,
                    env,
                });
                None
            }
            // Nested declarations are analysed on their own.
            _ => Some(env),
        }
    }

    fn if_stmt(&mut self, node: &PhpSyntaxNode, mut env: Env) -> Option<Env> {
        let cond = exprs(node).into_iter().next()?;
        if !self.eval_flow(&cond, &mut env) {
            return None;
        }
        let (t_env, f_env) = self.narrow(&cond, env);
        let then = node
            .children()
            .find(|c| ast::Stmt::can_cast(c.kind()) || kind(c) == Some(N::AltBlock));
        let mut outs = vec![then
            .as_ref()
            .map_or(Some(t_env.clone()), |b| self.body(b, t_env))];
        let mut cur = f_env;
        for clause in node.children().filter(|c| kind(c) == Some(N::ElseIfClause)) {
            let Some(c) = exprs(&clause).into_iter().next() else {
                continue;
            };
            if !self.eval_flow(&c, &mut cur) {
                return merge(outs);
            }
            let (t, f) = self.narrow(&c, cur);
            let b = Self::body_child(&clause);
            outs.push(b.as_ref().map_or(Some(t.clone()), |b| self.body(b, t)));
            cur = f;
        }
        match node.children().find(|c| kind(c) == Some(N::ElseClause)) {
            Some(clause) => {
                let b = Self::body_child(&clause);
                outs.push(b.as_ref().map_or(Some(cur.clone()), |b| self.body(b, cur)));
            }
            None => outs.push(Some(cur)),
        }
        merge(outs)
    }

    // ----- narrowing ---------------------------------------------------------------------

    /// The environments in which `cond` is true and false.
    pub fn narrow(&mut self, cond: &PhpSyntaxNode, env: Env) -> (Env, Env) {
        self.depth += 1;
        let r = if self.depth > 300 {
            (env.clone(), env)
        } else {
            self.narrow_inner(cond, env)
        };
        self.depth -= 1;
        r
    }

    fn narrow_inner(&mut self, cond: &PhpSyntaxNode, env: Env) -> (Env, Env) {
        let parts = exprs(cond);
        if let Some(narrowed) = self.array_narrow(cond, &env) {
            return narrowed;
        }
        match kind(cond) {
            Some(N::ParenExpr) => match parts.first() {
                Some(inner) => self.narrow(inner, env),
                None => (env.clone(), env),
            },
            Some(N::PrefixExpr) if first_token(cond).is_some_and(|t| t.kind() == T::Bang) => {
                match parts.first() {
                    Some(inner) => {
                        let (t, f) = self.narrow(inner, env);
                        (f, t)
                    }
                    None => (env.clone(), env),
                }
            }
            Some(N::BinaryExpr) => {
                let op = first_token(cond).and_then(|t| t.kind().token());
                let (Some(a), Some(b)) = (parts.first(), parts.get(1)) else {
                    return (env.clone(), env);
                };
                if let Some(operator) = op {
                    if let Some(narrowed) = self.enum_narrow(a, b, operator, &env) {
                        return narrowed;
                    }
                    if let Some(narrowed) = self.scalar_comparison(a, b, operator, &env) {
                        return narrowed;
                    }
                }
                match op {
                    Some(T::BooleanAnd | T::LogicalAnd) => {
                        let (t1, f1) = self.narrow(a, env);
                        let mut t1 = t1;
                        self.expr(b, &mut t1);
                        let (t2, f2) = self.narrow(b, t1);
                        (t2, merge([Some(f1), Some(f2)]).unwrap_or_default())
                    }
                    Some(T::BooleanOr | T::LogicalOr) => {
                        let (t1, f1) = self.narrow(a, env);
                        let mut f1 = f1;
                        self.expr(b, &mut f1);
                        let (t2, f2) = self.narrow(b, f1);
                        (merge([Some(t1), Some(t2)]).unwrap_or_default(), f2)
                    }
                    Some(
                        op @ (T::IsIdentical | T::IsNotIdentical | T::IsEqual | T::IsNotEqual),
                    ) => {
                        let negate = matches!(op, T::IsNotIdentical | T::IsNotEqual);
                        let strict = matches!(op, T::IsIdentical | T::IsNotIdentical);
                        let (place, other) = if place_key(a).is_some() {
                            (a, b)
                        } else {
                            (b, a)
                        };
                        let Some(key) = place_key(place) else {
                            return (env.clone(), env);
                        };
                        let literal = const_literal(other);
                        type Narrowing = fn(&PhpType) -> PhpType;
                        let (yes, no): (Narrowing, Narrowing) = match literal.as_deref() {
                            Some("null") => (
                                |t: &PhpType| {
                                    PhpType::union(
                                        t.members()
                                            .into_iter()
                                            .filter(|m| matches!(m, PhpType::Null | PhpType::Mixed))
                                            .cloned(),
                                    )
                                    .or_if_never(PhpType::Null)
                                },
                                |t: &PhpType| t.without_null(),
                            ),
                            Some("false") if strict => (
                                |_t: &PhpType| PhpType::False,
                                |t: &PhpType| t.without(|m| matches!(m, PhpType::False)),
                            ),
                            Some("true") if strict => (
                                |_t: &PhpType| PhpType::True,
                                |t: &PhpType| t.without(|m| matches!(m, PhpType::True)),
                            ),
                            _ => return (env.clone(), env),
                        };
                        let current = self.place_type(place, &key, &env);
                        let mut t_env = env.clone();
                        let mut f_env = env;
                        t_env.insert(key.clone(), yes(&current));
                        f_env.insert(key, no(&current));
                        if negate {
                            (f_env, t_env)
                        } else {
                            (t_env, f_env)
                        }
                    }
                    _ => (env.clone(), env),
                }
            }
            Some(N::InstanceofExpr) => {
                let mut c = cond.children();
                let (Some(subject), Some(class)) = (c.next(), c.next()) else {
                    return (env.clone(), env);
                };
                let Some(key) = place_key(&subject) else {
                    return (env.clone(), env);
                };
                let target = match kind(&class) {
                    Some(N::Name) => self.class_name_type(&class),
                    _ => return (env.clone(), env),
                };
                let current = self.place_type(&subject, &key, &env);
                let mut t_env = env.clone();
                let mut f_env = env;
                // Keep union members that already are (subclasses of) the class.
                let target_name = target
                    .class_names()
                    .first()
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let kept: Vec<PhpType> = current
                    .members()
                    .into_iter()
                    .filter(|m| match m {
                        PhpType::Named { fqn, .. } | PhpType::EnumCase { fqn, .. } => {
                            self.db.is_subclass(fqn, &target_name)
                        }
                        PhpType::CallableSignature(signature) => {
                            signature.is_closure && target_name.eq_ignore_ascii_case("Closure")
                        }
                        _ => false,
                    })
                    .cloned()
                    .collect();
                t_env.insert(
                    key.clone(),
                    if kept.is_empty() {
                        target.clone()
                    } else {
                        PhpType::union(kept)
                    },
                );
                if current.is_known() {
                    f_env.insert(
                        key,
                        current.without(|m| matches!(m, PhpType::Named { fqn, .. } | PhpType::EnumCase{fqn,..} if self.db.is_subclass(fqn, &target_name)) || m.callable_signature().is_some_and(|s|s.is_closure&&target_name.eq_ignore_ascii_case("Closure"))),
                    );
                }
                (t_env, f_env)
            }
            Some(N::IssetExpr) => {
                let mut t_env = env.clone();
                if let Some(args) = cond.children().find(|c| kind(c) == Some(N::ArgList)) {
                    for a in args.children() {
                        if let Some(e) = exprs(&a).into_iter().next() {
                            if let Some(key) = place_key(&e) {
                                let current = self.place_type(&e, &key, &env);
                                t_env.insert(key, current.without_null());
                            }
                        }
                    }
                }
                (t_env, env)
            }
            Some(N::EmptyExpr) => {
                let mut t_env = env.clone();
                let mut f_env = env.clone();
                if let Some(e) = cond
                    .children()
                    .find(|c| kind(c) == Some(N::ArgList))
                    .and_then(|l| l.children().next())
                    .and_then(|a| exprs(&a).into_iter().next())
                {
                    if let Some(key) = place_key(&e) {
                        let current = self.place_type(&e, &key, &env);
                        t_env.insert(key.clone(), current.falsey());
                        f_env.insert(key, current.truthy());
                    }
                }
                (t_env, f_env)
            }
            Some(N::FuncCall) => {
                let Some(name) = call_name(cond) else {
                    return (env.clone(), env);
                };
                let args = call_args(cond);
                let Some(subject) = args.first() else {
                    return (env.clone(), env);
                };
                let Some(key) = place_key(subject) else {
                    return (env.clone(), env);
                };
                let lower = name.trim_start_matches('\\').to_ascii_lowercase();
                let matcher: fn(&PhpType) -> bool = match lower.as_str() {
                    "is_null" => |t| matches!(t, PhpType::Null),
                    "is_string" => |t| matches!(t.base_type(), PhpType::String),
                    "is_int" | "is_integer" | "is_long" => |t| t.integer_bounds().is_some(),
                    "is_float" | "is_double" => |t| matches!(t.base_type(), PhpType::Float),
                    "is_bool" => |t| matches!(t, PhpType::Bool | PhpType::True | PhpType::False),
                    "is_array" => |t| t.collection_view().is_some(),
                    "is_object" => |t| {
                        matches!(
                            t,
                            PhpType::Named { .. }
                                | PhpType::EnumCase { .. }
                                | PhpType::Object
                                | PhpType::ObjectShape(_)
                                | PhpType::Intersection(_)
                        ) || t.callable_signature().is_some_and(|s| s.is_closure)
                    },
                    "is_numeric" => |t| matches!(t.base_type(), PhpType::Int | PhpType::Float),
                    "is_callable" => {
                        |t| matches!(t, PhpType::Callable | PhpType::CallableSignature(_))
                    }
                    "is_iterable" => {
                        |t| matches!(t, PhpType::Array { .. } | PhpType::Iterable { .. })
                    }
                    "is_resource" => |t| matches!(t, PhpType::Resource),
                    _ => return (env.clone(), env),
                };
                let fallback = match lower.as_str() {
                    "is_null" => PhpType::Null,
                    "is_string" => PhpType::String,
                    "is_int" | "is_integer" | "is_long" => PhpType::Int,
                    "is_float" | "is_double" => PhpType::Float,
                    "is_bool" => PhpType::Bool,
                    "is_array" => PhpType::mixed_array(),
                    "is_object" => PhpType::Object,
                    "is_numeric" => PhpType::union([PhpType::Int, PhpType::Float, PhpType::String]),
                    "is_callable" => PhpType::Callable,
                    "is_iterable" => PhpType::Iterable {
                        key: Box::new(PhpType::Mixed),
                        value: Box::new(PhpType::Mixed),
                    },
                    _ => PhpType::Resource,
                };
                let current = self.place_type(subject, &key, &env);
                let kept: Vec<PhpType> = current
                    .members()
                    .into_iter()
                    .filter(|m| matcher(m))
                    .cloned()
                    .collect();
                let mut t_env = env.clone();
                let mut f_env = env;
                t_env.insert(
                    key.clone(),
                    if kept.is_empty() {
                        fallback
                    } else {
                        PhpType::union(kept)
                    },
                );
                if current.is_known() {
                    f_env.insert(key, current.without(matcher));
                }
                (t_env, f_env)
            }
            Some(N::AssignExpr) => {
                // `if ($x = f())`: the target is truthy in the true branch.
                let target = cond.first_child();
                match target.as_ref().and_then(place_key) {
                    Some(key) => {
                        let current = env.get(&key).cloned().unwrap_or(PhpType::Mixed);
                        let mut t_env = env.clone();
                        t_env.insert(key, current.truthy());
                        (t_env, env)
                    }
                    None => (env.clone(), env),
                }
            }
            _ => match place_key(cond) {
                // Truthiness of `$x` / `$x->p`.
                Some(key) => {
                    let current = self.place_type(cond, &key, &env);
                    let mut t_env = env.clone();
                    t_env.insert(key.clone(), current.truthy());
                    let mut f_env = env;
                    f_env.insert(key, current.falsey());
                    (t_env, f_env)
                }
                None => (env.clone(), env),
            },
        }
    }

    /// The current type of a narrowable place.
    fn place_type(&mut self, node: &PhpSyntaxNode, key: &str, env: &Env) -> PhpType {
        if let Some(t) = env.get(key) {
            return t.clone();
        }
        let mut scratch = env.clone();
        self.expr(node, &mut scratch)
    }

    // ----- expressions --------------------------------------------------------------------

    /// The type of an expression (recorded for queries).
    pub fn expr(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        self.depth += 1;
        let ty = if self.depth > 400 {
            PhpType::Mixed
        } else {
            self.expr_inner(node, env)
        };
        self.depth -= 1;
        if self.unwind_depth > 0 && flow::may_throw(node) {
            self.abrupt.push(Edge {
                outcome: Outcome::Throw(PhpType::Mixed),
                env: env.clone(),
            });
        }
        let ty = if ty.contains_dependent() {
            self.db.evaluate_dependent_type(
                &ty,
                &super::types::DependentContext {
                    receiver: self.class.as_ref().map(|class| class.self_type()),
                    lexical_class: self.class.as_ref().map(|class| class.fqn.clone()),
                    preserve_unbound: true,
                    ..Default::default()
                },
            )
        } else {
            ty
        };
        if let Some(name) = var_name(node) {
            if env.get(&name).is_some_and(PhpType::contains_dependent) {
                env.insert(name, ty.clone());
            }
        }
        self.record_type((node.text_range(), node.kind().raw()), ty.clone());
        ty
    }

    fn expr_inner(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let Some(k) = kind(node) else {
            return PhpType::Mixed;
        };
        let parts = exprs(node);
        if node
            .children()
            .find_map(ast::ArgList::cast)
            .is_some_and(|list| list.is_first_class_callable())
        {
            return self.first_class_callable(node, env);
        }
        match k {
            N::Variable => {
                let Some(name) = var_name(node) else {
                    return PhpType::Mixed;
                };
                if self.symbol_aliases && name != "this" {
                    return PhpType::Mixed;
                }
                if let Some(t) = env.get(&name) {
                    return t.clone();
                }
                if name == "this" {
                    return self
                        .class
                        .as_ref()
                        .map_or(PhpType::Object, |c| c.self_type());
                }
                if SUPERGLOBALS.contains(&name.as_str()) {
                    return PhpType::array(PhpType::String, PhpType::Mixed);
                }
                PhpType::Mixed
            }
            N::VariableVariable => {
                for p in &parts {
                    self.expr(p, env);
                }
                PhpType::Mixed
            }
            N::ParenExpr => parts.first().map_or(PhpType::Mixed, |p| self.expr(p, env)),
            N::Literal => match ast::Literal::cast(node.clone()).and_then(|l| l.kind()) {
                Some(ast::LiteralKind::Int) => {
                    super::types::parse_integer(&node.text().to_string()).map_or_else(
                        || PhpType::union([PhpType::Int, PhpType::Float]),
                        PhpType::IntLiteral,
                    )
                }
                Some(ast::LiteralKind::Float) => {
                    super::types::parse_float(&node.text().to_string())
                        .map_or(PhpType::Float, PhpType::FloatLiteral)
                }
                Some(ast::LiteralKind::String) => {
                    super::types::decode_string(&node.text().to_string())
                        .map_or(PhpType::String, PhpType::string_literal)
                }
                Some(ast::LiteralKind::MagicConstant) => {
                    if first_token(node).is_some_and(|t| t.kind() == T::Line) {
                        PhpType::Int
                    } else {
                        PhpType::String
                    }
                }
                None => PhpType::Mixed,
            },
            N::InterpolatedString | N::Heredoc => {
                for i in node
                    .children()
                    .filter(|c| kind(c) == Some(N::StringInterpolation))
                {
                    for e in exprs(&i) {
                        self.expr(&e, env);
                    }
                }
                PhpType::String
            }
            N::ShellExec => PhpType::union([PhpType::String, PhpType::Null, PhpType::False]),
            N::ConstFetch => {
                let Some(name) = node.children().find(|c| kind(c) == Some(N::Name)) else {
                    return PhpType::Mixed;
                };
                let text = name_text(&name);
                match text.trim_start_matches('\\').to_ascii_lowercase().as_str() {
                    "true" => PhpType::True,
                    "false" => PhpType::False,
                    "null" => PhpType::Null,
                    _ => {
                        let candidates = self
                            .names
                            .resolve_function_or_constant(&text, NameRole::Constant);
                        self.db
                            .first_constant(&candidates)
                            .map_or(PhpType::Mixed, |c| {
                                let resolved = self.db.evaluate_constant_value(&c.location, None);
                                if resolved.is_mixed() {
                                    c.ty
                                } else {
                                    resolved
                                }
                            })
                    }
                }
            }
            N::ArrayExpr => self.array(node, env),
            N::ListExpr => PhpType::Mixed,
            N::ArrayDimFetch => {
                let base = parts.first().map_or(PhpType::Mixed, |b| self.expr(b, env));
                let key = parts.get(1).map(|d| {
                    let ty = self.expr(d, env);
                    super::types::array_key(&ty).or_else(|| string_literal_value(d))
                });
                match &base {
                    PhpType::Named { .. } => self
                        .method_type(&base, "offsetGet")
                        .unwrap_or(PhpType::Mixed),
                    _ => base.element(key.flatten().as_deref()),
                }
            }
            N::PropertyFetch | N::NullsafePropertyFetch => {
                let mut c = node.children();
                let Some(obj) = c.next() else {
                    return PhpType::Mixed;
                };
                let obj_ty = self.expr(&obj, env);
                let member = c.next();
                if let Some(key) = place_key(node) {
                    if let Some(t) = env.get(&key) {
                        return t.clone();
                    }
                }
                let ty = match member.as_ref().filter(|m| kind(m) == Some(N::Identifier)) {
                    Some(m) => {
                        let name = m.text().to_string();
                        let name = name.trim();
                        self.db
                            .member(&obj_ty.without_null(), MemberKind::Property, name)
                            .map_or(PhpType::Mixed, |m| {
                                super::meta::refine_shapes(
                                    self.db
                                        .evaluate_dependent_type(
                                            &m.ty,
                                            &self.db.dependent_context(
                                                Some(&m.location),
                                                Some(&obj_ty),
                                            ),
                                        )
                                        .erase_templates(),
                                    super::meta::shape_metadata_at(self.db, &m.location, None),
                                )
                            })
                    }
                    None => {
                        if let Some(m) = &member {
                            self.expr(m, env);
                        }
                        PhpType::Mixed
                    }
                };
                if k == N::NullsafePropertyFetch && obj_ty.is_nullable() && ty.is_known() {
                    PhpType::nullable(ty)
                } else {
                    ty
                }
            }
            N::StaticPropertyFetch => {
                let mut c = node.children();
                let Some(class) = c.next() else {
                    return PhpType::Mixed;
                };
                let class_ty = self.class_part(&class, env);
                let Some(name) = c.next().and_then(|v| var_name(&v)) else {
                    return PhpType::Mixed;
                };
                self.db
                    .member(&class_ty, MemberKind::Property, &name)
                    .map_or(PhpType::Mixed, |m| {
                        super::meta::refine_shapes(
                            self.db
                                .evaluate_dependent_type(
                                    &m.ty,
                                    &self
                                        .db
                                        .dependent_context(Some(&m.location), Some(&class_ty)),
                                )
                                .erase_templates(),
                            super::meta::shape_metadata_at(self.db, &m.location, None),
                        )
                    })
            }
            N::ClassConstFetch => {
                let mut c = node.children();
                let Some(class) = c.next() else {
                    return PhpType::Mixed;
                };
                let class_ty = self.class_part(&class, env);
                let Some(member) = c.next() else {
                    return PhpType::Mixed;
                };
                if kind(&member) != Some(N::Identifier) {
                    self.expr(&member, env);
                    return PhpType::Mixed;
                }
                let name = member.text().to_string();
                let name = name.trim();
                if name.eq_ignore_ascii_case("class") {
                    return PhpType::ClassString(class_ty.is_known().then(|| Box::new(class_ty)));
                }
                self.db
                    .member(&class_ty, MemberKind::Constant, name)
                    .map_or(PhpType::Mixed, |m| {
                        if m.kind == MemberKind::EnumCase {
                            m.ty
                        } else {
                            let context = super::types::DependentContext {
                                receiver: Some(class_ty.clone()),
                                lexical_class: self.class.as_ref().map(|class| class.fqn.clone()),
                                ..Default::default()
                            };
                            self.db.evaluate_dependent_type(
                                &PhpType::dependent(super::types::DependentType::ClassConstant {
                                    class: class_ty.clone(),
                                    member: name.into(),
                                }),
                                &context,
                            )
                        }
                    })
            }
            N::FuncCall => self.func_call(node, env),
            N::MethodCall | N::NullsafeMethodCall => {
                let mut c = node.children();
                let Some(obj) = c.next() else {
                    return PhpType::Mixed;
                };
                let obj_ty = self.expr(&obj, env);
                let member = c.next();
                let arg_types = self.arg_types(node, env);
                let ty = match member.as_ref().filter(|m| kind(m) == Some(N::Identifier)) {
                    Some(m) => {
                        let name = m.text().to_string();
                        let receiver = obj_ty.without_null();
                        let literal = first_arg_literal(node);
                        let called =
                            super::meta::Called::Method(receiver.clone(), name.trim().into());
                        match self
                            .db
                            .extension_call_type(
                                &Callee::Method {
                                    receiver: &receiver,
                                    name: name.trim(),
                                },
                                literal.as_deref(),
                                &arg_types,
                            )
                            .or_else(|| self.meta_override(node, called, &arg_types))
                        {
                            Some(t) => t,
                            None => self.call_member(&receiver, name.trim(), &arg_types, node, env),
                        }
                    }
                    None => {
                        if let Some(m) = &member {
                            self.expr(m, env);
                        }
                        PhpType::Mixed
                    }
                };
                if k == N::NullsafeMethodCall && obj_ty.is_nullable() && ty.is_known() {
                    PhpType::nullable(ty)
                } else {
                    ty
                }
            }
            N::StaticCall => {
                let mut c = node.children();
                let Some(class) = c.next() else {
                    return PhpType::Mixed;
                };
                let class_ty = self.class_part(&class, env);
                let member = c.next();
                let arg_types = self.arg_types(node, env);
                match member.as_ref().filter(|m| kind(m) == Some(N::Identifier)) {
                    Some(m) => {
                        let name = m.text().to_string();
                        let literal = first_arg_literal(node);
                        let called =
                            super::meta::Called::Method(class_ty.clone(), name.trim().into());
                        match self
                            .db
                            .extension_call_type(
                                &Callee::Method {
                                    receiver: &class_ty,
                                    name: name.trim(),
                                },
                                literal.as_deref(),
                                &arg_types,
                            )
                            .or_else(|| self.meta_override(node, called, &arg_types))
                        {
                            Some(t) => t,
                            None => self.call_member(&class_ty, name.trim(), &arg_types, node, env),
                        }
                    }
                    None => PhpType::Mixed,
                }
            }
            N::NewExpr => {
                self.arg_types(node, env);
                if let Some(anon) = node.children().find(|c| kind(c) == Some(N::AnonymousClass)) {
                    self.arg_types(&anon, env);
                    // Its parent class is the best type to offer.
                    return anon
                        .children()
                        .find(|c| kind(c) == Some(N::ExtendsClause))
                        .and_then(|e| e.descendants().find(|d| kind(d) == Some(N::Name)))
                        .map_or(PhpType::Object, |n| {
                            PhpType::named(self.names.resolve_class_name(&name_text(&n)))
                        });
                }
                let Some(class) = node.first_child() else {
                    return PhpType::Object;
                };
                match kind(&class) {
                    Some(N::Name) => self.class_name_type(&class),
                    _ => match self.expr(&class, env) {
                        PhpType::ClassString(Some(t)) => *t,
                        PhpType::Named { fqn, args } => PhpType::Named { fqn, args },
                        _ => PhpType::Object,
                    },
                }
            }
            N::CloneExpr => parts.first().map_or(PhpType::Object, |p| self.expr(p, env)),
            N::InstanceofExpr => {
                if let Some(p) = parts.first() {
                    self.expr(p, env);
                }
                PhpType::Bool
            }
            N::TernaryExpr => {
                let Some(cond) = parts.first() else {
                    return PhpType::Mixed;
                };
                let cond_ty = self.expr(cond, env);
                let (mut t_env, mut f_env) = self.narrow(cond, env.clone());
                if parts.len() == 2 {
                    let other = self.expr(&parts[1], &mut f_env);
                    PhpType::union([cond_ty.truthy(), other])
                } else if parts.len() == 3 {
                    let a = self.expr(&parts[1], &mut t_env);
                    let b = self.expr(&parts[2], &mut f_env);
                    PhpType::union([a, b])
                } else {
                    PhpType::Mixed
                }
            }
            N::BinaryExpr => self.binary(node, &parts, env),
            N::PrefixExpr => {
                let op = first_token(node).and_then(|t| t.kind().token());
                let operand = parts.first().map_or(PhpType::Mixed, |p| self.expr(p, env));
                match op {
                    Some(T::Bang) => PhpType::Bool,
                    Some(T::Inc | T::Dec) => {
                        let updated =
                            scalar_inference::increment_type(&operand, op == Some(T::Dec));
                        if let Some(target) = parts.first() {
                            self.assign_to(target, updated.clone(), env);
                        }
                        updated
                    }
                    Some(T::Tilde) => PhpType::Int,
                    Some(T::Minus) => {
                        if operand.integer_bounds().is_some()
                            || matches!(operand, PhpType::FloatLiteral(_))
                        {
                            operand.negate_integer()
                        } else {
                            numeric(&operand)
                        }
                    }
                    Some(T::Plus) => {
                        if operand.integer_bounds().is_some() {
                            operand
                        } else {
                            numeric(&operand)
                        }
                    }
                    _ => operand,
                }
            }
            N::PostfixExpr => {
                let Some(target) = parts.first() else {
                    return PhpType::Mixed;
                };
                let operand = self.expr(target, env);
                let operator = node
                    .children_with_tokens()
                    .filter_map(|child| child.into_token())
                    .find_map(|token| match token.kind().token() {
                        Some(T::Inc) => Some(false),
                        Some(T::Dec) => Some(true),
                        _ => None,
                    });
                if let Some(decrement) = operator {
                    self.assign_to(
                        target,
                        scalar_inference::increment_type(&operand, decrement),
                        env,
                    );
                }
                operand
            }
            N::CastExpr => {
                if let Some(p) = parts.first() {
                    self.expr(p, env);
                }
                let text = first_token(node)
                    .map(|t| t.text().to_ascii_lowercase())
                    .unwrap_or_default();
                let inner: String = text.chars().filter(|c| c.is_ascii_alphabetic()).collect();
                match inner.as_str() {
                    "int" | "integer" => PhpType::Int,
                    "float" | "double" | "real" => PhpType::Float,
                    "string" | "binary" => PhpType::String,
                    "bool" | "boolean" => PhpType::Bool,
                    "array" => PhpType::mixed_array(),
                    "object" => PhpType::Object,
                    "unset" => PhpType::Null,
                    "void" => PhpType::Void,
                    _ => PhpType::Mixed,
                }
            }
            N::AssignExpr => self.assign(node, &parts, env),
            N::Closure | N::ArrowFunction => self.closure_type(node, env, None),
            N::MatchExpr => {
                if let Some(subject) = parts.first() {
                    let ty = self.expr(subject, env);
                    if let Some(ty) = self.enum_match(node, subject, &ty, env) {
                        return ty;
                    }
                }
                let mut arms = Vec::new();
                if let Some(list) = node.children().find(|c| kind(c) == Some(N::MatchArmList)) {
                    for arm in list.children() {
                        let arm_exprs = exprs(&arm);
                        let mut arm_env = env.clone();
                        for (i, e) in arm_exprs.iter().enumerate() {
                            let t = self.expr(e, &mut arm_env);
                            if i + 1 == arm_exprs.len() {
                                arms.push(t);
                            }
                        }
                    }
                }
                PhpType::union(arms)
            }
            N::ThrowExpr | N::ExitExpr => {
                for p in &parts {
                    self.expr(p, env);
                }
                self.arg_types(node, env);
                PhpType::Never
            }
            N::YieldExpr | N::YieldFromExpr | N::IncludeExpr | N::EvalExpr => {
                for p in &parts {
                    self.expr(p, env);
                }
                self.arg_types(node, env);
                PhpType::Mixed
            }
            N::PrintExpr => {
                for p in &parts {
                    self.expr(p, env);
                }
                PhpType::Int
            }
            N::IssetExpr | N::EmptyExpr => {
                self.arg_types(node, env);
                PhpType::Bool
            }
            _ => PhpType::Mixed,
        }
    }

    fn array(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let mut facts = super::types::ArrayFacts::empty();
        for item in node.children().filter(|c| kind(c) == Some(N::ArrayItem)) {
            let parts = exprs(&item);
            if tok(&item, T::DoubleArrow) && parts.len() == 2 {
                let key = self.expr(&parts[0], env);
                let value = self.expr(&parts[1], env);
                facts = facts.write(Some(&key), value);
            } else if let Some(value) = parts.first() {
                let value = self.expr(value, env);
                if tok(&item, T::Ellipsis) {
                    if let Some(other) = value.collection_view() {
                        facts = facts.spread(&other);
                    } else {
                        facts = super::types::ArrayFacts {
                            tail: None,
                            array: Box::new(PhpType::mixed_array()),
                            min_len: facts.min_len,
                            max_len: None,
                            list: super::types::ArrayListness::Unknown,
                            next_index: super::types::ArrayNextIndex::Unknown,
                        };
                    }
                } else {
                    facts = facts.write(None, value);
                }
            }
        }
        facts.into_type()
    }

    fn binary(&mut self, node: &PhpSyntaxNode, parts: &[PhpSyntaxNode], env: &mut Env) -> PhpType {
        let op = first_token(node).and_then(|t| t.kind().token());
        let (Some(a), Some(b)) = (parts.first(), parts.get(1)) else {
            return PhpType::Mixed;
        };
        let lhs = self.expr(a, env);
        // The right side of `&&`/`||` runs where the left side is true/false.
        let rhs = match op {
            Some(T::BooleanAnd | T::LogicalAnd) => {
                let (mut t, _) = self.narrow(a, env.clone());
                self.expr(b, &mut t)
            }
            Some(T::BooleanOr | T::LogicalOr) => {
                let (_, mut f) = self.narrow(a, env.clone());
                self.expr(b, &mut f)
            }
            _ => self.expr(b, env),
        };
        if let Some(operator) = op {
            if let Some(result) = enums::enum_compare(&lhs, &rhs, operator) {
                return result;
            }
            if let Some(result) = scalar_inference::float_arithmetic(&lhs, &rhs, operator) {
                return result;
            }
            if let Some(result) = scalar_inference::integer_arithmetic(&lhs, &rhs, operator) {
                return result;
            }
        }
        match op {
            Some(T::Coalesce) => PhpType::union([lhs.without_null(), rhs]),
            Some(T::Dot) => match (&lhs, &rhs) {
                (PhpType::StringLiteral(a), PhpType::StringLiteral(b)) => {
                    PhpType::string_literal(format!("{a}{b}"))
                }
                _ if matches!(lhs, PhpType::NonEmptyString | PhpType::NonFalsyString)
                    || matches!(rhs, PhpType::NonEmptyString | PhpType::NonFalsyString)
                    || matches!(&lhs,PhpType::StringLiteral(v) if !v.is_empty())
                    || matches!(&rhs,PhpType::StringLiteral(v) if !v.is_empty()) =>
                {
                    PhpType::NonEmptyString
                }
                _ => PhpType::String,
            },
            Some(T::Plus | T::Minus | T::Star | T::Pow) => {
                if op == Some(T::Plus) {
                    if let Some(result) = super::types::array_union(&lhs, &rhs) {
                        return result;
                    }
                }
                arithmetic(&lhs, &rhs)
            }
            Some(T::Slash) => match arithmetic(&lhs, &rhs) {
                PhpType::Int => PhpType::union([PhpType::Int, PhpType::Float]),
                t => t,
            },
            Some(
                T::Percent
                | T::Sl
                | T::Sr
                | T::Bar
                | T::Caret
                | T::AmpersandNotFollowedByVarOrVararg
                | T::AmpersandFollowedByVarOrVararg,
            ) => PhpType::Int,
            Some(T::Spaceship) => PhpType::Int,
            Some(T::Pipe) => PhpType::Mixed,
            Some(_) => PhpType::Bool,
            None => PhpType::Mixed,
        }
    }

    fn assign(&mut self, node: &PhpSyntaxNode, parts: &[PhpSyntaxNode], env: &mut Env) -> PhpType {
        let op = ast::significant_tokens(node)
            .find(|t| {
                matches!(
                    t.kind().token(),
                    Some(
                        T::Eq
                            | T::PlusEqual
                            | T::MinusEqual
                            | T::MulEqual
                            | T::DivEqual
                            | T::ConcatEqual
                            | T::ModEqual
                            | T::AndEqual
                            | T::OrEqual
                            | T::XorEqual
                            | T::SlEqual
                            | T::SrEqual
                            | T::PowEqual
                            | T::CoalesceEqual
                    )
                )
            })
            .and_then(|t| t.kind().token());
        let (Some(target), Some(value)) = (parts.first(), parts.get(1)) else {
            return PhpType::Mixed;
        };
        let value_ty = self.expr(value, env);
        let ty = match op {
            Some(T::Eq) | None => value_ty,
            Some(T::ConcatEqual) => PhpType::String,
            Some(T::CoalesceEqual) => {
                let current = self.target_type(target, env);
                PhpType::union([current.without_null(), value_ty])
            }
            Some(T::PlusEqual | T::MinusEqual | T::MulEqual | T::PowEqual) => {
                let current = self.target_type(target, env);
                let numeric_operator = match op {
                    Some(T::PlusEqual) => T::Plus,
                    Some(T::MinusEqual) => T::Minus,
                    Some(T::MulEqual) => T::Star,
                    _ => T::Pow,
                };
                if let Some(result) =
                    scalar_inference::float_arithmetic(&current, &value_ty, numeric_operator)
                {
                    result
                } else if op == Some(T::PlusEqual) {
                    super::types::array_union(&current, &value_ty)
                        .unwrap_or_else(|| arithmetic(&current, &value_ty))
                } else {
                    arithmetic(&current, &value_ty)
                }
            }
            Some(T::DivEqual) => {
                let current = self.target_type(target, env);
                scalar_inference::float_arithmetic(&current, &value_ty, T::Slash)
                    .unwrap_or_else(|| PhpType::union([PhpType::Int, PhpType::Float]))
            }
            Some(_) => PhpType::Int,
        };
        self.assign_to(target, ty.clone(), env);
        ty
    }

    fn target_type(&mut self, target: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        match place_key(target).and_then(|k| env.get(&k).cloned()) {
            Some(t) => t,
            None => {
                let mut scratch = env.clone();
                self.expr(target, &mut scratch)
            }
        }
    }

    /// Assigns `ty` to an assignment target (variables, `$a[] = …`,
    /// `$this->p = …`, destructuring).
    fn assign_to(&mut self, target: &PhpSyntaxNode, ty: PhpType, env: &mut Env) {
        let range_kind = (target.text_range(), target.kind().raw());
        match kind(target) {
            Some(N::Variable) => {
                if let Some(name) = var_name(target) {
                    self.record_type(range_kind, ty.clone());
                    env.insert(name, ty);
                }
            }
            Some(N::ArrayDimFetch) => {
                let parts = exprs(target);
                if let Some(base) = parts.first() {
                    if let Some(key) = place_key(base) {
                        let current = env.get(&key).cloned().unwrap_or(PhpType::Mixed);
                        let elem_key = parts.get(1).map(|k| self.expr(k, env));
                        let current = if matches!(current, PhpType::Null | PhpType::Mixed) {
                            super::types::ArrayFacts::empty().into_type()
                        } else {
                            current
                        };
                        let new = PhpType::union(current.members().into_iter().map(|member| {
                            member.collection_view().map_or_else(
                                || member.clone(),
                                |facts| facts.write(elem_key.as_ref(), ty.clone()).into_type(),
                            )
                        }));
                        self.record_type((base.text_range(), base.kind().raw()), new.clone());
                        env.insert(key, new);
                    } else if kind(base) == Some(N::ArrayDimFetch) {
                        let current = self.target_type(base, env);
                        let elem_key = parts.get(1).map(|k| self.expr(k, env));
                        let current = if matches!(current, PhpType::Mixed | PhpType::Null) {
                            super::types::ArrayFacts::empty().into_type()
                        } else {
                            current
                        };
                        if let Some(facts) = current.collection_view() {
                            self.assign_to(
                                base,
                                facts.write(elem_key.as_ref(), ty).into_type(),
                                env,
                            );
                        }
                    } else {
                        self.expr(base, env);
                    }
                }
            }
            Some(N::PropertyFetch | N::NullsafePropertyFetch) => {
                let mut scratch = env.clone();
                self.expr(target, &mut scratch);
                if let Some(key) = place_key(target) {
                    env.insert(key, ty);
                }
            }
            Some(N::ArrayExpr | N::ListExpr) => {
                for item in target.children().filter(|c| kind(c) == Some(N::ArrayItem)) {
                    let parts = exprs(&item);
                    let keyed = tok(&item, T::DoubleArrow);
                    let (key, value) = if keyed {
                        (parts.first().and_then(string_literal_value), parts.get(1))
                    } else {
                        (None, parts.first())
                    };
                    if let Some(v) = value {
                        let elem = ty.element(key.as_deref());
                        self.assign_to(v, elem, env);
                    }
                }
            }
            _ => {
                let mut scratch = env.clone();
                self.expr(target, &mut scratch);
            }
        }
    }

    fn arg_types(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> Vec<PhpType> {
        let Some(list) = node.children().find(|c| kind(c) == Some(N::ArgList)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for a in list.children().filter(|c| kind(c) == Some(N::Arg)) {
            match exprs(&a).into_iter().next() {
                Some(e) => {
                    // By-reference arguments (`preg_match($p, $s, $m)`)
                    // define variables.
                    if let Some(name) = var_name(&e) {
                        env.entry(name).or_insert(PhpType::Mixed);
                    }
                    out.push(self.expr(&e, env));
                }
                None => out.push(PhpType::Mixed),
            }
        }
        out
    }

    fn func_call(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let callee = node.first_child();
        let mut arg_types = self.arg_types(node, env);
        let Some(callee) = callee else {
            return PhpType::Mixed;
        };
        if kind(&callee) != Some(N::Name) {
            let t = self.expr(&callee, env);
            return match &t {
                PhpType::CallableSignature(_) | PhpType::Union(_) => {
                    self.invalidate_callable_references(&t, node, env);
                    self.invoke_callable(&t, node, &arg_types)
                }
                PhpType::Named { .. } => self.call_member(&t, "__invoke", &arg_types, node, env),
                _ => PhpType::Mixed,
            };
        }
        let text = name_text(&callee);
        let candidates = self
            .names
            .resolve_function_or_constant(&text, NameRole::Function);
        if let Some(ty) = self.array_call(node, &candidates, &arg_types, env) {
            return ty;
        }
        if let Some(ty) = self.symbol_call(node, &candidates, &arg_types, env) {
            return ty;
        }
        let literal = first_arg_literal(node);
        let Some(func) = self.db.first_function(&candidates) else {
            // Functions the extensions know without a declaration.
            return candidates
                .iter()
                .find_map(|c| {
                    self.db.extension_call_type(
                        &Callee::Function(c.trim_start_matches('\\')),
                        literal.as_deref(),
                        &arg_types,
                    )
                })
                .unwrap_or(PhpType::Mixed);
        };
        self.invalidate_argument_references(node, &func.params, env);
        if let Some(t) = self.db.extension_call_type(
            &Callee::Function(func.fqn.trim_start_matches('\\')),
            literal.as_deref(),
            &arg_types,
        ) {
            return t;
        }
        if let Some(ty) = self.meta_override(
            node,
            super::meta::Called::Function(func.fqn.clone()),
            &arg_types,
        ) {
            return ty;
        }
        let bindings = self
            .db
            .dependent_call_context(
                Some(&func.location),
                None,
                &func.params,
                &func.templates,
                node,
                &arg_types,
            )
            .bindings;
        self.refine_callback_args(node, env, &func.params, &bindings, &mut arg_types);
        let context = self.db.dependent_call_context(
            Some(&func.location),
            None,
            &func.params,
            &func.templates,
            node,
            &arg_types,
        );
        let ty = self
            .db
            .evaluate_dependent_type(&func.return_type, &context)
            .erase_templates();
        let ty = super::meta::refine_shapes(
            ty,
            super::meta::shape_metadata_at(self.db, &func.location, None),
        );
        if ty.is_known() || func.declared_return.is_some() {
            return ty;
        }
        self.inferred_function_return(&func.location, None)
    }

    /// The return type `.rustphp.meta.php` `override()` gives `call`.
    fn meta_override(
        &mut self,
        node: &PhpSyntaxNode,
        call: super::meta::Called,
        arg_types: &[PhpType],
    ) -> Option<PhpType> {
        let meta = self.db.meta();
        if meta.overrides.is_empty() {
            return None;
        }
        let values: Vec<Option<String>> = call_args(node)
            .iter()
            .zip(arg_types.iter().chain(std::iter::repeat(&PhpType::Mixed)))
            .map(|(n, t)| {
                meta_string(n).or_else(|| match t {
                    PhpType::ClassString(Some(c)) => match &**c {
                        PhpType::Named { fqn, .. } => Some(fqn.clone()),
                        _ => None,
                    },
                    _ => None,
                })
            })
            .collect();
        meta.override_type(self.db, &call, &values, arg_types)
    }

    /// The return type of method `name` on `receiver` for `args`.
    fn call_member(
        &mut self,
        receiver: &PhpType,
        name: &str,
        args: &[PhpType],
        call: &PhpSyntaxNode,
        env: &mut Env,
    ) -> PhpType {
        if let Some(ty) = self.db.enum_builtin_call(receiver, name, args, call) {
            return ty;
        }
        if name.eq_ignore_ascii_case("__invoke") && receiver.callable_signature().is_some() {
            self.invalidate_callable_references(receiver, call, env);
            return self.invoke_callable(receiver, call, args);
        }
        let Some(member) = self.db.member(receiver, MemberKind::Method, name) else {
            // `__call` / `__callStatic` answer unknown methods.
            return PhpType::Mixed;
        };
        let Some(method) = &member.method else {
            return member.ty;
        };
        self.invalidate_argument_references(call, &method.params, env);
        let mut args = args.to_vec();
        let bindings = self
            .db
            .dependent_call_context(
                Some(&method.location),
                Some(receiver),
                &method.params,
                &method.templates,
                call,
                &args,
            )
            .bindings;
        self.refine_callback_args(call, env, &method.params, &bindings, &mut args);
        let args = args.as_slice();
        let context = self.db.dependent_call_context(
            Some(&method.location),
            Some(receiver),
            &method.params,
            &method.templates,
            call,
            args,
        );
        let ty = self
            .db
            .evaluate_dependent_type(&member.ty, &context)
            .erase_templates();
        let ty = super::meta::refine_shapes(
            ty,
            (!method.magic)
                .then(|| super::meta::shape_metadata_at(self.db, &method.location, None))
                .flatten(),
        );
        if ty.is_known() || method.declared_return.is_some() || method.magic {
            return ty;
        }
        self.inferred_function_return(&method.location, Some(member.class.clone()))
    }

    fn method_type(&mut self, receiver: &PhpType, name: &str) -> Option<PhpType> {
        self.db
            .member(receiver, MemberKind::Method, name)
            .map(|m| m.ty.erase_templates())
            .filter(PhpType::is_known)
    }

    /// The inferred return type of an untyped function or method (its
    /// `return` statements), bounded to a few levels of calls.
    fn inferred_function_return(
        &mut self,
        location: &super::model::Location,
        class: Option<Arc<ClassInfo>>,
    ) -> PhpType {
        if self.infer_calls == 0 {
            return PhpType::Mixed;
        }
        let Some(parse) = self.db.parse(&location.path) else {
            return PhpType::Mixed;
        };
        let root = parse.syntax_node();
        let Some(func) = root
            .covering_element(location.range)
            .ancestors()
            .find_map(FunctionLike::cast)
        else {
            return PhpType::Mixed;
        };
        let names = NameContext::at(&root, func.syntax().text_range().start());
        let mut inner = Analyzer::new(self.db, names, class);
        inner.infer_calls = self.infer_calls - 1;
        inner.function(&func, Env::default())
    }

    /// The class named by the class part of `X::…` (names, `self`,
    /// `static`, `parent`, or an expression holding an object or class string).
    fn class_part(&mut self, class: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        match kind(class) {
            Some(N::Name) => self.class_name_type(class),
            _ => match self.expr(class, env) {
                PhpType::ClassString(Some(t)) => *t,
                t @ (PhpType::Named { .. } | PhpType::EnumCase { .. }) => t,
                _ => PhpType::Mixed,
            },
        }
    }

    /// The type a class name denotes (`self`/`static` → the current class,
    /// `parent` → its parent).
    fn class_name_type(&self, name: &PhpSyntaxNode) -> PhpType {
        let text = name_text(name);
        match text.to_ascii_lowercase().as_str() {
            "self" | "static" => self
                .class
                .as_ref()
                .map_or(PhpType::Mixed, |c| c.self_type()),
            "parent" => self
                .class
                .as_ref()
                .and_then(|c| c.parent.clone())
                .map_or(PhpType::Mixed, PhpType::named),
            _ => PhpType::named(self.names.resolve_class_name(&text)),
        }
    }

    fn iteration(&mut self, subject: &PhpType) -> (PhpType, PhpType) {
        let (k, v) = subject.iteration();
        if v.is_known() || subject.class_names().is_empty() {
            return (k, v);
        }
        // Generator<TKey, TValue, TSend, TReturn> is a built-in final class;
        // its PHPDoc arguments describe foreach directly, even when no
        // extension stubs are indexed for the current interpreter.
        if let PhpType::Named { fqn, args } = subject {
            if fqn.eq_ignore_ascii_case("Generator") && args.len() >= 2 {
                return (args[0].clone(), args[1].clone());
            }
        }
        // Generic iterables: `IteratorAggregate<K, V>` / `Iterator<K, V>`
        // and indexed Doctrine/Laravel collections. The collection's own
        // template declarations and inherited bindings provide the evidence;
        // an unrelated class named Collection cannot influence foreach.
        for (class, bindings) in self.db.hierarchy(subject) {
            if [
                "Traversable",
                "Iterator",
                "IteratorAggregate",
                "Doctrine\\Common\\Collections\\Collection",
                "Illuminate\\Support\\Collection",
                "Illuminate\\Database\\Eloquent\\Collection",
            ]
            .iter()
            .any(|fqn| class.fqn.eq_ignore_ascii_case(fqn))
            {
                let get = |name: &str| {
                    bindings
                        .iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, t)| t.clone())
                };
                if let (Some(k), Some(v)) = (get("TKey"), get("TValue")) {
                    if v.is_known() {
                        return (k, v);
                    }
                }
            }
        }
        let current = self
            .method_type(subject, "current")
            .unwrap_or(PhpType::Mixed);
        (PhpType::Mixed, current)
    }
}

trait OrIfNever {
    fn or_if_never(self, other: PhpType) -> PhpType;
}

impl OrIfNever for PhpType {
    fn or_if_never(self, other: PhpType) -> PhpType {
        if self == PhpType::Never {
            other
        } else {
            self
        }
    }
}

fn is_true_literal(n: &PhpSyntaxNode) -> bool {
    const_literal(n).as_deref() == Some("true")
}

/// `true`/`false`/`null` written as a constant.
fn const_literal(n: &PhpSyntaxNode) -> Option<String> {
    if kind(n) != Some(N::ConstFetch) {
        return None;
    }
    let name = n.children().find(|c| kind(c) == Some(N::Name))?;
    let text = name_text(&name)
        .trim_start_matches('\\')
        .to_ascii_lowercase();
    matches!(text.as_str(), "true" | "false" | "null").then_some(text)
}

/// The string literal value of a call's first argument.
fn first_arg_literal(call: &PhpSyntaxNode) -> Option<String> {
    let list = call.children().find(|c| kind(c) == Some(N::ArgList))?;
    let arg = list.children().find(|c| kind(c) == Some(N::Arg))?;
    let expr = exprs(&arg).into_iter().next()?;
    string_literal_value(&expr)
}

/// The value of a quoted string literal (`'App\\User'` → `App\User`).
fn meta_string(n: &PhpSyntaxNode) -> Option<String> {
    if kind(n) != Some(N::Literal) {
        return None;
    }
    let t = first_token(n)?;
    (t.kind() == T::ConstantEncapsedString).then(|| super::cms::scan::unquote(t.text()))
}

/// The value of a quoted string literal without escapes.
fn string_literal_value(n: &PhpSyntaxNode) -> Option<String> {
    if kind(n) != Some(N::Literal) {
        return None;
    }
    let t = first_token(n)?;
    if t.kind() != T::ConstantEncapsedString {
        return None;
    }
    let text = t.text();
    let inner = text.get(1..text.len().saturating_sub(1))?;
    (!inner.contains('\\')).then(|| inner.to_string())
}

fn name_text(n: &PhpSyntaxNode) -> String {
    first_token(n)
        .map(|t| t.text().to_string())
        .unwrap_or_default()
}

/// The name of a called function (`f` in `f(…)`).
fn call_name(call: &PhpSyntaxNode) -> Option<String> {
    let callee = call.first_child()?;
    (kind(&callee) == Some(N::Name)).then(|| name_text(&callee))
}

fn call_args(call: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    call.children()
        .find(|c| kind(c) == Some(N::ArgList))
        .map(|l| {
            l.children()
                .filter_map(|a| exprs(&a).into_iter().next())
                .collect()
        })
        .unwrap_or_default()
}

fn numeric(t: &PhpType) -> PhpType {
    match t.base_type() {
        PhpType::Int | PhpType::Float => t.clone(),
        PhpType::Mixed => PhpType::Mixed,
        _ => PhpType::union([PhpType::Int, PhpType::Float]),
    }
}

fn arithmetic(a: &PhpType, b: &PhpType) -> PhpType {
    let a = a.base_type();
    let b = b.base_type();
    match (&a, &b) {
        (PhpType::Int, PhpType::Int) => PhpType::union([PhpType::Int, PhpType::Float]),
        (PhpType::Float, PhpType::Int | PhpType::Float) | (PhpType::Int, PhpType::Float) => {
            PhpType::Float
        }
        _ => PhpType::union([PhpType::Int, PhpType::Float]),
    }
}

/// Binds template parameters from argument types (`T $x`, `T[] $xs`,
/// `class-string<T> $c`, `array<K, V>`).
pub fn bind_templates<'t>(
    templates: &[String],
    params: impl Iterator<Item = &'t PhpType>,
    args: &[PhpType],
) -> Vec<(String, PhpType)> {
    let mut out: Vec<(String, PhpType)> = Vec::new();
    if templates.is_empty() {
        return out;
    }
    fn bind(param: &PhpType, arg: &PhpType, out: &mut Vec<(String, PhpType)>) {
        if param.collection_view().is_some() && arg.collection_view().is_some() {
            let (pk, pv) = param.iteration();
            let (ak, av) = arg.iteration();
            bind(&pk, &ak, out);
            bind(&pv, &av, out);
            return;
        }
        match (param, arg) {
            (PhpType::Template(name), arg) if arg.is_known() => {
                if !out.iter().any(|(n, _)| n == name) {
                    out.push((name.clone(), arg.clone()));
                }
            }
            (PhpType::Dependent(operator), arg) => {
                if let Some(resolved) = operator.reduce() {
                    bind(&resolved, arg, out);
                }
            }
            (PhpType::ClassString(Some(p)), PhpType::ClassString(Some(a))) => bind(p, a, out),
            (PhpType::CallableSignature(p), PhpType::CallableSignature(a)) => {
                for (p, a) in p.params.iter().zip(&a.params) {
                    bind(&p.ty, &a.ty, out);
                }
                bind(&p.return_type, &a.return_type, out);
            }
            (PhpType::Array { key: pk, value: pv }, PhpType::Array { key: ak, value: av }) => {
                bind(pk, ak, out);
                bind(pv, av, out);
            }
            (PhpType::Array { key: pk, value: pv }, PhpType::Shape(_)) => {
                let (key, value) = arg.iteration();
                bind(pk, &key, out);
                bind(pv, &value, out);
            }
            (PhpType::Named { args: pa, .. }, PhpType::Named { args: aa, .. }) => {
                for (p, a) in pa.iter().zip(aa) {
                    bind(p, a, out);
                }
            }
            (PhpType::Union(items), arg) => {
                for p in items {
                    if matches!(p, PhpType::Template(_) | PhpType::ClassString(_)) {
                        let actual = arg.without_null();
                        if actual != PhpType::Never {
                            bind(p, &actual, out);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for (param, arg) in params.zip(args) {
        bind(param, arg, &mut out);
    }
    out.retain(|(n, _)| templates.contains(n));
    out
}

/// Helpers for [`super::query`]: the types recorded for an expression,
/// by node.
pub fn node_key(node: &PhpSyntaxNode) -> (TextRange, u16) {
    (node.text_range(), node.kind().raw())
}

/// Types written for declared parameters (used by completion of named args).
pub fn declared_param_type(ty: &Type, names: &NameContext) -> PhpType {
    declared_type(ty, names)
}

#[cfg(test)]
mod iterable_generics_tests {
    use std::path::Path;
    use std::sync::Arc;

    use rustphp_core::TextSize;

    use super::super::db::{MemorySource, PhpDb};
    use super::super::query::type_at;

    #[test]
    fn generator_doc_generics_bind_foreach_key_and_value_without_stubs() {
        let source = include_str!("../../tests/fixtures/php-generics/generator-iteration.php");
        let path = Path::new("/project/generator-iteration.php");
        let files = MemorySource::new();
        files.insert(path, source);
        let db = PhpDb::new(Arc::new(files));
        let inferred = |needle: &str| {
            let offset = source.find(needle).unwrap();
            type_at(&db, path, TextSize::new(offset as u32))
                .unwrap()
                .to_string()
        };
        assert_eq!(inferred("$key;"), "int");
        assert_eq!(inferred("$user;"), "\\Fixture\\User");
        assert_eq!(inferred("$user->name();"), "\\Fixture\\User");
        assert_eq!(inferred("$otherKey;"), "mixed");
        assert_eq!(inferred("$otherUser;"), "mixed");
    }

    #[test]
    fn indexed_doctrine_and_laravel_collections_bind_foreach_through_hierarchy() {
        let source = include_str!("../../tests/fixtures/php-generics/collection-iteration.php");
        let declarations =
            include_str!("../../tests/fixtures/php-generics/collection-declarations.php");
        let path = Path::new("/project/collection-iteration.php");
        let files = MemorySource::new();
        files.insert("/project/collection-declarations.php", declarations);
        files.insert(path, source);
        let db = PhpDb::new(Arc::new(files));
        let inferred = |needle: &str| {
            let offset = source.find(needle).unwrap();
            type_at(&db, path, TextSize::new(offset as u32))
                .unwrap()
                .to_string()
        };
        for (key, value, expected_key) in [
            ("$doctrineKey;", "$doctrineUser;", "int"),
            ("$arrayKey;", "$arrayUser;", "string"),
            ("$supportKey;", "$supportUser;", "string"),
            ("$eloquentKey;", "$eloquentUser;", "int"),
        ] {
            assert_eq!(inferred(key), expected_key, "{key}");
            assert_eq!(inferred(value), "\\Fixture\\User", "{value}");
        }
        assert_eq!(inferred("$unrelatedKey;"), "mixed");
        assert_eq!(inferred("$unrelatedUser;"), "mixed");
    }
}

#[cfg(test)]
#[path = "call_template_tests.rs"]
mod call_template_tests;

#[cfg(test)]
#[path = "callable_tests.rs"]
mod callable_tests;
