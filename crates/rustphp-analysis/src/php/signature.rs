//! Declared (native) signatures and availability metadata of functions,
//! methods and classes, read from their declaration's syntax: the native
//! parameter and return types (PHPDoc types are hints, not contracts), the
//! The bundled stubs' `@since` / `@removed` / `#[…StubsElementAvailable]`
//! / `#[Deprecated]` / `#[LanguageLevelTypeAware]` metadata, `@deprecated`
//! and `@internal`.
//!
//! Also the type relation the type-compatibility checks use
//! ([`Cx::assignable`]), which answers `Some(false)` only when a value of
//! one type can never be accepted by the other.

use std::path::Path;
use std::sync::Arc;

use rustphp_core::TextRange;
use rustphp_semantic::php::PhpType;
use rustphp_semantic::php::model::{ClassKind, Location, declared_type};
use rustphp_semantic::php::names::NameContext;
use rustphp_syntax::php::PhpSyntaxNode;
use rustphp_syntax::php::ast::{self, FunctionLike, PhpAstNode};
use rustphp_syntax::php::query::doc_comment;

use super::{Cx, N, kind, name_text};

/// One declared parameter.
#[derive(Clone, Debug)]
pub(super) struct DeclParam {
    pub name: String,
    /// The native type (`None`: untyped, or language-level dependent in stubs).
    pub ty: Option<PhpType>,
    /// A legal PHPDoc scalar refinement; native override checks keep `ty`.
    pub refinement: Option<PhpType>,
    pub has_default: bool,
    /// The default is the literal `null`.
    pub null_default: bool,
    pub variadic: bool,
    pub by_ref: bool,
}

