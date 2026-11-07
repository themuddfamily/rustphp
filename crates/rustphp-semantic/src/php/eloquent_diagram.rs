//! Captured Eloquent entity diagrams. Only native physical models become nodes;
//! schema/relationship literals are inspected without PHP, SQL or DB access.
use super::{
    db::MemberKind,
    laravel::eloquent::{self, CachedSchema, Column, Eloquent, Schema},
    model::{ClassInfo, Location},
    names::NameContext,
    PhpDb, PhpType,
};
use rustphp_core::CancellationToken;
use rustphp_syntax::php::ast::{ArgList, PhpAstNode, PropertyItem};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    BelongsTo,
    HasOne,
    HasMany,
    BelongsToMany,
    HasOneThrough,
    HasManyThrough,
    MorphOne,
    MorphMany,
    MorphToMany,
    MorphedByMany,
}
impl Kind {
    fn of(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "belongsto" => Self::BelongsTo,
            "hasone" => Self::HasOne,
            "hasmany" => Self::HasMany,
            "belongstomany" => Self::BelongsToMany,
            "hasonethrough" => Self::HasOneThrough,
            "hasmanythrough" => Self::HasManyThrough,
            "morphone" => Self::MorphOne,
            "morphmany" => Self::MorphMany,
            "morphtomany" => Self::MorphToMany,
            "morphedbymany" => Self::MorphedByMany,
            _ => return None,
        })
    }
    pub fn cardinality(self) -> (&'static str, &'static str) {
        match self {
            Self::BelongsTo => ("0..*", "0..1"),
            Self::HasOne | Self::HasOneThrough | Self::MorphOne => ("1", "0..1"),
            Self::HasMany | Self::HasManyThrough | Self::MorphMany => ("1", "0..*"),
            _ => ("0..*", "0..*"),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Entity {
    pub id: String,
    pub class: String,
    pub table: Option<String>,
    pub connection: Option<String>,
    pub primary_key: Option<String>,
    pub foreign_key: Option<String>,
    pub pivot_segment: Option<String>,
    pub custom_pivot: bool,
    pub location: Location,
    pub parent: Option<String>,
    pub columns: Vec<Column>,
}
#[derive(Clone, Debug)]
pub struct Relation {
    pub source: String,
    pub target: String,
    pub name: String,
    pub kind: Kind,
    pub location: Location,
    pub keys: Vec<(String, String)>,
    pub pivot: Option<String>,
    pub through: Option<String>,
    pub morph_type: Option<String>,
}
#[derive(Clone, Debug, Default)]
pub struct EntityGraph {
    pub nodes: Vec<Entity>,
    pub relations: Vec<Relation>,
    pub sources: BTreeMap<PathBuf, String>,
    pub issues: Vec<String>,
    pub truncated: bool,
    pub cancelled: bool,
}
#[derive(Clone, Copy)]
pub struct Limits {
    pub files: usize,
    pub bytes: usize,
    pub nodes: usize,
    pub relations: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            files: 512,
            bytes: 16 * 1024 * 1024,
            nodes: 60,
            relations: 512,
        }
    }
}
pub struct CaptureInput<'a> {
    pub db: &'a PhpDb,
    pub php: &'a [(PathBuf, String)],
    pub migrations: &'a [(PathBuf, String)],
    pub cached: Option<&'a CachedSchema>,
    pub cancellation: Option<&'a CancellationToken>,
    pub limits: Limits,
}
fn id(class: &str) -> String {
    class.trim_start_matches('\\').to_ascii_lowercase()
}
fn literal(node: &PhpSyntaxNode) -> Option<String> {
    if node.kind() != N::Literal {
        return None;
    }
    let raw = node.text().to_string();
    let raw = raw.trim();
    let quote = raw.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"')
        || raw.len() < 2
        || raw.as_bytes().last() != Some(&quote)
        || raw.contains(['\\', '\0'])
        || quote == b'"' && raw.contains('$')
    {
        return None;
    }
    Some(raw[1..raw.len() - 1].into())
}
fn owners(db: &PhpDb, class: &ClassInfo) -> std::collections::HashSet<Location> {
    let mut out = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![Arc::new(class.clone())];
    while let Some(owner) = pending.pop() {
        if !seen.insert(id(&owner.fqn)) {
            continue;
        }
        if seen.len() > 64 {
            break;
        }
        out.insert((
            owner.location.path.clone(),
            owner.location.range.start(),
            owner.location.range.end(),
        ));
        for name in owner.parent.iter().chain(owner.traits.iter()) {
            if let Some(parent) = db.declared_class(name) {
                pending.push(parent)
            }
        }
    }
    out.into_iter()
        .map(|(path, start, end)| Location {
            path,
            range: rustphp_core::TextRange::new(start, end),
        })
        .collect()
}
fn framework(class: &ClassInfo) -> bool {
    class.fqn.starts_with("Illuminate\\Database\\Eloquent\\")
}
fn config(
    db: &PhpDb,
    class: &ClassInfo,
    name: &str,
    method: &str,
    default: Option<String>,
) -> Option<String> {
    let owners = owners(db, class);
    if let Some(member) = db
        .member(&class.self_type(), MemberKind::Method, method)
        .filter(|m| !m.magic && !framework(&m.class) && owners.contains(&m.class.location))
    {
        let parse = db.parse(&member.location.path)?;
        let node = parse.syntax_node().descendants().find(|n| {
            n.kind() == N::MethodDecl
                && n.children()
                    .any(|c| c.kind() == N::Identifier && c.text_range() == member.location.range)
        })?;
        let body = node.children().find(|n| n.kind() == N::Block)?;
        let statements: Vec<_> = body.children().collect();
        if statements.len() != 1 || statements[0].kind() != N::ReturnStmt {
            return None;
        }
        return literal(&statements[0].first_child()?);
    }
    if let Some(member) = db
        .member(&class.self_type(), MemberKind::Property, name)
        .filter(|m| !m.magic && !framework(&m.class) && owners.contains(&m.class.location))
    {
        let parse = db.parse(&member.location.path)?;
        let item = parse
            .syntax_node()
            .descendants()
            .filter_map(PropertyItem::cast)
            .find(|p| {
                p.syntax()
                    .text_range()
                    .contains_range(member.location.range)
            })?;
        return item.default().and_then(|v| literal(v.syntax()));
    }
    default
}
fn configured(db: &PhpDb, class: &ClassInfo, property: &str, method: &str) -> bool {
    db.member(&class.self_type(), MemberKind::Property, property)
        .is_some_and(|m| !m.magic && !framework(&m.class))
        || db
            .member(&class.self_type(), MemberKind::Method, method)
            .is_some_and(|m| !m.magic && !framework(&m.class))
}
/// Shared static storage proof. Unknown fields remain None; connection_known
/// distinguishes the default connection from dynamic configuration.
#[derive(Clone, Debug)]
pub struct ModelStorage {
    pub table: Option<String>,
    pub connection: Option<String>,
    pub connection_known: bool,
    pub primary_key: Option<String>,
}
pub fn model_storage(db: &PhpDb, class: &ClassInfo) -> Option<ModelStorage> {
    if !Eloquent::is_model(db, class) {
        return None;
    }
    // Interfaces declare no storage; `\Stringable` and friends are declared
    // by both the PHP stubs and Symfony polyfills in every Laravel vendor.
    if db.hierarchy(&class.self_type()).iter().any(|(owner, _)| {
        !framework(owner)
            && owner.kind != super::model::ClassKind::Interface
            && db.class_declaration_files(&owner.fqn).len() != 1
    }) {
        return None;
    }

    let table = config(
        db,
        class,
        "table",
        "getTable",
        Some(eloquent::default_table(&class.name)),
    );
    let connection = config(db, class, "connection", "getConnectionName", None);
    let connection_known =
        connection.is_some() || !configured(db, class, "connection", "getConnectionName");
    let primary_key = config(db, class, "primaryKey", "getKeyName", Some("id".into()));
    Some(ModelStorage {
        table,
        connection,
        connection_known,
        primary_key,
    })
}
/// One literal migration connection (including default None), or unknown for
/// mixed/dynamic connections. No filesystem or runtime access.
pub fn migration_connection(text: &str) -> Option<Option<String>> {
    use rustphp_syntax::php::PhpTokenKind as T;
    let t = super::laravel::Toks::new(text);
    let mut declared = None;
    for i in 0..t.len() {
        if t.is(i, T::Variable) && t.text(i) == "$connection" && t.is(i + 1, T::Eq) {
            if t.text(i + 2).contains('\\') {
                return None;
            }
            declared = Some(t.string(i + 2)?.0);
        }
    }
    let mut connections = BTreeSet::new();
    for i in 0..t.len() {
        if t.is_name(i, "Schema") && t.is(i + 1, T::DoubleColon) {
            if t.is_name(i + 2, "connection") {
                let (s, e) = *t.args(i + 3).first()?;
                if e != s + 1 || t.text(s).contains('\\') {
                    return None;
                }
                connections.insert(Some(t.string(s)?.0));
            } else if ["create", "table", "drop", "dropIfExists", "rename"]
                .iter()
                .any(|m| t.is_name(i + 2, m))
            {
                connections.insert(declared.clone());
            }
        }
    }
    if connections.len() > 1 {
        return None;
    }
    Some(connections.into_iter().next().unwrap_or(declared))
}
fn target(
    db: &PhpDb,
    path: &std::path::Path,
    node: &PhpSyntaxNode,
    model: &ClassInfo,
) -> Option<String> {
    if node.kind() != N::ClassConstFetch {
        return None;
    }
    let mut children = node.children();
    let class = children.next()?;
    let member = children.next()?;
    if class.kind() != N::Name || !member.text().to_string().eq_ignore_ascii_case("class") {
        return None;
    }
    let written = super::names::compact_text(&class);
    let root = db.parse(path)?.syntax_node();
    let name = match written.to_ascii_lowercase().as_str() {
        "self" => super::query::enclosing_class(db, path, &class)?.fqn.clone(),
        "static" if model.is_final => model.fqn.clone(),
        "static" => return None,
        _ => NameContext::at(&root, node.text_range().start()).resolve_class_name(&written),
    };
    let found = db.declared_class(&name)?;
    Eloquent::is_model(db, &found).then_some(found.fqn.clone())
}
struct Parsed {
    literal: bool,
    kind: Kind,
    target: String,
    args: BTreeMap<usize, Option<String>>,
    through: Option<String>,
}
fn argument_names(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::BelongsTo => &["related", "foreignKey", "ownerKey", "relation"],
        Kind::HasOne | Kind::HasMany => &["related", "foreignKey", "localKey"],
        Kind::BelongsToMany => &[
            "related",
            "table",
            "foreignPivotKey",
            "relatedPivotKey",
            "parentKey",
            "relatedKey",
            "relation",
        ],
        Kind::HasOneThrough | Kind::HasManyThrough => &[
            "related",
            "through",
            "firstKey",
            "secondKey",
            "localKey",
            "secondLocalKey",
        ],
        Kind::MorphOne | Kind::MorphMany => &["related", "name", "type", "id", "localKey"],
        _ => &[
            "related",
            "name",
            "table",
            "foreignPivotKey",
            "relatedPivotKey",
            "parentKey",
            "relatedKey",
            "relation",
            "inverse",
        ],
    }
}
fn parse_relation(
    db: &PhpDb,
    model: &ClassInfo,
    method: &super::model::MethodInfo,
) -> Option<Parsed> {
    let parse = db.parse(&method.location.path)?;
    let root = parse.syntax_node();
    let node = root.descendants().find(|n| {
        n.kind() == N::MethodDecl
            && n.children()
                .any(|c| c.kind() == N::Identifier && c.text_range() == method.location.range)
    })?;
    let body = node.children().find(|n| n.kind() == N::Block)?;
    let statements: Vec<_> = body.children().collect();
    if statements.len() != 1 || statements[0].kind() != N::ReturnStmt {
        return None;
    }
    let mut call = statements[0].first_child()?;
    let mut one = false;
    // Constraints preserve relation identity; terminal execution and arbitrary
    // custom fluent calls do not. Never inspect a nested callback as a relation.
    let allowed = [
        "where",
        "wherenull",
        "wherenotnull",
        "orderby",
        "latest",
        "oldest",
        "withdefault",
        "withtrashed",
        "withpivot",
        "withtimestamps",
        "wherepivot",
        "wherepivotin",
        "as",
        "ofmany",
        "latestofmany",
        "oldestofmany",
    ];
    loop {
        if call.kind() != N::MethodCall {
            return None;
        }
        let receiver = call.first_child()?;
        let name = call
            .children()
            .find(|n| n.kind() == N::Identifier)?
            .text()
            .to_string();
        if let Some(kind) = Kind::of(&name) {
            if db
                .member(&model.self_type(), MemberKind::Method, &name)
                .is_some_and(|m| !framework(&m.class))
            {
                return None;
            }
            if receiver.kind() != N::Variable || receiver.text() != "$this" {
                return None;
            }
            // Reuse the native Eloquent source recognizer, then tighten it to the
            // actual returned call and exact native class-constant resolution.
            let owner = super::query::enclosing_class(db, &method.location.path, &call)?;
            let facts =
                eloquent::captured_model_facts(&db.text(&method.location.path)?, &owner.name);
            let physical_name = node
                .children()
                .find(|n| n.kind() == N::Identifier)?
                .text()
                .to_string();
            if !facts
                .related
                .get(&physical_name.to_ascii_lowercase())
                .is_some_and(|(_, k)| Kind::of(k) == Some(kind))
            {
                return None;
            }
            let list = call.children().find_map(ArgList::cast)?;
            let names = argument_names(kind);
            let mut values: BTreeMap<usize, PhpSyntaxNode> = BTreeMap::new();
            let mut position = 0;
            for arg in list.args() {
                if arg.is_spread() {
                    return None;
                }
                let index = if let Some(name) = arg.name() {
                    names.iter().position(|n| name.syntax().text() == *n)?
                } else {
                    let i = position;
                    position += 1;
                    i
                };
                if values
                    .insert(index, arg.value()?.syntax().clone())
                    .is_some()
                {
                    return None;
                }
            }
            let kind = if one {
                match kind {
                    Kind::HasMany => Kind::HasOne,
                    Kind::HasManyThrough => Kind::HasOneThrough,
                    Kind::MorphMany => Kind::MorphOne,
                    _ => return None,
                }
            } else {
                kind
            };
            let related = target(db, &method.location.path, values.get(&0)?, model)?;
            let through = if matches!(kind, Kind::HasOneThrough | Kind::HasManyThrough) {
                Some(target(db, &method.location.path, values.get(&1)?, model)?)
            } else {
                None
            };
            let args = values
                .into_iter()
                .filter(|(i, _)| *i > 0)
                .map(|(i, n)| (i, literal(&n)))
                .collect();
            return Some(Parsed {
                literal: true,
                kind,
                target: related,
                args,
                through,
            });
        }
        if name.eq_ignore_ascii_case("one") {
            one = true;
            call = receiver;
            continue;
        }
        if !allowed.contains(&name.to_ascii_lowercase().as_str()) {
            return None;
        }
        call = receiver;
    }
}
fn typed_relation(method: &super::model::MethodInfo) -> Option<(Kind, String)> {
    let PhpType::Named { fqn, args } = &method.return_type else {
        return None;
    };
    let name = fqn.strip_prefix("Illuminate\\Database\\Eloquent\\Relations\\")?;
    let kind = Kind::of(name)?;
    let PhpType::Named { fqn, .. } = args.first()? else {
        return None;
    };
    Some((kind, fqn.clone()))
}
fn key(
    args: &BTreeMap<usize, Option<String>>,
    at: usize,
    default: Option<String>,
) -> Option<String> {
    args.get(&at)
        .cloned()
        .unwrap_or(default)
        .filter(|s| !s.is_empty())
}
fn foreign(entity: &Entity) -> Option<String> {
    entity.foreign_key.clone()
}
fn mapping(
    source: &Entity,
    dest: &Entity,
    method: &str,
    parsed: &Parsed,
    nodes: &[Entity],
) -> Relation {
    let mut relation = Relation {
        source: source.id.clone(),
        target: dest.id.clone(),
        name: method.into(),
        kind: parsed.kind,
        location: source.location.clone(),
        keys: vec![],
        pivot: None,
        through: parsed.through.clone(),
        morph_type: None,
    };
    if !parsed.literal {
        return relation;
    }
    let a = &parsed.args;
    // Laravel 12 HasRelationships + Model::getForeignKey conventions. Keys are
    // Eloquent mappings, never a claim that a DB constraint was introspected.
    // https://github.com/laravel/framework/blob/12.x/src/Illuminate/Database/Eloquent/Concerns/HasRelationships.php
    let mut pair = |from: Option<String>, to: Option<String>| {
        if let Some(pair) = from.zip(to) {
            relation.keys.push(pair)
        }
    };
    match parsed.kind {
        Kind::BelongsTo => pair(
            key(
                a,
                1,
                dest.primary_key
                    .as_ref()
                    .map(|k| format!("{}_{}", eloquent::snake(method), k)),
            ),
            key(a, 2, dest.primary_key.clone()),
        ),
        Kind::HasOne | Kind::HasMany => pair(
            key(a, 1, foreign(source)),
            key(a, 2, source.primary_key.clone()),
        ),
        Kind::BelongsToMany => {
            let default = if source.custom_pivot {
                None
            } else {
                source
                    .pivot_segment
                    .clone()
                    .zip(dest.pivot_segment.clone())
                    .map(|(a, b)| {
                        let mut parts = [a, b];
                        parts.sort();
                        parts.join("_")
                    })
            };
            relation.pivot = key(a, 1, default);
            pair(
                key(a, 2, foreign(source)),
                key(a, 4, source.primary_key.clone()),
            );
            pair(
                key(a, 3, foreign(dest)),
                key(a, 5, dest.primary_key.clone()),
            );
        }
        Kind::HasOneThrough | Kind::HasManyThrough => {
            if let Some(through) = parsed
                .through
                .as_ref()
                .and_then(|name| nodes.iter().find(|n| n.id == id(name)))
            {
                pair(
                    key(a, 2, foreign(source)),
                    key(a, 4, source.primary_key.clone()),
                );
                pair(
                    key(a, 3, foreign(through)),
                    key(a, 5, through.primary_key.clone()),
                );
            }
        }
        Kind::MorphOne | Kind::MorphMany => {
            let name = key(a, 1, None);
            relation.morph_type = key(a, 2, name.as_ref().map(|n| format!("{n}_type")));
            pair(
                key(a, 3, name.map(|n| format!("{n}_id"))),
                key(a, 4, source.primary_key.clone()),
            );
        }
        Kind::MorphToMany | Kind::MorphedByMany => {
            relation.pivot = key(a, 2, None);
            pair(key(a, 3, None), key(a, 5, source.primary_key.clone()));
            pair(key(a, 4, None), key(a, 6, dest.primary_key.clone()));
        }
    }
    relation
}
pub fn capture(input: &CaptureInput<'_>) -> EntityGraph {
    let mut graph = EntityGraph::default();
    let cancelled = || input.cancellation.is_some_and(|c| c.is_cancelled());
    let mut bytes = 0usize;
    for (path, text) in input.php.iter().chain(input.migrations.iter()) {
        if cancelled() {
            graph.cancelled = true;
            return graph;
        }
        if graph.sources.len() >= input.limits.files.min(2048)
            || bytes
                .checked_add(text.len())
                .is_none_or(|n| n > input.limits.bytes.min(64 * 1024 * 1024))
        {
            graph.truncated = true;
            continue;
        }
        bytes += text.len();
        graph.sources.insert(path.clone(), text.clone());
    }
    let mut schemas: BTreeMap<Option<String>, Schema> = BTreeMap::new();
    let mut migrations = input.migrations.to_vec();
    migrations.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, text) in migrations {
        if cancelled() {
            graph.cancelled = true;
            return graph;
        }
        if graph.sources.contains_key(&path) {
            if let Some(connection) = migration_connection(&text) {
                schemas
                    .entry(connection)
                    .or_default()
                    .apply_migration(&path, &text)
            } else {
                graph.issues.push(format!(
                    "Dynamic or mixed migration connections: {}",
                    path.display()
                ));
            }
        }
    }
    let mut classes = BTreeMap::<String, Vec<Arc<ClassInfo>>>::new();
    for (path, _) in input.php {
        if !graph.sources.contains_key(path) {
            continue;
        }
        if let Some(model) = input.db.file_model(path) {
            for class in &model.classes {
                if Eloquent::is_model(input.db, class) {
                    classes
                        .entry(id(&class.fqn))
                        .or_default()
                        .push(class.clone());
                }
            }
        }
    }
    for (identity, candidates) in &classes {
        if cancelled() {
            graph.cancelled = true;
            return graph;
        }
        if graph.nodes.len() >= input.limits.nodes.min(256) {
            graph.truncated = true;
            break;
        }
        if candidates.len() != 1 {
            graph
                .issues
                .push(format!("Ambiguous Eloquent model {identity}"));
            continue;
        }
        let class = &candidates[0];
        if input
            .db
            .hierarchy(&class.self_type())
            .iter()
            .any(|(owner, _)| {
                !framework(owner) && input.db.class_declaration_files(&owner.fqn).len() != 1
            })
        {
            graph
                .issues
                .push(format!("Ambiguous physical inheritance for {}", class.fqn));
            continue;
        }
        let Some(storage) = model_storage(input.db, class) else {
            continue;
        };
        let ModelStorage {
            table,
            connection,
            connection_known,
            primary_key,
        } = storage;
        let default_foreign = primary_key
            .as_ref()
            .map(|key| format!("{}_{}", eloquent::snake(&class.name), key));
        let foreign_key = config(
            input.db,
            class,
            "__foreignKey",
            "getForeignKey",
            default_foreign,
        );
        let pivot_segment = config(
            input.db,
            class,
            "__pivotSegment",
            "joiningTableSegment",
            Some(eloquent::snake(&class.name)),
        );
        let custom_pivot = input
            .db
            .member(&class.self_type(), MemberKind::Method, "joiningTable")
            .is_some_and(|m| !m.class.fqn.starts_with("Illuminate\\Database\\Eloquent\\"));
        let empty_schema = Schema::default();
        let schema = schemas.get(&connection).unwrap_or(&empty_schema);
        let columns = if connection_known {
            table
                .as_ref()
                .map(|table| {
                    Eloquent::captured_columns(
                        class,
                        table,
                        connection.as_deref(),
                        schema,
                        input.cached,
                    )
                })
                .unwrap_or_default()
        } else {
            graph.issues.push(format!(
                "Dynamic or unresolved connection for {}",
                class.fqn
            ));
            Vec::new()
        };
        if table.as_ref().is_some_and(|table| {
            schema
                .tables
                .get(table)
                .is_some_and(|columns| columns.len() > 4096)
        }) {
            graph.truncated = true;
        }
        if table.is_none() {
            graph
                .issues
                .push(format!("Dynamic or unresolved table for {}", class.fqn));
        }
        graph.nodes.push(Entity {
            id: identity.clone(),
            class: class.fqn.clone(),
            table,
            connection,
            primary_key,
            foreign_key,
            pivot_segment,
            custom_pivot,
            location: class.location.clone(),
            parent: class.parent.clone(),
            columns,
        });
    }
    let nodes = graph.nodes.clone();
    for source in &nodes {
        let Some(class) = input.db.declared_class(&source.class) else {
            continue;
        };
        let physical_owners = owners(input.db, &class);
        for member in input
            .db
            .members(&class.self_type())
            .into_iter()
            .filter(|m| {
                m.kind == MemberKind::Method
                    && !m.magic
                    && physical_owners.contains(&m.class.location)
            })
        {
            if cancelled() {
                graph.cancelled = true;
                graph.nodes.clear();
                graph.relations.clear();
                return graph;
            }
            if graph.relations.len() >= input.limits.relations.min(4096) {
                graph.truncated = true;
                break;
            }
            let Some(method) = member.method else {
                continue;
            };
            if !graph.sources.contains_key(&method.location.path) {
                continue;
            }
            let parsed = parse_relation(input.db, &class, &method);
            let typed = typed_relation(&method);
            let facts = match (parsed, typed) {
                (Some(parsed), Some((kind, target)))
                    if kind != parsed.kind || id(&target) != id(&parsed.target) =>
                {
                    graph.issues.push(format!(
                        "Conflicting Eloquent relation {}::{}",
                        source.class, method.name
                    ));
                    continue;
                }
                (Some(parsed), _) => parsed,
                (None, Some((kind, target))) => Parsed {
                    literal: false,
                    kind,
                    target,
                    args: BTreeMap::new(),
                    through: None,
                },
                _ => continue,
            };
            let Some(dest) = nodes.iter().find(|n| n.id == id(&facts.target)) else {
                graph.issues.push(format!(
                    "Unresolved Eloquent relation {}::{} → {}",
                    source.class, method.name, facts.target
                ));
                continue;
            };
            if !facts.literal
                || facts.args.iter().any(|(index, value)| {
                    value.is_none() && !(*index == 1 && facts.through.is_some())
                })
            {
                graph.issues.push(format!(
                    "Unknown relation keys omitted for {}::{}",
                    source.class, method.name
                ));
            }
            let mut relation = mapping(source, dest, &method.name, &facts, &nodes);
            relation.location = method.location.clone();
            graph.relations.push(relation);
        }
    }
    graph.issues.push(
        "Dynamic and polymorphic relation targets without a unique physical model are omitted"
            .into(),
    );
    if graph.truncated {
        graph
            .issues
            .push("Eloquent diagram is limited to the captured source subset".into());
    }
    graph
}

