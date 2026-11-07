//! The declarations of one PHP file with their types (roadmap "Symbol table &
//! scopes", "Type system"): classes, interfaces, traits and enums with
//! their members, functions and constants, built from the CST
//! (`rustphp_syntax::php`) and the PHPDoc of each declaration.
//!
//! Member types combine the declared type and the PHPDoc type: the PHPDoc
//! type wins unless it is `mixed` (it is usually the more precise one:
//! `array` vs `list<User>`). Types keep `self`/`static`/`parent` and
//! template names; they are resolved against the receiver when members are
//! looked up ([`super::db`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustphp_core::TextRange;
use rustphp_syntax::php::ast::{
    self, ClassLike, Expr, FunctionLike, Member, Modifier, ModifierList, PhpAstNode, Type,
};
use rustphp_syntax::php::query::doc_comment;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};

use super::names::NameContext;
use super::phpdoc::{self, DocBlock};
use super::types::{self, keyword_type, PhpType};

/// Where a declaration is: its file and the range of its name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    pub path: PathBuf,
    pub range: TextRange,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClassKind {
    Class,
    Interface,
    Trait,
    Enum,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Visibility {
    Public,
    Protected,
    Private,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamInfo {
    pub name: String,
    pub ty: PhpType,
    pub has_default: bool,
    /// The default value's source text (literal contents preserved).
    pub default: Option<String>,
    pub variadic: bool,
    pub by_ref: bool,
    pub promoted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MethodInfo {
    pub name: String,
    pub location: Location,
    pub visibility: Visibility,
    pub is_static: bool,
    pub is_abstract: bool,
    pub is_final: bool,
    pub params: Vec<ParamInfo>,
    /// The effective return type (PHPDoc over declared).
    pub return_type: PhpType,
    pub declared_return: Option<PhpType>,
    pub templates: Vec<String>,
    /// Declared by `@method`.
    pub magic: bool,
    pub deprecated: bool,
    pub by_ref: bool,
    pub description: String,
    /// `@throws` classes (fully qualified).
    pub throws: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyInfo {
    /// Without `$`.
    pub name: String,
    pub location: Location,
    pub ty: PhpType,
    pub declared: Option<PhpType>,
    pub visibility: Visibility,
    pub is_static: bool,
    pub readonly: bool,
    /// Declared by `@property*` (or an enum's `name`/`value`).
    pub magic: bool,
    pub read_only: bool,
    pub write_only: bool,
    pub deprecated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConstantInfo {
    pub name: String,
    pub location: Location,
    pub ty: PhpType,
    pub visibility: Visibility,
    /// An enum case.
    pub is_case: bool,
}

/// A trait method chosen over competing traits in one `use` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraitPrecedence {
    pub trait_fqn: String,
    pub method: String,
    pub instead_of: Vec<String>,
    /// Traits from the containing `use` declaration (adaptations are scoped to it).
    pub use_traits: Vec<String>,
}

/// An `as` adaptation. A missing alias changes visibility without adding a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraitAlias {
    /// `None` for an unqualified method reference such as `method as alias`.
    pub trait_fqn: Option<String>,
    pub method: String,
    pub alias: Option<String>,
    pub visibility: Option<Visibility>,
    pub use_traits: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassInfo {
    pub fqn: String,
    pub name: String,
    pub kind: ClassKind,
    pub location: Location,
    pub is_abstract: bool,
    pub is_final: bool,
    pub is_readonly: bool,
    pub parent: Option<String>,
    pub interfaces: Vec<String>,
    pub traits: Vec<String>,
    pub trait_precedences: Vec<TraitPrecedence>,
    pub trait_aliases: Vec<TraitAlias>,
    /// Generic arguments of the parent / interfaces / traits from
    /// `@extends`, `@implements`, `@use`: `(fqn, args)`.
    pub supertype_args: Vec<(String, Vec<PhpType>)>,
    pub templates: Vec<(String, Option<PhpType>)>,
    pub methods: Vec<MethodInfo>,
    pub properties: Vec<PropertyInfo>,
    pub constants: Vec<ConstantInfo>,
    pub mixins: Vec<PhpType>,
    /// The backing type of a backed enum.
    pub backing: Option<PhpType>,
    pub deprecated: bool,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionInfo {
    pub fqn: String,
    pub name: String,
    pub location: Location,
    pub params: Vec<ParamInfo>,
    pub return_type: PhpType,
    pub declared_return: Option<PhpType>,
    pub templates: Vec<String>,
    pub by_ref: bool,
    pub deprecated: bool,
    pub description: String,
    /// `@throws` classes (fully qualified).
    pub throws: Vec<String>,
    /// rustphp-stubs `#[LanguageLevelTypeAware(["8.0" => "T"], default: "U")]`
    /// on the declaration: the return type by PHP version (ascending), and
    /// the type below the first version. [`FunctionInfo::return_type`] holds
    /// the newest variant; [`FunctionInfo::return_type_at`] selects one.
    pub level_returns: Option<LevelTypes>,
}

/// A language-level dependent stub type.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelTypes {
    pub versions: Vec<((u8, u8), PhpType)>,
    pub default: PhpType,
}

impl LevelTypes {
    /// The variant for `level`; the newest one when the level is unknown.
    pub fn at(&self, level: Option<(u8, u8)>) -> &PhpType {
        match level {
            None => self.versions.last().map_or(&self.default, |(_, ty)| ty),
            Some(level) => self
                .versions
                .iter()
                .rev()
                .find(|(from, _)| *from <= level)
                .map_or(&self.default, |(_, ty)| ty),
        }
    }
}

impl FunctionInfo {
    /// The return type at the project's PHP language level.
    pub fn return_type_at(&self, level: Option<(u8, u8)>) -> &PhpType {
        self.level_returns
            .as_ref()
            .map_or(&self.return_type, |levels| levels.at(level))
    }
}

/// Parses rustphp-stubs `#[LanguageLevelTypeAware(["8.0" => "array"],
/// default: "array|false")]` on `node` (a function-like declaration).
pub(crate) fn level_type_aware(node: &PhpSyntaxNode, names: &NameContext) -> Option<LevelTypes> {
    let attribute = node
        .children()
        .filter(|child| child.kind().node() == Some(N::AttributeGroup))
        .flat_map(|group| group.children().collect::<Vec<_>>())
        .find(|attribute| {
            attribute
                .children()
                .find(|c| c.kind().node() == Some(N::Name))
                .is_some_and(|name| {
                    let text = name.text().to_string();
                    text.rsplit('\\').next() == Some("LanguageLevelTypeAware")
                })
        })?;
    let text = attribute.text().to_string();
    let quoted = |at: usize| -> Option<(String, usize)> {
        let rest = &text[at..];
        let start = rest.find(['"', '\''])?;
        let quote = rest[start..].chars().next()?;
        let end = rest[start + 1..].find(quote)?;
        Some((rest[start + 1..start + 1 + end].to_string(), at + start + end + 2))
    };
    // The version list ends at the `]` outside quotes ("string[]" types).
    let list_start = text.find('[')?;
    let mut quote = None;
    let mut list_end = None;
    for (offset, ch) in text[list_start..].char_indices() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, ']') => {
                list_end = Some(list_start + offset);
                break;
            }
            _ => {}
        }
    }
    let list_end = list_end?;
    let mut versions = Vec::new();
    let mut at = list_start;
    while let Some((version, next)) = quoted(at).filter(|(_, next)| *next <= list_end) {
        let arrow = text[next..].find("=>")? + next;
        let (ty, after) = quoted(arrow)?;
        let mut parts = version.split('.');
        let major = parts.next()?.trim().parse().ok()?;
        let minor = parts.next().unwrap_or("0").trim().parse().ok()?;
        versions.push(((major, minor), types::parse_doc_type_str(&ty, names)?));
        at = after;
    }
    let default_at = text[list_end..].find("default")? + list_end;
    let (default, _) = quoted(default_at)?;
    let default = if default.is_empty() {
        PhpType::Mixed
    } else {
        types::parse_doc_type_str(&default, names)?
    };
    versions.sort_by_key(|(version, _)| *version);
    (!versions.is_empty()).then_some(LevelTypes { versions, default })
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConstInfo {
    pub fqn: String,
    pub location: Location,
    pub ty: PhpType,
}

/// Everything one file declares.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileModel {
    pub classes: Vec<Arc<ClassInfo>>,
    /// Physical declarations, deliberately absent from global symbol indexes.
    pub anonymous_classes: Vec<Arc<ClassInfo>>,
    pub functions: Vec<Arc<FunctionInfo>>,
    pub constants: Vec<ConstInfo>,
    /// Source-declared function/method template bounds and defaults. Kept by
    /// location so public callable signature structs remain compatible.
    pub callable_templates: std::collections::HashMap<Location, Vec<phpdoc::TemplateDeclaration>>,
    /// Class/interface/trait template metadata, including declared variance.
    pub class_template_declarations:
        std::collections::HashMap<Location, Vec<phpdoc::TemplateDeclaration>>,
}

/// Converts a declared type node.
pub fn declared_type(ty: &Type, names: &NameContext) -> PhpType {
    match ty {
        Type::NamedType(t) => {
            let Some(name) = t.name() else {
                return PhpType::Mixed;
            };
            let text = name.text_name();
            if let Some(k) = keyword_type(&text) {
                return k;
            }
            PhpType::named(names.resolve_class_name(&text))
        }
        Type::NullableType(t) => PhpType::nullable(
            t.inner()
                .map_or(PhpType::Mixed, |i| declared_type(&i, names)),
        ),
        Type::UnionType(t) => PhpType::union(t.types().map(|i| declared_type(&i, names))),
        Type::IntersectionType(t) => {
            PhpType::Intersection(t.types().map(|i| declared_type(&i, names)).collect())
        }
    }
}

/// The type of a constant expression (constant values, defaults).
pub fn literal_type(expr: &Expr) -> PhpType {
    match expr {
        Expr::Literal(l) => match l.kind() {
            Some(ast::LiteralKind::Int) => super::types::parse_integer(&l.text()).map_or_else(
                || PhpType::union([PhpType::Int, PhpType::Float]),
                PhpType::IntLiteral,
            ),
            Some(ast::LiteralKind::Float) => {
                super::types::parse_float(&l.text()).map_or(PhpType::Float, PhpType::FloatLiteral)
            }
            Some(ast::LiteralKind::String) => super::types::decode_string(&l.text())
                .map_or(PhpType::String, PhpType::string_literal),
            Some(ast::LiteralKind::MagicConstant) => {
                match l.token().and_then(|t| t.kind().token()) {
                    Some(T::Line) => PhpType::Int,
                    _ => PhpType::String,
                }
            }
            None => PhpType::Mixed,
        },
        Expr::InterpolatedString(_) | Expr::Heredoc(_) => PhpType::String,
        Expr::ArrayExpr(_) => PhpType::mixed_array(),
        Expr::ConstFetch(c) => match c
            .name()
            .map(|n| n.text_name().trim_start_matches('\\').to_ascii_lowercase())
            .as_deref()
        {
            Some("true") => PhpType::True,
            Some("false") => PhpType::False,
            Some("null") => PhpType::Null,
            _ => PhpType::Mixed,
        },
        Expr::PrefixExpr(p) => {
            let operand = p
                .operand()
                .map(|o| literal_type(&o))
                .unwrap_or(PhpType::Mixed);
            match p.op().and_then(|op| op.kind().token()) {
                Some(T::Minus) => operand.negate_integer(),
                Some(T::Plus) => operand,
                _ => PhpType::Mixed,
            }
        }
        Expr::BinaryExpr(b) if b.op().is_some_and(|o| o.kind() == T::Dot) => PhpType::String,
        Expr::ParenExpr(p) => p
            .syntax()
            .children()
            .find_map(Expr::cast)
            .map_or(PhpType::Mixed, |e| literal_type(&e)),
        _ => PhpType::Mixed,
    }
}

fn visibility(mods: Option<&ModifierList>) -> Visibility {
    match mods {
        Some(m) if m.has(Modifier::Private) => Visibility::Private,
        Some(m) if m.has(Modifier::Protected) => Visibility::Protected,
        _ => Visibility::Public,
    }
}

fn has(mods: Option<&ModifierList>, m: Modifier) -> bool {
    mods.is_some_and(|l| l.has(m))
}

fn doc_of(node: &PhpSyntaxNode, names: &NameContext) -> Option<DocBlock> {
    doc_comment(node).map(|d| phpdoc::parse(d.text(), names))
}

/// `names` plus the templates declared by `doc` (if any).
fn with_templates(names: &NameContext, node: &PhpSyntaxNode) -> NameContext {
    let mut names = names.clone();
    if let Some(doc) = doc_comment(node) {
        names.templates.extend(phpdoc::template_names(doc.text()));
    }
    names
}

/// The effective type of a declaration: the PHPDoc type unless it is `mixed`.
fn effective(declared: Option<PhpType>, doc: Option<PhpType>) -> PhpType {
    match (declared, doc) {
        (_, Some(doc)) if doc.is_known() => doc,
        (Some(declared), _) => declared,
        (None, doc) => doc.unwrap_or(PhpType::Mixed),
    }
}

fn params(func: &FunctionLike, names: &NameContext, doc: Option<&DocBlock>) -> Vec<ParamInfo> {
    func.params()
        .map(|p| {
            let name = p.name().unwrap_or_default();
            let declared = p.ty().map(|t| declared_type(&t, names));
            let doc_ty = doc.and_then(|d| {
                d.params
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, t)| t.clone())
            });
            let mut ty = effective(declared, doc_ty);
            if p.default()
                .is_some_and(|d| literal_type(&d) == PhpType::Null)
                && ty.is_known()
            {
                ty = PhpType::nullable(ty);
            }
            if p.is_variadic() {
                ty = PhpType::array(PhpType::Mixed, ty);
            }
            ParamInfo {
                name,
                ty,
                has_default: p.default().is_some(),
                default: p.default().map(|d| d.syntax().text().to_string()),
                variadic: p.is_variadic(),
                by_ref: p.by_ref(),
                promoted: p.is_promoted(),
            }
        })
        .collect()
}