/// Availability and deprecation of a declaration.
#[derive(Clone, Debug, Default)]
pub(super) struct Meta {
    /// `@since 8.0` / `#[…StubsElementAvailable(from: '8.0')]`.
    pub since: Option<(u8, u8)>,
    /// `@removed 8.0` / `#[…StubsElementAvailable(to: '7.4')]` (the
    /// first version without it).
    pub removed: Option<(u8, u8)>,
    /// `@deprecated` / `#[Deprecated]` (with `since`, when given).
    pub deprecated: Option<Option<(u8, u8)>>,
    pub reason: Option<String>,
    /// `@internal`.
    pub internal: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Signature {
    pub params: Vec<DeclParam>,
    pub returns: Option<PhpType>,
    pub meta: Meta,
    pub in_stubs: bool,
    pub is_static: bool,
}

pub(super) fn is_stub_path(path: &Path) -> bool {
    rustphp_core::php_names::path_in_stubs(&path.to_string_lossy())
}

/// `'8.1'` / `"8"` → `(8, 1)`.
pub(super) fn parse_version(text: &str) -> Option<(u8, u8)> {
    let text = text.trim().trim_matches(['\'', '"']).trim();
    let mut parts = text.split('.');
    let major: u8 = parts.next()?.trim().parse().ok()?;
    let minor: u8 = parts
        .next()
        .and_then(|m| m.trim().parse().ok())
        .unwrap_or(0);
    Some((major, minor))
}

/// The value of a named attribute argument (`from: '8.0'`), as written.
fn attribute_arg(attribute: &ast::Attribute, name: &str) -> Option<String> {
    let args = attribute.args()?;
    for (index, arg) in args.args().enumerate() {
        let value = arg.value()?.syntax().text().to_string();
        match arg.name() {
            Some(n) if n.name().eq_ignore_ascii_case(name) => return Some(value),
            None if index == 0 && name == "#0" => return Some(value),
            _ => {}
        }
    }
    None
}

fn attribute_name(attribute: &ast::Attribute) -> String {
    attribute
        .name()
        .map(|n| {
            let text = name_text(n.syntax());
            text.rsplit('\\').next().unwrap_or(&text).to_string()
        })
        .unwrap_or_default()
}

/// Lower bound, inclusive legacy upper bound, and exclusive native upper bound.
type Availability = (Option<(u8, u8)>, Option<(u8, u8)>, Option<(u8, u8)>);

fn available_range(node: &PhpSyntaxNode) -> Availability {
    let mut from = None;
    let mut to = None;
    let mut until = None;
    for group in ast::children::<ast::AttributeGroup>(node) {
        for attribute in group.attributes() {
            let name = attribute_name(&attribute);
            if name == "Since" {
                from = attribute_arg(&attribute, "#0")
                    .and_then(|v| parse_version(&v))
                    .or(from);
            } else if name == "Until" {
                until = attribute_arg(&attribute, "#0")
                    .and_then(|v| parse_version(&v))
                    .or(until);
            } else if rustphp_core::php_names::is_availability_attribute(&name) {
                from = attribute_arg(&attribute, "from")
                    .or_else(|| attribute_arg(&attribute, "#0"))
                    .and_then(|v| parse_version(&v));
                to = attribute_arg(&attribute, "to").and_then(|v| parse_version(&v));
            }
        }
    }
    (from, to, until)
}

fn read_meta(node: &PhpSyntaxNode) -> Meta {
    let mut meta = Meta::default();
    if let Some(doc) = doc_comment(node) {
        for line in doc.text().lines() {
            // `/** @deprecated reason */` keeps its tag and closer on one line.
            let line = line.trim().trim_start_matches(['/', '*']).trim();
            let line = line.strip_suffix("*/").unwrap_or(line).trim_end();
            if let Some(rest) = line.strip_prefix("@since") {
                if meta.since.is_none() {
                    meta.since = parse_version(rest.split_whitespace().next().unwrap_or(""));
                }
            } else if let Some(rest) = line.strip_prefix("@removed") {
                meta.removed = parse_version(rest.split_whitespace().next().unwrap_or(""));
            } else if let Some(rest) = line.strip_prefix("@deprecated") {
                let rest = rest.trim();
                let since = rest.split_whitespace().next().and_then(parse_version);
                meta.deprecated = Some(since);
                let reason = if since.is_some() {
                    rest.split_once(char::is_whitespace)
                        .map(|(_, r)| r.trim())
                        .unwrap_or("")
                } else {
                    rest
                };
                if !reason.is_empty() {
                    meta.reason = Some(reason.to_string());
                }
            } else if line.starts_with("@internal") {
                meta.internal = true;
            }
        }
    }
    let (from, to, until) = available_range(node);
    meta.since = from.or(meta.since);
    meta.removed = until
        .or_else(|| to.and_then(|(major, minor)| minor.checked_add(1).map(|next| (major, next))))
        .or(meta.removed);
    for group in ast::children::<ast::AttributeGroup>(node) {
        for attr in group.attributes() {
            if attribute_name(&attr) == "Deprecated" {
                meta.deprecated =
                    Some(attribute_arg(&attr, "since").and_then(|v| parse_version(&v)));
                if let Some(reason) = attribute_arg(&attr, "message")
                    .or_else(|| attribute_arg(&attr, "reason"))
                    .or_else(|| attribute_arg(&attr, "#0"))
                {
                    meta.reason = Some(reason.trim_matches(['\'', '"']).to_owned());
                }
            }
        }
    }
    meta
}

/// The declaration node (function, method, class-like, constant) whose name is at `range`.
pub(super) fn declaration_at(root: &PhpSyntaxNode, range: TextRange) -> Option<PhpSyntaxNode> {
    let covering = rustphp_syntax::php::query::covering_node(root, range);
    covering.ancestors().find(|n| {
        matches!(
            kind(n),
            Some(
                N::FunctionDecl
                    | N::MethodDecl
                    | N::ClassDecl
                    | N::InterfaceDecl
                    | N::TraitDecl
                    | N::EnumDecl
                    | N::ClassConstDecl
                    | N::ConstDecl
                    | N::PropertyDecl
                    | N::EnumCase
            )
        )
    })
}

impl Cx<'_> {
    /// The declared signature of the function or method declared at `location`.
    pub(super) fn signature(&mut self, location: &Location) -> Option<Arc<Signature>> {
        let key = (location.path.clone(), location.range);
        if let Some(found) = self.signatures.get(&key) {
            return found.clone();
        }
        let found = self.read_signature(location).map(Arc::new);
        self.signatures.insert(key, found.clone());
        found
    }

