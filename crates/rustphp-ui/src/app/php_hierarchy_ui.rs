//! PHP Type Hierarchy (Ctrl+H, incl. interfaces and traits), Method
//! Hierarchy, implementation/override gutter icons and class diagrams, all
//! from the project's PHP index and frozen physical semantic call graph.

use super::*;
use crate::diagram_panel::DiagramClass;
use crate::hierarchy_panel::HierarchyKind;
use rustphp_index::php::{hierarchy::parents, HierarchyItem, PhpSymbolKind, Relation};
use rustphp_semantic::hierarchy::HierarchyNode;

/// What the caret is on in a PHP file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PhpTarget {
    Class(String),
    /// `(class FQN, method name)`.
    Method(String, String),
}

/// The class or method at `offset`: a class name under the caret (resolved
/// through namespace and imports), else the method or class around it.
pub(super) fn php_target_at(text: &str, offset: u32) -> Option<PhpTarget> {
    let symbols = rustphp_index::php::scan(text).symbols;
    let method = symbols.iter().find(|symbol| {
        symbol.kind == PhpSymbolKind::Method
            && symbol.start <= offset
            && offset <= symbol.body_end.max(symbol.end)
    });
    if let Some(method) = method.filter(|m| m.start <= offset && offset <= m.end) {
        let (class, name) = method.fqn.split_once("::")?;
        return Some(PhpTarget::Method(class.to_owned(), name.to_owned()));
    }
    if let Some(name) = rustphp_index::php::extract::class_name_at(text, offset) {
        return Some(PhpTarget::Class(name));
    }
    if let Some(method) = method {
        let (class, name) = method.fqn.split_once("::")?;
        return Some(PhpTarget::Method(class.to_owned(), name.to_owned()));
    }
    symbols
        .iter()
        .filter(|symbol| {
            symbol.kind.is_class_like()
                && symbol.start <= offset
                && offset <= symbol.body_end.max(symbol.end)
        })
        .max_by_key(|symbol| symbol.start)
        .map(|symbol| PhpTarget::Class(symbol.fqn.clone()))
}

fn short(fqn: &str) -> &str {
    match fqn.rsplit_once("::") {
        Some((class, member)) => {
            let _ = class;
            member
        }
        None => fqn.rsplit('\\').next().unwrap_or(fqn),
    }
}

fn node(item: &HierarchyItem) -> HierarchyNode {
    let relation = match item.relation {
        Some(Relation::Extends) => "extends · ",
        Some(Relation::Implements) => "implements · ",
        Some(Relation::UsesTrait) => "uses trait · ",
        None => "",
    };
    let kind = match item.kind {
        PhpSymbolKind::Interface => "interface",
        PhpSymbolKind::Trait => "trait",
        PhpSymbolKind::Enum => "enum",
        PhpSymbolKind::Method => "method",
        _ => "class",
    };
    let (name, container) = match item.fqn.split_once("::") {
        Some((class, method)) => (
            format!("{}::{method}()", short(class)),
            class.rsplit_once('\\').map_or("", |(ns, _)| ns).to_owned(),
        ),
        None => (
            short(&item.fqn).to_owned(),
            item.fqn
                .rsplit_once('\\')
                .map_or("", |(ns, _)| ns)
                .to_owned(),
        ),
    };
    HierarchyNode {
        name,
        path: item.path.clone(),
        range: TextRange::new(TextSize::new(item.start), TextSize::new(item.end)),
        detail: format!(
            "{relation}{kind}{}",
            if container.is_empty() {
                String::new()
            } else {
                format!(" · {container}")
            }
        ),
        children: item.children.iter().map(node).collect(),
    }
}

pub(super) struct PhpCallHierarchySnapshot {
    graph: Arc<rustphp_semantic::php::call_hierarchy::Graph>,
    root: Option<PathBuf>,
    generation: u64,
    trusted: bool,
    buffers: Vec<(PathBuf, u64)>,
    tree_epoch: u64,
}

impl IdeApp {
    /// The current text of `path` (an open editor, else the file).
    fn php_text(&self, path: &Path) -> Option<String> {
        self.tabs
            .iter()
            .find(|tab| tab.state.path.as_deref() == Some(path))
            .map(|tab| tab.state.doc.text())
            .or_else(|| {
                if crate::archive_path::is_phar_url(path) {
                    crate::archive_path::read_entry(path).ok()
                } else {
                    std::fs::read_to_string(path).ok()
                }
            })
    }

    fn php_active(&self) -> Option<(PathBuf, u32)> {
        let tab = self.tabs.get(self.active?)?;
        (tab.state.language == Language::Php).then_some(())?;
        Some((tab.state.path.clone()?, tab.state.primary().head().into()))
    }

