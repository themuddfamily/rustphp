//! Context-bound interface signatures and conservative abstraction of consumers.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::php::model::{ClassKind, Location, Visibility};
use rustphp_semantic::php::names::NameContext;
use rustphp_semantic::php::{resolve_at, type_at, MemberKind, PhpType, Resolved};
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::super::syntax::{
    decl_name, enclosing_class, indent_at, kind, sig_tokens, tkind, trimmed_range,
};
use super::super::{apply_edits, EditSet, PhpWorkspace};

#[derive(Clone, Debug, Default)]
pub struct ExtractTypeOptions {
    /// Generalize only native parameter/private-property types with proven
    /// interface-only consumers. Unsafe candidates remain concrete with warnings.
    pub use_interface_where_possible: bool,
    /// Extract Superclass: create a plain `class` instead of an
    /// `abstract class` (refused when an abstract method is moved).
    pub concrete_superclass: bool,
}

/// Imports actually in scope at the selected class, including braced namespaces
/// and mixed/group imports. Their spelling is normalized, not their bindings.
pub(super) fn scoped_imports(
    root: &PhpSyntaxNode,
    at: TextSize,
    new_name: &str,
) -> Result<String, String> {
    let context = NameContext::at(root, at);
    if context.classes.contains_key(&new_name.to_ascii_lowercase()) {
        return Err(
            "The extracted interface name conflicts with a class import in the source namespace"
                .into(),
        );
    }
    let mut imports = BTreeSet::new();
    for (alias, fqn) in context.classes {
        imports.insert(format!("use {fqn} as {alias};\n"));
    }
    for (alias, fqn) in context.functions {
        imports.insert(format!("use function {fqn} as {alias};\n"));
    }
    for (alias, fqn) in context.constants {
        imports.insert(format!("use const {fqn} as {alias};\n"));
    }
    Ok(imports.into_iter().collect())
}

