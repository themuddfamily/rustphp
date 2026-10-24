//! Type and method hierarchies from the PHP index: parents (`extends`,
//! `implements`, trait `use`), subtypes through a reverse map, method
//! overrides and implementations. Names resolve to their best declaration
//! (project before vendor before stubs), so a vendored duplicate never
//! splits a hierarchy.

use super::extract::{PhpSymbol, PhpSymbolKind};
use super::index::{PhpHit, PhpIndex, PhpIndexFilter};
use rustc_hash::{FxHashMap, FxHashSet};

/// How a type relates to its parent.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Relation {
    Extends,
    Implements,
    UsesTrait,
}

/// A node of a type or method hierarchy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchyItem {
    /// Class FQN, or `Class::method` for method hierarchies.
    pub fqn: String,
    pub kind: PhpSymbolKind,
    /// How this node relates to its parent node in the tree (None at the root).
    pub relation: Option<Relation>,
    pub path: std::path::PathBuf,
    pub start: u32,
    pub end: u32,
    pub children: Vec<HierarchyItem>,
}

/// Reverse edges over every class-like declaration of an index; build it
/// once per index generation.
#[derive(Default, Debug)]
pub struct TypeGraph {
    /// lower-case parent FQN → (child FQN as declared, relation).
    children: FxHashMap<String, Vec<(String, Relation)>>,
}

const DEPTH_LIMIT: usize = 32;
const CHILD_LIMIT: usize = 2000;

/// The class's direct parents, in declaration order.
pub fn parents(symbol: &PhpSymbol) -> impl Iterator<Item = (&str, Relation)> {
    symbol
        .extends
        .iter()
        .map(|name| (name.as_str(), Relation::Extends))
        .chain(
            symbol
                .implements
                .iter()
                .map(|name| (name.as_str(), Relation::Implements)),
        )
        .chain(
            symbol
                .uses
                .iter()
                .map(|name| (name.as_str(), Relation::UsesTrait)),
        )
}

fn item(hit: &PhpHit, relation: Option<Relation>) -> HierarchyItem {
    HierarchyItem {
        fqn: hit.symbol.fqn.clone(),
        kind: hit.symbol.kind,
        relation,
        path: hit.file.path.clone(),
        start: hit.symbol.start,
        end: hit.symbol.end,
        children: Vec::new(),
    }
}

impl TypeGraph {
    pub fn build(index: &PhpIndex, filter: &PhpIndexFilter) -> TypeGraph {
        let mut graph = TypeGraph::default();
        let mut seen = FxHashSet::default();
        for file in index.files() {
            for symbol in file.symbols.iter().filter(|s| s.kind.is_class_like()) {
                // One entry per FQN: its best declaration (files are sorted by origin).
                if !seen.insert(symbol.fqn.to_ascii_lowercase()) {
                    continue;
                }
                if !filter.admits(&PhpHit { symbol, file }) {
                    continue;
                }
                for (parent, relation) in parents(symbol) {
                    graph
                        .children
                        .entry(parent.to_ascii_lowercase())
                        .or_default()
                        .push((symbol.fqn.clone(), relation));
                }
            }
        }
        for children in graph.children.values_mut() {
            children.sort();
            children.dedup();
        }
        graph
    }

    /// Direct subtypes of `fqn` (subclasses, implementors, trait users).
    pub fn direct_subtypes(&self, fqn: &str) -> &[(String, Relation)] {
        self.children
            .get(&fqn.trim_start_matches('\\').to_ascii_lowercase())
            .map_or(&[], Vec::as_slice)
    }

    pub fn has_subtypes(&self, fqn: &str) -> bool {
        !self.direct_subtypes(fqn).is_empty()
    }

    /// Every transitive subtype FQN (breadth first, bounded).
    pub fn all_subtypes(&self, fqn: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = FxHashSet::default();
        let mut queue = vec![fqn.to_owned()];
        while let Some(next) = queue.pop() {
            for (child, _) in self.direct_subtypes(&next) {
                if out.len() >= CHILD_LIMIT {
                    return out;
                }
                if seen.insert(child.to_ascii_lowercase()) {
                    out.push(child.clone());
                    queue.push(child.clone());
                }
            }
        }
        out
    }