    /// Ctrl+H / Method Hierarchy in a PHP file; false when not handled.
    pub(super) fn php_hierarchy(&mut self, kind: HierarchyKind) -> bool {
        let Some((path, offset)) = self.php_active() else {
            return false;
        };
        self.php_hierarchy_at(kind, &path, offset)
    }

    pub(super) fn php_hierarchy_at(
        &mut self,
        kind: HierarchyKind,
        path: &Path,
        offset: u32,
    ) -> bool {
        if matches!(kind, HierarchyKind::Callers | HierarchyKind::Callees) {
            return self.php_call_hierarchy_at(kind, path, offset);
        }
        let Some(build) = self.php_index.current() else {
            self.set_status("The PHP index is being built; try again when indexing finishes");
            return true;
        };
        let Some(text) = self.php_text(path) else {
            return false;
        };
        let Some(target) = php_target_at(&text, offset) else {
            self.set_status("Place the caret on a class, interface, trait, enum or method");
            return true;
        };
        let index = &build.index;
        let filter = &build.plan.filter;
        let graph = build.graph();
        let (title, roots) = match (&target, kind) {
            (PhpTarget::Method(class, name), _) if kind == HierarchyKind::Method => (
                format!("Method Hierarchy of {}::{name}()", short(class)),
                graph
                    .method_hierarchy(index, filter, class, name)
                    .map(|item| vec![node(&item)])
                    .unwrap_or_default(),
            ),
            (PhpTarget::Method(class, _), _) | (PhpTarget::Class(class), _) => {
                let class = class.clone();
                let roots = match kind {
                    HierarchyKind::Supertypes => graph
                        .supertypes(index, filter, &class)
                        .map(|item| vec![node(&item)])
                        .unwrap_or_default(),
                    HierarchyKind::Subtypes => graph
                        .subtypes(index, filter, &class)
                        .map(|item| vec![node(&item)])
                        .unwrap_or_default(),
                    _ => {
                        let mut roots = Vec::new();
                        if let Some(item) = graph.supertypes(index, filter, &class) {
                            let mut up = node(&item);
                            up.detail = "Supertypes".into();
                            roots.push(up);
                        }
                        if let Some(item) = graph.subtypes(index, filter, &class) {
                            let mut down = node(&item);
                            down.detail = "Subtypes".into();
                            roots.push(down);
                        }
                        roots
                    }
                };
                (format!("{} of {}", kind.title(), short(&class)), roots)
            }
        };
        if roots.is_empty() {
            self.set_status("Hierarchy: nothing found at this symbol (is it indexed?)");
            return true;
        }
        self.hierarchy_panel.set(kind, title, roots);
        self.hierarchy_panel.origin =
            Some((path.to_path_buf(), TextRange::empty(TextSize::new(offset))));
        self.bottom = Some(BottomTool::Hierarchy);
        true
    }

    fn php_call_buffers(&self) -> Vec<(PathBuf, u64)> {
        self.tabs
            .iter()
            .filter(|tab| tab.state.language == Language::Php)
            .filter_map(|tab| Some((tab.state.path.clone()?, tab.state.doc.version())))
            .collect()
    }
    fn php_call_graph(&mut self, path: &Path) -> rustphp_semantic::php::call_hierarchy::Graph {
        use rustphp_semantic::php::call_hierarchy::{Graph, Limits};
        let limits = Limits::default();
        let mut paths = vec![path.to_path_buf()];
        for tab in &self.tabs {
            if tab.state.language == Language::Php
                && !tab.state.is_large_file()
                && usize::from(tab.state.doc.len()) <= limits.file_bytes
            {
                if let Some(path) = &tab.state.path {
                    paths.push(path.clone());
                }
            }
        }
        let mut skipped = false;
        if let Some(build) = self.php_index.current() {
            let mut indexed: Vec<_> = build
                .index
                .files()
                .iter()
                .filter(|file| !matches!(file.origin, rustphp_index::php::PhpOrigin::Stub(_)))
                .collect();
            indexed.sort_by_key(|file| file.path.clone());
            for file in indexed {
                if file.size <= limits.file_bytes as u64 {
                    paths.push(file.path.clone())
                } else {
                    skipped = true;
                }
            }
        }
        let db = self.php_db();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut graph = Graph::capture(&db, &paths, limits, || {
            std::time::Instant::now() >= deadline
        });
        graph.incomplete |= skipped;
        graph
    }

