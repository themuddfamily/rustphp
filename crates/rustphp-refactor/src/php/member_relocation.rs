//! Context/access checks shared by member Pull Up and Push Down.
use super::*;
use rustphp_core::TextRange;
use rustphp_semantic::php::model::Visibility;
use rustphp_semantic::php::{names::NameContext, resolve_at, MemberKind, PhpType, Resolved};
use std::collections::BTreeMap;

/// TextRange is not ordered; endpoint keys give deterministic order and deduplication.
#[derive(Default)]
struct Changes(BTreeMap<(TextSize, TextSize), String>);
impl Changes {
    fn insert(&mut self, range: TextRange, replacement: String) {
        self.0.insert((range.start(), range.end()), replacement);
    }
    fn into_iter(self) -> impl Iterator<Item = (TextRange, String)> {
        self.0
            .into_iter()
            .map(|((start, end), replacement)| (TextRange::new(start, end), replacement))
    }
}

fn fq(name: &str) -> String {
    format!("\\{}", name.trim_start_matches('\\'))
}
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}
fn same(
    a: &rustphp_semantic::php::db::MemberRef,
    b: &rustphp_semantic::php::db::MemberRef,
) -> bool {
    a.kind == b.kind && a.location == b.location
}
fn visible(ws: &PhpWorkspace, visibility: Visibility, owner: &str, target: &str) -> bool {
    match visibility {
        Visibility::Public => true,
        Visibility::Private => owner.eq_ignore_ascii_case(target),
        Visibility::Protected => {
            owner.eq_ignore_ascii_case(target)
                || ws.db.is_subclass(target, owner)
                || ws.db.is_subclass(owner, target)
        }
    }
}
fn selected(names: &[String], name: &str, kind: MemberKind) -> bool {
    names.iter().any(|n| {
        if kind == MemberKind::Method {
            n.trim_start_matches('$').eq_ignore_ascii_case(name)
        } else {
            n.trim_start_matches('$') == name
        }
    })
}
fn selector(node: &PhpSyntaxNode) -> Option<rustphp_syntax::php::PhpSyntaxToken> {
    if let Some(identifier) = node
        .children()
        .find(|node| kind(node) == Some(N::Identifier))
    {
        return sig_tokens(&identifier).next();
    }
    let separator = node
        .children_with_tokens()
        .filter_map(|item| item.into_token())
        .find(|token| tkind(token) == T::DoubleColon)?;
    sig_tokens(node).find(|token| token.text_range().start() >= separator.text_range().end())
}

/// Lexical source and destination class contexts for one member transfer.
pub(super) struct RelocationClasses<'a> {
    pub source: &'a str,
    pub target: &'a str,
}