    /// Supertypes tree rooted at `fqn` (children are its parents).
    pub fn supertypes(
        &self,
        index: &PhpIndex,
        filter: &PhpIndexFilter,
        fqn: &str,
    ) -> Option<HierarchyItem> {
        fn walk(
            index: &PhpIndex,
            filter: &PhpIndexFilter,
            hit: PhpHit,
            relation: Option<Relation>,
            depth: usize,
            seen: &mut FxHashSet<String>,
        ) -> HierarchyItem {
            let mut node = item(&hit, relation);
            if depth < DEPTH_LIMIT && seen.insert(hit.symbol.fqn.to_ascii_lowercase()) {
                for (parent, relation) in parents(hit.symbol) {
                    match index.class(parent, filter) {
                        Some(parent) => node.children.push(walk(
                            index,
                            filter,
                            parent,
                            Some(relation),
                            depth + 1,
                            seen,
                        )),
                        // Unresolved parents still show (by name).
                        None => node.children.push(HierarchyItem {
                            fqn: parent.to_owned(),
                            kind: PhpSymbolKind::Class,
                            relation: Some(relation),
                            path: Default::default(),
                            start: 0,
                            end: 0,
                            children: Vec::new(),
                        }),
                    }
                }
            }
            node
        }
        let root = index.class(fqn, filter)?;
        Some(walk(
            index,
            filter,
            root,
            None,
            0,
            &mut FxHashSet::default(),
        ))
    }

    /// Subtypes tree rooted at `fqn`.
    pub fn subtypes(
        &self,
        index: &PhpIndex,
        filter: &PhpIndexFilter,
        fqn: &str,
    ) -> Option<HierarchyItem> {
        let root = index.class(fqn, filter)?;
        let mut node = item(&root, None);
        let mut seen = FxHashSet::default();
        let mut budget = CHILD_LIMIT;
        self.fill_subtypes(index, filter, &mut node, 0, &mut seen, &mut budget);
        Some(node)
    }

    fn fill_subtypes(
        &self,
        index: &PhpIndex,
        filter: &PhpIndexFilter,
        node: &mut HierarchyItem,
        depth: usize,
        seen: &mut FxHashSet<String>,
        budget: &mut usize,
    ) {
        if depth >= DEPTH_LIMIT || !seen.insert(node.fqn.to_ascii_lowercase()) {
            return;
        }
        for (child, relation) in self.direct_subtypes(&node.fqn) {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            if let Some(hit) = index.class(child, filter) {
                let mut child = item(&hit, Some(*relation));
                self.fill_subtypes(index, filter, &mut child, depth + 1, seen, budget);
                node.children.push(child);
            }
        }
    }

    /// Declarations of method `name` in the supertypes of `class` (nearest
    /// first): what a method overrides or implements.
    pub fn super_methods<'a>(
        &self,
        index: &'a PhpIndex,
        filter: &PhpIndexFilter,
        class: &str,
        name: &str,
    ) -> Vec<PhpHit<'a>> {
        let mut out = Vec::new();
        let mut seen = FxHashSet::default();
        let mut queue: std::collections::VecDeque<String> = index
            .class(class, filter)
            .map(|hit| parents(hit.symbol).map(|(p, _)| p.to_owned()).collect())
            .unwrap_or_default();
        while let Some(next) = queue.pop_front() {
            if !seen.insert(next.to_ascii_lowercase()) || seen.len() > CHILD_LIMIT {
                continue;
            }
            let Some(parent) = index.class(&next, filter) else {
                continue;
            };
            if let Some(method) = method_of(index, filter, &parent.symbol.fqn, name) {
                out.push(method);
            }
            queue.extend(parents(parent.symbol).map(|(p, _)| p.to_owned()));
        }
        out
    }

    /// Methods named `name` in subtypes of `class`: its overrides and
    /// implementations.
    pub fn overriding_methods<'a>(
        &self,
        index: &'a PhpIndex,
        filter: &PhpIndexFilter,
        class: &str,
        name: &str,
    ) -> Vec<PhpHit<'a>> {
        self.all_subtypes(class)
            .iter()
            .filter_map(|sub| method_of(index, filter, sub, name))
            .collect()
    }

    /// Method hierarchy of `class::name`: the topmost declaration in the
    /// supertypes as the root, with every override below its class.
    pub fn method_hierarchy(
        &self,
        index: &PhpIndex,
        filter: &PhpIndexFilter,
        class: &str,
        name: &str,
    ) -> Option<HierarchyItem> {
        let base = self
            .super_methods(index, filter, class, name)
            .last()
            .map(|hit| hit.symbol.fqn.split("::").next().unwrap_or("").to_owned())
            .unwrap_or_else(|| class.to_owned());
        let mut root = self.subtypes(index, filter, &base)?;
        fn mark(index: &PhpIndex, filter: &PhpIndexFilter, node: &mut HierarchyItem, name: &str) {
            if let Some(method) = method_of(index, filter, &node.fqn, name) {
                node.fqn = method.symbol.fqn.clone();
                node.kind = PhpSymbolKind::Method;
                node.path = method.file.path.clone();
                node.start = method.symbol.start;
                node.end = method.symbol.end;
            }
            for child in &mut node.children {
                mark(index, filter, child, name);
            }
        }
        mark(index, filter, &mut root, name);
        Some(root)
    }
}

