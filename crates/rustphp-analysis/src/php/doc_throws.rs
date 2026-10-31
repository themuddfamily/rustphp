//! A bounded declaration graph for PHP exception contracts and known explicit throws. Edges
//! use exact functions, lexical/static calls or non-overridable receivers;
//! unknown/dynamic calls never contribute invented exception types.
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustphp_core::TextRange;
use rustphp_semantic::php::model::{ClassInfo, ClassKind, Location, MethodInfo, Visibility};
use rustphp_semantic::php::names::{NameContext, NameRole};
use rustphp_semantic::php::{PhpDb, PhpType};
use rustphp_syntax::php::ast::{self, FunctionLike, PhpAstNode};
use rustphp_syntax::php::PhpSyntaxNode;

use super::super::{kind, name_text, Cx, Options, N};

const MAX_DECLARATIONS: usize = 256;
const MAX_FILES: usize = 32;
const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 8 * MAX_FILE_BYTES;
const MAX_SYNTAX: usize = 131_072;
const MAX_EDGES: usize = 4096;
const MAX_TYPES: usize = 64;
const MAX_HIERARCHY: usize = 64;

struct Callee {
    location: Location,
    throws: Vec<String>,
}

struct Vertex {
    cached: bool,
    remaining: u8,
    location: Location,
    throws: Vec<String>,
    edges: Vec<(usize, Vec<String>)>,
}

struct File {
    text: Arc<str>,
    model: Arc<rustphp_semantic::php::model::FileModel>,
    root: PhpSyntaxNode,
    declarations: HashMap<TextRange, PhpSyntaxNode>,
}

/// One inspection snapshot only: never reuse exception summaries after edits.
/// Remaining call edges are part of each identity so a deeper summary cannot
/// bypass the depth selected for a shallower caller.
#[derive(Default)]
pub(in crate::php) struct Cache {
    summaries: HashMap<(Location, u8), Vec<String>>,
    files: HashMap<PathBuf, File>,
    bytes: usize,
    syntax: usize,
    unchecked: Option<Vec<String>>,
    depth: u8,
}

struct Graph<'a> {
    db: &'a PhpDb,
    origin: &'a Path,
    options: &'a Options,
    cache: &'a mut Cache,
    complete: bool,
    invalidated: bool,
    edges: usize,
    vertices: Vec<Vertex>,
    ids: HashMap<(Location, u8), usize>,
}

