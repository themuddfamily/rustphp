//! Doctrine ORM in the semantic model (roadmap "Doctrine ORM"): entity
//! mappings from PHP attributes (`#[ORM\Entity]`, `#[ORM\Column]`, …),
//! docblock annotations (`@ORM\Column`) and XML mapping files; repository
//! typing (`$em->getRepository(User::class)` → the entity's repository,
//! `find()` → `?User`, `findBy()` → `list<User>`, magic `findByEmail()`);
//! `EntityManager::find()`; field names for `findBy([...])` keys and
//! QueryBuilder/DQL `alias.field` completion.

pub mod dql;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use rustc_hash::FxHashMap;
use rustphp_core::TextRange;
use rustphp_syntax::php::PhpTokenKind as T;

use super::db::{Callee, PhpDb, PhpExtension};
use super::laravel::{Imports, Toks};
use super::model::{ClassInfo, ClassKind, Location, MethodInfo, ParamInfo, Visibility};
use super::types::PhpType;

pub const ENTITY_REPOSITORY: &str = "Doctrine\\ORM\\EntityRepository";
pub const SERVICE_REPOSITORY: &str =
    "Doctrine\\Bundle\\DoctrineBundle\\Repository\\ServiceEntityRepository";
const OBJECT_REPOSITORY: &str = "Doctrine\\Persistence\\ObjectRepository";
const OBJECT_MANAGER: &str = "Doctrine\\Persistence\\ObjectManager";
const ENTITY_MANAGER: &str = "Doctrine\\ORM\\EntityManagerInterface";
const MANAGER_REGISTRY: &str = "Doctrine\\Persistence\\ManagerRegistry";

/// A mapped field.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    /// The Doctrine type (`string`, `datetime_immutable`, …).
    pub column_type: String,
    pub nullable: bool,
    pub is_id: bool,
    pub range: TextRange,
}

/// A mapped association.
#[derive(Clone, Debug, PartialEq)]
pub struct Association {
    pub name: String,
    /// `ManyToOne`, `OneToMany`, `ManyToMany`, `OneToOne`.
    pub kind: String,
    pub target: Option<String>,
    pub range: TextRange,
}

/// A mapped entity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entity {
    pub class: String,
    pub table: Option<String>,
    pub repository: Option<String>,
    pub fields: Vec<Field>,
    pub associations: Vec<Association>,
    pub file: PathBuf,
}

impl Entity {
    /// Field and association names.
    pub fn property_names(&self) -> Vec<String> {
        self.fields
            .iter()
            .map(|f| f.name.clone())
            .chain(self.associations.iter().map(|a| a.name.clone()))
            .collect()
    }
}

/// The PHP type of a Doctrine column type.
pub fn php_type(column_type: &str) -> PhpType {
    let t = column_type
        .trim_start_matches("Types::")
        .to_ascii_lowercase();
    match t.as_str() {
        "integer" | "smallint" | "bigint" => PhpType::Int,
        "boolean" => PhpType::Bool,
        "float" | "smallfloat" => PhpType::Float,
        "string" | "text" | "guid" | "ascii_string" | "decimal" | "binary" | "blob" | "enum" => {
            PhpType::String
        }
        "json" | "simple_array" | "array" | "json_array" => PhpType::mixed_array(),
        "datetime_immutable" | "datetimetz_immutable" | "date_immutable" | "time_immutable" => {
            PhpType::named("DateTimeImmutable")
        }
        "datetime" | "datetimetz" | "date" | "time" | "datetime_mutable" | "date_mutable" => {
            PhpType::named("DateTime")
        }
        "dateinterval" => PhpType::named("DateInterval"),
        "uuid" | "ulid" => PhpType::named("Symfony\\Component\\Uid\\AbstractUid"),
        _ => PhpType::Mixed,
    }
}