    fn php_call_children(
        &self,
        graph: &rustphp_semantic::php::call_hierarchy::Graph,
        target: &rustphp_semantic::php::model::Location,
        kind: HierarchyKind,
        origin: &Path,
    ) -> Vec<HierarchyNode> {
        use crate::hierarchy_panel::HierarchyScope;
        use rustphp_semantic::php::call_hierarchy::Direction;
        let direction = if kind == HierarchyKind::Callers {
            Direction::Callers
        } else {
            Direction::Callees
        };
        graph
            .adjacent(target, direction)
            .into_iter()
            .filter(|(callable, _)| match self.hierarchy_panel.scope {
                HierarchyScope::Project => true,
                HierarchyScope::Directory => callable.location.path.parent() == origin.parent(),
                HierarchyScope::File => callable.location.path == origin,
            })
            .map(|(callable, sites)| HierarchyNode {
                name: callable.name.clone(),
                path: callable.location.path.clone(),
                range: callable.location.range,
                detail: format!("{} · {}", sites.len(), callable.location.path.display()),
                children: Vec::new(),
            })
            .collect()
    }

    fn php_call_hierarchy_at(&mut self, kind: HierarchyKind, path: &Path, offset: u32) -> bool {
        let graph = Arc::new(self.php_call_graph(path));
        let Some(target) = graph.target_at(path, TextSize::new(offset)) else {
            self.set_status(if graph.incomplete {
                crate::i18n::tr_static(
                    "Native PHP call hierarchy is partial; query limits were reached",
                )
            } else {
                crate::i18n::tr_static("Place the caret on a function, method or closure")
            });
            return true;
        };
        let children = self.php_call_children(&graph, &target.location, kind, path);
        let root = HierarchyNode {
            name: target.name.clone(),
            path: target.location.path.clone(),
            range: target.location.range,
            detail: target.location.path.display().to_string(),
            children,
        };
        self.hierarchy_panel.set(
            kind,
            format!("{} of {}", kind.title(), target.name),
            vec![root],
        );
        self.hierarchy_panel.origin =
            Some((path.to_path_buf(), TextRange::empty(TextSize::new(offset))));
        self.hierarchy_panel
            .expanded_calls
            .insert((target.location.path.clone(), target.location.range));
        self.hierarchy_panel.message = Some(
            if graph.incomplete {
                crate::i18n::tr_static(
                    "Native PHP call hierarchy is partial; query limits were reached",
                )
            } else {
                crate::i18n::tr_static("Dynamic or unresolved calls are omitted")
            }
            .into(),
        );
        self.php_call_hierarchy = Some(PhpCallHierarchySnapshot {
            graph: graph.clone(),
            root: self.project.as_ref().map(|p| p.root.clone()),
            generation: self.php_index.generation(),
            trusted: !self.project_safe_mode(),
            buffers: self.php_call_buffers(),
            tree_epoch: self.hierarchy_panel.tree_epoch(),
        });
        self.bottom = Some(BottomTool::Hierarchy);
        true
    }

    /// Shared hierarchy consumer hook, called before Python/external fallback.
    pub(super) fn php_expand_call_node(
        &mut self,
        path: &Path,
        range: TextRange,
        kind: HierarchyKind,
    ) -> bool {
        if Language::from_path(path) != Language::Php
            || !matches!(kind, HierarchyKind::Callers | HierarchyKind::Callees)
        {
            return false;
        }
        let db = self.php_db();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let valid = self.php_call_hierarchy.as_ref().is_some_and(|snapshot| {
            snapshot.root == self.project.as_ref().map(|p| p.root.clone())
                && snapshot.generation == self.php_index.generation()
                && snapshot.trusted == !self.project_safe_mode()
                && snapshot.buffers == self.php_call_buffers()
                && snapshot.tree_epoch == self.hierarchy_panel.tree_epoch()
                && snapshot
                    .graph
                    .matches_current(&db, || std::time::Instant::now() >= deadline)
        });
        if !valid {
            self.hierarchy_panel
                .set_children(&path.to_path_buf(), range, Vec::new());
            self.hierarchy_panel.message = Some(
                crate::i18n::tr_static("PHP sources changed; refresh the call hierarchy").into(),
            );
            return true;
        }
        let graph = self.php_call_hierarchy.as_ref().unwrap().graph.clone();
        // Expansion requires the exact previously displayed physical identity,
        // never an enclosing/re-resolved callable after an unsaved edit.
        let Some(target) = graph
            .callables
            .iter()
            .find(|c| c.location.path == path && c.location.range == range)
        else {
            self.hierarchy_panel.message =
                Some("Hierarchy: nothing found at this symbol (is it indexed?)".into());
            return true;
        };
        let origin = self
            .hierarchy_panel
            .origin
            .as_ref()
            .map_or(path, |(path, _)| path.as_path());
        let children = self.php_call_children(&graph, &target.location, kind, origin);
        self.hierarchy_panel
            .set_children(&path.to_path_buf(), range, children);
        if graph.incomplete {
            self.hierarchy_panel.message = Some(
                crate::i18n::tr_static(
                    "Native PHP call hierarchy is partial; query limits were reached",
                )
                .into(),
            );
        }
        true
    }

