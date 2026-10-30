//! Eloquent models in the semantic model: attributes inferred from the
//! migrations (`$table->string('name')` → `string $name`), `$casts` /
//! `casts()`, accessors (`get*Attribute`, `Attribute` methods), relations
//! as properties (`hasMany` → `Collection<int, Post>`), local scopes and
//! `where{Column}` as builder methods, and the static forwarding of
//! `User::where()` / `User::find()` to `Builder<User>`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::RwLock;
use rustphp_core::TextRange;
use rustphp_syntax::php::PhpTokenKind as T;

use super::arrays::{parse_array, Value};
use super::{php_files, Imports, Toks};
use crate::php::db::{Callee, PhpDb, PhpExtension};
use crate::php::model::{
    ClassInfo, ClassKind, Location, MethodInfo, ParamInfo, PropertyInfo, Visibility,
};
use crate::php::types::PhpType;

pub const MODEL: &str = "Illuminate\\Database\\Eloquent\\Model";
pub const BUILDER: &str = "Illuminate\\Database\\Eloquent\\Builder";
pub const COLLECTION: &str = "Illuminate\\Database\\Eloquent\\Collection";
pub const CARBON: &str = "Illuminate\\Support\\Carbon";
const RELATION: &str = "Illuminate\\Database\\Eloquent\\Relations\\Relation";
#[path = "eloquent_schema.rs"]
mod cached;
#[path = "eloquent_factory.rs"]
mod factories;
#[path = "eloquent_query.rs"]
mod query;
pub use cached::{CachedColumn, CachedSchema, CachedTable};

const ATTRIBUTE: &str = "Illuminate\\Database\\Eloquent\\Casts\\Attribute";

/// A column of a table, from a migration.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub ty: PhpType,
    pub nullable: bool,
    /// The migration and the column name's range in it.
    pub file: PathBuf,
    pub range: TextRange,
}

/// Tables by name, built from `database/migrations` in file order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schema {
    pub tables: BTreeMap<String, Vec<Column>>,
}

fn carbon() -> PhpType {
    PhpType::named(CARBON)
}

/// The PHP type of a Blueprint column method.
fn column_type(method: &str) -> Option<PhpType> {
    let m = method.to_ascii_lowercase();
    Some(match m.as_str() {
        "id"
        | "increments"
        | "bigincrements"
        | "mediumincrements"
        | "smallincrements"
        | "tinyincrements"
        | "integer"
        | "biginteger"
        | "mediuminteger"
        | "smallinteger"
        | "tinyinteger"
        | "unsignedinteger"
        | "unsignedbiginteger"
        | "unsignedmediuminteger"
        | "unsignedsmallinteger"
        | "unsignedtinyinteger"
        | "foreignid"
        | "year" => PhpType::Int,
        "string" | "char" | "text" | "tinytext" | "mediumtext" | "longtext" | "uuid" | "ulid"
        | "foreignuuid" | "foreignulid" | "ipaddress" | "macaddress" | "enum" | "set"
        | "binary" | "remembertoken" | "geometry" | "geography" => PhpType::String,
        "boolean" => PhpType::Bool,
        "float" | "double" | "decimal" | "unsigneddecimal" => PhpType::Float,
        "json" | "jsonb" => PhpType::mixed_array(),
        "date" | "datetime" | "datetimetz" | "time" | "timetz" | "timestamp" | "timestamptz"
        | "softdeletes" | "softdeletestz" => carbon(),
        _ => return None,
    })
}

/// `snake_case` of a `StudlyCase` / `camelCase` name.
pub fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// `StudlyCase` of a `snake_case` name.
pub fn studly(name: &str) -> String {
    name.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect()
}

