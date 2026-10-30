//! Bounded XML mapping reader. No DTD/entity expansion, filesystem imports or
//! external schema fetching. Namespace-qualified tags and both quote styles
//! are accepted; malformed documents yield no partial graph.
use super::*;
#[derive(Clone)]
struct Element {
    name: String,
    attrs: BTreeMap<String, String>,
    range: TextRange,
    children: Vec<Element>,
}
fn decode(value: &str) -> Option<String> {
    let mut out = String::new();
    let mut cursor = 0;
    while let Some(at) = value[cursor..].find('&') {
        let at = cursor + at;
        out.push_str(&value[cursor..at]);
        let end = value[at..].find(';')? + at;
        let entity = &value[at + 1..end];
        let c = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = entity.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()?
                } else {
                    entity.strip_prefix('#')?.parse().ok()?
                };
                char::from_u32(code)?
            }
        };
        out.push(c);
        cursor = end + 1;
    }
    out.push_str(&value[cursor..]);
    Some(out)
}
fn qualified_name(name: &str) -> bool {
    let parts: Vec<_> = name.split(':').collect();
    parts.len() <= 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.chars().enumerate().all(|(i, c)| {
                    c == '_'
                        || c.is_alphabetic()
                        || i > 0 && (c.is_ascii_digit() || matches!(c, '.' | '-'))
                })
        })
}
fn elements(text: &str) -> Result<Vec<Element>, String> {
    let mut out = Vec::new();
    let mut stack: Vec<Element> = Vec::new();
    let mut cursor = 0;
    let mut count = 0;
    while let Some(at) = text[cursor..].find('<') {
        let at = cursor + at;
        if stack.is_empty() && !text[cursor..at].trim().is_empty() {
            return Err("Unexpected text outside XML root".into());
        }
        if text[at..].starts_with("<!--") {
            cursor = at + 4 + text[at + 4..].find("-->").ok_or("Unclosed XML comment")? + 3;
            continue;
        }
        if text[at..].starts_with("<?") {
            cursor = at
                + 2
                + text[at + 2..]
                    .find("?>")
                    .ok_or("Unclosed XML instruction")?
                + 2;
            continue;
        }
        if text[at..].starts_with("<!") {
            return Err("XML mapping declarations/entities are not evaluated".into());
        }
        let (mut quote, mut end) = (None, None);
        for (i, c) in text[at + 1..].char_indices() {
            if let Some(q) = quote {
                if c == q {
                    quote = None
                }
            } else if c == '\'' || c == '"' {
                quote = Some(c)
            } else if c == '>' {
                end = Some(at + 1 + i);
                break;
            }
        }
        let end = end.ok_or("Unclosed XML tag")?;
        cursor = end + 1;
        let mut raw = text[at + 1..end].trim();
        if let Some(close) = raw.strip_prefix('/') {
            let element = stack.pop().ok_or("Unexpected XML closing tag")?;
            if close.trim() != element.name {
                return Err("Mismatched XML closing tag".into());
            }
            if let Some(parent) = stack.last_mut() {
                parent.children.push(element)
            } else {
                out.push(element)
            }
            continue;
        }
        let closed = raw.ends_with('/');
        if closed {
            raw = raw[..raw.len() - 1].trim_end();
        }
        let name_end = raw.find(char::is_whitespace).unwrap_or(raw.len());
        let name = &raw[..name_end];
        if !qualified_name(name) {
            return Err("Missing XML tag name".into());
        }
        let mut rest = raw[name_end..].trim();
        let mut attrs = BTreeMap::new();
        while !rest.is_empty() {
            let key_end = rest
                .find(|c: char| c == '=' || c.is_whitespace())
                .ok_or("Missing XML attribute value")?;
            let key = &rest[..key_end];
            if !qualified_name(key) {
                return Err("Invalid XML attribute name".into());
            }
            rest = rest[key_end..]
                .trim_start()
                .strip_prefix('=')
                .ok_or("Missing XML attribute equals")?
                .trim_start();
            let q = rest
                .chars()
                .next()
                .filter(|c| *c == '\'' || *c == '"')
                .ok_or("Unquoted XML attribute")?;
            let value_end = rest[1..].find(q).ok_or("Unclosed XML attribute")? + 1;
            let value = decode(&rest[1..value_end]).ok_or("Unknown XML entity")?;
            if attrs.insert(key.into(), value).is_some() {
                return Err("Duplicate XML attribute".into());
            }
            rest = rest[value_end + 1..].trim_start();
        }
        count += 1;
        if count > 20000 || stack.len() >= 64 {
            return Err("XML mapping structural limit exceeded".into());
        }
        let element = Element {
            name: name.into(),
            attrs,
            range: TextRange::new((at as u32).into(), ((end + 1) as u32).into()),
            children: Vec::new(),
        };
        if closed {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(element)
            } else {
                out.push(element)
            }
        } else {
            stack.push(element)
        }
    }
    if !text[cursor..].trim().is_empty() && stack.is_empty() {
        return Err("Unexpected trailing XML text".into());
    }
    if !stack.is_empty() {
        return Err("Unclosed XML mapping element".into());
    }
    Ok(out)
}
fn local(element: &Element) -> &str {
    element.name.rsplit(':').next().unwrap_or(&element.name)
}
fn attr<'a>(element: &'a Element, key: &str) -> Option<&'a str> {
    element.attrs.get(key).map(String::as_str)
}
fn boolean(value: Option<&str>, default: bool) -> Option<bool> {
    match value {
        None => Some(default),
        Some("true" | "1") => Some(true),
        Some("false" | "0") => Some(false),
        _ => None,
    }
}
fn descendants<'a>(element: &'a Element, wanted: &str, out: &mut Vec<&'a Element>) {
    for child in &element.children {
        if local(child) == wanted {
            out.push(child)
        }
        descendants(child, wanted, out)
    }
}
fn namespaces(
    element: &Element,
    inherited: &BTreeMap<String, String>,
    expected: Option<&str>,
) -> Result<(), String> {
    let mut bound = inherited.clone();
    for (name, value) in &element.attrs {
        if name == "xmlns" {
            bound.insert(String::new(), value.clone());
        } else if let Some(prefix) = name.strip_prefix("xmlns:") {
            bound.insert(prefix.into(), value.clone());
        }
    }
    let prefix = element
        .name
        .split_once(':')
        .map(|(prefix, _)| prefix)
        .unwrap_or("");
    let actual = bound.get(prefix).map(String::as_str);
    if actual != expected {
        return Err("Foreign or unbound namespace in Doctrine XML mapping".into());
    }
    for child in &element.children {
        namespaces(child, &bound, expected)?
    }
    Ok(())
}
pub(super) fn parse(db: &PhpDb, path: &Path, text: &str) -> Result<Vec<EntityNode>, String> {
    let roots = elements(text)?;
    if roots.len() != 1 || local(&roots[0]) != "doctrine-mapping" {
        return Err("Not a Doctrine ORM XML mapping".into());
    }
    let root = &roots[0];
    let namespace = if let Some((prefix, _)) = root.name.split_once(':') {
        root.attrs.get(&format!("xmlns:{prefix}"))
    } else {
        root.attrs.get("xmlns")
    };
    if namespace.is_some_and(|n| n != "http://doctrine-project.org/schemas/orm/doctrine-mapping") {
        return Err("Unrecognized Doctrine XML namespace".into());
    }
    namespaces(root, &BTreeMap::new(), namespace.map(String::as_str))?;
    let mut out = Vec::new();
    for entity in &root.children {
        let kind = match local(entity) {
            "entity" => EntityKind::Entity,
            "mapped-superclass" => EntityKind::MappedSuperclass,
            _ => continue,
        };
        let class = attr(entity, "name")
            .or_else(|| attr(entity, "class"))
            .filter(|s| !s.is_empty())
            .ok_or("Missing XML entity class")?
            .trim_start_matches('\\')
            .to_string();
        let class = target_name("", &class).ok_or("Invalid XML entity class name")?;
        let model = db.class(&class);
        let mapping = Location {
            path: path.into(),
            range: entity.range,
        };
        let location = model
            .as_ref()
            .map(|c| c.location.clone())
            .unwrap_or_else(|| mapping.clone());
        let mut fields = Vec::new();
        let mut associations = Vec::new();
        for member in &entity.children {
            let name = local(member);
            if matches!(name, "field" | "id") {
                let Some(field) = attr(member, "name") else {
                    continue;
                };
                let physical = model
                    .as_ref()
                    .and_then(|c| c.properties.iter().find(|p| p.name == field))
                    .map(|p| p.location.clone());
                fields.push(Field {
                    name: field.into(),
                    column_type: attr(member, "type").unwrap_or("string").into(),
                    nullable: boolean(attr(member, "nullable"), false),
                    id: name == "id",
                    location: physical.unwrap_or_else(|| Location {
                        path: path.into(),
                        range: member.range,
                    }),
                });
            }
            let kind = match name {
                "many-to-one" => AssociationKind::ManyToOne,
                "one-to-many" => AssociationKind::OneToMany,
                "many-to-many" => AssociationKind::ManyToMany,
                "one-to-one" => AssociationKind::OneToOne,
                _ => continue,
            };
            let Some(field) = attr(member, "field") else {
                continue;
            };
            let mut joins = Vec::new();
            descendants(member, "join-column", &mut joins);
            let states: Vec<_> = joins
                .iter()
                .map(|j| boolean(attr(j, "nullable"), true))
                .collect();
            let nullable = if states.is_empty() {
                Some(true)
            } else if states.iter().all(|s| *s == Some(false)) {
                Some(false)
            } else if states.iter().all(|s| *s == Some(true)) {
                Some(true)
            } else {
                None
            };
            let physical = model
                .as_ref()
                .and_then(|c| c.properties.iter().find(|p| p.name == field))
                .map(|p| p.location.clone());
            associations.push(Association {
                name: field.into(),
                kind,
                target: attr(member, "target-entity").and_then(|t| target_name(&class, t)),
                mapped_by: attr(member, "mapped-by").map(str::to_string),
                inversed_by: attr(member, "inversed-by").map(str::to_string),
                nullable,
                location: physical.unwrap_or_else(|| Location {
                    path: path.into(),
                    range: member.range,
                }),
            });
        }
        out.push(EntityNode {
            id: id(&class),
            class: class.clone(),
            kind,
            table: attr(entity, "table").map(str::to_string),
            inheritance_strategy: attr(entity, "inheritance-type").map(str::to_string),
            location,
            mapping,
            fields,
            associations,
            parent: model.as_ref().and_then(|c| c.parent.clone()),
        });
    }
    Ok(out)
}
