//! The PHP semantic database: where declarations live, cached per-file
//! models and parses, and member lookup through the class hierarchy
//! (parents, traits, interfaces, `@mixin`, `@property`/`@method`), with
//! `static`/`self` and generic template arguments resolved for the receiver.
//!
//! Declarations are found through a [`PhpSource`]: the project index
//! (`rustphp_index::php`, with the bundled PHP runtime stubs) in the IDE, or an
//! in-memory set of files ([`MemorySource`]) in tests and tools. Open editor
//! buffers override files on disk ([`PhpDb::set_overlay`]).

use rustphp_syntax::php::PhpSyntaxNode;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use rustc_hash::{FxHashMap, FxHasher};
use rustphp_syntax::php::reparse::reparse_text;
use rustphp_syntax::php::{parse, PhpParse};

use super::lru::LruMap;
use super::model::{
    self, ClassInfo, ClassKind, ConstInfo, FileModel, FunctionInfo, Location, MethodInfo,
    Visibility,
};
use super::phpdoc::bind_template_arguments;
use super::types::PhpType;

#[path = "db_intersections.rs"]
mod intersections;

#[path = "db_dependent.rs"]
mod dependent;
#[path = "db_generics.rs"]
mod generics;
#[path = "db_namespaces.rs"]
mod namespaces;
pub use namespaces::NamespaceFiles;

/// Where declarations live and what files contain.
pub trait PhpSource: Send + Sync {
    /// Exact indexed provenance of a declaration file. None carries no
    /// runtime-stub claim; callers must not infer it from names or paths.
    fn origin(&self, _path: &Path) -> Option<SymbolScope> {
        None
    }

    /// The project's PHP language level `(major, minor)`, which selects the
    /// version-dependent PHP runtime stubs signatures; `None`: the newest.
    fn language_level(&self) -> Option<(u8, u8)> {
        None
    }

    /// Files declaring the class-like `fqn` (best first).
    fn class_files(&self, fqn: &str) -> Vec<PathBuf>;
    fn function_files(&self, fqn: &str) -> Vec<PathBuf>;
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf>;
    /// Namespace/descendant evidence, if known. Only complete inventories
    /// prove absence; custom sources default to unknown.
    fn namespace_files(&self, _namespace: &str) -> Option<NamespaceFiles> {
        None
    }

    /// The text of a file.
    fn read(&self, path: &Path) -> Option<Arc<str>>;
    /// Whether [`PhpSource::read`] reads the file system (texts are then
    /// cached by file stamp).
    fn reads_disk(&self) -> bool {
        false
    }
    /// Global declarations (class-likes, functions, constants) whose short
    /// name starts with `first` (case-insensitive; every one when empty),
    /// one per FQN, best scope first, at most `limit`: completion candidates.
    fn symbols(&self, _first: &str, _limit: usize) -> Vec<SymbolEntry> {
        Vec::new()
    }
    /// Class-likes declaring `fqn` as a direct supertype.
    fn direct_subtypes(&self, _fqn: &str) -> Vec<String> {
        Vec::new()
    }
    /// The `.rustphp.meta.php` files (see [`super::meta`]).
    fn meta_files(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Changes whenever the source's files or declarations change, so a
    /// [`PhpDb`] can drop its memoised lookups. Immutable snapshots (the
    /// project index) keep `0`.
    fn revision(&self) -> u64 {
        0
    }
}

/// A source for an untrusted project: everything of `0` except its
/// `.rustphp.meta.php` files, whose directives must not steer code insight
/// before the project is trusted (roadmap "PHP trust rules").
pub struct WithoutMeta(pub Arc<dyn PhpSource>);

impl PhpSource for WithoutMeta {
    fn origin(&self, path: &Path) -> Option<SymbolScope> {
        self.0.origin(path)
    }
    fn namespace_files(&self, namespace: &str) -> Option<NamespaceFiles> {
        self.0.namespace_files(namespace)
    }
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.0.class_files(fqn)
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.0.function_files(fqn)
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.0.constant_files(fqn)
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        self.0.read(path)
    }
    fn symbols(&self, first: &str, limit: usize) -> Vec<SymbolEntry> {
        self.0.symbols(first, limit)
    }
    fn direct_subtypes(&self, fqn: &str) -> Vec<String> {
        self.0.direct_subtypes(fqn)
    }
    fn meta_files(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn revision(&self) -> u64 {
        self.0.revision()
    }
}

/// A kind of global declaration.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Class,
    Interface,
    Trait,
    Enum,
    Function,
    Constant,
}

impl SymbolKind {
    pub fn is_class_like(self) -> bool {
        !matches!(self, SymbolKind::Function | SymbolKind::Constant)
    }
}

/// Where a declaration comes from (completion shows library declarations
/// on the second invocation).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SymbolScope {
    Project,
    /// Composer packages, the include path, Phar archives.
    Library,
    /// The runtime stubs (core and extensions).
    Runtime,
}

/// A global declaration found by [`PhpSource::symbols`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolEntry {
    pub kind: SymbolKind,
    /// Without a leading `\`.
    pub fqn: String,
    pub scope: SymbolScope,
    pub deprecated: bool,
}

impl SymbolEntry {
    /// The short name (after the last `\\`).
    pub fn name(&self) -> &str {
        self.fqn.rsplit('\\').next().unwrap_or(&self.fqn)
    }
    /// The namespace (`` for the global one).
    pub fn namespace(&self) -> &str {
        self.fqn.rsplit_once('\\').map_or("", |(ns, _)| ns)
    }
}

fn first_matches(name: &str, first: &str) -> bool {
    first.is_empty()
        || name
            .get(..first.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(first))
}

/// Files held in memory, indexed by parsing them.
#[derive(Default)]
pub struct MemorySource {
    namespaces: RwLock<namespaces::Inventory>,
    files: RwLock<FxHashMap<PathBuf, Arc<str>>>,
    classes: RwLock<FxHashMap<String, Vec<PathBuf>>>,
    functions: RwLock<FxHashMap<String, Vec<PathBuf>>>,
    constants: RwLock<FxHashMap<String, Vec<PathBuf>>>,
    /// Bumped by every insertion (databases drop their memoised lookups).
    revision: std::sync::atomic::AtomicU64,
    /// The PHP language level reported by [`PhpSource::language_level`].
    language_level: RwLock<Option<(u8, u8)>>,
}

impl MemorySource {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the PHP language level `(major, minor)` (stub signature variants).
    pub fn set_language_level(&self, level: Option<(u8, u8)>) {
        *self.language_level.write() = level;
    }

    /// Adds (or replaces) a file and indexes its declarations.
    pub fn insert(&self, path: impl Into<PathBuf>, text: &str) {
        let path = path.into();
        let parse = parse(text);
        let model = model::build(&path, &parse.syntax_node());
        let mut classes = self.classes.write();
        let mut functions = self.functions.write();
        let mut constants = self.constants.write();
        for list in [&mut *classes, &mut *functions, &mut *constants] {
            for paths in list.values_mut() {
                paths.retain(|p| *p != path);
            }
        }
        for c in &model.classes {
            classes
                .entry(c.fqn.to_ascii_lowercase())
                .or_default()
                .push(path.clone());
        }
        for f in &model.functions {
            functions
                .entry(f.fqn.to_ascii_lowercase())
                .or_default()
                .push(path.clone());
        }
        for c in &model.constants {
            constants
                .entry(c.fqn.clone())
                .or_default()
                .push(path.clone());
        }
        self.namespaces.write().replace(
            path.clone(),
            namespaces::Facts::from_root(&parse.syntax_node(), parse.errors().is_empty()),
        );
        self.files.write().insert(path, Arc::from(text));
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Adds every `.php` file under `dir` (sorted, for stable results).
    pub fn insert_dir(&self, dir: &Path) {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|e| e == "php") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(dir, &mut files);
        for f in files {
            if let Ok(text) = std::fs::read_to_string(&f) {
                self.insert(f, &text);
            }
        }
    }
}

impl PhpSource for MemorySource {
    fn language_level(&self) -> Option<(u8, u8)> {
        *self.language_level.read()
    }

    fn namespace_files(&self, namespace: &str) -> Option<NamespaceFiles> {
        Some(self.namespaces.read().files(namespace))
    }
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.classes
            .read()
            .get(&fqn.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default()
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.functions
            .read()
            .get(&fqn.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default()
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.constants.read().get(fqn).cloned().unwrap_or_default()
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        self.files.read().get(path).cloned()
    }
    fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn meta_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self
            .files
            .read()
            .keys()
            .filter(|p| super::meta::is_meta_file(p))
            .cloned()
            .collect();
        files.sort();
        files
    }
    fn symbols(&self, first: &str, limit: usize) -> Vec<SymbolEntry> {
        let mut out: Vec<SymbolEntry> = Vec::new();
        let mut files: Vec<(PathBuf, Arc<str>)> = self
            .files
            .read()
            .iter()
            .map(|(p, t)| (p.clone(), t.clone()))
            .collect();
        files.sort();
        for (path, text) in files {
            let model = model::build(&path, &parse(&text).syntax_node());
            let scope = if path.components().any(|c| c.as_os_str() == "vendor") {
                SymbolScope::Library
            } else if path.components().any(|c| c.as_os_str() == "stubs") {
                SymbolScope::Runtime
            } else {
                SymbolScope::Project
            };
            let entries = model
                .classes
                .iter()
                .map(|c| {
                    let kind = match c.kind {
                        model::ClassKind::Class => SymbolKind::Class,
                        model::ClassKind::Interface => SymbolKind::Interface,
                        model::ClassKind::Trait => SymbolKind::Trait,
                        model::ClassKind::Enum => SymbolKind::Enum,
                    };
                    (kind, c.fqn.clone(), c.deprecated)
                })
                .chain(
                    model
                        .functions
                        .iter()
                        .map(|f| (SymbolKind::Function, f.fqn.clone(), f.deprecated)),
                )
                .chain(
                    model
                        .constants
                        .iter()
                        .map(|c| (SymbolKind::Constant, c.fqn.clone(), false)),
                );
            for (kind, fqn, deprecated) in entries {
                let entry = SymbolEntry {
                    kind,
                    fqn,
                    scope,
                    deprecated,
                };
                if first_matches(entry.name(), first)
                    && !out
                        .iter()
                        .any(|e| e.kind == entry.kind && e.fqn.eq_ignore_ascii_case(&entry.fqn))
                {
                    out.push(entry);
                }
            }
        }
        out.sort_by_key(|e| e.scope);
        out.truncate(limit);
        out
    }
    fn direct_subtypes(&self, fqn: &str) -> Vec<String> {
        let files: Vec<(PathBuf, Arc<str>)> = self
            .files
            .read()
            .iter()
            .map(|(p, t)| (p.clone(), t.clone()))
            .collect();
        let mut out = Vec::new();
        for (path, text) in files {
            let model = model::build(&path, &parse(&text).syntax_node());
            for c in &model.classes {
                if c.parent
                    .iter()
                    .chain(&c.interfaces)
                    .any(|s| s.eq_ignore_ascii_case(fqn))
                {
                    out.push(c.fqn.clone());
                }
            }
        }
        out.sort();
        out
    }
}

