//! Language level and deprecations (roadmap "Language level & deprecations
//! (P4)" and the diagnostics of "PHP language level"): syntax unavailable
//! at the project's level (with a "Switch to PHP x.y language level" fix
//! the IDE applies), features deprecated at that level (dynamic
//! properties, `${}` interpolation, implicitly nullable parameters), calls
//! to functions the runtime stubs mark `@since` / `@removed` /
//! `#[Deprecated]` relative to the level (with the stubs' replacement as a
//! quick-fix), uses of `@deprecated` / `#[\Deprecated]` project elements,
//! and `@internal` elements of a Composer package used outside it. PHP 8.5
//! syntax lives in `level_85.rs`; the remaining 7.0 – 8.4 gates and the
//! syntax deprecated or removed at the level (casts, backticks, `continue`
//! in `switch`, optional-before-required parameters, …) in `level_gates.rs`.

use std::path::{Component, Path};

use rustphp_core::TextRange;
use rustphp_semantic::php::model::{ClassKind, Location};
use rustphp_semantic::php::MemberKind;
use rustphp_syntax::php::ast::{self, Expr, PhpAstNode};
use rustphp_syntax::php::{PhpSyntaxNode, PhpTokenKind as T};

use super::registry::*;
use super::signature::declaration_at;
use super::smells::trimmed;
use super::{kind, name_text, Cx, N};
use crate::inspections::QuickFix;

#[path = "deprecation.rs"]
mod attributes;
#[path = "level_gates.rs"]
mod gates;
#[path = "level_85.rs"]
mod php85;

/// The newest language level the inspections know.
pub(super) const NEWEST: (u8, u8) = (8, 5);

/// The title prefix of the language-level quick-fix (applied by the IDE,
/// not as a text edit).
pub const SWITCH_LEVEL_PREFIX: &str = "Switch to PHP ";
pub const SWITCH_LEVEL_SUFFIX: &str = " language level";

fn v((major, minor): (u8, u8)) -> String {
    format!("{major}.{minor}")
}

/// The Composer package directory (`…/vendor/acme/lib`) a path belongs to.
pub(super) fn package_dir(path: &Path) -> Option<std::path::PathBuf> {
    let parts: Vec<Component> = path.components().collect();
    let at = parts.iter().rposition(|c| c.as_os_str() == "vendor")?;
    if parts.len() < at + 3 {
        return None;
    }
    Some(parts[..at + 3].iter().collect())
}