/// English plural of a word (Laravel's common cases).
pub fn plural(word: &str) -> String {
    const IRREGULAR: &[(&str, &str)] = &[
        ("person", "people"),
        ("child", "children"),
        ("man", "men"),
        ("woman", "women"),
        ("mouse", "mice"),
    ];
    if let Some((_, p)) = IRREGULAR.iter().find(|(s, _)| *s == word) {
        return p.to_string();
    }
    let vowel_before_y = word
        .chars()
        .rev()
        .nth(1)
        .is_some_and(|c| "aeiou".contains(c));
    if word.ends_with('y') && !vowel_before_y {
        format!("{}ies", &word[..word.len() - 1])
    } else if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|s| word.ends_with(s))
    {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

/// The default table of a model class (`BlogPost` → `blog_posts`).
pub fn default_table(class_name: &str) -> String {
    let snake = snake(class_name);
    match snake.rsplit_once('_') {
        Some((head, last)) => format!("{head}_{}", plural(last)),
        None => plural(&snake),
    }
}

impl Schema {
    /// Reads `database/migrations/*.php` (their `up()` methods).
    pub fn load(root: &Path) -> Schema {
        let mut schema = Schema::default();
        for file in php_files(&root.join("database/migrations")) {
            if let Ok(src) = std::fs::read_to_string(&file) {
                schema.apply_migration(&file, &src);
            }
        }
        schema
    }

    /// Applies one migration's `up()` to the tables.
    pub fn apply_migration(&mut self, file: &Path, src: &str) {
        let t = Toks::new(src);
        // The `up()` body (a whole file of statements if there is none).
        let (start, end) = (0..t.len())
            .find(|&i| t.is(i, T::Function) && t.is_name(i + 1, "up"))
            .and_then(|i| {
                let open = (i..t.len()).find(|&k| t.is(k, T::LBrace))?;
                Some((open + 1, t.close_of(open)?))
            })
            .unwrap_or((0, t.len()));
        let mut i = start;
        while i < end {
            // `Schema::create('t', function (Blueprint $table) { … })`.
            let is_schema = t.is_name(i, "Schema") && t.is(i + 1, T::DoubleColon);
            if !is_schema {
                i += 1;
                continue;
            }
            // Skip `Schema::connection('x')->` to the table call.
            let mut m = i + 2;
            if t.is_name(m, "connection") && t.is(m + 1, T::LParen) {
                let Some(close) = t.close_of(m + 1) else {
                    break;
                };
                if !t.is(close + 1, T::ObjectOperator) {
                    i = close + 1;
                    continue;
                }
                m = close + 2;
            }
            let method = t.text(m).to_ascii_lowercase();
            if !t.is(m + 1, T::LParen) {
                i = m + 1;
                continue;
            }
            let open = m + 1;
            let Some(close) = t.close_of(open) else { break };
            let args = t.args(open);
            let table = args
                .first()
                .and_then(|&(s, e)| (e == s + 1).then(|| t.string(s)).flatten())
                .map(|(name, _)| name);
            match (method.as_str(), table) {
                ("create" | "table", Some(table)) => {
                    if method == "create" {
                        self.tables.insert(table.clone(), Vec::new());
                    }
                    if let Some(&(s, e)) = args.get(1) {
                        self.blueprint(&t, s, e, &table, file);
                    }
                }
                ("drop" | "dropifexists", Some(table)) => {
                    self.tables.remove(&table);
                }
                ("rename", Some(from)) => {
                    let to = args
                        .get(1)
                        .and_then(|&(s, e)| (e == s + 1).then(|| t.string(s)).flatten());
                    if let (Some((to, _)), Some(columns)) = (to, self.tables.remove(&from)) {
                        self.tables.insert(to, columns);
                    }
                }
                _ => {}
            }
            i = close + 1;
        }
    }

    /// The column calls of a Blueprint closure (tokens `s..e`).
    fn blueprint(&mut self, t: &Toks, s: usize, e: usize, table: &str, file: &Path) {
        // The closure's Blueprint parameter.
        let Some(var) = (s..e)
            .find(|&k| t.is(k, T::Variable))
            .map(|k| t.text(k).to_string())
        else {
            return;
        };
        let Some(body) = (s..e).find(|&k| t.is(k, T::LBrace)) else {
            return;
        };
        let body_end = t.close_of(body).unwrap_or(e);
        let columns = self.tables.entry(table.to_string()).or_default();
        let mut k = body + 1;
        while k < body_end {
            if !(t.is(k, T::Variable) && t.text(k) == var && t.is(k + 1, T::ObjectOperator)) {
                k += 1;
                continue;
            }
            // The chain `$table->m1(…)->m2(…)…`.
            let mut calls: Vec<(String, usize)> = Vec::new();
            let mut j = k + 2;
            while t
                .kind(j)
                .is_some_and(|kind| kind.is_name() || kind.is_keyword())
                && t.is(j + 1, T::LParen)
            {
                let Some(close) = t.close_of(j + 1) else {
                    break;
                };
                calls.push((t.text(j).to_string(), j + 1));
                if t.is(close + 1, T::ObjectOperator) {
                    j = close + 2;
                } else {
                    j = close + 1;
                    break;
                }
            }
            k = j.max(k + 1);
            let Some((method, open)) = calls.first().cloned() else {
                continue;
            };
            let nullable = calls
                .iter()
                .skip(1)
                .any(|(m, _)| m.eq_ignore_ascii_case("nullable"));
            let args = t.args(open);
            let first = args
                .first()
                .and_then(|&(s, e)| (e == s + 1).then(|| t.string(s)).flatten());
            let lower = method.to_ascii_lowercase();
            let mut add = |name: &str, ty: PhpType, nullable: bool, range: TextRange| {
                columns.retain(|c| c.name != name);
                columns.push(Column {
                    name: name.to_string(),
                    ty,
                    nullable,
                    file: file.to_path_buf(),
                    range,
                });
            };
            let call_range = t.range(open - 1);
            match lower.as_str() {
                "timestamps" | "nullabletimestamps" | "timestampstz" => {
                    add("created_at", carbon(), true, call_range);
                    add("updated_at", carbon(), true, call_range);
                }
                "softdeletes" | "softdeletestz" => {
                    let name = first.as_ref().map_or("deleted_at", |(n, _)| n.as_str());
                    add(name, carbon(), true, call_range);
                }
                "remembertoken" => add("remember_token", PhpType::String, true, call_range),
                "id" if first.is_none() => add("id", PhpType::Int, false, call_range),
                "morphs" | "nullablemorphs" | "uuidmorphs" | "ulidmorphs"
                | "nullableuuidmorphs" | "nullableulidmorphs" => {
                    if let Some((name, range)) = &first {
                        let id = if lower.contains("uuid") || lower.contains("ulid") {
                            PhpType::String
                        } else {
                            PhpType::Int
                        };
                        let null = lower.starts_with("nullable");
                        add(&format!("{name}_id"), id, null, *range);
                        add(&format!("{name}_type"), PhpType::String, null, *range);
                    }
                }
                "foreignidfor" => {
                    // `foreignIdFor(User::class)` → `user_id`.
                    let column = args.get(1).and_then(|&(s, e)| {
                        (e == s + 1).then(|| t.string(s)).flatten().map(|(n, _)| n)
                    });
                    let model = args
                        .first()
                        .and_then(|&(s, e)| t.class_constant(s, e))
                        .map(|c| c.rsplit('\\').next().unwrap_or(c).to_string());
                    if let Some(name) = column.or(model.map(|m| format!("{}_id", snake(&m)))) {
                        add(&name, PhpType::Int, nullable, call_range);
                    }
                }
                "dropcolumn" | "dropcolumns" => {
                    let names: Vec<String> = match &first {
                        Some((n, _)) => args
                            .iter()
                            .filter_map(|&(s, e)| {
                                (e == s + 1).then(|| t.string(s)).flatten().map(|(n, _)| n)
                            })
                            .chain(std::iter::once(n.clone()))
                            .collect(),
                        None => args
                            .first()
                            .and_then(|&(s, _)| parse_array(t, s))
                            .map(|(node, _)| {
                                node.entries
                                    .iter()
                                    .filter_map(|e| e.value.as_str())
                                    .collect()
                            })
                            .unwrap_or_default(),
                    };
                    columns.retain(|c| !names.contains(&c.name));
                }
                "droptimestamps" => {
                    columns.retain(|c| c.name != "created_at" && c.name != "updated_at");
                }
                "dropsoftdeletes" => columns.retain(|c| c.name != "deleted_at"),
                "renamecolumn" => {
                    let to = args
                        .get(1)
                        .and_then(|&(s, e)| (e == s + 1).then(|| t.string(s)).flatten());
                    if let (Some((from, _)), Some((to, range))) = (&first, to) {
                        if let Some(c) = columns.iter_mut().find(|c| &c.name == from) {
                            c.name = to;
                            c.range = range;
                        }
                    }
                }
                _ => {
                    if let (Some(ty), Some((name, range))) = (column_type(&lower), &first) {
                        add(name, ty, nullable, *range);
                    }
                }
            }
        }
    }
}

/// Model facts read from its source: table, casts, relation targets.
#[derive(Clone, Debug, Default)]
pub struct CapturedModelFacts {
    pub table: Option<String>,
    pub table_declared: bool,
    pub table_dynamic: bool,
    pub connection: Option<String>,
    pub connection_declared: bool,
    pub connection_dynamic: bool,
    pub primary_key: Option<String>,
    pub primary_key_declared: bool,
    pub primary_key_dynamic: bool,
    pub casts: Vec<(String, String)>,
    /// Relation method → (related class, relation kind) from
    /// `$this->hasMany(Post::class)`.
    pub related: BTreeMap<String, (String, String)>,
}

pub fn captured_model_facts(src: &str, class_name: &str) -> CapturedModelFacts {
    model_source(src, class_name)
}
fn model_source(src: &str, class_name: &str) -> CapturedModelFacts {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let mut out = CapturedModelFacts::default();
    // The class body.
    let Some(class_at) = (0..t.len())
        .find(|&i| (t.is(i, T::Class) || t.is(i, T::Trait)) && t.text(i + 1) == class_name)
    else {
        return out;
    };
    // `#[Table('name')]` before the class.
    for i in 0..class_at {
        if t.is_name(i, "Table") && t.is(i + 1, T::LParen) {
            let args = t.args(i + 1);
            for &(s, e) in &args {
                // `name: 'x'` or `'x'`.
                let s = if t.is(s + 1, T::Colon) { s + 2 } else { s };
                if let Some((table, _)) = (e == s + 1).then(|| t.string(s)).flatten() {
                    out.table = Some(table);
                    break;
                }
            }
        }
    }
    let Some(open) = (class_at..t.len()).find(|&i| t.is(i, T::LBrace)) else {
        return out;
    };
    let close = t.close_of(open).unwrap_or(t.len());
    let mut i = open + 1;
    while i < close {
        if t.is(i, T::Variable) && t.text(i) == "$table" && t.is(i + 1, T::Eq) {
            out.table_declared = true;
            out.table = t.string(i + 2).map(|(s, _)| s);
            out.table_dynamic = out.table.is_none() && !t.text(i + 2).eq_ignore_ascii_case("null");
        }
        if t.is(i, T::Variable) && t.text(i) == "$connection" && t.is(i + 1, T::Eq) {
            out.connection_declared = true;
            out.connection = t.string(i + 2).map(|(s, _)| s);
            out.connection_dynamic =
                out.connection.is_none() && !t.text(i + 2).eq_ignore_ascii_case("null");
        }
        if t.is(i, T::Variable) && t.text(i) == "$primaryKey" && t.is(i + 1, T::Eq) {
            out.primary_key_declared = true;
            out.primary_key = t.string(i + 2).map(|(s, _)| s);
            out.primary_key_dynamic = out.primary_key.is_none();
        }
        if t.is(i, T::Variable) && t.text(i) == "$casts" && t.is(i + 1, T::Eq) {
            out.casts.extend(cast_entries(&t, i + 2, &imports));
        }
        if t.is(i, T::Function) {
            let name = t.text(i + 1).to_string();
            let body = (i..close).find(|&k| t.is(k, T::LBrace) || t.is(k, T::Semicolon));
            if let Some(body) = body.filter(|&b| t.is(b, T::LBrace)) {
                let body_end = t.close_of(body).unwrap_or(close);
                if name.eq_ignore_ascii_case("casts") {
                    if let Some(r) = (body..body_end).find(|&k| t.is(k, T::Return)) {
                        out.casts.extend(cast_entries(&t, r + 1, &imports));
                    }
                }
                // `$this->hasMany(Post::class …)`.
                for k in body..body_end {
                    if t.is(k, T::Variable)
                        && t.text(k) == "$this"
                        && t.is(k + 1, T::ObjectOperator)
                        && t.is(k + 3, T::LParen)
                        && RELATION_METHODS.contains(&t.text(k + 2).to_ascii_lowercase().as_str())
                    {
                        let args = t.args(k + 3);
                        if let Some(class) = args
                            .iter()
                            .find(|&&(s, _)| t.text(s) == "related" && t.is(s + 1, T::Colon))
                            .or_else(|| args.first().filter(|&&(s, _)| !t.is(s + 1, T::Colon)))
                            .and_then(|&(s, e)| {
                                t.class_constant(if t.is(s + 1, T::Colon) { s + 2 } else { s }, e)
                            })
                        {
                            out.related.insert(
                                name.to_ascii_lowercase(),
                                (imports.resolve(class), t.text(k + 2).to_ascii_lowercase()),
                            );
                        }
                        break;
                    }
                }
                i = body_end;
            }
        }
        i += 1;
    }
    out
}

const RELATION_METHODS: &[&str] = &[
    "hasone",
    "hasmany",
    "belongsto",
    "belongstomany",
    "hasonethrough",
    "hasmanythrough",
    "morphone",
    "morphmany",
    "morphto",
    "morphtomany",
    "morphedbymany",
];

fn cast_entries(t: &Toks, at: usize, imports: &Imports) -> Vec<(String, String)> {
    let Some((node, _)) = parse_array(t, at) else {
        return Vec::new();
    };
    node.entries
        .into_iter()
        .filter_map(|e| {
            let (key, _) = e.key?;
            let Value::Scalar(text) = e.value else {
                return None;
            };
            let cast = match text.strip_suffix("::class") {
                Some(class) => imports.resolve(class.trim()),
                None => Value::Scalar(text.clone()).as_str()?,
            };
            Some((key, cast))
        })
        .collect()
}

/// The PHP type of a cast (`'datetime'`, `'array'`, `AsCollection::class`, an enum).
fn cast_type(cast: &str) -> PhpType {
    let base = cast.split(':').next().unwrap_or(cast).to_ascii_lowercase();
    match base.as_str() {
        "int" | "integer" | "timestamp" => PhpType::Int,
        "real" | "float" | "double" | "decimal" => {
            if base == "decimal" {
                PhpType::String
            } else {
                PhpType::Float
            }
        }
        "string" | "encrypted" | "hashed" => PhpType::String,
        "bool" | "boolean" => PhpType::Bool,
        "object" => PhpType::Object,
        "array" | "json" | "encrypted:array" => PhpType::mixed_array(),
        "collection" | "encrypted:collection" => PhpType::named("Illuminate\\Support\\Collection"),
        "date" | "datetime" | "custom_datetime" => carbon(),
        "immutable_date" | "immutable_datetime" => PhpType::named("Carbon\\CarbonImmutable"),
        _ if cast.contains('\\') => {
            let class = cast.split(':').next().unwrap_or(cast);
            match class {
                "Illuminate\\Database\\Eloquent\\Casts\\AsCollection" => {
                    PhpType::named("Illuminate\\Support\\Collection")
                }
                "Illuminate\\Database\\Eloquent\\Casts\\AsArrayObject" => {
                    PhpType::named("Illuminate\\Database\\Eloquent\\Casts\\ArrayObject")
                }
                // An enum or a value-object cast.
                _ => PhpType::named(class),
            }
        }
        _ => PhpType::Mixed,
    }
}

fn builder_of_static() -> PhpType {
    PhpType::Named {
        fqn: BUILDER.into(),
        args: vec![PhpType::Static],
    }
}

/// Builder methods `Model::method()` forwards to (static calls), with
/// their return types for the model.
fn forwarded_methods() -> Vec<(&'static str, PhpType)> {
    let builder = builder_of_static;
    let collection = PhpType::Named {
        fqn: COLLECTION.into(),
        args: vec![PhpType::Int, PhpType::Static],
    };
    let mut out: Vec<(&'static str, PhpType)> = [
        "query",
        "where",
        "orWhere",
        "whereNot",
        "whereIn",
        "whereNotIn",
        "whereNull",
        "whereNotNull",
        "whereBetween",
        "whereDate",
        "whereColumn",
        "whereKey",
        "whereHas",
        "whereDoesntHave",
        "whereRelation",
        "with",
        "without",
        "withCount",
        "withWhereHas",
        "has",
        "doesntHave",
        "orderBy",
        "orderByDesc",
        "latest",
        "oldest",
        "inRandomOrder",
        "select",
        "addSelect",
        "distinct",
        "limit",
        "take",
        "skip",
        "offset",
        "groupBy",
        "having",
        "when",
        "unless",
        "lockForUpdate",
        "sharedLock",
        "withTrashed",
        "onlyTrashed",
        "withoutTrashed",
        "withoutGlobalScope",
        "withoutGlobalScopes",
        "scopes",
    ]
    .into_iter()
    .map(|m| (m, builder()))
    .collect();
    for m in ["find", "first", "firstWhere"] {
        out.push((m, PhpType::nullable(PhpType::Static)));
    }
    for m in [
        "findOrFail",
        "firstOrFail",
        "sole",
        "create",
        "forceCreate",
        "firstOrCreate",
        "firstOrNew",
        "updateOrCreate",
        "make",
        "findOrNew",
        "createOrFirst",
    ] {
        out.push((m, PhpType::Static));
    }
    for m in ["get", "findMany", "hydrate", "fromQuery"] {
        out.push((m, collection.clone()));
    }
    out.push(("pluck", PhpType::named("Illuminate\\Support\\Collection")));
    out.push(("count", PhpType::Int));
    for m in ["exists", "doesntExist", "insert", "chunk", "each"] {
        out.push((m, PhpType::Bool));
    }
    for m in ["value", "max", "min", "sum", "avg"] {
        out.push((m, PhpType::Mixed));
    }
    out.push((
        "paginate",
        PhpType::named("Illuminate\\Contracts\\Pagination\\LengthAwarePaginator"),
    ));
    out.push((
        "simplePaginate",
        PhpType::named("Illuminate\\Contracts\\Pagination\\Paginator"),
    ));
    out.push((
        "cursorPaginate",
        PhpType::named("Illuminate\\Contracts\\Pagination\\CursorPaginator"),
    ));
    for m in ["lazy", "cursor"] {
        out.push((m, PhpType::named("Illuminate\\Support\\LazyCollection")));
    }
    out
}

fn magic_method(
    name: &str,
    ret: PhpType,
    is_static: bool,
    params: Vec<ParamInfo>,
    location: &Location,
    description: &str,
) -> MethodInfo {
    MethodInfo {
        name: name.to_string(),
        location: location.clone(),
        visibility: Visibility::Public,
        is_static,
        is_abstract: false,
        is_final: false,
        params,
        return_type: ret.clone(),
        declared_return: Some(ret),
        templates: Vec::new(),
        magic: true,
        deprecated: false,
        by_ref: false,
        description: description.to_string(),
        throws: Vec::new(),
    }
}

fn param(name: &str, ty: PhpType, has_default: bool) -> ParamInfo {
    ParamInfo {
        name: name.to_string(),
        ty,
        has_default,
        default: None,
        variadic: false,
        by_ref: false,
        promoted: false,
    }
}

fn magic_property(name: &str, ty: PhpType, location: Location, read_only: bool) -> PropertyInfo {
    PropertyInfo {
        name: name.to_string(),
        location,
        ty: ty.clone(),
        declared: Some(ty),
        visibility: Visibility::Public,
        is_static: false,
        readonly: false,
        magic: true,
        read_only,
        write_only: false,
        deprecated: false,
    }
}

/// The Eloquent extension of a Laravel application.
pub struct Eloquent {
    root: PathBuf,
    schema: RwLock<(Option<Instant>, u64, Arc<Schema>)>,
    cached_schema: RwLock<Option<Arc<CachedSchema>>>,
    schema_generation: std::sync::atomic::AtomicU64,
}

impl Eloquent {
    pub fn new(root: &Path) -> Eloquent {
        Eloquent {
            root: root.to_path_buf(),
            schema: RwLock::new((None, 0, Arc::new(Schema::default()))),
            cached_schema: RwLock::new(None),
            schema_generation: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Already supplied catalog only; never connects to a DB or loads files.
    pub fn cached_schema_snapshot(&self) -> Option<Arc<CachedSchema>> {
        self.cached_schema.read().clone()
    }

    /// Diagram/capture column lookup from an already frozen migration schema.
    /// Optional selected cached catalogs remain authoritative, using the exact
    /// same connection/table validation as ordinary Eloquent column insight.
    pub fn captured_columns(
        class: &ClassInfo,
        table: &str,
        connection: Option<&str>,
        schema: &Schema,
        cached: Option<&CachedSchema>,
    ) -> Vec<Column> {
        if let Some(cached) = cached {
            if cached.tables.len() > 4096 {
                return Vec::new();
            }
            let mut matching = cached
                .tables
                .iter()
                .filter(|t| t.name == table && t.connection.as_deref() == connection);
            let Some(table) = matching.next() else {
                return Vec::new();
            };
            if matching.next().is_some() || table.columns.len() > 4096 {
                return Vec::new();
            }
            let mut seen = std::collections::BTreeSet::new();
            let mut columns = Vec::new();
            for column in &table.columns {
                if column.name.is_empty() || !seen.insert(&column.name) {
                    return Vec::new();
                }
                let location = column.location.as_ref().unwrap_or(&class.location);
                columns.push(Column {
                    name: column.name.clone(),
                    ty: cached::cached_column_type(&column.data_type),
                    nullable: column.nullable,
                    file: location.path.clone(),
                    range: location.range,
                });
            }
            return columns;
        }
        schema
            .tables
            .get(table)
            .filter(|columns| columns.len() <= 4096)
            .cloned()
            .unwrap_or_default()
    }

    /// The migrations' schema (re-read when they change; checked at most
    /// every two seconds).
    pub fn schema(&self) -> Arc<Schema> {
        {
            let guard = self.schema.read();
            if guard
                .0
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                return guard.2.clone();
            }
        }
        let stamp = dir_stamp(&self.root.join("database/migrations"));
        let mut guard = self.schema.write();
        if guard.0.is_none() || guard.1 != stamp {
            guard.2 = Arc::new(Schema::load(&self.root));
            guard.1 = stamp;
        }
        guard.0 = Some(Instant::now());
        guard.2.clone()
    }

    /// Whether `class` is an application model (a project subclass of
    /// `Model`).
    pub fn is_model(db: &PhpDb, class: &ClassInfo) -> bool {
        if class.kind != ClassKind::Class
            || class.fqn.eq_ignore_ascii_case(MODEL)
            || class
                .location
                .path
                .components()
                .any(|c| c.as_os_str() == "vendor")
        {
            return false;
        }
        let mut parent = class.parent.clone();
        let mut depth = 0;
        while let Some(p) = parent {
            if p.eq_ignore_ascii_case(MODEL) {
                return true;
            }
            depth += 1;
            if depth > 16 {
                return false;
            }
            parent = db.declared_class(&p).and_then(|c| c.parent.clone());
        }
        false
    }

    /// The table of a model and its columns.
    pub fn columns(&self, db: &PhpDb, class: &ClassInfo) -> (String, Vec<Column>) {
        let source = db
            .text(&class.location.path)
            .map(|src| model_source(&src, &class.name))
            .unwrap_or_default();
        let table = source.table.unwrap_or_else(|| default_table(&class.name));
        if let Some(columns) = self.cached_columns(db, class) {
            return (table, columns);
        }
        let columns = self
            .schema()
            .tables
            .get(&table)
            .cloned()
            .unwrap_or_default();
        (table, columns)
    }

    /// The column names of the model `fqn` (for `where('…')` completion).
    pub fn column_names(&self, db: &PhpDb, fqn: &str) -> Vec<Column> {
        let Some(class) = db.declared_class(fqn) else {
            return Vec::new();
        };
        if !Self::is_model(db, &class) {
            return Vec::new();
        }
        self.columns(db, &class).1
    }

    fn augment(&self, db: &PhpDb, class: &ClassInfo) -> ClassInfo {
        let mut out = class.clone();
        let source = db
            .text(&class.location.path)
            .map(|src| model_source(&src, &class.name))
            .unwrap_or_default();
        let (_, columns) = self.columns(db, class);
        let has_property =
            |out: &ClassInfo, name: &str| out.properties.iter().any(|p| p.name == name);
        let has_method = |out: &ClassInfo, name: &str| out.method(name).is_some();
        let mut inferred_storage = std::collections::BTreeSet::new();
        // Columns, with casts applied.
        for column in &columns {
            if has_property(&out, &column.name) {
                continue;
            }
            let ty = match source.casts.iter().find(|(k, _)| *k == column.name) {
                Some((_, cast)) => cast_type(cast),
                None => column.ty.clone(),
            };
            let ty = if column.nullable && ty.is_known() {
                PhpType::nullable(ty)
            } else {
                ty
            };
            inferred_storage.insert(column.name.clone());
            out.properties.push(magic_property(
                &column.name,
                ty,
                Location {
                    path: column.file.clone(),
                    range: column.range,
                },
                false,
            ));
        }
        // Casts of attributes without a migration column.
        for (name, cast) in &source.casts {
            if !has_property(&out, name) {
                inferred_storage.insert(name.clone());
                out.properties.push(magic_property(
                    name,
                    cast_type(cast),
                    class.location.clone(),
                    false,
                ));
            }
        }
        // Accessors, relations and scopes from the methods.
        for m in &class.methods {
            let lower = m.name.to_ascii_lowercase();
            let returns = &m.return_type;
            let returns_class = returns.class_names().first().map(|s| s.to_string());
            // `getFullNameAttribute()` → `full_name`.
            if lower.starts_with("get") && lower.ends_with("attribute") && m.name.len() > 12 {
                let name = snake(&m.name[3..m.name.len() - 9]);
                if inferred_storage.contains(&name) {
                    out.properties.retain(|property| property.name != name);
                }
                if !has_property(&out, &name) {
                    out.properties.push(magic_property(
                        &name,
                        m.return_type.clone(),
                        m.location.clone(),
                        true,
                    ));
                }
                continue;
            }
            // `protected function fullName(): Attribute` → `full_name`.
            if returns_class
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(ATTRIBUTE))
            {
                let name = snake(&m.name);
                let ty = match returns {
                    PhpType::Named { args, .. } if !args.is_empty() => args[0].clone(),
                    _ => PhpType::Mixed,
                };
                if inferred_storage.contains(&name) {
                    out.properties.retain(|property| property.name != name);
                }
                if !has_property(&out, &name) {
                    out.properties
                        .push(magic_property(&name, ty, m.location.clone(), false));
                }
                continue;
            }
            // Relations: a declared relation return type or a relation call.
            let relation_kind = returns_class
                .as_deref()
                .filter(|c| db.is_subclass(c, RELATION))
                .map(|c| c.rsplit('\\').next().unwrap_or(c).to_ascii_lowercase())
                .or_else(|| source.related.get(&lower).map(|(_, kind)| kind.clone()));
            if let Some(kind) = relation_kind {
                let related = match returns {
                    PhpType::Named { args, .. } if !args.is_empty() => {
                        args[0].class_names().first().map(|s| s.to_string())
                    }
                    _ => None,
                }
                .or_else(|| source.related.get(&lower).map(|(class, _)| class.clone()));
                let related_ty = related.map(PhpType::named).unwrap_or(PhpType::named(MODEL));
                let many = kind.contains("many");
                let ty = if many {
                    PhpType::Named {
                        fqn: COLLECTION.into(),
                        args: vec![PhpType::Int, related_ty],
                    }
                } else {
                    PhpType::nullable(related_ty)
                };
                if !has_property(&out, &m.name) {
                    out.properties
                        .push(magic_property(&m.name, ty, m.location.clone(), true));
                }
                continue;
            }
            // `scopeActive($query, …)` → `active(…)` on the model.
            if lower.starts_with("scope")
                && m.name.len() > 5
                && !m.is_static
                && m.visibility != Visibility::Private
                && !m.magic
            {
                let mut name = m.name[5..].to_string();
                if let Some(first) = name.get(..1) {
                    name = first.to_lowercase() + &name[1..];
                }
                if !has_method(&out, &name) {
                    let params = m.params.iter().skip(1).cloned().collect();
                    out.methods.push(magic_method(
                        &name,
                        builder_of_static(),
                        true,
                        params,
                        &m.location,
                        "Local scope",
                    ));
                }
            }
        }
        // `whereEmail($value)` for every column.
        for column in &columns {
            let name = format!("where{}", studly(&column.name));
            if !has_method(&out, &name) {
                out.methods.push(magic_method(
                    &name,
                    builder_of_static(),
                    true,
                    vec![param("value", PhpType::Mixed, false)],
                    &class.location,
                    "Dynamic where clause",
                ));
            }
        }
        if !has_method(&out, "factory") {
            if let Some(factory) = self.factory_for_model(db, &class.self_type()) {
                out.methods.push(magic_method(
                    "factory",
                    factory,
                    true,
                    vec![
                        param("count", PhpType::Mixed, true),
                        param("state", PhpType::mixed_array(), true),
                    ],
                    &class.location,
                    "Eloquent model factory",
                ));
            }
        }
        // `User::where()` / `User::find()`: Builder methods forwarded statically.
        for (name, ty) in forwarded_methods() {
            if !has_method(&out, name) {
                out.methods.push(magic_method(
                    name,
                    ty,
                    true,
                    Vec::new(),
                    &class.location,
                    "Forwarded to the Eloquent query builder",
                ));
            }
        }
        out
    }
}

/// `ty` with `static` → `model` and `Builder<static>` → `builder`.
fn bind_static(ty: &PhpType, model: &PhpType, builder: &PhpType) -> PhpType {
    match ty {
        PhpType::Static => model.clone(),
        PhpType::Named { fqn, args } if fqn == BUILDER => {
            let _ = args;
            builder.clone()
        }
        PhpType::Named { fqn, args } => PhpType::Named {
            fqn: fqn.clone(),
            args: args
                .iter()
                .map(|a| bind_static(a, model, builder))
                .collect(),
        },
        PhpType::Union(items) => PhpType::Union(
            items
                .iter()
                .map(|a| bind_static(a, model, builder))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn dir_stamp(dir: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for file in php_files(dir) {
        file.hash(&mut h);
        if let Ok(meta) = std::fs::metadata(&file) {
            meta.len().hash(&mut h);
            meta.modified().ok().hash(&mut h);
        }
    }
    h.finish()
}

impl PhpExtension for Eloquent {
    fn augment_class(&self, db: &PhpDb, class: &ClassInfo) -> Option<ClassInfo> {
        if Self::is_model(db, class) {
            Some(self.augment(db, class))
        } else {
            self.augment_factory(db, class)
        }
    }

    fn receiver_methods(&self, db: &PhpDb, receiver: &PhpType) -> Vec<crate::php::db::MemberRef> {
        if let Some(model) = self.builder_model(db, receiver) {
            let mut methods = self.scopes(db, receiver, &model);
            let Some((fqn, _)) = query::named_type(receiver) else {
                return methods;
            };
            let Some(owner) = db.declared_class(fqn) else {
                return methods;
            };
            for class in model.class_names() {
                for column in self.column_names(db, class) {
                    let name = format!("where{}", studly(&column.name));
                    if !methods
                        .iter()
                        .any(|method| method.name.eq_ignore_ascii_case(&name))
                    {
                        methods.push(query::member(
                            owner.clone(),
                            magic_method(
                                &name,
                                receiver.clone(),
                                false,
                                vec![param("value", PhpType::Mixed, false)],
                                &Location {
                                    path: column.file,
                                    range: column.range,
                                },
                                "Dynamic Eloquent where",
                            ),
                        ));
                    }
                }
            }
            return methods;
        }
        let factory = self.factory_methods(db, receiver);
        if !factory.is_empty() {
            return factory;
        }
        self.collection_methods(db, receiver)
    }
    fn call_type(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
    ) -> Option<PhpType> {
        self.call(db, callee, literal, args, None)
    }
    fn call_type_at(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
        call: &rustphp_syntax::php::PhpSyntaxNode,
    ) -> Option<PhpType> {
        self.call(db, callee, literal, args, Some(call))
    }

    fn stamp(&self) -> u64 {
        if self.cached_schema.read().is_none() {
            let _ = self.schema();
        }
        self.schema.read().1.wrapping_add(
            self.schema_generation
                .load(std::sync::atomic::Ordering::Relaxed)
                .rotate_left(17),
        )
    }
}

impl Eloquent {
    fn call(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
        call: Option<&rustphp_syntax::php::PhpSyntaxNode>,
    ) -> Option<PhpType> {
        let Callee::Method { receiver, name } = callee else {
            return None;
        };
        let receiver = receiver.without_null();
        if query::native_override(db, &receiver, name) {
            return None;
        }
        if let Some(ty) = self.factory_call(db, &receiver, name, args, call) {
            return Some(ty);
        }
        if let Some(ty) = self.collection_call(db, &receiver, name, literal, args) {
            return Some(ty);
        }
        if let Some(ty) = self.query_call(db, &receiver, name, literal, args, call) {
            return Some(ty);
        }
        let (fqn, _) = query::named_type(&receiver)?;
        let class = db.declared_class(fqn)?;
        if !Self::is_model(db, &class) {
            return None;
        }
        let relation = match name.to_ascii_lowercase().as_str() {
            "hasone" => Some("HasOne"),
            "hasmany" => Some("HasMany"),
            "belongsto" => Some("BelongsTo"),
            "belongstomany" => Some("BelongsToMany"),
            "hasonethrough" => Some("HasOneThrough"),
            "hasmanythrough" => Some("HasManyThrough"),
            "morphone" => Some("MorphOne"),
            "morphmany" => Some("MorphMany"),
            "morphtomany" | "morphedbymany" => Some("MorphToMany"),
            _ => None,
        };
        if let Some(relation) = relation {
            if call.is_none_or(|node| {
                node.kind().node() != Some(rustphp_syntax::php::PhpNodeKind::StaticCall)
            }) {
                if let Some(PhpType::ClassString(Some(related))) = args.first() {
                    if !related.class_names().is_empty()
                        && related
                            .class_names()
                            .iter()
                            .all(|name| db.is_subclass(name, MODEL))
                    {
                        let relation =
                            format!("Illuminate\\Database\\Eloquent\\Relations\\{relation}");
                        if let Some(class) = db
                            .class(&relation)
                            .filter(|class| db.is_subclass(&class.fqn, RELATION))
                        {
                            let values = class
                                .templates
                                .iter()
                                .enumerate()
                                .map(|(index, _)| {
                                    if index == 0 {
                                        (**related).clone()
                                    } else {
                                        PhpType::named(fqn)
                                    }
                                })
                                .collect();
                            return Some(query::generic(&relation, values));
                        }
                    }
                }
            }
        }
        let builder = query::generic(BUILDER, vec![PhpType::named(fqn)]);
        self.query_call(db, &builder, name, literal, args, call)
    }
}

/// Query-builder methods whose first argument is a column name.
pub const COLUMN_METHODS: &[&str] = &[
    "where",
    "orwhere",
    "wherenot",
    "orwherenot",
    "wherein",
    "wherenotin",
    "orwherein",
    "wherenull",
    "wherenotnull",
    "orwherenull",
    "wherebetween",
    "wherenotbetween",
    "wheredate",
    "wheremonth",
    "whereday",
    "whereyear",
    "wheretime",
    "wherecolumn",
    "wherelike",
    "orderby",
    "orderbydesc",
    "latest",
    "oldest",
    "select",
    "addselect",
    "pluck",
    "value",
    "groupby",
    "increment",
    "decrement",
    "firstwhere",
    "sum",
    "avg",
    "max",
    "min",
    "average",
    "distinct",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use crate::php::{members_of, type_at};

    const MIGRATION: &str = r#"<?php
use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration {
    public function up(): void
    {
        Schema::create('users', function (Blueprint $table) {
            $table->id();
            $table->string('name');
            $table->string('email')->unique();
            $table->timestamp('email_verified_at')->nullable();
            $table->boolean('is_admin')->default(false);
            $table->json('settings')->nullable();
            $table->rememberToken();
            $table->timestamps();
        });
        Schema::create('posts', function (Blueprint $table) {
            $table->id();
            $table->foreignIdFor(User::class);
            $table->string('title');
            $table->morphs('commentable');
            $table->softDeletes();
        });
        Schema::table('posts', function (Blueprint $t) {
            $t->dropColumn('commentable_type');
            $t->renameColumn('title', 'headline');
        });
    }

    public function down(): void
    {
        Schema::dropIfExists('posts');
        Schema::dropIfExists('users');
    }
};
"#;

    #[test]
    fn reads_tables_and_columns_from_migrations() {
        let mut schema = Schema::default();
        schema.apply_migration(Path::new("/app/database/migrations/m.php"), MIGRATION);
        let columns = |t: &str| -> Vec<String> {
            schema.tables[t]
                .iter()
                .map(|c| format!("{}{}:{:?}", c.name, if c.nullable { "?" } else { "" }, c.ty))
                .collect()
        };
        assert_eq!(
            columns("users"),
            [
                "id:Int",
                "name:String",
                "email:String",
                "email_verified_at?:Named { fqn: \"Illuminate\\\\Support\\\\Carbon\", args: [] }",
                "is_admin:Bool",
                "settings?:Array { key: Mixed, value: Mixed }",
                "remember_token?:String",
                "created_at?:Named { fqn: \"Illuminate\\\\Support\\\\Carbon\", args: [] }",
                "updated_at?:Named { fqn: \"Illuminate\\\\Support\\\\Carbon\", args: [] }",
            ]
        );
        let posts: Vec<_> = schema.tables["posts"]
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(
            posts,
            ["id", "user_id", "headline", "commentable_id", "deleted_at"]
        );
        assert_eq!(default_table("BlogPost"), "blog_posts");
        assert_eq!(default_table("Category"), "categories");
        assert_eq!(default_table("Person"), "people");
        assert_eq!(default_table("Box"), "boxes");
        assert_eq!(studly("email_verified_at"), "EmailVerifiedAt");
    }

    fn app() -> (tempfile::TempDir, PhpDb) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("database/migrations")).unwrap();
        std::fs::write(root.join("database/migrations/0001_create.php"), MIGRATION).unwrap();
        let source = MemorySource::new();
        source.insert(
            root.join("vendor/laravel/Model.php"),
            "<?php\nnamespace Illuminate\\Database\\Eloquent;\nabstract class Model {}\n",
        );
        source.insert(
            root.join("vendor/laravel/Builder.php"),
            "<?php\nnamespace Illuminate\\Database\\Eloquent;\n/** @template TModel */\nclass Builder {\n  /** @return $this */\n  public function where($column, $value = null) { return $this; }\n  /** @return TModel|null */\n  public function first() {}\n}\n",
        );
        source.insert(
            root.join("vendor/laravel/Relations.php"),
            "<?php\nnamespace Illuminate\\Database\\Eloquent\\Relations;\nabstract class Relation {}\nclass HasMany extends Relation {}\nclass BelongsTo extends Relation {}\n",
        );
        source.insert(
            root.join("vendor/laravel/Attribute.php"),
            "<?php\nnamespace Illuminate\\Database\\Eloquent\\Casts;\n/** @template TGet @template TSet */\nclass Attribute {}\n",
        );
        source.insert(
            root.join("app/Models/User.php"),
            r#"<?php
namespace App\Models;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\HasMany;
use Illuminate\Database\Eloquent\Casts\Attribute;
class User extends Model {
    protected function casts(): array {
        return ['email_verified_at' => 'datetime', 'is_admin' => 'boolean', 'role' => Role::class];
    }
    public function posts(): HasMany { return $this->hasMany(Post::class); }
    public function getDisplayNameAttribute(): string { return $this->name; }
    /** @return Attribute<string, never> */
    protected function initials(): Attribute { return Attribute::get(fn () => ''); }
    public function scopeAdmins($query, bool $strict = true) { return $query->where('is_admin', true); }
}
"#,
        );
        source.insert(
            root.join("app/Models/Post.php"),
            r#"<?php
namespace App\Models;
use Illuminate\Database\Eloquent\Model;
class Post extends Model {
    public function author() { return $this->belongsTo(User::class, 'user_id'); }
}
"#,
        );
        let db = PhpDb::new(Arc::new(source));
        db.add_extension(Arc::new(Eloquent::new(root)));
        (dir, db)
    }

    #[test]
    fn models_get_columns_casts_accessors_relations_and_scopes() {
        let (dir, db) = app();
        let user = PhpType::named("App\\Models\\User");
        let members = members_of(&db, &user);
        let ty = |name: &str| {
            members
                .iter()
                .find(|m| {
                    m.name == name
                        && (m.kind == crate::php::db::MemberKind::Property
                            || name.starts_with("where")
                            || name == "admins")
                })
                .map(|m| format!("{:?}", m.ty))
                .unwrap_or_else(|| "missing".into())
        };
        assert_eq!(ty("name"), "String");
        assert_eq!(ty("is_admin"), "Bool");
        assert!(ty("email_verified_at").contains("Carbon"));
        assert!(ty("role").contains("App\\\\Models\\\\Role"));
        assert!(ty("posts").contains("Collection") && ty("posts").contains("Post"));
        assert_eq!(ty("display_name"), "String");
        assert_eq!(ty("initials"), "String");
        assert!(ty("admins").contains("Builder"));
        assert!(ty("whereEmail").contains("Builder"));
        // The column's declaration is the migration.
        let name = members.iter().find(|m| m.name == "name").unwrap();
        assert!(name.location.path.ends_with("0001_create.php"));
        // A relation without a declared type: from `$this->belongsTo(User::class)`.
        let post = members_of(&db, &PhpType::named("App\\Models\\Post"));
        let author = post
            .iter()
            .find(|m| m.name == "author" && m.kind == crate::php::db::MemberKind::Property)
            .unwrap();
        assert!(format!("{:?}", author.ty).contains("App\\\\Models\\\\User"));
        assert!(post.iter().any(|m| m.name == "headline"));
        drop(dir);
    }

    #[test]
    fn static_forwarding_types_queries() {
        let (dir, db) = app();
        let path = dir.path().join("app/Http/C.php");
        let src = "<?php\nuse App\\Models\\User;\n$q = User::where('name', 'x');\n$u = $q->first();\n$f = User::find(1);\n$a = User::admins();\n";
        db.set_overlay(&path, src);
        let at = |needle: &str| {
            type_at(
                &db,
                &path,
                rustphp_core::TextSize::new(src.find(needle).unwrap() as u32),
            )
        };
        let q = format!("{:?}", at("$q =").unwrap());
        assert!(
            q.contains("Builder") && q.contains("App\\\\Models\\\\User"),
            "{q}"
        );
        let u = format!("{:?}", at("$u =").unwrap());
        assert!(u.contains("App\\\\Models\\\\User"), "{u}");
        let f = format!("{:?}", at("$f =").unwrap());
        assert!(f.contains("App\\\\Models\\\\User"), "{f}");
        let a = format!("{:?}", at("$a =").unwrap());
        assert!(a.contains("Builder"), "{a}");
        // Column names of a model.
        let eloquent = Eloquent::new(dir.path());
        let names: Vec<_> = eloquent
            .column_names(&db, "App\\Models\\User")
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert!(names.contains(&"email".to_string()));
    }

    #[test]
    fn reads_the_real_skeleton() {
        let root = Path::new("/tmp/rustpy-work/tmp/p4idx/laravel");
        if !root.join("database/migrations").is_dir() {
            return;
        }
        let schema = Schema::load(root);
        let users: Vec<_> = schema.tables["users"]
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(
            users,
            [
                "id",
                "name",
                "email",
                "email_verified_at",
                "password",
                "remember_token",
                "created_at",
                "updated_at"
            ]
        );
        assert!(schema.tables.contains_key("jobs"));
    }
}

#[cfg(test)]
mod real_tests {
    use super::*;
    use crate::php::db::MemorySource;
    use crate::php::type_at;

    #[test]
    fn types_queries_of_the_real_skeleton() {
        let root = Path::new("/tmp/rustpy-work/tmp/p4idx/laravel");
        let framework = root.join("vendor/laravel/framework/src/Illuminate");
        if !framework.is_dir() {
            return;
        }
        let source = MemorySource::new();
        source.insert_dir(&framework.join("Database/Eloquent"));
        source.insert_dir(&framework.join("Database/Concerns"));
        source.insert_dir(&framework.join("Foundation/Auth"));
        source.insert_dir(&root.join("app/Models"));
        let db = PhpDb::new(Arc::new(source));
        db.add_extension(Arc::new(Eloquent::new(root)));
        let path = Path::new("/app/Demo.php");
        let src = "<?php\nuse App\\Models\\User;\n$q = User::where('email', 'x');\n$user = $q->first();\n$f = User::find(1);\n";
        db.set_overlay(path, src);
        let at = |needle: &str| {
            format!(
                "{:?}",
                type_at(
                    &db,
                    path,
                    rustphp_core::TextSize::new(src.find(needle).unwrap() as u32)
                )
            )
        };
        let user = db.class("App\\Models\\User").unwrap();
        assert!(
            user.method("where").is_some(),
            "augmented: {:?}",
            user.methods.iter().map(|m| &m.name).collect::<Vec<_>>()
        );
        let w = crate::php::db::PhpDb::member(
            &db,
            &PhpType::named("App\\Models\\User"),
            crate::php::db::MemberKind::Method,
            "where",
        )
        .unwrap();
        assert!(
            format!("{:?}", w.ty).contains("User"),
            "member ty {:?} from {}",
            w.ty,
            w.class.fqn
        );
        assert!(
            at("$q =").contains("App\\\\Models\\\\User"),
            "{} / where: {} / User: {} / {}",
            at("$q ="),
            at("where("),
            at("User::"),
            at("'email'")
        );
        assert!(
            at("$f =").contains("App\\\\Models\\\\User"),
            "{}",
            at("$f =")
        );
        assert!(
            at("$user =").contains("App\\\\Models\\\\User"),
            "{}",
            at("$user =")
        );
    }
}

#[cfg(test)]
#[path = "eloquent_tests.rs"]
mod completion_tests;
