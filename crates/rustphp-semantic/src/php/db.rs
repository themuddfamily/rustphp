//! The PHP semantic database: where declarations live, cached per-file
//! models and parses, and member lookup through the class hierarchy
//! (parents, traits, interfaces, `@mixin`, `@property`/`@method`), with
//! `static`/`self` and generic template arguments resolved for the receiver.
//!
//! Declarations are found through a [`PhpSource`]: the project index
//! (`rustphp_index::php`, with the bundled rustphp-stubs) in the IDE, or an
//! in-memory set of files ([`MemorySource`]) in tests and tools. Open editor
//! buffers override files on disk ([`PhpDb::set_overlay`]).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use rustc_hash::{FxHashMap, FxHasher};
use rustphp_syntax::php::{parse, PhpParse};

use super::model::{
    self, ClassInfo, ConstInfo, FileModel, FunctionInfo, Location, MethodInfo, Visibility,
};
use super::types::PhpType;

/// Where declarations live and what files contain.
pub trait PhpSource: Send + Sync {
    /// Files declaring the class-like `fqn` (best first).
    fn class_files(&self, fqn: &str) -> Vec<PathBuf>;
    fn function_files(&self, fqn: &str) -> Vec<PathBuf>;
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf>;
    /// The text of a file.
    fn read(&self, path: &Path) -> Option<Arc<str>>;
}

/// Files held in memory, indexed by parsing them.
#[derive(Default)]
pub struct MemorySource {
    files: RwLock<FxHashMap<PathBuf, Arc<str>>>,
    classes: RwLock<FxHashMap<String, Vec<PathBuf>>>,
    functions: RwLock<FxHashMap<String, Vec<PathBuf>>>,
    constants: RwLock<FxHashMap<String, Vec<PathBuf>>>,
}