impl Cx<'_> {
    fn unavailable(&mut self, range: TextRange, feature: &str, since: (u8, u8)) {
        let level = self.options.level();
        if level >= since {
            return;
        }
        let message = format!(
            "{feature} {} available since PHP {} (the project's language level is {})",
            if feature.ends_with('s') { "are" } else { "is" },
            v(since),
            v(level)
        );
        let fix = QuickFix {
            title: format!("{SWITCH_LEVEL_PREFIX}{}{SWITCH_LEVEL_SUFFIX}", v(since)),
            edits: Vec::new(),
        };
        self.report(
            LANGUAGE_LEVEL,
            Self::default_severity(LANGUAGE_LEVEL),
            range,
            message,
            vec![fix],
        );
    }

    pub(super) fn language_level(&mut self, node: &PhpSyntaxNode) {
        let Some(k) = kind(node) else { return };
        let range = node.text_range();
        let head = super::first_token(node).map_or(range, |t| t.text_range());
        self.php85_language_level(node);
        self.gates_language_level(node);
        self.syntax_deprecations(node);
        self.attribute_member_deprecation(node);
        match k {
            N::MatchExpr => self.unavailable(head, "'match' expressions", (8, 0)),
            N::NullsafeMethodCall | N::NullsafePropertyFetch => {
                if let Some(op) = node
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .find(|t| t.kind().token() == Some(T::NullsafeObjectOperator))
                {
                    self.unavailable(op.text_range(), "The nullsafe operator '?->'", (8, 0));
                }
            }
            N::Arg => {
                if let Some(name) = ast::Arg::cast(node.clone()).and_then(|a| a.name()) {
                    self.unavailable(name.syntax().text_range(), "Named arguments", (8, 0));
                }
            }
            N::UnionType => {
                if node
                    .parent()
                    .is_some_and(|p| kind(&p) != Some(N::UnionType))
                {
                    if node
                        .children()
                        .any(|c| kind(&c) == Some(N::IntersectionType))
                    {
                        self.unavailable(range, "DNF types", (8, 2));
                    } else {
                        self.unavailable(range, "Union types", (8, 0));
                    }
                }
            }
            N::IntersectionType => {
                // Inside a DNF union the 8.2 gate covers the whole type.
                if node
                    .parent()
                    .is_some_and(|p| kind(&p) != Some(N::UnionType))
                {
                    self.unavailable(range, "Intersection types", (8, 1));
                }
            }
            N::NullableType => self.unavailable(head, "Nullable types", (7, 1)),
            N::NamedType => {
                let text = node.text().to_string().trim().to_ascii_lowercase();
                let standalone = node.parent().is_some_and(|p| {
                    !matches!(
                        kind(&p),
                        Some(N::UnionType | N::NullableType | N::IntersectionType)
                    )
                });
                match text.as_str() {
                    "mixed" => self.unavailable(range, "The 'mixed' type", (8, 0)),
                    "never" => self.unavailable(range, "The 'never' type", (8, 1)),
                    "void" => self.unavailable(range, "The 'void' type", (7, 1)),
                    "iterable" => self.unavailable(range, "The 'iterable' type", (7, 1)),
                    "object" => self.unavailable(range, "The 'object' type", (7, 2)),
                    "static" => self.unavailable(range, "The 'static' return type", (8, 0)),
                    "null" | "false" | "true" if standalone => self.unavailable(
                        range,
                        "Standalone 'null', 'false' and 'true' types",
                        (8, 2),
                    ),
                    _ => {}
                }
            }
            N::Param => {
                let param = ast::Param::cast(node.clone());
                if let Some(modifiers) = param.as_ref().and_then(|p| p.modifiers()) {
                    let mut ms = modifiers.modifiers();
                    if ms.next().is_some() {
                        self.unavailable(
                            modifiers.syntax().text_range(),
                            "Constructor property promotion",
                            (8, 0),
                        );
                    }
                    if modifiers.has(ast::Modifier::Readonly) {
                        self.unavailable(
                            modifiers.syntax().text_range(),
                            "Readonly properties",
                            (8, 1),
                        );
                    }
                }
                if let Some(param) = &param {
                    self.implicit_nullable(param);
                }
            }
            N::AttributeGroup => self.unavailable(head, "Attributes", (8, 0)),
            N::ThrowExpr => {
                if node.parent().is_some_and(|p| kind(&p) != Some(N::ExprStmt)) {
                    self.unavailable(head, "'throw' expressions", (8, 0));
                }
            }
            N::EnumDecl => self.unavailable(head, "Enumerations", (8, 1)),
            N::ClassDecl => {
                if let Some(m) = node.children().find_map(ast::ModifierList::cast) {
                    if m.has(ast::Modifier::Readonly) {
                        self.unavailable(m.syntax().text_range(), "Readonly classes", (8, 2));
                    }
                }
            }
            N::PropertyDecl => {
                let decl = ast::PropertyDecl::cast(node.clone());
                if let Some(ty) = decl.as_ref().and_then(|d| d.ty()) {
                    self.unavailable(ty.syntax().text_range(), "Typed properties", (7, 4));
                }
                if let Some(m) = decl.as_ref().and_then(|d| d.modifiers()) {
                    if m.has(ast::Modifier::Readonly) {
                        self.unavailable(m.syntax().text_range(), "Readonly properties", (8, 1));
                    }
                    if let Some(t) = ast::significant_tokens(m.syntax()).find(|t| {
                        matches!(
                            t.kind().token(),
                            Some(T::PublicSet | T::ProtectedSet | T::PrivateSet)
                        )
                    }) {
                        let (feature, since) = if m.has(ast::Modifier::Static) {
                            ("Static asymmetric visibility", (8, 5))
                        } else {
                            ("Asymmetric visibility", (8, 4))
                        };
                        self.unavailable(t.text_range(), feature, since);
                    }
                }
            }
            N::ClassConstDecl => {
                let decl = ast::ClassConstDecl::cast(node.clone());
                if let Some(ty) = decl.as_ref().and_then(|d| d.ty()) {
                    self.unavailable(ty.syntax().text_range(), "Typed class constants", (8, 3));
                }
                if let Some(m) = decl.as_ref().and_then(|d| d.modifiers()) {
                    if m.modifiers().next().is_some() {
                        self.unavailable(
                            m.syntax().text_range(),
                            "Class constant visibility",
                            (7, 1),
                        );
                    }
                }
            }
            N::PropertyHook => self.unavailable(head, "Property hooks", (8, 4)),
            N::ArrowFunction => self.unavailable(head, "Arrow functions", (7, 4)),
            N::BinaryExpr => {
                if let Some(op) = ast::BinaryExpr::cast(node.clone())
                    .and_then(|expr| expr.op())
                    .filter(|op| op.kind().token() == Some(T::Pipe))
                {
                    self.unavailable(op.text_range(), "The pipe operator '|>'", (8, 5));
                }
            }
            N::CloneExpr => {
                // Before 8.5 `clone ($value)` is just the unary clone of a
                // parenthesized expression; only the parser's call-like form
                // (`clone($value, ['field' => 1])`) owns an ArgList.
                if node
                    .children()
                    .any(|child| kind(&child) == Some(N::ArgList))
                {
                    self.unavailable(head, "The clone() expression", (8, 5));
                }
            }
            N::AssignExpr => {
                if let Some(op) = ast::AssignExpr::cast(node.clone()).and_then(|a| a.op()) {
                    if op.kind().token() == Some(T::CoalesceEqual) {
                        self.unavailable(op.text_range(), "The '??=' operator", (7, 4));
                    }
                }
                self.dynamic_property(node);
            }
            N::ArrayItem => {
                if ast::ArrayItem::cast(node.clone()).is_some_and(|i| i.is_spread())
                    && node
                        .parent()
                        .is_some_and(|p| kind(&p) == Some(N::ArrayExpr))
                {
                    self.unavailable(head, "Spread operators in arrays", (7, 4));
                }
            }
            N::Literal => {
                if let Some(token) = super::first_token(node) {
                    let text = token.text();
                    if matches!(token.kind().token(), Some(T::LNumber | T::DNumber)) {
                        if text.contains('_') {
                            self.unavailable(
                                token.text_range(),
                                "Numeric literal separators",
                                (7, 4),
                            );
                        }
                        if text.starts_with("0o") || text.starts_with("0O") {
                            self.unavailable(
                                token.text_range(),
                                "Explicit octal notation '0o'",
                                (8, 1),
                            );
                        }
                    }
                }
            }
            N::CatchClause => {
                if let Some(clause) = ast::CatchClause::cast(node.clone()) {
                    if clause.types().len() > 1 {
                        self.unavailable(head, "Catching multiple exception types", (7, 1));
                    }
                    if clause.variable().is_none() {
                        self.unavailable(head, "Catching without a variable", (8, 0));
                    }
                }
            }
            N::ArgList => {
                if ast::ArgList::cast(node.clone()).is_some_and(|a| a.is_first_class_callable()) {
                    self.unavailable(range, "First-class callable syntax", (8, 1));
                }
            }
            N::MethodCall | N::PropertyFetch => {
                if node
                    .first_child()
                    .is_some_and(|c| kind(&c) == Some(N::NewExpr))
                {
                    self.unavailable(
                        node.first_child().map_or(range, |c| c.text_range()),
                        "Member access on 'new' without parentheses",
                        (8, 4),
                    );
                }
            }
            N::StringInterpolation => self.dollar_brace(node),
            _ => {}
        }
        if matches!(
            k,
            N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall | N::NewExpr
        ) {
            self.callee_availability(node);
            self.attribute_parameter_deprecation(node);
        }
        if k == N::Name {
            self.class_availability(node);
        }
    }

    /// `function f(Type $x = null)`: implicitly nullable, deprecated in 8.4.
    fn implicit_nullable(&mut self, param: &ast::Param) {
        if self.options.level() < (8, 4) {
            return;
        }
        let (Some(ty), Some(default)) = (param.ty(), param.default()) else {
            return;
        };
        if !default
            .syntax()
            .text()
            .to_string()
            .trim()
            .eq_ignore_ascii_case("null")
        {
            return;
        }
        let text = ty.syntax().text().to_string().trim().to_ascii_lowercase();
        if text.starts_with('?')
            || text
                .split('|')
                .any(|t| matches!(t.trim(), "null" | "mixed"))
        {
            return;
        }
        let (range, written) = trimmed(ty.syntax());
        let replacement = if matches!(ty, ast::Type::NamedType(_)) {
            format!("?{written}")
        } else {
            format!("{written}|null")
        };
        self.fix(
            IMPLICIT_NULLABLE,
            range,
            "Implicitly nullable parameter types are deprecated since PHP 8.4".into(),
            "Make the type explicitly nullable",
            vec![(range, replacement)],
        );
    }

    /// `"${name}"`: deprecated since 8.2.
    fn dollar_brace(&mut self, node: &PhpSyntaxNode) {
        if self.options.level() < (8, 2) {
            return;
        }
        let tokens: Vec<_> = node
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .collect();
        if tokens.first().map(|t| t.kind().token()) != Some(Some(T::DollarOpenCurlyBraces)) {
            return;
        }
        let range = node.text_range();
        let text = node.text().to_string();
        let simple = tokens.len() == 3 && tokens[1].kind().token() == Some(T::StringVarname);
        if simple {
            let name = tokens[1].text().to_string();
            self.fix(
                DOLLAR_BRACE_INTERPOLATION,
                range,
                "'${var}' string interpolation is deprecated since PHP 8.2".into(),
                &format!("Replace with '{{${name}}}'"),
                vec![(range, format!("{{${name}}}"))],
            );
        } else {
            let inner = text
                .strip_prefix("${")
                .and_then(|t| t.strip_suffix('}'))
                .unwrap_or("")
                .to_string();
            self.fix(
                DOLLAR_BRACE_INTERPOLATION,
                range,
                "'${expr}' string interpolation is deprecated since PHP 8.2".into(),
                "Replace with '{${expr}}'",
                vec![(range, format!("{{${{{inner}}}}}"))],
            );
        }
    }

    /// `$object->undeclared = …` on a class without `__set` /
    /// `#[AllowDynamicProperties]`: deprecated since 8.2.
    fn dynamic_property(&mut self, node: &PhpSyntaxNode) {
        if self.options.level() < (8, 2) {
            return;
        }
        let Some(assign) = ast::AssignExpr::cast(node.clone()) else {
            return;
        };
        let Some(Expr::PropertyFetch(fetch)) = assign.target() else {
            return;
        };
        let (Some(object), Some(name)) = (fetch.object(), fetch.name()) else {
            return;
        };
        if super::rebound_this(object.syntax())
            || self.anonymous_instance(object.syntax())
            || node.ancestors().any(|a| kind(&a) == Some(N::TraitDecl))
        {
            return;
        }
        let Some(ty) = self.type_of(object.syntax()) else {
            return;
        };
        let ty = ty.without_null();
        let Some(classes) = self.known_classes(&ty) else {
            return;
        };
        let [class] = classes.as_slice() else { return };
        if class.kind != ClassKind::Class
            || class.fqn.eq_ignore_ascii_case("stdClass")
            || self.has_magic(&ty, "__set")
            || self
                .db
                .member(&ty, MemberKind::Property, &name.name())
                .is_some()
            || super::guarded(node, &["property_exists"])
        {
            return;
        }
        // `#[AllowDynamicProperties]` on the class or an ancestor.
        let hierarchy = self.db.hierarchy(&ty);
        for (c, _) in &hierarchy {
            if c.fqn.eq_ignore_ascii_case("stdClass") {
                return;
            }
            if let Some(parse) = self.db.parse(&c.location.path) {
                if let Some(decl) = declaration_at(&parse.syntax_node(), c.location.range) {
                    if decl
                        .text()
                        .to_string()
                        .split('{')
                        .next()
                        .is_some_and(|head| head.contains("AllowDynamicProperties"))
                    {
                        return;
                    }
                }
            }
        }
        self.problem(
            DYNAMIC_PROPERTY,
            name.syntax().text_range(),
            format!(
                "Creation of dynamic property '{}::${}' is deprecated since PHP 8.2",
                class.name,
                name.name()
            ),
        );
    }

    /// Availability and deprecation of the called function or method.
    fn callee_availability(&mut self, node: &PhpSyntaxNode) {
        let Some(callee) = self.callee(node) else {
            return;
        };
        let Some(name_range) = node
            .children()
            .filter(|c| matches!(kind(c), Some(N::Name | N::Identifier)))
            .last()
            .map(|c| c.text_range())
        else {
            return;
        };
        let display = callee.display.clone();
        // Method availability depends on the receiver's runtime class
        // (`ReflectionType::isBuiltin()` on a narrowed `ReflectionNamedType`).
        let method = matches!(kind(node), Some(N::MethodCall | N::NullsafeMethodCall));
        self.element_checks(
            &callee.location,
            &display,
            name_range,
            callee.deprecated,
            Some(node),
            method,
        );
    }

    /// Availability and deprecation of a referenced class.
    fn class_availability(&mut self, node: &PhpSyntaxNode) {
        let Some(parent) = node.parent() else { return };
        let class_position = matches!(
            kind(&parent),
            Some(
                N::NewExpr
                    | N::StaticCall
                    | N::ClassConstFetch
                    | N::StaticPropertyFetch
                    | N::InstanceofExpr
                    | N::NamedType
                    | N::NameList
                    | N::ExtendsClause
                    | N::ImplementsClause
            )
        ) && parent.first_child().as_ref() == Some(node)
            || matches!(kind(&parent), Some(N::NameList | N::NamedType));
        if !class_position || node.ancestors().any(|a| kind(&a) == Some(N::UseDecl)) {
            return;
        }
        let written = name_text(node);
        if matches!(
            written.to_ascii_lowercase().as_str(),
            "self" | "static" | "parent"
        ) || rustphp_semantic::php::types::keyword_type(&written).is_some()
        {
            return;
        }
        let fqn = self.names(node).resolve_class_name(&written);
        let Some(class) = self.db.class(&fqn) else {
            return;
        };
        let location = class.location.clone();
        let deprecated = class.deprecated;
        let display = class.name.clone();
        self.element_checks(
            &location,
            &display,
            node.text_range(),
            deprecated,
            None,
            false,
        );
    }

    fn element_checks(
        &mut self,
        location: &Location,
        display: &str,
        range: TextRange,
        deprecated_flag: bool,
        call: Option<&PhpSyntaxNode>,
        method: bool,
    ) {
        let Some(meta) = self.meta(location) else {
            return;
        };
        let level = self.options.level();
        let in_stubs = super::signature::is_stub_path(&location.path);
        if let Some(removed) = meta.removed.filter(|r| *r <= level && !method) {
            self.problem(
                REMOVED_ELEMENT,
                range,
                format!("'{display}' was removed in PHP {}", v(removed)),
            );
            return;
        }
        // A runtime method's `@since` holds for every receiver: a project
        // subclass declaring it earlier resolves to its own declaration.
        if let Some(since) = meta.since.filter(|s| *s > level && (!method || in_stubs)) {
            if in_stubs {
                self.problem(
                    UNAVAILABLE_ELEMENT,
                    range,
                    format!(
                        "'{display}' is available since PHP {} (the project's language level is {})",
                        v(since),
                        v(level)
                    ),
                );
                return;
            }
        }
        let attribute = rustphp_semantic::php::deprecation::declaration(self.db, location);
        let deprecated = attribute
            .as_ref()
            .map(|m| m.active_at(level))
            .unwrap_or_else(|| match meta.deprecated {
                Some(Some(since)) => since <= level,
                Some(None) => true,
                None => deprecated_flag && !in_stubs,
            });
        if deprecated && !self.inside_deprecated(range) {
            let mut message = attribute
                .as_ref()
                .map(|m| m.message(display))
                .unwrap_or_else(|| match meta.deprecated {
                    Some(Some(since)) => {
                        format!("'{display}' is deprecated since PHP {}", v(since))
                    }
                    _ => format!("'{display}' is deprecated"),
                });
            if attribute.is_none() {
                if let Some(reason) = meta.reason.as_ref().filter(|r| !r.is_empty()) {
                    message.push_str(&format!(": {}", reason.trim_end_matches('.')));
                }
            }
            let fix = call
                .and_then(|call| {
                    attribute.as_ref().and_then(|metadata| {
                        rustphp_semantic::php::deprecation::replacement_edit(
                            self.db, self.path, call, metadata, level,
                        )
                    })
                })
                .map(|edit| {
                    (
                        format!("Replace deprecated call with '{}'", edit.replacement),
                        vec![(edit.range, edit.replacement)],
                    )
                });
            match fix {
                Some((title, edits)) => self.fix(DEPRECATED, range, message, &title, edits),
                None => self.problem(DEPRECATED, range, message),
            }
        }
        if meta.internal && !in_stubs {
            if let Some(package) = package_dir(&location.path) {
                if !self.path.starts_with(&package) {
                    self.problem(
                        INTERNAL_USAGE,
                        range,
                        format!("'{display}' is @internal to its package and should not be used outside it"),
                    );
                }
            }
        }
    }

    /// Deprecated code may use deprecated code.
    pub(super) fn inside_deprecated(&self, range: TextRange) -> bool {
        let node = rustphp_syntax::php::query::covering_node(&self.root, range);
        node.ancestors()
            .filter(|a| {
                matches!(
                    kind(a),
                    Some(
                        N::FunctionDecl
                            | N::MethodDecl
                            | N::ClassDecl
                            | N::TraitDecl
                            | N::InterfaceDecl
                    )
                )
            })
            .any(|a| {
                rustphp_syntax::php::query::doc_comment(&a)
                    .is_some_and(|d| d.text().contains("@deprecated"))
                    || rustphp_semantic::php::deprecation::on_node(
                        self.db,
                        &Location {
                            path: self.path.into(),
                            range: a.text_range(),
                        },
                        &self.root,
                        &a,
                    )
                    .is_some_and(|m| m.active_at(self.options.level()))
            })
    }
}