/// Reads the attribute or annotation mapping of the entity classes in a
/// PHP file.
pub fn parse_entities(file: &Path, src: &str) -> Vec<Entity> {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let mut out = Vec::new();
    // Attributes: `#[ORM\Entity(repositoryClass: X::class)]` before `class`.
    let mut i = 0;
    while i < t.len() {
        if !t.is(i, T::Class) || !t.kind(i + 1).is_some_and(|k| k.is_name()) {
            i += 1;
            continue;
        }
        let name = t.text(i + 1).to_string();
        let class = if imports.namespace.is_empty() {
            name.clone()
        } else {
            format!("{}\\{name}", imports.namespace)
        };
        // Attributes and the docblock between the previous `;`/`}` and `class`.
        let head_start = (0..i)
            .rev()
            .find(|&k| matches!(t.kind(k), Some(T::Semicolon | T::RBrace | T::LBrace)))
            .map_or(0, |k| k + 1);
        let head_text = &src[previous_end(&t, head_start)..usize::from(t.range(i).start())];
        let attrs = attributes(&t, head_start, i, &imports);
        let class_annotations = annotations(head_text, &imports);
        let entity_attr = attrs
            .iter()
            .chain(&class_annotations)
            .find(|a| a.name.eq_ignore_ascii_case("Entity"));
        let Some(entity_attr) = entity_attr else {
            i += 2;
            continue;
        };
        let mut entity = Entity {
            class,
            repository: entity_attr.args.get("repositoryClass").cloned(),
            table: attrs
                .iter()
                .chain(&class_annotations)
                .find(|a| a.name.eq_ignore_ascii_case("Table"))
                .and_then(|a| a.args.get("name").cloned()),
            file: file.to_path_buf(),
            ..Default::default()
        };
        // The class body's properties.
        let Some(open) = (i..t.len()).find(|&k| t.is(k, T::LBrace)) else {
            break;
        };
        let close = t.close_of(open).unwrap_or(t.len());
        let mut member_start = open + 1;
        let mut k = open + 1;
        while k < close {
            match t.kind(k) {
                Some(T::Variable) => {
                    // A property declaration (not inside a method).
                    let attrs = attributes(&t, member_start, k, &imports);
                    let head =
                        &src[previous_end(&t, member_start)..usize::from(t.range(k).start())];
                    let mut all = attrs;
                    all.extend(annotations(head, &imports));
                    let name = t.text(k).trim_start_matches('$').to_string();
                    let range = t.range(k);
                    // The declared type (`?string`, `Collection`): for the column type default.
                    let declared = (member_start..k)
                        .rev()
                        .find(|&j| t.kind(j).is_some_and(|kind| kind.is_name()))
                        .map(|j| t.text(j).to_ascii_lowercase());
                    let nullable_decl = (member_start..k).any(|j| t.is(j, T::Question));
                    let is_id = all.iter().any(|a| a.name.eq_ignore_ascii_case("Id"));
                    if let Some(column) = all.iter().find(|a| a.name.eq_ignore_ascii_case("Column"))
                    {
                        let column_type = column
                            .args
                            .get("type")
                            .cloned()
                            .or_else(|| column.args.get("0").cloned())
                            .or_else(|| {
                                declared.as_deref().map(|d| {
                                    match d {
                                        "int" => "integer",
                                        "bool" => "boolean",
                                        "float" => "float",
                                        "array" => "json",
                                        "datetimeimmutable" => "datetime_immutable",
                                        "datetime" | "datetimeinterface" => "datetime",
                                        _ => "string",
                                    }
                                    .to_string()
                                })
                            })
                            .unwrap_or_else(|| "string".into());
                        entity.fields.push(Field {
                            name,
                            column_type,
                            nullable: column.args.get("nullable").is_some_and(|v| v == "true")
                                || nullable_decl,
                            is_id,
                            range,
                        });
                    } else if let Some(assoc) = all.iter().find(|a| {
                        ["ManyToOne", "OneToMany", "ManyToMany", "OneToOne"]
                            .iter()
                            .any(|k| a.name.eq_ignore_ascii_case(k))
                    }) {
                        entity.associations.push(Association {
                            name,
                            kind: assoc.name.clone(),
                            target: assoc
                                .args
                                .get("targetEntity")
                                .or_else(|| assoc.args.get("0"))
                                .cloned(),
                            range,
                        });
                    }
                    // Skip to the end of the declaration.
                    let end = (k..close)
                        .find(|&j| t.is(j, T::Semicolon) || t.is(j, T::Comma) || t.is(j, T::RParen))
                        .unwrap_or(close);
                    k = end;
                    member_start = end + 1;
                }
                Some(T::Function) => {
                    // Promoted constructor properties carry mappings too;
                    // other methods are skipped.
                    let is_constructor = t.is_name(k + 1, "__construct");
                    let Some(body) =
                        (k..close).find(|&j| t.is(j, T::LBrace) || t.is(j, T::Semicolon))
                    else {
                        break;
                    };
                    if is_constructor {
                        // Parameters: scan them as members.
                        member_start = k + 3;
                        k += 3;
                        continue;
                    }
                    let end = if t.is(body, T::LBrace) {
                        t.close_of(body).unwrap_or(close)
                    } else {
                        body
                    };
                    k = end + 1;
                    member_start = k;
                }
                Some(T::LBrace) => {
                    let end = t.close_of(k).unwrap_or(close);
                    k = end + 1;
                    member_start = k;
                }
                Some(T::Semicolon) => {
                    k += 1;
                    member_start = k;
                }
                _ => k += 1,
            }
        }
        out.push(entity);
        i = close;
    }
    out
}

