//! Type compatibility (roadmap "Type compatibility (P4)"): argument types
//! against declared parameter types, returned values against the declared
//! return type, property assignments against the declared property type,
//! illegal array key types, and signature compatibility of overriding
//! methods (parameter contravariance, return covariance, required
//! parameters, static-ness).
//!
//! Native declarations and compatible PHPDoc refinements are contracts.
//! Every proven member of an input union must fit its target; nullable
//! members remain visible unless current flow has proved them absent.
//! Vague values retain the existing conservative diagnostic suppression.

#[path = "generic_offset_arguments.rs"]
mod generic_offset_arguments;
#[path = "offset_access.rs"]
mod offset_access;

use std::sync::Arc;

use rustphp_semantic::php::model::{declared_type, ClassInfo, ClassKind, Location, Visibility};
use rustphp_semantic::php::names::NameRole;
use rustphp_semantic::php::{MemberKind, PhpType};
use rustphp_syntax::php::ast::{self, FunctionLike, PhpAstNode};
use rustphp_syntax::php::PhpSyntaxNode;

use super::registry::*;
use super::signature::{show, strict_types, Signature};
use super::{guarded, kind, name_text, own_descendants, Cx, N};

/// The function or method a call expression invokes.
pub(super) struct Callee {
    /// `strlen`, `Foo::bar`, `Foo::__construct`.
    pub display: String,
    pub location: Location,
    pub deprecated: bool,
}

