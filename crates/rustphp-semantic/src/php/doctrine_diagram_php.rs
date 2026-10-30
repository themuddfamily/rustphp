use super::*;
use crate::php::{model::ClassInfo, names::NameContext};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpNodeKind as N, PhpSyntaxNode,
};
#[derive(Clone, Debug)]
struct Mapping {
    kind: String,
    args: BTreeMap<String, String>,
    dynamic: BTreeSet<String>,
}
fn split(raw: &str, separator: char) -> Vec<&str> {
    let (mut depth, mut quote, mut escape, mut start) = (0, None, false, 0);
    let mut out = Vec::new();
    for (i, c) in raw.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false
            } else if c == '\\' {
                escape = true
            } else if c == q {
                quote = None
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if c == separator && depth == 0 {
            out.push(raw[start..i].trim());
            start = i + c.len_utf8();
        }
    }
    out.push(raw[start..].trim());
    out
}
fn resolved_kind(names: &NameContext, written: &str) -> Option<String> {
    let fqn = names.resolve_class_name(written);
    let (ns, kind) = fqn.rsplit_once('\\')?;
    ns.eq_ignore_ascii_case("Doctrine\\ORM\\Mapping")
        .then(|| kind.to_string())
}
fn literal(db: &PhpDb, raw: &str, names: &NameContext, class: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("true") || raw.eq_ignore_ascii_case("false") {
        return Some(raw.to_ascii_lowercase());
    }
    let expr = rustphp_syntax::php::parse(&format!("<?php {raw};"));
    if !expr.ok() {
        return None;
    }
    let node = expr
        .syntax_node()
        .children()
        .find(|n| n.kind() == N::ExprStmt)?
        .children()
        .find_map(ast::Expr::cast)?;
    if node.syntax().kind() == N::Literal {
        return crate::php::types::decode_string(raw);
    }
    if let Some(fetch) = ast::ClassConstFetch::cast(node.syntax().clone()) {
        if fetch.class()?.kind() != N::Name {
            return None;
        }
        if fetch.name()?.name().eq_ignore_ascii_case("class") {
            let written = fetch.class()?.text().to_string();
            return Some(if written.eq_ignore_ascii_case("self") {
                class.into()
            } else {
                names.resolve_class_name(&written)
            });
        }
        let written = fetch.class()?.text().to_string();
        let owner = if written.eq_ignore_ascii_case("self") {
            class.into()
        } else {
            names.resolve_class_name(&written)
        };
        if let Some(member) = db.member(
            &crate::php::PhpType::named(owner),
            crate::php::MemberKind::Constant,
            &fetch.name()?.name(),
        ) {
            if let Some(value) = member.ty.literal_string() {
                return Some(value.to_string());
            }
        }
        if names
            .resolve_class_name(&written)
            .eq_ignore_ascii_case("Doctrine\\DBAL\\Types\\Types")
        {
            return Some(fetch.name()?.name().to_ascii_lowercase());
        }
    }
    if let Some(fetch) = ast::ConstFetch::cast(node.syntax().clone()) {
        let name = fetch.name()?.syntax().text().to_string();
        let candidates =
            names.resolve_function_or_constant(&name, crate::php::names::NameRole::Constant);
        if let Some(value) = db
            .first_constant(&candidates)
            .and_then(|c| c.ty.literal_string().map(str::to_string))
        {
            return Some(value);
        }
    }
    None
}
fn mapping_arguments(
    db: &PhpDb,
    kind: &str,
    args: Option<ast::ArgList>,
    names: &NameContext,
    class: &str,
) -> Mapping {
    let mut item = Mapping {
        kind: kind.into(),
        args: BTreeMap::new(),
        dynamic: BTreeSet::new(),
    };
    if let Some(args) = args {
        for (index, arg) in args.args().enumerate() {
            let key = arg
                .name()
                .map(|n| n.name())
                .or_else(|| {
                    db.member(
                        &crate::php::PhpType::named(format!("Doctrine\\ORM\\Mapping\\{kind}")),
                        crate::php::MemberKind::Method,
                        "__construct",
                    )
                    .and_then(|m| m.method)
                    .and_then(|m| m.params.get(index).map(|p| p.name.clone()))
                })
                .unwrap_or_else(|| index.to_string());
            if arg.is_spread() {
                item.dynamic.insert("*".into());
                continue;
            }
            if key == "nullable"
                && arg.value().is_none_or(|v| {
                    !matches!(
                        v.syntax().text().to_string().to_ascii_lowercase().as_str(),
                        "true" | "false"
                    )
                })
            {
                item.dynamic.insert(key.clone());
            }
            if let Some(value) = arg
                .value()
                .and_then(|v| literal(db, &v.syntax().text().to_string(), names, class))
            {
                item.args.insert(key, value);
            } else {
                item.dynamic.insert(key);
            }
        }
    }
    item
}
fn mappings(db: &PhpDb, root: &PhpSyntaxNode, node: &PhpSyntaxNode, class: &str) -> Vec<Mapping> {
    let names = NameContext::at(root, node.text_range().start());
    let mut out = Vec::new();
    for group in ast::children::<ast::AttributeGroup>(node) {
        for attr in group.attributes() {
            let Some(kind) = attr
                .name()
                .and_then(|n| resolved_kind(&names, &n.syntax().text().to_string()))
            else {
                continue;
            };
            let item = mapping_arguments(db, &kind, attr.args(), &names, class);
            let wrapper = out.len();
            out.push(item);
            if kind.eq_ignore_ascii_case("JoinColumns") {
                let array = attr
                    .args()
                    .and_then(|a| a.args().next())
                    .and_then(|a| a.value())
                    .and_then(|v| ast::ArrayExpr::cast(v.syntax().clone()));
                if let Some(array) = array {
                    for entry in array.items() {
                        let new = entry
                            .value()
                            .and_then(|v| ast::NewExpr::cast(v.syntax().clone()));
                        if entry.is_spread() || new.is_none() {
                            out[wrapper].dynamic.insert("*".into());
                            continue;
                        }
                        let new = new.unwrap();
                        if new
                            .class()
                            .and_then(|n| resolved_kind(&names, &n.text().to_string()))
                            .is_none_or(|k| !k.eq_ignore_ascii_case("JoinColumn"))
                        {
                            out[wrapper].dynamic.insert("*".into());
                            continue;
                        }
                        out.push(mapping_arguments(
                            db,
                            "JoinColumn",
                            new.args(),
                            &names,
                            class,
                        ));
                    }
                } else {
                    out[wrapper].dynamic.insert("*".into());
                }
            }
        }
    }
    if let Some(doc) = rustphp_syntax::php::query::doc_comment(node) {
        let text = doc.text();
        let mut at = 0;
        while let Some(found) = text[at..].find('@') {
            let start = at + found + 1;
            let end = text[start..]
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || matches!(*c, '_' | '\\'))
                .last()
                .map_or(start, |(i, c)| start + i + c.len_utf8());
            at = end.max(start);
            let Some(kind) = resolved_kind(&names, &text[start..end]) else {
                continue;
            };
            let mut item = Mapping {
                kind,
                args: BTreeMap::new(),
                dynamic: BTreeSet::new(),
            };
            let after = text[end..].trim_start();
            if after.starts_with('(') {
                let (mut depth, mut quote, mut escape, mut close) = (0, None, false, None);
                for (i, c) in after.char_indices() {
                    if let Some(q) = quote {
                        if escape {
                            escape = false
                        } else if c == '\\' {
                            escape = true
                        } else if c == q {
                            quote = None
                        }
                        continue;
                    }
                    match c {
                        '\'' | '"' => quote = Some(c),
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                close = Some(i);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(close) = close {
                    for (index, argument) in split(&after[1..close], ',').into_iter().enumerate() {
                        let parts = split(argument, '=');
                        let (key, value) = if parts.len() == 2 {
                            (parts[0].to_string(), parts[1])
                        } else {
                            (index.to_string(), argument)
                        };
                        if let Some(value) = literal(db, value, &names, class) {
                            item.args.insert(key, value);
                        } else {
                            item.dynamic.insert(key);
                        }
                    }
                }
            }
            out.push(item);
            if out.len() > 256 {
                break;
            }
        }
    }
    out
}
fn one<'a>(items: &'a [Mapping], name: &str) -> Option<&'a Mapping> {
    let mut found = items.iter().filter(|m| m.kind.eq_ignore_ascii_case(name));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}
