//! Native PHP inspections (roadmap §2.6 "Undefined symbols", "Type
//! compatibility", "Declaration & OOP rules", "Control flow & probable
//! bugs", "Unused code"), on the PHP CST and the semantic model of
//! `rustphp_semantic::php`.
//!
//! [`inspect`] analyses one file through a [`PhpDb`] (the project index with
//! the runtime stubs in the IDE) and returns [`Problem`]s with the codes of
//! [`registry::PHP_REGISTRY`]; the caller applies the inspection profile
//! ([`crate::inspections::infrastructure::Policy::apply`]).
//!
//! The checks prefer silence over guesses: a receiver whose type is not
//! fully known, a function using `extract()`/`$$var`/`include`, a call with
//! spread or named arguments, are not judged.

pub mod composer;
mod doc;
mod generic_variance;
mod immutable;
pub mod injections;
pub mod intentions;
mod labels;
mod level;
mod meta_editor;
mod metadata;
mod namespaces;
mod probable_bugs;
pub mod project;
pub mod project_unused;
pub mod project_unused_capture;
pub mod registry;
mod security;
mod signature;
mod smells;
mod style;
mod type_check;
pub mod unwrap;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rustphp_core::{Diagnostic, Severity, TextRange, TextSize};
use rustphp_semantic::php::infer::{Analyzer, BodyTypes, Env};
use rustphp_semantic::php::model::{ClassInfo, ClassKind, Visibility};
use rustphp_semantic::php::names::{NameContext, NameRole};
use rustphp_semantic::php::{MemberKind, PhpDb, PhpType};
use rustphp_syntax::php::ast::{
    self, ClassLike, Expr, FunctionLike, Member, Modifier, PhpAstNode, Stmt,
};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

use crate::inspections::{Problem, QuickFix};
use registry::*;

pub use level::{SWITCH_LEVEL_PREFIX, SWITCH_LEVEL_SUFFIX};

/// Project facts the inspections depend on.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The project's PHP language level (`(8, 1)`); `None`: the newest.
    pub level: Option<(u8, u8)>,
    /// The `composer.json` the file belongs to.
    pub composer: Option<Arc<composer::ComposerFacts>>,
    /// PSR-4 prefixes of the project's Sources/Test Sources roots ("Edit
    /// Properties"), used with Composer's: (namespace prefix, directory).
    pub root_prefixes: Vec<(String, std::path::PathBuf)>,
    /// Absolute unchecked exception bases; None preserves the built-in defaults,
    /// while Some(empty) checks every exception class.
    pub unchecked_exceptions: Option<Vec<String>>,
    /// Maximum call edges contributing @throws; None uses the persisted default,
    /// zero retains direct throw checks only. Independent hard graph bounds apply.
    pub throws_depth: Option<u32>,
    /// One analysis task's cooperative cancellation, never cached with project settings.
    pub cancellation: Option<rustphp_core::CancellationToken>,
}

impl Options {
    pub fn exception_call_depth(&self) -> u8 {
        self.throws_depth
            .unwrap_or(rustphp_settings::DEFAULT_PHPDOC_THROWS_DEPTH)
            .min(rustphp_settings::MAX_PHPDOC_THROWS_DEPTH) as u8
    }

    fn cancelled(&self) -> bool {
        self.cancellation
            .as_ref()
            .is_some_and(|token| token.is_cancelled())
    }

    fn unchecked_exception(&self, db: &PhpDb, fqn: &str) -> bool {
        use rustphp_semantic::php::exceptions::{is_unchecked, DEFAULT_UNCHECKED};
        match &self.unchecked_exceptions {
            Some(classes) => is_unchecked(db, fqn, classes.iter().map(String::as_str)),
            None => is_unchecked(db, fqn, DEFAULT_UNCHECKED.iter().copied()),
        }
    }

    /// The language level to judge features against.
    pub fn level(&self) -> (u8, u8) {
        self.level.unwrap_or(level::NEWEST)
    }
}

/// Inspects `path` (its text comes from the database: the open editor's
/// buffer through [`PhpDb::set_overlay`], else the file).
pub fn inspect(db: &PhpDb, path: &Path) -> Vec<Problem> {
    inspect_with(db, path, &Options::default())
}

/// [`inspect`] with the project's language level and Composer facts.
pub fn inspect_with(db: &PhpDb, path: &Path, options: &Options) -> Vec<Problem> {
    if options.cancelled() {
        return Vec::new();
    }
    let Some(parse) = db.parse(path) else {
        return Vec::new();
    };
    let root = parse.syntax_node();
    if rustphp_semantic::php::meta::is_meta_file(path) {
        return meta_editor::inspect(&root);
    }
    let text = db.text(path).unwrap_or_default();
    let mut cx = Cx {
        db,
        path,
        root: root.clone(),
        text: &text,
        problems: Vec::new(),
        names: HashMap::new(),
        units: HashMap::new(),
        options,
        signatures: HashMap::new(),
        throws: Default::default(),
    };
    cx.run();
    let mut problems = cx.problems;
    problems.sort_by_key(|p| (p.diagnostic.range.start(), p.diagnostic.code.clone()));
    problems.dedup_by(|a, b| {
        a.diagnostic.range == b.diagnostic.range && a.diagnostic.code == b.diagnostic.code
    });
    problems
}

struct Cx<'a> {
    db: &'a PhpDb,
    path: &'a Path,
    root: PhpSyntaxNode,
    text: &'a str,
    problems: Vec<Problem>,
    /// Name contexts by the start of their top-level statement.
    names: HashMap<TextSize, Arc<NameContext>>,
    /// Inferred types by analysed unit (outermost function-like, or the file).
    units: HashMap<TextRange, Arc<BodyTypes>>,
    options: &'a Options,
    /// Declared signatures by declaration location (see [`signature`]).
    signatures: HashMap<(std::path::PathBuf, TextRange), Option<Arc<signature::Signature>>>,
    throws: doc::ThrowsCache,
}

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

fn first_token(node: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    ast::significant_tokens(node).next()
}

/// The written text of a name node (no trivia).
fn name_text(node: &PhpSyntaxNode) -> String {
    rustphp_semantic::php::names::compact_text(node)
}

fn short_name(fqn: &str) -> &str {
    fqn.rsplit('\\').next().unwrap_or(fqn)
}

/// Whether any ancestor `if`/ternary condition calls `guard` (e.g.
/// `function_exists`) — code meant to run only when the symbol exists.
/// `$this` inside a closure or arrow function, which `Closure::bind()` /
/// `->call()` may rebind to another object.
fn rebound_this(object: &PhpSyntaxNode) -> bool {
    object.text().to_string().trim() == "$this"
        && object
            .ancestors()
            .take_while(|a| !matches!(kind(a), Some(N::MethodDecl | N::FunctionDecl)))
            .any(|a| matches!(kind(&a), Some(N::Closure | N::ArrowFunction)))
}

/// A variable assigned an anonymous class instance in its function (its
/// inferred type is only the parent class).
fn anonymous_instance(object: &PhpSyntaxNode) -> bool {
    let name = object.text().to_string();
    let name = name.trim();
    if !name.starts_with('$') || name == "$this" {
        return false;
    }
    let scope = object.ancestors().find(|a| {
        matches!(
            kind(a),
            Some(N::MethodDecl | N::FunctionDecl | N::Closure | N::SourceFile)
        )
    });
    scope.is_some_and(|s| {
        s.descendants().filter_map(ast::AssignExpr::cast).any(|a| {
            a.target()
                .is_some_and(|t| t.syntax().text().to_string().trim() == name)
                && a.value().is_some_and(
                    |v| matches!(v, Expr::NewExpr(ref n) if n.anonymous_class().is_some()),
                )
        })
    })
}

fn guarded(node: &PhpSyntaxNode, guards: &[&str]) -> bool {
    node.ancestors().any(|a| {
        matches!(
            kind(&a),
            Some(N::IfStmt | N::TernaryExpr | N::ElseIfClause | N::BinaryExpr | N::MatchArm)
        ) && a.first_child().is_some_and(|condition| {
            let text = condition.text().to_string().to_ascii_lowercase();
            guards.iter().any(|g| text.contains(g))
        })
    }) || node.ancestors().any(|a| {
        // `if (!function_exists('x')) { return; }` before the use, or
        // `class_exists(X::class) && …` in the same expression.
        kind(&a) == Some(N::BinaryExpr) && {
            let text = a.text().to_string().to_ascii_lowercase();
            guards.iter().any(|g| text.contains(g))
        }
    })
}

impl<'a> Cx<'a> {
    fn report(
        &mut self,
        code: &str,
        severity: Severity,
        range: TextRange,
        message: String,
        fixes: Vec<QuickFix>,
    ) {
        self.problems.push(Problem {
            diagnostic: Diagnostic::new(range, severity, code, message),
            fixes,
        });
    }

    fn default_severity(code: &str) -> Severity {
        PHP_REGISTRY
            .iter()
            .find(|entry| entry.id == code)
            .map_or(Severity::Warning, |entry| entry.default_severity)
    }

    fn problem(&mut self, code: &str, range: TextRange, message: String) {
        self.report(
            code,
            Self::default_severity(code),
            range,
            message,
            Vec::new(),
        );
    }