impl Cx<'_> {
    /// Resolves the callee of a function, method, static or `new` call.
    pub(super) fn callee(&mut self, node: &PhpSyntaxNode) -> Option<Callee> {
        match kind(node)? {
            N::FuncCall => {
                let call = ast::FuncCall::cast(node.clone())?;
                let name = call.name()?;
                let written = name_text(name.syntax());
                let candidates = self
                    .names(node)
                    .resolve_function_or_constant(&written, NameRole::Function);
                let function = candidates
                    .iter()
                    .find_map(|name| self.db.function_at_level(name, self.options.level()))?;
                Some(Callee {
                    display: function.name.clone(),
                    location: function.location.clone(),
                    deprecated: function.deprecated,
                })
            }
            N::MethodCall | N::NullsafeMethodCall => {
                let object = node.first_child()?;
                let name = node
                    .children()
                    .find(|c| kind(c) == Some(N::Identifier))?
                    .text()
                    .to_string();
                let ty = self.type_of(&object)?.without_null();
                let classes = self.known_classes(&ty)?;
                if classes.len() != 1 {
                    return None;
                }
                let member = self.db.member(&ty, MemberKind::Method, name.trim())?;
                // Only the receiver's own hierarchy (not `@mixin` delegates).
                let declared_in_hierarchy = self
                    .implementation_chain(&classes[0])
                    .iter()
                    .chain(self.interfaces(&classes[0]).iter())
                    .any(|c| {
                        c.methods
                            .iter()
                            .any(|m| !m.magic && m.name.eq_ignore_ascii_case(name.trim()))
                    });
                if member.magic || !declared_in_hierarchy {
                    return None;
                }
                let deprecated = member.method.as_ref().is_some_and(|m| m.deprecated);
                Some(Callee {
                    display: format!("{}::{}", member.class.name, member.name),
                    location: member.location.clone(),
                    deprecated,
                })
            }
            N::StaticCall => {
                let call = ast::StaticCall::cast(node.clone())?;
                let class = call.class()?;
                if kind(&class) != Some(N::Name) {
                    return None;
                }
                let fqn = self.class_name_at(&class)?;
                let method = call.name()?.name();
                let member = self
                    .db
                    .member(&PhpType::named(fqn), MemberKind::Method, &method)?;
                if member.magic {
                    return None;
                }
                let deprecated = member.method.as_ref().is_some_and(|m| m.deprecated);
                Some(Callee {
                    display: format!("{}::{}", member.class.name, member.name),
                    location: member.location.clone(),
                    deprecated,
                })
            }
            N::NewExpr => {
                let new = ast::NewExpr::cast(node.clone())?;
                let class = new.class().filter(|c| kind(c) == Some(N::Name))?;
                let fqn = self.class_name_at(&class)?;
                let member =
                    self.db
                        .member(&PhpType::named(fqn), MemberKind::Method, "__construct")?;
                Some(Callee {
                    display: format!("{}::__construct", member.class.name),
                    location: member.location.clone(),
                    deprecated: member.method.as_ref().is_some_and(|m| m.deprecated),
                })
            }
            _ => None,
        }
    }

    /// The class a `Name` node in an expression refers to (`self`/`static`/`parent` too).
    pub(super) fn class_name_at(&mut self, name: &PhpSyntaxNode) -> Option<String> {
        let written = name_text(name);
        match written.to_ascii_lowercase().as_str() {
            "self" | "static" => self.enclosing_class(name).map(|c| c.fqn.clone()),
            "parent" => self.enclosing_class(name).and_then(|c| c.parent.clone()),
            _ => Some(self.names(name).resolve_class_name(&written)),
        }
    }

    /// The type a value is judged by, from sources that do not lie:
    /// literals, `new`, casts, closures, concatenation, native return types
    /// of called functions, native parameter types of unassigned
    /// parameters and native property types. `None` otherwise.
    pub(super) fn value_type(&mut self, node: &PhpSyntaxNode) -> Option<PhpType> {
        use rustphp_syntax::php::PhpTokenKind as T;
        if let Some(ty) = self.type_of(node).filter(|ty| {
            !ty.members().is_empty()
                && ty
                    .members()
                    .iter()
                    .all(|member| member.enum_identity().is_some())
        }) {
            return Some(ty);
        }
        let ty = match kind(node)? {
            N::ParenExpr => return node.children().next().and_then(|c| self.value_type(&c)),
            N::Literal => {
                let lit = ast::Literal::cast(node.clone())?;
                match lit.kind()? {
                    ast::LiteralKind::Int => {
                        rustphp_semantic::php::model::literal_type(&ast::Expr::Literal(lit.clone()))
                    }
                    ast::LiteralKind::Float => {
                        rustphp_semantic::php::model::literal_type(&ast::Expr::Literal(lit.clone()))
                    }
                    ast::LiteralKind::String => {
                        rustphp_semantic::php::model::literal_type(&ast::Expr::Literal(lit.clone()))
                    }
                    ast::LiteralKind::MagicConstant => return None,
                }
            }
            N::ConstFetch => {
                let text = node
                    .text()
                    .to_string()
                    .trim()
                    .trim_start_matches('\\')
                    .to_ascii_lowercase();
                match text.as_str() {
                    "null" => PhpType::Null,
                    "true" => PhpType::True,
                    "false" => PhpType::False,
                    _ => return None,
                }
            }
            N::InterpolatedString | N::Heredoc => PhpType::String,
            N::ArrayExpr => self
                .type_of(node)
                .filter(|ty| ty.collection_view().is_some())
                .unwrap_or_else(PhpType::mixed_array),
            N::Closure | N::ArrowFunction => self
                .type_of(node)
                .unwrap_or_else(|| PhpType::named("Closure")),
            N::CastExpr => {
                let op = ast::CastExpr::cast(node.clone())?.op()?;
                match op.kind().token()? {
                    T::IntCast => PhpType::Int,
                    T::DoubleCast => PhpType::Float,
                    T::StringCast => PhpType::String,
                    T::BoolCast => PhpType::Bool,
                    T::ArrayCast => PhpType::mixed_array(),
                    _ => return None,
                }
            }
            N::PrefixExpr => {
                let expression = ast::PrefixExpr::cast(node.clone())?;
                let value = expression.operand()?;
                let operand = self.value_type(value.syntax())?;
                match expression.op()?.kind().token()? {
                    T::Minus => operand.negate_integer(),
                    T::Plus => operand,
                    _ => return None,
                }
            }
            N::BinaryExpr => {
                if let Some(refined) = self
                    .type_of(node)
                    .filter(super::signature::documented_contract)
                {
                    return Some(refined);
                }
                let op = ast::BinaryExpr::cast(node.clone())?.op()?;
                if op.kind().token() == Some(T::Dot) {
                    PhpType::String
                } else {
                    return None;
                }
            }
            N::NewExpr => {
                let new = ast::NewExpr::cast(node.clone())?;
                let class = new.class().filter(|c| kind(c) == Some(N::Name))?;
                if name_text(&class).eq_ignore_ascii_case("static") {
                    return None;
                }
                let fqn = self.class_name_at(&class)?;
                self.db.class(&fqn)?;
                PhpType::named(fqn)
            }
            N::FuncCall | N::MethodCall | N::StaticCall | N::NullsafeMethodCall => {
                let args = node.children().find_map(ast::ArgList::cast)?;
                if args.is_first_class_callable() {
                    return Some(PhpType::named("Closure"));
                }
                let callee = self.callee(node)?;
                let sig = self.signature(&callee.location)?;
                let native = sig.returns.clone();
                let ret = self
                    .type_of(node)
                    .filter(|ty| {
                        super::signature::documented_contract(ty)
                            && native.as_ref().is_none_or(|native| {
                                self.db.template_default_compatible(ty, native)
                            })
                    })
                    .or(native)?;
                if kind(node) == Some(N::NullsafeMethodCall) {
                    PhpType::nullable(ret)
                } else {
                    ret
                }
            }
            N::Variable => {
                let name = ast::Variable::cast(node.clone())?.name();
                if name == "this" {
                    return None;
                }
                let func = node.ancestors().find_map(FunctionLike::cast)?;
                if matches!(func, FunctionLike::ArrowFunction(_)) {
                    return None;
                }
                let param = func
                    .params()
                    .find(|p| p.name().as_deref() == Some(name.as_str()))?;
                if param.is_variadic() {
                    return None;
                }
                let ty = param.ty();
                // Reassigned anywhere in the function: unknown.
                let body = func.body()?;
                let target = format!("${name}");
                let reassigned = body.syntax().descendants().any(|d| match kind(&d) {
                    Some(N::AssignExpr) => d
                        .first_child()
                        .is_some_and(|t| t.text().to_string().trim() == target),
                    Some(
                        N::ForeachStmt
                        | N::ListExpr
                        | N::GlobalStmt
                        | N::StaticVarStmt
                        | N::ClosureUse,
                    ) => d.text().to_string().contains(&target),
                    Some(N::Arg) => {
                        d.text().to_string().trim() == target
                            && d.parent().is_some_and(|l| {
                                l.parent().is_some_and(|c| {
                                    // By-reference out parameters of internal functions.
                                    ast::FuncCall::cast(c)
                                        .and_then(|c| c.name())
                                        .is_some_and(|n| {
                                            matches!(
                                                name_text(n.syntax()).to_ascii_lowercase().as_str(),
                                                "preg_match"
                                                    | "preg_match_all"
                                                    | "parse_str"
                                                    | "settype"
                                                    | "sort"
                                                    | "rsort"
                                                    | "usort"
                                                    | "uasort"
                                                    | "uksort"
                                                    | "ksort"
                                                    | "krsort"
                                                    | "asort"
                                                    | "arsort"
                                                    | "array_push"
                                                    | "array_unshift"
                                                    | "array_shift"
                                                    | "array_pop"
                                                    | "array_splice"
                                                    | "shuffle"
                                                    | "array_walk"
                                                    | "array_multisort"
                                                    | "str_replace"
                                                    | "str_ireplace"
                                                    | "preg_replace"
                                                    | "exec"
                                                    | "openssl_sign"
                                                    | "end"
                                                    | "reset"
                                                    | "next"
                                                    | "prev"
                                            )
                                        })
                                })
                            })
                    }
                    Some(N::PrefixExpr | N::PostfixExpr) => d.text().to_string().contains(&target),
                    _ => false,
                }) || body.syntax().descendants().any(|d| {
                    kind(&d) == Some(N::VariableVariable)
                        || (kind(&d) == Some(N::FuncCall)
                            && d.text().to_string().starts_with("extract"))
                });
                if reassigned {
                    return None;
                }
                let names = self.names(node);
                let declared = ty.map(|ty| declared_type(&ty, &names));
                if let Some(refined) = self.type_of(node).filter(|ty| {
                    super::signature::documented_contract(ty)
                        && declared
                            .as_ref()
                            .is_none_or(|native| self.db.template_default_compatible(ty, native))
                }) {
                    return Some(refined);
                }
                let declared = declared?;
                let declared = if param.default().is_some_and(|d| {
                    d.syntax()
                        .text()
                        .to_string()
                        .trim()
                        .eq_ignore_ascii_case("null")
                }) {
                    PhpType::nullable(declared)
                } else {
                    declared
                };
                // A nullable declaration must not reintroduce null after a
                // guard. Only use live facts that are a proven native subtype;
                // mixed/unresolved facts never assert a narrowing.
                let flow = self.type_of(node).filter(|flow| {
                    flow.is_known() && self.assignable(flow, &declared, true) == Some(true)
                });
                if param.by_ref() {
                    flow?
                } else {
                    flow.unwrap_or(declared)
                }
            }
            N::PropertyFetch => {
                let fetch = ast::PropertyFetch::cast(node.clone())?;
                let object = fetch.object()?;
                if object.syntax().text().to_string().trim() != "$this"
                    || super::rebound_this(object.syntax())
                {
                    return None;
                }
                let class = self.enclosing_class(node)?;
                let member = self.db.member(
                    &PhpType::named(class.fqn.clone()),
                    MemberKind::Property,
                    &fetch.name()?.name(),
                )?;
                if member.magic || member.class.kind == ClassKind::Trait {
                    return None;
                }
                let native = self.property_type(&member.location);
                let ty = if super::signature::documented_contract(&member.ty)
                    && native.as_ref().is_none_or(|native| {
                        self.db.template_default_compatible(&member.ty, native)
                    }) {
                    member.ty.clone()
                } else {
                    native?
                };
                // Keep nullable declarations unless the actual read has a
                // proven narrower flow type (for example inside a null guard).
                let ty = self
                    .type_of(node)
                    .filter(|flow| {
                        flow.is_known() && self.assignable(flow, &ty, true) == Some(true)
                    })
                    .unwrap_or(ty);
                match ty {
                    PhpType::SelfType => PhpType::named(member.class.fqn.clone()),
                    other => other,
                }
            }
            _ => return None,
        };
        let vague = |t: &PhpType| {
            matches!(
                t,
                PhpType::Static
                    | PhpType::SelfType
                    | PhpType::Parent
                    | PhpType::Template(_)
                    | PhpType::Mixed
            )
        };
        if ty.members().iter().any(|m| vague(m)) {
            return None;
        }
        Some(drop_overflow_float(ty))
    }

    /// Input compatibility is a subset relation: every possible value member
    /// must fit at least one target member. Share the relation used for native,
    /// generic, collection and callable compatibility rather than dropping null.
    fn accepts(&self, value: &PhpType, target: &PhpType, strict: bool) -> Option<bool> {
        self.assignable(value, target, strict)
    }

    pub(super) fn type_checks(&mut self, node: &PhpSyntaxNode) {
        match kind(node) {
            Some(
                N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall | N::NewExpr,
            ) => self.argument_types(node),
            Some(N::ReturnStmt) => self.return_type(node),
            Some(N::AssignExpr) => self.property_assignment(node),
            Some(N::ArrayDimFetch) => {
                self.array_key(node);
                self.offset_access(node);
                self.generic_offset_arguments(node);
            }
            Some(N::ArrayItem) => self.array_key(node),
            Some(N::MethodDecl) => self.signature_compatibility(node),
            _ => {}
        }
    }

    fn argument_types(&mut self, node: &PhpSyntaxNode) {
        let Some(args) = node.children().find_map(ast::ArgList::cast) else {
            return;
        };
        if args.is_first_class_callable() || args.is_partial_application() {
            return;
        }
        // Version-compatibility branches call APIs of other versions.
        if guarded(
            node,
            &[
                "class_exists",
                "interface_exists",
                "method_exists",
                "function_exists",
                "version_compare",
                "php_version",
            ],
        ) {
            return;
        }
        let Some(callee) = self.callee(node) else {
            return;
        };
        let Some(sig) = self.signature(&callee.location) else {
            return;
        };
        // Overloaded stub declarations (`strtr` with 2 or 3 parameters).
        if sig.in_stubs && self.overloaded(&callee) {
            return;
        }
        let actual = args
            .args()
            .map(|argument| {
                argument
                    .value()
                    .and_then(|value| self.type_of(value.syntax()))
                    .unwrap_or(PhpType::Mixed)
            })
            .collect::<Vec<_>>();
        let receiver = match kind(node) {
            Some(N::MethodCall | N::NullsafeMethodCall) => node
                .first_child()
                .and_then(|receiver| self.type_of(&receiver)),
            Some(N::StaticCall) => node.first_child().and_then(|receiver| {
                if kind(&receiver) == Some(N::Name) {
                    self.class_name_at(&receiver).map(PhpType::named)
                } else {
                    self.type_of(&receiver)
                }
            }),
            _ => None,
        };
        let context =
            self.db
                .dependent_call_context_at(&callee.location, receiver.as_ref(), node, &actual);
        let strict = strict_types(&self.root);
        let Some(arguments) = checked_arguments(&args) else {
            return;
        };
        let mut position = 0usize;
        for arg in arguments {
            let param = match arg.name {
                Some(name) => sig
                    .params
                    .iter()
                    .find(|p| p.name == name)
                    .or_else(|| sig.params.last().filter(|p| p.variadic)),
                None => {
                    let p = sig
                        .params
                        .get(position)
                        .or_else(|| sig.params.last().filter(|p| p.variadic));
                    position += 1;
                    p
                }
            };
            let Some(param) = param else { continue };
            let Some(target) = param.refinement.clone().or_else(|| param.ty.clone()) else {
                continue;
            };
            let value = arg.value;
            // The existing dependent context binds the original ArgList. Do
            // not claim dependent contracts from a newly flattened pack until
            // that context can prove the same expansion.
            if target.contains_dependent() && args.args().any(|a| a.is_spread()) {
                continue;
            }
            // Internal by-reference parameters can be output-only; their
            // stub input type is not proof of a required entry value. Native
            // user declarations, however, check references on call entry too.
            if param.by_ref && sig.in_stubs {
                continue;
            }
            let Some(ty) = self.value_type(&value) else {
                continue;
            };
            let target = self.db.evaluate_dependent_type(&target, &context);
            let target = if param.null_default && !target.is_nullable() {
                PhpType::nullable(target)
            } else {
                target
            };
            let checked = param
                .ty
                .as_ref()
                .map(|native| self.db.coerce_native_argument(&ty, native, &target, node))
                .filter(|value| !value.is_mixed())
                .unwrap_or_else(|| ty.clone());
            // Weak scalar compatibility does not admit a proven non-numeric
            // string at a native int/float boundary. Keep broad string values
            // unknown, and retain PHPDoc-only contracts' existing behavior.
            let invalid_numeric_input = match (&ty, param.ty.as_ref()) {
                (PhpType::StringLiteral(text), Some(native))
                    if text.len() <= 1024
                        && !native.members().is_empty()
                        && native.members().iter().all(|member| {
                            matches!(member, PhpType::Int | PhpType::Float | PhpType::Null)
                        }) =>
                {
                    let text = text
                        .trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
                    let spelling = if text.contains(['.', 'e', 'E']) {
                        text.to_string()
                    } else {
                        format!("{text}.0")
                    };
                    !text.bytes().any(|byte| byte.is_ascii_digit())
                        || text.contains('_')
                        || rustphp_semantic::php::types::parse_float(&spelling).is_none()
                }
                _ => false,
            };
            if invalid_numeric_input || self.accepts(&checked, &target, strict) == Some(false) {
                self.problem(
                    ARGUMENT_TYPE,
                    value.text_range(),
                    format!(
                        "Expected parameter of type '{}', '{}' provided",
                        show(&target),
                        show(&ty)
                    ),
                );
            }
        }
    }

    fn return_type(&mut self, node: &PhpSyntaxNode) {
        let Some(ret) = ast::ReturnStmt::cast(node.clone()) else {
            return;
        };
        let Some(expr) = ret.expr() else { return };
        let Some(func) = node.ancestors().skip(1).find_map(FunctionLike::cast) else {
            return;
        };
        if matches!(func, FunctionLike::ArrowFunction(_)) {
            return;
        }
        let declared = func.return_type();
        let Some(body) = func.body() else { return };
        if own_descendants(body.syntax())
            .any(|n| matches!(kind(&n), Some(N::YieldExpr | N::YieldFromExpr)))
        {
            return;
        }
        let names = self.names(node);
        let native = declared
            .as_ref()
            .map(|declared| declared_type(declared, &names));
        let mut doc_names = (*names).clone();
        for owner in func.syntax().ancestors() {
            if let Some(doc) = rustphp_syntax::php::query::doc_comment(&owner) {
                doc_names
                    .templates
                    .extend(rustphp_semantic::php::phpdoc::template_names(doc.text()));
            }
        }
        let documented = rustphp_syntax::php::query::doc_comment(func.syntax())
            .and_then(|doc| {
                rustphp_semantic::php::phpdoc::parse(doc.text(), &doc_names).return_type
            })
            .filter(|ty| {
                super::signature::documented_contract(ty)
                    && native
                        .as_ref()
                        .is_none_or(|native| self.db.template_default_compatible(ty, native))
            });
        let Some(target) = documented.or(native) else {
            return;
        };
        if matches!(target, PhpType::Void | PhpType::Never) {
            if matches!(target, PhpType::Void) {
                let null = expr
                    .syntax()
                    .text()
                    .to_string()
                    .trim()
                    .eq_ignore_ascii_case("null");
                let range = node.text_range();
                if null {
                    self.fix(
                        RETURN_TYPE,
                        range,
                        "A void function must not return a value".into(),
                        "Replace with 'return;'",
                        vec![(range, "return;".into())],
                    );
                } else {
                    self.problem(
                        RETURN_TYPE,
                        range,
                        "A void function must not return a value".into(),
                    );
                }
            }
            return;
        }
        let Some(ty) = self.value_type(expr.syntax()) else {
            return;
        };
        let target = match (&target, self.enclosing_class(node)) {
            (PhpType::SelfType | PhpType::Static, Some(class))
                if matches!(target, PhpType::SelfType) =>
            {
                PhpType::named(class.fqn.clone())
            }
            _ => target,
        };
        let strict = strict_types(&self.root);
        if self.accepts(&ty, &target, strict) == Some(false) {
            self.problem(
                RETURN_TYPE,
                expr.syntax().text_range(),
                format!(
                    "Return value of type '{}' is not compatible with the declared '{}'",
                    show(&ty),
                    show(&target)
                ),
            );
        }
    }

    /// Whether the callee's file declares the same function or method twice.
    fn overloaded(&self, callee: &Callee) -> bool {
        let Some(parse) = self.db.parse(&callee.location.path) else {
            return false;
        };
        let root = parse.syntax_node();
        let name = callee
            .display
            .rsplit("::")
            .next()
            .unwrap_or(&callee.display)
            .to_ascii_lowercase();
        root.descendants()
            .filter(|n| matches!(kind(n), Some(N::FunctionDecl | N::MethodDecl)))
            .filter(|n| {
                n.children()
                    .find(|c| kind(c) == Some(N::Identifier))
                    .is_some_and(|i| i.text().to_string().trim().eq_ignore_ascii_case(&name))
            })
            .take(2)
            .count()
            > 1
    }

    /// The declared native type of the property declared at `location`.
    fn property_type(&mut self, location: &Location) -> Option<PhpType> {
        let parse = self.db.parse(&location.path)?;
        let root = parse.syntax_node();
        let covering = rustphp_syntax::php::query::covering_node(&root, location.range);
        let decl = covering
            .ancestors()
            .find(|n| matches!(kind(n), Some(N::PropertyDecl | N::Param)))?;
        let names = rustphp_semantic::php::names::NameContext::at(&root, decl.text_range().start());
        let ty = match kind(&decl)? {
            N::PropertyDecl => ast::PropertyDecl::cast(decl)?.ty()?,
            _ => ast::Param::cast(decl)?.ty()?,
        };
        Some(declared_type(&ty, &names))
    }

    fn property_assignment(&mut self, node: &PhpSyntaxNode) {
        let Some(assign) = ast::AssignExpr::cast(node.clone()) else {
            return;
        };
        if assign.op().is_none_or(|op| op.text() != "=") || assign.by_ref() {
            return;
        }
        let (Some(target), Some(value)) = (assign.target(), assign.value()) else {
            return;
        };
        let member = match &target {
            ast::Expr::PropertyFetch(fetch) => {
                let (Some(object), Some(name)) = (fetch.object(), fetch.name()) else {
                    return;
                };
                let Some(ty) = self.type_of(object.syntax()) else {
                    return;
                };
                let ty = ty.without_null();
                if self.known_classes(&ty).is_none_or(|c| c.len() != 1) {
                    return;
                }
                self.db.member(&ty, MemberKind::Property, &name.name())
            }
            _ => return,
        };
        let Some(member) = member.filter(|m| !m.magic) else {
            return;
        };
        let native = self.property_type(&member.location);
        let declared = if super::signature::documented_contract(&member.ty)
            && native
                .as_ref()
                .is_none_or(|native| self.db.template_default_compatible(&member.ty, native))
        {
            Some(member.ty.clone())
        } else {
            native
        };
        let Some(declared) = declared else {
            return;
        };
        let Some(ty) = self.value_type(value.syntax()) else {
            return;
        };
        let declared = match declared {
            PhpType::SelfType => PhpType::named(member.class.fqn.clone()),
            other => other,
        };
        let strict = strict_types(&self.root);
        if self.accepts(&ty, &declared, strict) == Some(false) {
            self.problem(
                PROPERTY_TYPE,
                value.syntax().text_range(),
                format!(
                    "Cannot assign '{}' to property '${}' of type '{}'",
                    show(&ty),
                    member.name,
                    show(&declared)
                ),
            );
        }
    }

    fn array_key(&mut self, node: &PhpSyntaxNode) {
        let key = match kind(node) {
            Some(N::ArrayDimFetch) => {
                // `$a[key]`: the second child expression.
                let mut children = node.children();
                let _base = children.next();
                children.next()
            }
            Some(N::ArrayItem) => ast::ArrayItem::cast(node.clone())
                .and_then(|i| i.key())
                .map(|k| k.syntax().clone()),
            _ => None,
        };
        let Some(key) = key else { return };
        if guarded(node, &["is_array", "is_object"]) {
            return;
        }
        let Some(ty) = self.value_type(&key) else {
            return;
        };
        let illegal = ty.members().iter().all(|m| {
            m.collection_view().is_some()
                || matches!(m, PhpType::Object | PhpType::AnonymousClass(_))
                || matches!(m, PhpType::Named { fqn, .. } if self.db.class(fqn).is_some())
        });
        // Objects inside `SplObjectStorage`/`WeakMap`/`ArrayAccess` receivers are fine.
        if illegal && kind(node) == Some(N::ArrayDimFetch) {
            if let Some(base) = node.first_child() {
                // Offset receiver facts are captured before writes. A plain
                // local need not have a native parameter declaration to prove
                // it currently holds an array; object receivers remain exempt.
                let receiver = self
                    .types(node)
                    .offset_receivers
                    .get(&node.text_range())
                    .cloned()
                    .or_else(|| self.type_of(&base));
                match receiver {
                    Some(t)
                        if !t.members().is_empty()
                            && t.members().iter().all(|m| {
                                m.collection_view().is_some() || matches!(m, PhpType::Null)
                            }) => {}
                    _ => return,
                }
            }
        }
        if illegal {
            self.problem(
                ARRAY_KEY_TYPE,
                key.text_range(),
                format!("Illegal array key type '{}'", show(&ty)),
            );
        }
    }

    /// Parameter contravariance, return covariance, required parameters
    /// and static-ness of a method against the methods it overrides.
    fn signature_compatibility(&mut self, node: &PhpSyntaxNode) {
        let Some(decl) = ast::MethodDecl::cast(node.clone()) else {
            return;
        };
        let Some(name_node) = decl.name() else { return };
        let name = name_node.name();
        let Some(info) = self.enclosing_class(node) else {
            return;
        };
        let lower = name.to_ascii_lowercase();
        let Some(own) = info
            .methods
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(&name) && !m.magic)
            .cloned()
        else {
            return;
        };
        if own.location.range != name_node.syntax().text_range() {
            return;
        }
        let chain = self.implementation_chain(&info);
        let interfaces = self.interfaces(&info);
        let mut parents: Vec<(Arc<ClassInfo>, Location, bool)> = Vec::new();
        if let Some((class, method)) = chain[1..]
            .iter()
            .filter(|c| c.kind == ClassKind::Class)
            .find_map(|c| {
                c.methods
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(&name) && !m.magic)
                    .map(|m| (c.clone(), m.clone()))
            })
        {
            if method.visibility != Visibility::Private
                && (lower != "__construct" || method.is_abstract)
            {
                parents.push((class, method.location.clone(), method.is_abstract));
            }
        }
        for iface in interfaces.iter().filter(|i| i.fqn != info.fqn) {
            if lower == "__construct" {
                continue;
            }
            if let Some(m) = iface
                .methods
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(&name) && !m.magic)
            {
                parents.push((iface.clone(), m.location.clone(), true));
            }
        }
        if parents.is_empty() {
            return;
        }
        let Some(child) = self.signature(&own.location) else {
            return;
        };
        let range = name_node.syntax().text_range();
        for (parent_class, location, _) in parents {
            let Some(parent) = self.signature(&location) else {
                continue;
            };
            if let Some(reason) = self.incompatibility(&child, &parent, &info, &parent_class) {
                self.problem(
                    SIGNATURE_MISMATCH,
                    range,
                    format!(
                        "Declaration of '{}::{}' must be compatible with '{}::{}': {reason}",
                        info.name, own.name, parent_class.name, own.name
                    ),
                );
                break;
            }
        }
    }

    fn incompatibility(
        &self,
        child: &Signature,
        parent: &Signature,
        class: &ClassInfo,
        parent_class: &ClassInfo,
    ) -> Option<String> {
        if child.is_static != parent.is_static {
            return Some(if child.is_static {
                "it must not be static".into()
            } else {
                "it must be static".into()
            });
        }
        let required = |s: &Signature| {
            s.params
                .iter()
                .filter(|p| !p.has_default && !p.variadic)
                .count()
        };
        if required(child) > required(parent) && !parent.params.iter().any(|p| p.variadic) {
            return Some(format!(
                "it requires {} parameter(s), the parent {}",
                required(child),
                required(parent)
            ));
        }
        if parent.in_stubs {
            // Internal signatures differ by language level; not judged.
            return None;
        }
        let resolve = |t: &PhpType, owner: &ClassInfo| match t {
            PhpType::SelfType => PhpType::named(owner.fqn.clone()),
            other => other.clone(),
        };
        for (c, p) in child.params.iter().zip(parent.params.iter()) {
            if c.variadic || p.variadic {
                break;
            }
            match (&c.ty, &p.ty) {
                (Some(ct), None) if !ct.is_mixed() => {
                    return Some(format!("parameter '${}' must accept any type", c.name));
                }
                (Some(ct), Some(pt)) => {
                    let ct = resolve(ct, class);
                    let pt = resolve(pt, parent_class);
                    let pt = if p.null_default && !pt.is_nullable() {
                        PhpType::nullable(pt)
                    } else {
                        pt
                    };
                    let ct = if c.null_default && !ct.is_nullable() {
                        PhpType::nullable(ct)
                    } else {
                        ct
                    };
                    if self.assignable(&pt, &ct, true) == Some(false) {
                        return Some(format!(
                            "parameter '${}' of type '{}' must accept '{}'",
                            c.name,
                            show(&ct),
                            show(&pt)
                        ));
                    }
                }
                _ => {}
            }
        }
        match (&child.returns, &parent.returns) {
            (None, Some(pt)) if !matches!(pt, PhpType::Mixed) => {
                Some(format!("the return type must be '{}'", show(pt)))
            }
            (Some(PhpType::Never), Some(_)) => None,
            (Some(ct), Some(pt)) => {
                let ct = resolve(ct, class);
                let pt = resolve(pt, parent_class);
                if matches!(pt, PhpType::Void) != matches!(ct, PhpType::Void) {
                    return Some(format!("the return type must be '{}'", show(&pt)));
                }
                (self.assignable(&ct, &pt, true) == Some(false)).then(|| {
                    format!(
                        "return type '{}' is not a subtype of '{}'",
                        show(&ct),
                        show(&pt)
                    )
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "scalar_contract_tests.rs"]
mod scalar_contract_tests;

#[cfg(test)]
#[path = "dependent_contract_tests.rs"]
mod dependent_contract_tests;

#[cfg(test)]
#[path = "float_contract_tests.rs"]
mod float_contract_tests;

#[cfg(test)]
#[path = "enum_case_contract_tests.rs"]
mod enum_case_contract_tests;

struct CheckedArgument {
    name: Option<String>,
    value: PhpSyntaxNode,
}

/// A dynamic pack can change all subsequent binding positions. Expand only
/// bounded literal arrays with proven PHP keys; preserve insertion order and
/// duplicate-key replacement. No inferred iterable shape is assumed exact.
fn checked_arguments(args: &ast::ArgList) -> Option<Vec<CheckedArgument>> {
    let mut result = Vec::new();
    let mut named = std::collections::BTreeSet::new();
    let mut saw_named = false;
    for arg in args.args() {
        let value = arg.value()?;
        let items = if arg.is_spread() {
            let Some(pack) = literal_pack(value.syntax(), 0) else {
                break;
            };
            pack.into_iter()
                .map(|(key, value)| CheckedArgument {
                    name: match key {
                        PackKey::Integer(_) => None,
                        PackKey::Name(name) => Some(name),
                    },
                    value,
                })
                .collect()
        } else {
            vec![CheckedArgument {
                name: arg.name().map(|name| name.name()),
                value: value.syntax().clone(),
            }]
        };
        for argument in items {
            if let Some(name) = &argument.name {
                if !named.insert(name.clone()) {
                    return None;
                }
                saw_named = true;
            } else if saw_named {
                return None;
            }
            result.push(argument);
            if result.len() > 256 {
                return None;
            }
        }
    }
    Some(result)
}
#[derive(PartialEq, Eq)]
enum PackKey {
    Integer(i64),
    Name(String),
}
fn literal_pack(node: &PhpSyntaxNode, depth: usize) -> Option<Vec<(PackKey, PhpSyntaxNode)>> {
    if depth > 8 {
        return None;
    }
    if kind(node) == Some(N::ParenExpr) {
        return literal_pack(&node.first_child()?, depth + 1);
    }
    let array = ast::ArrayExpr::cast(node.clone())?;
    let mut items: Vec<(PackKey, PhpSyntaxNode)> = Vec::new();
    let mut next = 0i64;
    for item in array.items() {
        let value = item.value()?;
        let values = if item.is_spread() {
            literal_pack(value.syntax(), depth + 1)?
                .into_iter()
                .map(|(key, value)| {
                    (
                        match key {
                            PackKey::Integer(_) => None,
                            name => Some(name),
                        },
                        value,
                    )
                })
                .collect()
        } else {
            let key = match item.key() {
                None => None,
                Some(expr) => Some(match rustphp_semantic::php::model::literal_type(&expr) {
                    PhpType::IntLiteral(value) if value >= 0 => PackKey::Integer(value),
                    PhpType::StringLiteral(value) => {
                        match value.parse::<i64>().ok().filter(|n| n.to_string() == value) {
                            Some(value) if value >= 0 => PackKey::Integer(value),
                            Some(_) => return None, // negative auto-index semantics vary by PHP version
                            None => PackKey::Name(value),
                        }
                    }
                    _ => return None,
                }),
            };
            vec![(key, value.syntax().clone())]
        };
        for (key, value) in values {
            let key = key.unwrap_or(PackKey::Integer(next));
            if let PackKey::Integer(index) = &key {
                next = next.max(index.checked_add(1)?);
            }
            if let Some(existing) = items.iter_mut().find(|(existing, _)| existing == &key) {
                existing.1 = value;
            } else {
                items.push((key, value));
            }
            if items.len() > 256 {
                return None;
            }
        }
    }
    Some(items)
}

#[cfg(test)]
#[path = "nullable_contract_tests.rs"]
mod nullable_contract_tests;

/// `int + int` infers `int<…>|float` because the sum may overflow to a float.
/// The reference IDE types integer arithmetic as `int`, so a range clamped at an `i64`
/// bound with the overflow `float` beside it is checked as its integer part:
/// `substr($s, $pos + 1)` is not an `int|float` argument.
fn drop_overflow_float(ty: PhpType) -> PhpType {
    let members = ty.members();
    if members.len() != 2 || !members.iter().any(|m| matches!(m, PhpType::Float)) {
        return ty;
    }
    let clamped = members.iter().find(|m| {
        !matches!(m, PhpType::Float)
            && m.integer_bounds()
                .is_some_and(|(min, max)| min == Some(i64::MIN) || max == Some(i64::MAX))
    });
    match clamped {
        Some(int) => (*int).clone(),
        None => ty,
    }
}