fn nullable(column: Option<&Mapping>, default: bool) -> Option<bool> {
    match column {
        None => Some(default),
        Some(column) => {
            if column.dynamic.contains("nullable")
                || column.dynamic.contains("*")
                || column.args.keys().any(|k| k.parse::<usize>().is_ok())
            {
                return None;
            }
            match column.args.get("nullable").map(String::as_str) {
                Some("false") => Some(false),
                Some("true") => Some(true),
                None => Some(default),
                _ => None,
            }
        }
    }
}
fn association_kind(raw: &str) -> Option<AssociationKind> {
    Some(match raw.to_ascii_lowercase().as_str() {
        "manytoone" => AssociationKind::ManyToOne,
        "onetomany" => AssociationKind::OneToMany,
        "manytomany" => AssociationKind::ManyToMany,
        "onetoone" => AssociationKind::OneToOne,
        _ => return None,
    })
}
fn property_site(root: &PhpSyntaxNode, location: &Location) -> Option<PhpSyntaxNode> {
    rustphp_syntax::php::query::covering_node(root, location.range)
        .ancestors()
        .find(|n| matches!(n.kind().node(), Some(N::PropertyDecl | N::Param)))
}
fn class_node(root: &PhpSyntaxNode, class: &ClassInfo) -> Option<PhpSyntaxNode> {
    rustphp_syntax::php::query::covering_node(root, class.location.range)
        .ancestors()
        .find(|n| n.kind() == N::ClassDecl)
}
pub(super) fn parse(
    db: &PhpDb,
    path: &Path,
    text: &str,
    issues: &mut Vec<String>,
) -> Vec<EntityNode> {
    let parse = rustphp_syntax::php::parse(text);
    if !parse.ok() {
        issues.push(format!("Incomplete PHP mapping source: {}", path.display()));
        return vec![];
    }
    let root = parse.syntax_node();
    let model = crate::php::model::build(path, &root);
    let mut out = Vec::new();
    // Existing Doctrine field facts are reused only after the actual ORM class
    // marker is proven. Same-named application attributes cannot invent entities.
    let existing = crate::php::doctrine::parse_entities(path, text);
    for class in &model.classes {
        let Some(node) = class_node(&root, class) else {
            continue;
        };
        let class_mapping = mappings(db, &root, &node, &class.fqn);
        let entity = one(&class_mapping, "Entity");
        let superclass = one(&class_mapping, "MappedSuperclass");
        let kind = match (entity.is_some(), superclass.is_some()) {
            (true, false) => EntityKind::Entity,
            (false, true) => EntityKind::MappedSuperclass,
            _ => continue,
        };
        if db
            .class(&class.fqn)
            .is_some_and(|bound| bound.location != class.location)
        {
            issues.push(format!(
                "Shadowed Doctrine class declaration: {}",
                class.fqn
            ));
            continue;
        }
        let mapped = existing.iter().find(|e| e.class == class.fqn);
        let table = one(&class_mapping, "Table")
            .and_then(|m| m.args.get("name").or_else(|| m.args.get("0")))
            .cloned();
        let mut fields = Vec::new();
        let mut associations = Vec::new();
        for property in &class.properties {
            let Some(site) = property_site(&root, &property.location) else {
                continue;
            };
            let attrs = mappings(db, &root, &site, &class.fqn);
            if let Some(column) = one(&attrs, "Column") {
                let native = mapped.and_then(|m| m.fields.iter().find(|f| f.name == property.name));
                let column_type = column
                    .args
                    .get("type")
                    .or_else(|| column.args.get("1"))
                    .cloned()
                    .or_else(|| native.map(|f| f.column_type.clone()))
                    .unwrap_or_else(|| property.ty.base_type().to_string());
                fields.push(Field {
                    name: property.name.clone(),
                    column_type,
                    nullable: nullable(Some(column), false),
                    id: one(&attrs, "Id").is_some(),
                    location: property.location.clone(),
                });
            }
            for assoc in attrs.iter().filter(|m| association_kind(&m.kind).is_some()) {
                let kind = association_kind(&assoc.kind).unwrap();
                let target = assoc
                    .args
                    .get("targetEntity")
                    .or_else(|| assoc.args.get("0"))
                    .and_then(|target| target_name(&class.fqn, target))
                    .or_else(|| {
                        if assoc.dynamic.contains("targetEntity")
                            || assoc.dynamic.contains("0")
                            || assoc.dynamic.contains("*")
                            || !matches!(
                                kind,
                                AssociationKind::OneToOne | AssociationKind::ManyToOne
                            )
                        {
                            return None;
                        }
                        let names = property
                            .ty
                            .without_null()
                            .class_names()
                            .into_iter()
                            .map(str::to_string)
                            .collect::<Vec<_>>();
                        (names.len() == 1).then(|| names[0].clone())
                    });
                let joins: Vec<_> = attrs
                    .iter()
                    .filter(|m| m.kind.eq_ignore_ascii_case("JoinColumn"))
                    .collect();
                let unknown_composite = attrs.iter().any(|m| {
                    m.kind.eq_ignore_ascii_case("JoinColumns")
                        && (m.dynamic.contains("*") || joins.is_empty())
                });
                let nullability = if unknown_composite {
                    None
                } else if joins.len() > 1 {
                    let states: Vec<_> = joins.iter().map(|m| nullable(Some(m), true)).collect();
                    if states.iter().all(|s| *s == Some(false)) {
                        Some(false)
                    } else if states.iter().all(|s| *s == Some(true)) {
                        Some(true)
                    } else {
                        None
                    }
                } else {
                    nullable(joins.first().copied(), true)
                };
                associations.push(Association {
                    name: property.name.clone(),
                    kind,
                    target,
                    mapped_by: assoc.args.get("mappedBy").cloned(),
                    inversed_by: assoc.args.get("inversedBy").cloned(),
                    nullable: nullability,
                    location: property.location.clone(),
                });
            }
        }
        out.push(EntityNode {
            id: id(&class.fqn),
            class: class.fqn.clone(),
            kind,
            table,
            inheritance_strategy: one(&class_mapping, "InheritanceType")
                .and_then(|m| m.args.get("0").or_else(|| m.args.get("value")))
                .cloned(),
            location: class.location.clone(),
            mapping: Location {
                path: path.into(),
                range: node.text_range(),
            },
            fields,
            associations,
            parent: class.parent.clone(),
        });
    }
    out
}