    fn read_signature(&self, location: &Location) -> Option<Signature> {
        let parse = self.db.parse(&location.path)?;
        let root = parse.syntax_node();
        let decl = declaration_at(&root, location.range)?;
        let meta = read_meta(&decl);
        let in_stubs = is_stub_path(&location.path);
        let level = self.options.level();
        let func = FunctionLike::cast(decl.clone());
        let mut names = NameContext::at(&root, decl.text_range().start());
        let mut class_templates = Vec::new();
        for owner in decl.ancestors().skip(1).filter(|node| {
            matches!(
                kind(node),
                Some(N::ClassDecl | N::TraitDecl | N::InterfaceDecl | N::EnumDecl)
            )
        }) {
            if let Some(doc) = doc_comment(&owner) {
                class_templates.extend(rustphp_semantic::php::phpdoc::template_names(doc.text()));
            }
        }
        names.templates.extend(class_templates.iter().cloned());
        let local_templates = doc_comment(&decl)
            .map(|doc| rustphp_semantic::php::phpdoc::template_names(doc.text()))
            .unwrap_or_default();
        names.templates.extend(local_templates.iter().cloned());
        // Class templates are receiver contracts (`Collection<TKey, TValue>`
        // binds `TValue $element`); method-local templates shadow them and
        // remain call-inferred.
        let receiver_erasure: Vec<(String, PhpType)> = class_templates
            .iter()
            .filter(|name| !local_templates.contains(name))
            .map(|name| (name.clone(), PhpType::Mixed))
            .collect();
        let receiver_contract = |refined: &PhpType| {
            !receiver_erasure.is_empty()
                && *refined != refined.erase_templates()
                && refined.substitute(None, &receiver_erasure) == refined.erase_templates()
        };
        let doc =
            doc_comment(&decl).map(|doc| rustphp_semantic::php::phpdoc::parse(doc.text(), &names));
        let mut params = Vec::new();
        let mut returns = None;
        let mut is_static = false;
        if let Some(func) = &func {
            for param in func.params() {
                if in_stubs {
                    let (from, to, until) = available_range(param.syntax());
                    if from.is_some_and(|f| level < f)
                        || to.is_some_and(|t| level > t)
                        || until.is_some_and(|t| level >= t)
                    {
                        continue;
                    }
                }
                let level_aware = ast::children::<ast::AttributeGroup>(param.syntax())
                    .flat_map(|g| g.attributes().collect::<Vec<_>>())
                    .any(|a| attribute_name(&a) == "LanguageLevelTypeAware");
                let ty = param
                    .ty()
                    .filter(|_| !level_aware)
                    .map(|t| declared_type(&t, &names));
                let refinement = if level_aware {
                    None
                } else {
                    doc.as_ref()
                        .and_then(|doc| {
                            doc.params
                                .iter()
                                .find(|(name, _)| Some(name.as_str()) == param.name().as_deref())
                        })
                        .map(|(_, ty)| {
                            let mut context = self.db.dependent_context(Some(location), None);
                            context.preserve_unbound = true;
                            self.db.evaluate_dependent_type(ty, &context)
                        })
                        .filter(|refined| {
                            (documented_contract(refined) || receiver_contract(refined))
                                && ty.as_ref().is_none_or(|native| {
                                    self.db.template_default_compatible(refined, native)
                                })
                        })
                };
                let default = param.default();
                params.push(DeclParam {
                    name: param.name().unwrap_or_default(),
                    ty,
                    refinement,
                    has_default: default.is_some(),
                    null_default: default.as_ref().is_some_and(|d| {
                        d.syntax()
                            .text()
                            .to_string()
                            .trim()
                            .eq_ignore_ascii_case("null")
                    }),
                    variadic: param.is_variadic(),
                    by_ref: param.by_ref(),
                });
            }
            let level_aware = ast::children::<ast::AttributeGroup>(&decl)
                .flat_map(|g| g.attributes().collect::<Vec<_>>())
                .any(|a| attribute_name(&a) == "LanguageLevelTypeAware");
            if !level_aware {
                returns = func.return_type().map(|t| declared_type(&t, &names));
            }
            if let FunctionLike::MethodDecl(m) = func {
                is_static = m.modifiers().is_some_and(|m| m.has(ast::Modifier::Static));
            }
        }
        Some(Signature {
            params,
            returns,
            meta,
            in_stubs,
            is_static,
        })
    }