/// The byte offset after the token before `at` (where the text between
/// tokens, comments included, starts).
fn previous_end(t: &Toks, at: usize) -> usize {
    if at == 0 || at > t.len() {
        return 0;
    }
    usize::from(t.range(at - 1).end())
}

/// An attribute or annotation: its short name and arguments (named, or
/// positional as `"0"`, `"1"`; class constants resolved, strings unquoted).
#[derive(Clone, Debug, PartialEq)]
struct Attr {
    name: String,
    args: BTreeMap<String, String>,
}

fn attributes(t: &Toks, start: usize, end: usize, imports: &Imports) -> Vec<Attr> {
    let mut out = Vec::new();
    let mut k = start;
    while k < end {
        if !t.is(k, T::Attribute) {
            k += 1;
            continue;
        }
        // `#[` … `]`: comma-separated attributes.
        let Some(close) = t.close_of_attribute(k) else {
            break;
        };
        let mut j = k + 1;
        while j < close {
            if t.kind(j).is_some_and(|kind| kind.is_name()) {
                let name = t.text(j).rsplit('\\').next().unwrap_or("").to_string();
                let mut args = BTreeMap::new();
                let mut next = j + 1;
                if t.is(j + 1, T::LParen) {
                    for (n, (s, e)) in t.args(j + 1).into_iter().enumerate() {
                        let (key, vs) = if t.is(s + 1, T::Colon) {
                            (t.text(s).to_string(), s + 2)
                        } else {
                            (n.to_string(), s)
                        };
                        if let Some(value) = value_of(t, vs, e, imports) {
                            args.insert(key, value);
                        }
                    }
                    next = t.close_of(j + 1).map_or(close, |c| c + 1);
                }
                out.push(Attr { name, args });
                j = next;
            } else {
                j += 1;
            }
        }
        k = close + 1;
    }
    out
}

fn value_of(t: &Toks, s: usize, e: usize, imports: &Imports) -> Option<String> {
    if let Some(class) = t.class_constant(s, e) {
        return Some(imports.resolve(class));
    }
    if e == s + 1 {
        if let Some((v, _)) = t.string(s) {
            return Some(v);
        }
        return Some(t.text(s).to_string());
    }
    // `Types::STRING`.
    if e == s + 3 && t.is(s + 1, T::DoubleColon) {
        return Some(format!("Types::{}", t.text(s + 2)));
    }
    None
}