impl Graph<'_> {
    fn owned(&self, path: &Path) -> bool {
        if super::external_source_path(path)
            || super::external_source_path(self.origin)
            || !path.is_absolute()
            || !self.origin.is_absolute()
            || path.extension().and_then(|extension| extension.to_str()) != Some("php")
        {
            return false;
        }
        if self.options.composer.as_ref().is_some_and(|facts| {
            !facts.vendor_dir.as_os_str().is_empty()
                && (path.starts_with(&facts.vendor_dir)
                    || self.origin.starts_with(&facts.vendor_dir))
        }) {
            return false;
        }
        if path == self.origin {
            return true;
        }
        self.options.composer.as_ref().is_some_and(|facts| {
            self.origin.starts_with(&facts.root) && path.starts_with(&facts.root)
        }) || (self
            .options
            .root_prefixes
            .iter()
            .any(|(_, root)| self.origin.starts_with(root))
            && self
                .options
                .root_prefixes
                .iter()
                .any(|(_, root)| path.starts_with(root)))
    }

    fn file(&mut self, path: &Path) -> Option<&File> {
        if self.options.cancelled() || !self.owned(path) {
            return None;
        }
        if let Some(file) = self.cache.files.get(path) {
            if self
                .db
                .text(path)
                .is_none_or(|text| !same_text(&text, &file.text))
            {
                self.invalidated = true;
                self.complete = false;
                return None;
            }
        }
        if !self.cache.files.contains_key(path) {
            if self.cache.files.len() >= MAX_FILES {
                self.complete = false;
                return None;
            }
            let text = self.db.text(path)?;
            if text.len() > MAX_FILE_BYTES || self.cache.bytes + text.len() > MAX_TOTAL_BYTES {
                self.complete = false;
                return None;
            }
            self.cache.bytes += text.len();
            let root = rustphp_syntax::php::parse(&text).syntax_node();
            let model = Arc::new(rustphp_semantic::php::model::build(path, &root));
            let mut declarations = HashMap::new();
            for node in root.descendants() {
                if self.options.cancelled() || self.cache.syntax >= MAX_SYNTAX {
                    self.complete = false;
                    break;
                }
                self.cache.syntax += 1;
                if matches!(kind(&node), Some(N::FunctionDecl | N::MethodDecl)) {
                    if let Some(name) = node
                        .children()
                        .find(|child| kind(child) == Some(N::Identifier))
                    {
                        declarations.insert(name.text_range(), node);
                    }
                }
            }
            self.cache.files.insert(
                path.into(),
                File {
                    text,
                    model,
                    root,
                    declarations,
                },
            );
        }
        self.cache.files.get(path)
    }

    fn class(&mut self, cx: &Cx<'_>, fqn: &str) -> Option<Arc<ClassInfo>> {
        if self.options.cancelled() {
            return None;
        }
        let indexed = self.db.class_declaration_files(fqn);
        let path = match indexed.as_slice() {
            [path] => path.clone(),
            [] => cx.path.to_path_buf(),
            _ => return None,
        };
        let model = self.file(&path)?.model.clone();
        let mut classes = model
            .classes
            .iter()
            .filter(|class| class.fqn.eq_ignore_ascii_case(fqn));
        let class = classes.next()?.clone();
        if classes.next().is_some() {
            return None;
        }
        Some(class)
    }

    fn function(&mut self, cx: &mut Cx<'_>, call: &ast::FuncCall) -> Option<Callee> {
        let name = call.name()?;
        let names = cx.names(call.syntax());
        let candidates =
            names.resolve_function_or_constant(&name_text(name.syntax()), NameRole::Function);
        let mut found = None;
        for candidate in candidates.into_iter().take(8) {
            let indexed = self.db.source().function_files(&candidate);
            let path = match indexed.as_slice() {
                [path] => path.clone(),
                [] => cx.path.to_path_buf(),
                _ => return None,
            };
            let model = self.file(&path)?.model.clone();
            let mut entries = model
                .functions
                .iter()
                .filter(|entry| entry.fqn.eq_ignore_ascii_case(&candidate));
            let Some(entry) = entries.next() else {
                continue;
            };
            if entries.next().is_some() || found.is_some() {
                return None;
            }
            found = Some(Callee {
                location: entry.location.clone(),
                throws: entry.throws.clone(),
            });
        }
        found
    }

    fn trait_export(
        &mut self,
        cx: &Cx<'_>,
        class: &Arc<ClassInfo>,
        name: &str,
        seen: &mut HashSet<String>,
    ) -> Result<Option<MethodInfo>, ()> {
        if self.options.cancelled()
            || seen.len() >= MAX_HIERARCHY
            || !seen.insert(class.fqn.to_ascii_lowercase())
        {
            return Err(());
        }
        let result = (|| {
            if class.trait_aliases.iter().any(|alias| {
                alias.method.eq_ignore_ascii_case(name)
                    || alias
                        .alias
                        .as_ref()
                        .is_some_and(|alias| alias.eq_ignore_ascii_case(name))
            }) || class
                .trait_precedences
                .iter()
                .any(|rule| rule.method.eq_ignore_ascii_case(name))
            {
                return Err(());
            }
            let mut found: Option<MethodInfo> = None;
            for trait_name in &class.traits {
                let trait_class = self.class(cx, trait_name).ok_or(())?;
                if trait_class.kind != ClassKind::Trait {
                    return Err(());
                }
                let mut methods = trait_class
                    .methods
                    .iter()
                    .filter(|method| method.name.eq_ignore_ascii_case(name));
                let method = match methods.next() {
                    Some(method) => {
                        if methods.next().is_some() {
                            return Err(());
                        }
                        Some(method.clone())
                    }
                    None => self.trait_export(cx, &trait_class, name, seen)?,
                };
                if let Some(method) = method {
                    if found
                        .as_ref()
                        .is_some_and(|previous| previous.location != method.location)
                    {
                        return Err(());
                    }
                    found = Some(method);
                }
            }
            Ok(found)
        })();
        seen.remove(&class.fqn.to_ascii_lowercase());
        result
    }

    /// Raw declarations only: synthetic/magic members cannot prove dispatch.
    /// Own overrides win over inherited contracts; ambiguous traits stop lookup.
    fn method(
        &mut self,
        cx: &Cx<'_>,
        receiver: &Arc<ClassInfo>,
        name: &str,
    ) -> Option<(Arc<ClassInfo>, MethodInfo)> {
        let mut current = receiver.clone();
        let mut seen = HashSet::new();
        for _ in 0..MAX_HIERARCHY {
            if self.options.cancelled() || !seen.insert(current.fqn.to_ascii_lowercase()) {
                return None;
            }
            let mut methods = current
                .methods
                .iter()
                .filter(|method| method.name.eq_ignore_ascii_case(name));
            if let Some(method) = methods.next() {
                if methods.next().is_some() {
                    return None;
                }
                return Some((current.clone(), method.clone()));
            }
            // Unadapted, unique trait exports are known; conflicting exports
            // and adaptations stop lookup instead of borrowing a parent's doc.
            if let Some(method) = self
                .trait_export(cx, &current, name, &mut HashSet::new())
                .ok()?
            {
                return Some((current.clone(), method));
            }
            current = self.class(cx, current.parent.as_deref()?)?;
            if current.kind != ClassKind::Class {
                return None;
            }
        }
        None
    }

    fn instance_context(cx: &Cx<'_>, node: &PhpSyntaxNode) -> bool {
        let Some(declaration) = node.ancestors().find(|node| {
            matches!(
                kind(node),
                Some(N::MethodDecl | N::FunctionDecl | N::Closure | N::ArrowFunction)
            )
        }) else {
            return false;
        };
        if kind(&declaration) != Some(N::MethodDecl) {
            return false;
        }
        let Some(name) = declaration
            .children()
            .find(|node| kind(node) == Some(N::Identifier))
        else {
            return false;
        };
        cx.enclosing_class(node).is_some_and(|class| {
            class
                .methods
                .iter()
                .any(|method| method.location.range == name.text_range() && !method.is_static)
        })
    }

    fn accessible(
        &self,
        cx: &Cx<'_>,
        node: &PhpSyntaxNode,
        owner: &ClassInfo,
        method: &MethodInfo,
    ) -> bool {
        match method.visibility {
            Visibility::Public => true,
            Visibility::Private => cx
                .enclosing_class(node)
                .is_some_and(|class| class.fqn.eq_ignore_ascii_case(&owner.fqn)),
            Visibility::Protected => cx.enclosing_class(node).is_some_and(|class| {
                class.fqn.eq_ignore_ascii_case(&owner.fqn)
                    || self.db.is_subclass(&class.fqn, &owner.fqn)
                    || self.db.is_subclass(&owner.fqn, &class.fqn)
            }),
        }
    }

    fn resolve(&mut self, cx: &mut Cx<'_>, node: &PhpSyntaxNode) -> Option<Callee> {
        if self.options.cancelled() {
            return None;
        }
        if node
            .children()
            .find_map(ast::ArgList::cast)
            .is_some_and(|args| args.is_first_class_callable() || args.is_partial_application())
        {
            return None;
        }
        if let Some(call) = ast::FuncCall::cast(node.clone()) {
            return self.function(cx, &call);
        }
        let (receiver, name, fixed, require_static, late) =
            if let Some(call) = ast::StaticCall::cast(node.clone()) {
                let class = call.class().filter(|class| kind(class) == Some(N::Name))?;
                let name = call.name()?.name();
                let written = name_text(&class);
                let lower = written.to_ascii_lowercase();
                let fqn = match lower.as_str() {
                    "self" | "static" => cx.enclosing_class(node)?.fqn.clone(),
                    "parent" => cx.enclosing_class(node)?.parent.clone()?,
                    _ => cx.names(node).resolve_class_name(&written),
                };
                let receiver = self.class(cx, &fqn)?;
                let instance =
                    matches!(lower.as_str(), "self" | "parent") && Self::instance_context(cx, node);
                (
                    receiver,
                    name,
                    lower != "static",
                    !instance,
                    lower == "static",
                )
            } else if let Some(new) = ast::NewExpr::cast(node.clone()) {
                let class = new.class().filter(|class| kind(class) == Some(N::Name))?;
                let written = name_text(&class);
                let fqn = match written.to_ascii_lowercase().as_str() {
                    "self" => cx.enclosing_class(node)?.fqn.clone(),
                    "parent" => cx.enclosing_class(node)?.parent.clone()?,
                    "static" => {
                        let class = cx.enclosing_class(node)?;
                        if !class.is_final {
                            return None;
                        }
                        class.fqn.clone()
                    }
                    _ => cx.names(node).resolve_class_name(&written),
                };
                (
                    self.class(cx, &fqn)?,
                    "__construct".into(),
                    true,
                    false,
                    false,
                )
            } else {
                let call = ast::MethodCall::cast(node.clone())?;
                let object = call.object()?;
                let name = call.name()?.name();
                let fqn = if object.syntax().text() == "$this" {
                    if !Self::instance_context(cx, node) {
                        return None;
                    }
                    cx.enclosing_class(node)?.fqn.clone()
                } else {
                    let PhpType::Named { fqn, .. } = cx.type_of(object.syntax())? else {
                        return None;
                    };
                    fqn
                };
                (self.class(cx, &fqn)?, name, false, false, false)
            };
        if !matches!(receiver.kind, ClassKind::Class | ClassKind::Enum) {
            return None;
        }
        let (owner, method) = self.method(cx, &receiver, &name)?;
        if method.magic
            || method.is_abstract
            || (require_static && !method.is_static)
            || !self.accessible(cx, node, &owner, &method)
            || (!fixed
                && !receiver.is_final
                && !method.is_final
                && (late || method.visibility != Visibility::Private))
        {
            return None;
        }
        self.file(&method.location.path)?;
        Some(Callee {
            location: method.location,
            throws: method.throws,
        })
    }

    fn add(&mut self, callee: Callee, remaining: u8) -> Option<usize> {
        if remaining == 0 {
            return None;
        }
        let key = (callee.location.clone(), remaining);
        if let Some(id) = self.ids.get(&key) {
            return Some(*id);
        }
        if self.vertices.len() >= MAX_DECLARATIONS || self.options.cancelled() {
            self.complete = false;
            return None;
        }
        let id = self.vertices.len();
        self.ids.insert(key.clone(), id);
        let cached = self.cache.summaries.get(&key).cloned();
        let mut throws = cached.clone().unwrap_or_default();
        for exception in callee.throws.into_iter().take(MAX_TYPES) {
            insert_type(&mut throws, exception);
        }
        self.vertices.push(Vertex {
            cached: cached.is_some(),
            remaining,
            location: callee.location,
            throws,
            edges: Vec::new(),
        });
        Some(id)
    }

    fn explicit_throws(&self, cx: &mut Cx<'_>, body: &PhpSyntaxNode) -> Vec<String> {
        let mut exceptions = Vec::new();
        for throw in super::direct_throws(body, self.options) {
            if self.options.cancelled() {
                break;
            }
            let Some(new) = super::thrown_new(&throw) else {
                continue;
            };
            let Some(class) = new.class().filter(|class| kind(class) == Some(N::Name)) else {
                continue;
            };
            let names = cx.names(&throw);
            let fqn = names.resolve_class_name(&name_text(&class));
            let Some(info) = self.db.class(&fqn) else {
                continue;
            };
            if !(info.fqn.eq_ignore_ascii_case("Exception")
                || info.fqn.eq_ignore_ascii_case("Error")
                || self.db.is_subclass(&info.fqn, "Throwable")
                || self.db.is_subclass(&info.fqn, "Exception")
                || self.db.is_subclass(&info.fqn, "Error"))
                || self.options.unchecked_exception(self.db, &info.fqn)
                || is_caught(self.db, &info.fqn, &catch_types(&throw, &names))
            {
                continue;
            }
            insert_type(&mut exceptions, info.fqn.clone());
        }
        exceptions
    }

    fn expand(&mut self) {
        let mut id = 0;
        while id < self.vertices.len() && !self.options.cancelled() {
            let remaining = self.vertices[id].remaining;
            if self.vertices[id].cached {
                id += 1;
                continue;
            }
            let location = self.vertices[id].location.clone();
            let Some(file) = self.file(&location.path) else {
                id += 1;
                continue;
            };
            let root = file.root.clone();
            let declaration = file.declarations.get(&location.range).cloned();
            let body = declaration
                .and_then(FunctionLike::cast)
                .and_then(|function| function.body());
            if let Some(body) = body {
                let text = self.db.text(&location.path).unwrap_or_default();
                let mut cx = Cx {
                    db: self.db,
                    path: &location.path,
                    root,
                    text: &text,
                    problems: Vec::new(),
                    names: HashMap::new(),
                    units: HashMap::new(),
                    options: self.options,
                    signatures: HashMap::new(),
                    throws: Default::default(),
                    anonymous_vars: HashMap::new(),
                };
                // A callee's own throw needs only the edge into that callee.
                // Its documented contract stays seeded even when a body catch
                // suppresses an explicit throw of the same type.
                for exception in self.explicit_throws(&mut cx, body.syntax()) {
                    insert_type(&mut self.vertices[id].throws, exception);
                }
                if remaining <= 1 {
                    id += 1;
                    continue;
                }
                for call in super::direct_calls(body.syntax(), self.options) {
                    if self.edges >= MAX_EDGES || self.options.cancelled() {
                        self.complete = false;
                        break;
                    }
                    self.edges += 1;
                    let Some(callee) = self.resolve(&mut cx, &call) else {
                        continue;
                    };
                    let Some(target) = self.add(callee, remaining - 1) else {
                        continue;
                    };
                    let catches = catch_types(&call, &cx.names(&call));
                    self.vertices[id].edges.push((target, catches));
                }
            }
            id += 1;
        }
    }

    fn solve(&mut self) {
        let mut incoming: Vec<Vec<(usize, Vec<String>)>> = vec![Vec::new(); self.vertices.len()];
        for (from, vertex) in self.vertices.iter().enumerate() {
            for (to, catches) in &vertex.edges {
                incoming[*to].push((from, catches.clone()));
            }
        }
        let mut queue: VecDeque<_> = self
            .vertices
            .iter()
            .enumerate()
            .filter_map(|(id, vertex)| (!vertex.throws.is_empty()).then_some(id))
            .collect();
        let mut queued: HashSet<_> = queue.iter().copied().collect();
        let mut work = MAX_EDGES * MAX_TYPES;
        while let Some(target) = queue.pop_front() {
            if self.options.cancelled() || work == 0 {
                self.complete = false;
                break;
            }
            queued.remove(&target);
            let throws = self.vertices[target].throws.clone();
            for (caller, catches) in &incoming[target] {
                if work == 0 || self.options.cancelled() {
                    break;
                }
                work -= 1;
                let mut changed = false;
                for exception in &throws {
                    if !is_caught(self.db, exception, catches) {
                        changed |=
                            insert_type(&mut self.vertices[*caller].throws, exception.clone());
                    }
                }
                if changed && queued.insert(*caller) {
                    queue.push_back(*caller);
                }
            }
        }
    }
}