    /// Availability metadata of any declaration (classes too).
    pub(super) fn meta(&mut self, location: &Location) -> Option<Meta> {
        if let Some(sig) = self.signature(location) {
            return Some(sig.meta.clone());
        }
        None
    }

    /// Whether a value of type `value` can be passed where `target` is
    /// declared: `Some(false)` only when it never can. `strict`: the file
    /// declares `strict_types=1` (no scalar coercion).
    pub(super) fn assignable(
        &self,
        value: &PhpType,
        target: &PhpType,
        strict: bool,
    ) -> Option<bool> {
        use PhpType as P;
        if value.contains_dependent() || target.contains_dependent() {
            let context = rustphp_semantic::php::types::DependentContext::default();
            let resolved_value = self.db.evaluate_dependent_type(value, &context);
            let resolved_target = self.db.evaluate_dependent_type(target, &context);
            if &resolved_value != value || &resolved_target != target {
                return self.assignable(&resolved_value, &resolved_target, strict);
            }
            if matches!(value, P::Dependent(_)) || matches!(target, P::Dependent(_)) {
                return None;
            }
        }
        if !value.is_known() || !target.is_known() {
            return None;
        }
        let vague = |t: &P| {
            matches!(
                t,
                P::Template(_)
                    | P::Static
                    | P::SelfType
                    | P::Parent
                    | P::Intersection(_)
                    | P::Resource
            )
        };
        if vague(value) || vague(target) {
            return None;
        }
        if let P::ClassString(_) = value {
            return self.assignable(&P::String, target, strict);
        }
        if let P::ClassString(_) = target {
            return self.assignable(value, &P::String, strict);
        }
        // Unions: every value member must fit; one target member suffices.
        if let P::Union(members) = value {
            let mut all = Some(true);
            for m in members {
                match self.assignable(m, target, strict) {
                    Some(true) => {}
                    Some(false) => return Some(false),
                    None => all = None,
                }
            }
            return all;
        }
        if let P::Union(members) = target {
            let mut unknown = false;
            for m in members {
                match self.assignable(value, m, strict) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => unknown = true,
                }
            }
            return if unknown { None } else { Some(false) };
        }
        if let Some(relation) = self.db.enum_case_compatible(value, target) {
            return Some(relation);
        }
        if let Some(relation) = rustphp_semantic::php::types::scalar_compatible(value, target) {
            let value_base = value.base_type();
            let target_base = target.base_type();
            if !strict && value_base != target_base {
                if &target_base != target {
                    return None;
                }
                if &value_base != value {
                    return self.assignable(&value_base, &target_base, false);
                }
            } else {
                return if relation {
                    Some(true)
                } else if rustphp_semantic::php::types::scalar_disjoint(value, target) == Some(true)
                {
                    Some(false)
                } else {
                    None
                };
            }
        }
        if matches!(
            value,
            P::IntLiteral(_)
                | P::IntRange { .. }
                | P::StringLiteral(_)
                | P::NonEmptyString
                | P::NonFalsyString
        ) {
            return self.assignable(&value.base_type(), target, strict);
        }
        if matches!(
            target,
            P::IntLiteral(_)
                | P::IntRange { .. }
                | P::StringLiteral(_)
                | P::NonEmptyString
                | P::NonFalsyString
        ) {
            return match self.assignable(value, &target.base_type(), strict) {
                Some(false) => Some(false),
                _ => None,
            };
        }
        let scalar = |t: &P| {
            matches!(
                t,
                P::Int | P::Float | P::String | P::Bool | P::True | P::False
            )
        };
        if value.collection_view().is_some() && target.collection_view().is_some() {
            return rustphp_semantic::php::types::collection_compatible(
                value,
                target,
                |value, target| self.assignable(value, target, true),
            );
        }
        if value.collection_view().is_some() && matches!(target, P::Iterable { .. }) {
            return self.db.generic_compatible(value, target);
        }
        // Native arrays include shape/list/collection refinements. They never
        // coerce to a scalar or object, regardless of weak scalar mode.
        if value.collection_view().is_some()
            && (scalar(&target.base_type()) || matches!(target, P::Named { .. } | P::Object))
        {
            return Some(false);
        }
        if target.collection_view().is_some() && scalar(&value.base_type()) {
            return Some(false);
        }
        match (value, target) {
            (P::CallableSignature(value), P::CallableSignature(target)) => {
                rustphp_semantic::php::types::callable_compatible(value, target, |v, t| {
                    self.assignable(v, t, true)
                })
            }
            (P::CallableSignature(_), P::Callable) => Some(true),
            (P::CallableSignature(signature), P::Named { fqn, .. }) => {
                Some(signature.is_closure && fqn.eq_ignore_ascii_case("Closure"))
            }
            (P::CallableSignature(signature), P::Object) => Some(signature.is_closure),
            (
                P::Callable | P::Named { .. } | P::String | P::Array { .. } | P::Shape(_),
                P::CallableSignature(_),
            ) => None,
            (_, P::CallableSignature(_)) => Some(false),
            (_, P::Mixed) => Some(true),
            (P::Mixed | P::Never, _) => None,
            (P::Void, _) => None,
            (P::Null, P::Null) => Some(true),
            (P::Null, _) => Some(false),
            (_, P::Null) => Some(false),
            (P::True | P::False | P::Bool, P::Bool) => Some(true),
            (P::True, P::True) | (P::False, P::False) => Some(true),
            (P::True, P::False) | (P::False, P::True) => Some(false),
            (P::Int, P::Int) | (P::Float, P::Float) | (P::String, P::String) => Some(true),
            (P::Int, P::Float) => Some(true),
            (v, t) if scalar(v) && scalar(t) => Some(!strict),
            (P::String, P::Callable) => Some(true),
            (P::Array { .. } | P::Shape(_), P::Callable) => None,
            (P::Array { .. } | P::Shape(_), P::Array { .. } | P::Shape(_) | P::Iterable { .. }) => {
                Some(true)
            }
            (P::Array { .. } | P::Shape(_), t) if scalar(t) => Some(false),
            (P::Array { .. } | P::Shape(_), P::Named { .. } | P::Object) => Some(false),
            (v, P::Array { .. } | P::Shape(_) | P::Iterable { .. }) if scalar(v) => Some(false),
            (v, P::Named { fqn, .. }) if scalar(v) => {
                // Only `string` to `Stringable`-less classes is certain; scalars never are objects.
                let _ = fqn;
                Some(false)
            }
            (v, P::Object) if scalar(v) => Some(false),
            (v, P::Callable) if scalar(v) => Some(false),
            (P::Named { fqn, .. }, t) if scalar(t) => {
                // Objects with `__toString` coerce to `string` outside strict mode.
                if matches!(t, P::String) && !strict {
                    let stringable = self.db.is_subclass(fqn, "Stringable")
                        || self
                            .db
                            .member(
                                value,
                                rustphp_semantic::php::MemberKind::Method,
                                "__toString",
                            )
                            .is_some();
                    return if stringable {
                        Some(true)
                    } else if self
                        .db
                        .class(fqn)
                        .is_some_and(|c| c.kind == ClassKind::Class && c.is_final)
                    {
                        Some(false)
                    } else {
                        None
                    };
                }
                // A known final class or enum can never be a scalar.
                self.db.class(fqn).map(|_| false)
            }
            (
                P::Named { fqn: value_fqn, .. },
                P::Named {
                    fqn: target_fqn, ..
                },
            ) => {
                if matches!(value,P::Named{args,..} if !args.is_empty())
                    || matches!(target,P::Named{args,..} if !args.is_empty())
                {
                    return self.db.generic_compatible(value, target);
                }
                if value_fqn.eq_ignore_ascii_case(target_fqn) {
                    return Some(true);
                }
                let (Some(v), Some(t)) = (self.db.class(value_fqn), self.db.class(target_fqn))
                else {
                    return None;
                };
                if self.db.is_subclass(&v.fqn, &t.fqn) {
                    return Some(true);
                }
                // A subclass of the value's class might implement the target
                // interface (or extend the target class) unless the value's
                // class is final or an enum.
                let sealed =
                    v.kind == ClassKind::Enum || (v.kind == ClassKind::Class && v.is_final);
                if sealed
                    || (v.kind == ClassKind::Class
                        && t.kind == ClassKind::Class
                        && !self.db.is_subclass(&t.fqn, &v.fqn))
                {
                    Some(false)
                } else {
                    None
                }
            }
            (P::Named { .. }, P::Object) => Some(true),
            (P::Named { fqn, .. }, P::Callable) => {
                if fqn.eq_ignore_ascii_case("Closure")
                    || self
                        .db
                        .member(value, rustphp_semantic::php::MemberKind::Method, "__invoke")
                        .is_some()
                {
                    Some(true)
                } else {
                    None
                }
            }
            (P::Named { fqn, .. }, P::Iterable { .. }) => {
                if self.db.is_subclass(fqn, "Traversable")
                    || fqn.eq_ignore_ascii_case("Traversable")
                {
                    Some(true)
                } else {
                    None
                }
            }
            (P::Named { fqn, .. }, P::Array { .. } | P::Shape(_)) => {
                self.db.class(fqn).map(|_| false)
            }
            _ => None,
        }
    }
}