/// `self`/`parent` are anchored to the source class, not the new interface.
/// Native `static` returns retain the late-static contract shared by both.
pub(super) fn signature(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    method: &PhpSyntaxNode,
    attached: TextRange,
    source: &str,
) -> Result<String, String> {
    let text = ws.text(path).ok_or("Cannot read the source signature")?;
    let source_class = ws
        .db
        .class(source)
        .ok_or("Cannot resolve the source class")?;
    if !source_class.templates.is_empty() {
        return Err(
            "Extracting a generic class requires an explicit interface template contract first"
                .into(),
        );
    }

    let end = method
        .children()
        .find(|n| kind(n) == Some(N::Block))
        .map_or(trimmed_range(method).end(), |n| n.text_range().start());
    let span = TextRange::new(attached.start(), end);
    let mut replacements = BTreeMap::new();
    // Method attributes do not describe the new declaration (notably Override).
    let attributes = method
        .children()
        .filter(|n| kind(method) == Some(N::MethodDecl) && kind(n) == Some(N::AttributeGroup))
        .map(|n| trimmed_range(&n))
        .collect::<Vec<_>>();
    for attribute in &attributes {
        replacements.insert((attribute.start(), attribute.end()), String::new());
    }
    for modifiers in method.descendants().filter(|n| {
        kind(n) == Some(N::ModifierList) && n.parent().is_some_and(|p| kind(&p) == Some(N::Param))
    }) {
        let r = trimmed_range(&modifiers);
        replacements.insert((r.start(), r.end()), String::new());
    }
    for token in sig_tokens(method).filter(|t| span.contains_range(t.text_range())) {
        if attributes
            .iter()
            .any(|r| r.contains_range(token.text_range()))
        {
            continue;
        }
        if matches!(
            tkind(&token),
            T::ClassC | T::TraitC | T::FuncC | T::MethodC | T::Line | T::File | T::Dir | T::NsC
        ) {
            return Err("A signature default uses a location-dependent magic constant; make its value explicit before extraction".into());
        }
        if kind(method) == Some(N::MethodDecl)
            && matches!(tkind(&token), T::Abstract | T::Final)
            && token.parent().is_some_and(|n| {
                kind(&n) == Some(N::ModifierList) && n.parent().as_ref() == Some(method)
            })
        {
            replacements.insert(
                (token.text_range().start(), token.text_range().end()),
                String::new(),
            );
        }
    }
    for name in method
        .descendants()
        .filter(|n| kind(n) == Some(N::Name) && span.contains_range(trimmed_range(n)))
    {
        let r = trimmed_range(&name);
        if attributes.iter().any(|a| a.contains_range(r)) {
            continue;
        }
        let written = text[r].trim();
        let lower = written.to_ascii_lowercase();
        if keyword_type(&lower) {
            continue;
        }
        if lower == "static" {
            if !name.ancestors().any(|n| kind(&n) == Some(N::ReturnType)) {
                return Err(
                    "A static-relative signature default cannot be transferred to an interface"
                        .into(),
                );
            }
            continue;
        }
        let resolved = if lower == "self" {
            Some(source.to_string())
        } else if lower == "parent" {
            Some(
                source_class
                    .parent
                    .clone()
                    .ok_or("The signature uses parent without a resolved parent class")?,
            )
        } else {
            match resolve_at(ws.db, path, r.start()) {
                Some(Resolved::Class { fqn, .. }) => Some(fqn),
                Some(
                    Resolved::Function {
                        fqn,
                        function: Some(_),
                        ..
                    }
                    | Resolved::Constant {
                        fqn,
                        constant: Some(_),
                        ..
                    },
                ) => Some(fqn),
                _ => None,
            }
        };
        if let Some(fqn) = resolved {
            replacements.insert((r.start(), r.end()), format!("\\{fqn}"));
        }
    }
    // Referencing a private/protected constant from the new interface changes
    // its access scope, even if its fully qualified spelling is now correct.
    for fetch in method
        .descendants()
        .filter(|n| kind(n) == Some(N::ClassConstFetch) && span.contains_range(n.text_range()))
    {
        if attributes
            .iter()
            .any(|r| r.contains_range(fetch.text_range()))
        {
            continue;
        }
        let Some(access) = ast::ClassConstFetch::cast(fetch.clone()) else {
            continue;
        };
        let Some(member) = access.name() else {
            return Err("Cannot resolve a signature default constant".into());
        };
        if member
            .syntax()
            .text()
            .to_string()
            .eq_ignore_ascii_case("class")
        {
            continue;
        }
        let Some(Resolved::Member(m)) =
            resolve_at(ws.db, path, trimmed_range(member.syntax()).start())
        else {
            return Err("Cannot prove the visibility of a signature default constant".into());
        };
        if m.visibility != Visibility::Public {
            return Err("Make non-public signature default constants public or explicit before extracting an interface".into());
        }
    }
    // Scope imports remain available in the new file, so only the genuinely
    // contextual PHPDoc words need rewriting. Description/prose stays unchanged.
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| tkind(t) == T::DocComment && span.contains_range(t.text_range()))
    {
        contextual_doc(
            token.text(),
            usize::from(token.text_range().start()),
            source,
            source_class.parent.as_deref(),
            &mut replacements,
        )?;
    }
    let mut local = Vec::new();
    let mut previous = span.start();
    for ((start, finish), value) in replacements {
        if start < previous {
            return Err("Overlapping interface signature transformations".into());
        }
        previous = finish;
        local.push((
            TextRange::new(start - span.start(), finish - span.start()),
            value,
        ));
    }
    let normalized = apply_edits(&text[span], &local);
    let indent = indent_at(&text, usize::from(attached.start()));
    let signature = normalized
        .lines()
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                line.to_string()
            } else {
                line.strip_prefix(&indent).unwrap_or(line).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(signature
        .trim()
        .trim_end_matches(';')
        .trim_end()
        .to_string())
}

fn keyword_type(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "float"
            | "string"
            | "bool"
            | "array"
            | "object"
            | "mixed"
            | "void"
            | "never"
            | "callable"
            | "iterable"
            | "null"
            | "true"
            | "false"
    )
}

