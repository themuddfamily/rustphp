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
#[path = "infer_assertions.rs"]
mod assertions;
#[path = "infer_callable.rs"]
pub(crate) mod callable;
#[path = "infer_enums.rs"]
mod enums;
#[path = "infer_scalar.rs"]
mod scalar_inference;
pub(super) use scalar_inference::integer_arithmetic;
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

#[path = "infer_expression_flow.rs"]
mod expression_flow;
#[path = "infer_flow.rs"]
mod flow;
#[path = "infer_top_level.rs"]
pub(crate) mod top_level;
use flow::{Edge, Outcome};

#[path = "infer_symbols.rs"]
mod symbols;
pub use symbols::SymbolEffects;

/// Variable (and `$var->prop` path) types.
#[path = "infer_references.rs"]
mod references;
pub use references::{Env, Scopes};
#[path = "infer_variables.rs"]
mod variables;
pub use variables::{finite_variable_names, DefinitionState, VariableAccess, VariableAccessKind};

/// What the walk of one body found.
#[derive(Clone, Debug, Default)]
pub struct BodyTypes {
    /// The type of each evaluated expression node, by range and kind.
    pub exprs: FxHashMap<(TextRange, u16), PhpType>,
    /// Actual pre-access receivers, independent of assignment postconditions.
    pub offset_receivers: FxHashMap<TextRange, PhpType>,
    /// Actual statement entry, independent of completion-only expression facts.
    /// Missing entries remain unknown; false roots can contain independently
    /// analyzed callable bodies and must not imply their runtime execution.
    pub statement_reachability: FxHashMap<TextRange, bool>,
    /// The types of `return` statements.
    pub returns: Vec<PhpType>,
    /// The environment at the end of each statement (for completion of
    /// variables): statement range → variables in scope after it.
    pub scopes: Scopes,
    /// Indirect local reads/writes from resolved native compact()/extract().
    pub symbol_calls: FxHashMap<TextRange, SymbolEffects>,
    pub variable_accesses: FxHashMap<TextRange, Vec<VariableAccess>>,
}

impl BodyTypes {
    /// Reachability within the current callable unit, never across its boundary.
    pub fn statement_is_reachable(&self, node: &PhpSyntaxNode) -> Option<bool> {
        for ancestor in node.ancestors() {
            if let Some(reached) = self.statement_reachability.get(&ancestor.text_range()) {
                return Some(*reached);
            }
            if matches!(
                kind(&ancestor),
                Some(
                    N::FunctionDecl
                        | N::MethodDecl
                        | N::Closure
                        | N::ArrowFunction
                        | N::PropertyHook
                )
            ) {
                break;
            }
        }
        None
    }
    pub fn type_of(&self, node: &PhpSyntaxNode) -> Option<&PhpType> {
        self.exprs.get(&(node.text_range(), node.kind().raw()))
    }
}

/// Everything an [`Analyzer`] accumulates while it walks, apart from its fixed
/// inputs (database, path, names, class): restoring it resumes a walk exactly
/// where it was taken (see [`top_level`]).
#[derive(Clone)]
pub(crate) struct AnalyzerState {
    this_disabled: bool,
    out: BodyTypes,
    depth: u32,
    infer_calls: u32,
    symbol_aliases: bool,
    abrupt: Vec<Edge>,
    expression_serial: u64,
    ambiguous_depth: u8,
    completed_abrupt: std::collections::HashSet<(TextRange, u16)>,
    evaluated: FxHashMap<(TextRange, u16), (u64, PhpType)>,
    cached_expressions: FxHashMap<(TextRange, u16), PhpType>,
    chain_states: FxHashMap<(TextRange, u16), expression_flow::ChainState>,
    operation_envs: FxHashMap<(TextRange, u16), Option<Env>>,
    lazy_paths: FxHashMap<(TextRange, u16), expression_flow::LazyPaths>,
    flow_steps: usize,
    unwind_depth: usize,
    flow_scopes: FxHashMap<TextRange, usize>,
}

/// Walks one body.
pub struct Analyzer<'a> {
    db: &'a PhpDb,
    path: Option<std::path::PathBuf>,
    this_disabled: bool,
    names: NameContext,
    class: Option<Arc<ClassInfo>>,
    pub out: BodyTypes,
    depth: u32,
    /// Infer the return types of untyped functions/methods called (bounded).
    pub infer_calls: u32,
    symbol_aliases: bool,
    abrupt: Vec<Edge>,
    expression_serial: u64,
    ambiguous_depth: u8,
    completed_abrupt: std::collections::HashSet<(TextRange, u16)>,
    evaluated: FxHashMap<(TextRange, u16), (u64, PhpType)>,
    cached_expressions: FxHashMap<(TextRange, u16), PhpType>,
    chain_states: FxHashMap<(TextRange, u16), expression_flow::ChainState>,
    operation_envs: FxHashMap<(TextRange, u16), Option<Env>>,
    /// Truthy/falsey environments recorded while a lazy boolean operator
    /// evaluated, keyed by its node and tagged with the evaluation serial.
    lazy_paths: FxHashMap<(TextRange, u16), expression_flow::LazyPaths>,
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
        // A remembered method result is unknown on a path that lacks it.
        if k.ends_with("()") && types.len() < envs.len() {
            continue;
        }
        // A variable missing in a branch may be undefined there: keep the
        // types it has where it is defined.
        out.insert(k.clone(), PhpType::union(types));
    }
    out.merge_references(&envs);
    out.merge_definitions(&envs);
    out.merge_callable_origins(&envs);
    Some(out)
}

impl<'a> Analyzer<'a> {
    pub fn new(db: &'a PhpDb, names: NameContext, class: Option<Arc<ClassInfo>>) -> Self {
        Analyzer {
            db,
            path: None,
            this_disabled: false,
            names,
            class,
            out: BodyTypes::default(),
            depth: 0,
            infer_calls: 2,
            symbol_aliases: false,
            abrupt: Vec::new(),
            expression_serial: 0,
            ambiguous_depth: 0,
            completed_abrupt: Default::default(),
            evaluated: FxHashMap::default(),
            cached_expressions: FxHashMap::default(),
            chain_states: FxHashMap::default(),
            operation_envs: FxHashMap::default(),
            lazy_paths: FxHashMap::default(),
            flow_steps: 0,
            unwind_depth: 0,
            flow_scopes: FxHashMap::default(),
        }
    }

    /// Enables source-aware extension hints for this exact analyzed file.
    /// `new` deliberately leaves them disabled for synthetic/unowned syntax.
    pub fn at_path(
        db: &'a PhpDb,
        names: NameContext,
        class: Option<Arc<ClassInfo>>,
        path: &std::path::Path,
    ) -> Self {
        Self::new(db, names, class).with_path(path)
    }
    pub fn with_path(mut self, path: &std::path::Path) -> Self {
        self.path = Some(path.to_path_buf());
        self
    }

    /// A copy of the walk state (every field but the fixed inputs; the
    /// exhaustive destructuring keeps it complete when fields are added).
    pub(crate) fn snapshot(&self) -> AnalyzerState {
        let Analyzer {
            db: _,
            path: _,
            names: _,
            class: _,
            this_disabled,
            out,
            depth,
            infer_calls,
            symbol_aliases,
            abrupt,
            expression_serial,
            ambiguous_depth,
            completed_abrupt,
            evaluated,
            cached_expressions,
            chain_states,
            operation_envs,
            lazy_paths,
            flow_steps,
            unwind_depth,
            flow_scopes,
        } = self;
        AnalyzerState {
            this_disabled: *this_disabled,
            out: out.clone(),
            depth: *depth,
            infer_calls: *infer_calls,
            symbol_aliases: *symbol_aliases,
            abrupt: abrupt.clone(),
            expression_serial: *expression_serial,
            ambiguous_depth: *ambiguous_depth,
            completed_abrupt: completed_abrupt.clone(),
            evaluated: evaluated.clone(),
            cached_expressions: cached_expressions.clone(),
            chain_states: chain_states.clone(),
            operation_envs: operation_envs.clone(),
            lazy_paths: lazy_paths.clone(),
            flow_steps: *flow_steps,
            unwind_depth: *unwind_depth,
            flow_scopes: flow_scopes.clone(),
        }
    }