    /// The class or method the name under the caret resolves to through
    /// the semantic model (native engine): the called method of
    /// `$shape->area()` or the referenced class, not the enclosing one.
    fn php_semantic_target(&mut self, offset: u32) -> Option<PhpTarget> {
        use rustphp_semantic::php::{resolve_at, MemberKind, Resolved};
        let i = self.php_native_nav_tab()?;
        let (db, path) = self.php_nav_db(i);
        match resolve_at(&db, &path, TextSize::new(offset))? {
            Resolved::Member(member) if member.kind == MemberKind::Method && !member.magic => {
                Some(PhpTarget::Method(
                    member.class.fqn.trim_start_matches('\\').to_owned(),
                    member.name.clone(),
                ))
            }
            Resolved::Class { fqn, .. } => {
                Some(PhpTarget::Class(fqn.trim_start_matches('\\').to_owned()))
            }
            _ => None,
        }
    }

    /// Go to Implementation(s) (Ctrl+Alt+B) in a PHP file: subtypes of the
    /// class at the caret, or overrides of the method (the method a call
    /// resolves to under the native engine, else the declaration around the
    /// caret).
    pub(super) fn php_goto_implementation(&mut self) -> bool {
        let Some((path, offset)) = self.php_active() else {
            return false;
        };
        let Some(build) = self.php_index.current() else {
            return false;
        };
        let target = self.php_semantic_target(offset).or_else(|| {
            self.php_text(&path)
                .and_then(|text| php_target_at(&text, offset))
        });
        let Some(target) = target else {
            return false;
        };
        let index = &build.index;
        let filter = &build.plan.filter;
        let graph = build.graph();
        let hits: Vec<_> = match &target {
            PhpTarget::Class(class) => graph
                .all_subtypes(class)
                .iter()
                .filter_map(|sub| index.class(sub, filter))
                .collect(),
            PhpTarget::Method(class, name) => graph.overriding_methods(index, filter, class, name),
        };
        let locations = hits
            .into_iter()
            .map(|hit| features::Location {
                path: hit.file.path.clone(),
                range: TextRange::new(
                    TextSize::new(hit.symbol.start),
                    TextSize::new(hit.symbol.end),
                ),
                is_stub: false,
            })
            .collect();
        self.navigate_locations(locations, "No implementations found");
        true
    }

    /// Gutter icons for a PHP editor: ↑ on classes with parents and methods
    /// that override/implement, ↓ on types with subtypes and overridden
    /// methods. Recomputed when the text or the index changes.
    pub(super) fn php_gutter_markers(
        &mut self,
        index: usize,
    ) -> Vec<super::gutter_actions::Marker> {
        let Some(build) = self.php_index.current() else {
            return Vec::new();
        };
        let state = &self.tabs[index].state;
        let key = (
            state.doc.identity(),
            state.doc.version(),
            self.php_index.generation(),
        );
        if let Some((cached, markers)) = &self.php_gutter {
            if *cached == key {
                return markers.clone();
            }
        }
        let text = state.doc.text();
        let symbols = rustphp_index::php::scan(&text).symbols;
        let index_ref = &build.index;
        let filter = &build.plan.filter;
        let graph = build.graph();
        let location = |hit: rustphp_index::php::PhpHit| features::Location {
            path: hit.file.path.clone(),
            range: TextRange::new(
                TextSize::new(hit.symbol.start),
                TextSize::new(hit.symbol.end),
            ),
            is_stub: matches!(hit.file.origin, rustphp_index::php::PhpOrigin::Stub(_)),
        };
        let mut markers = Vec::new();
        for symbol in &symbols {
            let (supers, implementations) = if symbol.kind.is_class_like() {
                let supers: Vec<_> = parents(symbol)
                    .filter_map(|(parent, _)| index_ref.class(parent, filter))
                    .map(location)
                    .collect();
                let subs: Vec<_> = graph
                    .direct_subtypes(&symbol.fqn)
                    .iter()
                    .filter_map(|(child, _)| index_ref.class(child, filter))
                    .map(location)
                    .collect();
                (supers, subs)
            } else if symbol.kind == PhpSymbolKind::Method {
                let Some((class, name)) = symbol.fqn.split_once("::") else {
                    continue;
                };
                let supers: Vec<_> = graph
                    .super_methods(index_ref, filter, class, name)
                    .into_iter()
                    .take(1)
                    .map(location)
                    .collect();
                let overrides: Vec<_> = graph
                    .overriding_methods(index_ref, filter, class, name)
                    .into_iter()
                    .take(200)
                    .map(location)
                    .collect();
                (supers, overrides)
            } else {
                continue;
            };
            if !supers.is_empty() || !implementations.is_empty() {
                markers.push(super::gutter_actions::Marker {
                    offset: TextSize::new(symbol.start),
                    supers,
                    implementations,
                });
            }
        }
        self.php_gutter = Some((key, markers.clone()));
        markers
    }