/// Whether `file` declares `strict_types=1`.
pub(super) fn strict_types(root: &PhpSyntaxNode) -> bool {
    root.children()
        .take(8)
        .filter(|n| kind(n) == Some(N::DeclareStmt))
        .any(|n| {
            let text: String = n
                .text()
                .to_string()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            text.to_ascii_lowercase().contains("strict_types=1")
        })
}

/// A short, readable rendering of a type for messages.
pub(super) fn show(ty: &PhpType) -> String {
    use PhpType as P;
    match ty {
        P::EnumCase { .. } | P::Dependent(_) | P::Collection(_) => ty.to_string(),
        P::Mixed => "mixed".into(),
        P::Never => "never".into(),
        P::Void => "void".into(),
        P::Null => "null".into(),
        P::Bool => "bool".into(),
        P::True => "true".into(),
        P::False => "false".into(),
        P::Int => "int".into(),
        P::IntLiteral(_)
        | P::IntRange { .. }
        | P::StringLiteral(_)
        | P::NonEmptyString
        | P::NonFalsyString => ty.to_string(),
        P::Float => "float".into(),
        P::String => "string".into(),
        P::Array { .. } | P::Shape(_) => "array".into(),
        P::Iterable { .. } => "iterable".into(),
        P::Callable => "callable".into(),
        P::CallableSignature(_) => ty.to_string(),
        P::Object => "object".into(),
        P::Resource => "resource".into(),
        P::Named { args, .. } if !args.is_empty() => ty.to_string(),
        P::Named { fqn, .. } => fqn.rsplit('\\').next().unwrap_or(fqn).to_string(),
        P::Static => "static".into(),
        P::SelfType => "self".into(),
        P::Parent => "parent".into(),
        P::Union(members) => {
            let mut parts: Vec<String> = members.iter().map(show).collect();
            parts.dedup();
            parts.join("|")
        }
        P::Intersection(members) => members.iter().map(show).collect::<Vec<_>>().join("&"),
        _ => "mixed".into(),
    }
}