    fn fix(
        &mut self,
        code: &str,
        range: TextRange,
        message: String,
        title: &str,
        edits: Vec<(TextRange, String)>,
    ) {
        let fix = QuickFix {
            title: title.into(),
            edits,
        };
        self.report(
            code,
            Self::default_severity(code),
            range,
            message,
            vec![fix],
        );
    }

    /// The name context (namespace, imports) in effect at `node`.
    fn names(&mut self, node: &PhpSyntaxNode) -> Arc<NameContext> {
        let top = node
            .ancestors()
            .find(|a| {
                a.parent().is_some_and(|p| {
                    kind(&p) == Some(N::SourceFile)
                        || (kind(&p) == Some(N::Block)
                            && p.parent()
                                .is_some_and(|pp| kind(&pp) == Some(N::NamespaceDecl)))
                })
            })
            .unwrap_or_else(|| node.clone());
        let key = top.text_range().start();
        let root = self.root.clone();
        self.names
            .entry(key)
            .or_insert_with(|| Arc::new(NameContext::at(&root, key)))
            .clone()
    }

    /// The class model of the class-like declaration around `node`.
    fn enclosing_class(&self, node: &PhpSyntaxNode) -> Option<Arc<ClassInfo>> {
        let class = node.ancestors().find_map(ClassLike::cast)?;
        let range = class.name()?.syntax().text_range();
        self.db
            .file_model(self.path)?
            .classes
            .iter()
            .find(|c| c.location.range == range)
            .cloned()
    }

    /// Inferred types of the unit containing `node`.
    fn types(&mut self, node: &PhpSyntaxNode) -> Arc<BodyTypes> {
        let func = node
            .ancestors()
            .filter_map(FunctionLike::cast)
            .filter(|f| {
                matches!(
                    f,
                    FunctionLike::FunctionDecl(_)
                        | FunctionLike::MethodDecl(_)
                        | FunctionLike::PropertyHook(_)
                )
            })
            .last();
        let unit = func
            .as_ref()
            .map_or_else(|| self.root.clone(), |f| f.syntax().clone());
        let range = unit.text_range();
        if let Some(types) = self.units.get(&range) {
            return types.clone();
        }
        let names = self.names(&unit).as_ref().clone();
        let class = self.enclosing_class(&unit);
        let mut analyzer = Analyzer::new(self.db, names, class);
        match &func {
            Some(f) => {
                analyzer.function(f, Env::default());
            }
            None => {
                analyzer.statements(&self.root, Some(Env::default()));
            }
        }
        let types = Arc::new(analyzer.out);
        self.units.insert(range, types.clone());
        types
    }

    fn type_of(&mut self, node: &PhpSyntaxNode) -> Option<PhpType> {
        self.types(node).type_of(node).cloned()
    }