fn contextual_doc(
    doc: &str,
    base: usize,
    source: &str,
    parent: Option<&str>,
    edits: &mut BTreeMap<(TextSize, TextSize), String>,
) -> Result<(), String> {
    let bytes = doc.as_bytes();
    for (found, _) in doc.match_indices('@') {
        let tag_start = found + 1;
        let tag_end = doc[tag_start..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .map_or(doc.len(), |n| tag_start + n);
        let tag = &doc[tag_start..tag_end];
        if !matches!(
            tag,
            "param"
                | "return"
                | "throws"
                | "var"
                | "see"
                | "extends"
                | "implements"
                | "mixin"
                | "use"
                | "phpstan-param"
                | "phpstan-return"
                | "psalm-param"
                | "psalm-return"
                | "template"
                | "template-covariant"
                | "template-contravariant"
        ) {
            continue;
        }
        let mut start = tag_end;
        while start < bytes.len() && bytes[start].is_ascii_whitespace() {
            start += 1;
        }
        if tag.starts_with("template") {
            let tail = &doc[start..doc[start..].find('\n').map_or(doc.len(), |n| start + n)];
            if let Some(bound) = tail.find(" of ").or_else(|| tail.find(" as ")) {
                start += bound + 4;
            } else {
                continue;
            }
        }
        let mut end = start;
        let mut depth = 0i32;
        while end < bytes.len() {
            match bytes[end] {
                b'<' | b'(' | b'[' | b'{' => depth += 1,
                b'>' | b')' | b']' | b'}' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                b'@' => break,
                c if c.is_ascii_whitespace() && depth == 0 => {
                    let before = doc[start..end].trim_end().as_bytes().last().copied();
                    let after = doc[end..].trim_start().as_bytes().first().copied();
                    if !before.is_some_and(|c| matches!(c, b'|' | b'&' | b':'))
                        && !after.is_some_and(|c| matches!(c, b'|' | b'&' | b':'))
                    {
                        break;
                    }
                }
                _ => {}
            }
            end += 1;
        }
        let mut at = start;
        while at < end {
            if matches!(bytes[at], b'\'' | b'"') {
                let quote = bytes[at];
                at += 1;
                while at < end && bytes[at] != quote {
                    if bytes[at] == b'\\' {
                        at += 1;
                    }
                    at += 1;
                }
                at = (at + 1).min(end);
                continue;
            }
            if bytes[at].is_ascii_alphabetic()
                || bytes[at] >= 128
                || matches!(bytes[at], b'_' | b'\\')
            {
                let word_start = at;
                while at < end
                    && (bytes[at].is_ascii_alphanumeric()
                        || bytes[at] >= 128
                        || matches!(bytes[at], b'_' | b'\\' | b'-'))
                {
                    at += 1;
                }
                if word_start > 0
                    && (bytes[word_start - 1] == b'$'
                        || (word_start >= 2 && &bytes[word_start - 2..word_start] == b"::"))
                {
                    continue;
                }
                let word = &doc[word_start..at];
                let tail = doc[at..end].trim_start();
                if (tail.starts_with(':') && !tail.starts_with("::"))
                    || tail
                        .strip_prefix('?')
                        .is_some_and(|t| t.trim_start().starts_with(':'))
                {
                    continue;
                }
                let replacement = match word.to_ascii_lowercase().as_str() {
                    "self" => Some(source),
                    "parent" => {
                        Some(parent.ok_or("A PHPDoc parent type has no resolved parent class")?)
                    }
                    _ => None,
                };
                if let Some(fqn) = replacement {
                    edits.insert(
                        (
                            TextSize::from((base + word_start) as u32),
                            TextSize::from((base + at) as u32),
                        ),
                        format!("\\{fqn}"),
                    );
                }
            } else {
                at += 1;
            }
        }
    }
    Ok(())
}

pub(super) fn generalize_consumers(
    ws: &PhpWorkspace<'_>,
    source: &str,
    interface: &str,
    chosen: &[PhpSyntaxNode],
    edits: &mut EditSet,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let methods = chosen
        .iter()
        .filter(|n| kind(n) == Some(N::MethodDecl))
        .map(|n| super::member_name(n).to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    let mut changed = 0usize;
    let mut skipped = BTreeMap::<String, usize>::new();
    for path in ws.files {
        let Some(parse) = ws.db.parse(path) else {
            continue;
        };
        let root = parse.syntax_node();
        let snapshot = ws
            .text(path)
            .ok_or("Cannot snapshot an interface consumer")?;
        if root.text() != snapshot.as_ref() {
            return Err("An interface consumer changed while planning".into());
        }
        for node in root
            .descendants()
            .filter(|n| matches!(kind(n), Some(N::Param | N::PropertyDecl)))
        {
            let Some(ty) = node.children().find_map(ast::Type::cast) else {
                continue;
            };
            let Some(name) = simple_concrete_name(ws, path, ty.syntax(), source) else {
                continue;
            };
            let doc_owner = if kind(&node) == Some(N::Param) {
                node.ancestors().find(|n| {
                    matches!(
                        kind(n),
                        Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
                    )
                })
            } else {
                Some(node.clone())
            };
            if doc_owner
                .as_ref()
                .and_then(rustphp_syntax::php::query::doc_comment)
                .is_some_and(|doc| {
                    let context = NameContext::at(&root, doc.text_range().start());
                    doc.text()
                        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\\'))
                        .any(|word| {
                            context
                                .resolve_class_name(word)
                                .eq_ignore_ascii_case(source)
                                || matches!(word.to_ascii_lowercase().as_str(), "self" | "parent")
                        })
                })
            {
                *skipped
                    .entry("paired concrete PHPDoc contracts are retained".into())
                    .or_default() += 1;
                continue;
            }
            let check = if kind(&node) == Some(N::Param) {
                safe_parameter(ws, path, &root, &node, source, &methods)
            } else {
                safe_property(ws, path, &root, &node, source, &methods)
            };
            match check {
                Ok(()) => {
                    if !parse.ok() {
                        return Err("Fix syntax errors in interface consumer files before generalizing types".into());
                    }
                    edits.add(path, trimmed_range(&name), format!("\\{interface}"));
                    changed += 1;
                }
                Err(reason) => *skipped.entry(reason).or_default() += 1,
            }
        }
        if ws.text(path).as_deref() != Some(snapshot.as_ref()) {
            return Err("An interface consumer changed while planning".into());
        }
    }
    warnings.push(format!(
        "Use interface where possible: generalized {changed} native parameter/property type(s)"
    ));
    for (reason, count) in skipped {
        warnings.push(format!("Kept {count} concrete type(s): {reason}"));
    }
    warnings.push("Public/protected properties, constructors, override contracts, escaping values and unproven/dynamic consumers stay concrete; review reflective and external consumers separately".into());
    Ok(())
}

fn simple_concrete_name(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    ty: &PhpSyntaxNode,
    source: &str,
) -> Option<PhpSyntaxNode> {
    let native = if kind(ty) == Some(N::NullableType) {
        ty.children().next()?
    } else {
        ty.clone()
    };
    if kind(&native) != Some(N::NamedType) {
        return None;
    }
    let name = native.children().find(|n| kind(n) == Some(N::Name))?;
    match resolve_at(ws.db, path, trimmed_range(&name).start()) {
        Some(Resolved::Class { fqn, .. }) if fqn.eq_ignore_ascii_case(source) => Some(name),
        _ => None,
    }
}

fn safe_parameter(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    param: &PhpSyntaxNode,
    source: &str,
    methods: &BTreeSet<String>,
) -> Result<(), String> {
    let parameter = ast::Param::cast(param.clone()).ok_or("unrecognized parameter")?;
    if parameter.modifiers().is_some() {
        return Err("promoted property/constructor contracts are retained".into());
    }
    if parameter.by_ref() || sig_tokens(param).any(|t| tkind(&t) == T::Ellipsis) {
        return Err("reference/variadic parameter contracts are retained".into());
    }
    let callable = param
        .ancestors()
        .find(|n| {
            matches!(
                kind(n),
                Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
            )
        })
        .ok_or("closure/dynamic callable contracts are retained")?;
    if matches!(kind(&callable), Some(N::Closure | N::ArrowFunction)) {
        return Err("closure/dynamic callable contracts are retained".into());
    }
    if kind(&callable) == Some(N::MethodDecl) {
        let method_name = decl_name(&callable).ok_or("anonymous method")?;
        if method_name.text().starts_with("__") {
            return Err("constructor/magic method contracts are retained".into());
        }
        let class = enclosing_class(&callable).ok_or("unresolved method class")?;
        let name = decl_name(&class).ok_or("anonymous class contracts are retained")?;
        let context = NameContext::at(root, name.text_range().start());
        let fqn = context.resolve_class_name(name.text());
        let owner = ws.db.class(&fqn).ok_or("unresolved method class")?;
        let method = owner
            .method(method_name.text())
            .ok_or("unresolved method declaration")?;
        if owner.kind != ClassKind::Class
            || (!owner.is_final && !method.is_final && method.visibility != Visibility::Private)
        {
            return Err("open method override contracts are retained".into());
        }
        if owner.parent.as_ref().is_some_and(|p| {
            ws.db
                .member(&PhpType::named(p), MemberKind::Method, method_name.text())
                .is_some()
        }) || owner.interfaces.iter().any(|p| {
            ws.db
                .member(&PhpType::named(p), MemberKind::Method, method_name.text())
                .is_some()
        }) {
            return Err("existing inherited/interface method contracts are retained".into());
        }
    }
    let body = callable
        .children()
        .find(|n| kind(n) == Some(N::Block))
        .ok_or("bodyless callable contracts are retained")?;
    if body
        .descendants()
        .any(|n| kind(&n) == Some(N::VariableVariable))
        || sig_tokens(&body).any(|t| {
            matches!(
                tkind(&t),
                T::Eval | T::Include | T::IncludeOnce | T::Require | T::RequireOnce
            ) || matches!(
                t.text().to_ascii_lowercase().as_str(),
                "compact"
                    | "get_defined_vars"
                    | "func_get_args"
                    | "func_get_arg"
                    | "debug_backtrace"
                    | "extract"
            )
        })
    {
        return Err("dynamic scope/introspection can expose the concrete parameter".into());
    }
    let variable = parameter
        .variable()
        .ok_or("unresolved parameter variable")?;
    for token in body
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| {
            tkind(t) == T::Variable
                && t.text() == variable.text()
                && super::super::syntax::is_variable_use(t)
        })
    {
        let variable = token
            .parent()
            .filter(|n| kind(n) == Some(N::Variable))
            .ok_or("unproven variable use")?;
        if variable
            .ancestors()
            .take_while(|n| n != &callable)
            .any(|n| {
                matches!(
                    kind(&n),
                    Some(N::Closure | N::ArrowFunction | N::FunctionDecl | N::MethodDecl)
                )
            })
        {
            return Err("captured/nested callable values may escape".into());
        }
        safe_value_use(ws, path, &variable, source, methods)?;
    }
    Ok(())
}

fn safe_value_use(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    value: &PhpSyntaxNode,
    source: &str,
    methods: &BTreeSet<String>,
) -> Result<(), String> {
    let mut value = value.clone();
    while value
        .parent()
        .is_some_and(|n| kind(&n) == Some(N::ParenExpr))
    {
        value = value.parent().unwrap();
    }
    let parent = value.parent().ok_or("unproven value use")?;
    match kind(&parent) {
        Some(N::MethodCall | N::NullsafeMethodCall)
            if parent.first_child().as_ref() == Some(&value) =>
        {
            let method = parent
                .children()
                .find(|n| kind(n) == Some(N::Identifier))
                .ok_or("dynamic method consumers are retained")?;
            let name = method.text().to_string();
            if !methods.contains(&name.to_ascii_lowercase()) {
                return Err("consumer requires a method outside the extracted interface".into());
            }
            let resolved = ws
                .db
                .member(&PhpType::named(source), MemberKind::Method, &name)
                .ok_or("unresolved interface method")?;
            if resolved.is_static || resolved.magic {
                return Err("static/magic dispatch needs the concrete class".into());
            }
            if parent
                .parent()
                .is_some_and(|n| kind(&n) == Some(N::ExprStmt))
            {
                return Ok(());
            }
            let method = resolved.method.ok_or("unresolved method result contract")?;
            if method.declared_return.as_ref().is_some_and(stable_return) {
                Ok(())
            } else {
                Err("a used method result lacks a stable native interface contract".into())
            }
        }
        Some(N::BinaryExpr) => {
            let binary = ast::BinaryExpr::cast(parent).ok_or("unrecognized identity test")?;
            let other = if binary.lhs().is_some_and(|n| n.syntax() == &value) {
                binary.rhs()
            } else {
                binary.lhs()
            };
            if binary.op().is_some_and(|op| {
                matches!(
                    tkind(&op),
                    T::IsIdentical | T::IsNotIdentical | T::IsEqual | T::IsNotEqual
                )
            }) && other
                .is_some_and(|n| n.syntax().text().to_string().eq_ignore_ascii_case("null"))
            {
                Ok(())
            } else {
                Err("concrete identity/comparison behavior is retained".into())
            }
        }
        Some(N::Arg)
            if parent
                .parent()
                .and_then(|n| n.parent())
                .is_some_and(|n| matches!(kind(&n), Some(N::IssetExpr | N::EmptyExpr))) =>
        {
            Ok(())
        }
        _ => Err(format!(
            "value escapes or has concrete-specific usage in {}",
            path.display()
        )),
    }
}

fn stable_return(ty: &PhpType) -> bool {
    match ty {
        PhpType::Int
        | PhpType::Float
        | PhpType::String
        | PhpType::Bool
        | PhpType::True
        | PhpType::False
        | PhpType::Null
        | PhpType::Void
        | PhpType::Never
        | PhpType::Named { .. }
        | PhpType::SelfType
        | PhpType::Parent => true,
        PhpType::Union(types) | PhpType::Intersection(types) => types.iter().all(stable_return),
        _ => false,
    }
}

fn safe_property(
    ws: &PhpWorkspace<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    property: &PhpSyntaxNode,
    source: &str,
    methods: &BTreeSet<String>,
) -> Result<(), String> {
    let items = property
        .children()
        .filter(|n| kind(n) == Some(N::PropertyItem))
        .collect::<Vec<_>>();
    if items.len() != 1 {
        return Err("shared multi-property type declarations are retained".into());
    }
    if property
        .descendants()
        .any(|n| kind(&n) == Some(N::PropertyHookList))
    {
        return Err("hooked property contracts are retained".into());
    }
    let token = sig_tokens(&items[0])
        .find(|t| tkind(t) == T::Variable)
        .ok_or("unresolved property")?;
    let Some(Resolved::Member(member)) = resolve_at(ws.db, path, token.text_range().start()) else {
        return Err("unresolved property binding".into());
    };
    if member.visibility != Visibility::Private || member.magic {
        return Err("public/protected property contracts may escape the project".into());
    }
    if !member.class.traits.is_empty() {
        return Err("trait consumers of private storage are not proven".into());
    }
    if member.class.methods.iter().any(|m| {
        matches!(
            m.name.to_ascii_lowercase().as_str(),
            "__sleep" | "__serialize" | "__get" | "__set" | "__debuginfo"
        )
    }) {
        return Err("magic/serialization access can expose private storage".into());
    }
    let owner = enclosing_class(property).ok_or("unresolved property owner")?;
    let location: Location = member.location.clone();
    for access in owner.descendants().filter(|n| {
        matches!(
            kind(n),
            Some(N::PropertyFetch | N::NullsafePropertyFetch | N::StaticPropertyFetch)
        )
    }) {
        let receiver = access.first_child().ok_or("unresolved field receiver")?;
        let name = access
            .children()
            .skip(1)
            .find(|n| matches!(kind(n), Some(N::Identifier | N::Variable)));
        let Some(name) = name else {
            return Err("dynamic private-property names are retained".into());
        };
        if name.text().to_string().trim_start_matches('$') != member.name {
            continue;
        }
        let resolved = resolve_at(ws.db, path, trimmed_range(&name).start());
        let Some(Resolved::Member(used)) = resolved else {
            return Err("unproven private-property receiver is retained".into());
        };
        if used.location != location {
            continue;
        }
        if let Some(assignment) = access.parent().and_then(ast::AssignExpr::cast) {
            if assignment.target().is_some_and(|n| n.syntax() == &access) {
                if assignment.op().is_none_or(|op| tkind(&op) != T::Eq) || assignment.by_ref() {
                    return Err("mutating/reference field contracts are retained".into());
                }
                let value = assignment
                    .value()
                    .ok_or("unresolved property initializer")?;
                let ty = type_at(ws.db, path, trimmed_range(value.syntax()).start())
                    .ok_or("unproven property initializer")?;
                if !concrete_input(ws, &ty, source) {
                    return Err("unproven private-property producers are retained".into());
                }
                continue;
            }
        }
        // Dynamic field receivers themselves may alias storage; a declared
        // private field is only generalized when every proven read is local.
        let _ = receiver;
        safe_value_use(ws, path, &access, source, methods)?;
    }
    let _ = root;
    Ok(())
}

fn concrete_input(ws: &PhpWorkspace<'_>, ty: &PhpType, source: &str) -> bool {
    match ty {
        PhpType::Named { fqn, .. } => {
            fqn.eq_ignore_ascii_case(source) || ws.db.is_subclass(fqn, source)
        }
        PhpType::Null => true,
        PhpType::Union(types) => types.iter().all(|t| concrete_input(ws, t, source)),
        _ => false,
    }
}

#[cfg(test)]
#[path = "other_interface_tests.rs"]
mod tests;