    /// Show Diagram in a PHP file: its classes with their supertypes
    /// (inheritance, implementation, trait use) and members, from the index.
    pub(super) fn php_show_diagram(&mut self) -> bool {
        let Some((path, _)) = self.php_active() else {
            return false;
        };
        let Some(build) = self.php_index.current() else {
            self.set_status("The PHP index is being built; try again when indexing finishes");
            return true;
        };
        let Some(text) = self.php_text(&path) else {
            return true;
        };
        let file_classes: Vec<String> = rustphp_index::php::scan(&text)
            .symbols
            .into_iter()
            .filter(|symbol| symbol.kind.is_class_like())
            .map(|symbol| symbol.fqn)
            .collect();
        let (classes, implementations, dependencies, truncated) = php_diagram_with_sources(
            &build.index,
            &build.plan.filter,
            &file_classes,
            60,
            &|path| self.php_text(path),
        );
        if classes.is_empty() {
            self.set_status("No classes in this file");
            return true;
        }
        let title = format!(
            "Classes in {}{}",
            path.file_name().unwrap_or_default().to_string_lossy(),
            if truncated { " (first 60 classes)" } else { "" }
        );
        if let Some(project) = &self.project {
            self.diagram_panel.project_context(&project.root);
        }
        self.diagram_panel.set(title, classes);
        self.diagram_panel.implementations = implementations;
        self.diagram_panel.dependencies = dependencies;
        self.diagram_panel.show_dependencies = true;
        self.diagram_panel.show_implementations = true;
        self.bottom = Some(BottomTool::Diagram);
        true
    }
}

/// Diagram classes for `roots` and their supertypes (breadth first, at most
/// `limit`): extends and implements are bases (implementations marked), trait
/// use is a dependency edge.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::type_complexity)]
pub(super) fn php_diagram(
    index: &rustphp_index::php::PhpIndex,
    filter: &rustphp_index::php::PhpIndexFilter,
    roots: &[String],
    limit: usize,
) -> (
    Vec<DiagramClass>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    bool,
) {
    php_diagram_with_sources(index, filter, roots, limit, &|_| None)
}

/// The UML properties of the class whose name starts at `name_start` in
/// `text`: declared and constructor-promoted properties with visibility
/// (`+`/`#`/`-`), `readonly` and type, in source order.
fn source_properties(text: &str, name_start: u32) -> Option<Vec<String>> {
    use crate::editor::syntax_support::StructureKind as K;
    let items = crate::editor::php_structure::outline(text);
    let at = items.iter().position(|item| {
        item.kind == K::Class && u32::from(item.name_range.start()) == name_start
    })?;
    let depth = items[at].depth;
    let mut fields = Vec::new();
    for item in items[at + 1..].iter().take_while(|item| item.depth > depth) {
        if item.depth != depth + 1 || item.kind != K::Variable {
            continue;
        }
        // Structure details read `: type  vis[ readonly]`.
        let (ty, modifiers) = item
            .detail
            .rsplit_once("  ")
            .unwrap_or(("", item.detail.as_str()));
        fields.push(format!("{} {}{ty}", modifiers.trim(), item.name));
    }
    Some(fields)
}