fn location(path: &Path, node: Option<&PhpSyntaxNode>, fallback: &PhpSyntaxNode) -> Location {
    Location {
        path: path.to_path_buf(),
        range: node.unwrap_or(fallback).text_range(),
    }
}

/// Builds the model of a parsed file.
pub fn build(path: &Path, root: &PhpSyntaxNode) -> FileModel {
    let mut model = FileModel::default();
    let revision = super::anonymous::revision(&root.text().to_string());
    for node in root.descendants() {
        match node.kind().node() {
            Some(N::AnonymousClass) => {
                let names = NameContext::at(root, node.text_range().start());
                let Some(identity) =
                    super::anonymous::AnonymousClassId::new(path, node.text_range(), revision)
                else {
                    continue;
                };
                let location = Location {
                    path: path.into(),
                    range: node
                        .children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .find(|t| t.kind().token() == Some(T::Class))
                        .map_or(node.text_range(), |t| t.text_range()),
                };
                if let Some(info) = class_info_node(
                    path,
                    &node,
                    &names,
                    ClassKind::Class,
                    identity.key().into(),
                    "anonymous class".into(),
                    location,
                ) {
                    model.anonymous_classes.push(Arc::new(info));
                }
            }
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl) => {
                if let Some(class) = ClassLike::cast(node.clone()) {
                    let names = NameContext::at(root, node.text_range().start());
                    if let Some(info) = class_info(path, &class, &names) {
                        let class_names = with_templates(&names, class.syntax());
                        if let Some(doc) = doc_of(class.syntax(), &class_names) {
                            if !doc.template_declarations.is_empty() {
                                model
                                    .class_template_declarations
                                    .insert(info.location.clone(), doc.template_declarations);
                            }
                        }
                        model.classes.push(Arc::new(info));
                    }
                }
            }
            Some(N::FunctionDecl) => {
                let names = NameContext::at(root, node.text_range().start());
                if let Some(f) = function_info(path, &node, &names) {
                    model.functions.push(Arc::new(f));
                }
            }
            Some(N::ConstDecl) => {
                let names = NameContext::at(root, node.text_range().start());
                if let Some(c) = ast::ConstDecl::cast(node.clone()) {
                    for item in c.items() {
                        let Some(name) = item.name() else { continue };
                        let fqn = if names.namespace.is_empty() {
                            name.name()
                        } else {
                            format!("{}\\{}", names.namespace, name.name())
                        };
                        model.constants.push(ConstInfo {
                            fqn,
                            location: location(path, Some(name.syntax()), &node),
                            ty: item.value().map_or(PhpType::Mixed, |v| literal_type(&v)),
                        });
                    }
                }
            }
            Some(N::FuncCall) => {
                // `define('NAME', value)` (global constants by string name).
                if let Some(call) = ast::FuncCall::cast(node.clone()) {
                    if call.name().is_some_and(|n| {
                        n.text_name()
                            .trim_start_matches('\\')
                            .eq_ignore_ascii_case("define")
                    }) {
                        let args: Vec<_> =
                            call.args().map(|a| a.args().collect()).unwrap_or_default();
                        if let (Some(Some(Expr::Literal(name))), Some(value)) = (
                            args.first().map(|a: &ast::Arg| a.value()),
                            args.get(1).and_then(|a| a.value()),
                        ) {
                            let text = name.text();
                            let fqn = text
                                .trim_matches(|c| c == '\'' || c == '"')
                                .trim_start_matches('\\');
                            if !fqn.is_empty() && !fqn.contains(['$', '{']) {
                                model.constants.push(ConstInfo {
                                    fqn: fqn.to_string(),
                                    location: location(path, Some(name.syntax()), &node),
                                    ty: literal_type(&value),
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for declaration in root
        .descendants()
        .filter(|n| matches!(n.kind().node(), Some(N::FunctionDecl | N::MethodDecl)))
    {
        let mut names = NameContext::at(root, declaration.text_range().start());
        if let Some(class) = declaration
            .ancestors()
            .skip(1)
            .filter(|_| declaration.kind().node() == Some(N::MethodDecl))
            .find(|n| {
                matches!(
                    n.kind().node(),
                    Some(N::ClassDecl | N::TraitDecl | N::InterfaceDecl | N::EnumDecl)
                )
            })
        {
            names = with_templates(&names, &class);
        }
        names = with_templates(&names, &declaration);
        if let Some(doc) = doc_of(&declaration, &names) {
            if !doc.template_declarations.is_empty() {
                let name = declaration
                    .children()
                    .find(|n| n.kind().node() == Some(N::Identifier));
                model.callable_templates.insert(
                    location(path, name.as_ref(), &declaration),
                    doc.template_declarations,
                );
            }
        }
    }
    model
}

fn function_info(path: &Path, node: &PhpSyntaxNode, names: &NameContext) -> Option<FunctionInfo> {
    let decl = ast::FunctionDecl::cast(node.clone())?;
    let ident = decl.name()?;
    let names = with_templates(names, node);
    let doc = doc_of(node, &names);
    let func = FunctionLike::FunctionDecl(decl.clone());
    let declared = decl.return_type().map(|t| declared_type(&t, &names));
    let doc_ret = doc.as_ref().and_then(|d| d.return_type.clone());
    let level_returns = level_type_aware(node, &names);
    let fqn = if names.namespace.is_empty() {
        ident.name()
    } else {
        format!("{}\\{}", names.namespace, ident.name())
    };
    Some(FunctionInfo {
        fqn,
        name: ident.name(),
        location: location(path, Some(ident.syntax()), node),
        params: params(&func, &names, doc.as_ref()),
        return_type: match &level_returns {
            Some(levels) => levels.at(None).clone(),
            None => effective(declared.clone(), doc_ret),
        },
        declared_return: declared,
        templates: names.templates.clone(),
        by_ref: func.by_ref(),
        deprecated: doc.as_ref().is_some_and(|d| d.deprecated),
        throws: doc.as_ref().map(throws_of).unwrap_or_default(),
        description: doc.map(|d| d.description).unwrap_or_default(),
        level_returns,
    })
}

/// Assertion metadata belongs to the exact physical callable declaration.
/// The caller supplies its captured parse; no filesystem or runtime lookup occurs.
pub fn declaration_assertions(
    root: &PhpSyntaxNode,
    declaration: TextRange,
) -> Vec<phpdoc::DocAssertion> {
    let Some(callable) = root
        .covering_element(declaration)
        .ancestors()
        .find_map(FunctionLike::cast)
        .filter(|f| {
            matches!(
                f,
                FunctionLike::FunctionDecl(_) | FunctionLike::MethodDecl(_)
            )
        })
    else {
        return Vec::new();
    };
    // Cheap pre-check: most declarations carry no assertion tags at all.
    if !doc_comment(callable.syntax()).is_some_and(|doc| doc.text().contains("assert")) {
        return Vec::new();
    }
    let mut names = NameContext::at(root, callable.syntax().text_range().start());
    for owner in callable.syntax().ancestors() {
        if let Some(doc) = doc_comment(&owner) {
            names.templates.extend(phpdoc::template_names(doc.text()));
        }
    }
    doc_of(callable.syntax(), &names)
        .map(|doc| doc.assertions)
        .unwrap_or_default()
}

/// The classes of `@throws` tags.
fn throws_of(doc: &DocBlock) -> Vec<String> {
    doc.throws
        .iter()
        .flat_map(|t| {
            t.class_names()
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Read a trait method reference from the CST; the syntax AST does not expose
/// typed accessors for adaptation children yet.
fn trait_method_ref(node: &PhpSyntaxNode, names: &NameContext) -> Option<(Option<String>, String)> {
    let reference = node.children().find_map(ast::TraitMethodRef::cast)?;
    let trait_fqn = reference
        .syntax()
        .children()
        .find_map(ast::Name::cast)
        .map(|name| names.resolve_class_name(&name.text_name()));
    let method = reference
        .syntax()
        .children()
        .find_map(ast::Identifier::cast)?
        .name();
    Some((trait_fqn, method))
}

fn trait_adaptations(
    use_node: &ast::TraitUse,
    names: &NameContext,
    use_traits: &[String],
    info: &mut ClassInfo,
) {
    let Some(list) = use_node
        .syntax()
        .children()
        .find_map(ast::TraitAdaptationList::cast)
    else {
        return;
    };
    for node in list.syntax().children() {
        match node.kind().node() {
            Some(N::TraitPrecedence) => {
                let Some((Some(trait_fqn), method)) = trait_method_ref(&node, names) else {
                    continue;
                };
                let instead_of = node
                    .children()
                    .find_map(ast::NameList::cast)
                    .map(|list| {
                        list.names()
                            .map(|name| names.resolve_class_name(&name.text_name()))
                            .collect()
                    })
                    .unwrap_or_default();
                info.trait_precedences.push(TraitPrecedence {
                    trait_fqn,
                    method,
                    instead_of,
                    use_traits: use_traits.to_vec(),
                });
            }
            Some(N::TraitAlias) => {
                let Some((trait_fqn, method)) = trait_method_ref(&node, names) else {
                    continue;
                };
                let modifiers = node.children().find_map(ast::ModifierList::cast);
                let visibility = modifiers.as_ref().and_then(|m| {
                    if m.has(Modifier::Private) {
                        Some(Visibility::Private)
                    } else if m.has(Modifier::Protected) {
                        Some(Visibility::Protected)
                    } else if m.has(Modifier::Public) {
                        Some(Visibility::Public)
                    } else {
                        None
                    }
                });
                let alias = node
                    .children()
                    .find_map(ast::Identifier::cast)
                    .map(|id| id.name());
                info.trait_aliases.push(TraitAlias {
                    trait_fqn,
                    method,
                    alias,
                    visibility,
                    use_traits: use_traits.to_vec(),
                });
            }
            _ => {}
        }
    }
}

fn class_info(path: &Path, class: &ClassLike, names: &NameContext) -> Option<ClassInfo> {
    let ident = class.name()?;
    let kind = match class {
        ClassLike::ClassDecl(_) => ClassKind::Class,
        ClassLike::InterfaceDecl(_) => ClassKind::Interface,
        ClassLike::TraitDecl(_) => ClassKind::Trait,
        ClassLike::EnumDecl(_) => ClassKind::Enum,
    };
    let fqn = if names.namespace.is_empty() {
        ident.name()
    } else {
        format!("{}\\{}", names.namespace, ident.name())
    };
    class_info_node(
        path,
        class.syntax(),
        names,
        kind,
        fqn,
        ident.name(),
        location(path, Some(ident.syntax()), class.syntax()),
    )
}
fn class_info_node(
    path: &Path,
    node: &PhpSyntaxNode,
    names: &NameContext,
    kind: ClassKind,
    fqn: String,
    name: String,
    symbol_location: Location,
) -> Option<ClassInfo> {
    let names = with_templates(names, node);
    let doc = doc_of(node, &names);
    let clause = |kind| {
        node.children()
            .find(|n| n.kind().node() == Some(kind))
            .into_iter()
            .flat_map(|n| {
                n.descendants()
                    .filter_map(ast::Name::cast)
                    .collect::<Vec<_>>()
            })
            .map(|n| names.resolve_class_name(&n.text_name()))
            .collect::<Vec<_>>()
    };
    let extends = clause(N::ExtendsClause);
    let (parent, mut interfaces) = if kind == ClassKind::Interface {
        (None, extends)
    } else {
        (extends.into_iter().next(), Vec::new())
    };
    interfaces.extend(clause(N::ImplementsClause));
    let mods = node.children().find_map(ModifierList::cast);
    let mut info = ClassInfo {
        fqn: fqn.clone(),
        name,
        kind,
        location: symbol_location,
        is_abstract: has(mods.as_ref(), Modifier::Abstract),
        is_final: has(mods.as_ref(), Modifier::Final),
        is_readonly: has(mods.as_ref(), Modifier::Readonly),
        parent,
        interfaces,
        traits: Vec::new(),
        trait_precedences: Vec::new(),
        trait_aliases: Vec::new(),
        supertype_args: Vec::new(),
        templates: Vec::new(),
        methods: Vec::new(),
        properties: Vec::new(),
        constants: Vec::new(),
        mixins: Vec::new(),
        backing: None,
        deprecated: false,
        description: String::new(),
    };
    if kind == ClassKind::Enum {
        info.backing = node
            .children()
            .find(|c| c.kind() == N::EnumBackingType)
            .and_then(|b| b.children().find_map(Type::cast))
            .map(|t| declared_type(&t, &names));
        info.interfaces.push(if info.backing.is_some() {
            "BackedEnum".into()
        } else {
            "UnitEnum".into()
        });
        for (name, ty) in [
            ("name", Some(PhpType::String)),
            ("value", info.backing.clone()),
        ] {
            if let Some(ty) = ty {
                info.properties.push(PropertyInfo {
                    name: name.into(),
                    location: info.location.clone(),
                    ty,
                    declared: None,
                    visibility: Visibility::Public,
                    is_static: false,
                    readonly: true,
                    magic: true,
                    read_only: true,
                    write_only: false,
                    deprecated: false,
                });
            }
        }
    }
    if let Some(doc) = &doc {
        info.templates = doc.templates.clone();
        info.mixins = doc.mixins.clone();
        info.deprecated = doc.deprecated;
        info.description = doc.description.clone();
        for t in doc.extends.iter().chain(&doc.implements).chain(&doc.uses) {
            if let PhpType::Named { fqn, args } = t {
                info.supertype_args.push((fqn.clone(), args.clone()));
            }
        }
        for p in &doc.properties {
            info.properties.push(PropertyInfo {
                name: p.name.clone(),
                location: info.location.clone(),
                ty: p.ty.clone(),
                declared: None,
                visibility: Visibility::Public,
                is_static: false,
                readonly: false,
                magic: true,
                read_only: p.read_only,
                write_only: p.write_only,
                deprecated: false,
            });
        }
        for m in &doc.methods {
            info.methods.push(MethodInfo {
                name: m.name.clone(),
                location: info.location.clone(),
                visibility: Visibility::Public,
                is_static: m.is_static,
                is_abstract: false,
                is_final: false,
                params: m
                    .params
                    .iter()
                    .map(|(name, ty)| ParamInfo {
                        name: name.clone(),
                        ty: ty.clone(),
                        has_default: false,
                        default: None,
                        variadic: false,
                        by_ref: false,
                        promoted: false,
                    })
                    .collect(),
                return_type: m.return_type.clone(),
                declared_return: None,
                templates: Vec::new(),
                magic: true,
                deprecated: false,
                by_ref: false,
                description: String::new(),
                throws: Vec::new(),
            });
        }
    }
    for member in node
        .children()
        .find_map(ast::MemberList::cast)
        .into_iter()
        .flat_map(|list| list.members().collect::<Vec<_>>())
    {
        match member {
            Member::MethodDecl(m) => {
                let mnode = m.syntax().clone();
                let Some(mname) = m.name() else { continue };
                let mnames = with_templates(&names, &mnode);
                let mdoc = doc_of(&mnode, &mnames);
                let func = FunctionLike::MethodDecl(m.clone());
                let declared = m.return_type().map(|t| declared_type(&t, &mnames));
                let doc_ret = mdoc.as_ref().and_then(|d| d.return_type.clone());
                let mods = m.modifiers();
                let method_params = params(&func, &mnames, mdoc.as_ref());
                // Constructor promotion declares properties.
                for (p, param) in func.params().zip(&method_params) {
                    if !p.is_promoted() {
                        continue;
                    }
                    let pmods = p.modifiers();
                    info.properties.push(PropertyInfo {
                        name: param.name.clone(),
                        location: location(path, Some(p.syntax()), p.syntax()),
                        ty: param.ty.clone(),
                        declared: p.ty().map(|t| declared_type(&t, &mnames)),
                        visibility: visibility(pmods.as_ref()),
                        is_static: false,
                        readonly: has(pmods.as_ref(), Modifier::Readonly) || info.is_readonly,
                        magic: false,
                        read_only: false,
                        write_only: false,
                        deprecated: false,
                    });
                }
                // A declared method replaces an `@method` of the same name.
                info.methods
                    .retain(|x| !(x.magic && x.name.eq_ignore_ascii_case(&mname.name())));
                info.methods.push(MethodInfo {
                    name: mname.name(),
                    location: location(path, Some(mname.syntax()), &mnode),
                    visibility: visibility(mods.as_ref()),
                    is_static: has(mods.as_ref(), Modifier::Static),
                    is_abstract: has(mods.as_ref(), Modifier::Abstract)
                        || kind == ClassKind::Interface,
                    is_final: has(mods.as_ref(), Modifier::Final),
                    params: method_params,
                    return_type: match &level_returns {
            Some(levels) => levels.at(None).clone(),
            None => effective(declared.clone(), doc_ret),
        },
                    declared_return: declared,
                    templates: mnames.templates[names.templates.len()..].to_vec(),
                    magic: false,
                    deprecated: mdoc.as_ref().is_some_and(|d| d.deprecated),
                    by_ref: func.by_ref(),
                    throws: mdoc.as_ref().map(throws_of).unwrap_or_default(),
                    description: mdoc.map(|d| d.description).unwrap_or_default(),
                });
            }
            Member::PropertyDecl(p) => {
                let pnode = p.syntax().clone();
                let pdoc = doc_of(&pnode, &names);
                let mods = p.modifiers();
                let declared = p.ty().map(|t| declared_type(&t, &names));
                for item in p.items() {
                    let Some(name) = item.name() else { continue };
                    let doc_ty = pdoc.as_ref().and_then(|d| {
                        d.vars
                            .iter()
                            .find(|(n, _)| n.as_deref().is_none_or(|n| n == name))
                            .map(|(_, t)| t.clone())
                    });
                    let mut ty = effective(declared.clone(), doc_ty);
                    if !ty.is_known() {
                        ty = item.default().map_or(PhpType::Mixed, |d| literal_type(&d));
                        if ty == PhpType::Null {
                            ty = PhpType::Mixed;
                        }
                    }
                    info.properties.retain(|x| !(x.magic && x.name == name));
                    info.properties.push(PropertyInfo {
                        name,
                        location: location(path, Some(item.syntax()), &pnode),
                        ty,
                        declared: declared.clone(),
                        visibility: visibility(mods.as_ref()),
                        is_static: has(mods.as_ref(), Modifier::Static),
                        readonly: has(mods.as_ref(), Modifier::Readonly) || info.is_readonly,
                        magic: false,
                        read_only: false,
                        write_only: false,
                        deprecated: pdoc.as_ref().is_some_and(|d| d.deprecated),
                    });
                }
            }
            Member::ClassConstDecl(c) => {
                let cnode = c.syntax().clone();
                let cdoc = doc_of(&cnode, &names);
                let declared = c.ty().map(|t| declared_type(&t, &names));
                let mods = c.modifiers();
                for item in c.items() {
                    let Some(name) = item.name() else { continue };
                    let doc_ty = cdoc
                        .as_ref()
                        .and_then(|d| d.vars.first().map(|(_, t)| t.clone()));
                    let value_ty = item.value().map_or(PhpType::Mixed, |v| literal_type(&v));
                    let ty = effective(declared.clone(), doc_ty);
                    info.constants.push(ConstantInfo {
                        name: name.name(),
                        location: location(path, Some(name.syntax()), &cnode),
                        ty: if ty.is_known() { ty } else { value_ty },
                        visibility: visibility(mods.as_ref()),
                        is_case: false,
                    });
                }
            }
            Member::EnumCase(c) => {
                let Some(name) = c.name() else { continue };
                info.constants.push(ConstantInfo {
                    name: name.name(),
                    location: location(path, Some(name.syntax()), c.syntax()),
                    ty: PhpType::enum_case(&fqn, name.name()),
                    visibility: Visibility::Public,
                    is_case: true,
                });
            }
            Member::TraitUse(u) => {
                let use_traits: Vec<_> = u
                    .traits()
                    .iter()
                    .map(|name| names.resolve_class_name(&name.text_name()))
                    .collect();
                // Generic trait bindings are commonly documented on the
                // physical use statement, including statements with aliases.
                // A PHPDoc name alone must never introduce a trait edge.
                if let Some(doc) = doc_of(u.syntax(), &names) {
                    for used in doc.uses {
                        if let PhpType::Named { fqn, args } = used {
                            if use_traits
                                .iter()
                                .any(|name| name.eq_ignore_ascii_case(&fqn))
                                && !info
                                    .supertype_args
                                    .iter()
                                    .any(|(name, _)| name.eq_ignore_ascii_case(&fqn))
                            {
                                info.supertype_args.push((fqn, args));
                            }
                        }
                    }
                }
                trait_adaptations(&u, &names, &use_traits, &mut info);
                info.traits.extend(use_traits);
            }
        }
    }
    Some(info)
}

impl ClassInfo {
    /// The winning trait for a method suppressed in this trait-use group.
    pub fn trait_precedence(
        &self,
        method: &str,
        suppressed_trait: &str,
    ) -> Option<&TraitPrecedence> {
        self.trait_precedences.iter().find(|precedence| {
            precedence.method.eq_ignore_ascii_case(method)
                && precedence
                    .instead_of
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(suppressed_trait))
        })
    }

    /// The adaptation introducing an alias; visibility-only adaptations do
    /// not introduce another method name.
    pub fn trait_alias(&self, name: &str) -> Option<&TraitAlias> {
        self.trait_aliases.iter().find(|alias| {
            alias
                .alias
                .as_deref()
                .is_some_and(|alias| alias.eq_ignore_ascii_case(name))
        })
    }

    pub fn method(&self, name: &str) -> Option<&MethodInfo> {
        self.methods
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }
    pub fn property(&self, name: &str) -> Option<&PropertyInfo> {
        self.properties.iter().find(|p| p.name == name)
    }
    pub fn constant(&self, name: &str) -> Option<&ConstantInfo> {
        self.constants.iter().find(|c| c.name == name)
    }
    /// The class's own type with its templates as arguments.
    pub fn anonymous_id(&self) -> Option<super::anonymous::AnonymousClassId> {
        super::anonymous::AnonymousClassId::from_key(&self.fqn)
    }
    pub fn display_name(&self) -> &str {
        if self.anonymous_id().is_some() {
            "anonymous class"
        } else {
            &self.fqn
        }
    }
    pub fn self_type(&self) -> PhpType {
        if let Some(identity) = self.anonymous_id() {
            return PhpType::AnonymousClass(identity);
        }
        PhpType::Named {
            fqn: self.fqn.clone(),
            args: self
                .templates
                .iter()
                .map(|(n, _)| PhpType::Template(n.clone()))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_syntax::php::parse;

    #[test]
    fn trait_adaptation_precedence_and_alias_lookup() {
        let src = r#"<?php
namespace App;
use Vendor\A as Alpha;
use Vendor\B;
class Example {
    use Alpha, B {
        Alpha::method insteadof B;
        B::method as alias;
        Alpha::method as private hidden;
        B::other as protected;
    }
    use LocalTrait { LocalTrait::run as public execute; }
}
"#;
        let parse = parse(src);
        let model = build(Path::new("/p/Example.php"), &parse.syntax_node());
        let class = &model.classes[0];
        assert_eq!(class.traits, ["Vendor\\A", "Vendor\\B", "App\\LocalTrait"]);
        let precedence = class.trait_precedence("METHOD", "vendor\\b").unwrap();
        assert_eq!(precedence.trait_fqn, "Vendor\\A");
        assert_eq!(precedence.instead_of, ["Vendor\\B"]);
        assert_eq!(precedence.use_traits, ["Vendor\\A", "Vendor\\B"]);
        assert!(class.trait_precedence("method", "Vendor\\A").is_none());
        let alias = class.trait_alias("ALIAS").unwrap();
        assert_eq!(alias.trait_fqn.as_deref(), Some("Vendor\\B"));
        assert_eq!(alias.method, "method");
        assert_eq!(alias.visibility, None);
        assert_eq!(alias.use_traits, ["Vendor\\A", "Vendor\\B"]);
        assert_eq!(
            class.trait_alias("hidden").unwrap().visibility,
            Some(Visibility::Private)
        );
        assert_eq!(
            class.trait_alias("execute").unwrap().use_traits,
            ["App\\LocalTrait"]
        );
        assert_eq!(class.trait_aliases[2].alias, None);
        assert_eq!(
            class.trait_aliases[2].visibility,
            Some(Visibility::Protected)
        );
        assert!(class.trait_alias("other").is_none());
    }

    #[test]
    fn unqualified_trait_alias_preserves_missing_source() {
        let parse = parse("<?php class C { use A, B { method as public renamed; } }");
        let model = build(Path::new("/p/C.php"), &parse.syntax_node());
        let alias = model.classes[0].trait_alias("renamed").unwrap();
        assert_eq!(alias.trait_fqn, None);
        assert_eq!(alias.method, "method");
        assert_eq!(alias.visibility, Some(Visibility::Public));
        assert_eq!(alias.use_traits, ["A", "B"]);
    }

    #[test]
    fn classes_members_and_types() {
        let src = r#"<?php
namespace App\Models;

use Illuminate\Database\Eloquent\Model;
use Illuminate\Support\Collection;

/**
 * @template TKey of array-key
 * @property int $id
 * @property-read string $email
 * @method static self|null find(int $id)
 * @mixin \Illuminate\Database\Query\Builder
 * @extends Model<User>
 */
final class User extends Model implements \JsonSerializable
{
    use Notifiable;

    public const ROLE = 'user';
    private const int LIMIT = 10;

    /** @var list<Post> */
    public array $posts = [];
    protected ?string $name = null;
    public static $count = 0;

    public function __construct(private readonly int $age = 0) {}

    /** @return Collection<int, Post> */
    public function posts(): Collection { return collect(); }

    public function name(): ?string { return $this->name; }

    abstract protected static function make(string ...$parts): static;
}

enum Status: string { case Active = 'a'; }

function helper(int $a, $b = null): array {}
const VERSION = '1.0';
define('APP_ROOT', __DIR__);
"#;
        let parse = parse(src);
        let model = build(Path::new("/p/User.php"), &parse.syntax_node());
        assert_eq!(model.classes.len(), 2);
        let user = &model.classes[0];
        assert_eq!(user.fqn, "App\\Models\\User");
        assert_eq!(
            user.parent.as_deref(),
            Some("Illuminate\\Database\\Eloquent\\Model")
        );
        assert_eq!(user.interfaces, ["JsonSerializable"]);
        assert_eq!(user.traits, ["App\\Models\\Notifiable"]);
        assert!(user.is_final);
        assert_eq!(user.templates[0].0, "TKey");
        assert_eq!(
            user.mixins[0].to_string(),
            "\\Illuminate\\Database\\Query\\Builder"
        );
        assert_eq!(
            user.supertype_args[0].0,
            "Illuminate\\Database\\Eloquent\\Model"
        );
        assert_eq!(user.property("id").unwrap().ty, PhpType::Int);
        assert!(user.property("email").unwrap().read_only);
        assert_eq!(
            user.property("posts").unwrap().ty.to_string(),
            "list<\\App\\Models\\Post>"
        );
        assert_eq!(user.property("name").unwrap().ty.to_string(), "string|null");
        assert!(user.property("count").unwrap().is_static);
        let age = user.property("age").unwrap();
        assert_eq!(
            (age.ty.clone(), age.visibility, age.readonly),
            (PhpType::Int, Visibility::Private, true)
        );
        assert_eq!(
            user.constant("ROLE").unwrap().ty,
            PhpType::StringLiteral("user".into())
        );
        assert_eq!(user.constant("LIMIT").unwrap().ty, PhpType::Int);
        assert_eq!(
            user.method("posts").unwrap().return_type.to_string(),
            "\\Illuminate\\Support\\Collection<int, \\App\\Models\\Post>"
        );
        let find = user.method("find").unwrap();
        assert!(find.magic && find.is_static);
        assert_eq!(find.return_type.to_string(), "self|null");
        let make = user.method("make").unwrap();
        assert_eq!(make.return_type, PhpType::Static);
        assert_eq!(make.params[0].ty.to_string(), "array<string>");
        let status = &model.classes[1];
        assert_eq!(status.kind, ClassKind::Enum);
        assert_eq!(status.interfaces, ["BackedEnum"]);
        assert_eq!(status.property("value").unwrap().ty, PhpType::String);
        assert_eq!(
            status.constant("Active").unwrap().ty,
            PhpType::enum_case("App\\Models\\Status", "Active")
        );
        let helper = &model.functions[0];
        assert_eq!(helper.fqn, "App\\Models\\helper");
        assert_eq!(helper.return_type, PhpType::mixed_array());
        assert_eq!(
            model
                .constants
                .iter()
                .map(|c| c.fqn.as_str())
                .collect::<Vec<_>>(),
            ["App\\Models\\VERSION", "APP_ROOT"]
        );
    }
}