impl MemorySource {
    pub fn new() -> Self {
        Self::default()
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
        self.files.write().insert(path, Arc::from(text));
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

/// Template bindings of a class in the hierarchy walk.
type Bindings = Vec<(String, PhpType)>;

fn hash(text: &str) -> u64 {
    let mut h = FxHasher::default();
    text.hash(&mut h);
    h.finish()
}

/// The PHP semantic database.
pub struct PhpDb {
    source: Arc<dyn PhpSource>,
    overlay: RwLock<FxHashMap<PathBuf, Arc<str>>>,
    models: RwLock<FxHashMap<PathBuf, (u64, Arc<FileModel>)>>,
    parses: RwLock<FxHashMap<PathBuf, (u64, PhpParse)>>,
}

/// How deep the hierarchy walk goes (cycles and pathological chains).
const MAX_HIERARCHY: usize = 24;

impl PhpDb {
    pub fn new(source: Arc<dyn PhpSource>) -> Self {
        PhpDb {
            source,
            overlay: RwLock::new(FxHashMap::default()),
            models: RwLock::new(FxHashMap::default()),
            parses: RwLock::new(FxHashMap::default()),
        }
    }

    pub fn source(&self) -> &Arc<dyn PhpSource> {
        &self.source
    }

    /// Uses `text` for `path` instead of the source (an open editor buffer).
    pub fn set_overlay(&self, path: impl Into<PathBuf>, text: &str) {
        self.overlay.write().insert(path.into(), Arc::from(text));
    }

    pub fn remove_overlay(&self, path: &Path) {
        self.overlay.write().remove(path);
    }

    pub fn text(&self, path: &Path) -> Option<Arc<str>> {
        if let Some(t) = self.overlay.read().get(path) {
            return Some(t.clone());
        }
        self.source.read(path)
    }

    /// The parse of a file (cached by content).
    pub fn parse(&self, path: &Path) -> Option<PhpParse> {
        let text = self.text(path)?;
        let h = hash(&text);
        if let Some((cached, parse)) = self.parses.read().get(path) {
            if *cached == h {
                return Some(parse.clone());
            }
        }
        let parse = parse(&text);
        let mut parses = self.parses.write();
        // Keep the cache bounded: parses are only needed for files being
        // analysed (models are what other files need).
        if parses.len() > 256 {
            parses.clear();
        }
        parses.insert(path.to_path_buf(), (h, parse.clone()));
        Some(parse)
    }

    /// The declarations of a file (cached by content).
    pub fn file_model(&self, path: &Path) -> Option<Arc<FileModel>> {
        let text = self.text(path)?;
        let h = hash(&text);
        if let Some((cached, model)) = self.models.read().get(path) {
            if *cached == h {
                return Some(model.clone());
            }
        }
        let parse = parse(&text);
        let model = Arc::new(model::build(path, &parse.syntax_node()));
        self.models
            .write()
            .insert(path.to_path_buf(), (h, model.clone()));
        Some(model)
    }

    /// The class, interface, trait or enum `fqn` (case-insensitive).
    pub fn class(&self, fqn: &str) -> Option<Arc<ClassInfo>> {
        let fqn = fqn.trim_start_matches('\\');
        for path in self.source.class_files(fqn) {
            if let Some(model) = self.file_model(&path) {
                if let Some(c) = model
                    .classes
                    .iter()
                    .find(|c| c.fqn.eq_ignore_ascii_case(fqn))
                {
                    return Some(c.clone());
                }
            }
        }
        None
    }

    pub fn function(&self, fqn: &str) -> Option<Arc<FunctionInfo>> {
        let fqn = fqn.trim_start_matches('\\');
        for path in self.source.function_files(fqn) {
            if let Some(model) = self.file_model(&path) {
                if let Some(f) = model
                    .functions
                    .iter()
                    .find(|f| f.fqn.eq_ignore_ascii_case(fqn))
                {
                    return Some(f.clone());
                }
            }
        }
        None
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
        None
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
        let mut out: Vec<(Arc<ClassInfo>, Bindings)> = Vec::new();
        let mut mixins: Vec<PhpType> = Vec::new();
        for member in ty.members() {
            if let PhpType::Named { fqn, args } = member {
                self.walk(fqn, args, &mut out, &mut mixins, 0);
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
        if depth > MAX_HIERARCHY || out.iter().any(|(c, _)| c.fqn.eq_ignore_ascii_case(fqn)) {
            return;
        }
        let Some(class) = self.class(fqn) else { return };
        let bindings: Bindings = class
            .templates
            .iter()
            .enumerate()
            .map(|(i, (name, bound))| {
                (
                    name.clone(),
                    args.get(i)
                        .cloned()
                        .or_else(|| bound.clone())
                        .unwrap_or(PhpType::Mixed),
                )
            })
            .collect();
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

    /// The members of a value of type `ty` (first declaration of each name
    /// wins: a class's own `@method` before a parent's real method).
    pub fn members(&self, ty: &PhpType) -> Vec<MemberRef> {
        let mut out: Vec<MemberRef> = Vec::new();
        let receiver = receiver_type(ty);
        for (class, bindings) in self.hierarchy(ty) {
            let resolve = |t: &PhpType| t.substitute(receiver.as_ref(), &bindings);
            for m in &class.methods {
                if out
                    .iter()
                    .any(|x| x.kind == MemberKind::Method && x.name.eq_ignore_ascii_case(&m.name))
                {
                    continue;
                }
                out.push(MemberRef {
                    kind: MemberKind::Method,
                    name: m.name.clone(),
                    class: class.clone(),
                    ty: resolve(&m.return_type),
                    is_static: m.is_static,
                    visibility: m.visibility,
                    location: m.location.clone(),
                    magic: m.magic,
                    method: Some(m.clone()),
                });
            }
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
                    ty: resolve(&p.ty),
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
        let receiver = receiver_type(ty);
        for (class, bindings) in self.hierarchy(ty) {
            let resolve = |t: &PhpType| t.substitute(receiver.as_ref(), &bindings);
            match kind {
                MemberKind::Method => {
                    if let Some(m) = class.method(name) {
                        return Some(MemberRef {
                            kind,
                            name: m.name.clone(),
                            class: class.clone(),
                            ty: resolve(&m.return_type),
                            is_static: m.is_static,
                            visibility: m.visibility,
                            location: m.location.clone(),
                            magic: m.magic,
                            method: Some(m.clone()),
                        });
                    }
                }
                MemberKind::Property => {
                    if let Some(p) = class.property(name) {
                        return Some(MemberRef {
                            kind,
                            name: p.name.clone(),
                            class: class.clone(),
                            ty: resolve(&p.ty),
                            is_static: p.is_static,
                            visibility: p.visibility,
                            location: p.location.clone(),
                            magic: p.magic,
                            method: None,
                        });
                    }
                }
                MemberKind::Constant | MemberKind::EnumCase => {
                    if let Some(c) = class.constant(name) {
                        return Some(MemberRef {
                            kind: if c.is_case {
                                MemberKind::EnumCase
                            } else {
                                MemberKind::Constant
                            },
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
            }
        }
        None
    }
}

/// The type `static`/`self` resolve to for members of `ty`: the class
/// types in it (with their arguments).
fn receiver_type(ty: &PhpType) -> Option<PhpType> {
    let classes: Vec<PhpType> = ty
        .members()
        .into_iter()
        .filter(|t| matches!(t, PhpType::Named { .. }))
        .cloned()
        .collect();
    (!classes.is_empty()).then(|| PhpType::union(classes))
}

/// Declarations from the project index (`rustphp_index::php::PhpIndex`,
/// with the runtime stubs and the stub-extension/language-level filter);
/// file texts from disk.
pub struct IndexSource {
    pub index: Arc<rustphp_index::php::PhpIndex>,
    pub filter: rustphp_index::php::PhpIndexFilter,
}

impl PhpSource for IndexSource {
    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.index
            .classes(fqn, &self.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.index
            .functions(fqn, &self.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        self.index
            .constants(fqn, &self.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        std::fs::read_to_string(path).ok().map(Arc::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn db(files: &[(&str, &str)]) -> PhpDb {
        let source = MemorySource::new();
        for (path, text) in files {
            source.insert(*path, text);
        }
        PhpDb::new(Arc::new(source))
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
            Some("int")
        );
        let all = db.members(&users);
        assert!(all.iter().filter(|m| m.name == "first").count() == 1);
        assert!(db.is_subclass("App\\Users", "app\\countable"));
        assert!(!db.is_subclass("App\\Extra", "App\\Base"));
    }

    #[test]
    fn cycles_terminate() {
        let db = db(&[
            ("/p/A.php", "<?php class A extends B {}"),
            ("/p/B.php", "<?php class B extends A {}"),
        ]);
        assert_eq!(db.hierarchy(&PhpType::named("A")).len(), 2);
    }
}