    fn run(&mut self) {
        let nodes: Vec<PhpSyntaxNode> = self
            .root
            .descendants()
            .take_while(|_| !self.options.cancelled())
            .collect();
        for node in &nodes {
            if self.options.cancelled() {
                return;
            }
            match kind(node) {
                Some(N::NewExpr) => self.new_expr(node),
                Some(N::StaticCall) => {
                    self.class_reference(node.first_child().as_ref(), false);
                    self.static_call(node);
                }
                Some(N::ClassConstFetch) => {
                    let is_class = ast::ClassConstFetch::cast(node.clone())
                        .and_then(|f| f.name())
                        .is_some_and(|n| n.name().eq_ignore_ascii_case("class"));
                    if !is_class {
                        self.class_reference(node.first_child().as_ref(), false);
                    }
                }
                Some(N::StaticPropertyFetch) => {
                    self.class_reference(node.first_child().as_ref(), false);
                    self.immutable_write(node);
                }
                Some(N::InstanceofExpr) => {
                    let rhs = node.children().nth(1);
                    self.class_reference(rhs.as_ref(), false);
                }
                Some(N::CatchClause) => {
                    for name in ast::CatchClause::cast(node.clone())
                        .map(|c| c.types())
                        .unwrap_or_default()
                    {
                        self.class_reference(Some(name.syntax()), true);
                    }
                }
                Some(N::NamedType) => {
                    let name = node.children().find(|c| kind(c) == Some(N::Name));
                    self.type_reference(name.as_ref());
                }
                Some(N::FuncCall) => self.func_call(node),
                Some(N::ConstFetch) => self.const_fetch(node),
                Some(N::MethodCall) => self.method_call(node),
                Some(N::PropertyFetch) => {
                    self.property_fetch(node);
                    self.immutable_write(node);
                }
                Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl) => {
                    self.class_decl(node)
                }
                Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::PropertyHook) => {
                    self.function_like(node)
                }
                Some(N::Block | N::SourceFile | N::CaseClause | N::AltBlock) => {
                    self.unreachable(node)
                }
                Some(N::IfStmt | N::ElseIfClause) => self.assignment_in_condition(node),
                Some(N::BinaryExpr) => self.binary(node),
                Some(N::Variable) => self.this_in_static(node),
                Some(N::MatchExpr) => self.match_expr(node),
                Some(N::ExprStmt) => self.expr_stmt(node),
                _ => {}
            }
            if matches!(
                kind(node),
                Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
            ) {
                self.expected_parameter_value(node);
            }
            self.type_checks(node);
            self.smells(node);
            self.probable_bugs(node);
            self.language_level(node);
            self.doc_checks(node);
            self.generic_variance_checks(node);
            self.style(node);
            self.security(node);
        }
        self.goto_labels(&nodes);
        self.undefined_namespace_references(&nodes);
        self.unused_imports();
        self.file_style();
        self.composer_checks();
    }

    // ----- undefined symbols -----------------------------------------------------------

    /// A class name in an expression position (`new X`, `X::`, `instanceof X`, `catch (X)`).
    fn class_reference(&mut self, node: Option<&PhpSyntaxNode>, in_catch: bool) {
        let Some(node) = node.filter(|n| kind(n) == Some(N::Name)) else {
            return;
        };
        let written = name_text(node);
        let lower = written.to_ascii_lowercase();
        if matches!(lower.as_str(), "self" | "static" | "parent") {
            return;
        }
        let fqn = self.names(node).resolve_class_name(&written);
        match self.db.class(&fqn) {
            Some(class) => {
                let declared = short_name(&class.fqn);
                let used = short_name(&written);
                if declared != used && declared.eq_ignore_ascii_case(used) {
                    let range = node.text_range();
                    let start = range.end() - TextSize::of(used);
                    self.fix(
                        CLASS_NAME_CASE,
                        TextRange::new(start, range.end()),
                        format!(
                            "Class name '{used}' differs in case from its declaration '{declared}'"
                        ),
                        &format!("Change to '{declared}'"),
                        vec![(TextRange::new(start, range.end()), declared.to_owned())],
                    );
                }
            }
            None => {
                // Optional integrations commonly catch classes of packages
                // that may be missing; still a real undefined class.
                let _ = in_catch;
                if guarded(
                    node,
                    &[
                        "class_exists",
                        "interface_exists",
                        "enum_exists",
                        "trait_exists",
                    ],
                ) {
                    return;
                }
                self.problem(
                    UNDEFINED_CLASS,
                    node.text_range(),
                    format!("Undefined class '{written}'"),
                );
            }
        }
    }

    /// A class name in a type declaration (parameters, returns, properties).
    fn type_reference(&mut self, node: Option<&PhpSyntaxNode>) {
        let Some(node) = node else { return };
        let written = name_text(node);
        if rustphp_semantic::php::types::keyword_type(&written).is_some()
            || matches!(
                written.to_ascii_lowercase().as_str(),
                "self"
                    | "static"
                    | "parent"
                    | "array"
                    | "callable"
                    | "iterable"
                    | "object"
                    | "mixed"
                    | "void"
                    | "never"
                    | "null"
                    | "false"
                    | "true"
                    | "bool"
                    | "int"
                    | "float"
                    | "string"
            )
        {
            return;
        }
        self.class_reference(Some(node), false);
    }

    fn func_call(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            return;
        };
        let Some(name) = call.name() else { return };
        let written = name_text(name.syntax());
        let candidates = self
            .names(node)
            .resolve_function_or_constant(&written, NameRole::Function);
        let function = self.db.first_function(&candidates);
        let lower = written.trim_start_matches('\\').to_ascii_lowercase();
        match &function {
            None => {
                if !guarded(node, &["function_exists", "is_callable"]) {
                    self.problem(
                        UNDEFINED_FUNCTION,
                        name.syntax().text_range(),
                        format!("Undefined function '{written}'"),
                    );
                }
            }
            Some(function) => {
                let in_stubs = function
                    .location
                    .path
                    .to_string_lossy()
                    .contains("rustphp-stubs");
                if !in_stubs {
                    let params = function.params.clone();
                    self.argument_count(node, call.args(), &params, &function.name);
                }
                if function.declared_return.as_ref() == Some(&PhpType::Void) {
                    self.void_result(node, &function.name);
                }
            }
        }
        match lower.as_str() {
            "sprintf" | "printf" | "fprintf" => self.printf(node, call.args(), lower == "fprintf"),
            "intdiv" => {
                if let Some(divisor) = call
                    .args()
                    .and_then(|a| a.args().nth(1))
                    .and_then(|a| a.value())
                {
                    if is_zero(divisor.syntax()) {
                        self.problem(
                            DIVISION_BY_ZERO,
                            divisor.syntax().text_range(),
                            "Division by zero".into(),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn const_fetch(&mut self, node: &PhpSyntaxNode) {
        let Some(name) = ast::ConstFetch::cast(node.clone()).and_then(|c| c.name()) else {
            return;
        };
        let written = name_text(name.syntax());
        if matches!(
            written
                .trim_start_matches('\\')
                .to_ascii_lowercase()
                .as_str(),
            "true" | "false" | "null"
        ) {
            return;
        }
        let candidates = self
            .names(node)
            .resolve_function_or_constant(&written, NameRole::Constant);
        if self.db.first_constant(&candidates).is_none() && !guarded(node, &["defined("]) {
            self.problem(
                UNDEFINED_CONSTANT,
                name.syntax().text_range(),
                format!("Undefined constant '{written}'"),
            );
        }
    }

    /// The classes of a fully known object type (None when any part of it
    /// is unknown, not a class, not declared, or extends / uses / implements
    /// a type that is not declared: its members are then not fully known).
    fn known_classes(&self, ty: &PhpType) -> Option<Vec<Arc<ClassInfo>>> {
        let ty = ty.without_null();
        if !ty.is_known() || ty.is_mixed() {
            return None;
        }
        let mut out = Vec::new();
        for member in ty.members() {
            let PhpType::Named { fqn, .. } = member else {
                return None;
            };
            let class = self.db.class(fqn)?;
            if !self.hierarchy_complete(&class) {
                return None;
            }
            out.push(class);
        }
        (!out.is_empty()).then_some(out)
    }

    /// Whether every ancestor of `class` (parents, traits, interfaces and
    /// PHPDoc mixins, transitively) is declared. A missing dependency may
    /// declare any member, so an undefined-member diagnostic is premature.
    fn hierarchy_complete(&self, class: &ClassInfo) -> bool {
        let mut seen: HashSet<String> = HashSet::new();
        let mut stack: Vec<String> = Vec::new();
        let push = |c: &ClassInfo, stack: &mut Vec<String>| -> bool {
            stack.extend(c.parent.iter().cloned());
            stack.extend(c.traits.iter().cloned());
            stack.extend(c.interfaces.iter().cloned());
            for mixin in &c.mixins {
                for member in mixin.members() {
                    let PhpType::Named { fqn, .. } = member else {
                        return false;
                    };
                    stack.push(fqn.clone());
                }
            }
            true
        };
        if !push(class, &mut stack) {
            return false;
        }
        while let Some(fqn) = stack.pop() {
            if !seen.insert(fqn.to_ascii_lowercase()) {
                continue;
            }
            // A pathological hierarchy is unknown, not complete; otherwise
            // truncation could turn missing members into false positives.
            if seen.len() > 64 {
                return false;
            }
            match self.db.class(&fqn) {
                Some(ancestor) if push(&ancestor, &mut stack) => {}
                _ => return false,
            }
        }
        true
    }

    /// Whether the class hierarchy of `ty` declares the magic method `name`.
    fn has_magic(&self, ty: &PhpType, name: &str) -> bool {
        self.db.member(ty, MemberKind::Method, name).is_some()
    }

    /// Whether a class of `ty`'s hierarchy imports a trait method under the
    /// alias `name` (`use T { m as private alias; }`), which the class model
    /// does not record.
    fn trait_alias(&self, ty: &PhpType, name: &str) -> bool {
        self.db.hierarchy(ty).iter().any(|(class, _)| {
            !class.traits.is_empty()
                && self.db.parse(&class.location.path).is_some_and(|parse| {
                    parse.syntax_node().descendants().any(|n| {
                        kind(&n) == Some(N::TraitAlias)
                            && n.children()
                                .filter(|c| kind(c) == Some(N::Identifier))
                                .last()
                                .is_some_and(|i| name_text(&i).eq_ignore_ascii_case(name))
                    })
                })
        })
    }

    fn method_call(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::MethodCall::cast(node.clone()) else {
            return;
        };
        let (Some(object), Some(name)) = (call.object(), call.name()) else {
            return;
        };
        if rebound_this(object.syntax()) || anonymous_instance(object.syntax()) {
            return;
        }
        let Some(ty) = self.type_of(object.syntax()) else {
            return;
        };
        let Some(classes) = self.known_classes(&ty) else {
            return;
        };
        // Interfaces, traits and abstract classes: the runtime class may add the method.
        if classes
            .iter()
            .any(|c| (c.kind != ClassKind::Class && c.kind != ClassKind::Enum) || c.is_abstract)
        {
            return;
        }
        let ty = ty.without_null();
        let method = name.name();
        if self.has_magic(&ty, "__call")
            || self.trait_alias(&ty, &method)
            || guarded(node, &["method_exists", "is_callable"])
        {
            return;
        }
        match self.db.member(&ty, MemberKind::Method, &method) {
            None => {
                let class = classes
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>()
                    .join("|");
                self.problem(
                    UNDEFINED_METHOD,
                    name.syntax().text_range(),
                    format!("Method '{method}' not found in '{class}'"),
                );
            }
            Some(member) => {
                if let Some(info) = &member.method {
                    if !member.magic
                        && !member
                            .location
                            .path
                            .to_string_lossy()
                            .contains("rustphp-stubs")
                    {
                        let params = info.params.clone();
                        self.argument_count(node, call.args(), &params, &method);
                    }
                    if info.declared_return.as_ref() == Some(&PhpType::Void) {
                        self.void_result(node, &method);
                    }
                }
            }
        }
    }

    fn static_call(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::StaticCall::cast(node.clone()) else {
            return;
        };
        let (Some(class), Some(name)) = (call.class(), call.name()) else {
            return;
        };
        if kind(&class) != Some(N::Name) {
            return;
        }
        let written = name_text(&class);
        let lower = written.to_ascii_lowercase();
        let fqn = match lower.as_str() {
            "self" | "static" => match self.enclosing_class(node) {
                Some(c) => c.fqn.clone(),
                None => return,
            },
            "parent" => match self.enclosing_class(node).and_then(|c| c.parent.clone()) {
                Some(p) => p,
                None => return,
            },
            _ => self.names(node).resolve_class_name(&written),
        };
        let Some(info) = self.db.class(&fqn) else {
            return;
        };
        if info.kind != ClassKind::Class && info.kind != ClassKind::Enum {
            return;
        }
        if !self.hierarchy_complete(&info) {
            return;
        }
        let ty = PhpType::named(fqn);
        let method = name.name();
        if self.has_magic(&ty, "__callStatic")
            || self.has_magic(&ty, "__call")
            || self.trait_alias(&ty, &method)
            || guarded(node, &["method_exists", "is_callable"])
        {
            return;
        }
        match self.db.member(&ty, MemberKind::Method, &method) {
            None => self.problem(
                UNDEFINED_METHOD,
                name.syntax().text_range(),
                format!("Method '{method}' not found in '{}'", info.name),
            ),
            Some(member) => {
                if let Some(m) = &member.method {
                    if !member.magic
                        && !member
                            .location
                            .path
                            .to_string_lossy()
                            .contains("rustphp-stubs")
                    {
                        let params = m.params.clone();
                        self.argument_count(node, call.args(), &params, &method);
                    }
                }
            }
        }
    }

    fn property_fetch(&mut self, node: &PhpSyntaxNode) {
        // Writes may create dynamic properties; only reads are judged.
        if let Some(parent) = node.parent() {
            if kind(&parent) == Some(N::AssignExpr) && parent.first_child().as_ref() == Some(node) {
                return;
            }
            if matches!(
                kind(&parent),
                Some(N::IssetExpr | N::EmptyExpr | N::UnsetStmt)
            ) {
                return;
            }
        }
        if node
            .ancestors()
            .any(|a| matches!(kind(&a), Some(N::IssetExpr | N::EmptyExpr | N::UnsetStmt)))
        {
            return;
        }
        if node
            .first_child()
            .is_some_and(|o| rebound_this(&o) || anonymous_instance(&o))
        {
            return;
        }
        // `$x->prop ?? default` tests the property like isset().
        let mut child = node.clone();
        for a in node.ancestors().skip(1) {
            match kind(&a) {
                Some(N::BinaryExpr) => {
                    if a.first_child().as_ref() == Some(&child)
                        && ast::BinaryExpr::cast(a.clone())
                            .and_then(|b| b.op())
                            .is_some_and(|op| op.text() == "??")
                    {
                        return;
                    }
                }
                Some(
                    N::PropertyFetch | N::NullsafePropertyFetch | N::ArrayDimFetch | N::ParenExpr,
                ) => {}
                _ => break,
            }
            child = a;
        }
        if guarded(node, &["property_exists", "method_exists", "isset("]) {
            return;
        }
        let Some(fetch) = ast::PropertyFetch::cast(node.clone()) else {
            return;
        };
        let (Some(object), Some(name)) = (fetch.object(), fetch.name()) else {
            return;
        };
        let Some(ty) = self.type_of(object.syntax()) else {
            return;
        };
        let Some(classes) = self.known_classes(&ty) else {
            return;
        };
        if classes
            .iter()
            .any(|c| c.kind != ClassKind::Class || c.fqn.eq_ignore_ascii_case("stdClass"))
        {
            return;
        }
        let ty = ty.without_null();
        if self.has_magic(&ty, "__get") {
            return;
        }
        let property = name.name();
        if self
            .db
            .member(&ty, MemberKind::Property, &property)
            .is_none()
        {
            let class = classes
                .iter()
                .map(|c| c.name.clone())
                .collect::<Vec<_>>()
                .join("|");
            self.problem(
                UNDEFINED_FIELD,
                name.syntax().text_range(),
                format!("Property '{property}' not found in '{class}'"),
            );
        }
    }

    fn new_expr(&mut self, node: &PhpSyntaxNode) {
        let Some(new) = ast::NewExpr::cast(node.clone()) else {
            return;
        };
        let Some(class) = new.class().filter(|c| kind(c) == Some(N::Name)) else {
            return;
        };
        self.class_reference(Some(&class), false);
        let written = name_text(&class);
        if matches!(
            written.to_ascii_lowercase().as_str(),
            "self" | "static" | "parent"
        ) {
            return;
        }
        let fqn = self.names(node).resolve_class_name(&written);
        let Some(info) = self.db.class(&fqn) else {
            return;
        };
        let what = match info.kind {
            ClassKind::Interface => Some("interface"),
            ClassKind::Trait => Some("trait"),
            ClassKind::Enum => Some("enum"),
            ClassKind::Class if info.is_abstract => Some("abstract class"),
            ClassKind::Class => None,
        };
        if let Some(what) = what {
            self.problem(
                ABSTRACT_INSTANTIATION,
                class.text_range(),
                format!("Cannot instantiate {what} '{}'", info.name),
            );
            return;
        }
        if let Some(ctor) = self
            .db
            .member(&PhpType::named(fqn), MemberKind::Method, "__construct")
        {
            if let Some(m) = &ctor.method {
                if !ctor
                    .location
                    .path
                    .to_string_lossy()
                    .contains("rustphp-stubs")
                {
                    let params = m.params.clone();
                    self.argument_count(
                        node,
                        new.args(),
                        &params,
                        &format!("{}::__construct", info.name),
                    );
                }
            }
        }
    }

    // ----- type compatibility ----------------------------------------------------------

    fn argument_count(
        &mut self,
        call: &PhpSyntaxNode,
        args: Option<ast::ArgList>,
        params: &[rustphp_semantic::php::model::ParamInfo],
        name: &str,
    ) {
        let Some(args) = args else { return };
        if args.is_first_class_callable() || args.is_partial_application() {
            return;
        }
        let list: Vec<ast::Arg> = args.args().collect();
        if list.iter().any(|a| a.is_spread() || a.name().is_some()) {
            return;
        }
        let required = params
            .iter()
            .filter(|p| !p.has_default && !p.variadic)
            .count();
        if list.len() < required {
            let range = args.syntax().text_range();
            let _ = call;
            self.problem(
                ARGUMENT_COUNT,
                range,
                format!(
                    "Expected {required} argument(s) for '{name}', got {}",
                    list.len()
                ),
            );
        }
    }

    fn void_result(&mut self, call: &PhpSyntaxNode, name: &str) {
        let Some(parent) = call.parent() else { return };
        let used = match kind(&parent) {
            Some(N::AssignExpr) => parent.children().nth(1).as_ref() == Some(call),
            Some(N::Arg | N::ReturnStmt | N::BinaryExpr | N::ArrayItem) => true,
            _ => false,
        };
        if used {
            self.problem(
                VOID_RESULT_USED,
                call.text_range(),
                format!("'{name}' returns void; its result is always null"),
            );
        }
    }

    // ----- declarations and OOP rules -----------------------------------------------------

    fn class_decl(&mut self, node: &PhpSyntaxNode) {
        let Some(class_like) = ClassLike::cast(node.clone()) else {
            return;
        };
        for name in class_like
            .extends()
            .into_iter()
            .chain(class_like.implements())
        {
            self.class_reference(Some(name.syntax()), false);
        }
        if let ClassLike::ClassDecl(_) = &class_like {
            if let Some(parent) = class_like.extends().first() {
                let fqn = self
                    .names(node)
                    .resolve_class_name(&name_text(parent.syntax()));
                if self.db.class(&fqn).is_some_and(|p| p.is_final) {
                    self.problem(
                        FINAL_CLASS_EXTENSION,
                        parent.syntax().text_range(),
                        format!("Cannot extend final class '{}'", short_name(&fqn)),
                    );
                }
            }
        }
        for member in class_like.members() {
            match &member {
                Member::TraitUse(use_) => {
                    for name in use_.traits() {
                        self.class_reference(Some(name.syntax()), false);
                    }
                }
                Member::PropertyDecl(p) if matches!(class_like, ClassLike::EnumDecl(_)) => {
                    self.problem(
                        ENUM_PROPERTY,
                        p.syntax().text_range(),
                        "Enums may not have properties".into(),
                    );
                }
                _ => {}
            }
        }
        let Some(info) = self.enclosing_class_of_decl(&class_like) else {
            return;
        };
        self.duplicate_members(&info);
        self.multiple_declarations(&info);
        self.inheritance_rules(node, &class_like, &info);
        self.unused_private_members(node, &class_like, &info);
    }

    fn enclosing_class_of_decl(&self, class_like: &ClassLike) -> Option<Arc<ClassInfo>> {
        let range = class_like.name()?.syntax().text_range();
        self.db
            .file_model(self.path)?
            .classes
            .iter()
            .find(|c| c.location.range == range)
            .cloned()
    }

    fn duplicate_members(&mut self, info: &ClassInfo) {
        let mut seen = HashSet::new();
        for method in info.methods.iter().filter(|m| !m.magic) {
            if !seen.insert(method.name.to_ascii_lowercase()) {
                self.problem(
                    DUPLICATE_MEMBER,
                    method.location.range,
                    format!("Method '{}' is already declared", method.name),
                );
            }
        }
        let mut seen = HashSet::new();
        for property in info.properties.iter().filter(|p| !p.magic) {
            if !seen.insert(property.name.clone()) {
                self.problem(
                    DUPLICATE_MEMBER,
                    property.location.range,
                    format!("Property '${}' is already declared", property.name),
                );
            }
        }
        let mut seen = HashSet::new();
        for constant in &info.constants {
            if !seen.insert(constant.name.clone()) {
                self.problem(
                    DUPLICATE_MEMBER,
                    constant.location.range,
                    format!("Constant '{}' is already declared", constant.name),
                );
            }
        }
    }

    fn multiple_declarations(&mut self, info: &ClassInfo) {
        let in_vendor = |p: &Path| {
            let text = p.to_string_lossy();
            text.contains("/vendor/")
                || text.contains("rustphp-stubs")
                || text.starts_with("phar://")
        };
        if in_vendor(self.path) {
            return;
        }
        let files = self.db.source().class_files(&info.fqn);
        if files
            .iter()
            .any(|f| f.as_path() != self.path && !in_vendor(f))
        {
            self.problem(
                MULTIPLE_CLASS_DECLARATIONS,
                info.location.range,
                format!("Multiple definitions exist for class '{}'", info.name),
            );
        }
    }

    /// Classes whose methods `info` inherits implementations from: the
    /// parent chain and the traits of each (not interfaces or mixins).
    fn implementation_chain(&self, info: &Arc<ClassInfo>) -> Vec<Arc<ClassInfo>> {
        let mut out = Vec::new();
        let mut queue = vec![info.clone()];
        let mut seen = HashSet::new();
        while let Some(class) = queue.pop() {
            if !seen.insert(class.fqn.to_ascii_lowercase()) || out.len() > 64 {
                continue;
            }
            for t in &class.traits {
                if let Some(t) = self.db.class(t) {
                    queue.push(t);
                }
            }
            if let Some(parent) = class.parent.as_ref().and_then(|p| self.db.class(p)) {
                queue.insert(0, parent);
            }
            out.push(class);
        }
        out
    }

    /// Every interface `info` implements, directly or through its parents and interfaces.
    fn interfaces(&self, info: &Arc<ClassInfo>) -> Vec<Arc<ClassInfo>> {
        let mut out: Vec<Arc<ClassInfo>> = Vec::new();
        let mut queue: Vec<String> = Vec::new();
        for class in self.implementation_chain(info) {
            queue.extend(class.interfaces.iter().cloned());
        }
        let mut seen = HashSet::new();
        while let Some(name) = queue.pop() {
            if !seen.insert(name.to_ascii_lowercase()) || out.len() > 64 {
                continue;
            }
            if let Some(iface) = self.db.class(&name) {
                queue.extend(iface.interfaces.iter().cloned());
                if let Some(parent) = &iface.parent {
                    queue.push(parent.clone());
                }
                out.push(iface);
            }
        }
        out
    }

    fn inheritance_rules(
        &mut self,
        node: &PhpSyntaxNode,
        class_like: &ClassLike,
        info: &Arc<ClassInfo>,
    ) {
        let chain = self.implementation_chain(info);
        let interfaces = self.interfaces(info);
        // Overrides: final methods, visibility, #[\Override].
        let members: Vec<ast::MethodDecl> = class_like
            .members()
            .filter_map(|m| match m {
                Member::MethodDecl(m) => Some(m),
                _ => None,
            })
            .collect();
        for decl in &members {
            let Some(name_node) = decl.name() else {
                continue;
            };
            let name = name_node.name();
            let Some(own) = info
                .methods
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(&name) && !m.magic)
            else {
                continue;
            };
            let parent_method = chain[1..]
                .iter()
                .filter(|c| c.kind == ClassKind::Class)
                .find_map(|c| {
                    c.methods
                        .iter()
                        .find(|m| m.name.eq_ignore_ascii_case(&name) && !m.magic)
                        .map(|m| (c.clone(), m.clone()))
                });
            if let Some((parent, method)) = &parent_method {
                if method.is_final && method.visibility != Visibility::Private {
                    self.problem(
                        FINAL_METHOD_OVERRIDE,
                        name_node.syntax().text_range(),
                        format!(
                            "Cannot override final method '{}::{}'",
                            parent.name, method.name
                        ),
                    );
                }
                if method.visibility != Visibility::Private
                    && own.visibility > method.visibility
                    && !name.eq_ignore_ascii_case("__construct")
                {
                    self.problem(
                        VISIBILITY_WEAKENING,
                        name_node.syntax().text_range(),
                        format!(
                            "Access level of '{}' must be {} (as in '{}')",
                            name,
                            visibility_word(method.visibility),
                            parent.name
                        ),
                    );
                }
            }
            let has_override = ast::children::<ast::AttributeGroup>(decl.syntax())
                .flat_map(|g| g.attributes().collect::<Vec<_>>())
                .any(|a| {
                    a.name().is_some_and(|n| {
                        name_text(n.syntax())
                            .trim_start_matches('\\')
                            .eq_ignore_ascii_case("Override")
                    })
                });
            if has_override {
                let declared_elsewhere = parent_method.is_some()
                    || chain[1..]
                        .iter()
                        .any(|c| c.methods.iter().any(|m| m.name.eq_ignore_ascii_case(&name)))
                    || interfaces
                        .iter()
                        .any(|c| c.methods.iter().any(|m| m.name.eq_ignore_ascii_case(&name)));
                if !declared_elsewhere {
                    self.problem(
                        OVERRIDE_WITHOUT_PARENT,
                        name_node.syntax().text_range(),
                        format!("'{name}' has #[\\Override] but no parent declares it"),
                    );
                }
            }
        }
        // Concrete classes implement every abstract and interface method.
        let concrete = matches!(info.kind, ClassKind::Class | ClassKind::Enum) && !info.is_abstract;
        if !concrete {
            return;
        }
        let implemented = |name: &str| {
            chain.iter().any(|c| {
                c.methods
                    .iter()
                    .any(|m| m.name.eq_ignore_ascii_case(name) && !m.is_abstract && !m.magic)
            })
        };
        let mut missing: Vec<String> = Vec::new();
        for class in chain.iter() {
            for m in class.methods.iter().filter(|m| m.is_abstract && !m.magic) {
                if !implemented(&m.name) && !missing.iter().any(|x| x.eq_ignore_ascii_case(&m.name))
                {
                    missing.push(m.name.clone());
                }
            }
        }
        for iface in &interfaces {
            for m in iface.methods.iter().filter(|m| !m.magic) {
                // Enums get cases()/from()/tryFrom() from the engine.
                if info.kind == ClassKind::Enum
                    && matches!(
                        m.name.to_ascii_lowercase().as_str(),
                        "cases" | "from" | "tryfrom"
                    )
                {
                    continue;
                }
                if !implemented(&m.name) && !missing.iter().any(|x| x.eq_ignore_ascii_case(&m.name))
                {
                    missing.push(m.name.clone());
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        let shown = missing
            .iter()
            .take(5)
            .map(|m| format!("'{m}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let more = if missing.len() > 5 {
            format!(" and {} more", missing.len() - 5)
        } else {
            String::new()
        };
        let message = format!(
            "Class '{}' must be declared abstract or implement {shown}{more}",
            info.name
        );
        let range = info.location.range;
        let keyword = matches!(class_like, ClassLike::ClassDecl(_))
            .then(|| ast::token(node, T::Class))
            .flatten()
            .filter(|_| !info.is_final && !info.is_readonly);
        match keyword {
            Some(token) => self.fix(
                ABSTRACT_NOT_IMPLEMENTED,
                range,
                message,
                "Make the class abstract",
                vec![(
                    TextRange::empty(token.text_range().start()),
                    "abstract ".into(),
                )],
            ),
            None => self.problem(ABSTRACT_NOT_IMPLEMENTED, range, message),
        }
    }

    // ----- functions: variables, returns, parameters -----------------------------------------

    fn function_like(&mut self, node: &PhpSyntaxNode) {
        let Some(func) = FunctionLike::cast(node.clone()) else {
            return;
        };
        // Constructor promotion outside a constructor.
        let is_constructor = match &func {
            FunctionLike::MethodDecl(m) => m
                .name()
                .is_some_and(|n| n.name().eq_ignore_ascii_case("__construct")),
            _ => false,
        };
        if !is_constructor {
            for param in func.params() {
                if param
                    .modifiers()
                    .is_some_and(|m| m.modifiers().next().is_some())
                {
                    self.problem(
                        PROMOTION_OUTSIDE_CONSTRUCTOR,
                        param.syntax().text_range(),
                        "Promoted parameters are only allowed in a constructor".into(),
                    );
                }
            }
        }
        let Some(body) = func.body() else { return };
        let body = body.syntax().clone();
        self.returns(&func, &body);
        self.variables(node, &func, &body);
    }

    fn returns(&mut self, func: &FunctionLike, body: &PhpSyntaxNode) {
        let Some(declared) = func.return_type() else {
            return;
        };
        let text = declared
            .syntax()
            .text()
            .to_string()
            .trim()
            .to_ascii_lowercase();
        let own_returns: Vec<ast::ReturnStmt> = own_descendants(body)
            .filter_map(ast::ReturnStmt::cast)
            .collect();
        if text == "never" {
            for r in &own_returns {
                self.problem(
                    NEVER_RETURNS,
                    r.syntax().text_range(),
                    "A 'never' function must not return".into(),
                );
            }
            return;
        }
        if matches!(text.as_str(), "void" | "mixed" | "null" | "static")
            || text.starts_with('?')
            || text.contains("null")
        {
            return;
        }
        let is_generator = own_descendants(body)
            .any(|n| matches!(kind(&n), Some(N::YieldExpr | N::YieldFromExpr)));
        if is_generator || own_returns.iter().any(|r| r.expr().is_some()) {
            return;
        }
        // Ends by throwing or exiting.
        let last = ast::Block::cast(body.clone()).and_then(|b| b.statements().last());
        if let Some(Stmt::ExprStmt(stmt)) = &last {
            if matches!(stmt.expr(), Some(Expr::ThrowExpr(_) | Expr::ExitExpr(_))) {
                return;
            }
        }
        if last.as_ref().is_some_and(|s| {
            matches!(
                s,
                Stmt::TryStmt(_)
                    | Stmt::SwitchStmt(_)
                    | Stmt::IfStmt(_)
                    | Stmt::WhileStmt(_)
                    | Stmt::ForStmt(_)
                    | Stmt::DoWhileStmt(_)
            )
        }) {
            // Throwing inside these is common; no flow analysis here.
            return;
        }
        let range = match func {
            FunctionLike::FunctionDecl(f) => f.name().map(|n| n.syntax().text_range()),
            FunctionLike::MethodDecl(m) => m.name().map(|n| n.syntax().text_range()),
            _ => None,
        }
        .unwrap_or_else(|| declared.syntax().text_range());
        self.problem(
            MISSING_RETURN,
            range,
            format!(
                "Missing return statement (declared return type '{}')",
                declared.syntax().text().to_string().trim()
            ),
        );
    }

    /// Undefined, unused local and unused parameter/`use` variables of one function scope.
    fn variables(&mut self, node: &PhpSyntaxNode, func: &FunctionLike, body: &PhpSyntaxNode) {
        // Skip scopes whose variables are not all visible syntactically.
        let mut dynamic = false;
        let types = self.types(node);
        let mut indirect_reads = Vec::new();
        let mut indirect_writes = HashSet::new();
        let mut dynamic_reads = false;
        let mut dynamic_writes = false;
        for n in own_descendants(body) {
            match kind(&n) {
                Some(N::VariableVariable | N::IncludeExpr | N::EvalExpr) => dynamic = true,
                Some(N::FuncCall) => {
                    if let Some(effects) = types.symbol_calls.get(&n.text_range()) {
                        indirect_reads.extend(effects.reads.iter().cloned());
                        indirect_writes.extend(effects.writes.iter().cloned());
                        dynamic_reads |= effects.dynamic_reads;
                        dynamic_writes |= effects.dynamic_writes;
                    }
                    let name = ast::FuncCall::cast(n.clone())
                        .and_then(|c| c.name())
                        .map(|n| {
                            name_text(n.syntax())
                                .trim_start_matches('\\')
                                .to_ascii_lowercase()
                        });
                    if matches!(
                        name.as_deref(),
                        Some(
                            "get_defined_vars"
                                | "func_get_args"
                                | "func_get_arg"
                                | "parse_str"
                                | "mb_parse_str"
                        )
                    ) {
                        dynamic = true;
                    }
                }
                _ => {}
            }
        }
        if dynamic {
            return;
        }
        let mut defined: HashSet<String> = indirect_writes;
        let mut params: Vec<(String, TextRange, bool)> = Vec::new();
        for param in func.params() {
            if let Some(name) = param.name() {
                let promoted = param
                    .modifiers()
                    .is_some_and(|m| m.modifiers().next().is_some());
                params.push((
                    name.clone(),
                    param.syntax().text_range(),
                    promoted || param.by_ref(),
                ));
                defined.insert(name);
            }
        }
        if matches!(func, FunctionLike::PropertyHook(_)) {
            // `set` hooks receive an implicit `$value`.
            defined.insert("value".to_string());
        }
        let mut uses: Vec<(String, TextRange, bool)> = Vec::new();
        if let FunctionLike::Closure(c) = func {
            for u in c.uses() {
                let by_ref = ast::significant_tokens(u.syntax()).any(|t| {
                    t.kind() == T::AmpersandFollowedByVarOrVararg
                        || t.kind() == T::AmpersandNotFollowedByVarOrVararg
                });
                if let Some(v) = u
                    .syntax()
                    .descendants_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind() == T::Variable)
                {
                    let name = v.text().trim_start_matches('$').to_string();
                    uses.push((name.clone(), v.text_range(), by_ref));
                    defined.insert(name);
                }
            }
        }
        // Definitions and reads.
        let mut reads: Vec<(String, TextRange)> = indirect_reads;
        let mut assigned: Vec<(String, TextRange)> = Vec::new();
        for n in own_descendants(body) {
            match kind(&n) {
                Some(N::CatchClause | N::GlobalStmt | N::StaticVarStmt | N::StaticVar) => {
                    for t in n
                        .descendants_with_tokens()
                        .filter_map(|e| e.into_token())
                        .filter(|t| t.kind() == T::Variable)
                    {
                        defined.insert(t.text().trim_start_matches('$').to_string());
                    }
                }
                Some(N::ArrowFunction) => {
                    // Arrow functions read the enclosing scope; their own
                    // parameters are local to them.
                    if let Some(f) = FunctionLike::cast(n.clone()) {
                        for p in f.params() {
                            if let Some(name) = p.name() {
                                defined.insert(name);
                            }
                        }
                    }
                }
                Some(N::Closure) => {
                    if let Some(c) = ast::Closure::cast(n.clone()) {
                        for u in c.uses() {
                            if let Some(v) = u
                                .syntax()
                                .descendants_with_tokens()
                                .filter_map(|e| e.into_token())
                                .find(|t| t.kind() == T::Variable)
                            {
                                let name = v.text().trim_start_matches('$').to_string();
                                // `use (&$x)` may create the variable.
                                if ast::significant_tokens(u.syntax()).any(|t| {
                                    matches!(
                                        t.kind().token(),
                                        Some(
                                            T::AmpersandFollowedByVarOrVararg
                                                | T::AmpersandNotFollowedByVarOrVararg
                                        )
                                    )
                                }) {
                                    defined.insert(name.clone());
                                }
                                reads.push((name, v.text_range()));
                            }
                        }
                    }
                }
                Some(N::Variable) => {
                    let Some(v) = ast::Variable::cast(n.clone()) else {
                        continue;
                    };
                    // `static::$prop` / `A::$prop`: a static property, not a variable.
                    if n.parent().is_some_and(|p| {
                        kind(&p) == Some(N::StaticPropertyFetch)
                            && p.first_child().as_ref() != Some(&n)
                    }) {
                        continue;
                    }
                    let name = v.name();
                    if name == "this" || name.is_empty() {
                        continue;
                    }
                    match variable_role(&n) {
                        Role::Defined { simple } => {
                            if simple {
                                assigned.push((name.clone(), n.text_range()));
                            }
                            defined.insert(name);
                        }
                        Role::DefinedAndRead => {
                            defined.insert(name.clone());
                            reads.push((name, n.text_range()));
                        }
                        Role::Read => reads.push((name, n.text_range())),
                        Role::Guard => {
                            // isset()/empty(): neither a definition nor a reportable read.
                            reads.push((name, TextRange::empty(0.into())));
                        }
                    }
                }
                _ => {}
            }
        }
        const SUPERGLOBALS: &[&str] = &[
            "GLOBALS",
            "_SERVER",
            "_GET",
            "_POST",
            "_FILES",
            "_COOKIE",
            "_SESSION",
            "_REQUEST",
            "_ENV",
            "http_response_header",
            "argc",
            "argv",
            "php_errormsg",
        ];
        let mut reported = HashSet::new();
        for (name, range) in &reads {
            if dynamic_writes
                || range.is_empty()
                || defined.contains(name)
                || SUPERGLOBALS.contains(&name.as_str())
                || !reported.insert(name.clone())
            {
                continue;
            }
            self.problem(
                UNDEFINED_VARIABLE,
                *range,
                format!("Undefined variable '${name}'"),
            );
        }
        // Dynamic compact() may read any existing local; retain ordinary
        // undefined-read diagnostics but avoid speculative unused reports.
        if dynamic_reads {
            return;
        }
        let read_names: HashSet<&String> = reads.iter().map(|(n, _)| n).collect();
        // Unused locals: assigned with `=`, never read.
        let mut seen = HashSet::new();
        for (name, range) in &assigned {
            if read_names.contains(name)
                || params.iter().any(|(p, _, _)| p == name)
                || uses.iter().any(|(u, _, _)| u == name)
                || !seen.insert(name.clone())
            {
                continue;
            }
            self.problem(
                UNUSED_LOCAL,
                *range,
                format!("Local variable '${name}' is assigned but never read"),
            );
        }
        // Unused parameters: functions, closures and private methods.
        let judged = match func {
            FunctionLike::FunctionDecl(_) | FunctionLike::Closure(_) => true,
            FunctionLike::MethodDecl(m) => {
                m.modifiers().is_some_and(|m| m.has(Modifier::Private))
                    && !m.name().is_some_and(|n| n.name().starts_with("__"))
            }
            _ => false,
        };
        if judged {
            for (name, range, skip) in &params {
                if !skip && !read_names.contains(name) && !name.starts_with('_') {
                    self.problem(
                        UNUSED_PARAMETER,
                        *range,
                        format!("Parameter '${name}' is never used"),
                    );
                }
            }
        }
        for (name, range, by_ref) in &uses {
            if !by_ref && !read_names.contains(name) {
                self.problem(
                    UNUSED_CLOSURE_USE,
                    *range,
                    format!("Variable '${name}' is imported with 'use' but never used"),
                );
            }
        }
        let _ = node;
    }

    // ----- control flow and probable bugs ------------------------------------------------

    fn unreachable(&mut self, list: &PhpSyntaxNode) {
        let statements: Vec<PhpSyntaxNode> = list
            .children()
            .filter(|c| Stmt::can_cast(c.kind()))
            .collect();
        let mut terminated = false;
        for stmt in statements {
            if terminated {
                if matches!(
                    kind(&stmt),
                    Some(
                        N::FunctionDecl
                            | N::ClassDecl
                            | N::InterfaceDecl
                            | N::TraitDecl
                            | N::EnumDecl
                            | N::LabelStmt
                            | N::EmptyStmt
                            | N::InlineHtml
                            | N::HaltCompilerStmt
                            | N::ConstDecl
                            | N::UseDecl
                            | N::NamespaceDecl
                    )
                ) {
                    if kind(&stmt) == Some(N::LabelStmt) {
                        terminated = false;
                    }
                    continue;
                }
                self.problem(
                    UNREACHABLE,
                    stmt.text_range(),
                    "Unreachable statement".into(),
                );
                return;
            }
            terminated = match kind(&stmt) {
                Some(N::ReturnStmt | N::BreakStmt | N::ContinueStmt | N::GotoStmt) => true,
                Some(N::ExprStmt) => ast::ExprStmt::cast(stmt.clone())
                    .and_then(|s| s.expr())
                    .is_some_and(|e| {
                        matches!(e, Expr::ThrowExpr(_) | Expr::ExitExpr(_))
                            || matches!(
                                kind(e.syntax()),
                                Some(N::FuncCall | N::MethodCall | N::StaticCall)
                            ) && self.terminating_call(e.syntax())
                    }),
                _ => false,
            };
        }
    }

    fn assignment_in_condition(&mut self, node: &PhpSyntaxNode) {
        let condition = node.children().find(|c| Expr::can_cast(c.kind()));
        let Some(condition) = condition else { return };
        if kind(&condition) == Some(N::AssignExpr)
            && ast::AssignExpr::cast(condition.clone())
                .and_then(|a| a.op())
                .is_some_and(|op| op.text() == "=")
        {
            self.problem(
                ASSIGNMENT_IN_CONDITION,
                condition.text_range(),
                "Assignment in condition; did you mean '=='?".into(),
            );
        }
    }

    fn binary(&mut self, node: &PhpSyntaxNode) {
        let Some(bin) = ast::BinaryExpr::cast(node.clone()) else {
            return;
        };
        let Some(op) = bin.op() else { return };
        if matches!(op.text(), "===" | "!==") {
            if let (Some(lhs), Some(rhs)) = (bin.lhs(), bin.rhs()) {
                for (call, other) in [(lhs.syntax(), rhs.syntax()), (rhs.syntax(), lhs.syntax())] {
                    if matches!(
                        kind(call),
                        Some(N::FuncCall | N::MethodCall | N::StaticCall)
                    ) {
                        if let Some(value) = metadata::literal(&other.text().to_string()) {
                            let values = self.comparison_values(call);
                            if !values.is_empty() && !values.contains(&value) {
                                self.problem(
                                    UNEXPECTED_RETURN_VALUE,
                                    node.text_range(),
                                    "Compared value is not among the declared expected return values".into(),
                                );
                            }
                        }
                        break;
                    }
                }
            }
        }
        match op.text() {
            "/" | "%" => {
                if bin.rhs().is_some_and(|r| is_zero(r.syntax())) {
                    self.problem(
                        DIVISION_BY_ZERO,
                        node.text_range(),
                        "Division by zero".into(),
                    );
                }
            }
            "==" | "!=" => {
                let strict = if op.text() == "==" { "===" } else { "!==" };
                self.fix(
                    LOOSE_COMPARISON,
                    op.text_range(),
                    format!("Loose comparison '{}'; consider '{strict}'", op.text()),
                    &format!("Replace with '{strict}'"),
                    vec![(op.text_range(), strict.into())],
                );
            }
            _ => {}
        }
    }

    fn this_in_static(&mut self, node: &PhpSyntaxNode) {
        if first_token(node).is_none_or(|t| t.text() != "$this") {
            return;
        }
        for a in node.ancestors() {
            match kind(&a) {
                // Closures may be bound to an object.
                Some(N::Closure | N::ArrowFunction) => {
                    let is_static = first_token(&a).is_some_and(|t| t.kind() == T::Static);
                    if !is_static {
                        return;
                    }
                }
                Some(N::MethodDecl) => {
                    if ast::MethodDecl::cast(a)
                        .and_then(|m| m.modifiers())
                        .is_some_and(|m| m.has(Modifier::Static))
                    {
                        self.problem(
                            THIS_IN_STATIC,
                            node.text_range(),
                            "'$this' cannot be used in a static method".into(),
                        );
                    }
                    return;
                }
                Some(N::FunctionDecl) => {
                    self.problem(
                        THIS_IN_STATIC,
                        node.text_range(),
                        "'$this' cannot be used outside a class".into(),
                    );
                    return;
                }
                Some(N::ClassDecl | N::TraitDecl | N::EnumDecl | N::AnonymousClass) => return,
                _ => {}
            }
        }
    }

    fn match_expr(&mut self, node: &PhpSyntaxNode) {
        let Some(m) = ast::MatchExpr::cast(node.clone()) else {
            return;
        };
        let arms: Vec<ast::MatchArm> = m.arms().collect();
        if arms.iter().any(|a| a.is_default()) {
            return;
        }
        let Some(subject) = m.subject() else { return };
        let Some(ty) = self.type_of(subject.syntax()) else {
            return;
        };
        let Some(classes) = self.known_classes(&ty) else {
            return;
        };
        let [enum_] = classes.as_slice() else { return };
        if enum_.kind != ClassKind::Enum {
            return;
        }
        let mut covered = HashSet::new();
        for arm in &arms {
            let exprs = arm.exprs();
            let conditions = &exprs[..exprs.len().saturating_sub(1)];
            for c in conditions {
                let Expr::ClassConstFetch(fetch) = c else {
                    return;
                };
                let (Some(class), Some(name)) = (fetch.class(), fetch.name()) else {
                    return;
                };
                let written = name_text(&class);
                let fqn = match written.to_ascii_lowercase().as_str() {
                    "self" | "static" => self
                        .enclosing_class(node)
                        .map(|c| c.fqn.clone())
                        .unwrap_or_default(),
                    _ => self.names(node).resolve_class_name(&written),
                };
                if !fqn.eq_ignore_ascii_case(&enum_.fqn) {
                    return;
                }
                covered.insert(name.name());
            }
        }
        let missing: Vec<&str> = enum_
            .constants
            .iter()
            .filter(|c| c.is_case && !covered.contains(&c.name))
            .map(|c| c.name.as_str())
            .collect();
        if missing.is_empty() {
            return;
        }
        let arm_list = node.children().find(|c| kind(c) == Some(N::MatchArmList));
        let close = arm_list
            .as_ref()
            .and_then(|l| ast::token(l, T::RBrace))
            .map(|t| t.text_range().start());
        let short = &enum_.name;
        let message = format!(
            "Match is not exhaustive: missing {}",
            missing
                .iter()
                .map(|c| format!("{short}::{c}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        match close {
            Some(at) => {
                let insertion: String = missing
                    .iter()
                    .map(|c| {
                        format!(
                            "    {short}::{c} => throw new \\LogicException('Not implemented'),\n"
                        )
                    })
                    .collect();
                let before = &self.text[..usize::from(at)];
                let prefix = if before.trim_end().ends_with(',') || before.trim_end().ends_with('{')
                {
                    ""
                } else {
                    ","
                };
                self.fix(
                    NON_EXHAUSTIVE_MATCH,
                    node.text_range(),
                    message,
                    "Add the missing arms",
                    vec![(TextRange::empty(at), format!("{prefix}\n{insertion}"))],
                );
            }
            None => self.problem(NON_EXHAUSTIVE_MATCH, node.text_range(), message),
        }
    }

    fn printf(&mut self, node: &PhpSyntaxNode, args: Option<ast::ArgList>, stream_first: bool) {
        let Some(args) = args else { return };
        let list: Vec<ast::Arg> = args.args().collect();
        if list.iter().any(|a| a.is_spread() || a.name().is_some()) {
            return;
        }
        let format_index = usize::from(stream_first);
        let Some(Expr::Literal(literal)) = list.get(format_index).and_then(|a| a.value()) else {
            return;
        };
        if literal.kind() != Some(ast::LiteralKind::String) {
            return;
        }
        let Some(token) = literal.token() else { return };
        let raw = token.text();
        if raw.len() < 2 {
            return;
        }
        let Some(needed) = printf_arguments(&raw[1..raw.len() - 1]) else {
            return;
        };
        let given = list.len() - format_index - 1;
        if given != needed {
            self.problem(
                PRINTF_ARGUMENTS,
                node.text_range(),
                format!("The format expects {needed} argument(s), {given} given"),
            );
        }
    }

    fn expr_stmt(&mut self, node: &PhpSyntaxNode) {
        let Some(expr) = ast::ExprStmt::cast(node.clone()).and_then(|s| s.expr()) else {
            return;
        };
        if let Expr::NewExpr(new) = &expr {
            if new.anonymous_class().is_none() {
                self.problem(
                    NEW_RESULT_UNUSED,
                    expr.syntax().text_range(),
                    "The created object is not used".into(),
                );
            }
        }
        if matches!(
            kind(expr.syntax()),
            Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall)
        ) && self.pure_call(expr.syntax())
        {
            self.problem(
                PURE_RESULT_UNUSED,
                expr.syntax().text_range(),
                "The result of this pure call is not used".into(),
            );
        }
    }

    // ----- unused code ---------------------------------------------------------------------

    fn unused_private_members(
        &mut self,
        node: &PhpSyntaxNode,
        class_like: &ClassLike,
        info: &ClassInfo,
    ) {
        // Used traits can reach private members through `$this`/`self::`.
        if !matches!(class_like, ClassLike::ClassDecl(_) | ClassLike::EnumDecl(_))
            || !info.traits.is_empty()
        {
            return;
        }
        let body = node.text().to_string();
        let tokens: Vec<PhpSyntaxToken> = node
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .collect();
        let identifier_uses = |name: &str, decl: TextRange, case_insensitive: bool| {
            tokens.iter().any(|t| {
                t.text_range() != decl
                    && (if case_insensitive {
                        t.text().eq_ignore_ascii_case(name)
                    } else {
                        t.text() == name
                    })
                    && t.parent()
                        .is_some_and(|p| !matches!(kind(&p), Some(N::MethodDecl | N::ConstItem)))
            })
        };
        let in_string = |name: &str| {
            body.contains(&format!("'{name}'")) || body.contains(&format!("\"{name}\""))
        };
        let class_name = class_like.name().map(|n| n.name()).unwrap_or_default();
        for method in info
            .methods
            .iter()
            .filter(|m| m.visibility == Visibility::Private && !m.magic)
        {
            if method.name.starts_with("__") {
                continue;
            }
            if !identifier_uses(&method.name, method.location.range, true)
                && !in_string(&method.name)
            {
                self.problem(
                    UNUSED_PRIVATE_METHOD,
                    method.location.range,
                    format!(
                        "Private method '{class_name}::{}' is never used",
                        method.name
                    ),
                );
            }
        }
        for property in info
            .properties
            .iter()
            .filter(|p| p.visibility == Visibility::Private && !p.magic)
        {
            let name = &property.name;
            let used = tokens.iter().any(|t| {
                t.text_range() != property.location.range
                    && ((t.text() == name
                        && t.parent().is_some_and(|p| kind(&p) == Some(N::Identifier)))
                        || (t.text() == format!("${name}")
                            && t.parent()
                                .and_then(|p| p.parent())
                                .is_some_and(|pp| kind(&pp) == Some(N::StaticPropertyFetch))))
            });
            if !used && !in_string(name) {
                self.problem(
                    UNUSED_PRIVATE_FIELD,
                    property.location.range,
                    format!("Private property '{class_name}::${name}' is never used"),
                );
            }
        }
        for constant in info
            .constants
            .iter()
            .filter(|c| c.visibility == Visibility::Private && !c.is_case)
        {
            if !identifier_uses(&constant.name, constant.location.range, false)
                && !in_string(&constant.name)
            {
                self.problem(
                    UNUSED_PRIVATE_CONSTANT,
                    constant.location.range,
                    format!(
                        "Private constant '{class_name}::{}' is never used",
                        constant.name
                    ),
                );
            }
        }
    }

    fn unused_imports(&mut self) {
        // Names used in code (first segment), and words in PHPDoc/attributes.
        let mut used: HashSet<String> = HashSet::new();
        let mut doc_words: HashSet<String> = HashSet::new();
        for e in self.root.descendants_with_tokens() {
            let Some(t) = e.into_token() else { continue };
            match t.kind().token() {
                Some(T::DocComment | T::Comment) => {
                    for word in t
                        .text()
                        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\\'))
                    {
                        if let Some(first) = word.trim_start_matches('\\').split('\\').next() {
                            if !first.is_empty() {
                                doc_words.insert(first.to_ascii_lowercase());
                            }
                        }
                    }
                }
                Some(T::String | T::NameQualified | T::NameRelative) => {
                    let parent = t.parent();
                    let in_use = t.parent_ancestors().any(|a| kind(&a) == Some(N::UseDecl));
                    let namespace_name = parent
                        .as_ref()
                        .and_then(|p| p.parent())
                        .is_some_and(|pp| kind(&pp) == Some(N::NamespaceDecl));
                    // Only names in code positions (not member or constant identifiers).
                    let is_name = parent.as_ref().is_some_and(|p| kind(p) == Some(N::Name));
                    if is_name && !in_use && !namespace_name {
                        if let Some(first) = t.text().split('\\').next() {
                            used.insert(first.to_ascii_lowercase());
                        }
                    }
                }
                _ => {}
            }
        }
        let uses: Vec<ast::UseDecl> = self
            .root
            .descendants()
            .filter_map(ast::UseDecl::cast)
            .filter(|u| {
                !u.syntax().ancestors().any(|a| {
                    matches!(
                        kind(&a),
                        Some(
                            N::ClassDecl
                                | N::TraitDecl
                                | N::EnumDecl
                                | N::FunctionDecl
                                | N::MethodDecl
                                | N::Closure
                        )
                    )
                })
            })
            .collect();
        for decl in uses {
            let clauses: Vec<ast::UseClause> = decl
                .clauses()
                .chain(decl.groups().flat_map(|g| g.clauses().collect::<Vec<_>>()))
                .collect();
            let single = clauses.len() == 1 && decl.groups().next().is_none();
            for clause in clauses {
                let Some(name) = clause.name() else { continue };
                let written = name_text(name.syntax());
                let alias = clause
                    .alias()
                    .map(|a| a.name())
                    .unwrap_or_else(|| short_name(&written).to_owned());
                let lower = alias.to_ascii_lowercase();
                if used.contains(&lower) || doc_words.contains(&lower) {
                    continue;
                }
                let message = format!(
                    "Import '{}' is never used",
                    written.trim_start_matches('\\')
                );
                if single {
                    let mut range = decl.syntax().text_range();
                    let end = usize::from(range.end());
                    if self.text[end..].starts_with('\n') {
                        range = TextRange::new(range.start(), range.end() + TextSize::from(1));
                    }
                    self.fix(
                        UNUSED_IMPORT,
                        clause.syntax().text_range(),
                        message,
                        "Remove unused import",
                        vec![(range, String::new())],
                    );
                } else {
                    self.problem(UNUSED_IMPORT, clause.syntax().text_range(), message);
                }
            }
        }
    }
}

fn visibility_word(v: Visibility) -> &'static str {
    match v {
        Visibility::Public => "public",
        Visibility::Protected => "protected or weaker",
        Visibility::Private => "private",
    }
}

/// A literal `0` / `0.0` (possibly parenthesized).
fn is_zero(node: &PhpSyntaxNode) -> bool {
    match kind(node) {
        Some(N::ParenExpr) => node.children().next().is_some_and(|c| is_zero(&c)),
        Some(N::Literal) => first_token(node).is_some_and(|t| {
            matches!(t.kind().token(), Some(T::LNumber | T::DNumber))
                && t.text()
                    .replace('_', "")
                    .parse::<f64>()
                    .is_ok_and(|v| v == 0.0)
        }),
        _ => false,
    }
}

/// Descendants of `node` that belong to its function scope (not to nested
/// functions, classes or closures; arrow functions share the scope).
fn own_descendants(node: &PhpSyntaxNode) -> impl Iterator<Item = PhpSyntaxNode> {
    let mut out = Vec::new();
    let mut stack: Vec<PhpSyntaxNode> = node.children().collect();
    stack.reverse();
    while let Some(n) = stack.pop() {
        let nested = matches!(
            kind(&n),
            Some(
                N::FunctionDecl
                    | N::ClassDecl
                    | N::InterfaceDecl
                    | N::TraitDecl
                    | N::EnumDecl
                    | N::AnonymousClass
                    | N::MethodDecl
            )
        );
        let closure = kind(&n) == Some(N::Closure);
        out.push(n.clone());
        if nested {
            continue;
        }
        if closure {
            // The closure's `use` list belongs to this scope; its body not.
            if let Some(list) = n.children().find(|c| kind(c) == Some(N::ClosureUseList)) {
                stack.push(list);
            }
            continue;
        }
        let mut children: Vec<PhpSyntaxNode> = n.children().collect();
        children.reverse();
        stack.extend(children);
    }
    out.into_iter()
}

enum Role {
    /// Assigned (`simple`: by a plain `$x = …`).
    Defined {
        simple: bool,
    },
    /// Compound assignment, increments, by-reference arguments.
    DefinedAndRead,
    Read,
    /// Inside `isset()` / `empty()`.
    Guard,
}

/// How a variable occurrence uses the variable.
fn variable_role(node: &PhpSyntaxNode) -> Role {
    let mut child = node.clone();
    for parent in node.ancestors().skip(1) {
        match kind(&parent) {
            Some(N::IssetExpr | N::EmptyExpr | N::UnsetStmt) => return Role::Guard,
            Some(N::AssignExpr) => {
                let is_target = parent.first_child().as_ref() == Some(&child);
                if !is_target {
                    return Role::Read;
                }
                let op = ast::AssignExpr::cast(parent.clone())
                    .and_then(|a| a.op())
                    .map(|t| t.text().to_string())
                    .unwrap_or_default();
                let direct = child == *node;
                return match op.as_str() {
                    "=" if direct => Role::Defined {
                        simple: !ast::AssignExpr::cast(parent.clone()).is_some_and(|a| a.by_ref()),
                    },
                    "=" => Role::Defined { simple: false },
                    "??=" => Role::DefinedAndRead,
                    _ if direct => Role::DefinedAndRead,
                    _ => Role::Defined { simple: false },
                };
            }
            // Element/property paths of an assignment target: `$a[] = 1`, `$a->b = 1`.
            Some(N::ArrayDimFetch | N::StaticPropertyFetch) => {
                if parent.first_child().as_ref() != Some(&child) {
                    return Role::Read;
                }
            }
            // `$object->property = …` uses the object.
            Some(N::PropertyFetch | N::NullsafePropertyFetch) => return Role::Read,
            Some(N::ListExpr | N::ArrayExpr | N::ArrayItem) => {}
            Some(N::ForeachStmt) => {
                let is_iterable = parent
                    .children()
                    .find(|c| Expr::can_cast(c.kind()))
                    .as_ref()
                    == Some(&child);
                return if is_iterable {
                    Role::Read
                } else {
                    Role::Defined { simple: false }
                };
            }
            // By-reference out parameters (`preg_match($p, $s, $m)`).
            Some(N::Arg) => {
                return if child == *node {
                    Role::DefinedAndRead
                } else {
                    Role::Read
                }
            }
            Some(N::PrefixExpr | N::PostfixExpr) => {
                let op = first_token(&parent)
                    .map(|t| t.text().to_string())
                    .unwrap_or_default();
                let last = ast::significant_tokens(&parent)
                    .last()
                    .map(|t| t.text().to_string())
                    .unwrap_or_default();
                if ["++", "--"].contains(&op.as_str()) || ["++", "--"].contains(&last.as_str()) {
                    return Role::DefinedAndRead;
                }
                return Role::Read;
            }
            _ => return Role::Read,
        }
        child = parent;
    }
    Role::Read
}

/// Arguments a printf-style format needs (None for formats it cannot judge).
fn printf_arguments(format: &str) -> Option<usize> {
    let bytes = format.as_bytes();
    let (mut i, mut count, mut max_position) = (0usize, 0usize, 0usize);
    while i < bytes.len() {
        if bytes[i] != b'%' {
            i += 1;
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'%' {
            i += 1;
            continue;
        }
        // Argnum `n$`.
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let mut positional = None;
        if i < bytes.len() && bytes[i] == b'$' && i > start {
            positional = format[start..i].parse::<usize>().ok();
            i += 1;
        } else {
            i = start;
        }
        // Flags, width, precision.
        while i < bytes.len() && matches!(bytes[i], b'-' | b'+' | b' ' | b'0') {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'\'' {
            i += 2;
        }
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b'*')
        {
            if bytes[i] == b'*' {
                return None;
            }
            i += 1;
        }
        if i >= bytes.len() || !b"bcdeEfFgGhHosuxX".contains(&bytes[i]) {
            return None;
        }
        i += 1;
        match positional {
            Some(p) => max_position = max_position.max(p),
            None => count += 1,
        }
    }
    Some(count.max(max_position))
}

#[cfg(test)]
mod tests;