#[cfg(test)]
mod tests {
    use super::super::db::MemorySource;
    use super::*;
    fn run(models: &str, migration: &str, cached: Option<&CachedSchema>) -> EntityGraph {
        let php: Vec<(PathBuf, String)> =
            vec![(PathBuf::from("/diagram/models.php"), models.into())];
        let migrations: Vec<(PathBuf, String)> = vec![(
            PathBuf::from("/diagram/database/migrations/001.php"),
            migration.into(),
        )];
        let source = Arc::new(MemorySource::new());
        for (path, text) in php.iter().chain(migrations.iter()) {
            source.insert(path, text.as_str());
        }
        let db = PhpDb::new(source);
        capture(&CaptureInput {
            db: &db,
            php: &php,
            migrations: &migrations,
            cached,
            cancellation: None,
            limits: Limits::default(),
        })
    }
    const MODELS: &str = r"<?php namespace App;use Illuminate\Database\Eloquent\Model;use App\Post as ImportedPost;
 class Base extends Model{protected $table='accounts';protected $primaryKey='uuid';}
 class User extends Base{
  public function posts(){return $this->hasMany(ImportedPost::class,'author_uuid','uuid')->where('active',true);}
  public function roles(){return $this->belongsToMany(Role::class,'memberships','member_uuid','role_uuid','uuid','uuid');}
  public function comments(){return $this->hasManyThrough(Comment::class,Post::class,'author_uuid','post_id','uuid','id');}
  public function photo(){return $this->morphOne(Photo::class,'imageable');}
 }
 class Post extends Model{public function author(){return $this->belongsTo(User::class,'author_uuid','uuid');}}
 class Role extends Model{protected $primaryKey='uuid';}class Comment extends Model{}class Photo extends Model{public function imageable(){return $this->morphTo();}}
 ";
    const MIGRATION: &str = r"<?php Schema::create('accounts',function($table){$table->uuid('uuid');$table->string('name')->nullable();});Schema::create('posts',function($table){$table->id();$table->uuid('author_uuid');});";
    #[test]
    fn physical_models_inherited_tables_columns_and_literal_relationship_keys() {
        let graph = run(MODELS, MIGRATION, None);
        let user = graph.nodes.iter().find(|n| n.class == "App\\User").unwrap();
        assert_eq!(user.table.as_deref(), Some("accounts"));
        assert_eq!(user.primary_key.as_deref(), Some("uuid"));
        assert_eq!(user.parent.as_deref(), Some("App\\Base"));
        assert!(user.columns.iter().any(|c| c.name == "name" && c.nullable));
        let posts = graph
            .relations
            .iter()
            .find(|r| r.source == user.id && r.name == "posts")
            .unwrap();
        assert_eq!(posts.target, "app\\post");
        assert_eq!(posts.kind.cardinality(), ("1", "0..*"));
        assert_eq!(posts.keys, [("author_uuid".into(), "uuid".into())]);
        let roles = graph.relations.iter().find(|r| r.name == "roles").unwrap();
        assert_eq!(roles.pivot.as_deref(), Some("memberships"));
        assert_eq!(roles.keys.len(), 2);
        let through = graph
            .relations
            .iter()
            .find(|r| r.name == "comments")
            .unwrap();
        assert_eq!(through.through.as_deref(), Some("App\\Post"));
        assert_eq!(through.keys[1], ("post_id".into(), "id".into()));
        let photo = graph.relations.iter().find(|r| r.name == "photo").unwrap();
        assert_eq!(photo.morph_type.as_deref(), Some("imageable_type"));
        assert_eq!(photo.keys[0], ("imageable_id".into(), "uuid".into()));
        assert!(!graph.relations.iter().any(|r| r.name == "imageable"));
    }
    #[test]
    fn named_arguments_default_custom_keys_and_inherited_relation_methods() {
        let graph = run(
            r"<?php namespace App; use Illuminate\Database\Eloquent\Model;trait Relations{public function posts(){return $this->hasMany(related: Post::class,localKey:'key',foreignKey:'owner_key');}} class User extends Model{use Relations;protected $primaryKey='key';public function roles(){return $this->belongsToMany(Role::class);}}class Child extends User{}class Post extends Model{}class Role extends Model{}",
            "",
            None,
        );
        for owner in ["app\\user", "app\\child"] {
            let relation = graph
                .relations
                .iter()
                .find(|r| r.source == owner && r.name == "posts")
                .unwrap();
            assert_eq!(relation.keys, [("owner_key".into(), "key".into())]);
            assert_eq!(relation.target, "app\\post");
        }
        let relation = graph
            .relations
            .iter()
            .find(|r| r.source == "app\\user" && r.name == "roles")
            .unwrap();
        assert_eq!(relation.pivot.as_deref(), Some("role_user"));
        assert_eq!(relation.keys[0], ("user_key".into(), "key".into()));
    }
    #[test]
    fn dynamic_tables_keys_factories_and_non_models_never_fabricate_storage_or_targets() {
        let graph = run(
            r"<?php use Illuminate\Database\Eloquent\Model;class Unrelated{} class Target extends Model{} class Dynamic extends Model{protected $table=PREFIX.'x';public function relation(){return $this->hasMany(Target::class,$this->key);}public function wrong(){return $this->hasMany(Unrelated::class);} public function complex(){ $this->hasMany(Target::class);return resolve('anything');}}class Custom extends Model{function hasMany($class){return 'not a relation';}function relation(){return $this->hasMany(Target::class);}}",
            "",
            None,
        );
        let model = graph.nodes.iter().find(|n| n.class == "Dynamic").unwrap();
        assert!(model.table.is_none());
        assert!(model.columns.is_empty());
        let relation = graph
            .relations
            .iter()
            .find(|r| r.source == "dynamic" && r.name == "relation")
            .unwrap();
        assert!(relation.keys.is_empty());
        assert!(!graph.nodes.iter().any(|n| n.class == "Unrelated"));
        assert!(!graph
            .relations
            .iter()
            .any(|r| r.name == "wrong" || r.name == "complex" || r.source == "custom"));
    }
    #[test]
    fn qualified_generic_contracts_provide_entities_but_never_guessed_body_keys() {
        let graph = run(
            r"<?php namespace App;use Illuminate\Database\Eloquent\Model;use Illuminate\Database\Eloquent\Relations\HasMany;class Post extends Model{} class User extends Model{/** @return HasMany<Post> */public function typed():HasMany{return resolve('dynamic');}}",
            "",
            None,
        );
        let relation = graph.relations.iter().find(|r| r.name == "typed").unwrap();
        assert_eq!(relation.target, "app\\post");
        assert_eq!(relation.kind, Kind::HasMany);
        assert!(relation.keys.is_empty());
    }
    #[test]
    fn captured_catalogs_are_authoritative_and_use_actual_get_table_connection() {
        use eloquent::{CachedColumn, CachedTable};
        let models = r"<?php use Illuminate\Database\Eloquent\Model;class User extends Model{protected $connection='tenant';public function getTable(){return 'tenant_people';}}";
        let cached = CachedSchema {
            revision: 3,
            tables: vec![CachedTable {
                connection: Some("tenant".into()),
                name: "tenant_people".into(),
                columns: vec![CachedColumn {
                    name: "fresh".into(),
                    data_type: "varchar".into(),
                    nullable: true,
                    location: None,
                }],
            }],
        };
        let graph = run(
            models,
            "<?php Schema::create('tenant_people',function($t){$t->string('stale');});",
            Some(&cached),
        );
        assert_eq!(graph.nodes[0].table.as_deref(), Some("tenant_people"));
        assert_eq!(graph.nodes[0].columns[0].name, "fresh");
        assert!(graph.nodes[0].columns[0].nullable);
        let empty = run(models, MIGRATION, Some(&CachedSchema::default()));
        assert!(empty.nodes[0].columns.is_empty());
    }
    #[test]
    fn migration_connections_do_not_mix_and_sources_are_exact_frozen_inputs() {
        let graph = run(
            r"<?php use Illuminate\Database\Eloquent\Model;class User extends Model{protected $connection='tenant';}",
            r"<?php Schema::connection('tenant')->create('users',function($t){$t->string('tenant_name');});",
            None,
        );
        assert_eq!(graph.nodes[0].columns[0].name, "tenant_name");
        let graph = run(
            r"<?php use Illuminate\Database\Eloquent\Model;class User extends Model{}",
            r"<?php Schema::connection('tenant')->create('users',function($t){$t->string('tenant_name');});Schema::create('users',function($t){$t->string('default_name');});",
            None,
        );
        assert!(graph.nodes[0].columns.is_empty());
        assert!(graph.issues.iter().any(|s| s.contains("mixed migration")));
        assert!(graph.sources.values().any(|s| s.contains("default_name")));
    }
    #[test]
    fn capture_limits_duplicate_models_and_cancellation_are_explicit() {
        let graph = run(
            "<?php use Illuminate\\Database\\Eloquent\\Model; class User extends Model{} class User extends Model{}",
            "",
            None,
        );
        assert!(graph.nodes.is_empty());
        assert!(graph.issues.iter().any(|s| s.contains("Ambiguous")));
        let source = Arc::new(MemorySource::new());
        let path = PathBuf::from("/diagram/a.php");
        source.insert(&path, MODELS);
        let db = PhpDb::new(source);
        let php = vec![(path, MODELS.into())];
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(
            capture(&CaptureInput {
                db: &db,
                php: &php,
                migrations: &[],
                cached: None,
                cancellation: Some(&cancel),
                limits: Limits::default()
            })
            .cancelled
        );
        let graph = capture(&CaptureInput {
            db: &db,
            php: &php,
            migrations: &[],
            cached: None,
            cancellation: None,
            limits: Limits {
                nodes: 1,
                ..Limits::default()
            },
        });
        assert!(graph.truncated);
        assert_eq!(graph.nodes.len(), 1);
    }
}