pub(super) fn relocate(
    ws: &PhpWorkspace,
    path: &Path,
    text: &str,
    member: &PhpSyntaxNode,
    classes: RelocationClasses<'_>,
    names: &[String],
    body: bool,
) -> Result<String, String> {
    let RelocationClasses { source, target } = classes;
    let source_info = ws.db.class(source).ok_or("Source class disappeared")?;
    let target_info = ws.db.class(target).ok_or("Target class disappeared")?;
    let root = ws
        .db
        .parse(path)
        .ok_or("Cannot parse source context")?
        .syntax_node();
    let source_names = NameContext::at(&root, member.text_range().start());
    let target_root = ws
        .db
        .parse(&target_info.location.path)
        .ok_or("Cannot parse target context")?
        .syntax_node();
    let target_names = NameContext::at(&target_root, target_info.location.range.start());
    let (range, _) = member_text(text, member);
    if member
        .children()
        .filter(|node| matches!(kind(node), Some(N::PropertyItem | N::ConstItem)))
        .count()
        > 1
    {
        return Err("Split grouped property/constant declarations before relocating them".into());
    }
    let mut changes = Changes::default();
    let same_namespace = source_names.namespace == target_names.namespace
        && source_names.classes == target_names.classes
        && source_names.functions == target_names.functions
        && source_names.constants == target_names.constants;
    for token in member
        .descendants_with_tokens()
        .filter_map(|item| item.into_token())
        .filter(|token| tkind(token) == T::DocComment)
    {
        if token
            .text()
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
            .any(|word| matches!(word, "self" | "parent"))
        {
            return Err("Contextual self/parent PHPDoc types require explicit normalization before relocation".into());
        }
    }
    for token in sig_tokens(member) {
        let replacement = match token.text() {
            "__CLASS__" => Some(quote(source)),
            "__METHOD__" => Some(quote(&format!("{source}::{}", member_name(member)))),
            "__FUNCTION__" => Some(quote(&member_name(member))),
            "__NAMESPACE__" => Some(quote(&source_names.namespace)),
            "__FILE__" => Some(quote(&path.to_string_lossy())),
            "__DIR__" => Some(quote(
                &path.parent().unwrap_or(Path::new("")).to_string_lossy(),
            )),
            "__LINE__" => Some(
                (text[..usize::from(token.text_range().start())]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1)
                .to_string(),
            ),
            "__TRAIT__" => Some(quote(
                if source_info.kind == rustphp_semantic::php::model::ClassKind::Trait {
                    source
                } else {
                    ""
                },
            )),
            _ => None,
        };
        if let Some(replacement) = replacement {
            changes.insert(token.text_range(), replacement);
        }
        if body
            && [
                "eval",
                "get_called_class",
                "get_parent_class",
                "get_class",
                "forward_static_call",
                "forward_static_call_array",
                "call_user_func",
                "call_user_func_array",
            ]
            .iter()
            .any(|name| token.text().eq_ignore_ascii_case(name))
        {
            return Err(
                "Lexical/called-class introspection requires the original declaring scope".into(),
            );
        }
    }
    // PHPDoc has its own name grammar. Do not silently rebind an annotation.
    if text[range].contains("/**")
        && text[range].contains('@')
        && text[range]
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
            .any(|word| matches!(word, "self" | "parent"))
    {
        return Err(
            "Contextual self/parent PHPDoc types require explicit normalization before relocation"
                .into(),
        );
    }
    if !same_namespace && text[range].contains("/**") && text[range].contains('@') {
        return Err(
            "PHPDoc type names need explicit relocation across different import contexts".into(),
        );
    }
    for node in member.descendants() {
        if matches!(
            kind(&node),
            Some(N::ClassDecl | N::AnonymousClass | N::FunctionDecl)
        ) {
            return Err("Nested declarations need their original scope".into());
        }
        let in_body = node
            .ancestors()
            .take_while(|ancestor| *ancestor != *member)
            .any(|ancestor| kind(&ancestor) == Some(N::Block));
        if !body && in_body {
            continue;
        }
        if kind(&node) == Some(N::Name) {
            let raw: String = sig_tokens(&node)
                .map(|token| token.text().to_string())
                .collect();
            let lower = raw.to_ascii_lowercase();
            let parent = node.parent();
            if lower == "static" {
                continue;
            } // retain late static binding
            if lower == "self" || lower == "parent" {
                let access = parent.as_ref().filter(|node| {
                    matches!(
                        kind(node),
                        Some(N::StaticCall | N::StaticPropertyFetch | N::ClassConstFetch)
                    )
                });
                if let Some(access) = access {
                    let token =
                        selector(access).ok_or("Dynamic lexical member access is unsupported")?;
                    if token.text().eq_ignore_ascii_case("class") {
                        changes.insert(
                            trimmed_range(&node),
                            fq(if lower == "self" {
                                source
                            } else {
                                source_info
                                    .parent
                                    .as_deref()
                                    .ok_or("parent has no declaring parent")?
                            }),
                        );
                    } else if lower == "parent" && source_info.parent != target_info.parent {
                        let old = resolve_at(ws.db, path, token.text_range().start());
                        let new = target_info.parent.as_deref().and_then(|parent| match &old {
                            Some(Resolved::Member(old)) => {
                                ws.db.member(&PhpType::named(parent), old.kind, &old.name)
                            }
                            _ => None,
                        });
                        if !matches!((&old, &new), (Some(Resolved::Member(old)), Some(new)) if same(old,new))
                        {
                            return Err("parent:: dispatch would select a different declaration after relocation".into());
                        }
                    }
                } else {
                    changes.insert(
                        trimmed_range(&node),
                        fq(if lower == "self" {
                            source
                        } else {
                            source_info
                                .parent
                                .as_deref()
                                .ok_or("parent has no declaring parent")?
                        }),
                    );
                }
                continue;
            }
            if matches!(
                lower.as_str(),
                "int"
                    | "float"
                    | "string"
                    | "bool"
                    | "true"
                    | "false"
                    | "null"
                    | "mixed"
                    | "never"
                    | "void"
                    | "array"
                    | "object"
                    | "iterable"
                    | "callable"
            ) {
                continue;
            }
            match resolve_at(ws.db, path, trimmed_range(&node).start()) {
                Some(Resolved::Class { fqn, .. }) => {
                    changes.insert(trimmed_range(&node), fq(&fqn));
                }
                Some(Resolved::Function { fqn, function }) => {
                    if function.is_none()
                        && !source_names.namespace.is_empty()
                        && !same_namespace
                        && !raw.starts_with('\\')
                        && !raw.contains('\\')
                        && !source_names.functions.contains_key(&lower)
                    {
                        return Err(format!(
                            "Unresolved function {raw} has ambiguous namespace/global fallback"
                        ));
                    }
                    if function.is_some() || !same_namespace {
                        changes.insert(trimmed_range(&node), fq(&fqn));
                    }
                }
                Some(Resolved::Constant { fqn, constant }) => {
                    if constant.is_none()
                        && !source_names.namespace.is_empty()
                        && !same_namespace
                        && !raw.starts_with('\\')
                        && !raw.contains('\\')
                        && !source_names.constants.contains_key(&raw)
                    {
                        return Err(format!(
                            "Unresolved constant {raw} has ambiguous namespace/global fallback"
                        ));
                    }
                    if constant.is_some() || !same_namespace {
                        changes.insert(trimmed_range(&node), fq(&fqn));
                    }
                }
                _ => {}
            }
        }
        if body && kind(&node) == Some(N::NewExpr) {
            if let Some(owner) = node.first_child() {
                if let Some(Resolved::Class { fqn, .. }) =
                    resolve_at(ws.db, path, trimmed_range(&owner).start())
                {
                    if let Some(constructor) =
                        ws.db
                            .member(&PhpType::named(&fqn), MemberKind::Method, "__construct")
                    {
                        if !visible(ws, constructor.visibility, &constructor.class.fqn, target) {
                            return Err(format!(
                                "Constructor {fqn}::__construct is inaccessible after relocation"
                            ));
                        }
                    }
                } else {
                    return Err(
                        "Dynamic constructor visibility cannot be proven after relocation".into(),
                    );
                }
            }
        }
        if body
            && matches!(
                kind(&node),
                Some(
                    N::MethodCall
                        | N::NullsafeMethodCall
                        | N::PropertyFetch
                        | N::NullsafePropertyFetch
                        | N::StaticCall
                        | N::StaticPropertyFetch
                        | N::ClassConstFetch
                )
            )
        {
            let token = selector(&node).ok_or("Dynamic member dependency cannot be proven safe")?;
            if token.text().eq_ignore_ascii_case("class") {
                continue;
            }
            let Some(Resolved::Member(dependency)) =
                resolve_at(ws.db, path, token.text_range().start())
            else {
                return Err(format!("Cannot resolve member dependency {}", token.text()));
            };
            let co_moved = dependency.class.fqn.eq_ignore_ascii_case(source)
                && selected(names, &dependency.name, dependency.kind);
            if !co_moved && !visible(ws, dependency.visibility, &dependency.class.fqn, target) {
                return Err(format!(
                    "Moved member depends on inaccessible {}::{}",
                    dependency.class.fqn, dependency.name
                ));
            }
            // Child-only members cannot become dependencies of a new parent method.
            let receiver_this = node
                .first_child()
                .is_some_and(|receiver| receiver.text().to_string().trim() == "$this");
            let lexical = node.first_child().is_some_and(|owner| {
                matches!(
                    owner
                        .text()
                        .to_string()
                        .trim()
                        .to_ascii_lowercase()
                        .as_str(),
                    "self" | "static"
                )
            });
            if (receiver_this || lexical) && !co_moved {
                let available =
                    ws.db
                        .member(&PhpType::named(target), dependency.kind, &dependency.name);
                if !available
                    .as_ref()
                    .is_some_and(|found| same(found, &dependency))
                {
                    return Err(format!(
                        "Dependency {}::{} is unavailable in {target}; explicitly select it too",
                        dependency.class.fqn, dependency.name
                    ));
                }
            }
        }
    }
    let edits: Vec<_> = changes
        .into_iter()
        .map(|(r, t)| {
            (
                TextRange::new(r.start() - range.start(), r.end() - range.start()),
                t,
            )
        })
        .collect();
    let relocated = super::super::apply_edits(&text[range], &edits);
    Ok(relocated)
}

