//! Native signature transfer, deliberately independent of PHPDoc-effective types.
use super::{Candidate, ClassFacts, kind};
use crate::php::{
    db::PhpDb,
    model::{ClassKind, MethodInfo, Visibility},
    names::{NameContext, NameRole},
    types::{PhpType, keyword_type},
};
use rustphp_syntax::php::{
    PhpNodeKind as N, PhpSyntaxNode,
    ast::{FunctionLike, PhpAstNode},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeParameter {
    pub name: String,
    pub ty: Option<String>,
    pub default: Option<String>,
    pub by_ref: bool,
    pub variadic: bool,
    /// Parameter attributes, without promotion modifiers.
    pub attributes: String,
}
impl NativeParameter {
    pub fn render(&self) -> String {
        format!(
            "{}{}{}{}${}{}",
            self.attributes,
            self.ty
                .as_ref()
                .map(|t| format!("{t} "))
                .unwrap_or_default(),
            if self.by_ref { "&" } else { "" },
            if self.variadic { "..." } else { "" },
            self.name,
            self.default
                .as_ref()
                .map(|d| format!(" = {d}"))
                .unwrap_or_default()
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeMethodSignature {
    pub params: Vec<NativeParameter>,
    pub return_type: Option<String>,
}
fn class_name(
    db: &PhpDb,
    owner: &str,
    names: &NameContext,
    name: &str,
    is_type: bool,
) -> Result<String, String> {
    match name.to_ascii_lowercase().as_str() {
        "self" => {
            if db.class(owner).is_some_and(|c| c.kind == ClassKind::Trait) {
                return Err("Cannot transfer an unbound trait self signature".into());
            }
            Ok(format!("\\{owner}"))
        }
        "parent" => db
            .class(owner)
            .and_then(|c| c.parent.clone())
            .map(|n| format!("\\{n}"))
            .ok_or_else(|| "Cannot resolve the signature's parent class".into()),
        "static" if is_type => Ok("static".into()),
        "static" => Err("Cannot freeze a late-static default expression".into()),
        _ if is_type && keyword_type(name).is_some() => Ok(name.to_string()),
        _ => Ok(format!("\\{}", names.resolve_class_name(name))),
    }
}
fn rewrite(
    db: &PhpDb,
    owner: &str,
    names: &NameContext,
    node: &PhpSyntaxNode,
    is_type: bool,
    source: &str,
) -> Result<String, String> {
    let mut text = node.text().to_string();
    let start = usize::from(node.text_range().start());
    let mut edits = Vec::new();
    for name in node.descendants().filter(|n| kind(n) == Some(N::Name)) {
        let original = super::significant_text(&name);
        let parent = name.parent().and_then(|n| kind(&n));
        let replacement = if is_type
            || matches!(parent, Some(N::ClassConstFetch | N::NewExpr | N::Attribute))
        {
            if parent == Some(N::ClassConstFetch) {
                let fqn = class_name(db, owner, names, &original, false)?;
                if let Some(fetch) = name.parent() {
                    if let Some(member) = fetch.children().find(|n| kind(n) == Some(N::Identifier))
                    {
                        let constant = super::significant_text(&member);
                        if db.class(fqn.trim_start_matches('\\')).is_some_and(|c| {
                            c.constants
                                .iter()
                                .any(|v| v.name == constant && v.visibility == Visibility::Private)
                        }) {
                            return Err(
                                "Cannot transfer a default referring to a private class constant"
                                    .into(),
                            );
                        }
                    }
                }
            }
            class_name(db, owner, names, &original, is_type)?
        } else if parent == Some(N::ConstFetch) {
            if matches!(
                original.to_ascii_lowercase().as_str(),
                "true" | "false" | "null"
            ) {
                original.clone()
            } else {
                let candidates = names.resolve_function_or_constant(&original, NameRole::Constant);
                let resolved = db
                    .first_constant(&candidates)
                    .map(|c| c.fqn)
                    .or_else(|| {
                        if candidates.len() == 1 {
                            candidates.first().cloned()
                        } else if original.starts_with("PHP_") {
                            Some(original.clone())
                        } else {
                            None
                        }
                    })
                    .ok_or_else(|| format!("Cannot resolve default constant {original}"))?;
                format!("\\{resolved}")
            }
        } else {
            return Err(format!("Cannot safely rebind signature name {original}"));
        };
        edits.push((
            usize::from(name.text_range().start()) - start,
            usize::from(name.text_range().end()) - start,
            replacement,
        ));
    }
    // Magic constants depend on the original declaration, not the generated one.
    for token in node
        .descendants_with_tokens()
        .filter_map(|n| n.into_token())
    {
        let value = match token.text().to_ascii_uppercase().as_str() {
            "__FILE__" => Some(source.to_string()),
            "__DIR__" => Some(
                std::path::Path::new(source)
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new(""))
                    .to_string_lossy()
                    .into_owned(),
            ),
            "__CLASS__" => {
                if db.class(owner).is_some_and(|c| c.kind == ClassKind::Trait) {
                    return Err("Cannot freeze the consuming class of a trait default".into());
                }
                Some(owner.to_string())
            }
            "__NAMESPACE__" => Some(names.namespace.clone()),
            "__TRAIT__" => Some(
                if db.class(owner).is_some_and(|c| c.kind == ClassKind::Trait) {
                    owner.to_string()
                } else {
                    String::new()
                },
            ),
            "__METHOD__" | "__FUNCTION__" => {
                let method = node
                    .ancestors()
                    .find(|n| kind(n) == Some(N::MethodDecl))
                    .and_then(|n| n.children().find(|c| kind(c) == Some(N::Identifier)))
                    .map(|n| super::significant_text(&n))
                    .ok_or("Cannot resolve magic method context")?;
                Some(if token.text().eq_ignore_ascii_case("__METHOD__") {
                    format!("{owner}::{method}")
                } else {
                    method
                })
            }
            "__LINE__" => {
                let original = db
                    .text(std::path::Path::new(source))
                    .ok_or("Cannot resolve magic source line")?;
                let line = original[..usize::from(token.text_range().start())]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1;
                edits.push((
                    usize::from(token.text_range().start()) - start,
                    usize::from(token.text_range().end()) - start,
                    line.to_string(),
                ));
                None
            }
            _ => None,
        };
        if let Some(value) = value {
            edits.push((
                usize::from(token.text_range().start()) - start,
                usize::from(token.text_range().end()) - start,
                format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'")),
            ));
        }
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (a, b, value) in edits {
        text.replace_range(a..b, &value);
    }
    Ok(text)
}
fn check_type(ty: &str, version: (u8, u8), returns: bool) -> Result<(), String> {
    let lower = ty.to_ascii_lowercase();
    let min = if lower.contains('|') && lower.contains('&') {
        (8, 2)
    } else if lower.contains('&') || lower == "never" {
        (8, 1)
    } else if lower.contains('|') || matches!(lower.as_str(), "mixed" | "static") {
        (8, 0)
    } else if matches!(lower.as_str(), "null" | "true" | "false") {
        (8, 2)
    } else if lower.starts_with('?') || matches!(lower.as_str(), "void" | "iterable") {
        (7, 1)
    } else if lower == "object" {
        (7, 2)
    } else if returns || matches!(lower.as_str(), "int" | "float" | "string" | "bool") {
        (7, 0)
    } else if lower == "callable" {
        (5, 4)
    } else if lower == "array" {
        (5, 1)
    } else {
        (5, 0)
    };
    if version < min {
        Err(format!("Native type {ty} requires PHP {}.{}", min.0, min.1))
    } else {
        Ok(())
    }
}
/// Render source-native declarations in a new lexical context. Types are fully
/// qualified to avoid target import collisions. No PHPDoc type becomes native.
pub fn native_method_signature(
    db: &PhpDb,
    owner: &str,
    method: &MethodInfo,
    _target: &NameContext,
    php_version: (u8, u8),
) -> Result<NativeMethodSignature, String> {
    if db
        .class(owner)
        .is_some_and(|class| class.anonymous_id().is_some())
    {
        return Err(
            "Anonymous class signatures cannot be relocated using a runtime class name".into(),
        );
    }
    let parse = db
        .parse(&method.location.path)
        .ok_or("Method source is unavailable")?;
    let root = parse.syntax_node();
    let declaration = root
        .descendants()
        .find(|n| {
            kind(n) == Some(N::MethodDecl)
                && n.children().any(|c| {
                    kind(&c) == Some(N::Identifier) && c.text_range() == method.location.range
                })
        })
        .ok_or("Native method declaration is unavailable")?;
    let function = FunctionLike::cast(declaration.clone()).ok_or("Expected a native method")?;
    let names = NameContext::at(&root, declaration.text_range().start());
    let source = method.location.path.to_string_lossy();
    let mut params = Vec::new();
    for param in function.params() {
        let ty = param
            .ty()
            .map(|t| rewrite(db, owner, &names, t.syntax(), true, &source))
            .transpose()?;
        if let Some(ty) = &ty {
            check_type(ty, php_version, false)?;
        }
        if param.is_variadic() && php_version < (5, 6) {
            return Err("Variadic parameters require PHP 5.6".into());
        }
        let attributes = param
            .syntax()
            .children()
            .filter(|n| kind(n) == Some(N::AttributeGroup))
            .map(|n| rewrite(db, owner, &names, &n, false, &source))
            .collect::<Result<Vec<_>, _>>()?;
        if !attributes.is_empty() && php_version < (8, 0) {
            return Err("Parameter attributes require PHP 8.0".into());
        }
        let default = param
            .default()
            .map(|d| rewrite(db, owner, &names, d.syntax(), false, &source))
            .transpose()?;
        if param.default().is_some_and(|d| {
            d.syntax()
                .descendants()
                .any(|n| kind(&n) == Some(N::NewExpr))
        }) && php_version < (8, 1)
        {
            return Err("Object parameter defaults require PHP 8.1".into());
        }
        params.push(NativeParameter {
            name: param.name().ok_or("Unnamed parameter")?,
            ty,
            default,
            by_ref: param.by_ref(),
            variadic: param.is_variadic(),
            attributes: if attributes.is_empty() {
                String::new()
            } else {
                format!("{} ", attributes.join(" "))
            },
        });
    }
    let return_type = declaration
        .children()
        .find(|n| kind(n) == Some(N::ReturnType))
        .map(|n| {
            let value = rewrite(db, owner, &names, &n, true, &source)?;
            let value = value.trim().trim_start_matches(':').trim().to_string();
            check_type(&value, php_version, true)?;
            Ok::<_, String>(value)
        })
        .transpose()?;
    Ok(NativeMethodSignature {
        params,
        return_type,
    })
}

impl NativeMethodSignature {
    pub fn params_text(&self) -> String {
        self.params
            .iter()
            .map(NativeParameter::render)
            .collect::<Vec<_>>()
            .join(", ")
    }
    pub fn return_text(&self) -> String {
        self.return_type
            .as_ref()
            .map(|t| format!(": {t}"))
            .unwrap_or_default()
    }
}

/// Checked constructor planning resolves the effective inherited constructor,
/// including ancestors beyond the immediate parent. Errors never produce edits.
pub fn constructor_checked(
    db: &PhpDb,
    facts: &ClassFacts,
    fields: &[String],
    options: &super::GenerateOptions,
    php_version: (u8, u8),
    render: super::TemplateRenderer,
) -> Result<Vec<(rustphp_core::TextRange, String)>, String> {
    if facts
        .methods
        .iter()
        .any(|m| m.eq_ignore_ascii_case("__construct"))
    {
        return Err("This class already declares a constructor".into());
    }
    if facts.kind != ClassKind::Class {
        return Err("A constructor can only be generated in a class".into());
    }
    let mut compatible_options = options.clone();
    compatible_options.promoted &= php_version >= (8, 0);
    let options = &compatible_options;
    for field in facts
        .fields
        .iter()
        .filter(|f| fields.contains(&f.name) && !f.is_static)
    {
        if let Some(ty) = &field.ty {
            check_type(ty, php_version, false)?;
        }
        if options.promoted && field.readonly && php_version < (8, 1) {
            return Err("Readonly promotion requires PHP 8.1".into());
        }
    }
    let mut ancestor = facts.parent.clone();
    let mut seen = std::collections::HashSet::new();
    while let Some(name) = ancestor {
        if seen.len() >= 64 || !seen.insert(name.to_ascii_lowercase()) {
            return Err("Cannot resolve a bounded constructor hierarchy".into());
        }
        let class = db
            .class(&name)
            .ok_or("The constructor's parent hierarchy is unavailable")?;
        if class.method("__construct").is_some() {
            break;
        }
        ancestor = class.parent.clone();
    }
    let inherited = facts.parent.as_ref().and_then(|parent| {
        db.member(
            &PhpType::named(parent),
            crate::php::db::MemberKind::Method,
            "__construct",
        )
    });
    if inherited
        .as_ref()
        .and_then(|m| m.method.as_ref())
        .is_some_and(|m| m.is_final)
    {
        return Err("A final parent constructor cannot be overridden".into());
    }
    let mut parent_params = None;
    let mut parent_native = None;
    if options.parent_call {
        if let Some(member) = inherited {
            if let Some(method) = member.method {
                if method.is_abstract {
                    return Err("An abstract parent constructor cannot be called".into());
                }
                if method.visibility == Visibility::Private {
                    return Err("The parent constructor is private".into());
                }
                let native = native_method_signature(
                    db,
                    &member.class.fqn,
                    &method,
                    &facts.names,
                    php_version,
                )?;
                parent_native = Some(native.params);
                parent_params = Some(method.params);
            }
        }
    }
    let edits = super::constructor_impl(
        facts,
        fields,
        parent_params.as_deref(),
        parent_native.as_deref(),
        options,
        render,
    );
    for (_, code) in &edits {
        validate_generated(code, php_version)?;
    }
    Ok(edits)
}

/// Refresh source-native signatures and validate the selected PHP version before
/// rendering. The persisted GenerateOptions schema does not encode project level.
pub fn method_stubs_checked(
    db: &PhpDb,
    facts: &ClassFacts,
    chosen: &[Candidate],
    options: &super::GenerateOptions,
    php_version: (u8, u8),
    render: super::TemplateRenderer,
) -> Result<String, String> {
    let mut chosen = chosen.to_vec();
    for candidate in &mut chosen {
        let owner = db
            .class(&candidate.owner)
            .ok_or("The method owner is no longer available")?;
        let method = owner
            .method(&candidate.method.name)
            .ok_or("The selected method no longer exists")?;
        if method.magic || method.is_final || method.visibility == Visibility::Private {
            return Err("The selected method is no longer overridable".into());
        }
        candidate.method = method.clone();
        candidate.owner_kind = owner.kind;
        candidate.native = native_method_signature(
            db,
            &candidate.owner,
            &candidate.method,
            &facts.names,
            php_version,
        )?;
    }
    let mut options = options.clone();
    options.override_attribute &= php_version >= (8, 3);
    let code = super::method_stubs_with(facts, &chosen, &options, render);
    validate_generated(&code, php_version)?;
    Ok(code)
}

/// Version-aware accessors preserve fluent return statements when a legacy PHP
/// target cannot express a static return declaration.
pub fn accessors_checked(
    facts: &ClassFacts,
    fields: &[String],
    getters: bool,
    setters: bool,
    options: &super::GenerateOptions,
    php_version: (u8, u8),
    render: super::TemplateRenderer,
) -> Result<String, String> {
    let mut emitted = std::collections::HashSet::new();
    for field in facts.fields.iter().filter(|f| fields.contains(&f.name)) {
        let base = super::ucfirst(super::strip_prefix(&field.name, &options.prefixes));
        let bool_like = field
            .ty
            .as_deref()
            .is_some_and(|t| matches!(t.trim_start_matches('?'), "bool" | "true" | "false"));
        let getter = if bool_like && !base.starts_with("Is") {
            format!("is{base}")
        } else {
            format!("get{base}")
        };
        let setter = format!("set{base}");
        for name in [(getters, getter), (setters && !field.readonly, setter)] {
            let lower = name.1.to_ascii_lowercase();
            if name.0 && !facts.methods.contains(&lower) && !emitted.insert(lower) {
                return Err(format!(
                    "Selected fields generate the same accessor {}",
                    name.1
                ));
            }
        }
    }
    for field in facts.fields.iter().filter(|f| fields.contains(&f.name)) {
        if let Some(ty) = &field.ty {
            check_type(ty, php_version, false)?;
        }
    }
    let code = super::accessors_impl(
        facts,
        fields,
        getters,
        setters,
        options,
        php_version,
        render,
    );
    validate_generated(&code, php_version)?;
    Ok(code)
}

/// __toString predates return type declarations; keep its body on PHP 5.x.
pub fn to_string_checked(facts: &ClassFacts, fields: &[String], php_version: (u8, u8)) -> String {
    let code = super::to_string_method(facts, fields);
    if php_version < (7, 0) {
        code.replacen("function __toString(): string", "function __toString()", 1)
    } else {
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::{
        db::MemorySource,
        generate::{GenerateOptions, candidates, class_at},
    };
    use rustphp_core::TextSize;
    use std::sync::Arc;
    fn setup(base: &str, child: &str) -> (PhpDb, ClassFacts) {
        let source = MemorySource::new();
        source.insert("/p/Base.php", base);
        source.insert("/p/Child.php", child);
        let facts = class_at(
            child,
            TextSize::new(child.find("Child").unwrap() as u32),
            "    ",
        )
        .unwrap();
        (PhpDb::new(Arc::new(source)), facts)
    }
    #[test]
    fn native_types_ignore_rich_docs_and_rebind_imports_self_parent_defaults() {
        let (db, facts) = setup(
            "<?php namespace Lib; use Vendor\\Item as Alias; use const Vendor\\LIMIT as CAP; class Ancestor {} abstract class Base extends Ancestor { /** @param list<Alias> $items @param non-empty-string $text */ abstract protected function &load(array $items, $text, ?Alias &$item = null, self $same = new self(), parent $up = new parent(), string $label = 'a  b', int $limit = CAP): self; }",
            "<?php namespace App; use Lib\\Base; class Child extends Base {} ",
        );
        // Constants are resolved without evaluating application PHP.
        db.set_overlay(
            "/p/Constants.php",
            "<?php namespace Vendor; const LIMIT = 10;",
        );
        let class = db.class("Lib\\Base").unwrap();
        let method = class.method("load").unwrap();
        let native =
            native_method_signature(&db, "Lib\\Base", method, &facts.names, (8, 1)).unwrap();
        assert_eq!(native.params[0].ty.as_deref(), Some("array"));
        assert!(native.params[1].ty.is_none());
        assert_eq!(native.params[2].render(), "?\\Vendor\\Item &$item = null");
        assert_eq!(
            native.params[3].render(),
            "\\Lib\\Base $same = new \\Lib\\Base()"
        );
        assert_eq!(
            native.params[4].render(),
            "\\Lib\\Ancestor $up = new \\Lib\\Ancestor()"
        );
        assert_eq!(native.params[5].default.as_deref(), Some("'a  b'"));
        assert_eq!(native.params[6].default.as_deref(), Some("\\Vendor\\LIMIT"));
        assert_eq!(native.return_text(), ": \\Lib\\Base");
        assert!(native_method_signature(&db, "Lib\\Base", method, &facts.names, (8, 0)).is_err());
        let code = method_stubs_checked(
            &db,
            &facts,
            &candidates(&db, &facts, true),
            &GenerateOptions::default(),
            (8, 1),
            &|_, _| None,
        )
        .unwrap();
        assert!(
            code.contains("protected function &load(array $items, $text,"),
            "{code}"
        );
        assert!(!code.contains("list<"));
    }
    #[test]
    fn hierarchy_method_keeps_lexical_owner_not_child_binding() {
        let (db, facts) = setup(
            "<?php namespace Lib; class Root {} class Base extends Root { public function identity(self $value, parent $other): static { return $this; } } class Middle extends Base {}",
            "<?php namespace App; class Child extends \\Lib\\Middle {} ",
        );
        let chosen = candidates(&db, &facts, false);
        let native = &chosen
            .iter()
            .find(|c| c.method.name == "identity")
            .unwrap()
            .native;
        assert_eq!(
            native.params_text(),
            "\\Lib\\Base $value, \\Lib\\Root $other"
        );
        assert_eq!(native.return_text(), ": static");
    }
    #[test]
    fn defaults_keep_reference_variadics_arrays_and_magic_source_context() {
        let (db, facts) = setup(
            "<?php namespace Lib; abstract class Base { abstract public function &values(&$first, array $options = ['x' => 'a  b', 'dir' => __DIR__, 'class' => __CLASS__], &...$rest); }",
            "<?php class Child extends \\Lib\\Base {} ",
        );
        let chosen = candidates(&db, &facts, true);
        let native = &chosen[0].native;
        assert_eq!(native.params[0].render(), "&$first");
        assert_eq!(native.params[2].render(), "&...$rest");
        let default = native.params[1].default.as_ref().unwrap();
        assert!(default.contains("'a  b'"), "{default}");
        assert!(default.contains("'/p'"), "{default}");
        assert!(default.contains("'Lib\\\\Base'"), "{default}");
    }
    #[test]
    fn checked_constructor_renames_collisions_orders_optionals_and_expands_hierarchy() {
        let (db, facts) = setup(
            "<?php namespace Lib; class Base { public function __construct(int &$id, string $label = 'a  b', ...$rest) {} } class Middle extends Base {}",
            "<?php class Child extends \\Lib\\Middle { private int $id; private string $m_label; private string $label; } ",
        );
        let options = GenerateOptions {
            parent_call: true,
            prefixes: vec!["m_".into()],
            ..Default::default()
        };
        let edits = constructor_checked(
            &db,
            &facts,
            &["id".into(), "m_label".into(), "label".into()],
            &options,
            (8, 1),
            &|_, _| None,
        )
        .unwrap();
        let raw_code = &edits.last().unwrap().1;
        assert!(raw_code.contains("'a  b'"), "literal bytes: {raw_code}");
        let code = raw_code.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(code.contains("int &$id2, int $id, string $label, string $label2, string $label3 = 'a b', ...$rest"), "{code}");
        assert!(
            code.contains("parent::__construct($id2, $label3, ...$rest);"),
            "{code}"
        );
        assert!(code.contains("$this->m_label = $label;"));
        assert!(code.contains("$this->label = $label2;"));
    }
    #[test]
    fn final_private_abstract_parent_and_existing_constructor_fail_atomically() {
        for declaration in [
            "final public function __construct() {}",
            "private function __construct() {}",
            "abstract public function __construct();",
        ] {
            let base = format!("<?php abstract class Base {{ {declaration} }}");
            let (db, facts) = setup(&base, "<?php class Child extends Base { private $value; }");
            assert!(
                constructor_checked(
                    &db,
                    &facts,
                    &["value".into()],
                    &GenerateOptions {
                        parent_call: true,
                        ..Default::default()
                    },
                    (8, 1),
                    &|_, _| None
                )
                .is_err(),
                "{declaration}"
            );
        }
        let (db, facts) = setup(
            "<?php class Base {}",
            "<?php class Child extends Base { public function __construct() {} }",
        );
        assert!(
            constructor_checked(
                &db,
                &facts,
                &[],
                &GenerateOptions::default(),
                (8, 1),
                &|_, _| None
            )
            .is_err()
        );
    }
    #[test]
    fn version_guards_union_intersection_override_and_legacy_accessors() {
        let (db, facts) = setup(
            "<?php abstract class Base { abstract public function union(int|string $value): mixed; abstract public function intersection(A&B $value): never; }",
            "<?php class Child extends Base { private $value; }",
        );
        let class = db.class("Base").unwrap();
        assert!(
            native_method_signature(
                &db,
                "Base",
                class.method("union").unwrap(),
                &facts.names,
                (7, 4)
            )
            .is_err()
        );
        assert!(
            native_method_signature(
                &db,
                "Base",
                class.method("intersection").unwrap(),
                &facts.names,
                (8, 0)
            )
            .is_err()
        );
        assert!(
            native_method_signature(
                &db,
                "Base",
                class.method("intersection").unwrap(),
                &facts.names,
                (8, 1)
            )
            .is_ok()
        );
        let options = GenerateOptions {
            fluent: true,
            promoted: true,
            ..Default::default()
        };
        let accessors = accessors_checked(
            &facts,
            &["value".into()],
            true,
            true,
            &options,
            (5, 6),
            &|_, _| None,
        )
        .unwrap();
        assert!(!accessors.contains(": static"));
        assert!(!accessors.contains(": void"));
        assert!(accessors.contains("return $this;"));
        assert!(!to_string_checked(&facts, &["value".into()], (5, 6)).contains(": string"));
        let edits =
            constructor_checked(&db, &facts, &["value".into()], &options, (7, 4), &|_, _| {
                None
            })
            .unwrap();
        assert_eq!(edits.len(), 1);
        assert!(edits[0].1.contains("$this->value = $value;"));
        let (db, facts) = setup(
            "<?php class Base { public function run(): void {} }",
            "<?php class Child extends Base {}",
        );
        let code = method_stubs_checked(
            &db,
            &facts,
            &candidates(&db, &facts, false),
            &GenerateOptions {
                override_attribute: true,
                ..Default::default()
            },
            (8, 2),
            &|_, _| None,
        )
        .unwrap();
        assert!(!code.contains("Override"));
    }
    #[test]
    fn private_constants_are_refused() {
        let (db, facts) = setup(
            "<?php class Base { private const VALUE=1; public function run($value = self::VALUE) {} }",
            "<?php class Child extends Base {}",
        );
        let class = db.class("Base").unwrap();
        assert!(
            native_method_signature(
                &db,
                "Base",
                class.method("run").unwrap(),
                &facts.names,
                (8, 4)
            )
            .is_err()
        );
    }
}

fn validate_generated(code: &str, version: (u8, u8)) -> Result<(), String> {
    let source = format!("<?php class Generated {{ {code} }}");
    let parse = rustphp_syntax::php::parse(&source);
    if !parse.errors().is_empty() {
        return Err("The generated code template does not form a valid declaration".into());
    }
    for function in parse
        .syntax_node()
        .descendants()
        .filter_map(FunctionLike::cast)
    {
        for param in function.params() {
            if let Some(ty) = param.ty() {
                check_type(&ty.text(), version, false)?;
            }
        }
        if let Some(ty) = function
            .syntax()
            .children()
            .find(|n| kind(n) == Some(N::ReturnType))
        {
            check_type(
                ty.text().to_string().trim().trim_start_matches(':').trim(),
                version,
                true,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    use crate::php::{
        db::MemorySource,
        generate::{GenerateOptions, candidates, class_at},
    };
    use std::sync::Arc;
    #[test]
    fn selected_methods_refresh_modifiers_and_refuse_new_final_or_removed_contracts() {
        let source = MemorySource::new();
        source.insert(
            "/p/Base.php",
            "<?php class Base { public function run($value) {} }",
        );
        let child = "<?php class Child extends Base {}";
        source.insert("/p/Child.php", child);
        let db = PhpDb::new(Arc::new(source));
        let facts = class_at(child, rustphp_core::TextSize::new(13), "    ").unwrap();
        let selected = candidates(&db, &facts, false);
        db.set_overlay(
            "/p/Base.php",
            "<?php class Base { protected static function &run(int &$changed = 1): array {} }",
        );
        let code = method_stubs_checked(
            &db,
            &facts,
            &selected,
            &GenerateOptions::default(),
            (8, 1),
            &|_, _| None,
        )
        .unwrap();
        assert!(
            code.contains("protected static function &run(int &$changed = 1): array"),
            "{code}"
        );
        for changed in [
            "<?php class Base { final public function run() {} }",
            "<?php class Base { private function run() {} }",
            "<?php class Base {}",
        ] {
            db.set_overlay("/p/Base.php", changed);
            assert!(
                method_stubs_checked(
                    &db,
                    &facts,
                    &selected,
                    &GenerateOptions::default(),
                    (8, 1),
                    &|_, _| None
                )
                .is_err(),
                "{changed}"
            );
        }
    }
    #[test]
    fn prefixed_field_accessor_collisions_fail_before_generation() {
        let text = "<?php class Child { private $m_name; private $name; }";
        let facts = class_at(text, rustphp_core::TextSize::new(13), "    ").unwrap();
        let options = GenerateOptions {
            prefixes: vec!["m_".into()],
            ..Default::default()
        };
        for (getters, setters) in [(true, false), (false, true), (true, true)] {
            assert!(
                accessors_checked(
                    &facts,
                    &["m_name".into(), "name".into()],
                    getters,
                    setters,
                    &options,
                    (8, 4),
                    &|_, _| None
                )
                .is_err()
            );
        }
        assert!(
            accessors_checked(
                &facts,
                &["m_name".into()],
                true,
                true,
                &options,
                (8, 4),
                &|_, _| None
            )
            .is_ok()
        );
    }
    #[test]
    fn legacy_custom_template_with_a_dangling_return_colon_is_refused() {
        let text = "<?php class Child { private $value; }";
        let facts = class_at(text, rustphp_core::TextSize::new(13), "    ").unwrap();
        assert!(
            accessors_checked(
                &facts,
                &["value".into()],
                false,
                true,
                &GenerateOptions::default(),
                (5, 6),
                &|_, _| Some("public function setValue($value): { $this->value = $value; }".into())
            )
            .is_err()
        );
    }
}