/// [`php_diagram`] reading class sources through `source`: properties then
/// come from the source (including constructor-promoted ones, with
/// visibility, `readonly` and type) instead of the index's bare names.
#[allow(clippy::type_complexity)]
pub(super) fn php_diagram_with_sources(
    index: &rustphp_index::php::PhpIndex,
    filter: &rustphp_index::php::PhpIndexFilter,
    roots: &[String],
    limit: usize,
    source: &dyn Fn(&Path) -> Option<String>,
) -> (
    Vec<DiagramClass>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    bool,
) {
    let id = |fqn: &str| fqn.trim_start_matches('\\').to_ascii_lowercase();
    let mut queue: std::collections::VecDeque<String> = roots.iter().cloned().collect();
    let mut seen = std::collections::HashSet::new();
    let (mut classes, mut implementations, mut dependencies) = (Vec::new(), Vec::new(), Vec::new());
    let mut truncated = false;
    while let Some(fqn) = queue.pop_front() {
        if !seen.insert(id(&fqn)) {
            continue;
        }
        if classes.len() >= limit {
            truncated = true;
            break;
        }
        // Prefer the real declaration over IDE-helper stubs
        // (`_ide_helper_models.php` redeclares models as `extends \Eloquent`).
        let hits = index.classes(&fqn, filter);
        let helper = |hit: &rustphp_index::php::PhpHit<'_>| {
            hit.file
                .path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("_ide_helper"))
        };
        let Some(hit) = hits
            .iter()
            .find(|hit| !helper(hit))
            .or_else(|| hits.first())
        else {
            continue;
        };
        let symbol = hit.symbol;
        let mut bases = Vec::new();
        for (parent, relation) in parents(symbol) {
            match relation {
                Relation::UsesTrait => dependencies.push((id(&symbol.fqn), id(parent))),
                Relation::Implements => {
                    bases.push(id(parent));
                    implementations.push((id(&symbol.fqn), id(parent)));
                }
                Relation::Extends => bases.push(id(parent)),
            }
            queue.push_back(parent.to_owned());
        }
        let (mut fields, mut methods) = (Vec::new(), Vec::new());
        let properties =
            source(&hit.file.path).and_then(|text| source_properties(&text, symbol.start));
        let prefix = format!("{}::", symbol.fqn);
        for member in hit.file.symbols.iter().filter(|member| {
            member.kind.is_member()
                && member.fqn.starts_with(&prefix)
                && filter.admits(&rustphp_index::php::PhpHit {
                    symbol: member,
                    file: hit.file,
                })
        }) {
            let name = member.name.clone();
            match member.kind {
                PhpSymbolKind::Method => methods.push(format!("{name}()")),
                PhpSymbolKind::EnumCase => fields.push(format!("case {name}")),
                PhpSymbolKind::ClassConstant => fields.push(format!("const {name}")),
                _ if properties.is_some() => {}
                _ => fields.push(name),
            }
        }
        fields.extend(properties.unwrap_or_default());
        let stereotype = match symbol.kind {
            PhpSymbolKind::Interface => " «interface»",
            PhpSymbolKind::Trait => " «trait»",
            PhpSymbolKind::Enum => " «enum»",
            _ => "",
        };
        classes.push(DiagramClass {
            id: id(&symbol.fqn),
            name: format!("{}{stereotype}", short(&symbol.fqn)),
            path: hit.file.path.clone(),
            range: TextRange::new(TextSize::new(symbol.start), TextSize::new(symbol.end)),
            bases,
            fields,
            methods,
        });
    }
    // Edges only between classes on the diagram.
    let present: std::collections::HashSet<String> = classes.iter().map(|c| c.id.clone()).collect();
    for class in &mut classes {
        class.bases.retain(|base| present.contains(base));
    }
    implementations.retain(|(a, b)| present.contains(a) && present.contains(b));
    dependencies.retain(|(a, b)| present.contains(a) && present.contains(b));
    (classes, implementations, dependencies, truncated)
}

impl IdeApp {
    /// Settings › Tools › Shared Indexes › PHP: the bundles in use, and
    /// local generation of stubs (per PHP version) and package bundles.
    pub(super) fn php_shared_indexes_section(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        ui.heading(crate::i18n::tr_static("PHP"));
        ui.label(
            egui::RichText::new(crate::i18n::tr_static("Create reusable indexes for this project's PHP sources, bundled runtime stubs and installed Composer packages. Bundles stay on this computer."))
                .color(dim),
        );
        let cache = crate::symbol_index::index_dir();
        let bundles =
            rustphp_index::php::shared::bundles_in(&[cache.join(crate::php_index::SHARED_DIR)]);
        if let Some(build) = self.php_index.current() {
            ui.label(crate::i18n::tr_fmt(
                "Project index: {files} files, {symbols} symbols; {shared} files from shared indexes in the last build",
                &[("files", &build.stats.files), ("symbols", &build.stats.symbols), ("shared", &build.stats.from_shared)]
            ));
            if let Some(shared) = &build.plan.input.shared {
                ui.label(crate::i18n::tr_fmt(
                    "In use: {names}",
                    &[("names", &shared.names.join(", "))],
                ));
            }
        }
        for bundle in &bundles {
            let size = std::fs::metadata(bundle).map(|m| m.len()).unwrap_or(0);
            ui.label(
                egui::RichText::new(format!(
                    "{} · {} KB",
                    bundle.file_name().unwrap_or_default().to_string_lossy(),
                    size / 1024
                ))
                .monospace(),
            );
        }
        let level = self
            .php_index
            .current()
            .and_then(|build| build.plan.filter.language_level)
            .map(|(major, minor)| format!("{major}.{minor}"))
            .unwrap_or_else(|| "8.4".into());
        ui.horizontal_wrapped(|ui| {
            let busy = self.php_index.exporting();
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(format!("Generate for PHP {level} and popular packages")),
                )
                .on_hover_text(crate::php_index::POPULAR_PACKAGES.join(", "))
                .clicked()
            {
                self.php_index
                    .start_export(&cache, vec![level.clone()], false);
            }
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(crate::i18n::tr_static(
                        "Generate for every installed package",
                    )),
                )
                .clicked()
            {
                self.php_index
                    .start_export(&cache, vec![level.clone()], true);
            }
            if !bundles.is_empty()
                && ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(crate::i18n::tr_static("Delete PHP bundles")),
                    )
                    .clicked()
            {
                for bundle in &bundles {
                    let _ = std::fs::remove_file(bundle);
                }
                self.php_index.files_changed();
            }
        });
        if let Some(message) = &self.php_index.export_message {
            ui.label(egui::RichText::new(message).color(dim));
        }
        ui.separator();
    }
}