pub(super) fn retained_callers(
    ws: &PhpWorkspace,
    path: &Path,
    member: &PhpSyntaxNode,
    source: &str,
) -> Result<(), String> {
    let name = member_name(member);
    let member_kind = match kind(member) {
        Some(N::MethodDecl) => MemberKind::Method,
        Some(N::PropertyDecl) => MemberKind::Property,
        _ => MemberKind::Constant,
    };
    for file in ws.files {
        let Some(parse) = ws.db.parse(file) else {
            continue;
        };
        for node in parse.syntax_node().descendants().filter(|node| {
            matches!(
                kind(node),
                Some(
                    N::MethodCall
                        | N::NullsafeMethodCall
                        | N::PropertyFetch
                        | N::NullsafePropertyFetch
                        | N::StaticCall
                        | N::StaticPropertyFetch
                        | N::ClassConstFetch
                )
            )
        }) {
            if file == path && member.text_range().contains_range(node.text_range()) {
                continue;
            }
            let Some(token) = selector(&node) else {
                continue;
            };
            let Some(Resolved::Member(found)) = resolve_at(ws.db, file, token.text_range().start())
            else {
                continue;
            };
            if found.kind != member_kind
                || found.name != name
                || !found.class.fqn.eq_ignore_ascii_case(source)
            {
                continue;
            }
            let root_class = super::super::syntax::enclosing_class(&node);
            let in_source = root_class
                .as_ref()
                .and_then(|class| {
                    decl_name(class).map(|name| {
                        let context =
                            NameContext::at(&parse.syntax_node(), class.text_range().start());
                        let owner = if context.namespace.is_empty() {
                            name.text().to_string()
                        } else {
                            format!("{}\\{}", context.namespace, name.text())
                        };
                        owner.eq_ignore_ascii_case(source)
                    })
                })
                .unwrap_or(false);
            let receiver = node.first_child();
            let ty = receiver.as_ref().and_then(|receiver| {
                rustphp_semantic::php::type_at(ws.db, file, trimmed_range(receiver).start())
            });
            let concrete_base = ty.is_some_and(|ty| {
                ty.class_names()
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(source))
            });
            if in_source || concrete_base {
                return Err(format!(
                    "Retained caller of {source}::{name} would lose the pushed member"
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn dedent_relocated(text: &str, range: TextRange, relocated: &str) -> String {
    let indent = indent_at(text, usize::from(range.start()));
    relocated
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                line
            } else {
                line.strip_prefix(&indent).unwrap_or(line)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
pub(super) fn signature(relocated: &str, make_abstract: bool) -> Result<String, String> {
    let text = format!("<?php class Relocation {{\n{relocated}\n}}");
    let parse = rustphp_syntax::php::parse(&text);
    let member = parse
        .syntax_node()
        .descendants()
        .find(|node| kind(node) == Some(N::MethodDecl))
        .ok_or("Cannot derive relocated method signature")?;
    Ok(signature_text(
        &text,
        &member,
        member_text(&text, &member).0,
        make_abstract,
    ))
}
pub(super) fn check_target_collision(
    ws: &PhpWorkspace,
    target: &str,
    member: &PhpSyntaxNode,
) -> Result<(), String> {
    let info = ws.db.class(target).ok_or("Cannot resolve target")?;
    let name = member_name(member);
    let exists = match kind(member) {
        Some(N::MethodDecl) => info
            .methods
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(&name)),
        Some(N::PropertyDecl) => info.properties.iter().any(|p| p.name == name),
        _ => info.constants.iter().any(|c| c.name == name),
    };
    if exists {
        Err(format!(
            "{target} already declares {name}; merge that member explicitly"
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "member_relocation_tests.rs"]
mod tests;