/// `@ORM\Entity(repositoryClass="X")` style annotations in a docblock.
fn annotations(doc: &str, imports: &Imports) -> Vec<Attr> {
    let mut out = Vec::new();
    for (at, _) in doc.match_indices('@') {
        let rest = &doc[at + 1..];
        let name_end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '\\' || c == '_'))
            .unwrap_or(rest.len());
        let full = &rest[..name_end];
        if !full.contains('\\') && !full.starts_with("ORM") {
            continue;
        }
        let name = full.rsplit('\\').next().unwrap_or(full).to_string();
        let mut args = BTreeMap::new();
        if rest[name_end..].starts_with('(') {
            let body = &rest[name_end + 1..];
            let mut depth = 0i32;
            let end = body
                .char_indices()
                .find(|&(_, c)| {
                    match c {
                        '(' | '{' => depth += 1,
                        ')' | '}' if depth == 0 => return true,
                        ')' | '}' => depth -= 1,
                        _ => {}
                    }
                    false
                })
                .map_or(body.len(), |(i, _)| i);
            for (n, part) in body[..end].split(',').enumerate() {
                let part = part.trim().trim_start_matches('*').trim();
                let (key, value) = match part.split_once('=') {
                    Some((k, v)) => (k.trim().to_string(), v.trim()),
                    None => (n.to_string(), part),
                };
                let value = value.trim_matches('"').trim_matches('\'');
                let value = if key == "targetEntity" || key == "repositoryClass" {
                    let value = value.trim_end_matches("::class");
                    // Annotation strings with a namespace are fully qualified.
                    if value.contains('\\') && !value.ends_with("::class") {
                        value.trim_start_matches('\\').to_string()
                    } else {
                        imports.resolve(value)
                    }
                } else {
                    value.to_string()
                };
                args.insert(key, value);
            }
        }
        out.push(Attr { name, args });
    }
    out
}