/// [`php_diagram`] for the real-project test in `crate::php_index`.
#[cfg(test)]
#[allow(clippy::type_complexity)]
pub(crate) fn php_diagram_for_tests(
    index: &rustphp_index::php::PhpIndex,
    filter: &rustphp_index::php::PhpIndexFilter,
    roots: &[String],
    limit: usize,
) -> (
    Vec<DiagramClass>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    bool,
) {
    php_diagram(index, filter, roots, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "<?php\nnamespace App;\nuse Vendor\\Base;\ninterface Shape { public function area(): float; }\ntrait Named { public function name() {} }\nabstract class Polygon extends Base implements Shape {\n    use Named;\n    public const SIDES = 0;\n    protected $label;\n    public function area(): float { return 0; }\n}\nfinal class Square extends Polygon { public function area(): float { return 1; } }\n";

    fn index() -> (
        rustphp_index::php::PhpIndex,
        rustphp_index::php::PhpIndexFilter,
    ) {
        let mut index = rustphp_index::php::PhpIndex::default();
        index.insert(
            "/p/src/model.php".into(),
            rustphp_index::php::PhpOrigin::Project,
            rustphp_index::php::scan(SRC),
        );
        index.insert(
            "/p/vendor/base.php".into(),
            rustphp_index::php::PhpOrigin::Vendor("vendor/base".into()),
            rustphp_index::php::scan("<?php namespace Vendor; class Base {}"),
        );
        (index, Default::default())
    }

    #[test]
    fn caret_targets_classes_by_name_and_methods_by_body() {
        let at = |needle: &str| php_target_at(SRC, (SRC.find(needle).unwrap() + 1) as u32);
        assert_eq!(
            at("Base implements"),
            Some(PhpTarget::Class("Vendor\\Base".into()))
        );
        assert_eq!(
            at("Polygon extends"),
            Some(PhpTarget::Class("App\\Polygon".into()))
        );
        assert_eq!(
            at("return 1"),
            Some(PhpTarget::Method("App\\Square".into(), "area".into()))
        );
        assert_eq!(
            at("protected $label"),
            Some(PhpTarget::Class("App\\Polygon".into()))
        );
    }

    #[test]
    fn diagram_has_inheritance_implementation_and_trait_edges_with_members() {
        let (index, filter) = index();
        let (classes, implementations, dependencies, truncated) = php_diagram(
            &index,
            &filter,
            &["App\\Square".into(), "App\\Polygon".into()],
            60,
        );
        assert!(!truncated);
        let names: Vec<_> = classes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Square",
                "Polygon",
                "Base",
                "Shape «interface»",
                "Named «trait»"
            ]
        );
        let polygon = &classes[1];
        assert_eq!(polygon.bases, ["vendor\\base", "app\\shape"]);
        assert_eq!(polygon.fields, ["const SIDES", "$label"]);
        assert_eq!(polygon.methods, ["area()"]);
        assert_eq!(
            implementations,
            [("app\\polygon".to_string(), "app\\shape".to_string())]
        );
        assert_eq!(
            dependencies,
            [("app\\polygon".to_string(), "app\\named".to_string())]
        );
        let (classes, _, _, truncated) = php_diagram(&index, &filter, &["App\\Square".into()], 2);
        assert!(truncated && classes.len() == 2);
    }

    #[test]
    fn hierarchy_items_become_panel_nodes_with_relations() {
        let (index, filter) = index();
        let graph = rustphp_index::php::TypeGraph::build(&index, &filter);
        let up = graph.supertypes(&index, &filter, "App\\Square").unwrap();
        let tree = node(&up);
        assert_eq!(tree.name, "Square");
        assert_eq!(tree.detail, "class · App");
        let polygon = &tree.children[0];
        assert_eq!(polygon.detail, "extends · class · App");
        let details: Vec<_> = polygon.children.iter().map(|c| c.detail.as_str()).collect();
        assert_eq!(
            details,
            [
                "extends · class · Vendor",
                "implements · interface · App",
                "uses trait · trait · App"
            ]
        );
        let method = graph
            .method_hierarchy(&index, &filter, "App\\Square", "area")
            .unwrap();
        assert_eq!(node(&method).name, "Shape::area()");
    }
    #[test]
    fn native_call_panel_routes_both_kinds_and_refuses_changed_source_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("calls.php");
        let text = "<?php function tail(){} function leaf(){tail();} function caller(){leaf();}";
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, None);
        app.open_file(&path);
        assert!(app.php_hierarchy_at(
            HierarchyKind::Callers,
            &path,
            text.find("leaf()").unwrap() as u32
        ));
        assert_eq!(app.hierarchy_panel.roots[0].name, "leaf()");
        assert_eq!(app.hierarchy_panel.roots[0].children[0].name, "caller()");
        assert!(app.php_hierarchy_at(
            HierarchyKind::Callees,
            &path,
            text.find("caller()").unwrap() as u32
        ));
        let leaf = app.hierarchy_panel.roots[0].children[0].clone();
        assert_eq!(leaf.name, "leaf()");
        assert!(app.php_expand_call_node(&leaf.path, leaf.range, HierarchyKind::Callees));
        assert_eq!(
            app.hierarchy_panel.roots[0].children[0].children[0].name,
            "tail()"
        );
        let active = app.active.unwrap();
        app.tabs[active].state.doc =
            rustphp_text::Document::new(&text.replace("tail();", "leaf();"));
        assert!(app.php_expand_call_node(&leaf.path, leaf.range, HierarchyKind::Callees));
        assert!(app.hierarchy_panel.roots[0].children[0].children.is_empty());
        assert_eq!(
            app.hierarchy_panel.message.as_deref(),
            Some(crate::i18n::tr_static(
                "PHP sources changed; refresh the call hierarchy"
            ))
        );
    }

    #[test]
    fn diagram_lists_promoted_properties_with_visibility_readonly_and_type() {
        let src = "<?php\nnamespace App;\nfinal class Greeter\n{\n    public const HI = 'hi';\n    protected ?int $count = null;\n    public function __construct(private string $name, public readonly array $tags = [], int $plain = 0) {}\n    public function greet(): string { return $this->name; }\n}\n";
        let mut index = rustphp_index::php::PhpIndex::default();
        index.insert(
            "/p/src/Greeter.php".into(),
            rustphp_index::php::PhpOrigin::Project,
            rustphp_index::php::scan(src),
        );
        let filter = Default::default();
        let source =
            |path: &Path| (path == Path::new("/p/src/Greeter.php")).then(|| src.to_string());
        let (classes, ..) =
            php_diagram_with_sources(&index, &filter, &["App\\Greeter".into()], 60, &source);
        assert_eq!(
            classes[0].fields,
            [
                "const HI",
                "# $count: ?int",
                "- $name: string",
                "+ readonly $tags: array"
            ]
        );
        assert_eq!(classes[0].methods, ["__construct()", "greet()"]);
        // Without sources the index's bare names remain.
        let (classes, ..) = php_diagram(&index, &filter, &["App\\Greeter".into()], 60);
        assert_eq!(classes[0].fields, ["const HI", "$count"]);
    }

    #[test]
    fn diagram_prefers_the_model_over_its_ide_helper_redeclaration() {
        let mut index = rustphp_index::php::PhpIndex::default();
        // The helper sorts first by path; the diagram must still draw the model.
        index.insert(
            "/p/_ide_helper_models.php".into(),
            rustphp_index::php::PhpOrigin::Project,
            rustphp_index::php::scan(
                "<?php\nnamespace App\\Models{\n/** @property int $id */\nclass User extends \\Eloquent {}\n}\n",
            ),
        );
        index.insert(
            "/p/app/Models/User.php".into(),
            rustphp_index::php::PhpOrigin::Project,
            rustphp_index::php::scan(
                "<?php\nnamespace App\\Models;\nuse Illuminate\\Foundation\\Auth\\User as Authenticatable;\nclass User extends Authenticatable\n{\n    protected $fillable = [];\n    public function posts() {}\n}\n",
            ),
        );
        index.insert(
            "/p/vendor/User.php".into(),
            rustphp_index::php::PhpOrigin::Vendor("laravel/framework".into()),
            rustphp_index::php::scan(
                "<?php\nnamespace Illuminate\\Foundation\\Auth;\nclass User {}\n",
            ),
        );
        let (classes, ..) = php_diagram(
            &index,
            &Default::default(),
            &["App\\Models\\User".into()],
            60,
        );
        assert_eq!(classes.len(), 2, "the model and its real parent");
        assert_eq!(
            classes[0].path,
            std::path::PathBuf::from("/p/app/Models/User.php")
        );
        assert_eq!(classes[0].bases, ["illuminate\\foundation\\auth\\user"]);
        assert_eq!(classes[0].fields, ["$fillable"]);
        assert_eq!(classes[0].methods, ["posts()"]);
    }
}
