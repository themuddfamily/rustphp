//! Bounded physical PHP call graphs. Documents are frozen before resolution;
//! no runtime execution, magic methods or guessed dynamic callable identities.
use super::{
    PhpType,
    db::{MemberKind, MemorySource, PhpDb},
    model::Location,
    names::{NameContext, NameRole},
    query,
};
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::{ArgList, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub files: usize,
    pub file_bytes: usize,
    pub total_bytes: usize,
    pub callables: usize,
    pub calls: usize,
    pub analysis_units: usize,
    pub edges: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            files: 512,
            file_bytes: 512 * 1024,
            total_bytes: 8 * 1024 * 1024,
            callables: 4096,
            calls: 4096,
            analysis_units: 256,
            edges: 4096,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Callable {
    pub location: Location,
    pub name: String,
    pub body: TextRange,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub caller: Location,
    pub callee: Location,
    pub site: Location,
}
#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub callables: Vec<Callable>,
    pub edges: Vec<Edge>,
    pub incomplete: bool,
    documents: Vec<(PathBuf, Arc<str>)>,
    file_limit: usize,
    model_helpers: Option<super::laravel::model_helpers::ModelHelperPolicy>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Callers,
    Callees,
}
fn callable_kind(node: &PhpSyntaxNode) -> bool {
    matches!(
        node.kind().node(),
        Some(N::FunctionDecl | N::MethodDecl | N::Closure | N::ArrowFunction | N::PropertyHook)
    )
}
fn is_call(node: &PhpSyntaxNode) -> bool {
    matches!(
        node.kind().node(),
        Some(N::FuncCall | N::MethodCall | N::NullsafeMethodCall | N::StaticCall | N::NewExpr)
    )
}
fn peel(mut node: PhpSyntaxNode) -> PhpSyntaxNode {
    while node.kind() == N::ParenExpr {
        let Some(child) = node.first_child() else {
            break;
        };
        node = child;
    }
    node
}
fn location(path: &Path, range: TextRange) -> Location {
    Location {
        path: path.into(),
        range,
    }
}
fn unique_class(db: &PhpDb, name: &str) -> bool {
    let files = db.class_declaration_files(name);
    files.len() == 1
        && db.file_model(&files[0]).is_some_and(|m| {
            m.classes
                .iter()
                .filter(|c| c.fqn.eq_ignore_ascii_case(name))
                .count()
                == 1
        })
}
fn physical_lineage(db: &PhpDb, ty: &PhpType) -> Option<Vec<Arc<super::model::ClassInfo>>> {
    let class = match ty {
        PhpType::Named { fqn, .. } => db.class(fqn)?,
        PhpType::AnonymousClass(id) => db.anonymous_class(id)?,
        _ => return None,
    };
    let mut pending = vec![class];
    let mut out: Vec<Arc<super::model::ClassInfo>> = Vec::new();
    while let Some(class) = pending.pop() {
        if out.iter().any(|c| c.location == class.location) {
            continue;
        }
        if out.len() >= 256 {
            return None;
        }
        for name in class
            .parent
            .iter()
            .chain(class.interfaces.iter())
            .chain(class.traits.iter())
        {
            if let Some(parent) = db.class(name) {
                pending.push(parent);
            }
        }
        out.push(class);
    }
    Some(out)
}
// Existing member lookup supplies inheritance/adaptation semantics. This extra
// guard prevents its completion-oriented first candidate from becoming a false
// unique call edge when invalid/conflicting trait exports remain in source.
fn unambiguous_traits(db: &PhpDb, ty: &PhpType, name: &str) -> bool {
    let Some(classes) = physical_lineage(db, ty) else {
        return false;
    };
    for class in classes {
        if class.anonymous_id().is_none() && !unique_class(db, &class.fqn) {
            return false;
        }
        if class
            .methods
            .iter()
            .any(|m| !m.magic && m.name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let alias = class.trait_aliases.iter().find(|a| {
            a.alias
                .as_ref()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        let original = alias.map_or(name, |a| a.method.as_str());
        let mut locations = std::collections::HashSet::new();
        for source in &class.traits {
            if let Some(alias) = alias {
                if alias
                    .trait_fqn
                    .as_ref()
                    .is_some_and(|f| !f.eq_ignore_ascii_case(source))
                    || !alias
                        .use_traits
                        .iter()
                        .any(|f| f.eq_ignore_ascii_case(source))
                {
                    continue;
                }
            }
            let suppressed = class.trait_precedences.iter().any(|r| {
                r.method.eq_ignore_ascii_case(original)
                    && r.use_traits.iter().any(|t| t.eq_ignore_ascii_case(source))
                    && r.instead_of.iter().any(|t| t.eq_ignore_ascii_case(source))
            });
            if suppressed && alias.is_none_or(|a| a.trait_fqn.is_none()) {
                continue;
            }
            if let Some(member) = db.member(&PhpType::named(source), MemberKind::Method, original) {
                if !member.magic {
                    locations.insert(member.location);
                }
            }
        }
        if locations.len() > 1 {
            return false;
        }
    }
    true
}
fn physical_member(db: &PhpDb, ty: &PhpType, name: &str) -> Option<Location> {
    match ty {
        PhpType::Union(items) | PhpType::Intersection(items) => {
            let mut targets = items.iter().map(|ty| physical_member(db, ty, name));
            let first = targets.next()??;
            targets
                .all(|target| target.as_ref() == Some(&first))
                .then_some(first)
        }
        PhpType::EnumCase { fqn, .. } => physical_member(db, &PhpType::named(fqn), name),
        PhpType::Named { fqn, .. } if !unique_class(db, fqn) => None,
        PhpType::Named { .. } | PhpType::AnonymousClass(_) => {
            if !unambiguous_traits(db, ty, name) {
                return None;
            }
            let member = db.member(ty, MemberKind::Method, name)?;
            // @mixin and provider suggestions may point to real methods but
            // are not physical inheritance/delegation proof for this receiver.
            let inherited = physical_lineage(db, ty)?.iter().any(|class| {
                class
                    .methods
                    .iter()
                    .any(|method| !method.magic && method.location == member.location)
            });
            (!member.magic && member.method.is_some() && inherited).then_some(member.location)
        }
        _ => None,
    }
}
fn static_type(
    db: &PhpDb,
    path: &Path,
    node: &PhpSyntaxNode,
    unit: &query::Unit,
    names: &NameContext,
) -> Option<PhpType> {
    if node.kind() == N::AnonymousClass {
        return db.anonymous_type_at(path, node.text_range());
    }
    if node.kind() == N::Name {
        let written = super::names::compact_text(node);
        return match written.to_ascii_lowercase().as_str() {
            "self" => Some(query::enclosing_class(db, path, node)?.self_type()),
            "static" => {
                let class = query::enclosing_class(db, path, node)?;
                class.is_final.then(|| class.self_type())
            }
            "parent" => Some(PhpType::named(
                query::enclosing_class(db, path, node)?.parent.clone()?,
            )),
            _ => Some(PhpType::named(names.resolve_class_name(&written))),
        };
    }
    match unit.types.type_of(node)? {
        PhpType::ClassString(Some(inner)) => Some((**inner).clone()),
        ty @ PhpType::Named { .. } | ty @ PhpType::AnonymousClass(_) => Some(ty.clone()),
        _ => None,
    }
}
impl Graph {
    /// Capture exact current overlay text before parsing/resolving. The callback
    /// is polled between bounded files/calls; partial results are explicit.
    /// Framework-only synthetic typing and runtime stubs are intentionally not
    /// imported into the frozen physical model.
    pub fn capture(
        db: &PhpDb,
        paths: &[PathBuf],
        limits: Limits,
        cancel: impl Fn() -> bool,
    ) -> Self {
        let mut graph = Self {
            file_limit: limits.file_bytes,
            model_helpers: db.model_helper_policy(),
            ..Default::default()
        };
        let source = Arc::new(MemorySource::new());
        let mut documents = Vec::new();
        let mut bytes = 0usize;
        let mut seen = std::collections::HashSet::new();
        for path in paths {
            if !seen.insert(path.clone()) {
                continue;
            }
            if cancel() || documents.len() >= limits.files {
                graph.incomplete = true;
                break;
            }
            if std::fs::metadata(path).is_ok_and(|m| m.len() > limits.file_bytes as u64) {
                graph.incomplete = true;
                continue;
            }
            let Some(text) = db.text(path) else {
                graph.incomplete = true;
                continue;
            };
            if text.len() > limits.file_bytes
                || bytes
                    .checked_add(text.len())
                    .is_none_or(|n| n > limits.total_bytes)
            {
                graph.incomplete = true;
                continue;
            }
            bytes += text.len();
            source.insert(path, text.as_ref());
            graph.documents.push((path.clone(), text));
            documents.push(path.clone());
        }
        let frozen = PhpDb::new(source);
        frozen.set_model_helper_policy(db.model_helper_policy());
        let mut physical = HashMap::new();
        for path in &documents {
            if cancel() {
                graph.incomplete = true;
                return graph;
            }
            let Some(parse) = frozen.parse(path) else {
                continue;
            };
            let root = parse.syntax_node();
            let model = frozen.file_model(path).unwrap();
            let mut labels = HashMap::new();
            for function in &model.functions {
                labels.insert(function.location.range, format!("{}()", function.fqn));
            }
            for class in model.classes.iter().chain(model.anonymous_classes.iter()) {
                for method in &class.methods {
                    labels.insert(
                        method.location.range,
                        format!("{}::{}()", class.display_name(), method.name),
                    );
                }
            }
            for node in root.descendants().filter(callable_kind) {
                if graph.callables.len() >= limits.callables {
                    graph.incomplete = true;
                    break;
                }
                let range = node
                    .children()
                    .find(|n| n.kind() == N::Identifier)
                    .map(|n| n.text_range())
                    .unwrap_or_else(|| node.first_token().unwrap().text_range());
                let name =
                    labels
                        .get(&range)
                        .cloned()
                        .unwrap_or_else(|| match node.kind().node() {
                            Some(N::Closure) => "{closure}".into(),
                            Some(N::ArrowFunction) => "{arrow function}".into(),
                            Some(N::PropertyHook) => "{property hook}".into(),
                            _ => node
                                .children()
                                .find(|n| n.kind() == N::Identifier)
                                .map(|n| n.text().to_string())
                                .unwrap_or_else(|| "{callable}".into()),
                        });
                let id = location(path, range);
                physical.insert(id.clone(), graph.callables.len());
                graph.callables.push(Callable {
                    location: id,
                    name,
                    body: node.text_range(),
                });
            }
            if graph.callables.len() < limits.callables {
                let id = location(path, TextRange::empty(TextSize::new(0)));
                physical.insert(id.clone(), graph.callables.len());
                graph.callables.push(Callable {
                    location: id,
                    name: path
                        .file_name()
                        .map_or_else(|| "{file}".into(), |n| n.to_string_lossy().into_owned()),
                    body: root.text_range(),
                });
            } else {
                graph.incomplete = true
            }
        }
        let mut calls = 0usize;
        let mut units = 0usize;
        for path in &documents {
            let Some(parse) = frozen.parse(path) else {
                continue;
            };
            let root = parse.syntax_node();
            let mut cached_units: HashMap<TextRange, query::Unit> = HashMap::new();
            for call in root.descendants().filter(is_call) {
                if cancel() || calls >= limits.calls || graph.edges.len() >= limits.edges {
                    graph.incomplete = true;
                    return graph;
                }
                calls += 1;
                if call
                    .children()
                    .filter_map(ArgList::cast)
                    .any(|a| a.is_first_class_callable() || a.is_partial_application())
                {
                    continue;
                }
                let caller = graph
                    .callables
                    .iter()
                    .filter(|c| {
                        c.location.path == *path && c.body.contains_range(call.text_range())
                    })
                    .min_by_key(|c| c.body.len())
                    .map(|c| c.location.clone());
                let Some(caller) = caller else { continue };
                let unit_key = call
                    .ancestors()
                    .take_while(|node| {
                        node.kind() != N::AnonymousClass
                            || !node
                                .children()
                                .find(|child| child.kind() == N::MemberList)
                                .is_some_and(|body| {
                                    body.text_range().contains_range(call.text_range())
                                })
                    })
                    .filter(|n| {
                        matches!(
                            n.kind().node(),
                            Some(N::FunctionDecl | N::MethodDecl | N::PropertyHook)
                        )
                    })
                    .last()
                    .map_or(root.text_range(), |n| n.text_range());
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    cached_units.entry(unit_key)
                {
                    if units >= limits.analysis_units {
                        graph.incomplete = true;
                        continue;
                    }
                    units += 1;
                    entry.insert(query::unit_at(
                        &frozen,
                        path,
                        &root,
                        call.text_range().start(),
                    ));
                }
                let unit = &cached_units[&unit_key];
                let names = NameContext::at(&root, call.text_range().start());
                let target = match call.kind().node() {
                    Some(N::FuncCall) => call.first_child().and_then(|callee| {
                        let callee = peel(callee);
                        if matches!(callee.kind().node(), Some(N::Closure | N::ArrowFunction)) {
                            return graph
                                .callables
                                .iter()
                                .find(|c| c.location.path == *path && c.body == callee.text_range())
                                .map(|c| {
                                    (
                                        c.location.clone(),
                                        callee.first_token().unwrap().text_range(),
                                    )
                                });
                        }
                        if callee.kind() != N::Name {
                            return None;
                        }
                        let written = super::names::compact_text(&callee);
                        for fqn in names.resolve_function_or_constant(&written, NameRole::Function)
                        {
                            let files = frozen.source().function_files(&fqn);
                            if files.is_empty() {
                                continue;
                            }
                            if files.len() != 1 {
                                return None;
                            }
                            let model = frozen.file_model(&files[0])?;
                            if model
                                .functions
                                .iter()
                                .filter(|f| f.fqn.eq_ignore_ascii_case(&fqn))
                                .count()
                                != 1
                            {
                                return None;
                            }
                            return frozen
                                .function(&fqn)
                                .map(|f| (f.location.clone(), callee.text_range()));
                        }
                        None
                    }),
                    Some(N::MethodCall | N::NullsafeMethodCall | N::StaticCall) => {
                        let receiver = call.first_child();
                        let ident = call.children().find(|n| n.kind() == N::Identifier);
                        receiver.zip(ident).and_then(|(receiver, ident)| {
                            let name = ident.text().to_string();
                            let ty = if call.kind() == N::StaticCall {
                                static_type(&frozen, path, &receiver, unit, &names)
                            } else {
                                unit.types.type_of(&receiver).map(|t| {
                                    if call.kind() == N::NullsafeMethodCall {
                                        t.without_null()
                                    } else {
                                        t.clone()
                                    }
                                })
                            }?;
                            physical_member(&frozen, &ty, &name).map(|l| (l, ident.text_range()))
                        })
                    }
                    Some(N::NewExpr) => call.first_child().and_then(|class| {
                        static_type(&frozen, path, &class, unit, &names)
                            .and_then(|ty| physical_member(&frozen, &ty, "__construct"))
                            .map(|l| {
                                (
                                    l,
                                    if class.kind() == N::AnonymousClass {
                                        class.first_token().unwrap().text_range()
                                    } else {
                                        class.text_range()
                                    },
                                )
                            })
                    }),
                    _ => None,
                };
                if let Some((callee, range)) =
                    target.filter(|(target, _)| physical.contains_key(target))
                {
                    graph.edges.push(Edge {
                        caller,
                        callee,
                        site: location(path, range),
                    });
                }
            }
        }
        graph
    }
    /// Exact captured text guards, including saved-file changes between index
    /// publications. Never reinterpret an old physical range in new source.
    pub fn matches_current(&self, db: &PhpDb, cancel: impl Fn() -> bool) -> bool {
        if self.model_helpers != db.model_helper_policy() {
            return false;
        }
        self.documents.iter().all(|(path, text)| {
            !cancel()
                && !std::fs::metadata(path).is_ok_and(|m| m.len() > self.file_limit as u64)
                && db
                    .text(path)
                    .is_some_and(|current| current.as_ref() == text.as_ref())
        })
    }
    pub fn target_at(&self, path: &Path, offset: TextSize) -> Option<&Callable> {
        if let Some(edge) = self
            .edges
            .iter()
            .find(|e| e.site.path == path && e.site.range.contains(offset))
        {
            return self.callables.iter().find(|c| c.location == edge.callee);
        }
        self.callables
            .iter()
            .filter(|c| {
                c.location.path == path
                    && (c.location.range.contains(offset) || c.body.contains(offset))
            })
            .min_by_key(|c| c.body.len())
    }
    /// One physical child per callable, retaining all matching callsite evidence.
    pub fn adjacent(
        &self,
        target: &Location,
        direction: Direction,
    ) -> Vec<(&Callable, Vec<&Location>)> {
        let mut out: Vec<(&Callable, Vec<&Location>)> = Vec::new();
        for edge in &self.edges {
            let child = match direction {
                Direction::Callers if edge.callee == *target => &edge.caller,
                Direction::Callees if edge.caller == *target => &edge.callee,
                _ => continue,
            };
            let Some(callable) = self.callables.iter().find(|c| c.location == *child) else {
                continue;
            };
            if let Some((_, sites)) = out.iter_mut().find(|(c, _)| c.location == *child) {
                sites.push(&edge.site)
            } else {
                out.push((callable, vec![&edge.site]));
            }
        }
        out.sort_by_key(|(c, _)| {
            (
                c.name.clone(),
                c.location.path.clone(),
                c.location.range.start(),
            )
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup(files: &[(&str, &str)]) -> (PhpDb, Vec<PathBuf>) {
        let source = Arc::new(MemorySource::new());
        for (path, text) in files {
            source.insert(*path, text);
        }
        (
            PhpDb::new(source),
            files.iter().map(|(p, _)| PathBuf::from(p)).collect(),
        )
    }
    fn capture(files: &[(&str, &str)]) -> Graph {
        let (db, paths) = setup(files);
        Graph::capture(&db, &paths, Limits::default(), || false)
    }
    fn named<'a>(graph: &'a Graph, name: &str) -> &'a Callable {
        graph
            .callables
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("missing {name}: {:?}", graph.callables))
    }
    fn names(graph: &Graph, target: &Callable, direction: Direction) -> Vec<String> {
        graph
            .adjacent(&target.location, direction)
            .iter()
            .map(|(c, _)| c.name.clone())
            .collect()
    }
    #[test]
    fn imports_namespace_fallback_and_repeated_sites_preserve_physical_identity() {
        let graph = capture(&[
            (
                "/calls/a.php",
                "<?php namespace A; function same(){} function fallback(){}",
            ),
            (
                "/calls/b.php",
                "<?php namespace B; use function A\\same as chosen; function same(){} function caller(){chosen();chosen();same();\\A\\fallback();} ",
            ),
        ]);
        let caller = named(&graph, "B\\caller()");
        assert_eq!(
            names(&graph, caller, Direction::Callees),
            ["A\\fallback()", "A\\same()", "B\\same()"]
        );
        let target = named(&graph, "A\\same()");
        let callers = graph.adjacent(&target.location, Direction::Callers);
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].1.len(), 2);
        assert_ne!(callers[0].1[0].range, callers[0].1[1].range);
        assert_eq!(target.location.path, Path::new("/calls/a.php"));
    }
    #[test]
    fn inherited_and_adapted_trait_calls_navigate_to_actual_method_bodies() {
        let graph = capture(&[(
            "/calls/model.php",
            "<?php trait Worker { function work(){} } class Base {function inherited(){}} class Child extends Base {use Worker {work as renamed;} function run(){ $this->inherited();$this->renamed();parent::inherited();}} function invoke(Child $c){$c->run();}",
        )]);
        let run = named(&graph, "Child::run()");
        assert_eq!(
            names(&graph, run, Direction::Callees),
            ["Base::inherited()", "Worker::work()"]
        );
        let inherited = named(&graph, "Base::inherited()");
        assert_eq!(
            graph.adjacent(&inherited.location, Direction::Callers)[0]
                .1
                .len(),
            2
        );
        assert_eq!(
            names(&graph, named(&graph, "invoke()"), Direction::Callees),
            ["Child::run()"]
        );
    }
    #[test]
    fn dynamic_unions_trait_conflicts_magic_and_first_class_captures_are_not_edges() {
        let graph = capture(&[(
            "/calls/dynamic.php",
            "<?php class A {function go(){}} class B {function go(){}} class C extends A {} trait T {function conflict(){}} trait U {function conflict(){}} class Bad {use T,U;} /** @method void synthetic() */ class Magic {} function uncertain(A|B $x,Bad $b,Magic $m,$fn,$name){$x->go();$b->conflict();$m->synthetic();$fn();$x->$name();A::go(...);} function same(A|C $x){$x->go();}",
        )]);
        assert!(names(&graph, named(&graph, "uncertain()"), Direction::Callees).is_empty());
        assert_eq!(
            names(&graph, named(&graph, "same()"), Direction::Callees),
            ["A::go()"]
        );
    }
    #[test]
    fn closure_and_arrow_bodies_keep_separate_owners_and_only_literal_invocations_resolve() {
        let graph = capture(&[(
            "/calls/closure.php",
            "<?php function helper(){} function outer(){ $uninvoked=function(){helper();}; (function(){helper();})(); (fn()=>helper())();helper();}",
        )]);
        let helper = named(&graph, "helper()");
        let incoming = graph.adjacent(&helper.location, Direction::Callers);
        assert_eq!(incoming.len(), 4);
        assert_eq!(
            incoming
                .iter()
                .filter(|(c, _)| c.name == "{closure}")
                .count(),
            2
        );
        let outer = named(&graph, "outer()");
        assert_eq!(graph.adjacent(&outer.location, Direction::Callees).len(), 3);
        assert!(incoming.iter().all(|(_, sites)| sites.len() == 1));
    }
    #[test]
    fn anonymous_classes_and_nested_methods_do_not_share_identity_or_analysis_units() {
        let code = "<?php function helper(){} function make(){ $a=new class {function run(){helper();$this->local();} function local(){}}; $b=new class {function run(){helper();}}; $a->run();$b->run(); }";
        let graph = capture(&[("/calls/anonymous.php", code)]);
        let runs: Vec<_> = graph
            .callables
            .iter()
            .filter(|c| c.name.ends_with("::run()"))
            .collect();
        assert_eq!(runs.len(), 2);
        assert_ne!(runs[0].location, runs[1].location);
        let make = named(&graph, "make()");
        let children = graph.adjacent(&make.location, Direction::Callees);
        assert_eq!(children.len(), 2);
        assert!(
            children
                .iter()
                .all(|(c, _)| runs.iter().any(|run| run.location == c.location))
        );
        assert_eq!(
            graph
                .adjacent(&named(&graph, "helper()").location, Direction::Callers)
                .len(),
            2
        );
        assert!(graph.edges.iter().any(|e| {
            runs.iter().any(|run| run.location == e.caller)
                && graph
                    .callables
                    .iter()
                    .any(|c| c.location == e.callee && c.name.ends_with("::local()"))
        }));
    }
    #[test]
    fn frozen_overlays_and_exact_baselines_reject_same_range_replacements() {
        let path = PathBuf::from("/calls/overlay.php");
        let (db, paths) = setup(&[(
            path.to_str().unwrap(),
            "<?php function one(){} function two(){} function call(){one();}",
        )]);
        db.set_overlay(
            &path,
            "<?php function one(){} function two(){} function call(){two();}",
        );
        let graph = Graph::capture(&db, &paths, Limits::default(), || false);
        assert_eq!(
            names(&graph, named(&graph, "call()"), Direction::Callees),
            ["two()"]
        );
        assert!(graph.matches_current(&db, || false));
        db.set_overlay(
            &path,
            "<?php function one(){} function two(){} function call(){one();}",
        );
        assert!(!graph.matches_current(&db, || false));
        assert_eq!(
            names(&graph, named(&graph, "call()"), Direction::Callees),
            ["two()"]
        );
    }
    #[test]
    fn ambiguous_duplicate_declarations_and_all_capture_limits_fail_conservatively() {
        let files = [
            ("/calls/a.php", "<?php function duplicate(){}"),
            (
                "/calls/b.php",
                "<?php function duplicate(){} function caller(){duplicate();}",
            ),
        ];
        let graph = capture(&files);
        assert!(names(&graph, named(&graph, "caller()"), Direction::Callees).is_empty());
        let (db, paths) = setup(&[(
            "/calls/limits.php",
            "<?php function target(){} function caller(){target();target();}",
        )]);
        for limits in [
            Limits {
                files: 0,
                ..Default::default()
            },
            Limits {
                file_bytes: 1,
                ..Default::default()
            },
            Limits {
                total_bytes: 1,
                ..Default::default()
            },
            Limits {
                callables: 0,
                ..Default::default()
            },
            Limits {
                calls: 0,
                ..Default::default()
            },
            Limits {
                analysis_units: 0,
                ..Default::default()
            },
            Limits {
                edges: 0,
                ..Default::default()
            },
        ] {
            let graph = Graph::capture(&db, &paths, limits, || false);
            assert!(graph.incomplete);
            assert!(graph.edges.is_empty());
        }
        assert!(Graph::capture(&db, &paths, Limits::default(), || true).incomplete);
    }
    #[test]
    fn constructor_and_literal_invocation_sites_do_not_cover_nested_callable_bodies() {
        let code = "<?php function helper(){} (function(){helper();})(); (new class {function __construct(){} function run(){helper();}})->run();";
        let graph = capture(&[("/calls/sites.php", code)]);
        for offset in [
            code.find("helper();").unwrap(),
            code.rfind("helper();").unwrap(),
        ] {
            assert_eq!(
                graph
                    .target_at(Path::new("/calls/sites.php"), TextSize::new(offset as u32))
                    .unwrap()
                    .name,
                "helper()"
            );
        }
        let run = graph
            .target_at(
                Path::new("/calls/sites.php"),
                TextSize::new(code.find("run(){").unwrap() as u32),
            )
            .unwrap();
        assert!(run.name.ends_with("::run()"));
        assert_eq!(names(&graph, run, Direction::Callees), ["helper()"]);
    }
}
