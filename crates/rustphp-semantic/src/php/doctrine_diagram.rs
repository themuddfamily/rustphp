//! Static Doctrine entity diagrams from captured PHP/XML mappings. No entity
//! manager, PHP interpreter, metadata factory or database is ever invoked.
use super::{model::Location, PhpDb};
use rustphp_core::{CancellationToken, TextRange};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
#[path = "doctrine_diagram_php.rs"]
mod php;
#[cfg(test)]
#[path = "doctrine_diagram_tests.rs"]
mod tests;
#[path = "doctrine_diagram_xml.rs"]
mod xml;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityKind {
    Entity,
    MappedSuperclass,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssociationKind {
    ManyToOne,
    OneToMany,
    ManyToMany,
    OneToOne,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub column_type: String,
    pub nullable: Option<bool>,
    pub id: bool,
    pub location: Location,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Association {
    pub name: String,
    pub kind: AssociationKind,
    pub target: Option<String>,
    pub mapped_by: Option<String>,
    pub inversed_by: Option<String>,
    pub nullable: Option<bool>,
    pub location: Location,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityNode {
    pub id: String,
    pub class: String,
    pub kind: EntityKind,
    pub table: Option<String>,
    pub inheritance_strategy: Option<String>,
    pub location: Location,
    pub mapping: Location,
    pub fields: Vec<Field>,
    pub associations: Vec<Association>,
    pub parent: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    pub source: String,
    pub target: String,
    pub field: String,
    pub kind: AssociationKind,
    pub source_cardinality: String,
    pub target_cardinality: String,
    pub mapped_by: Option<String>,
    pub inversed_by: Option<String>,
    pub location: Location,
}
#[derive(Clone, Copy, Debug)]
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
    pub xml: &'a [(PathBuf, String)],
    pub cancellation: Option<&'a CancellationToken>,
    pub limits: Limits,
}
#[derive(Clone, Debug, Default)]
pub struct EntityGraph {
    pub nodes: Vec<EntityNode>,
    pub relations: Vec<Relation>,
    pub issues: Vec<String>,
    pub sources: BTreeMap<PathBuf, String>,
    pub truncated: bool,
    pub cancelled: bool,
}
pub(super) fn id(class: &str) -> String {
    class.trim_start_matches('\\').to_ascii_lowercase()
}
pub(super) fn target_name(class: &str, written: &str) -> Option<String> {
    if written.is_empty() || written.contains(['$', '(', ')', '{', '}']) {
        return None;
    }
    let result: String = if written.starts_with('\\') || written.contains('\\') {
        written.trim_start_matches('\\').into()
    } else {
        class
            .rsplit_once('\\')
            .map(|(ns, _)| format!("{ns}\\{written}"))
            .unwrap_or_else(|| written.into())
    };
    result
        .split('\\')
        .all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .enumerate()
                    .all(|(i, c)| c == '_' || c.is_alphabetic() || i > 0 && c.is_ascii_digit())
        })
        .then_some(result)
}
impl CaptureInput<'_> {
    fn cancelled(&self) -> bool {
        self.cancellation.is_some_and(|c| c.is_cancelled())
    }
}
pub fn capture(input: &CaptureInput<'_>) -> EntityGraph {
    let mut graph = EntityGraph::default();
    if input.cancelled() {
        graph.cancelled = true;
        return graph;
    }
    let mut candidates: BTreeMap<String, Vec<EntityNode>> = BTreeMap::new();
    let mut bytes = 0;
    let mut files = 0;
    for (is_xml, inputs) in [(false, input.php), (true, input.xml)] {
        for (path, text) in inputs {
            if input.cancelled() {
                graph.cancelled = true;
                graph.nodes.clear();
                graph.relations.clear();
                return graph;
            }
            if files >= input.limits.files.min(2048)
                || bytes + text.len() > input.limits.bytes.min(64 * 1024 * 1024)
            {
                graph.truncated = true;
                break;
            }
            files += 1;
            bytes += text.len();
            if text.len() > 2 * 1024 * 1024 {
                graph.truncated = true;
                graph.issues.push(format!(
                    "Doctrine mapping exceeds 2 MiB: {}",
                    path.display()
                ));
                continue;
            }
            graph.sources.insert(path.clone(), text.clone());
            let nodes = if is_xml {
                match xml::parse(input.db, path, text) {
                    Ok(nodes) => nodes,
                    Err(error) => {
                        graph.issues.push(format!("{}: {error}", path.display()));
                        continue;
                    }
                }
            } else {
                php::parse(input.db, path, text, &mut graph.issues)
            };
            for node in nodes {
                candidates.entry(node.id.clone()).or_default().push(node);
            }
        }
    }
    for (class, mut nodes) in candidates {
        if nodes.len() != 1 {
            graph.issues.push(format!(
                "Ambiguous Doctrine mapping for {class}: {} captured declarations",
                nodes.len()
            ));
            continue;
        }
        graph.nodes.push(nodes.remove(0));
    }
    graph.nodes.sort_by(|a, b| a.class.cmp(&b.class));
    if graph.nodes.len() > input.limits.nodes.min(500) {
        graph.nodes.truncate(input.limits.nodes.min(500));
        graph.truncated = true;
    }
    let index: BTreeMap<_, _> = graph.nodes.iter().map(|n| (n.id.clone(), n)).collect();
    for node in &graph.nodes {
        if input.cancelled() {
            graph.cancelled = true;
            graph.relations.clear();
            return graph;
        }
        for association in &node.associations {
            if graph.relations.len() >= input.limits.relations.min(4096) {
                graph.truncated = true;
                break;
            }
            let Some(target) = association.target.as_ref().and_then(|t| index.get(&id(t))) else {
                graph.issues.push(format!(
                    "Unresolved Doctrine association {}::{} → {}",
                    node.class,
                    association.name,
                    association.target.as_deref().unwrap_or("dynamic target")
                ));
                continue;
            };
            if target.kind != EntityKind::Entity {
                graph.issues.push(format!(
                    "Doctrine association {}::{} targets mapped superclass {}",
                    node.class, association.name, target.class
                ));
                continue;
            }
            let reverse_name = association
                .mapped_by
                .as_ref()
                .or(association.inversed_by.as_ref());
            let reverse = reverse_name.and_then(|name| {
                target.associations.iter().find(|a| {
                    &a.name == name && a.target.as_ref().is_some_and(|t| id(t) == node.id)
                })
            });
            let optional = |nullable: Option<bool>| {
                match nullable {
                    Some(false) => "1",
                    Some(true) => "0..1",
                    None => "?",
                }
                .to_string()
            };
            let (left, right) = match association.kind {
                AssociationKind::ManyToOne => ("0..*".into(), optional(association.nullable)),
                AssociationKind::OneToMany => {
                    (optional(reverse.and_then(|a| a.nullable)), "0..*".into())
                }
                AssociationKind::ManyToMany => ("0..*".into(), "0..*".into()),
                AssociationKind::OneToOne => {
                    if association.mapped_by.is_some() {
                        (optional(reverse.and_then(|a| a.nullable)), "0..1".into())
                    } else {
                        ("0..1".into(), optional(association.nullable))
                    }
                }
            };
            graph.relations.push(Relation {
                source: node.id.clone(),
                target: target.id.clone(),
                field: association.name.clone(),
                kind: association.kind,
                source_cardinality: left,
                target_cardinality: right,
                mapped_by: association.mapped_by.clone(),
                inversed_by: association.inversed_by.clone(),
                location: association.location.clone(),
            });
        }
    }
    // Every navigation target is validated against the same captured source,
    // including classes mapped only in XML and their PHP declaration location.
    let locations: Vec<_> = graph
        .nodes
        .iter()
        .flat_map(|n| {
            std::iter::once(n.location.clone()).chain(n.fields.iter().map(|f| f.location.clone()))
        })
        .collect();
    for location in locations {
        if let std::collections::btree_map::Entry::Vacant(entry) =
            graph.sources.entry(location.path.clone())
        {
            if let Some(text) = input.db.text(&location.path) {
                if bytes + text.len() <= input.limits.bytes.min(64 * 1024 * 1024)
                    && text.len() <= 2 * 1024 * 1024
                {
                    bytes += text.len();
                    entry.insert(text.to_string());
                } else {
                    graph.truncated = true;
                }
            }
        }
    }
    for node in &mut graph.nodes {
        if !graph.sources.contains_key(&node.location.path) {
            node.location = node.mapping.clone();
        }
        for field in &mut node.fields {
            if !graph.sources.contains_key(&field.location.path) {
                field.location = node.mapping.clone();
            }
        }
        for assoc in &mut node.associations {
            if !graph.sources.contains_key(&assoc.location.path) {
                assoc.location = node.mapping.clone();
            }
        }
    }
    for relation in &mut graph.relations {
        if !graph.sources.contains_key(&relation.location.path) {
            if let Some(node) = graph.nodes.iter().find(|n| n.id == relation.source) {
                relation.location = node.mapping.clone();
            }
        }
    }
    if graph.truncated {
        graph
            .issues
            .push("Doctrine diagram is limited to the captured mapping subset".into());
    }
    graph.issues.sort();
    graph.issues.dedup();
    graph
}