impl Toks<'_> {
    /// The `]` closing the attribute group opened by the `#[` token at `open`.
    fn close_of_attribute(&self, open: usize) -> Option<usize> {
        let mut depth = 0i32;
        for k in open + 1..self.len() {
            match self.kind(k) {
                Some(T::LBracket) => depth += 1,
                Some(T::RBracket) => {
                    if depth == 0 {
                        return Some(k);
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
        None
    }
}

/// `<entity name="App\Entity\User" repository-class="…" table="users">`
/// mappings of a `*.orm.xml` file.
pub fn parse_xml_mapping(file: &Path, xml: &str) -> Vec<Entity> {
    fn attr(tag: &str, name: &str) -> Option<String> {
        let pat = format!("{name}=\"");
        let at = tag.find(&pat)? + pat.len();
        let end = tag[at..].find('"')?;
        Some(tag[at..at + end].to_string())
    }
    let mut out: Vec<Entity> = Vec::new();
    let mut offset = 0;
    while let Some(start) = xml[offset..].find('<') {
        let start = offset + start;
        let Some(end) = xml[start..].find('>') else {
            break;
        };
        let tag = &xml[start..start + end];
        offset = start + end + 1;
        let tag_name = tag[1..]
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let range = TextRange::new((start as u32).into(), ((start + end) as u32).into());
        match tag_name {
            "entity" | "mapped-superclass" => out.push(Entity {
                class: attr(tag, "name").unwrap_or_default(),
                table: attr(tag, "table"),
                repository: attr(tag, "repository-class"),
                file: file.to_path_buf(),
                ..Default::default()
            }),
            "field" | "id" => {
                if let (Some(entity), Some(name)) = (out.last_mut(), attr(tag, "name")) {
                    entity.fields.push(Field {
                        name,
                        column_type: attr(tag, "type").unwrap_or_else(|| "string".into()),
                        nullable: attr(tag, "nullable").as_deref() == Some("true"),
                        is_id: tag_name == "id",
                        range,
                    });
                }
            }
            "many-to-one" | "one-to-many" | "many-to-many" | "one-to-one" => {
                if let (Some(entity), Some(name)) = (out.last_mut(), attr(tag, "field")) {
                    let kind = match tag_name {
                        "many-to-one" => "ManyToOne",
                        "one-to-many" => "OneToMany",
                        "many-to-many" => "ManyToMany",
                        _ => "OneToOne",
                    };
                    entity.associations.push(Association {
                        name,
                        kind: kind.into(),
                        target: attr(tag, "target-entity"),
                        range,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// A file's mapped entities by content hash.
type ParsedFile = (u64, Arc<Vec<Entity>>);

/// The Doctrine extension of a project.
pub struct Doctrine {
    /// XML-mapped entities (by lower-case class).
    xml: BTreeMap<String, Entity>,
    /// Attribute/annotation mappings by file: (content hash, entities).
    cache: RwLock<FxHashMap<PathBuf, ParsedFile>>,
}

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl Doctrine {
    /// Reads the XML mappings of the project (`config/doctrine/*.orm.xml`
    /// and any `*.orm.xml` under `src/` or `config/`).
    pub fn new(root: &Path) -> Doctrine {
        let mut xml = BTreeMap::new();
        let mut stack = vec![root.join("config"), root.join("src")];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with(".orm.xml"))
                {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        for e in parse_xml_mapping(&path, &text) {
                            xml.insert(e.class.to_ascii_lowercase(), e);
                        }
                    }
                }
            }
        }
        Doctrine {
            xml,
            cache: RwLock::new(FxHashMap::default()),
        }
    }

    /// The mapping of entity class `fqn`.
    pub fn entity(&self, db: &PhpDb, fqn: &str) -> Option<Entity> {
        let fqn = fqn.trim_start_matches('\\');
        if let Some(e) = self.xml.get(&fqn.to_ascii_lowercase()) {
            return Some(e.clone());
        }
        let class = db.declared_class(fqn)?;
        let path = class.location.path.clone();
        let text = db.text(&path)?;
        let h = hash(&text);
        let cached = self
            .cache
            .read()
            .get(&path)
            .filter(|(ch, _)| *ch == h)
            .map(|(_, e)| e.clone());
        let entities = match cached {
            Some(e) => e,
            None => {
                let parsed = Arc::new(parse_entities(&path, &text));
                self.cache.write().insert(path, (h, parsed.clone()));
                parsed
            }
        };
        entities
            .iter()
            .find(|e| e.class.eq_ignore_ascii_case(&class.fqn))
            .cloned()
    }

    /// Bounded mapped entity candidates; no disk walk or project execution.
    pub fn entity_names(&self, db: &PhpDb, prefix: &str) -> Vec<String> {
        let prefix = prefix.trim_start_matches('\\');
        let mut names: Vec<_> = self.xml.values().map(|e| e.class.clone()).collect();
        for symbol in db.source().symbols("", 2048) {
            if symbol
                .fqn
                .to_ascii_lowercase()
                .starts_with(&prefix.to_ascii_lowercase())
                && self.entity(db, &symbol.fqn).is_some()
            {
                names.push(symbol.fqn);
            }
        }
        names.retain(|n| {
            n.to_ascii_lowercase()
                .starts_with(&prefix.to_ascii_lowercase())
        });
        names.sort();
        names.dedup();
        names.truncate(256);
        names
    }
    /// Only ORM managers expose DQL createQuery (DBAL SQL is a different language).
    pub fn is_query_manager(db: &PhpDb, receiver: &PhpType) -> bool {
        let classes = receiver.class_names();
        !classes.is_empty()
            && classes.iter().all(|class| {
                [ENTITY_MANAGER, "Doctrine\\ORM\\EntityManager"]
                    .iter()
                    .any(|base| class.eq_ignore_ascii_case(base) || db.is_subclass(class, base))
            })
    }

    /// The entity a repository type manages: its `T` (generics through the
    /// hierarchy), else the entity naming it as `repositoryClass` among
    /// classes referenced in its constructor (`parent::__construct($registry, User::class)`).
    pub fn repository_entity(&self, db: &PhpDb, receiver: &PhpType) -> Option<String> {
        for (class, bindings) in db.hierarchy(receiver) {
            if [ENTITY_REPOSITORY, SERVICE_REPOSITORY, OBJECT_REPOSITORY]
                .iter()
                .any(|r| class.fqn.eq_ignore_ascii_case(r))
            {
                if let Some((_, t)) = bindings.first() {
                    if let Some(name) = t.class_names().first() {
                        if !name.eq_ignore_ascii_case("object") {
                            return Some(name.to_string());
                        }
                    }
                }
            }
        }
        // `parent::__construct($registry, User::class)` in a custom repository.
        let class = receiver.class_names().first()?.to_string();
        let info = db.declared_class(&class)?;
        let text = db.text(&info.location.path)?;
        let t = Toks::new(&text);
        let imports = Imports::of(&t);
        (0..t.len())
            .filter(|&i| t.is_name(i, "__construct") && t.is(i + 1, T::LParen))
            .filter_map(|i| {
                t.args(i + 1)
                    .iter()
                    .find_map(|&(s, e)| t.class_constant(s, e).map(|c| imports.resolve(c)))
            })
            .find(|c| self.entity(db, c).is_some())
    }

    fn is_repository(db: &PhpDb, class: &str) -> bool {
        [ENTITY_REPOSITORY, SERVICE_REPOSITORY, OBJECT_REPOSITORY]
            .iter()
            .any(|r| class.eq_ignore_ascii_case(r) || db.is_subclass(class, r))
    }

    fn is_manager(db: &PhpDb, class: &str) -> bool {
        [ENTITY_MANAGER, OBJECT_MANAGER, MANAGER_REGISTRY]
            .iter()
            .any(|r| class.eq_ignore_ascii_case(r) || db.is_subclass(class, r))
    }

    /// The repository type of an entity class.
    fn repository_type(&self, db: &PhpDb, entity: &str) -> PhpType {
        match self.entity(db, entity).and_then(|e| e.repository) {
            Some(repo) => PhpType::named(repo),
            None => PhpType::Named {
                fqn: ENTITY_REPOSITORY.into(),
                args: vec![PhpType::named(entity)],
            },
        }
    }
}

fn class_string(arg: Option<&PhpType>, literal: Option<&str>) -> Option<String> {
    match arg {
        Some(PhpType::ClassString(Some(t))) => t.class_names().first().map(|s| s.to_string()),
        _ => literal
            .filter(|l| l.contains('\\'))
            .map(|l| l.trim_start_matches('\\').to_string()),
    }
}

impl PhpExtension for Doctrine {
    fn call_type(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
    ) -> Option<PhpType> {
        let Callee::Method { receiver, name } = callee else {
            return None;
        };
        let class = receiver.class_names().first()?.to_string();
        let name = name.to_ascii_lowercase();
        if Self::is_manager(db, &class) {
            let entity = class_string(args.first(), literal)?;
            return match name.as_str() {
                "getrepository" => Some(self.repository_type(db, &entity)),
                "find" | "getreference" => Some(PhpType::nullable(PhpType::named(entity))),
                _ => None,
            };
        }
        if !Self::is_repository(db, &class) {
            return None;
        }
        let entity = PhpType::named(self.repository_entity(db, receiver)?);
        let list = || PhpType::array(PhpType::Int, entity.clone());
        Some(match name.as_str() {
            "find" | "findoneby" => PhpType::nullable(entity.clone()),
            "findby" | "findall" => list(),
            "count" => PhpType::Int,
            _ if name.starts_with("findoneby") => PhpType::nullable(entity.clone()),
            _ if name.starts_with("findby") => list(),
            _ if name.starts_with("countby") => PhpType::Int,
            _ => return None,
        })
    }

    /// Repositories get `findByField()` / `findOneByField()` /
    /// `countByField()` for the entity's fields.
    fn augment_class(&self, db: &PhpDb, class: &ClassInfo) -> Option<ClassInfo> {
        if class.kind != ClassKind::Class
            || class
                .location
                .path
                .components()
                .any(|c| c.as_os_str() == "vendor")
            || !Self::is_repository(db, &class.fqn)
        {
            return None;
        }
        let entity_class = self.repository_entity(db, &PhpType::named(class.fqn.clone()))?;
        let entity = self.entity(db, &entity_class)?;
        let mut out = class.clone();
        let entity_ty = PhpType::named(entity_class);
        for field in entity.property_names() {
            let studly = {
                let mut c = field.chars();
                c.next()
                    .map(|f| f.to_uppercase().chain(c).collect::<String>())
                    .unwrap_or_default()
            };
            for (prefix, ty) in [
                ("findBy", PhpType::array(PhpType::Int, entity_ty.clone())),
                ("findOneBy", PhpType::nullable(entity_ty.clone())),
                ("countBy", PhpType::Int),
            ] {
                let name = format!("{prefix}{studly}");
                if out.method(&name).is_some() {
                    continue;
                }
                out.methods.push(MethodInfo {
                    name,
                    location: Location {
                        path: entity.file.clone(),
                        range: TextRange::default(),
                    },
                    visibility: Visibility::Public,
                    is_static: false,
                    is_abstract: false,
                    is_final: false,
                    params: vec![ParamInfo {
                        name: "value".into(),
                        ty: PhpType::Mixed,
                        has_default: false,
                        default: None,
                        variadic: false,
                        by_ref: false,
                        promoted: false,
                    }],
                    return_type: ty.clone(),
                    declared_return: Some(ty),
                    templates: Vec::new(),
                    magic: true,
                    deprecated: false,
                    by_ref: false,
                    description: format!("Magic finder on {}::${field}", entity.class),
                    throws: Vec::new(),
                });
            }
        }
        Some(out)
    }
}

/// Repository methods whose first argument is a criteria array of fields.
pub const CRITERIA_METHODS: &[&str] = &["findby", "findoneby", "count"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use crate::php::{members_of, type_at};

    const USER: &str = r#"<?php
namespace App\Entity;

use App\Repository\UserRepository;
use Doctrine\DBAL\Types\Types;
use Doctrine\ORM\Mapping as ORM;

#[ORM\Entity(repositoryClass: UserRepository::class)]
#[ORM\Table(name: 'app_user')]
class User
{
    #[ORM\Id]
    #[ORM\GeneratedValue]
    #[ORM\Column]
    private ?int $id = null;

    #[ORM\Column(length: 180, unique: true)]
    private string $email;

    #[ORM\Column(type: Types::DATETIME_IMMUTABLE, nullable: true)]
    private ?\DateTimeImmutable $lastLogin = null;

    #[ORM\ManyToOne(targetEntity: Team::class, inversedBy: 'members')]
    private ?Team $team = null;

    public function getEmail(): string { return $this->email; }
}
"#;

    const POST: &str = r#"<?php
namespace App\Entity;

use Doctrine\ORM\Mapping as ORM;

/**
 * @ORM\Entity(repositoryClass="App\Repository\PostRepository")
 * @ORM\Table(name="posts")
 */
class Post
{
    /** @ORM\Id @ORM\Column(type="integer") */
    private $id;
    /** @ORM\Column(type="string", nullable=true) */
    private $title;
    /** @ORM\ManyToOne(targetEntity="User") */
    private $author;
}
"#;

    #[test]
    fn reads_attribute_annotation_and_xml_mappings() {
        let user = &parse_entities(Path::new("/s/User.php"), USER)[0];
        assert_eq!(user.class, "App\\Entity\\User");
        assert_eq!(
            user.repository.as_deref(),
            Some("App\\Repository\\UserRepository")
        );
        assert_eq!(user.table.as_deref(), Some("app_user"));
        let fields: Vec<_> = user
            .fields
            .iter()
            .map(|f| {
                format!(
                    "{}:{}{}{}",
                    f.name,
                    f.column_type,
                    if f.nullable { "?" } else { "" },
                    if f.is_id { " id" } else { "" }
                )
            })
            .collect();
        assert_eq!(
            fields,
            [
                "id:integer? id",
                "email:string",
                "lastLogin:Types::DATETIME_IMMUTABLE?"
            ]
        );
        assert_eq!(
            user.associations[0].target.as_deref(),
            Some("App\\Entity\\Team")
        );
        let post = &parse_entities(Path::new("/s/Post.php"), POST)[0];
        assert_eq!(
            post.repository.as_deref(),
            Some("App\\Repository\\PostRepository")
        );
        assert_eq!(post.table.as_deref(), Some("posts"));
        assert_eq!(post.property_names(), ["id", "title", "author"]);
        assert!(post.fields[1].nullable);
        let xml = r#"<doctrine-mapping>
  <entity name="App\Domain\Order" table="orders" repository-class="App\Infra\OrderRepository">
    <id name="id" type="integer"/>
    <field name="total" type="decimal" nullable="true"/>
    <many-to-one field="customer" target-entity="App\Domain\Customer"/>
  </entity>
</doctrine-mapping>"#;
        let order = &parse_xml_mapping(Path::new("/c/Order.orm.xml"), xml)[0];
        assert_eq!(order.class, "App\\Domain\\Order");
        assert_eq!(order.property_names(), ["id", "total", "customer"]);
        assert_eq!(
            php_type("Types::DATETIME_IMMUTABLE"),
            PhpType::named("DateTimeImmutable")
        );
    }

    #[test]
    fn types_repositories_and_finders() {
        let source = MemorySource::new();
        source.insert("/src/Entity/User.php", USER);
        source.insert(
            "/vendor/doctrine/orm/EntityRepository.php",
            "<?php\nnamespace Doctrine\\ORM;\n/** @template T of object */\nclass EntityRepository {\n  /** @return object|null */\n  public function find(mixed $id): object|null {}\n  public function findBy(array $criteria): array {}\n}\ninterface EntityManagerInterface {\n  /** @template T of object\n   * @param class-string<T> $className\n   * @return EntityRepository<T> */\n  public function getRepository(string $className): EntityRepository;\n}\n",
        );
        source.insert(
            "/src/Repository/UserRepository.php",
            "<?php\nnamespace App\\Repository;\nuse App\\Entity\\User;\nuse Doctrine\\ORM\\EntityRepository;\n/** @extends EntityRepository<User> */\nclass UserRepository extends EntityRepository {}\n",
        );
        let db = PhpDb::new(Arc::new(source));
        db.add_extension(Arc::new(Doctrine::new(Path::new("/nonexistent"))));
        let path = Path::new("/src/Service/S.php");
        let src = "<?php\nuse App\\Entity\\User;\nuse Doctrine\\ORM\\EntityManagerInterface;\nfunction f(EntityManagerInterface $em) {\n  $repo = $em->getRepository(User::class);\n  $one = $repo->find(1);\n  $all = $repo->findBy(['email' => 'x']);\n  $magic = $repo->findOneByEmail('x');\n  $u = $em->find(User::class, 1);\n}\n";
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
        assert!(
            at("$repo =").contains("App\\\\Repository\\\\UserRepository"),
            "{}",
            at("$repo =")
        );
        assert!(
            at("$one =").contains("App\\\\Entity\\\\User"),
            "{}",
            at("$one =")
        );
        assert!(
            at("$all =").contains("Array") && at("$all =").contains("User"),
            "{}",
            at("$all =")
        );
        assert!(
            at("$magic =").contains("App\\\\Entity\\\\User"),
            "{}",
            at("$magic =")
        );
        assert!(
            at("$u =").contains("App\\\\Entity\\\\User"),
            "{}",
            at("$u =")
        );
        let repo = members_of(&db, &PhpType::named("App\\Repository\\UserRepository"));
        assert!(repo.iter().any(|m| m.name == "findOneByEmail"));
        assert!(repo.iter().any(|m| m.name == "findByTeam"));
    }

    #[test]
    fn reads_the_real_orm_package() {
        let root = Path::new("/tmp/rustpy-work/tmp/p5-orm-doctrine");
        let orm = root.join("vendor/doctrine/orm/src/Mapping/Entity.php");
        if !orm.is_file() {
            return;
        }
        let source = MemorySource::new();
        source.insert_dir(&root.join("vendor/doctrine/orm/src"));
        source.insert("/src/Entity/User.php", USER);
        let db = PhpDb::new(Arc::new(source));
        db.add_extension(Arc::new(Doctrine::new(root)));
        let path = Path::new("/src/S.php");
        let src = "<?php\nuse App\\Entity\\User;\nuse Doctrine\\ORM\\EntityManagerInterface;\nfunction f(EntityManagerInterface $em) {\n  $one = $em->getRepository(\\Doctrine\\ORM\\EntityRepository::class)->find(1);\n  $u = $em->find(User::class, 1);\n}\n";
        db.set_overlay(path, src);
        let t = type_at(
            &db,
            path,
            rustphp_core::TextSize::new(src.find("$u =").unwrap() as u32),
        );
        assert!(format!("{t:?}").contains("App\\\\Entity\\\\User"), "{t:?}");
    }
}