/// A member found on a type: where it is declared and its type for the
/// receiver.
#[derive(Clone, Debug, PartialEq)]
pub struct MemberRef {
    pub kind: MemberKind,
    pub name: String,
    /// The declaring class (or trait/interface/mixin).
    pub class: Arc<ClassInfo>,
    /// Method return type, property type or constant type, resolved for
    /// the receiver (`static` → receiver, templates → arguments).
    pub ty: PhpType,
    pub is_static: bool,
    pub visibility: Visibility,
    pub location: Location,
    /// From `@method` / `@property` (or `@mixin`).
    pub magic: bool,
    /// The method (for parameters and docs).
    pub method: Option<MethodInfo>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MemberKind {
    Method,
    Property,
    Constant,
    EnumCase,
}

/// Structural fields have no physical declaration. Keep a distinct synthetic
/// owner so callers never confuse them with real stdClass members.
fn structural_members(ty: &PhpType) -> Vec<MemberRef> {
    static OWNER: std::sync::OnceLock<Arc<ClassInfo>> = std::sync::OnceLock::new();
    let fields = ty.object_fields();
    if fields.is_empty() {
        return Vec::new();
    }
    let owner = OWNER.get_or_init(|| {
        Arc::new(ClassInfo {
            fqn: "{object-shape}".into(),
            name: "object".into(),
            kind: ClassKind::Class,
            location: Location {
                path: PathBuf::new(),
                range: rustphp_core::TextRange::empty(rustphp_core::TextSize::new(0)),
            },
            is_abstract: false,
            is_final: false,
            is_readonly: false,
            parent: None,
            interfaces: Vec::new(),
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
        })
    });
    fields
        .into_iter()
        .map(|(name, ty, optional)| MemberRef {
            kind: MemberKind::Property,
            name,
            class: owner.clone(),
            ty: if optional { PhpType::nullable(ty) } else { ty },
            is_static: false,
            visibility: Visibility::Public,
            location: owner.location.clone(),
            magic: true,
            method: None,
        })
        .collect()
}

/// Template bindings of a class in the hierarchy walk.
type Bindings = Vec<(String, PhpType)>;

fn hash(text: &str) -> u64 {
    let mut h = FxHasher::default();
    text.hash(&mut h);
    h.finish()
}

/// A called function or method, for [`PhpExtension::call_type`].
#[derive(Clone, Copy, Debug)]
pub enum Callee<'a> {
    /// A global function (FQN without `\`).
    Function(&'a str),
    /// A method `name` called on `receiver` (`X::name()` passes the class type).
    Method {
        receiver: &'a PhpType,
        name: &'a str,
    },
}

/// Framework knowledge plugged into the model (Eloquent attributes and
/// relations, Doctrine repositories, `.rustphp.meta.php` overrides, …).
#[derive(Clone, Debug, Default)]
pub struct FunctionContext {
    pub this_type: Option<PhpType>,
    /// Optional hints by parameter position; source declarations take priority.
    pub parameters: Vec<Option<PhpType>>,
    /// Explicit extension proof of a generated subclass/composed-trait scope.
    /// Receiver annotations alone never confer visibility privileges.
    pub bound_scope: Option<FunctionScope>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionScope {
    pub base: PhpType,
    pub traits: Vec<PhpType>,
}

pub trait PhpExtension: Send + Sync {
    fn function_context(
        &self,
        _db: &PhpDb,
        _path: &Path,
        _function: &PhpSyntaxNode,
    ) -> Option<FunctionContext> {
        None
    }
    /// Extra members (magic properties/methods, mixins) of `class`, as an
    /// augmented copy; `None` leaves it unchanged. Lookups of `class` itself
    /// from here see the unaugmented declaration.
    fn augment_class(&self, _db: &PhpDb, _class: &ClassInfo) -> Option<ClassInfo> {
        None
    }
    /// The return type of a call whose first argument is the string
    /// `literal` (or with argument types `args`), overriding the declared one.
    fn call_type(
        &self,
        _db: &PhpDb,
        _callee: &Callee,
        _literal: Option<&str>,
        _args: &[PhpType],
    ) -> Option<PhpType> {
        None
    }
    /// Call-site refinement with the original argument facts. The default
    /// preserves the base-type argument contract of existing extensions.
    fn call_type_at(
        &self,
        db: &PhpDb,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
        _call: &PhpSyntaxNode,
    ) -> Option<PhpType> {
        let base_args: Vec<_> = args.iter().map(PhpType::base_type).collect();
        self.call_type(db, callee, literal, &base_args)
    }
    /// Methods supplied by a particular generic/refined receiver. Native
    /// declarations take precedence over these additional members.
    fn receiver_methods(&self, _db: &PhpDb, _receiver: &PhpType) -> Vec<MemberRef> {
        Vec::new()
    }
    /// Changes when the extension's knowledge changes (drops cached
    /// augmentations).
    fn stamp(&self) -> u64 {
        0
    }
    /// A class alias (`Route` → `Illuminate\Support\Facades\Route`) for a
    /// name that declares nothing itself.
    fn class_alias(&self, _fqn: &str) -> Option<String> {
        None
    }
}

thread_local! {
    /// Classes being augmented on this thread (their own lookups see the
    /// plain declaration).
    static AUGMENTING: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static METHOD_RECEIVERS: std::cell::RefCell<Vec<PhpType>> = const { std::cell::RefCell::new(Vec::new()) };
    static FUNCTION_CONTEXTS: std::cell::RefCell<Vec<(PathBuf, rustphp_core::TextRange)>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct FunctionContextGuard;
impl Drop for FunctionContextGuard {
    fn drop(&mut self) {
        FUNCTION_CONTEXTS.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

struct ReceiverMethodsGuard;
impl Drop for ReceiverMethodsGuard {
    fn drop(&mut self) {
        METHOD_RECEIVERS.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

/// A cached augmented class: (declaration identity, extension stamp, class).
type Augmented = (usize, u64, Arc<ClassInfo>);

/// A memo table that is valid for one database revision: every entry was
/// computed at `stamp` (see [`PhpDb::memo_stamp`]) and the whole table is
/// dropped when the stamp moves on; within a revision the least recently
/// used entries are evicted at the weight bound.
struct Memo<K, V> {
    stamp: u64,
    map: LruMap<K, V>,
}

impl<K: Hash + Eq + Clone, V: Clone> Memo<K, V> {
    fn new(max_weight: usize) -> Self {
        Memo {
            stamp: 0,
            map: LruMap::new(max_weight),
        }
    }
    fn get<Q>(&self, stamp: u64, key: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if self.stamp != stamp {
            return None;
        }
        self.map.get(key).cloned()
    }
    fn insert(&mut self, stamp: u64, key: K, value: V, weight: usize) {
        if self.stamp != stamp {
            self.map.clear();
            self.stamp = stamp;
        }
        self.map.insert(key, value, weight);
    }
}

/// The members a type has, resolved once through its hierarchy: methods
/// (trait adaptations, extension-provided ones) and properties/constants.
pub(crate) struct MemberTable {
    methods: Vec<MemberRef>,
    others: Vec<MemberRef>,
}

/// Memo key of an inferred function return (see [`PhpDb::inferred_return`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct InferredReturnKey {
    pub location: Location,
    pub class: Option<String>,
    pub receiver: Option<PhpType>,
    pub depth: u32,
    pub source_aware: bool,
}

/// A helper/native model pair (see `laravel::model_helpers::pair`).
type HelperPair = Option<(Arc<ClassInfo>, Arc<ClassInfo>)>;

/// The PHP semantic database.
pub struct PhpDb {
    source: Arc<dyn PhpSource>,
    overlay: RwLock<FxHashMap<PathBuf, Arc<str>>>,
    overlay_class_names: RwLock<FxHashMap<PathBuf, Vec<String>>>,
    overlay_namespaces: RwLock<namespaces::Inventory>,
    /// The derivations of the last few overlay texts per file: typing and
    /// deleting (or undo) return to a text seen moments ago, which then
    /// needs no re-parse or re-model.
    recent_overlays: parking_lot::Mutex<std::collections::VecDeque<RecentOverlay>>,
    /// Per file: the text the model was built from (pointer identity is the
    /// fast path), its content hash, the model.
    models: RwLock<LruMap<PathBuf, Cached<Arc<FileModel>>>>,
    parses: RwLock<LruMap<PathBuf, Cached<PhpParse>>>,
    /// File texts of disk-backed sources by (modification time, length).
    disk: RwLock<LruMap<PathBuf, DiskText>>,
    extensions: RwLock<Vec<Arc<dyn PhpExtension>>>,
    /// Augmented classes: lower-case FQN → (declaration identity, stamp, class).
    augmented: RwLock<LruMap<String, Augmented>>,
    meta: once_cell::sync::OnceCell<Arc<super::meta::PhpMeta>>,
    model_helpers: RwLock<Option<super::laravel::model_helpers::ModelHelperPolicy>>,
    /// Bumped by every change made through the database (overlays,
    /// extensions, policy, a file re-read from disk after it changed).
    revision: std::sync::atomic::AtomicU64,
    /// Declared classes by lower-case FQN (misses included).
    classes: RwLock<Memo<String, Option<Arc<ClassInfo>>>>,
    /// Helper/native model pairs by lower-case FQN.
    helper_pairs: RwLock<Memo<String, HelperPair>>,
    hierarchies: RwLock<Memo<PhpType, Arc<Hierarchy>>>,
    member_tables: RwLock<Memo<PhpType, Arc<MemberTable>>>,
    inferred_returns: RwLock<Memo<InferredReturnKey, PhpType>>,
    /// Per file: the revision bumps its own overlay changes made (see
    /// [`PhpDb::foreign_stamp`]).
    own_bumps: parking_lot::Mutex<FxHashMap<PathBuf, u64>>,
    /// Resumable top-level walks of the files analysed last.
    top_level: parking_lot::Mutex<Vec<Arc<super::infer::top_level::TopLevelCache>>>,
}

/// An overlay text and what [`PhpDb::set_overlay`] derived from it.
struct RecentOverlay {
    path: PathBuf,
    hash: u64,
    text: Arc<str>,
    parse: PhpParse,
    model: Arc<FileModel>,
    facts: namespaces::Facts,
}

/// Overlay texts remembered across all files (a few per edited file), of
/// files up to this size.
const RECENT_OVERLAYS: usize = 8;
const RECENT_OVERLAY_BYTES: usize = 1024 * 1024;

/// A file text with the stamp it was read at (modification time, length).
type DiskText = (std::time::SystemTime, u64, Arc<str>);
/// A per-file derivation with the text (and its hash) it was built from.
type Cached<T> = (Arc<str>, u64, T);
/// The classes a type has members from, with template bindings.
type Hierarchy = Vec<(Arc<ClassInfo>, Bindings)>;

/// Cache bounds (entries): models are what other files need, texts are
/// re-read cheaply when evicted.
const MAX_MODELS: usize = 200_000;
const MAX_TEXTS: usize = 20_000;
/// Parses are only needed for the files being analysed (models are what
/// other files need). A syntax tree takes about 45 times its source text,
/// so parses are weighed by source size (at least [`PARSE_UNIT`]): 256
/// ordinary files, or fewer large ones (~200 MB of trees at most).
const PARSE_UNIT: usize = 16 * 1024;
const MAX_PARSES: usize = 256 * PARSE_UNIT;
/// Augmented classes are few and hot.
const MAX_AUGMENTED: usize = 4096;
/// Memo bounds: declared classes and helper pairs (entries), hierarchies
/// (classes over all entries), member tables (members over all entries),
/// inferred returns (entries).
const MAX_CLASS_MEMO: usize = 100_000;
const MAX_HIERARCHY_MEMO: usize = 200_000;
const MAX_MEMBER_MEMO: usize = 300_000;
const MAX_RETURN_MEMO: usize = 20_000;

/// The parse cache weight of a file's text (see [`MAX_PARSES`]).
fn parse_weight(text: &str) -> usize {
    text.len().max(PARSE_UNIT)
}

/// How deep the hierarchy walk goes (cycles and pathological chains).
const MAX_HIERARCHY: usize = 24;

impl PhpDb {
    pub fn new(source: Arc<dyn PhpSource>) -> Self {
        PhpDb {
            source,
            overlay: RwLock::new(FxHashMap::default()),
            overlay_class_names: RwLock::new(FxHashMap::default()),
            overlay_namespaces: RwLock::new(namespaces::Inventory::default()),
            recent_overlays: parking_lot::Mutex::new(std::collections::VecDeque::new()),
            models: RwLock::new(LruMap::new(MAX_MODELS)),
            parses: RwLock::new(LruMap::new(MAX_PARSES)),
            disk: RwLock::new(LruMap::new(MAX_TEXTS)),
            extensions: RwLock::new(Vec::new()),
            augmented: RwLock::new(LruMap::new(MAX_AUGMENTED)),
            meta: once_cell::sync::OnceCell::new(),
            model_helpers: RwLock::new(None),
            revision: std::sync::atomic::AtomicU64::new(0),
            classes: RwLock::new(Memo::new(MAX_CLASS_MEMO)),
            helper_pairs: RwLock::new(Memo::new(MAX_CLASS_MEMO)),
            hierarchies: RwLock::new(Memo::new(MAX_HIERARCHY_MEMO)),
            member_tables: RwLock::new(Memo::new(MAX_MEMBER_MEMO)),
            inferred_returns: RwLock::new(Memo::new(MAX_RETURN_MEMO)),
            own_bumps: parking_lot::Mutex::new(FxHashMap::default()),
            top_level: parking_lot::Mutex::new(Vec::new()),
        }
    }

    /// The database revision: changes whenever a lookup result may change
    /// (overlays, extensions, the helper policy, source changes, a file
    /// that changed on disk since it was last read).
    pub fn revision(&self) -> u64 {
        self.revision
            .load(std::sync::atomic::Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ self.source.revision()
    }

    /// Drops every memoised lookup (call when the source's files changed
    /// behind the database's back).
    pub fn invalidate(&self) {
        self.bump_revision();
        self.augmented.write().clear();
    }

    fn bump_revision(&self) {
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// A revision bump made by a change of `path`'s own overlay.
    fn bump_own_revision(&self, path: &Path) {
        *self.own_bumps.lock().entry(path.to_path_buf()).or_default() += 1;
        self.bump_revision();
    }

    /// Like [`PhpDb::inference_stamp`], but blind to changes of `path`'s own
    /// overlay: what code in `path` sees of everything else (other files,
    /// extensions, policy). Callers compare `path`'s text themselves.
    pub(crate) fn foreign_stamp(&self, path: &Path) -> u64 {
        let own = self.own_bumps.lock().get(path).copied().unwrap_or(0);
        let extensions = self.extensions.read();
        let stamp = extensions
            .iter()
            .fold(0u64, |acc, e| acc.wrapping_mul(31).wrapping_add(e.stamp()));
        drop(extensions);
        let mut h = FxHasher::default();
        self.revision
            .load(std::sync::atomic::Ordering::Relaxed)
            .wrapping_sub(own)
            .hash(&mut h);
        self.source.revision().hash(&mut h);
        stamp.hash(&mut h);
        h.finish()
    }

    /// The resumable top-level walk last left for `path`.
    pub(crate) fn top_level_walk(
        &self,
        path: &Path,
    ) -> Option<Arc<super::infer::top_level::TopLevelCache>> {
        self.top_level
            .lock()
            .iter()
            .find(|entry| entry.path() == path)
            .cloned()
    }

    /// Keeps `entry` for the next top-level walk of its file (a few files).
    pub(crate) fn keep_top_level_walk(&self, entry: Arc<super::infer::top_level::TopLevelCache>) {
        const FILES: usize = 4;
        let mut walks = self.top_level.lock();
        walks.retain(|kept| kept.path() != entry.path());
        walks.push(entry);
        if walks.len() > FILES {
            walks.remove(0);
        }
    }

    /// The stamp memo entries are valid for: the revision and the
    /// extensions' knowledge.
    fn memo_stamp(&self) -> u64 {
        let extensions = self.extensions.read();
        let stamp = extensions
            .iter()
            .fold(0u64, |acc, e| acc.wrapping_mul(31).wrapping_add(e.stamp()));
        drop(extensions);
        let mut h = FxHasher::default();
        self.revision().hash(&mut h);
        stamp.hash(&mut h);
        h.finish()
    }

    /// Whether a lookup made now is final: nothing on this thread is being
    /// augmented or resolved through an extension, so no provisional
    /// (recursion-cut) result can leak into a memo.
    fn memoizable() -> bool {
        AUGMENTING.with(|a| a.borrow().is_empty())
            && METHOD_RECEIVERS.with(|s| s.borrow().is_empty())
            && FUNCTION_CONTEXTS.with(|s| s.borrow().is_empty())
    }

    /// A memoised inferred function return (see `infer.rs`).
    pub(crate) fn inferred_return(&self, key: &InferredReturnKey) -> Option<PhpType> {
        if !Self::memoizable() {
            return None;
        }
        self.inferred_returns.read().get(self.memo_stamp(), key)
    }
    pub(crate) fn remember_inferred_return(
        &self,
        stamp_before: u64,
        key: InferredReturnKey,
        ty: &PhpType,
    ) {
        if !Self::memoizable() || stamp_before != self.memo_stamp() {
            return;
        }
        self.inferred_returns
            .write()
            .insert(stamp_before, key, ty.clone(), 1);
    }
    /// The memo stamp an inference started at (results are kept only when
    /// the database did not change meanwhile).
    pub(crate) fn inference_stamp(&self) -> u64 {
        self.memo_stamp()
    }

    /// Captured project policy; frozen database forks inherit this value rather
    /// than reopening project settings during semantic queries.
    pub fn model_helper_policy(&self) -> Option<super::laravel::model_helpers::ModelHelperPolicy> {
        self.model_helpers.read().clone()
    }
    pub fn set_model_helper_policy(
        &self,
        policy: Option<super::laravel::model_helpers::ModelHelperPolicy>,
    ) {
        let changed = {
            let mut current = self.model_helpers.write();
            if *current == policy {
                false
            } else {
                *current = policy;
                true
            }
        };
        if changed {
            self.bump_revision();
            self.augmented.write().clear();
        }
    }
    /// The verified helper/native model pair of `fqn` under the current
    /// policy (memoised per revision: the check reads and parses the helper
    /// files on every class lookup otherwise).
    fn helper_pair(&self, fqn: &str) -> HelperPair {
        let policy = self.model_helper_policy()?;
        if !policy.admitted || policy.files.len() > 8 {
            return None;
        }
        let key = fqn.trim_start_matches('\\').to_ascii_lowercase();
        let stamp = self.memo_stamp();
        if let Some(found) = self.helper_pairs.read().get(stamp, key.as_str()) {
            return found;
        }
        let found = super::laravel::model_helpers::pair(self, fqn, &policy);
        if Self::memoizable() && stamp == self.memo_stamp() {
            self.helper_pairs
                .write()
                .insert(stamp, key, found.clone(), 1);
        }
        found
    }
    pub(crate) fn physical_class_declarations(&self, fqn: &str) -> Vec<Arc<ClassInfo>> {
        let mut out = Vec::new();
        let indexed = self.source.class_files(fqn);
        if indexed.len() > 64 {
            return out;
        }
        for path in indexed {
            if let Some(model) = self.file_model(&path) {
                for class in &model.classes {
                    if class.fqn.eq_ignore_ascii_case(fqn)
                        && !out
                            .iter()
                            .any(|c: &Arc<ClassInfo>| c.location == class.location)
                    {
                        out.push(class.clone());
                    }
                }
            }
        }
        let overlay_paths: Vec<_> = self
            .overlay_class_names
            .read()
            .iter()
            .filter(|(_, names)| names.iter().any(|name| name.eq_ignore_ascii_case(fqn)))
            .map(|(path, _)| path.clone())
            .collect();
        if overlay_paths.len() > 64 {
            return Vec::new();
        }
        for path in overlay_paths {
            if let Some(model) = self.file_model(&path) {
                for class in &model.classes {
                    if class.fqn.eq_ignore_ascii_case(fqn)
                        && !out.iter().any(|c| c.location == class.location)
                    {
                        out.push(class.clone());
                    }
                }
            }
        }
        out
    }
    /// Physical declaration candidates, with only a proven admitted generated
    /// helper/native model pair collapsed to its native source declaration.
    pub fn class_declaration_files(&self, fqn: &str) -> Vec<PathBuf> {
        let indexed = self.source.class_files(fqn);
        let overlay_paths: Vec<_> = self
            .overlay_class_names
            .read()
            .iter()
            .filter(|(_, names)| names.iter().any(|name| name.eq_ignore_ascii_case(fqn)))
            .map(|(path, _)| path.clone())
            .collect();
        if indexed.len() > 64 || overlay_paths.len() > 64 {
            let mut files = indexed;
            for path in overlay_paths {
                if !files.contains(&path) {
                    files.push(path)
                }
            }
            return files;
        }
        let classes = self.physical_class_declarations(fqn);
        let mut files = Vec::new();
        let helper = self.helper_pair(fqn).map(|(_, h)| h.location.path.clone());
        for class in classes {
            if helper.as_ref() == Some(&class.location.path) {
                continue;
            }
            if !files.contains(&class.location.path) {
                files.push(class.location.path.clone());
            }
        }
        files
    }
    pub fn is_model_helper_declaration(&self, fqn: &str, path: &Path) -> bool {
        self.helper_pair(fqn)
            .is_some_and(|(_, helper)| helper.location.path == path)
    }
    fn model_helper_metadata(
        &self,
        base: &Arc<ClassInfo>,
        current: Arc<ClassInfo>,
    ) -> Arc<ClassInfo> {
        if let Some((real, helper)) = self.helper_pair(&base.fqn) {
            if real.location == base.location {
                return Arc::new(super::laravel::model_helpers::merge(
                    base, &current, &helper,
                ));
            }
        }
        current
    }
    pub(crate) fn model_helper_templates(
        &self,
        fqn: &str,
    ) -> Vec<super::phpdoc::TemplateDeclaration> {
        self.helper_pair(fqn)
            .filter(|(real, _)| real.templates.is_empty())
            .map(|(_, helper)| super::laravel::model_helpers::templates(self, &helper))
            .unwrap_or_default()
    }
    fn is_generated_model_metadata(&self, path: &Path) -> bool {
        self.model_helper_policy().is_some_and(|p| {
            path.starts_with(&p.root) && super::laravel::model_helpers::generated(self, path)
        })
    }

    /// Plugs framework knowledge into the model.
    pub fn add_extension(&self, extension: Arc<dyn PhpExtension>) {
        self.extensions.write().push(extension);
        self.bump_revision();
        self.augmented.write().clear();
    }

    /// The extensions' return type for a call (the first that knows it).
    pub fn extension_call_type(
        &self,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
    ) -> Option<PhpType> {
        let extensions = self.extensions.read().clone();
        let base_args: Vec<_> = args.iter().map(PhpType::base_type).collect();
        extensions
            .iter()
            .find_map(|e| e.call_type(self, callee, literal, &base_args))
    }

    pub fn extension_call_type_at(
        &self,
        callee: &Callee,
        literal: Option<&str>,
        args: &[PhpType],
        call: &PhpSyntaxNode,
    ) -> Option<PhpType> {
        let extensions = self.extensions.read().clone();
        extensions
            .iter()
            .find_map(|e| e.call_type_at(self, callee, literal, args, call))
    }

    pub fn extension_function_context(
        &self,
        path: &Path,
        function: &PhpSyntaxNode,
    ) -> FunctionContext {
        let key = (path.to_path_buf(), function.text_range());
        let entered = FUNCTION_CONTEXTS.with(|stack| {
            let mut stack = stack.borrow_mut();
            if stack.len() >= 16 || stack.contains(&key) {
                false
            } else {
                stack.push(key);
                true
            }
        });
        let mut context = FunctionContext::default();
        let mut scope_conflict = false;
        if !entered {
            return context;
        }
        let _guard = FunctionContextGuard;
        let extensions = self.extensions.read().clone();
        for extension in extensions {
            let Some(hints) = extension.function_context(self, path, function) else {
                continue;
            };
            if let Some(scope) = hints.bound_scope {
                if !scope_conflict && self.valid_function_scope(&scope) {
                    if context
                        .bound_scope
                        .as_ref()
                        .is_some_and(|previous| previous != &scope)
                    {
                        context.bound_scope = None;
                        scope_conflict = true;
                    } else {
                        context.bound_scope = Some(scope);
                    }
                } else {
                    context.bound_scope = None;
                    scope_conflict = true;
                }
            }
            if let Some(ty) = hints.this_type {
                context.this_type = Some(match context.this_type.take() {
                    Some(previous) => PhpType::union([previous, ty]),
                    None => ty,
                });
            }
            for (index, ty) in hints.parameters.into_iter().take(256).enumerate() {
                let Some(ty) = ty else { continue };
                if context.parameters.len() <= index {
                    context.parameters.resize(index + 1, None);
                }
                context.parameters[index] = Some(match context.parameters[index].take() {
                    Some(previous) => PhpType::union([previous, ty]),
                    None => ty,
                });
            }
        }
        context
    }

    pub fn source(&self) -> &Arc<dyn PhpSource> {
        &self.source
    }

    /// The project's `.rustphp.meta.php` metadata (read once).
    pub fn meta(&self) -> Arc<super::meta::PhpMeta> {
        self.meta
            .get_or_init(|| {
                let texts: Vec<Arc<str>> = self
                    .source
                    .meta_files()
                    .iter()
                    .filter_map(|p| self.source.read(p))
                    .collect();
                Arc::new(super::meta::PhpMeta::from_files(
                    texts.iter().map(|t| t.as_ref()),
                ))
            })
            .clone()
    }

    /// Uses `text` for `path` instead of the source (an open editor buffer).
    ///
    /// The buffer is re-parsed incrementally from the previous overlay's
    /// cached parse (`rustphp_syntax::php::reparse`: an edited block or
    /// file-level statement run is parsed again, the rest of the tree is
    /// reused; the result equals a full parse). The parse is cached for
    /// [`PhpDb::parse`], so the editor's next lookups do not parse again.
    pub fn set_overlay(&self, path: impl Into<PathBuf>, text: &str) {
        let path = path.into();
        let previous = self.overlay.read().get(&path).cloned();
        if previous.as_deref() == Some(text) {
            return;
        }
        let text_hash = hash(text);
        let recent = {
            let mut recent = self.recent_overlays.lock();
            let at = recent.iter().position(|entry| {
                entry.path == path && entry.hash == text_hash && &*entry.text == text
            });
            at.and_then(|at| recent.remove(at))
        };
        let (text, parsed, model, facts) = match recent {
            Some(entry) => (entry.text, entry.parse, entry.model, entry.facts),
            None => {
                let text: Arc<str> = Arc::from(text);
                let parsed = previous
                    .and_then(|old_text| {
                        let (cached_text, _, old_parse) = self.parses.read().get(&path).cloned()?;
                        Arc::ptr_eq(&cached_text, &old_text).then_some((old_text, old_parse))
                    })
                    .map_or_else(
                        || parse(&text),
                        |(old_text, old_parse)| reparse_text(&old_parse, &old_text, &text).0,
                    );
                let facts =
                    namespaces::Facts::from_root(&parsed.syntax_node(), parsed.errors().is_empty());
                // The overlay's model, built once: its class names now, and
                // the file model lookups ask for next.
                let model = Arc::new(model::build(&path, &parsed.syntax_node()));
                (text, parsed, model, facts)
            }
        };
        if text.len() <= RECENT_OVERLAY_BYTES {
            let mut recent = self.recent_overlays.lock();
            recent.push_back(RecentOverlay {
                path: path.clone(),
                hash: text_hash,
                text: text.clone(),
                parse: parsed.clone(),
                model: model.clone(),
                facts: facts.clone(),
            });
            while recent.len() > RECENT_OVERLAYS {
                recent.pop_front();
            }
        }
        let names = model.classes.iter().map(|c| c.fqn.clone()).collect();
        self.models
            .write()
            .insert(path.clone(), (text.clone(), text_hash, model), 1);
        let mut namespaces = self.overlay_namespaces.write();
        self.overlay.write().insert(path.clone(), text.clone());
        self.overlay_class_names.write().insert(path.clone(), names);
        namespaces.replace(path.clone(), facts);
        drop(namespaces);
        self.parses.write().insert(
            path.clone(),
            (text.clone(), text_hash, parsed),
            parse_weight(&text),
        );
        self.bump_own_revision(&path);
    }

    /// Takes over `previous`'s overlays with what was derived from them
    /// (parse, model, namespace facts: all of the text alone), so a database
    /// built for a new index does not parse the open buffers again.
    pub fn adopt_overlays(&self, previous: &PhpDb) {
        self.adopt_overlays_where(previous, |_| true);
    }

    /// [`Self::adopt_overlays`] for the overlays whose path `keep` accepts
    /// (the others are left behind: buffers closed or saved meanwhile).
    pub fn adopt_overlays_where(&self, previous: &PhpDb, keep: impl Fn(&Path) -> bool) {
        let overlays: Vec<(PathBuf, Arc<str>)> = previous
            .overlay
            .read()
            .iter()
            .filter(|(path, _)| keep(path))
            .map(|(path, text)| (path.clone(), text.clone()))
            .collect();
        for (path, text) in overlays {
            let derived = {
                let parses = previous.parses.read();
                let models = previous.models.read();
                let namespaces = previous.overlay_namespaces.read();
                let parse = parses
                    .get(&path)
                    .filter(|(cached, _, _)| Arc::ptr_eq(cached, &text))
                    .map(|(_, hash, parse)| (*hash, parse.clone()));
                let model = models
                    .get(&path)
                    .filter(|(cached, _, _)| Arc::ptr_eq(cached, &text))
                    .map(|(_, _, model)| model.clone());
                let facts = namespaces.facts(&path).cloned();
                parse.zip(model).zip(facts)
            };
            let Some((((text_hash, parsed), model), facts)) = derived else {
                self.set_overlay(path, &text);
                continue;
            };
            let names = model.classes.iter().map(|c| c.fqn.clone()).collect();
            self.models
                .write()
                .insert(path.clone(), (text.clone(), text_hash, model), 1);
            let mut namespaces = self.overlay_namespaces.write();
            self.overlay.write().insert(path.clone(), text.clone());
            self.overlay_class_names.write().insert(path.clone(), names);
            namespaces.replace(path.clone(), facts);
            drop(namespaces);
            self.parses.write().insert(
                path.clone(),
                (text.clone(), text_hash, parsed),
                parse_weight(&text),
            );
            self.bump_own_revision(&path);
        }
    }

    pub fn remove_overlay(&self, path: &Path) {
        let mut namespaces = self.overlay_namespaces.write();
        let removed = self.overlay.write().remove(path).is_some();
        self.overlay_class_names.write().remove(path);
        namespaces.remove(path);
        drop(namespaces);
        if removed {
            self.bump_own_revision(path);
        }
    }

    pub fn text(&self, path: &Path) -> Option<Arc<str>> {
        if let Some(t) = self.overlay.read().get(path) {
            return Some(t.clone());
        }
        if !self.source.reads_disk() {
            return self.source.read(path);
        }
        // Disk-backed sources: re-read only when the file's stamp changed.
        let stamp = std::fs::metadata(path)
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        let mut changed = false;
        if let Some((modified, len)) = stamp {
            if let Some((m, l, text)) = self.disk.read().get(path) {
                if *m == modified && *l == len {
                    return Some(text.clone());
                }
                changed = true;
            }
        }
        let text = self.source.read(path)?;
        if let Some((modified, len)) = stamp {
            self.disk
                .write()
                .insert(path.to_path_buf(), (modified, len, text.clone()), 1);
        }
        if changed {
            // The file changed on disk since it was read: memoised lookups
            // through its declarations are stale.
            self.bump_revision();
        }
        Some(text)
    }

    /// The parse of a file (cached by content: the text it was built from,
    /// by pointer first, then by hash — a file is hashed once per read).
    pub fn parse(&self, path: &Path) -> Option<PhpParse> {
        let text = self.text(path)?;
        let cached = self.parses.read().get(path).cloned();
        let h = match &cached {
            Some((t, _, parse)) if Arc::ptr_eq(t, &text) => return Some(parse.clone()),
            _ => hash(&text),
        };
        if let Some((_, cached_hash, parse)) = cached {
            if cached_hash == h {
                // Same content read again (evicted text): keep the parse.
                self.parses.write().insert(
                    path.to_path_buf(),
                    (text.clone(), h, parse.clone()),
                    parse_weight(&text),
                );
                return Some(parse);
            }
        }
        let parse = parse(&text);
        // Bounded (least recently used parses go first).
        self.parses.write().insert(
            path.to_path_buf(),
            (text.clone(), h, parse.clone()),
            parse_weight(&text),
        );
        Some(parse)
    }

    /// The declarations of a file (cached by content, like [`PhpDb::parse`]).
    pub fn file_model(&self, path: &Path) -> Option<Arc<FileModel>> {
        let text = self.text(path)?;
        let cached = self.models.read().get(path).cloned();
        let h = match &cached {
            Some((t, _, model)) if Arc::ptr_eq(t, &text) => return Some(model.clone()),
            _ => hash(&text),
        };
        if let Some((_, cached_hash, model)) = cached {
            if cached_hash == h {
                self.models
                    .write()
                    .insert(path.to_path_buf(), (text, h, model.clone()), 1);
                return Some(model);
            }
        }
        // The parse cached for this exact text (an overlay's), else a parse
        // that is not kept (models outlive parses in the caches).
        let cached_parse = self
            .parses
            .read()
            .get(path)
            .filter(|(t, _, _)| Arc::ptr_eq(t, &text))
            .map(|(_, _, parse)| parse.clone());
        let parse = cached_parse.unwrap_or_else(|| parse(&text));
        let model = Arc::new(model::build(path, &parse.syntax_node()));
        // Bounded memory: least recently used models go first.
        self.models
            .write()
            .insert(path.to_path_buf(), (text, h, model.clone()), 1);
        Some(model)
    }

    /// The class, interface, trait or enum `fqn` (case-insensitive), with
    /// the members extensions add.
    pub fn class(&self, fqn: &str) -> Option<Arc<ClassInfo>> {
        let base = self.declared_class(fqn)?;
        if base.anonymous_id().is_some() {
            return Some(base);
        }
        let extensions = self.extensions.read().clone();
        if extensions.is_empty() {
            return Some(self.model_helper_metadata(&base, base.clone()));
        }
        let key = base.fqn.to_ascii_lowercase();
        if AUGMENTING.with(|a| a.borrow().contains(&key)) {
            return Some(self.model_helper_metadata(&base, base.clone()));
        }
        let identity = Arc::as_ptr(&base) as usize;
        let stamp = extensions
            .iter()
            .fold(0u64, |acc, e| acc.wrapping_mul(31).wrapping_add(e.stamp()));
        let cached = self.augmented.read().get(&key).cloned();
        if let Some((id, st, class)) = cached {
            if id == identity && st == stamp {
                return Some(self.model_helper_metadata(&base, class.clone()));
            }
        }
        AUGMENTING.with(|a| a.borrow_mut().push(key.clone()));
        let mut current = base.clone();
        for extension in &extensions {
            if let Some(class) = extension.augment_class(self, &current) {
                current = Arc::new(class);
            }
        }
        AUGMENTING.with(|a| {
            a.borrow_mut().retain(|k| *k != key);
        });
        self.augmented
            .write()
            .insert(key, (identity, stamp, current.clone()), 1);
        Some(self.model_helper_metadata(&base, current))
    }

    /// The class `fqn` as declared (no extension members).
    pub fn anonymous_class(
        &self,
        identity: &super::anonymous::AnonymousClassId,
    ) -> Option<Arc<ClassInfo>> {
        self.file_model(identity.path())?
            .anonymous_classes
            .iter()
            .find(|class| class.fqn == identity.key())
            .cloned()
    }
    pub fn anonymous_type_at(
        &self,
        path: &Path,
        range: rustphp_core::TextRange,
    ) -> Option<PhpType> {
        self.file_model(path)?
            .anonymous_classes
            .iter()
            .find_map(|class| {
                class
                    .anonymous_id()
                    .filter(|id| id.range() == range)
                    .map(PhpType::AnonymousClass)
            })
    }
    pub fn declared_class(&self, fqn: &str) -> Option<Arc<ClassInfo>> {
        if let Some(identity) = super::anonymous::AnonymousClassId::from_key(fqn) {
            return self.anonymous_class(&identity);
        }
        // Memoised per revision: a lookup otherwise re-reads (and re-hashes)
        // every candidate file, and the hierarchy walk repeats it per class.
        let key = fqn.trim_start_matches('\\').to_ascii_lowercase();
        let stamp = self.memo_stamp();
        if let Some(found) = self.classes.read().get(stamp, key.as_str()) {
            return found;
        }
        let found = self.declared_class_uncached(fqn);
        if stamp == self.memo_stamp() {
            self.classes.write().insert(stamp, key, found.clone(), 1);
        }
        found
    }

    fn declared_class_uncached(&self, fqn: &str) -> Option<Arc<ClassInfo>> {
        let fqn = fqn.trim_start_matches('\\');
        let files = if self.model_helper_policy().is_some() {
            self.class_declaration_files(fqn)
        } else {
            self.source.class_files(fqn)
        };
        let files: Vec<_> = files.into_iter().collect();
        // A stub only matters next to another declaration.
        let multiple = files.len() > 1;
        let mut stub: Option<Arc<ClassInfo>> = None;
        let mut real: Option<Arc<ClassInfo>> = None;
        for path in files {
            if self.is_generated_model_metadata(&path) {
                continue;
            }
            if let Some(model) = self.file_model(&path) {
                if let Some(c) = model.classes.iter().find(|c| {
                    c.fqn.eq_ignore_ascii_case(fqn)
                        && !self.is_generated_model_metadata(&c.location.path)
                }) {
                    if is_autocomplete_stub(&path) {
                        stub.get_or_insert_with(|| c.clone());
                        continue;
                    }
                    if real.is_none() {
                        real = Some(c.clone());
                        if !multiple {
                            break;
                        }
                    }
                }
            }
        }
        match (real, stub) {
            (Some(real), Some(stub)) => return Some(merge_autocomplete_stub(&real, &stub)),
            (Some(found), None) | (None, Some(found)) => return Some(found),
            (None, None) => {}
        }
        // Open editors' declarations not in the source (unsaved files).
        let found = self.overlay_models().into_iter().find_map(|m| {
            m.classes
                .iter()
                .find(|c| {
                    c.fqn.eq_ignore_ascii_case(fqn)
                        && !self.is_generated_model_metadata(&c.location.path)
                })
                .cloned()
        });
        if found.is_some() {
            return found;
        }
        // Class aliases (`class_alias()` registries such as Laravel's facades).
        let extensions = self.extensions.read().clone();
        extensions
            .iter()
            .filter_map(|e| e.class_alias(fqn))
            .filter(|target| !target.eq_ignore_ascii_case(fqn))
            .find_map(|target| self.declared_class(&target))
    }

    fn overlay_models(&self) -> Vec<Arc<FileModel>> {
        let paths: Vec<PathBuf> = self.overlay.read().keys().cloned().collect();
        paths.iter().filter_map(|p| self.file_model(p)).collect()
    }

    pub fn function(&self, fqn: &str) -> Option<Arc<FunctionInfo>> {
        let function = self.function_any_level(fqn)?;
        // Version-dependent stub return types follow the language level
        // (`explode()` is `array` from PHP 8.0, `array|false` before).
        match &function.level_returns {
            Some(levels) => {
                let at_level = levels.at(self.source.language_level());
                if *at_level == function.return_type {
                    Some(function)
                } else {
                    let mut adjusted = (*function).clone();
                    adjusted.return_type = at_level.clone();
                    Some(Arc::new(adjusted))
                }
            }
            None => Some(function),
        }
    }

    /// The PHP project's language level (from the source).
    pub fn language_level(&self) -> Option<(u8, u8)> {
        self.source.language_level()
    }

    /// Select an active signature variant, retaining historical declarations
    /// as a fallback so inspections can still explain removed APIs.
    fn function_variant(
        &self,
        model: &FileModel,
        fqn: &str,
        level: (u8, u8),
    ) -> Option<Arc<FunctionInfo>> {
        let candidates: Vec<_> = model
            .functions
            .iter()
            .filter(|f| f.fqn.eq_ignore_ascii_case(fqn))
            .collect();
        if candidates.len() <= 1 {
            return candidates.first().map(|f| (*f).clone());
        }
        candidates
            .iter()
            .find(|function| self.function_variant_available(&function.location, level))
            .or_else(|| candidates.first())
            .map(|f| (*f).clone())
    }

    fn function_variant_available(&self, location: &Location, level: (u8, u8)) -> bool {
        use rustphp_syntax::php::ast::{AttributeGroup, Expr, PhpAstNode};
        let Some(parse) = self.parse(&location.path) else {
            return true;
        };
        let Some(decl) = super::deprecation::declaration_node(&parse.syntax_node(), location.range)
        else {
            return true;
        };
        for group in decl.children().filter_map(AttributeGroup::cast) {
            for attr in group.attributes() {
                let Some(name) = attr.name() else { continue };
                let name = name.text_name();
                let boundary = name.trim_start_matches('\\');
                if !matches!(boundary, "Since" | "Until") {
                    continue;
                }
                let Some(args) = attr.args() else { continue };
                let Some(Expr::Literal(value)) = args.args().next().and_then(|a| a.value()) else {
                    continue;
                };
                let Some(token) = value.token() else { continue };
                let mut parts = token.text().trim_matches(['\'', '"']).split('.');
                let Some(major) = parts.next().and_then(|v| v.parse::<u8>().ok()) else {
                    continue;
                };
                let minor = parts.next().and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
                if (boundary == "Since" && level < (major, minor))
                    || (boundary == "Until" && level >= (major, minor))
                {
                    return false;
                }
            }
        }
        true
    }

    fn function_any_level(&self, fqn: &str) -> Option<Arc<FunctionInfo>> {
        self.function_at_level(fqn, self.source.language_level().unwrap_or((8, 5)))
    }

    /// Resolve a native stub signature at an explicit inspection level.
    pub fn function_at_level(&self, fqn: &str, level: (u8, u8)) -> Option<Arc<FunctionInfo>> {
        let fqn = fqn.trim_start_matches('\\');
        for path in self.source.function_files(fqn) {
            if let Some(model) = self.file_model(&path) {
                if let Some(function) = self.function_variant(&model, fqn, level) {
                    return Some(function);
                }
            }
        }
        self.overlay_models()
            .into_iter()
            .find_map(|model| self.function_variant(&model, fqn, level))
    }

    pub fn constant(&self, fqn: &str) -> Option<ConstInfo> {
        let fqn = fqn.trim_start_matches('\\');
        for path in self.source.constant_files(fqn) {
            if let Some(model) = self.file_model(&path) {
                if let Some(c) = model.constants.iter().find(|c| c.fqn == fqn) {
                    return Some(c.clone());
                }
            }
        }
        self.overlay_models()
            .into_iter()
            .find_map(|m| m.constants.iter().find(|c| c.fqn == fqn).cloned())
    }

    /// Source constraints for a function or method call. Class/trait generic
    /// bindings are applied before method-local defaults; local names shadow
    /// equally named class templates. Aliases retain the source location key.
    pub fn call_template_declarations(
        &self,
        location: &Location,
        receiver: Option<&PhpType>,
    ) -> Vec<super::phpdoc::TemplateDeclaration> {
        let Some(model) = self.file_model(&location.path) else {
            return Vec::new();
        };
        let Some(declarations) = model.callable_templates.get(location) else {
            return Vec::new();
        };
        let owner = model.classes.iter().find(|class| {
            class
                .methods
                .iter()
                .any(|method| method.location == *location)
        });
        let bindings = receiver
            .and_then(|ty| {
                owner.and_then(|owner| {
                    self.hierarchy(ty)
                        .into_iter()
                        .find(|(class, _)| class.fqn.eq_ignore_ascii_case(&owner.fqn))
                        .map(|(_, bindings)| bindings)
                })
            })
            .unwrap_or_default();
        let bindings: Vec<_> = bindings
            .into_iter()
            .filter(|(name, _)| !declarations.iter().any(|d| d.name == *name))
            .collect();
        let parent = owner
            .and_then(|class| class.parent.as_deref())
            .map(PhpType::named);
        declarations
            .iter()
            .map(|declaration| super::phpdoc::TemplateDeclaration {
                name: declaration.name.clone(),
                variance: declaration.variance,
                bound: declaration
                    .bound
                    .as_ref()
                    .map(|t| template_context(t, receiver, parent.as_ref(), &bindings)),
                default: declaration
                    .default
                    .as_ref()
                    .map(|t| template_context(t, receiver, parent.as_ref(), &bindings)),
            })
            .collect()
    }

    /// Strict, bounded proof for a fallback default's upper bound. Unknown
    /// relations refuse a concrete fallback; actual argument bindings bypass it.
    pub fn template_default_compatible(&self, value: &PhpType, bound: &PhpType) -> bool {
        template_bound(self, value, bound, 0)
    }

    /// The first of `candidates` that names an existing function.
    pub fn first_function(&self, candidates: &[String]) -> Option<Arc<FunctionInfo>> {
        candidates.iter().find_map(|c| self.function(c))
    }

    pub fn first_constant(&self, candidates: &[String]) -> Option<ConstInfo> {
        candidates.iter().find_map(|c| self.constant(c))
    }

    /// Whether `class` is `ancestor` or inherits from / implements / uses it.
    pub fn is_subclass(&self, class: &str, ancestor: &str) -> bool {
        self.hierarchy(&PhpType::named(class)).iter().any(|(c, _)| {
            c.fqn
                .eq_ignore_ascii_case(ancestor.trim_start_matches('\\'))
        })
    }

    /// The classes whose members a value of type `ty` has, in lookup order
    /// (the class, its traits, its parents with theirs, its interfaces,
    /// then `@mixin` types), each with its template bindings.
    pub fn hierarchy(&self, ty: &PhpType) -> Vec<(Arc<ClassInfo>, Bindings)> {
        // Memoised per revision while no class is being augmented on this
        // thread (an augmentation sees provisional declarations).
        let memoizable = AUGMENTING.with(|a| a.borrow().is_empty());
        let stamp = self.memo_stamp();
        if memoizable {
            if let Some(found) = self.hierarchies.read().get(stamp, ty) {
                return found.as_ref().clone();
            }
        }
        let out = self.hierarchy_uncached(ty);
        if memoizable && AUGMENTING.with(|a| a.borrow().is_empty()) && stamp == self.memo_stamp() {
            let weight = out.len().max(1);
            self.hierarchies
                .write()
                .insert(stamp, ty.clone(), Arc::new(out.clone()), weight);
        }
        out
    }

    fn hierarchy_uncached(&self, ty: &PhpType) -> Vec<(Arc<ClassInfo>, Bindings)> {
        let mut out: Vec<(Arc<ClassInfo>, Bindings)> = Vec::new();
        let mut mixins: Vec<PhpType> = Vec::new();
        for member in intersections::components(ty) {
            if let PhpType::AnonymousClass(identity) = member {
                if self.anonymous_class(identity).is_some() {
                    self.walk(identity.key(), &[], &mut out, &mut mixins, 0);
                }
            } else if let PhpType::EnumCase { fqn, .. } = member {
                self.walk(fqn, &[], &mut out, &mut mixins, 0);
            } else if let PhpType::Named { fqn, args } = member {
                self.walk(fqn, args, &mut out, &mut mixins, 0);
            } else if member.callable_signature().is_some_and(|s| s.is_closure) {
                self.walk("Closure", &[], &mut out, &mut mixins, 0);
            }
        }
        let mut seen_mixins = 0;
        while seen_mixins < mixins.len() && out.len() < 256 {
            let mixin = mixins[seen_mixins].clone();
            seen_mixins += 1;
            for member in mixin.members() {
                if let PhpType::Named { fqn, args } = member {
                    self.walk(fqn, args, &mut out, &mut mixins, 0);
                }
            }
        }
        out
    }

    fn walk(
        &self,
        fqn: &str,
        args: &[PhpType],
        out: &mut Vec<(Arc<ClassInfo>, Bindings)>,
        mixins: &mut Vec<PhpType>,
        depth: usize,
    ) {
        if depth > MAX_HIERARCHY || out.len() >= 256 {
            return;
        }
        let Some(class) = self.class(fqn) else { return };
        let bindings = bind_template_arguments(&class.templates, args);
        if out
            .iter()
            .any(|(class, existing)| class.fqn.eq_ignore_ascii_case(fqn) && existing == &bindings)
        {
            return;
        }
        out.push((class.clone(), bindings.clone()));
        let args_for = |target: &str| -> Vec<PhpType> {
            class
                .supertype_args
                .iter()
                .find(|(f, _)| f.eq_ignore_ascii_case(target))
                .map(|(_, a)| a.iter().map(|t| t.substitute(None, &bindings)).collect())
                .unwrap_or_default()
        };
        for t in &class.traits {
            self.walk(t, &args_for(t), out, mixins, depth + 1);
        }
        if let Some(parent) = &class.parent {
            self.walk(parent, &args_for(parent), out, mixins, depth + 1);
        }
        for i in &class.interfaces {
            self.walk(i, &args_for(i), out, mixins, depth + 1);
        }
        for m in &class.mixins {
            let m = m.substitute(None, &bindings);
            if !mixins.contains(&m) {
                mixins.push(m);
            }
        }
    }

    /// Method exports of one class or trait, including adaptations of its
    /// directly used traits. An alias retains the original declaration location.
    fn class_methods(
        &self,
        class: Arc<ClassInfo>,
        bindings: &Bindings,
        receiver: Option<&PhpType>,
        path: &mut Vec<String>,
        used_traits: &mut Vec<String>,
        depth: usize,
    ) -> Vec<MemberRef> {
        if depth > MAX_HIERARCHY || path.iter().any(|f| f.eq_ignore_ascii_case(&class.fqn)) {
            return Vec::new();
        }
        path.push(class.fqn.clone());
        let lexical = if matches!(receiver, Some(PhpType::AnonymousClass(_))) {
            path.iter()
                .rev()
                .filter_map(|name| self.class(name))
                .find(|info| info.kind != ClassKind::Trait)
                .map(|info| info.self_type())
                .unwrap_or_else(|| class.self_type())
        } else {
            class.self_type()
        };
        let resolve = |t: &PhpType| resolve_anonymous_self(t, receiver, bindings, &lexical);
        let mut out: Vec<MemberRef> = class
            .methods
            .iter()
            .map(|m| MemberRef {
                kind: MemberKind::Method,
                name: m.name.clone(),
                class: class.clone(),
                ty: resolve_method(m, &resolve).return_type,
                is_static: m.is_static,
                visibility: m.visibility,
                location: m.location.clone(),
                magic: m.magic,
                method: Some(resolve_method(m, &resolve)),
            })
            .collect();
        let mut traits: Vec<(String, Vec<MemberRef>)> = Vec::new();
        for name in &class.traits {
            let Some(trait_class) = self.class(name) else {
                continue;
            };
            used_traits.push(trait_class.fqn.clone());
            let args: Vec<PhpType> = class
                .supertype_args
                .iter()
                .find(|(f, _)| f.eq_ignore_ascii_case(name))
                .map(|(_, args)| args.iter().map(&resolve).collect())
                .unwrap_or_default();
            let trait_bindings = bind_template_arguments(&trait_class.templates, &args);
            let methods = self.class_methods(
                trait_class,
                &trait_bindings,
                receiver,
                path,
                used_traits,
                depth + 1,
            );
            traits.push((name.clone(), methods));
        }
        let suppressed = |trait_name: &str, method: &str| {
            class.trait_precedences.iter().any(|rule| {
                rule.method.eq_ignore_ascii_case(method)
                    && rule
                        .use_traits
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(trait_name))
                    && rule
                        .instead_of
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(trait_name))
            })
        };
        for alias in &class.trait_aliases {
            let source = traits.iter().filter(|(name, _)| {
                alias
                    .use_traits
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(name))
                    && alias
                        .trait_fqn
                        .as_ref()
                        .is_none_or(|f| f.eq_ignore_ascii_case(name))
            });
            let match_method = source
                .flat_map(|(name, methods)| methods.iter().map(move |m| (name, m)))
                .find(|(name, m)| {
                    m.name.eq_ignore_ascii_case(&alias.method)
                        && (alias.trait_fqn.is_some() || !suppressed(name, &m.name))
                });
            let Some((source_name, method)) = match_method else {
                continue;
            };
            let source_name = source_name.clone();
            if let Some(new_name) = &alias.alias {
                let mut exported = method.clone();
                exported.name = new_name.clone();
                exported.visibility = alias.visibility.unwrap_or(exported.visibility);
                if let Some(info) = &mut exported.method {
                    info.name = new_name.clone();
                    info.visibility = exported.visibility;
                }
                out.push(exported);
            } else if !suppressed(&source_name, &alias.method) {
                // A visibility-only adaptation changes the original export.
                if let Some((_, methods)) = traits
                    .iter_mut()
                    .find(|(name, _)| name.eq_ignore_ascii_case(&source_name))
                {
                    if let Some(exported) = methods
                        .iter_mut()
                        .find(|m| m.name.eq_ignore_ascii_case(&alias.method))
                    {
                        if let Some(visibility) = alias.visibility {
                            exported.visibility = visibility;
                            if let Some(info) = &mut exported.method {
                                info.visibility = visibility;
                            }
                        }
                    }
                }
            }
        }
        for (name, methods) in traits {
            out.extend(methods.into_iter().filter(|m| !suppressed(&name, &m.name)));
        }
        path.pop();
        out
    }

    /// The members of `ty` resolved once (per revision) through its
    /// hierarchy; `member`/`members` read from this table.
    pub(crate) fn member_table(&self, ty: &PhpType) -> Arc<MemberTable> {
        let memoizable = Self::memoizable();
        let stamp = self.memo_stamp();
        if memoizable {
            if let Some(found) = self.member_tables.read().get(stamp, ty) {
                return found;
            }
        }
        let (methods, complete) = self.compute_methods(ty);
        let others = self.compute_others(ty);
        let table = Arc::new(MemberTable { methods, others });
        if memoizable && complete && Self::memoizable() && stamp == self.memo_stamp() {
            let weight = (table.methods.len() + table.others.len()).max(1);
            self.member_tables
                .write()
                .insert(stamp, ty.clone(), table.clone(), weight);
        }
        table
    }

    /// The methods of `ty` (hierarchy, trait adaptations, extensions);
    /// `false` when an extension lookup was cut by the recursion guard, so
    /// the result is provisional.
    fn compute_methods(&self, ty: &PhpType) -> (Vec<MemberRef>, bool) {
        let receiver = receiver_type(ty);
        let mut out: Vec<MemberRef> = Vec::new();
        let mut used_traits = Vec::new();
        for (class, bindings) in self.hierarchy(ty) {
            if class.kind == ClassKind::Trait
                && used_traits
                    .iter()
                    .any(|f: &String| f.eq_ignore_ascii_case(&class.fqn))
            {
                continue;
            }
            for member in self.class_methods(
                class,
                &bindings,
                receiver.as_ref(),
                &mut Vec::new(),
                &mut used_traits,
                0,
            ) {
                if !out
                    .iter()
                    .any(|previous| previous.name.eq_ignore_ascii_case(&member.name))
                {
                    out.push(member);
                }
            }
        }
        let entered = METHOD_RECEIVERS.with(|stack| {
            let mut stack = stack.borrow_mut();
            if stack.len() >= 16 || stack.contains(ty) {
                false
            } else {
                stack.push(ty.clone());
                true
            }
        });
        if entered {
            let _guard = ReceiverMethodsGuard;
            let extensions = self.extensions.read().clone();
            for extension in extensions {
                for member in extension.receiver_methods(self, ty).into_iter().take(4096) {
                    if member.kind == MemberKind::Method
                        && !out
                            .iter()
                            .any(|previous| previous.name.eq_ignore_ascii_case(&member.name))
                    {
                        out.push(member);
                    }
                }
            }
        }
        (out, entered)
    }

    /// The members of a value of type `ty` (first declaration of each name
    /// wins: a class's own `@method` before a parent's real method).
    pub fn members(&self, ty: &PhpType) -> Vec<MemberRef> {
        if let Some(members) = self.intersection_members(ty) {
            return members;
        }
        let table = self.member_table(ty);
        let mut out = table.methods.clone();
        out.extend(table.others.iter().cloned());
        // Structural metadata refines a nominal property with the same name;
        // methods and nominal-only properties stay available for intersections.
        for field in structural_members(ty) {
            out.retain(|member| {
                !(member.kind == MemberKind::Property && member.name == field.name)
            });
            out.push(field);
        }
        out
    }

    /// The properties and constants of `ty` through its hierarchy (first
    /// declaration of each name wins).
    fn compute_others(&self, ty: &PhpType) -> Vec<MemberRef> {
        let mut out: Vec<MemberRef> = Vec::new();
        let receiver = receiver_type(ty);
        let mut lexical = None;
        for (class, bindings) in self.hierarchy(ty) {
            if class.kind != ClassKind::Trait {
                lexical = Some(class.self_type());
            }
            let lexical = lexical.clone().unwrap_or_else(|| class.self_type());
            let resolve =
                |t: &PhpType| resolve_anonymous_self(t, receiver.as_ref(), &bindings, &lexical);
            for p in &class.properties {
                if out
                    .iter()
                    .any(|x| x.kind == MemberKind::Property && x.name == p.name)
                {
                    continue;
                }
                out.push(MemberRef {
                    kind: MemberKind::Property,
                    name: p.name.clone(),
                    class: class.clone(),
                    ty: self
                        .enum_property_type(ty, &p.name)
                        .unwrap_or_else(|| resolve(&p.ty)),
                    is_static: p.is_static,
                    visibility: p.visibility,
                    location: p.location.clone(),
                    magic: p.magic,
                    method: None,
                });
            }
            for c in &class.constants {
                let kind = if c.is_case {
                    MemberKind::EnumCase
                } else {
                    MemberKind::Constant
                };
                if out.iter().any(|x| {
                    matches!(x.kind, MemberKind::Constant | MemberKind::EnumCase)
                        && x.name == c.name
                }) {
                    continue;
                }
                out.push(MemberRef {
                    kind,
                    name: c.name.clone(),
                    class: class.clone(),
                    ty: resolve(&c.ty),
                    is_static: true,
                    visibility: c.visibility,
                    location: c.location.clone(),
                    magic: false,
                    method: None,
                });
            }
        }
        out
    }

    /// One member by kind and name (methods case-insensitively).
    pub fn member(&self, ty: &PhpType, kind: MemberKind, name: &str) -> Option<MemberRef> {
        if let Some(members) = self.intersection_members(ty) {
            return members.into_iter().find(|member| {
                member.kind == kind
                    && if kind == MemberKind::Method {
                        member.name.eq_ignore_ascii_case(name)
                    } else {
                        member.name == name
                    }
            });
        }
        if kind == MemberKind::Property {
            if let Some(field) = structural_members(ty)
                .into_iter()
                .find(|field| field.name == name)
            {
                return Some(field);
            }
        }
        let table = self.member_table(ty);
        match kind {
            MemberKind::Method => table
                .methods
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(name))
                .cloned(),
            MemberKind::Property => table
                .others
                .iter()
                .find(|m| m.kind == MemberKind::Property && m.name == name)
                .cloned(),
            MemberKind::Constant | MemberKind::EnumCase => table
                .others
                .iter()
                .find(|m| {
                    matches!(m.kind, MemberKind::Constant | MemberKind::EnumCase) && m.name == name
                })
                .cloned(),
        }
    }
}

fn resolve_anonymous_self(
    ty: &PhpType,
    receiver: Option<&PhpType>,
    bindings: &Bindings,
    lexical: &PhpType,
) -> PhpType {
    if matches!(receiver, Some(PhpType::AnonymousClass(_))) {
        super::types::replace_type(ty, &PhpType::SelfType, lexical).substitute(receiver, bindings)
    } else {
        ty.substitute(receiver, bindings)
    }
}

/// `m` with its parameter and return types resolved for the receiver.
fn resolve_method(m: &MethodInfo, resolve: &impl Fn(&PhpType) -> PhpType) -> MethodInfo {
    let mut m = m.clone();
    // Protect method-local templates from class bindings of the same name.
    let hidden: Vec<_> = m
        .templates
        .iter()
        .map(|name| (name.clone(), PhpType::Template(format!("\0method:{name}"))))
        .collect();
    let restored: Vec<_> = m
        .templates
        .iter()
        .map(|name| (format!("\0method:{name}"), PhpType::Template(name.clone())))
        .collect();
    let scoped = |ty: &PhpType| {
        let masked = ty.substitute_templates(&hidden);
        resolve(&masked).substitute_templates(&restored)
    };
    for p in &mut m.params {
        p.ty = scoped(&p.ty);
    }
    m.return_type = scoped(&m.return_type);
    m
}

/// The type `static`/`self` resolve to for members of `ty`: the class
/// types in it (with their arguments).
fn receiver_type(ty: &PhpType) -> Option<PhpType> {
    let classes: Vec<PhpType> = ty
        .members()
        .into_iter()
        .filter_map(|t| match t {
            PhpType::EnumCase { fqn, .. } => Some(PhpType::named(fqn)),
            PhpType::AnonymousClass(_) | PhpType::Named { .. } => Some(t.clone()),
            PhpType::CallableSignature(signature) if signature.is_closure => {
                Some(PhpType::named("Closure"))
            }
            _ => None,
        })
        .collect();
    (!classes.is_empty()).then(|| PhpType::union(classes))
}

/// Access to a project index held by the caller (the IDE keeps it inside
/// its build record).
pub trait IndexHandle: Send + Sync {
    fn php_index(&self) -> &rustphp_index::php::PhpIndex;
}

impl IndexHandle for rustphp_index::php::PhpIndex {
    fn php_index(&self) -> &rustphp_index::php::PhpIndex {
        self
    }
}

/// Declarations from the project index (`rustphp_index::php::PhpIndex`,
/// with the runtime stubs and the stub-extension/language-level filter);
/// file texts from disk.
pub struct IndexSource {
    pub index: Arc<dyn IndexHandle>,
    pub filter: rustphp_index::php::PhpIndexFilter,
}

impl PhpSource for IndexSource {
    fn language_level(&self) -> Option<(u8, u8)> {
        self.filter.language_level
    }

    fn namespace_files(&self, namespace: &str) -> Option<NamespaceFiles> {
        Some(NamespaceFiles {
            files: self
                .index
                .php_index()
                .namespace_files(namespace, &self.filter)
                .iter()
                .map(|file| file.path.clone())
                .collect(),
            complete: true,
        })
    }

    fn origin(&self, path: &Path) -> Option<SymbolScope> {
        use rustphp_index::php::PhpOrigin;
        self.index
            .php_index()
            .file(path)
            .map(|file| match &file.origin {
                PhpOrigin::Project => SymbolScope::Project,
                PhpOrigin::Stub(_) => SymbolScope::Runtime,
                _ => SymbolScope::Library,
            })
    }

    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.index
            .php_index()
            .classes(fqn, &self.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.index
            .php_index()
            .functions(fqn, &self.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.index
            .php_index()
            .constants(fqn, &self.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn reads_disk(&self) -> bool {
        true
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        std::fs::read_to_string(path).ok().map(Arc::from)
    }
    fn meta_files(&self) -> Vec<PathBuf> {
        self.index
            .php_index()
            .files()
            .iter()
            .map(|f| &f.path)
            .filter(|p| super::meta::is_meta_file(p))
            .cloned()
            .collect()
    }
    fn symbols(&self, first: &str, limit: usize) -> Vec<SymbolEntry> {
        use rustphp_index::php::{PhpHit, PhpOrigin, PhpSymbolKind as K};
        let mut seen: rustc_hash::FxHashSet<(SymbolKind, String)> = Default::default();
        let mut out = Vec::new();
        // The result is the first `limit` entries by (scope, order found):
        // once `limit` project entries are in, no later one can enter.
        let mut project = 0;
        // Files are sorted by origin (project, vendor, …, stubs).
        for file in self.index.php_index().files() {
            if project >= limit {
                break;
            }
            let scope = match file.origin {
                PhpOrigin::Project => SymbolScope::Project,
                PhpOrigin::Stub(_) => SymbolScope::Runtime,
                _ => SymbolScope::Library,
            };
            for symbol in &file.symbols {
                let kind = match symbol.kind {
                    K::Class => SymbolKind::Class,
                    K::Interface => SymbolKind::Interface,
                    K::Trait => SymbolKind::Trait,
                    K::Enum => SymbolKind::Enum,
                    K::Function => SymbolKind::Function,
                    K::Constant => SymbolKind::Constant,
                    _ => continue,
                };
                if !first_matches(&symbol.name, first)
                    || !self.filter.admits(&PhpHit { symbol, file })
                {
                    continue;
                }
                let key = if kind == SymbolKind::Constant {
                    symbol.fqn.clone()
                } else {
                    symbol.fqn.to_ascii_lowercase()
                };
                if seen.insert((kind, key)) {
                    project += usize::from(scope == SymbolScope::Project);
                    out.push(SymbolEntry {
                        kind,
                        fqn: symbol.fqn.trim_start_matches('\\').to_string(),
                        scope,
                        deprecated: symbol.deprecated,
                    });
                    if project >= limit {
                        break;
                    }
                }
            }
        }
        out.sort_by_key(|e| e.scope);
        out.truncate(limit);
        out
    }
    fn direct_subtypes(&self, fqn: &str) -> Vec<String> {
        let mut out = Vec::new();
        for file in self.index.php_index().files() {
            for symbol in &file.symbols {
                if symbol.kind.is_class_like()
                    && symbol
                        .extends
                        .iter()
                        .chain(&symbol.implements)
                        .any(|s| s.trim_start_matches('\\').eq_ignore_ascii_case(fqn))
                    && !out.contains(&symbol.fqn)
                {
                    out.push(symbol.fqn.clone());
                }
            }
        }
        out
    }
}

// Defaults carry the lexical parent but the same receiver semantics used by
// normal member lookup for self/static. Traverse containers without erasing
// method templates that will be bound later at the call site.
fn template_context(
    ty: &PhpType,
    receiver: Option<&PhpType>,
    parent: Option<&PhpType>,
    bindings: &[(String, PhpType)],
) -> PhpType {
    let sub = |t: &PhpType| template_context(t, receiver, parent, bindings);
    match ty {
        PhpType::Dependent(operator) => {
            let mapped = operator.map_types(sub);
            mapped
                .reduce()
                .unwrap_or_else(|| PhpType::dependent(mapped))
        }
        PhpType::SelfType | PhpType::Static => receiver.cloned().unwrap_or(PhpType::Mixed),
        PhpType::Parent => parent.cloned().unwrap_or(PhpType::Mixed),
        PhpType::Array { key, value } => PhpType::array(sub(key), sub(value)),
        PhpType::Collection(facts) => PhpType::Collection(Box::new(facts.map_types(sub))),
        PhpType::Iterable { key, value } => PhpType::Iterable {
            key: Box::new(sub(key)),
            value: Box::new(sub(value)),
        },
        PhpType::Named { fqn, args } => PhpType::Named {
            fqn: fqn.clone(),
            args: args.iter().map(sub).collect(),
        },
        PhpType::Shape(fields) | PhpType::ObjectShape(fields) => {
            let fields = fields
                .iter()
                .map(|(name, ty, optional)| (name.clone(), sub(ty), *optional))
                .collect();
            if matches!(ty, PhpType::Shape(_)) {
                PhpType::Shape(fields)
            } else {
                PhpType::ObjectShape(fields)
            }
        }
        PhpType::ClassString(Some(inner)) => PhpType::ClassString(Some(Box::new(sub(inner)))),
        PhpType::Union(types) => PhpType::union(types.iter().map(sub)),
        PhpType::Intersection(types) => PhpType::Intersection(types.iter().map(sub).collect()),
        PhpType::CallableSignature(signature) => {
            PhpType::CallableSignature(Box::new(signature.map_types(sub)))
        }
        PhpType::Template(name) => bindings
            .iter()
            .find(|(n, _)| n == name)
            .map_or_else(|| ty.clone(), |(_, t)| t.clone()),
        _ => ty.clone(),
    }
}
fn template_bound(db: &PhpDb, value: &PhpType, bound: &PhpType, depth: u8) -> bool {
    use PhpType as P;
    if matches!(value, P::Dependent(_)) || matches!(bound, P::Dependent(_)) {
        let context = super::types::DependentContext::default();
        let value = db.evaluate_dependent_type(value, &context);
        let bound = db.evaluate_dependent_type(bound, &context);
        if matches!(value, P::Dependent(_) | P::Mixed) || matches!(bound, P::Dependent(_)) {
            return false;
        }
        return template_bound(db, &value, &bound, depth + 1);
    }
    if let Some(relation) = db.enum_case_compatible(value, bound) {
        return relation;
    }
    if let Some(relation) = super::types::scalar_compatible(value, bound) {
        return relation;
    }
    if depth >= 64 {
        return false;
    }
    if matches!(bound, P::Mixed) || value == bound && !matches!(value, P::Named { .. }) {
        return true;
    }
    if !value.is_known() {
        return false;
    }
    let accepts = |v: &P, b: &P| template_bound(db, v, b, depth + 1);
    if value.collection_view().is_some() && bound.collection_view().is_some() {
        return super::types::collection_compatible(value, bound, |v, b| Some(accepts(v, b)))
            == Some(true);
    }
    if value.collection_view().is_some() && matches!(bound, P::Iterable { .. }) {
        return db.generic_compatible(value, bound) == Some(true);
    }

    match (value, bound) {
        (P::Union(items), _) => items.iter().all(|v| accepts(v, bound)),
        (_, P::Union(items)) => items.iter().any(|b| accepts(value, b)),
        (_, P::Intersection(items)) => items.iter().all(|b| accepts(value, b)),
        (P::Intersection(items), _) => items.iter().any(|v| accepts(v, bound)),
        (P::Named { .. }, P::Named { .. }) => db.generic_compatible(value, bound) == Some(true),
        (P::CallableSignature(value), P::CallableSignature(bound)) => {
            super::types::callable_compatible(value, bound, |v, b| Some(accepts(v, b)))
                == Some(true)
        }
        (P::CallableSignature(_), P::Callable) => true,
        (P::CallableSignature(signature), P::Named { fqn, .. }) => {
            signature.is_closure && fqn.eq_ignore_ascii_case("Closure")
        }
        (P::CallableSignature(signature), P::Object) => signature.is_closure,
        (P::Named { .. } | P::ObjectShape(_), P::Object) => true,
        (P::Named { fqn, .. }, P::Callable) => {
            fqn.eq_ignore_ascii_case("Closure")
                || db.member(value, MemberKind::Method, "__invoke").is_some()
        }
        (P::True | P::False, P::Bool) | (P::Int, P::Float) | (P::ClassString(_), P::String) => true,
        (P::ClassString(Some(v)), P::ClassString(Some(b))) => accepts(v, b),
        (P::ClassString(_), P::ClassString(None)) => true,
        (
            P::Array { key, value },
            P::Array { key: bk, value: bv } | P::Iterable { key: bk, value: bv },
        )
        | (P::Iterable { key, value }, P::Iterable { key: bk, value: bv }) => {
            accepts(key, bk) && accepts(value, bv)
        }
        (P::Shape(_), P::Array { key: bk, value: bv } | P::Iterable { key: bk, value: bv }) => {
            let (key, item) = value.iteration();
            accepts(&key, bk) && accepts(&item, bv)
        }
        _ => false,
    }
}

/// IDE autocompletion stubs such as yii2-app's `config/__autocomplete.php`
/// redeclare a framework class (`class Yii { @var … $app }`) only to add
/// member types; the real declaration stays authoritative.
fn is_autocomplete_stub(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("__autocomplete.php"))
}

/// `real` with the stub's members it does not declare itself (the stub's
/// typed `$app` next to `Yii::createObject()` from `BaseYii`).
fn merge_autocomplete_stub(real: &Arc<ClassInfo>, stub: &ClassInfo) -> Arc<ClassInfo> {
    let mut merged = ClassInfo::clone(real);
    for property in &stub.properties {
        match merged
            .properties
            .iter_mut()
            .find(|p| p.name == property.name)
        {
            Some(existing) => *existing = property.clone(),
            None => merged.properties.push(property.clone()),
        }
    }
    for method in &stub.methods {
        if !merged
            .methods
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(&method.name))
        {
            merged.methods.push(method.clone());
        }
    }
    merged.mixins.extend(stub.mixins.iter().cloned());
    Arc::new(merged)
}

#[cfg(test)]
mod tests {

    #[test]
    fn functions_select_active_native_stub_variants_and_keep_removed_fallbacks() {
        let source = Arc::new(MemorySource::new());
        source.insert(
            "/p/stubs/variants.php",
            r"<?php
#[\Until('8.2')] function run(): ?bool {}
#[\Since('8.2')] function run(): false|null {}
#[\Until('8.0')] function removed() {}
",
        );
        let db = PhpDb::new(source.clone());
        source.set_language_level(Some((8, 1)));
        let old = db.function("run").unwrap().location.clone();
        source.set_language_level(Some((8, 2)));
        let current = db.function("run").unwrap().location.clone();
        assert_ne!(old, current);
        assert_eq!(db.function_at_level("run", (8, 1)).unwrap().location, old);
        assert!(db.function("removed").is_some());
        source.set_language_level(None);
        assert_eq!(db.function("run").unwrap().location, current);
    }

    #[test]
    fn untrusted_sources_hide_rustphp_meta_files() {
        let source = MemorySource::new();
        source.insert("/p/.rustphp.meta.php", "<?php\nnamespace RUSTPHP_META;\n");
        source.insert("/p/A.php", "<?php\nclass A {}\n");
        let source: Arc<dyn PhpSource> = Arc::new(source);
        assert_eq!(source.meta_files().len(), 1);
        let untrusted = WithoutMeta(source);
        assert!(untrusted.meta_files().is_empty());
        assert_eq!(untrusted.class_files("A").len(), 1);
    }

    use super::*;

    pub(crate) fn db(files: &[(&str, &str)]) -> PhpDb {
        let source = MemorySource::new();
        for (path, text) in files {
            source.insert(*path, text);
        }
        PhpDb::new(Arc::new(source))
    }

    #[test]
    fn adopted_overlays_keep_their_parse_model_and_namespaces() {
        let path = Path::new("/p/A.php");
        let previous = db(&[("/p/A.php", "<?php\n")]);
        let text = "<?php\nnamespace Acme\\Edit;\nclass Draft {}\n$x = 1;\n";
        previous.set_overlay(path, text);
        let fresh = db(&[("/p/A.php", "<?php\n")]);
        fresh.adopt_overlays(&previous);
        assert_eq!(fresh.text(path).as_deref(), Some(text));
        let (old, new) = (previous.parse(path).unwrap(), fresh.parse(path).unwrap());
        assert!(
            std::ptr::eq(&*old.syntax_node().green(), &*new.syntax_node().green()),
            "the parse is shared, not redone"
        );
        assert!(Arc::ptr_eq(
            &previous.file_model(path).unwrap(),
            &fresh.file_model(path).unwrap()
        ));
        assert!(fresh.class("Acme\\Edit\\Draft").is_some());
        assert_eq!(fresh.namespace_exists("Acme\\Edit"), Some(true));
        // Later edits reparse from the adopted tree.
        fresh.set_overlay(path, &format!("{text}$y = 2;\n"));
        assert!(fresh
            .parse(path)
            .unwrap()
            .syntax_node()
            .text()
            .to_string()
            .ends_with("$y = 2;\n"));
    }

    #[test]
    fn overlay_edits_reparse_incrementally_and_equal_full_parses() {
        let path = Path::new("/p/A.php");
        let db = db(&[("/p/A.php", "<?php class A { function m() { return 1; } }\n")]);
        let texts = [
            "<?php\nclass A {\n    function m() {\n        return 1;\n    }\n}\nfunction f() {}\n",
            // A body edit (block re-parse).
            "<?php\nclass A {\n    function m() {\n        return 12;\n    }\n}\nfunction f() {}\n",
            // A syntax error typed inside the body, then fixed.
            "<?php\nclass A {\n    function m() {\n        return 12\n    }\n}\nfunction f() {}\n",
            "<?php\nclass A {\n    function m() {\n        return 12;\n    }\n}\nfunction f() {}\n",
            // A file-level statement between unchanged guards.
            "<?php\nclass A {\n    function m() {\n        return 12;\n    }\n}\nconst K = 1;\nfunction f() {}\n",
            // A declaration rename (full parse) changes the overlay's classes.
            "<?php\nclass B {\n    function m() {\n        return 12;\n    }\n}\nconst K = 1;\nfunction f() {}\n",
        ];
        for text in texts {
            db.set_overlay(path, text);
            let incremental = db.parse(path).unwrap();
            let full = parse(text);
            assert_eq!(
                incremental.green(),
                full.green(),
                "tree differs for {text:?}"
            );
            assert_eq!(
                incremental.errors(),
                full.errors(),
                "errors differ for {text:?}"
            );
            // The overlay's parse is served from the cache (same text pointer).
            let cached = db.parses.read().get(path).cloned().unwrap();
            assert!(Arc::ptr_eq(&cached.0, &db.text(path).unwrap()));
        }
        assert!(db.declared_class("A").is_none());
        assert!(db.declared_class("B").is_some());
        db.remove_overlay(path);
        assert!(db.declared_class("A").is_some());
    }

    #[test]
    fn parse_cache_keeps_the_hot_file_while_others_turn_over() {
        let files: Vec<(String, String)> = (0..600)
            .map(|i| (format!("/p/F{i}.php"), format!("<?php class F{i} {{}}\n")))
            .collect();
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let db = db(&refs);
        let hot = Path::new("/p/F0.php");
        let first = db.parse(hot).unwrap().syntax_node();
        for (i, (path, _)) in files.iter().enumerate().skip(1) {
            db.parse(Path::new(path)).unwrap();
            if i % 50 == 0 {
                // The file being edited is used again and again.
                db.parse(hot).unwrap();
            }
        }
        let again = db.parse(hot).unwrap().syntax_node();
        assert!(
            std::ptr::eq(first.green().as_ref(), again.green().as_ref()),
            "the recently used parse survives cache turnover"
        );
        assert!(db.parses.read().len() <= MAX_PARSES / PARSE_UNIT);
        // A cold file was evicted and is parsed again on demand.
        assert!(db.parses.read().get(Path::new("/p/F1.php")).is_none());
        assert!(db.parse(Path::new("/p/F1.php")).is_some());
    }

    #[test]
    fn parse_cache_is_bounded_by_source_size() {
        let body = "    public function m(): int { return 1; }\n".repeat(2500);
        let files: Vec<(String, String)> = (0..120)
            .map(|i| {
                (
                    format!("/p/Big{i}.php"),
                    format!("<?php class Big{i} {{\n{body}}}\n"),
                )
            })
            .collect();
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let db = db(&refs);
        for (path, _) in &files {
            db.parse(Path::new(path)).unwrap();
        }
        let size = files[0].1.len();
        assert!(size > 100_000);
        // ~100 KB files: far fewer than 256 parses are kept.
        assert!(db.parses.read().len() <= MAX_PARSES / size + 1);
        assert!(db.parses.read().len() >= 8);
    }

    #[test]
    fn hierarchy_traits_interfaces_mixins_and_generics() {
        let db = db(&[
            (
                "/p/Base.php",
                "<?php namespace App;\n/** @template T */\nabstract class Base implements Countable { use Helpers;\n /** @return T */ public function first() {}\n public function fluent(): static { return $this; }\n public $shared = 1; }\n",
            ),
            ("/p/Helpers.php", "<?php namespace App;\ntrait Helpers { public function help(): string {} }\n"),
            ("/p/Countable.php", "<?php namespace App;\ninterface Countable { public function count(): int; }\n"),
            (
                "/p/Users.php",
                "<?php namespace App;\n/**\n * @extends Base<User>\n * @method User magic()\n * @property-read int $total\n * @mixin Extra\n */\nclass Users extends Base { public function first(): ?User {} }\n",
            ),
            ("/p/Extra.php", "<?php namespace App;\nclass Extra { public function extra(): bool {} }\n"),
            ("/p/Posts.php", "<?php namespace App;\n/** @extends Base<Post> */\nclass Posts extends Base {}\n"),
        ]);
        let users = PhpType::named("App\\Users");
        let names: Vec<String> = db
            .hierarchy(&users)
            .iter()
            .map(|(c, _)| c.fqn.clone())
            .collect();
        assert_eq!(
            names,
            [
                "App\\Users",
                "App\\Base",
                "App\\Helpers",
                "App\\Countable",
                "App\\Extra"
            ]
        );
        let member = |ty: &PhpType, kind, name| db.member(ty, kind, name).map(|m| m.ty.to_string());
        // The override wins over the generic parent method.
        assert_eq!(
            member(&users, MemberKind::Method, "first").as_deref(),
            Some("\\App\\User|null")
        );
        // `static` resolves to the receiver; templates to the @extends argument.
        assert_eq!(
            member(&users, MemberKind::Method, "fluent").as_deref(),
            Some("\\App\\Users")
        );
        let posts = PhpType::named("App\\Posts");
        assert_eq!(
            member(&posts, MemberKind::Method, "first").as_deref(),
            Some("\\App\\Post")
        );
        assert_eq!(
            member(&users, MemberKind::Method, "HELP").as_deref(),
            Some("string")
        );
        assert_eq!(
            member(&users, MemberKind::Method, "count").as_deref(),
            Some("int")
        );
        assert_eq!(
            member(&users, MemberKind::Method, "magic").as_deref(),
            Some("\\App\\User")
        );
        assert_eq!(
            member(&users, MemberKind::Method, "extra").as_deref(),
            Some("bool")
        );
        assert_eq!(
            member(&users, MemberKind::Property, "total").as_deref(),
            Some("int")
        );
        assert_eq!(
            member(&users, MemberKind::Property, "shared").as_deref(),
            Some("1")
        );
        let all = db.members(&users);
        assert!(all.iter().filter(|m| m.name == "first").count() == 1);
        assert!(db.is_subclass("App\\Users", "app\\countable"));
        assert!(!db.is_subclass("App\\Extra", "App\\Base"));
    }

    #[test]
    fn omitted_generic_defaults_resolve_through_hierarchy() {
        let db = db(&[(
            "/p/Generics.php",
            r#"<?php
/**
 * @template TModel = string
 * @template TValue = array<int, TModel>
 */
class Box {
    /** @return TValue */ public function value() {}
}
/** @extends Box<bool> */ class BoolBox extends Box {}
/**
 * @template TKey = int
 * @template TValue = array<TKey, string>
 */
trait Items {
    /** @return TValue */ public function items() {}
}
/** @use Items<string> */ class Inventory { use Items; }
"#,
        )]);
        let value = |class: &str, name: &str| {
            db.member(&PhpType::named(class), MemberKind::Method, name)
                .map(|member| member.ty)
        };
        assert_eq!(
            value("Box", "value"),
            Some(PhpType::array(PhpType::Int, PhpType::String))
        );
        assert_eq!(
            value("BoolBox", "value"),
            Some(PhpType::array(PhpType::Int, PhpType::Bool))
        );
        assert_eq!(
            value("Inventory", "items"),
            Some(PhpType::array(PhpType::String, PhpType::String))
        );
    }

    #[test]
    fn trait_precedence_alias_and_visibility_apply_to_both_member_apis() {
        let db = db(&[(
            "/p/Traits.php",
            r#"<?php
trait First {
    public function clash(): int {}
    public function alone(): bool {}
}
trait Second {
    public function clash(): string {}
    public function other(): float {}
}
class Example {
    use First, Second {
        First::clash insteadof Second;
        Second::clash as losingClash;
        First::clash as private hiddenClash;
        clash as protected;
        Second::other as protected renamedOther;
    }
}
class OverrideExample {
    use First, Second {
        First::clash insteadof Second;
        Second::clash as losingClash;
    }
    public function clash(): bool {}
}
"#,
        )]);
        let example = PhpType::named("Example");
        let method = |name: &str| db.member(&example, MemberKind::Method, name).unwrap();
        assert_eq!(method("CLASH").ty, PhpType::Int);
        assert_eq!(method("clash").visibility, Visibility::Protected);
        assert_eq!(
            method("clash").method.unwrap().visibility,
            Visibility::Protected
        );
        assert_eq!(method("losingClash").ty, PhpType::String);
        assert_eq!(method("hiddenClash").visibility, Visibility::Private);
        assert_eq!(method("hiddenClash").ty, PhpType::Int);
        assert_eq!(method("renamedOther").visibility, Visibility::Protected);
        assert_eq!(method("other").visibility, Visibility::Public);
        assert_eq!(method("alone").ty, PhpType::Bool);
        let all = db.members(&example);
        for name in [
            "clash",
            "losingClash",
            "hiddenClash",
            "renamedOther",
            "alone",
        ] {
            assert_eq!(
                all.iter()
                    .filter(|member| member.name.eq_ignore_ascii_case(name))
                    .count(),
                1,
                "{name} must have exactly one export"
            );
            assert_eq!(
                all.iter()
                    .find(|member| member.name.eq_ignore_ascii_case(name))
                    .unwrap()
                    .ty,
                method(name).ty
            );
        }
        let overridden = PhpType::named("OverrideExample");
        assert_eq!(
            db.member(&overridden, MemberKind::Method, "clash")
                .unwrap()
                .ty,
            PhpType::Bool
        );
        assert_eq!(
            db.member(&overridden, MemberKind::Method, "losingClash")
                .unwrap()
                .ty,
            PhpType::String
        );
    }

    #[test]
    fn cycles_terminate() {
        let db = db(&[
            ("/p/A.php", "<?php class A extends B {}"),
            ("/p/B.php", "<?php class B extends A {}"),
        ]);
        assert_eq!(db.hierarchy(&PhpType::named("A")).len(), 2);
    }
    #[test]
    fn edited_overlay_invalidates_memoised_lookups() {
        let db = db(&[
            ("/p/A.php", "<?php class A { function m(): int {} }"),
            ("/p/B.php", "<?php class B extends A {}"),
        ]);
        let b = PhpType::named("B");
        let revision = db.revision();
        assert_eq!(
            db.member(&b, MemberKind::Method, "m").unwrap().ty,
            PhpType::Int
        );
        assert_eq!(db.hierarchy(&b).len(), 2);
        assert!(db.declared_class("C").is_none());
        // Memo hits: the same objects come back.
        let first = db.declared_class("A").unwrap();
        assert!(Arc::ptr_eq(&first, &db.declared_class("a").unwrap()));
        assert_eq!(db.revision(), revision);

        // An edited declaration changes the member and the hierarchy.
        db.set_overlay(
            "/p/A.php",
            "<?php class A extends C { function m(): string {} function n(): bool {} }",
        );
        assert_ne!(db.revision(), revision);
        assert_eq!(
            db.member(&b, MemberKind::Method, "m").unwrap().ty,
            PhpType::String
        );
        assert_eq!(
            db.member(&b, MemberKind::Method, "n").unwrap().ty,
            PhpType::Bool
        );
        assert!(db.declared_class("C").is_none());
        assert_eq!(db.hierarchy(&b).len(), 2);
        // A new declaration in an unsaved file resolves a memoised miss.
        db.set_overlay("/p/C.php", "<?php class C { const K = 1; }");
        assert!(db.declared_class("C").is_some());
        assert_eq!(db.hierarchy(&b).len(), 3);
        assert_eq!(
            db.member(&b, MemberKind::Constant, "K").unwrap().ty,
            PhpType::IntLiteral(1)
        );
        assert!(db
            .members(&b)
            .iter()
            .any(|m| m.kind == MemberKind::Constant && m.name == "K"));
        // Closing the editors restores the files on the source.
        db.remove_overlay(Path::new("/p/A.php"));
        db.remove_overlay(Path::new("/p/C.php"));
        assert_eq!(
            db.member(&b, MemberKind::Method, "m").unwrap().ty,
            PhpType::Int
        );
        assert!(db.member(&b, MemberKind::Method, "n").is_none());
        assert!(db.declared_class("C").is_none());
        assert_eq!(db.hierarchy(&b).len(), 2);
    }

    #[test]
    fn source_changes_invalidate_memoised_lookups() {
        let source = Arc::new(MemorySource::new());
        source.insert("/p/A.php", "<?php class A { public int $p; }");
        let db = PhpDb::new(source.clone());
        let a = PhpType::named("A");
        assert_eq!(
            db.member(&a, MemberKind::Property, "p").unwrap().ty,
            PhpType::Int
        );
        assert!(db.declared_class("B").is_none());
        assert!(db.member(&a, MemberKind::Method, "m").is_none());
        source.insert("/p/A.php", "<?php class A extends B { public string $p; }");
        source.insert("/p/B.php", "<?php class B { function m(): float {} }");
        assert_eq!(
            db.member(&a, MemberKind::Property, "p").unwrap().ty,
            PhpType::String
        );
        assert!(db.declared_class("B").is_some());
        assert_eq!(
            db.member(&a, MemberKind::Method, "m").unwrap().ty,
            PhpType::Float
        );
        assert_eq!(db.hierarchy(&a).len(), 2);
        // Re-inserting the same text keeps the models (hashed once).
        let model = db.file_model(Path::new("/p/B.php")).unwrap();
        source.insert("/p/B.php", "<?php class B { function m(): float {} }");
        assert!(Arc::ptr_eq(
            &model,
            &db.file_model(Path::new("/p/B.php")).unwrap()
        ));
    }

    #[test]
    fn inferred_returns_are_memoised_per_revision() {
        let path = Path::new("/p/f.php");
        let text = "<?php function g() { return 1; }\nfunction f() { return g(); }\n$x = f();";
        let db = db(&[("/p/f.php", text)]);
        let offset = rustphp_core::TextSize::new(text.find("f();").unwrap() as u32);
        assert_eq!(
            super::super::query::type_at(&db, path, offset),
            Some(PhpType::IntLiteral(1))
        );
        assert_eq!(
            super::super::query::type_at(&db, path, offset),
            Some(PhpType::IntLiteral(1))
        );
        assert!(!db.inferred_returns.read().map.is_empty());
        db.set_overlay(path, &text.replace("return 1;", "return 's';"));
        assert_eq!(
            super::super::query::type_at(&db, path, offset),
            Some(PhpType::StringLiteral("s".into()))
        );
        db.remove_overlay(path);
        assert_eq!(
            super::super::query::type_at(&db, path, offset),
            Some(PhpType::IntLiteral(1))
        );
    }
}
