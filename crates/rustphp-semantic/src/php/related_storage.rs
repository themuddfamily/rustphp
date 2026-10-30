//! Physical storage relationships. Migration effects are matched by proven
//! table+connection identity, never migration/class naming conventions.
static SCHEMA_ASSIGNMENT: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"\bschema\s*=").expect("static schema regex"));

use super::*;
use crate::php::{eloquent_diagram, laravel::eloquent::Schema};
#[derive(Clone)]
struct TableSite {
    table: String,
    connection: Option<String>,
    location: Location,
}
fn class_node(root: &PhpSyntaxNode, range: TextRange) -> Option<PhpSyntaxNode> {
    root.covering_element(range)
        .ancestors()
        .find(|n| matches!(n.kind().node(), Some(N::ClassDecl | N::AnonymousClass)))
}
fn in_up(node: &PhpSyntaxNode) -> bool {
    node.ancestors()
        .find_map(ast::FunctionLike::cast)
        .is_none_or(|f| {
            f.name()
                .is_some_and(|n| n.name().eq_ignore_ascii_case("up"))
        })
}
fn schema_class(root: &PhpSyntaxNode, call: &ast::StaticCall) -> Option<PhpSyntaxNode> {
    let class = call.class().filter(|c| c.kind().node() == Some(N::Name))?;
    (NameContext::at(root, class.text_range().start())
        .resolve_class_name(&crate::php::names::compact_text(&class))
        .eq_ignore_ascii_case("Illuminate\\Support\\Facades\\Schema"))
    .then_some(class)
}
fn laravel_tables(path: &Path, text: &str, root: &PhpSyntaxNode) -> Vec<TableSite> {
    let mut canonical = text.to_string();
    let mut edits = Vec::new();
    for call in root.descendants().filter_map(ast::StaticCall::cast) {
        if let Some(class) = schema_class(root, &call) {
            edits.push(class.text_range())
        }
    }
    edits.sort_by_key(|r| r.start());
    edits.dedup();
    for range in edits.into_iter().rev() {
        canonical.replace_range(
            usize::from(range.start())..usize::from(range.end()),
            "Schema",
        )
    }
    let Some(connection) = eloquent_diagram::migration_connection(&canonical) else {
        return vec![];
    };
    let mut sites = Vec::new();
    for node in root.descendants() {
        if !in_up(&node) {
            continue;
        }
        let (class, list, method) = if let Some(call) = ast::StaticCall::cast(node.clone()) {
            let Some(class) = schema_class(root, &call) else {
                continue;
            };
            (
                class,
                call.args(),
                call.name().map(|n| n.name()).unwrap_or_default(),
            )
        } else if let Some(call) = ast::MethodCall::cast(node.clone()) {
            let Some(object) = call.object() else {
                continue;
            };
            let Some(base) = ast::StaticCall::cast(object.syntax().clone()) else {
                continue;
            };
            if !base.name().is_some_and(|n| n.name() == "connection") {
                continue;
            }
            let Some(class) = schema_class(root, &base) else {
                continue;
            };
            (
                class,
                call.args(),
                call.name().map(|n| n.name()).unwrap_or_default(),
            )
        } else {
            continue;
        };
        if !matches!(method.as_str(), "create" | "table") {
            continue;
        }
        let Some(values) = args(list, &["table", "callback"]) else {
            continue;
        };
        let Some(arg) = values.first().and_then(Option::as_ref) else {
            continue;
        };
        let Some(table) = literal(arg.syntax()) else {
            continue;
        };
        // Reuse the schema engine on one native-proven call. Only its copied tail
        // contributes column bytes; the physical table argument remains original.
        let end = usize::from(node.text_range().end());
        let tail = &text[usize::from(class.text_range().end())..end];
        let projected = format!("<?php Schema{tail};");
        let mut schema = Schema::default();
        schema.apply_migration(path, &projected);
        if !schema.tables.contains_key(&table) {
            continue;
        }
        sites.push(TableSite {
            table,
            connection: connection.clone(),
            location: Location {
                path: path.into(),
                range: arg.syntax().text_range(),
            },
        });
    }
    sites
}
// Tiny bounded DDL identifier lexer. It recognizes table-changing statements,
// not arbitrary occurrences of a table word inside SQL/comments/data strings.
pub(super) fn ddl_table(sql: &str) -> Option<String> {
    if sql.len() > 256 * 1024 {
        return None;
    }
    let mut words = Vec::new();
    let mut at = 0;
    let b = sql.as_bytes();
    while at < b.len() && words.len() < 12 {
        if b[at].is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if sql[at..].starts_with("--") {
            at += sql[at..].find('\n').unwrap_or(b.len() - at);
            continue;
        }
        if sql[at..].starts_with("/*") {
            at += 2 + sql[at + 2..].find("*/")? + 2;
            continue;
        }
        let c = b[at];
        if matches!(c, b'`' | b'"' | b'[') {
            let end = if c == b'[' { b']' } else { c };
            at += 1;
            let start = at;
            while at < b.len() && b[at] != end {
                at += 1
            }
            if at == b.len() {
                return None;
            }
            words.push(sql[start..at].to_string());
            at += 1;
        } else if c == b'.' {
            words.push(".".into());
            at += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = at;
            while at < b.len() && (b[at].is_ascii_alphanumeric() || b[at] == b'_' || b[at] == b'$')
            {
                at += 1
            }
            words.push(sql[start..at].into());
        } else {
            break;
        }
    }
    let mut i = 0;
    let first = words.first()?.to_ascii_lowercase();
    i += 1;
    if first == "create"
        && words
            .get(i)
            .is_some_and(|s| s.eq_ignore_ascii_case("temporary"))
    {
        i += 1
    }
    if !matches!(first.as_str(), "create" | "alter" | "drop")
        || !words.get(i)?.eq_ignore_ascii_case("table")
    {
        return None;
    }
    i += 1;
    if words.get(i).is_some_and(|s| s.eq_ignore_ascii_case("if")) {
        i += 1;
        if words.get(i).is_some_and(|s| s.eq_ignore_ascii_case("not")) {
            i += 1
        }
        if !words.get(i)?.eq_ignore_ascii_case("exists") {
            return None;
        }
        i += 1
    }
    let mut table = words.get(i)?.clone();
    i += 1;
    if words.get(i).is_some_and(|s| s == ".") {
        table.push('.');
        table.push_str(words.get(i + 1)?);
    }
    (!table.is_empty()).then_some(table)
}
fn doctrine_tables(p: &Project<'_>, path: &Path, root: &PhpSyntaxNode) -> Vec<TableSite> {
    let mut out = Vec::new();
    for call in root.descendants().filter_map(ast::MethodCall::cast) {
        if !in_up(call.syntax()) || !call.name().is_some_and(|n| n.name() == "addSql") {
            continue;
        }
        let Some(object) = call.object() else {
            continue;
        };
        if !receiver(
            p,
            path,
            root,
            object.syntax(),
            &["Doctrine\\Migrations\\AbstractMigration"],
        ) {
            continue;
        }
        let Some(values) = args(call.args(), &["sql", "params", "types"]) else {
            continue;
        };
        let Some(arg) = values.first().and_then(Option::as_ref) else {
            continue;
        };
        let Some(sql) = literal(arg.syntax()) else {
            continue;
        };
        let Some(table) = ddl_table(&sql) else {
            continue;
        };
        out.push(TableSite {
            table,
            connection: None,
            location: Location {
                path: path.into(),
                range: arg.syntax().text_range(),
            },
        });
    }
    out
}
fn mapping_name(full: &str) -> Option<&str> {
    let prefix = "Doctrine\\ORM\\Mapping\\";
    full.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        .then(|| &full[prefix.len()..])
}
fn confusable(name: &str) -> bool {
    [
        "Entity",
        "Table",
        "Column",
        "Id",
        "ManyToOne",
        "OneToMany",
        "OneToOne",
        "ManyToMany",
    ]
    .iter()
    .any(|known| known.eq_ignore_ascii_case(name.rsplit('\\').next().unwrap_or(name)))
}
fn canonical_entity(root: &PhpSyntaxNode, class: &PhpSyntaxNode) -> bool {
    for attr in class
        .children()
        .filter(|n| n.kind().node() == Some(N::AttributeGroup))
        .flat_map(|n| n.children())
    {
        if attr.kind().node() != Some(N::Attribute) {
            continue;
        }
        if let Some(name) = attr.children().find(|n| n.kind().node() == Some(N::Name)) {
            if NameContext::at(root, name.text_range().start())
                .resolve_class_name(&name.text().to_string())
                == "Doctrine\\ORM\\Mapping\\Entity"
            {
                return true;
            }
        }
    }
    if let Some(doc) = rustphp_syntax::php::query::doc_comment(class) {
        let regex = regex::Regex::new(r"@([A-Za-z_\\][A-Za-z0-9_\\]*)").unwrap();
        let names = NameContext::at(root, class.text_range().start());
        if regex.captures_iter(doc.text()).any(|c| {
            names
                .resolve_class_name(&c[1])
                .eq_ignore_ascii_case("Doctrine\\ORM\\Mapping\\Entity")
        }) {
            return true;
        }
    }
    false
}
/// Adapt resolved attribute aliases to the existing native Doctrine parser.
/// Property name ranges are mapped only through unchanged copied segments.
fn entities(path: &Path, text: &str, root: &PhpSyntaxNode) -> Vec<doctrine::Entity> {
    let mut replacements = Vec::new();
    for attr in root
        .descendants()
        .filter(|n| n.kind().node() == Some(N::Attribute))
    {
        if let Some(name) = attr.children().find(|n| n.kind().node() == Some(N::Name)) {
            let full = NameContext::at(root, name.text_range().start())
                .resolve_class_name(&name.text().to_string());
            if let Some(short) = mapping_name(&full) {
                replacements.push((name.text_range(), short.to_string()));
            } else if confusable(&name.text().to_string()) {
                replacements.push((name.text_range(), "__RustPhpUnrelatedAttribute".into()));
            }
        }
    }
    let tags = regex::Regex::new(r"@([A-Za-z_\\][A-Za-z0-9_\\]*)").unwrap();
    for token in root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind().token() == Some(rustphp_syntax::php::PhpTokenKind::DocComment))
    {
        let context = NameContext::at(root, token.text_range().start());
        for matched in tags.captures_iter(token.text()) {
            let Some(name) = matched.get(1) else { continue };
            let resolved = context.resolve_class_name(name.as_str());
            if let Some(short) = mapping_name(&resolved) {
                replacements.push((
                    TextRange::new(
                        token.text_range().start() + TextSize::new(name.start() as u32),
                        token.text_range().start() + TextSize::new(name.end() as u32),
                    ),
                    short.into(),
                ));
            } else if confusable(name.as_str()) {
                replacements.push((
                    TextRange::new(
                        token.text_range().start() + TextSize::new(name.start() as u32),
                        token.text_range().start() + TextSize::new(name.end() as u32),
                    ),
                    "__RustPhpUnrelatedAnnotation".into(),
                ));
            }
        }
    }
    replacements.sort_by_key(|(r, _)| r.start());
    let mut normalized = String::new();
    let mut copied = Vec::new();
    let mut cursor = 0;
    for (range, replacement) in replacements {
        let start = usize::from(range.start());
        let end = usize::from(range.end());
        let out = normalized.len();
        normalized.push_str(&text[cursor..start]);
        copied.push((out..normalized.len(), cursor));
        normalized.push_str(&replacement);
        cursor = end;
    }
    let out = normalized.len();
    normalized.push_str(&text[cursor..]);
    copied.push((out..normalized.len(), cursor));
    let physical: BTreeSet<String> = root
        .descendants()
        .filter(|n| n.kind().node() == Some(N::ClassDecl) && canonical_entity(root, n))
        .filter_map(|node| {
            ast::ClassLike::cast(node)
                .and_then(|c| c.name())
                .map(|name| {
                    let context = NameContext::at(root, name.syntax().text_range().start());
                    if context.namespace.is_empty() {
                        name.name()
                    } else {
                        format!("{}\\{}", context.namespace, name.name())
                    }
                })
        })
        .collect();
    let map = |range: TextRange| {
        copied
            .iter()
            .find(|(part, _)| {
                part.start <= usize::from(range.start()) && usize::from(range.end()) <= part.end
            })
            .map(|(part, original)| {
                TextRange::new(
                    TextSize::new((original + usize::from(range.start()) - part.start) as u32),
                    TextSize::new((original + usize::from(range.end()) - part.start) as u32),
                )
            })
    };
    let mut entities = doctrine::parse_entities(path, &normalized);
    entities.retain(|e| physical.contains(&e.class));
    for e in &mut entities {
        // Native Entity metadata keeps table names. Explicit schema qualifiers
        // must remain part of identity instead of matching another database's
        // unqualified table. Dynamic qualifiers provide no relation proof.
        for class in root.descendants().filter_map(ast::ClassLike::cast) {
            let Some(name) = class.name() else { continue };
            let context = NameContext::at(root, name.syntax().text_range().start());
            let fqn = if context.namespace.is_empty() {
                name.name()
            } else {
                format!("{}\\{}", context.namespace, name.name())
            };
            if fqn != e.class {
                continue;
            }
            let mut attribute_table = false;
            for attr in class
                .syntax()
                .children()
                .filter(|n| n.kind().node() == Some(N::AttributeGroup))
                .flat_map(|group| group.children().collect::<Vec<_>>())
            {
                let Some(attr_name) = attr.children().find(|n| n.kind().node() == Some(N::Name))
                else {
                    continue;
                };
                if !context
                    .resolve_class_name(&crate::php::names::compact_text(&attr_name))
                    .eq_ignore_ascii_case("Doctrine\\ORM\\Mapping\\Table")
                {
                    continue;
                }
                attribute_table = true;
                let values = args(
                    attr.children().find_map(ast::ArgList::cast),
                    &["name", "schema", "indexes", "uniqueConstraints", "options"],
                );
                let Some(values) = values else {
                    e.table = None;
                    continue;
                };
                e.table = values
                    .first()
                    .and_then(Option::as_ref)
                    .and_then(|arg| literal(arg.syntax()));
                if let Some(schema) = values.get(1).and_then(Option::as_ref) {
                    if schema
                        .syntax()
                        .text()
                        .to_string()
                        .trim()
                        .eq_ignore_ascii_case("null")
                    {
                        continue;
                    }
                    e.table = literal(schema.syntax())
                        .filter(|name| !name.is_empty())
                        .and_then(|schema| {
                            e.table.as_ref().map(|table| format!("{schema}.{table}"))
                        });
                }
            }
            if !attribute_table
                && rustphp_syntax::php::query::doc_comment(class.syntax())
                    .is_some_and(|doc| SCHEMA_ASSIGNMENT.is_match(doc.text()))
            {
                e.table = None;
            }
        }
        e.associations.retain_mut(|a| {
            if let Some(range) = map(a.range) {
                a.range = range;
                true
            } else {
                false
            }
        })
    }
    entities
}
fn xml_entities(path: &Path, text: &str) -> Vec<doctrine::Entity> {
    let mut clean = text.to_string();
    let mut offset = 0;
    while let Some(start) = clean[offset..].find("<!--").map(|i| i + offset) {
        let Some(end) = clean[start + 4..].find("-->").map(|i| i + start + 7) else {
            return Vec::new();
        };
        clean.replace_range(start..end, &" ".repeat(end - start));
        offset = end;
    }
    let mut head = clean.trim_start();
    if head.starts_with("<?xml") {
        let Some(end) = head.find("?>") else {
            return Vec::new();
        };
        head = head[end + 2..].trim_start();
    }
    if !head.starts_with("<doctrine-mapping") || clean.contains("<!") {
        return Vec::new();
    }
    // Existing native mapping parser retains the exact name/property ranges;
    // blanking comments above preserves every original UTF-8 byte offset.
    let mut entities = doctrine::parse_xml_mapping(path, &clean);
    if regex::Regex::new(r"\bschema\s*=").unwrap().is_match(&clean) {
        for entity in &mut entities {
            entity.table = None;
        }
    }
    for entity in &mut entities {
        entity.class = entity.class.trim_start_matches('\\').into();
    }
    entities
}
pub(super) fn append(p: &Project<'_>, graph: &mut Graph) {
    let mut laravel = Vec::new();
    let mut doctrine = Vec::new();
    for path in p.php_files {
        if p.cancellation.is_some_and(|c| c.is_cancelled()) {
            return;
        }
        let Some(text) = p.db.text(path) else {
            continue;
        };
        let Some(parsed) = p.db.parse(path) else {
            continue;
        };
        let root = parsed.syntax_node();
        if path.starts_with(p.root.join("database/migrations")) && p.laravel {
            laravel.extend(laravel_tables(path, &text, &root))
        }
        if path.starts_with(p.root.join("migrations")) && p.symfony {
            doctrine.extend(doctrine_tables(p, path, &root))
        }
    }
    for path in p.php_files {
        if p.cancellation.is_some_and(|c| c.is_cancelled()) {
            return;
        }
        let Some(model) = p.db.file_model(path) else {
            continue;
        };
        let Some(parsed) = p.db.parse(path) else {
            continue;
        };
        let root = parsed.syntax_node();
        let mut mapped = if p.symfony {
            p.db.text(path)
                .map(|text| entities(path, &text, &root))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if p.symfony {
            for (mapping_path, text) in p.doctrine_xml {
                mapped.extend(xml_entities(mapping_path, text));
            }
        }
        for class in &model.classes {
            let declarations = p.db.class_declaration_files(&class.fqn);
            if declarations.len() != 1 || declarations[0] != class.location.path {
                continue;
            }
            let Some(node) = class_node(&root, class.location.range) else {
                continue;
            };
            if p.laravel {
                if let Some(storage) = eloquent_diagram::model_storage(p.db, class) {
                    if storage.connection_known {
                        if let Some(table) = storage.table {
                            for site in laravel
                                .iter()
                                .filter(|s| s.table == table && s.connection == storage.connection)
                            {
                                graph.add(Edge {
                                    left: class.location.clone(),
                                    scope: node.text_range(),
                                    right: site.location.clone(),
                                    evidence: class.location.clone(),
                                    left_kind: Kind::Model,
                                    right_kind: Kind::Migration,
                                });
                            }
                        }
                    }
                }
            }
            if p.symfony {
                for entity in mapped.iter().filter(|e| e.class == class.fqn) {
                    if let Some(table) = &entity.table {
                        for site in doctrine.iter().filter(|s| &s.table == table) {
                            graph.add(Edge {
                                left: class.location.clone(),
                                scope: node.text_range(),
                                right: site.location.clone(),
                                evidence: class.location.clone(),
                                left_kind: Kind::Entity,
                                right_kind: Kind::Migration,
                            });
                        }
                    }
                    for association in &entity.associations {
                        if let Some(target) = association
                            .target
                            .as_ref()
                            .and_then(|name| p.db.class(name))
                        {
                            graph.add(Edge {
                                left: class.location.clone(),
                                scope: node.text_range(),
                                right: target.location.clone(),
                                evidence: Location {
                                    path: entity.file.clone(),
                                    range: association.range,
                                },
                                left_kind: Kind::Entity,
                                right_kind: Kind::Entity,
                            });
                        }
                    }
                }
            }
        }
    }
}