/// Method `name` declared directly in class `class` (case-insensitive).
pub fn method_of<'a>(
    index: &'a PhpIndex,
    filter: &PhpIndexFilter,
    class: &str,
    name: &str,
) -> Option<PhpHit<'a>> {
    index.members(class, filter).into_iter().find(|hit| {
        hit.symbol.kind == PhpSymbolKind::Method && hit.symbol.name.eq_ignore_ascii_case(name)
    })
}

#[cfg(test)]
mod tests {
    use super::super::extract::scan;
    use super::super::index::PhpOrigin;
    use super::*;

    fn index() -> PhpIndex {
        let mut index = PhpIndex::default();
        index.insert(
            "/p/src/model.php".into(),
            PhpOrigin::Project,
            scan(r#"<?php
namespace App;
use Vendor\Base;
interface Shape { public function area(): float; }
trait Named { public function name() {} }
abstract class Polygon extends Base implements Shape { use Named; public function area(): float { return 0; } }
final class Square extends Polygon { public function area(): float { return 1; } }
class Triangle extends Polygon {}
enum Kind implements Shape { case A; public function area(): float { return 2; } }
"#),
        );
        index.insert(
            "/p/vendor/base.php".into(),
            PhpOrigin::Vendor("vendor/base".into()),
            scan("<?php namespace Vendor; class Base { public function name() {} }"),
        );
        index
    }

    #[test]
    fn supertypes_subtypes_and_relations_cover_interfaces_and_traits() {
        let index = index();
        let filter = PhpIndexFilter::default();
        let graph = TypeGraph::build(&index, &filter);
        let mut kids: Vec<_> = graph
            .direct_subtypes("app\\polygon")
            .iter()
            .map(|(name, relation)| (name.as_str(), *relation))
            .collect();
        kids.sort();
        assert_eq!(
            kids,
            [
                ("App\\Square", Relation::Extends),
                ("App\\Triangle", Relation::Extends)
            ]
        );
        assert_eq!(
            graph.direct_subtypes("App\\Named"),
            [("App\\Polygon".to_string(), Relation::UsesTrait)]
        );
        let shape = graph.subtypes(&index, &filter, "App\\Shape").unwrap();
        let names: Vec<_> = shape.children.iter().map(|c| c.fqn.as_str()).collect();
        assert_eq!(names, ["App\\Kind", "App\\Polygon"]);
        assert_eq!(
            shape.children[1].children.len(),
            2,
            "Square and Triangle below Polygon"
        );
        let up = graph.supertypes(&index, &filter, "App\\Square").unwrap();
        let polygon = &up.children[0];
        assert_eq!(polygon.fqn, "App\\Polygon");
        let parents: Vec<_> = polygon
            .children
            .iter()
            .map(|c| (c.fqn.as_str(), c.relation))
            .collect();
        assert_eq!(
            parents,
            [
                ("Vendor\\Base", Some(Relation::Extends)),
                ("App\\Shape", Some(Relation::Implements)),
                ("App\\Named", Some(Relation::UsesTrait)),
            ]
        );
        assert_eq!(graph.all_subtypes("App\\Shape").len(), 4);
    }

    #[test]
    fn method_overrides_and_implementations() {
        let index = index();
        let filter = PhpIndexFilter::default();
        let graph = TypeGraph::build(&index, &filter);
        let supers: Vec<_> = graph
            .super_methods(&index, &filter, "App\\Square", "AREA")
            .iter()
            .map(|hit| hit.symbol.fqn.clone())
            .collect();
        assert_eq!(supers, ["App\\Polygon::area", "App\\Shape::area"]);
        let overrides: Vec<_> = graph
            .overriding_methods(&index, &filter, "App\\Shape", "area")
            .iter()
            .map(|hit| hit.symbol.fqn.clone())
            .collect();
        assert_eq!(overrides.len(), 3, "{overrides:?}");
        let tree = graph
            .method_hierarchy(&index, &filter, "App\\Square", "area")
            .unwrap();
        assert_eq!(tree.fqn, "App\\Shape::area");
        let polygon = tree
            .children
            .iter()
            .find(|c| c.fqn == "App\\Polygon::area")
            .unwrap();
        assert!(polygon
            .children
            .iter()
            .any(|c| c.fqn == "App\\Square::area"));
        // Triangle inherits area(): it stays a class node.
        assert!(polygon.children.iter().any(|c| c.fqn == "App\\Triangle"));
        // A trait method and the parent class's method of the same name.
        let named: Vec<_> = graph
            .super_methods(&index, &filter, "App\\Polygon", "name")
            .iter()
            .map(|hit| hit.symbol.fqn.clone())
            .collect();
        assert_eq!(named, ["Vendor\\Base::name", "App\\Named::name"]);
    }
}