    /// Puts back a walk state taken by [`Analyzer::snapshot`] from an analyzer
    /// with the same fixed inputs.
    pub(crate) fn restore(&mut self, state: AnalyzerState) {
        let AnalyzerState {
            this_disabled,
            out,
            depth,
            infer_calls,
            symbol_aliases,
            abrupt,
            expression_serial,
            ambiguous_depth,
            completed_abrupt,
            evaluated,
            cached_expressions,
            chain_states,
            operation_envs,
            lazy_paths,
            flow_steps,
            unwind_depth,
            flow_scopes,
        } = state;
        self.this_disabled = this_disabled;
        self.out = out;
        self.depth = depth;
        self.infer_calls = infer_calls;
        self.symbol_aliases = symbol_aliases;
        self.abrupt = abrupt;
        self.expression_serial = expression_serial;
        self.ambiguous_depth = ambiguous_depth;
        self.completed_abrupt = completed_abrupt;
        self.evaluated = evaluated;
        self.cached_expressions = cached_expressions;
        self.chain_states = chain_states;
        self.operation_envs = operation_envs;
        self.lazy_paths = lazy_paths;
        self.flow_steps = flow_steps;
        self.unwind_depth = unwind_depth;
        self.flow_scopes = flow_scopes;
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
        let saved_this_disabled = self.this_disabled;
        self.this_disabled = static_function(func)
            || saved_this_disabled
                && matches!(
                    func,
                    FunctionLike::Closure(_) | FunctionLike::ArrowFunction(_)
                );
        if self.this_disabled {
            env.remove("this");
        }
        self.bind_params(func, &mut env);
        let names = self.function_names(func.syntax());
        if matches!(func, FunctionLike::PropertyHook(_))
            && func.params().next().is_none()
            && func
                .syntax()
                .children()
                .find_map(ast::Identifier::cast)
                .is_some_and(|name| name.name().eq_ignore_ascii_case("set"))
        {
            // The implicit setter input follows the native property contract,
            // never its initializer or inferred backing-store value.
            let ty = func
                .syntax()
                .ancestors()
                .find(|node| node.kind().node() == Some(N::PropertyDecl))
                .and_then(|property| property.children().find_map(ast::Type::cast))
                .map_or(PhpType::Mixed, |ty| declared_type(&ty, &names));
            env.declare("value".into(), self.resolve_relative(&ty));
        }
        let authored_doc = doc_comment(func.syntax()).map(|doc| phpdoc::parse(doc.text(), &names));
        if let Some(expected) = expected {
            for (index, param) in func.params().enumerate() {
                if let (Some(name), Some(wanted)) = (param.name(), expected.params.get(index)) {
                    if env.get(&name).is_some_and(PhpType::is_mixed)
                        && param.ty().is_none()
                        && !authored_doc.as_ref().is_some_and(|doc| {
                            doc.params.iter().any(|(parameter, _)| parameter == &name)
                        })
                    {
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
                    self.out.scopes.push(TextRange::empty(start), &mut env);
                    let before = self.out.returns.len();
                    let normal = self.statements(body.syntax(), Some(env));
                    if normal.is_some() {
                        if self.out.returns.len() == before {
                            self.out.returns.push(PhpType::Void);
                        } else if matches!(func, FunctionLike::Closure(_)) {
                            self.out.returns.push(PhpType::Null);
                        }
                    }
                } else {
                    // An abstract/interface declaration has no implementation
                    // from which to prove that control cannot return.
                    self.out.returns.push(PhpType::Mixed);
                }
            }
        }
        self.this_disabled = saved_this_disabled;
        PhpType::union(self.out.returns.iter().cloned())
    }

    /// Walks the statements of a list node (a file, a block).
    pub fn statements(&mut self, list: &PhpSyntaxNode, env: Option<Env>) -> Option<Env> {
        let saved = std::mem::take(&mut self.abrupt);
        let result = self.flow_statements(list, env, None);
        self.finish_statements(list, saved, result)
    }

    /// The end of [`Analyzer::statements`]: the list's own abrupt edges
    /// become returns (unresolved jumps widen it), `saved` ones come back.
    fn finish_statements(
        &mut self,
        list: &PhpSyntaxNode,
        saved: Vec<Edge>,
        result: Option<Env>,
    ) -> Option<Env> {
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
        let hints = self
            .path
            .as_deref()
            .map(|path| self.db.extension_function_context(path, func.syntax()))
            .unwrap_or_default();
        if self.class.is_none() && !self.this_disabled && !env.contains_key("this") {
            if let Some(this) = hints.this_type {
                env.insert("this".into(), this);
            }
        }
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
        for (index, p) in func.params().enumerate() {
            let Some(name) = p.name() else { continue };
            let declared = p.ty().map(|t| declared_type(&t, &names));
            let doc_ty = doc.as_ref().and_then(|d| {
                d.params
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, t)| t.clone())
            });
            let hinted = declared.is_none() && doc_ty.is_none();
            let mut ty = match (declared, doc_ty) {
                (_, Some(d)) if d.is_known() => d,
                (Some(d), _) => d,
                _ => PhpType::Mixed,
            };
            if hinted {
                if let Some(Some(hint)) = hints.parameters.get(index) {
                    ty = hint.clone();
                }
            }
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
            if p.by_ref() {
                env.expose(name.clone());
            }
            env.declare(name, ty);
        }
        let referenced: Vec<_> = func
            .params()
            .filter(|param| param.by_ref())
            .filter_map(|param| param.name())
            .take(64)
            .collect();
        env.possible_aliases(&referenced);
        if let Some(class) = &self.class {
            if !self.this_disabled && !env.contains_key("this") {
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
        self.out.statement_reachability.insert(range, true);
        let result = self.stmt_inner(node, env);
        let mut result = result.map(|mut env| {
            self.apply_doc_vars(node, &mut env);
            if self.symbol_aliases {
                env.invalidate_where(|name| name != "this");
            }
            env
        });
        if let Some(env) = &mut result {
            if let Some(index) = self.flow_scopes.get(&range).copied() {
                self.out.scopes.join_at(index, env);
            } else {
                let index = self.out.scopes.push(range, env);
                self.flow_scopes.insert(range, index);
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
                env.refine(name, ty);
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
                    if t == PhpType::Never {
                        return None;
                    }
                    if let Some(cond) = call_args(&e).into_iter().next() {
                        let (truthy, _) = self.narrow(&cond, env);
                        return Some(truthy);
                    }
                    return Some(Env::default());
                }
                let t = self.expr(&e, &mut env);
                if t == PhpType::Never {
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
                if t != PhpType::Never {
                    self.abrupt.push(Edge {
                        outcome: Outcome::Return(t),
                        env,
                    });
                }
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
                        env.unknown_binding();
                        env.expose(name.clone());
                        env.declare(name, PhpType::Mixed);
                    } else if kind(&e) == Some(N::VariableVariable) {
                        for expression in exprs(&e) {
                            self.expr(&expression, &mut env);
                        }
                        self.write_indirect(&e, &PhpType::Mixed, &mut env);
                        env.unknown_binding();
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
                    if ty == PhpType::Never {
                        return None;
                    }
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
                            let mut cache = Vec::new();
                            if !self.prepare_target(&e, &mut env, &mut cache) {
                                for key in cache {
                                    self.cached_expressions.remove(&key);
                                }
                                return None;
                            }
                            if let Some(place) = references::place(&e) {
                                env.unset_place(&place);
                                if place.root == "GLOBALS" {
                                    env.unknown_binding();
                                }
                            } else if kind(&e) == Some(N::VariableVariable) {
                                self.unset_indirect(&e, &mut env);
                            }
                            if kind(&e) == Some(N::VariableVariable) {
                                // The prepared name expression already ran exactly once.
                            } else if !self.unset_array(&e, &mut env) {
                                if let Some(key) = place_key(&e) {
                                    self.variable_event(
                                        &e,
                                        key.clone(),
                                        VariableAccessKind::Unset,
                                        env.definition(&key),
                                    );
                                    env.remove(&key);
                                } else if self.expr(&e, &mut env) == PhpType::Never {
                                    for key in cache {
                                        self.cached_expressions.remove(&key);
                                    }
                                    return None;
                                }
                            }
                            for key in cache {
                                self.cached_expressions.remove(&key);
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
        let since = self.expression_serial;
        if !self.eval_flow(&cond, &mut env) {
            return None;
        }
        let ty = self.out.type_of(&cond).cloned().unwrap_or(PhpType::Mixed);
        // Like `match (true)`: the condition already ran, so narrow through
        // its recorded lazy paths and operand types, never a second
        // evaluation, and withhold facts a nested write could have staled.
        let (yes, no) = self.evaluated_paths(&cond, &env, since);
        let then = node
            .children()
            .find(|c| ast::Stmt::can_cast(c.kind()) || kind(c) == Some(N::AltBlock));
        let mut exits = Vec::new();
        if ty.truthy() != PhpType::Never {
            exits.push(
                then.as_ref()
                    .map_or(Some(yes.clone()), |body| self.body(body, yes)),
            );
        } else if let Some(body) = &then {
            self.unreachable_variable_body(body, yes);
        }
        let mut pending = (ty.falsey() != PhpType::Never).then_some(no);
        for clause in node.children().filter(|c| kind(c) == Some(N::ElseIfClause)) {
            let Some(mut entry) = pending.take() else {
                if let Some(body) = Self::body_child(&clause) {
                    self.unreachable_variable_body(&body, Env::default());
                }
                continue;
            };
            let Some(condition) = exprs(&clause).into_iter().next() else {
                pending = Some(entry);
                continue;
            };
            let since = self.expression_serial;
            if !self.eval_flow(&condition, &mut entry) {
                break;
            }
            let ty = self
                .out
                .type_of(&condition)
                .cloned()
                .unwrap_or(PhpType::Mixed);
            let (yes, no) = self.evaluated_paths(&condition, &entry, since);
            let body = Self::body_child(&clause);
            if ty.truthy() != PhpType::Never {
                exits.push(
                    body.as_ref()
                        .map_or(Some(yes.clone()), |body| self.body(body, yes)),
                );
            } else if let Some(body) = &body {
                self.unreachable_variable_body(body, yes);
            }
            pending = (ty.falsey() != PhpType::Never).then_some(no);
        }
        if let Some(entry) = pending {
            if let Some(clause) = node.children().find(|c| kind(c) == Some(N::ElseClause)) {
                let body = Self::body_child(&clause);
                exits.push(
                    body.as_ref()
                        .map_or(Some(entry.clone()), |body| self.body(body, entry)),
                );
            } else {
                exits.push(Some(entry));
            }
        } else if let Some(body) = node
            .children()
            .find(|clause| kind(clause) == Some(N::ElseClause))
            .and_then(|clause| Self::body_child(&clause))
        {
            self.unreachable_variable_body(&body, Env::default());
        }
        merge(exits)
    }

    // ----- narrowing ---------------------------------------------------------------------

    /// The environments in which `cond` is true and false.
    pub fn narrow(&mut self, cond: &PhpSyntaxNode, env: Env) -> (Env, Env) {
        self.depth += 1;
        let r = if self.depth > 300 {
            (env.clone(), env)
        } else {
            let (mut yes, mut no) = self.narrow_inner(cond, env);
            self.narrow_nullsafe_receivers(cond, &mut yes, &mut no);
            (yes, no)
        };
        self.depth -= 1;
        r
    }

    fn narrow_inner(&mut self, cond: &PhpSyntaxNode, env: Env) -> (Env, Env) {
        let parts = exprs(cond);
        if let Some(narrowed) = self.array_narrow(cond, &env) {
            return narrowed;
        }
        if matches!(
            kind(cond),
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
        ) {
            // `@phpstan-assert-if-true`/`-if-false` (and the Psalm spellings).
            if let Some(branches) = self.assertion_branches(cond, &env) {
                return branches;
            }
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
                        let (t2, f2) = self.narrow(b, t1);
                        (t2, merge([Some(f1), Some(f2)]).unwrap_or_default())
                    }
                    Some(T::BooleanOr | T::LogicalOr) => {
                        let (t1, f1) = self.narrow(a, env);
                        let (t2, f2) = self.narrow(b, f1);
                        (merge([Some(t1), Some(t2)]).unwrap_or_default(), f2)
                    }
                    Some(
                        op @ (T::IsIdentical | T::IsNotIdentical | T::IsEqual | T::IsNotEqual),
                    ) => {
                        let negate = matches!(op, T::IsNotIdentical | T::IsNotEqual);
                        let strict = matches!(op, T::IsIdentical | T::IsNotIdentical);
                        let (place, other) = if self.variable_place_key(a, &env).is_some() {
                            (a, b)
                        } else {
                            (b, a)
                        };
                        let Some(key) = self.variable_place_key(place, &env) else {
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
                        t_env.refine(key.clone(), yes(&current));
                        f_env.refine(key.clone(), no(&current));
                        if literal.as_deref() == Some("null") {
                            f_env.set_definition(key, DefinitionState::Defined);
                        } else if strict {
                            t_env.set_definition(key, DefinitionState::Defined);
                        }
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
                let Some(key) = self.variable_place_key(&subject, &env) else {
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
                        PhpType::AnonymousClass(identity) => {
                            self.db.is_subclass(identity.key(), &target_name)
                        }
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
                t_env.refine(
                    key.clone(),
                    if kept.is_empty() {
                        target.clone()
                    } else {
                        PhpType::union(kept)
                    },
                );
                t_env.set_definition(key.clone(), DefinitionState::Defined);
                if current.is_known() {
                    f_env.refine(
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
                            if let Some(key) = self.variable_place_key(&e, &env) {
                                let current = self.place_type(&e, &key, &env);
                                t_env.refine(key.clone(), current.without_null());
                                t_env.set_definition(key, DefinitionState::Defined);
                            }
                            self.require_present_root(&e, &mut t_env);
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
                    if let Some(key) = self.variable_place_key(&e, &env) {
                        let current = self.place_type(&e, &key, &env);
                        t_env.refine(key.clone(), current.falsey());
                        f_env.refine(key.clone(), current.truthy());
                        f_env.set_definition(key, DefinitionState::Defined);
                    }
                    self.require_present_root(&e, &mut f_env);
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
                let Some(key) = self.variable_place_key(subject, &env) else {
                    return (env.clone(), env);
                };
                let candidates = self
                    .names
                    .resolve_function_or_constant(&name, NameRole::Function);
                if self
                    .db
                    .first_function(&candidates)
                    .is_some_and(|function| !symbols::runtime(&function.location.path))
                {
                    return (env.clone(), env);
                }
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
                t_env.refine(
                    key.clone(),
                    if kept.is_empty() {
                        fallback
                    } else {
                        PhpType::union(kept)
                    },
                );
                if current.is_known() {
                    f_env.refine(key.clone(), current.without(matcher));
                }
                if lower == "is_null" {
                    f_env.set_definition(key, DefinitionState::Defined);
                } else {
                    t_env.set_definition(key, DefinitionState::Defined);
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
                        t_env.refine(key, current.truthy());
                        (t_env, env)
                    }
                    None => (env.clone(), env),
                }
            }
            _ => match self.variable_place_key(cond, &env) {
                // Truthiness of `$x` / `$x->p`.
                Some(key) => {
                    let current = self.place_type(cond, &key, &env);
                    let mut t_env = env.clone();
                    t_env.refine(key.clone(), current.truthy());
                    t_env.set_definition(key.clone(), DefinitionState::Defined);
                    let mut f_env = env;
                    f_env.refine(key, current.falsey());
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
        let key = (node.text_range(), node.kind().raw());
        if let Some(cached) = self.cached_expressions.get(&key) {
            return cached.clone();
        }
        if self.expression_serial >= 65536 {
            env.unknown_symbols(true);
            return PhpType::Mixed;
        }
        self.expression_serial += 1;
        let serial = self.expression_serial;
        self.completed_abrupt.remove(&key);
        self.chain_states.remove(&key);
        self.operation_envs.remove(&key);
        self.depth += 1;
        let remembered = assertions::method_place_key(node)
            .is_some_and(|key| env.get(&key).is_some_and(|ty| !ty.is_mixed()));
        let ty = if self.depth > 400 {
            env.unknown_symbols(true);
            PhpType::Mixed
        } else {
            self.expr_inner(node, env)
        };
        self.depth -= 1;
        let ty = if ty == PhpType::Void
            && matches!(
                kind(node),
                Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
            ) {
            PhpType::Null
        } else {
            ty
        };
        if ty == PhpType::Never {
            self.expression_abrupt(node, env, serial);
        } else if self.unwind_depth > 0 && flow::may_throw(node) {
            let operation = self
                .operation_envs
                .get(&key)
                .cloned()
                .unwrap_or_else(|| Some(env.clone()));
            if let Some(env) = operation {
                self.abrupt.push(Edge {
                    outcome: Outcome::Throw(PhpType::Mixed),
                    env,
                });
            }
        }
        if ty != PhpType::Never
            && matches!(
                kind(node),
                Some(N::FuncCall | N::MethodCall | N::StaticCall)
            )
        {
            // `@phpstan-assert`/`@psalm-assert` hold once the call completed
            // normally; the throw edge above kept the pre-call environment.
            if !remembered {
                assertions::forget_after_call(node, env);
            }
            self.apply_call_assertions(node, env);
        } else if ty != PhpType::Never
            && !remembered
            && matches!(kind(node), Some(N::NullsafeMethodCall | N::NewExpr))
        {
            assertions::forget_after_call(node, env);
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
                env.refine(name, ty.clone());
            }
        }
        self.evaluated.insert(key, (serial, ty.clone()));
        self.record_type(key, ty.clone());
        ty
    }

    fn expr_inner(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        match kind(node) {
            Some(
                N::MethodCall
                | N::NullsafeMethodCall
                | N::PropertyFetch
                | N::NullsafePropertyFetch
                | N::ArrayDimFetch
                | N::StaticCall
                | N::StaticPropertyFetch
                | N::ClassConstFetch,
            ) => self.chain_expression(node, env),
            Some(N::TernaryExpr) => self.conditional_expression(node, env),
            Some(N::MatchExpr) => self.match_expression(node, env),
            _ => self.expr_inner_eager(node, env),
        }
    }

    fn expr_inner_eager(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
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
                let binding_type = self.read_variable(node, &name, env);
                if self.symbol_aliases && name != "this" {
                    return PhpType::Mixed;
                }
                if env.contains_key(&name) || binding_type == PhpType::Null {
                    return binding_type;
                }
                if name == "this" {
                    if self.this_disabled {
                        return PhpType::Mixed;
                    }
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
            N::VariableVariable => self.read_indirect_variable(node, env),
            N::ParenExpr => {
                let Some(inner) = parts.first() else {
                    return PhpType::Mixed;
                };
                let ty = self.expr(inner, env);
                if let Some(state) = self
                    .chain_states
                    .get(&(inner.text_range(), inner.kind().raw()))
                    .cloned()
                {
                    self.chain_states
                        .insert((node.text_range(), node.kind().raw()), state);
                }
                ty
            }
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
                        if self.expr(&e, env) == PhpType::Never {
                            return PhpType::Never;
                        }
                    }
                }
                PhpType::String
            }
            N::ShellExec => {
                for interpolation in node
                    .children()
                    .filter(|child| kind(child) == Some(N::StringInterpolation))
                {
                    for expression in exprs(&interpolation) {
                        if self.expr(&expression, env) == PhpType::Never {
                            return PhpType::Never;
                        }
                    }
                }
                PhpType::union([PhpType::String, PhpType::Null, PhpType::False])
            }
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
                if base == PhpType::Never {
                    return PhpType::Never;
                }
                let range = node.text_range();
                let captured = self.out.offset_receivers.get(&range).cloned().map_or_else(
                    || base.clone(),
                    |prior| PhpType::union([prior, base.clone()]),
                );
                self.out.offset_receivers.insert(range, captured);
                let key = if let Some(index) = parts.get(1) {
                    let ty = self.expr(index, env);
                    if ty == PhpType::Never {
                        return PhpType::Never;
                    }
                    super::types::array_key(&ty).or_else(|| string_literal_value(index))
                } else {
                    None
                };
                match &base {
                    PhpType::Null => PhpType::Null,
                    PhpType::Named { .. } => self
                        .db
                        .array_access_method(&base, "offsetGet")
                        .map(|method| method.ty.erase_templates())
                        .filter(PhpType::is_known)
                        .or_else(|| self.method_type(&base, "offsetGet"))
                        .unwrap_or(PhpType::Mixed),
                    _ => runtime_array_element(&base, key.as_deref()),
                }
            }
            N::PropertyFetch | N::NullsafePropertyFetch => {
                let mut c = node.children();
                let Some(obj) = c.next() else {
                    return PhpType::Mixed;
                };
                let obj_ty = self.expr(&obj, env);
                if obj_ty == PhpType::Never {
                    return PhpType::Never;
                }
                let member = c.next();
                if let Some(key) = place_key(node) {
                    if let Some(t) = env.get(&key) {
                        return t.clone();
                    }
                }
                env.invalidate_exposed();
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
                            if self.expr(m, env) == PhpType::Never {
                                return PhpType::Never;
                            }
                        }
                        PhpType::Mixed
                    }
                };
                if obj_ty == PhpType::Null {
                    return PhpType::Null;
                }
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
                if class_ty == PhpType::Never {
                    return PhpType::Never;
                }
                let Some(member) = c.next() else {
                    return PhpType::Mixed;
                };
                let name = if let Some(name) = var_name(&member) {
                    name
                } else {
                    if self.expr(&member, env) == PhpType::Never {
                        return PhpType::Never;
                    }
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
                if class_ty == PhpType::Never {
                    return PhpType::Never;
                }
                let Some(member) = c.next() else {
                    return PhpType::Mixed;
                };
                if kind(&member) != Some(N::Identifier) {
                    if self.expr(&member, env) == PhpType::Never {
                        return PhpType::Never;
                    }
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
                if obj_ty == PhpType::Never {
                    return PhpType::Never;
                }
                let member = c.next();
                if let Some(member) = member
                    .as_ref()
                    .filter(|member| kind(member) != Some(N::Identifier))
                {
                    if self.expr(member, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                let arg_types = self.arg_types(node, env);
                if arg_types.contains(&PhpType::Never) {
                    return PhpType::Never;
                }
                env.invalidate_exposed();
                let ty = match member.as_ref().filter(|m| kind(m) == Some(N::Identifier)) {
                    Some(m) => {
                        let name = m.text().to_string();
                        let receiver = obj_ty.without_null();
                        let literal = first_arg_literal(node);
                        let called =
                            super::meta::Called::Method(receiver.clone(), name.trim().into());
                        if let Some(member) =
                            self.db.member(&receiver, MemberKind::Method, name.trim())
                        {
                            env.invalidate_exposed();
                            if let Some(method) = &member.method {
                                env.invalidate_contained_references(node);
                                self.invalidate_argument_references(node, &method.params, env);
                            }
                            if self.declared_no_return(&member.location, &called) {
                                return PhpType::Never;
                            }
                        }
                        if self
                            .db
                            .member(&receiver, MemberKind::Method, name.trim())
                            .is_none()
                        {
                            self.invalidate_unknown_arguments(node, env);
                        }
                        match self
                            .db
                            .extension_call_type_at(
                                &Callee::Method {
                                    receiver: &receiver,
                                    name: name.trim(),
                                },
                                literal.as_deref(),
                                &arg_types,
                                node,
                            )
                            .or_else(|| self.meta_override(node, called, &arg_types))
                        {
                            Some(t) => t,
                            None => self.call_member(&receiver, name.trim(), &arg_types, node, env),
                        }
                    }
                    None => {
                        self.invalidate_unknown_arguments(node, env);
                        PhpType::Mixed
                    }
                };
                // A result remembered from an assertion or comparison.
                let ty = assertions::method_place_key(node)
                    .and_then(|key| env.get(&key).filter(|ty| !ty.is_mixed()).cloned())
                    .unwrap_or(ty);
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
                if class_ty == PhpType::Never {
                    return PhpType::Never;
                }
                let member = c.next();
                if let Some(member) = member
                    .as_ref()
                    .filter(|member| kind(member) != Some(N::Identifier))
                {
                    if self.expr(member, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                let arg_types = self.arg_types(node, env);
                if arg_types.contains(&PhpType::Never) {
                    return PhpType::Never;
                }
                match member.as_ref().filter(|m| kind(m) == Some(N::Identifier)) {
                    Some(m) => {
                        let name = m.text().to_string();
                        let literal = first_arg_literal(node);
                        let called =
                            super::meta::Called::Method(class_ty.clone(), name.trim().into());
                        if let Some(member) =
                            self.db.member(&class_ty, MemberKind::Method, name.trim())
                        {
                            env.invalidate_exposed();
                            if let Some(method) = &member.method {
                                env.invalidate_contained_references(node);
                                self.invalidate_argument_references(node, &method.params, env);
                            }
                            if self.declared_no_return(&member.location, &called) {
                                return PhpType::Never;
                            }
                        }
                        if self
                            .db
                            .member(&class_ty, MemberKind::Method, name.trim())
                            .is_none()
                        {
                            self.invalidate_unknown_arguments(node, env);
                        }
                        match self
                            .db
                            .extension_call_type_at(
                                &Callee::Method {
                                    receiver: &class_ty,
                                    name: name.trim(),
                                },
                                literal.as_deref(),
                                &arg_types,
                                node,
                            )
                            .or_else(|| self.meta_override(node, called, &arg_types))
                        {
                            Some(t) => t,
                            None => self.call_member(&class_ty, name.trim(), &arg_types, node, env),
                        }
                    }
                    None => {
                        self.invalidate_unknown_arguments(node, env);
                        PhpType::Mixed
                    }
                }
            }
            N::NewExpr => {
                if let Some(anon) = node
                    .children()
                    .find(|child| kind(child) == Some(N::AnonymousClass))
                {
                    let arguments = self.arg_types(&anon, env);
                    if arguments.contains(&PhpType::Never) {
                        return PhpType::Never;
                    }
                    env.invalidate_exposed();
                    let ty = self
                        .path
                        .as_deref()
                        .and_then(|path| self.db.anonymous_type_at(path, anon.text_range()))
                        .unwrap_or(PhpType::Object);
                    if let Some(constructor) =
                        self.db.member(&ty, MemberKind::Method, "__construct")
                    {
                        if let Some(method) = &constructor.method {
                            env.invalidate_contained_references(&anon);
                            self.invalidate_argument_references(&anon, &method.params, env);
                        }
                        if self.declared_no_return(
                            &constructor.location,
                            &super::meta::Called::Method(ty.clone(), "__construct".into()),
                        ) {
                            return PhpType::Never;
                        }
                    } else {
                        self.invalidate_unknown_arguments(&anon, env);
                    }
                    return ty;
                }
                let Some(class) = node.first_child() else {
                    return PhpType::Object;
                };
                let ty = if kind(&class) == Some(N::Name) {
                    self.class_name_type(&class)
                } else {
                    match self.expr(&class, env) {
                        PhpType::Never => return PhpType::Never,
                        PhpType::ClassString(Some(ty)) => *ty,
                        ty @ (PhpType::AnonymousClass(_) | PhpType::Named { .. }) => ty,
                        _ => PhpType::Object,
                    }
                };
                let arguments = self.arg_types(node, env);
                if arguments.contains(&PhpType::Never) {
                    return PhpType::Never;
                }
                env.invalidate_exposed();
                let mut ty = ty;
                if let Some(constructor) = self.db.member(&ty, MemberKind::Method, "__construct") {
                    if let Some(method) = &constructor.method {
                        env.invalidate_contained_references(node);
                        self.invalidate_argument_references(node, &method.params, env);
                        ty = constructor_instance(ty, &constructor, node, &arguments);
                    }
                    if self.declared_no_return(
                        &constructor.location,
                        &super::meta::Called::Method(ty.clone(), "__construct".into()),
                    ) {
                        return PhpType::Never;
                    }
                } else if ty
                    .class_names()
                    .iter()
                    .any(|name| self.db.class(name).is_none())
                {
                    self.invalidate_unknown_arguments(node, env);
                }
                ty
            }
            N::CloneExpr => parts.first().map_or(PhpType::Object, |p| self.expr(p, env)),
            N::InstanceofExpr => {
                let mut children = node.children();
                if let Some(subject) = children.next() {
                    if self.expr(&subject, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                if let Some(class) = children.next() {
                    if self.class_part(&class, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                PhpType::Bool
            }
            N::BinaryExpr => self.binary(node, &parts, env),
            N::PrefixExpr => {
                let op = first_token(node).and_then(|t| t.kind().token());
                let serial = self.expression_serial;
                let operand = parts.first().map_or(PhpType::Mixed, |p| self.expr(p, env));
                if operand == PhpType::Never {
                    return PhpType::Never;
                }
                match op {
                    Some(T::Bang) => PhpType::Bool,
                    Some(T::Inc | T::Dec) => {
                        let updated =
                            scalar_inference::increment_type(&operand, op == Some(T::Dec));
                        if let Some(target) = parts.first() {
                            if !self.write_evaluated(target, updated.clone(), env, serial) {
                                self.completed_abrupt
                                    .insert((node.text_range(), node.kind().raw()));
                                return PhpType::Never;
                            }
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
                let serial = self.expression_serial;
                let operand = self.expr(target, env);
                if operand == PhpType::Never {
                    return PhpType::Never;
                }
                let operator = node
                    .children_with_tokens()
                    .filter_map(|child| child.into_token())
                    .find_map(|token| match token.kind().token() {
                        Some(T::Inc) => Some(false),
                        Some(T::Dec) => Some(true),
                        _ => None,
                    });
                if let Some(decrement) = operator {
                    if !self.write_evaluated(
                        target,
                        scalar_inference::increment_type(&operand, decrement),
                        env,
                        serial,
                    ) {
                        self.completed_abrupt
                            .insert((node.text_range(), node.kind().raw()));
                        return PhpType::Never;
                    }
                }
                operand
            }
            N::CastExpr => {
                if let Some(p) = parts.first() {
                    if self.expr(p, env) == PhpType::Never {
                        return PhpType::Never;
                    }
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
            N::ThrowExpr | N::ExitExpr => {
                for p in &parts {
                    if self.expr(p, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                if self.arg_types(node, env).contains(&PhpType::Never) {
                    return PhpType::Never;
                }
                PhpType::Never
            }
            N::YieldExpr | N::YieldFromExpr | N::IncludeExpr | N::EvalExpr => {
                for p in &parts {
                    if self.expr(p, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                if self.arg_types(node, env).contains(&PhpType::Never) {
                    return PhpType::Never;
                }
                if matches!(k, N::IncludeExpr | N::EvalExpr) {
                    env.unknown_symbols(true);
                    env.unknown_binding();
                }
                PhpType::Mixed
            }
            N::PrintExpr => {
                for p in &parts {
                    if self.expr(p, env) == PhpType::Never {
                        return PhpType::Never;
                    }
                }
                PhpType::Int
            }
            N::IssetExpr | N::EmptyExpr => self.isset_expression(node, env),
            _ => PhpType::Mixed,
        }
    }

    fn array(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let mut facts = super::types::ArrayFacts::empty();
        for item in node.children().filter(|c| kind(c) == Some(N::ArrayItem)) {
            let parts = exprs(&item);
            let reference = tok(&item, T::AmpersandFollowedByVarOrVararg)
                || tok(&item, T::AmpersandNotFollowedByVarOrVararg);
            if tok(&item, T::DoubleArrow) && parts.len() == 2 {
                let key = self.expr(&parts[0], env);
                if key == PhpType::Never {
                    return PhpType::Never;
                }
                let value = self.expr(&parts[1], env);
                if value == PhpType::Never {
                    return PhpType::Never;
                }
                facts = facts.write(Some(&key), value);
            } else if let Some(value) = parts.first() {
                let value = self.expr(value, env);
                if value == PhpType::Never {
                    return PhpType::Never;
                }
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
            // Forming a reference happens after evaluating its place. Preserve
            // the actual receiver facts, but widen subsequent reads as before.
            if reference {
                env.unknown_binding();
                if let Some(name) = parts.last().and_then(var_name) {
                    env.expose(name);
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
        if let Some(
            operator @ (T::BooleanAnd | T::LogicalAnd | T::BooleanOr | T::LogicalOr | T::Coalesce),
        ) = op
        {
            return self.lazy_binary(node, a, b, operator, env);
        }
        if expression_flow::order_sensitive(a, b) {
            if self.ambiguous_depth >= 2 {
                *env = flow::widen(std::mem::take(env));
                return PhpType::Mixed;
            }
            self.ambiguous_depth += 1;
            let mut exits = Vec::new();
            let mut results = Vec::new();
            for reverse in [false, true] {
                let mut branch = env.clone();
                let (first, second) = if reverse { (b, a) } else { (a, b) };
                let first_type = self.expr(first, &mut branch);
                if first_type == PhpType::Never {
                    continue;
                }
                let second_type = self.expr(second, &mut branch);
                if second_type == PhpType::Never {
                    continue;
                }
                let (lhs, rhs) = if reverse {
                    (second_type, first_type)
                } else {
                    (first_type, second_type)
                };
                results.push(Self::binary_result(op, lhs, rhs));
                exits.push(Some(branch));
            }
            self.ambiguous_depth -= 1;
            if let Some(normal) = merge(exits) {
                *env = normal;
            }
            return PhpType::union(results);
        }
        let lhs = self.expr(a, env);
        if lhs == PhpType::Never {
            return PhpType::Never;
        }
        let rhs = self.expr(b, env);
        if rhs == PhpType::Never {
            return PhpType::Never;
        }
        Self::binary_result(op, lhs, rhs)
    }
    fn binary_result(op: Option<T>, lhs: PhpType, rhs: PhpType) -> PhpType {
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
            // Two literal operands decide `===`/`!==` statically.
            if let Some(equal) = matches!(operator, T::IsIdentical | T::IsNotIdentical)
                .then(|| expression_flow::strict_equal(&lhs, &rhs))
                .flatten()
            {
                return if equal == (operator == T::IsIdentical) {
                    PhpType::True
                } else {
                    PhpType::False
                };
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
        if let (Some(target), Some(value)) = (parts.first(), parts.get(1)) {
            let coalesce = ast::AssignExpr::cast(node.clone())
                .and_then(|assignment| assignment.op())
                .is_some_and(|operator| operator.kind().token() == Some(T::CoalesceEqual));
            if !coalesce
                && matches!(kind(target), Some(N::ArrayDimFetch | N::VariableVariable))
                && expression_flow::order_sensitive(target, value)
            {
                if self.ambiguous_depth >= 2 {
                    *env = flow::widen(std::mem::take(env));
                    return PhpType::Mixed;
                }
                self.ambiguous_depth += 1;
                let mut exits = Vec::new();
                let mut types = Vec::new();
                for reverse in [false, true] {
                    let mut normal = env.clone();
                    let ty = self.assign_ordered(node, parts, &mut normal, reverse);
                    if ty != PhpType::Never {
                        types.push(ty);
                        exits.push(Some(normal));
                    }
                }
                self.ambiguous_depth -= 1;
                if let Some(normal) = merge(exits) {
                    *env = normal;
                }
                return PhpType::union(types);
            }
        }
        self.assign_ordered(node, parts, env, false)
    }
    fn assign_ordered(
        &mut self,
        node: &PhpSyntaxNode,
        parts: &[PhpSyntaxNode],
        env: &mut Env,
        rhs_first: bool,
    ) -> PhpType {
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
        if op == Some(T::CoalesceEqual) {
            return self.coalesce_assign(node, target, value, env);
        }
        let mut cache = Vec::new();
        let rhs = if rhs_first {
            let ty = self.expr(value, env);
            if ty == PhpType::Never {
                return PhpType::Never;
            }
            Some(ty)
        } else {
            None
        };
        if !self.prepare_target(target, env, &mut cache) {
            for key in cache {
                self.cached_expressions.remove(&key);
            }
            self.completed_abrupt
                .insert((node.text_range(), node.kind().raw()));
            return PhpType::Never;
        }
        let current = if op != Some(T::Eq) && op.is_some() {
            let ty = self.target_type(target, env);
            if ty == PhpType::Never {
                for key in cache {
                    self.cached_expressions.remove(&key);
                }
                self.completed_abrupt
                    .insert((node.text_range(), node.kind().raw()));
                return PhpType::Never;
            }
            Some(ty)
        } else {
            None
        };
        let value_ty = rhs.unwrap_or_else(|| self.expr(value, env));
        if value_ty == PhpType::Never {
            for key in cache {
                self.cached_expressions.remove(&key);
            }
            return PhpType::Never;
        }
        if ast::AssignExpr::cast(node.clone()).is_some_and(|assignment| assignment.by_ref()) {
            if let (Some(lefts), Some(rights)) = (
                self.variable_places(target, env),
                self.variable_places(value, env),
            ) {
                for left in &lefts {
                    self.variable_event(
                        target,
                        left.root.clone(),
                        VariableAccessKind::Write,
                        env.definition(&left.root),
                    );
                }
                if lefts.len().saturating_mul(rights.len()) <= 256 {
                    let before = env.clone();
                    let mut branches = Vec::new();
                    for left in lefts {
                        for right in &rights {
                            let mut branch = before.clone();
                            branch.bind(left.clone(), right.clone());
                            branches.push(Some(branch));
                        }
                    }
                    if let Some(joined) = merge(branches) {
                        *env = joined;
                    }
                } else {
                    env.unknown_symbols(false);
                    env.unknown_binding();
                }
            } else {
                env.unknown_binding();
                if kind(target) == Some(N::VariableVariable) {
                    self.write_indirect(target, &PhpType::Mixed, env);
                } else if let Some(name) = var_name(target) {
                    env.declare(name, PhpType::Mixed);
                }
            }
            for key in cache {
                self.cached_expressions.remove(&key);
            }
            let ty = references::place(target)
                .map(|place| env.reference_value(&place))
                .unwrap_or(PhpType::Mixed);
            self.record_type((target.text_range(), target.kind().raw()), ty.clone());
            self.record_type((value.text_range(), value.kind().raw()), ty.clone());
            return references::place(target)
                .map(|place| env.reference_value(&place))
                .unwrap_or(PhpType::Mixed);
        }
        if op == Some(T::Eq) {
            if let (Some(target_place), Some(source_place)) =
                (references::place(target), references::place(value))
            {
                if env.same_cell(&target_place, &source_place) {
                    for key in cache {
                        self.cached_expressions.remove(&key);
                    }
                    self.record_type((target.text_range(), target.kind().raw()), value_ty.clone());
                    return value_ty;
                }
                if !env.nested_references(&source_place).is_empty() {
                    env.unknown_binding();
                }
            }
        }
        let ty = match op {
            Some(T::Eq) | None => value_ty,
            Some(T::ConcatEqual) => PhpType::String,
            Some(T::CoalesceEqual) => {
                let current = current.clone().unwrap_or(PhpType::Mixed);
                PhpType::union([current.without_null(), value_ty])
            }
            Some(T::PlusEqual | T::MinusEqual | T::MulEqual | T::PowEqual) => {
                let current = current.clone().unwrap_or(PhpType::Mixed);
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
                let current = current.clone().unwrap_or(PhpType::Mixed);
                scalar_inference::float_arithmetic(&current, &value_ty, T::Slash)
                    .unwrap_or_else(|| PhpType::union([PhpType::Int, PhpType::Float]))
            }
            Some(_) => PhpType::Int,
        };
        let written = self.assign_to(target, ty.clone(), env);
        for key in cache {
            self.cached_expressions.remove(&key);
        }
        if !written {
            self.completed_abrupt
                .insert((node.text_range(), node.kind().raw()));
            return PhpType::Never;
        }
        ty
    }

    fn target_type(&mut self, target: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        if let Some(name) = var_name(target) {
            return self.read_variable(target, &name, env);
        }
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
    fn assign_to(&mut self, target: &PhpSyntaxNode, ty: PhpType, env: &mut Env) -> bool {
        let range_kind = (target.text_range(), target.kind().raw());
        match kind(target) {
            Some(N::Variable) => {
                if let Some(name) = var_name(target) {
                    self.variable_event(
                        target,
                        name.clone(),
                        VariableAccessKind::Write,
                        env.definition(&name),
                    );
                    self.record_type(range_kind, ty.clone());
                    env.replace(name.clone(), ty);
                    if let Some(origin) = assertions::callable_origin_of(target) {
                        env.set_callable_origin(name, origin);
                    }
                }
            }
            Some(N::VariableVariable) => {
                self.record_type(range_kind, ty.clone());
                return self.write_indirect(target, &ty, env);
            }
            Some(N::ArrayDimFetch) => {
                // ArrayAccess writes invoke a method on the existing object;
                // they do not replace the receiver with an array or Mixed.
                if self
                    .out
                    .offset_receivers
                    .get(&target.text_range())
                    .is_some_and(|receiver| {
                        self.db.array_access_method(receiver, "offsetSet").is_some()
                    })
                {
                    self.record_type(range_kind, ty);
                    return true;
                }
                if let Some(places) = self.variable_places(target, env) {
                    let before = env.clone();
                    let mut branches = Vec::new();
                    for place in places {
                        self.variable_event(
                            target,
                            place.root.clone(),
                            VariableAccessKind::Write,
                            before.definition(&place.root),
                        );
                        let mut branch = before.clone();
                        branch.write_place(&place, ty.clone());
                        branches.push(Some(branch));
                    }
                    if let Some(joined) = merge(branches) {
                        *env = joined;
                    }
                    self.record_type(range_kind, ty);
                    return true;
                }
                if let Some(place) = references::place(target) {
                    if place.root == "GLOBALS" {
                        env.unknown_binding();
                    }
                    env.write_place(&place, ty.clone());
                    self.record_type(range_kind, ty);
                    return true;
                }
                let parts = exprs(target);
                if let Some(base) = parts.first() {
                    if let Some(key) = place_key(base) {
                        let current = env.get(&key).cloned().unwrap_or(PhpType::Mixed);
                        let elem_key = parts.get(1).map(|k| self.expr(k, env));
                        if elem_key.as_ref() == Some(&PhpType::Never) {
                            return false;
                        }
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
                        if elem_key.as_ref() == Some(&PhpType::Never) {
                            return false;
                        }
                        let current = if matches!(current, PhpType::Mixed | PhpType::Null) {
                            super::types::ArrayFacts::empty().into_type()
                        } else {
                            current
                        };
                        if let Some(facts) = current.collection_view() {
                            if !self.assign_to(
                                base,
                                facts.write(elem_key.as_ref(), ty).into_type(),
                                env,
                            ) {
                                return false;
                            }
                        }
                    } else {
                        if self.expr(base, env) == PhpType::Never {
                            return false;
                        }
                    }
                }
            }
            Some(N::PropertyFetch | N::NullsafePropertyFetch) => {
                let mut scratch = env.clone();
                if self.expr(target, &mut scratch) == PhpType::Never {
                    return false;
                }
                if let Some(key) = place_key(target) {
                    let root = key.split("->").next().unwrap_or_default().to_owned();
                    assertions::forget_method_results(env, Some(&root));
                    env.insert(key, ty);
                }
            }
            Some(N::ArrayExpr | N::ListExpr) => {
                for item in target.children().filter(|c| kind(c) == Some(N::ArrayItem)) {
                    let parts = exprs(&item);
                    if tok(&item, T::AmpersandFollowedByVarOrVararg)
                        || tok(&item, T::AmpersandNotFollowedByVarOrVararg)
                    {
                        env.unknown_binding();
                    }
                    let keyed = tok(&item, T::DoubleArrow);
                    let (key, value) = if keyed {
                        (
                            if let Some(key) = parts.first() {
                                let ty = self.expr(key, env);
                                if ty == PhpType::Never {
                                    return false;
                                }
                                super::types::array_key(&ty).or_else(|| string_literal_value(key))
                            } else {
                                None
                            },
                            parts.get(1),
                        )
                    } else {
                        (None, parts.first())
                    };
                    if let Some(v) = value {
                        let elem = ty.element(key.as_deref());
                        let mut cache = Vec::new();
                        let prepared = self.prepare_target(v, env, &mut cache);
                        let written = prepared && self.assign_to(v, elem, env);
                        for key in cache {
                            self.cached_expressions.remove(&key);
                        }
                        if !written {
                            return false;
                        }
                    }
                }
            }
            _ => {
                if matches!(
                    kind(target),
                    Some(N::VariableVariable | N::StaticPropertyFetch)
                ) {
                    env.unknown_binding();
                }
                let mut scratch = env.clone();
                if self.expr(target, &mut scratch) == PhpType::Never {
                    return false;
                }
            }
        }
        true
    }

    fn arg_types(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> Vec<PhpType> {
        let Some(list) = node.children().find(|c| kind(c) == Some(N::ArgList)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for a in list.children().filter(|c| kind(c) == Some(N::Arg)) {
            match exprs(&a).into_iter().next() {
                Some(e) => {
                    let reference = self.argument_is_reference(node, &a);
                    let ty = if reference {
                        let mut cache = Vec::new();
                        if !self.prepare_target(&e, env, &mut cache) {
                            PhpType::Never
                        } else {
                            self.materialize_reference(&e, env);
                            let ty = if let Some(places) = self.variable_places(&e, env) {
                                PhpType::union(
                                    places.iter().map(|place| env.reference_value(place)),
                                )
                            } else {
                                self.expr(&e, env)
                            };
                            self.record_type((e.text_range(), e.kind().raw()), ty.clone());
                            for key in cache {
                                self.cached_expressions.remove(&key);
                            }
                            ty
                        }
                    } else {
                        self.expr(&e, env)
                    };
                    let terminal = ty == PhpType::Never;
                    out.push(ty);
                    if terminal {
                        break;
                    }
                }
                None => out.push(PhpType::Mixed),
            }
        }
        out
    }

    fn func_call(&mut self, node: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        let Some(callee) = node.first_child() else {
            return PhpType::Mixed;
        };
        let callable = if kind(&callee) != Some(N::Name) {
            let ty = self.expr(&callee, env);
            if ty == PhpType::Never {
                return PhpType::Never;
            }
            Some(ty)
        } else {
            None
        };
        let mut arg_types = self.arg_types(node, env);
        if arg_types.contains(&PhpType::Never) {
            return PhpType::Never;
        }
        env.invalidate_exposed();
        if let Some(ty) = callable {
            return match &ty {
                PhpType::CallableSignature(_) | PhpType::Union(_) => {
                    env.invalidate_contained_references(node);
                    self.invalidate_callable_references(&ty, node, env);
                    self.invoke_callable(&ty, node, &arg_types)
                }
                PhpType::AnonymousClass(_) | PhpType::Named { .. } => {
                    self.call_member(&ty, "__invoke", &arg_types, node, env)
                }
                _ => {
                    self.invalidate_unknown_arguments(node, env);
                    PhpType::Mixed
                }
            };
        }
        let text = name_text(&callee);
        let candidates = self
            .names
            .resolve_function_or_constant(&text, NameRole::Function);
        // Builtin summaries describe successful completion. Their normal-only
        // symbol/array writes must not become definite facts in a handler.
        // Arguments have already run, so retain their effects on both paths.
        let before_builtin = (self.unwind_depth > 0).then(|| env.clone());
        if let Some(ty) = self.array_call(node, &candidates, &arg_types, env) {
            self.builtin_exception_env(node, &candidates, before_builtin, env);
            return ty;
        }
        if let Some(ty) = self.symbol_call(node, &candidates, &arg_types, env) {
            self.builtin_exception_env(node, &candidates, before_builtin, env);
            return ty;
        }
        let literal = first_arg_literal(node);
        let Some(func) = self.db.first_function(&candidates) else {
            // These native predicates take values without changing the caller's
            // bindings. Their contracts remain available without runtime stubs.
            if candidates.last().is_some_and(|name| {
                let name = name.trim_start_matches('\\').to_ascii_lowercase();
                if name == "is_callable" {
                    // callable_name is an output cell; unpacking may supply it.
                    return node
                        .children()
                        .find_map(ast::ArgList::cast)
                        .is_some_and(|list| {
                            list.args().enumerate().all(|(index, argument)| {
                                !argument.is_spread()
                                    && match argument.name() {
                                        Some(name) => name.name() != "callable_name",
                                        None => index < 2,
                                    }
                            })
                        });
                }
                matches!(
                    name.as_str(),
                    "is_null"
                        | "is_string"
                        | "is_int"
                        | "is_integer"
                        | "is_long"
                        | "is_float"
                        | "is_double"
                        | "is_bool"
                        | "is_array"
                        | "is_object"
                        | "is_numeric"
                        | "is_iterable"
                        | "is_resource"
                )
            }) {
                return PhpType::Bool;
            }
            self.invalidate_unknown_arguments(node, env);
            // Functions the extensions know without a declaration.
            return candidates
                .iter()
                .find_map(|c| {
                    self.db.extension_call_type_at(
                        &Callee::Function(c.trim_start_matches('\\')),
                        literal.as_deref(),
                        &arg_types,
                        node,
                    )
                })
                .unwrap_or(PhpType::Mixed);
        };
        env.invalidate_contained_references(node);
        self.invalidate_argument_references(node, &func.params, env);
        if self.declared_no_return(
            &func.location,
            &super::meta::Called::Function(func.fqn.clone()),
        ) {
            return PhpType::Never;
        }
        if let Some(t) = self.db.extension_call_type_at(
            &Callee::Function(func.fqn.trim_start_matches('\\')),
            literal.as_deref(),
            &arg_types,
            node,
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
        self.inferred_function_return(&func.location, None, None)
    }

    /// The return type `.reference-ide.meta.php` `override()` gives `call`.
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
        env.invalidate_exposed();
        let Some(member) = self.db.member(receiver, MemberKind::Method, name) else {
            self.invalidate_unknown_arguments(call, env);
            // `__call` / `__callStatic` answer unknown methods.
            return PhpType::Mixed;
        };
        let Some(method) = &member.method else {
            return member.ty;
        };
        env.invalidate_contained_references(call);
        self.invalidate_argument_references(call, &method.params, env);
        if self.declared_no_return(
            &method.location,
            &super::meta::Called::Method(receiver.clone(), name.into()),
        ) {
            return PhpType::Never;
        }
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
        let anonymous_receiver = matches!(receiver, PhpType::AnonymousClass(_)).then_some(receiver);
        let lexical = if member.class.kind == super::model::ClassKind::Trait {
            anonymous_receiver
                .and_then(|ty| {
                    if let PhpType::AnonymousClass(id) = ty {
                        self.db.anonymous_class(id)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| member.class.clone())
        } else {
            member.class.clone()
        };
        self.inferred_function_return(&method.location, Some(lexical), anonymous_receiver)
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
        receiver: Option<&PhpType>,
    ) -> PhpType {
        if self.infer_calls == 0 {
            return PhpType::Mixed;
        }
        // Memoised per database revision: a loop fixed point asks for the
        // same callee's return many times over.
        let key = super::db::InferredReturnKey {
            location: location.clone(),
            class: class.as_ref().map(|c| c.fqn.clone()),
            receiver: receiver.cloned(),
            depth: self.infer_calls,
            source_aware: self.path.is_some(),
        };
        if let Some(ty) = self.db.inferred_return(&key) {
            return ty;
        }
        let stamp = self.db.inference_stamp();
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
        if self.path.is_some() {
            inner = inner.with_path(&location.path);
        }
        inner.infer_calls = self.infer_calls - 1;
        let mut environment = Env::default();
        if let Some(receiver) = receiver {
            environment.insert("this".into(), receiver.clone());
        }
        let ty = inner.function(&func, environment);
        self.db.remember_inferred_return(stamp, key, &ty);
        ty
    }

    /// The class named by the class part of `X::…` (names, `self`,
    /// `static`, `parent`, or an expression holding an object or class string).
    fn class_part(&mut self, class: &PhpSyntaxNode, env: &mut Env) -> PhpType {
        match kind(class) {
            Some(N::Name) => self.class_name_type(class),
            _ => match self.expr(class, env) {
                PhpType::ClassString(Some(t)) => *t,
                t @ (PhpType::AnonymousClass(_)
                | PhpType::Named { .. }
                | PhpType::EnumCase { .. }
                | PhpType::Never) => t,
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
        if v.is_known()
            || (subject.class_names().is_empty() && !matches!(subject, PhpType::AnonymousClass(_)))
        {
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
                // The declaration order carries the key/value slots, whatever
                // the names (`TKey, TValue` in the stubs, `TKey, T` in
                // Doctrine, `TKey, TModel` in Eloquent).
                let slot = |index: usize| {
                    class
                        .templates
                        .get(index)
                        .and_then(|(name, _)| bindings.iter().find(|(n, _)| n == name))
                        .map(|(_, t)| t.clone())
                };
                if let (Some(k), Some(v)) = (slot(0), slot(1)) {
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

// Reading a proven absent runtime array slot yields null (and may warn). Type
// operators retain their separate invalid-index policy in PhpType::element.
fn runtime_array_element(ty: &PhpType, key: Option<&str>) -> PhpType {
    if let PhpType::Union(items) = ty {
        return PhpType::union(items.iter().map(|ty| runtime_array_element(ty, key)));
    }
    let missing = key.is_some_and(|key| match ty {
        PhpType::Shape(fields) => !fields.iter().any(|(name, _, _)| name == key),
        PhpType::Collection(facts) if facts.tail.is_none() => {
            matches!(facts.array.as_ref(), PhpType::Shape(fields) if !fields.iter().any(|(name, _, _)| name == key))
                || (facts.list == super::types::ArrayListness::List
                    && key.parse::<u64>().ok().is_some_and(|index| {
                        facts.max_len.is_some_and(|max| index >= max)
                    }))
        }
        _ => false,
    });
    if missing || *ty == PhpType::Null {
        PhpType::Null
    } else {
        ty.element(key)
    }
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

/// `new Box($value)` instantiates the class's own templates from the
/// constructor arguments (`Collection<TKey, TValue>` from `array<TKey, TValue>
/// $items`); omitted ones keep their defaults. Bare instantiations and
/// inherited constructors keep the receiver unparameterised.
fn constructor_instance(
    ty: PhpType,
    constructor: &super::db::MemberRef,
    call: &PhpSyntaxNode,
    args: &[PhpType],
) -> PhpType {
    let PhpType::Named {
        fqn,
        args: existing,
    } = &ty
    else {
        return ty;
    };
    let class = &constructor.class;
    if !existing.is_empty() || class.templates.is_empty() || !class.fqn.eq_ignore_ascii_case(fqn) {
        return ty;
    }
    let Some(declared) = class
        .methods
        .iter()
        .find(|method| method.name.eq_ignore_ascii_case("__construct"))
    else {
        return ty;
    };
    let names: Vec<String> = class
        .templates
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let bound = template_calls::call_bindings(&names, &declared.params, call, args);
    if bound.iter().all(|(_, ty)| !ty.is_known()) {
        return ty;
    }
    let defaults = phpdoc::bind_template_arguments(&class.templates, &[]);
    let args = names
        .iter()
        .map(|name| {
            bound
                .iter()
                .find(|(bound, ty)| bound == name && ty.is_known())
                .or_else(|| defaults.iter().find(|(default, _)| default == name))
                .map_or(PhpType::Mixed, |(_, ty)| ty.clone())
        })
        .collect();
    PhpType::Named {
        fqn: fqn.clone(),
        args,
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
            (PhpType::Iterable { key: pk, value: pv }, arg)
                if arg.collection_view().is_some() || matches!(arg, PhpType::Iterable { .. }) =>
            {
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
                // `T|null` strips the null; a plain `null` argument against a
                // union without its own `null` member (`T|(Closure(): T)`)
                // binds `T` itself, as a `$default = null` parameter does.
                let bare_null = matches!(arg, PhpType::Null)
                    && !items.iter().any(|p| matches!(p, PhpType::Null));
                for p in items {
                    match p {
                        PhpType::Template(_) | PhpType::ClassString(_) => {
                            let actual = if bare_null {
                                arg.clone()
                            } else {
                                arg.without_null()
                            };
                            if actual != PhpType::Never {
                                bind(p, &actual, out);
                            }
                        }
                        // `(callable(V): TKey)|string`, `Box<T>|null`: the
                        // member shaped like the argument carries its bindings.
                        PhpType::CallableSignature(_) if arg.callable_signature().is_some() => {
                            bind(p, arg, out);
                        }
                        PhpType::Named { fqn, .. } if matches!(arg, PhpType::Named { fqn: actual, .. } if actual.eq_ignore_ascii_case(fqn)) =>
                        {
                            bind(p, arg, out);
                        }
                        PhpType::Array { .. } | PhpType::Iterable { .. }
                            if arg.collection_view().is_some() =>
                        {
                            bind(p, arg, out);
                        }
                        _ => {}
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
#[path = "vendor_collection_tests.rs"]
mod vendor_collection_tests;

#[cfg(test)]
#[path = "callable_tests.rs"]
mod callable_tests;

fn static_function(function: &FunctionLike) -> bool {
    match function {
        FunctionLike::MethodDecl(method) => method
            .modifiers()
            .is_some_and(|modifiers| modifiers.has(ast::Modifier::Static)),
        FunctionLike::Closure(closure) => closure.is_static(),
        FunctionLike::ArrowFunction(arrow) => arrow.is_static(),
        _ => false,
    }
}

#[cfg(test)]
#[path = "infer_function_context_tests.rs"]
mod function_context_tests;