fn same_text(left: &Arc<str>, right: &Arc<str>) -> bool {
    Arc::ptr_eq(left, right) || left.as_ref() == right.as_ref()
}

fn insert_type(types: &mut Vec<String>, exception: String) -> bool {
    if types.len() >= MAX_TYPES
        || exception.len() > 1024
        || types
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&exception))
    {
        return false;
    }
    types.push(exception);
    true
}

pub(super) fn propagated(
    cx: &mut Cx<'_>,
    calls: Vec<PhpSyntaxNode>,
) -> Vec<(PhpSyntaxNode, Vec<String>)> {
    let depth = cx.options.exception_call_depth();
    if depth == 0 || cx.options.cancelled() {
        return Vec::new();
    }
    let mut cache = std::mem::take(&mut cx.throws);
    if cache.depth != depth
        || cache.unchecked != cx.options.unchecked_exceptions
        || cache.files.iter().any(|(path, file)| {
            cx.db
                .text(path)
                .is_none_or(|text| !same_text(&text, &file.text))
        })
    {
        cache = Cache::default();
    }
    cache.unchecked = cx.options.unchecked_exceptions.clone();
    cache.depth = depth;
    let mut graph = Graph {
        db: cx.db,
        origin: cx.path,
        options: cx.options,
        cache: &mut cache,
        complete: true,
        invalidated: false,
        edges: 0,
        vertices: Vec::new(),
        ids: HashMap::new(),
    };
    let roots: Vec<_> = calls
        .into_iter()
        .filter_map(|call| {
            let callee = graph.resolve(cx, &call)?;
            Some((call, graph.add(callee, depth)?))
        })
        .collect();
    graph.expand();
    graph.solve();
    graph.invalidated |= graph.cache.files.iter().any(|(path, file)| {
        graph
            .db
            .text(path)
            .is_none_or(|text| !same_text(&text, &file.text))
    });
    let result = if graph.options.cancelled() || graph.invalidated {
        Vec::new()
    } else {
        roots
            .into_iter()
            .map(|(call, id)| (call, graph.vertices[id].throws.clone()))
            .collect()
    };
    if graph.complete && !graph.options.cancelled() && !graph.invalidated {
        for vertex in &graph.vertices {
            if graph.cache.summaries.len() < 4096 {
                graph.cache.summaries.insert(
                    (vertex.location.clone(), vertex.remaining),
                    vertex.throws.clone(),
                );
            }
        }
    }
    let invalidated = graph.invalidated;
    drop(graph);
    cx.throws = if invalidated { Cache::default() } else { cache };
    result
}

pub(super) fn catch_types(node: &PhpSyntaxNode, names: &NameContext) -> Vec<String> {
    let mut catches = Vec::new();
    let mut child = node.clone();
    for ancestor in node.ancestors().skip(1) {
        if matches!(
            kind(&ancestor),
            Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction)
        ) {
            break;
        }
        if let Some(statement) = ast::TryStmt::cast(ancestor.clone()) {
            if statement.body().is_some_and(|body| {
                body.syntax()
                    .text_range()
                    .contains_range(child.text_range())
            }) {
                for clause in statement.catches() {
                    catches.extend(
                        clause
                            .types()
                            .into_iter()
                            .map(|ty| names.resolve_class_name(&name_text(ty.syntax()))),
                    );
                }
            }
        }
        child = ancestor;
    }
    catches
}

pub(super) fn is_caught(db: &PhpDb, exception: &str, catches: &[String]) -> bool {
    catches.iter().any(|caught| {
        caught.eq_ignore_ascii_case(exception)
            || caught.eq_ignore_ascii_case("Throwable")
            || db.is_subclass(exception, caught)
    })
}