/// PHPDoc contracts that add information beyond a native type. Generic arguments
/// and collection refinements stay live without changing native override rules.
pub(super) fn documented_contract(ty: &PhpType) -> bool {
    if ty.has_scalar_refinements() || ty.collection_view().is_some() {
        return true;
    }
    match ty {
        PhpType::Named { args, .. } => !args.is_empty(),
        PhpType::Union(items) | PhpType::Intersection(items) => {
            items.iter().any(documented_contract)
        }
        PhpType::CallableSignature(_) | PhpType::EnumCase { .. } => true,
        _ => false,
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;

    #[test]
    fn native_stub_boundaries_and_deprecation_survive_metadata_reading() {
        let parsed = rustphp_syntax::php::parse(
            r"<?php
#[\Since('8.1')]
#[\Until('8.4')]
#[\Deprecated(message: 'Use replacement', since: '8.2')]
function old() {}
",
        );
        let decl = parsed
            .syntax_node()
            .descendants()
            .find(|n| kind(n) == Some(N::FunctionDecl))
            .unwrap();
        let meta = read_meta(&decl);
        assert_eq!(meta.since, Some((8, 1)));
        assert_eq!(meta.removed, Some((8, 4)));
        assert_eq!(meta.deprecated, Some(Some((8, 2))));
        assert_eq!(meta.reason.as_deref(), Some("Use replacement"));
    }
}
