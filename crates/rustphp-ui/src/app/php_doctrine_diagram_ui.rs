//! Bounded, cancellable Doctrine mapping capture. Private native PHP database,
//! editor overlays and immutable index handle; no project/runtime execution.
use super::*;
use rustphp_semantic::php::{
    db::{IndexSource, MemorySource, PhpSource},
    doctrine_diagram::{self, AssociationKind, EntityGraph, EntityKind, Limits},
    PhpDb,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc,
};
fn php_path(path: &Path) -> bool {
    rustphp_syntax::php::is_php_file(path.to_str().unwrap_or(""))
}
type ModelHelperPolicy = rustphp_semantic::php::laravel::model_helpers::ModelHelperPolicy;
#[derive(Clone)]
struct Stamp {
    root: PathBuf,
    index: u64,
    trusted: bool,
    model_helpers: Option<ModelHelperPolicy>,
    fs_revision: u64,
    owner: u64,
    documents: Vec<(PathBuf, u64)>,
}
struct Job {
    stamp: Stamp,
    cancel: rustphp_core::CancellationToken,
    result: mpsc::Receiver<EntityGraph>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
#[derive(Default)]
pub(super) struct DoctrineDiagramUi {
    job: Option<Job>,
}
fn mapping_paths(root: &Path, cancel: &rustphp_core::CancellationToken) -> (Vec<PathBuf>, bool) {
    let mut stack = vec![(root.join("config"), 0), (root.join("src"), 0)];
    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    let mut truncated = false;
    while let Some((dir, depth)) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        if depth > 24 || seen.len() >= 2048 || files.len() >= 256 {
            truncated = true;
            break;
        }
        let canonical = dir.canonicalize_plain().unwrap_or_else(|_| dir.clone());
        if !seen.insert(canonical) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.take(4097).filter_map(Result::ok).collect();
        if entries.len() > 4096 {
            truncated = true;
            entries.truncate(4096);
        }
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            let Ok(kind) = entry.metadata().map(|m| m.file_type()) else {
                continue;
            };
            if kind.is_dir() {
                stack.push((path, depth + 1));
            } else if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(".orm.xml"))
            {
                files.push(path);
            }
        }
    }
    (files, truncated)
}
struct CapturedSource {
    base: Arc<dyn PhpSource>,
    text: MemorySource,
    paths: BTreeSet<PathBuf>,
}
impl PhpSource for CapturedSource {
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        self.text.read(path)
    }
    fn class_files(&self, name: &str) -> Vec<PathBuf> {
        let preferred = self.base.class_files(name);
        if preferred.first().is_some_and(|p| !self.paths.contains(p)) {
            return preferred.into_iter().take(1).collect();
        }
        let mut paths: Vec<_> = self
            .base
            .class_files(name)
            .into_iter()
            .filter(|p| self.paths.contains(p))
            .collect();
        for path in self.text.class_files(name) {
            if !paths.contains(&path) {
                paths.push(path)
            }
        }
        paths
    }
    fn function_files(&self, name: &str) -> Vec<PathBuf> {
        self.text.function_files(name)
    }
    fn constant_files(&self, name: &str) -> Vec<PathBuf> {
        self.text.constant_files(name)
    }
}
fn bounded_read(source: &dyn PhpSource, path: &Path) -> Option<String> {
    if !source.reads_disk() {
        if let Some(text) = source.read(path) {
            return (text.len() <= 2 * 1024 * 1024).then(|| text.to_string());
        }
    }
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(2 * 1024 * 1024 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= 2 * 1024 * 1024).then_some(text)
}
fn capture(
    source: Arc<dyn PhpSource>,
    root: &Path,
    paths: Vec<PathBuf>,
    overlays: BTreeMap<PathBuf, String>,
    excluded: BTreeSet<PathBuf>,
    model_helpers: Option<ModelHelperPolicy>,
    cancel: rustphp_core::CancellationToken,
) -> EntityGraph {
    let (mut php, mut xml) = (BTreeMap::new(), BTreeMap::new());
    let mut bytes = 0;
    let mut truncated = !excluded.is_empty();
    let (mut xml_paths, mapping_truncated) = mapping_paths(root, &cancel);
    truncated |= mapping_truncated;
    xml_paths.extend(
        overlays
            .keys()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with(".orm.xml"))
            })
            .cloned(),
    );
    xml_paths.sort();
    xml_paths.dedup();
    let mut ordered: Vec<_> = overlays.keys().filter(|p| php_path(p)).cloned().collect();
    ordered.extend(paths);
    if let Some(policy) = &model_helpers {
        ordered.extend(policy.files.iter().cloned());
    }
    let mut seen = BTreeSet::new();
    for path in ordered.into_iter().chain(xml_paths) {
        if cancel.is_cancelled() {
            break;
        }
        if excluded.contains(&path) {
            truncated = true;
            continue;
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        if seen.len() > 512 || bytes >= 16 * 1024 * 1024 {
            truncated = true;
            break;
        }
        let text = overlays
            .get(&path)
            .cloned()
            .or_else(|| bounded_read(source.as_ref(), &path));
        let Some(text) = text else { continue };
        if text.len() > 2 * 1024 * 1024 || bytes + text.len() > 16 * 1024 * 1024 {
            truncated = true;
            continue;
        }
        bytes += text.len();
        if php_path(&path) {
            php.insert(path, text);
        } else {
            xml.insert(path, text);
        }
    }
    let memory = MemorySource::new();
    for (path, text) in &php {
        memory.insert(path.clone(), text)
    }
    let db = PhpDb::new(Arc::new(CapturedSource {
        base: source.clone(),
        text: memory,
        paths: php.keys().cloned().collect(),
    }));
    db.set_model_helper_policy(model_helpers);
    let php: Vec<_> = php.into_iter().collect();
    let xml: Vec<_> = xml.into_iter().collect();
    let mut graph = doctrine_diagram::capture(&doctrine_diagram::CaptureInput {
        db: &db,
        php: &php,
        xml: &xml,
        cancellation: Some(&cancel),
        limits: Limits::default(),
    });
    let captured_paths: BTreeSet<_> = php.iter().map(|(p, _)| p.clone()).collect();
    let mut binding_issues = Vec::new();
    graph.nodes.retain(|node| {
        if php_path(&node.mapping.path)
            && db
                .class_declaration_files(&node.class)
                .first()
                .is_some_and(|p| !captured_paths.contains(p))
        {
            truncated = true;
            binding_issues.push(format!(
                "Uncaptured higher-priority declaration for Doctrine entity {}",
                node.class
            ));
            false
        } else {
            true
        }
    });
    graph.issues.extend(binding_issues);
    let ids: BTreeSet<_> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    graph
        .relations
        .retain(|r| ids.contains(&r.source) && ids.contains(&r.target));
    graph.truncated |= truncated;
    if truncated {
        graph
            .issues
            .push("Doctrine diagram is limited to the captured mapping subset".into());
    }
    graph
}
fn diagram(
    graph: &EntityGraph,
) -> (
    Vec<crate::diagram_panel::DiagramClass>,
    Vec<crate::diagram_panel::models::Relation>,
) {
    use crate::diagram_panel::{models, DiagramClass};
    let ids: BTreeSet<_> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    let classes = graph
        .nodes
        .iter()
        .map(|node| {
            let mut fields: Vec<_> = node
                .fields
                .iter()
                .map(|f| {
                    format!(
                        "{}{}: {}{}",
                        if f.id { "PK " } else { "" },
                        f.name,
                        f.column_type,
                        match f.nullable {
                            Some(true) => " ?".to_string(),
                            Some(false) => String::new(),
                            None =>
                                format!(" ({})", rustphp_i18n::tr_static("Unknown nullability")),
                        }
                    )
                })
                .collect();
            fields.extend(
                node.associations
                    .iter()
                    .map(|a| format!("{} → {}", a.name, a.target.as_deref().unwrap_or("?"))),
            );
            if let Some(table) = &node.table {
                fields.insert(0, format!("{}: {table}", rustphp_i18n::tr_static("Table")));
            }
            if let Some(strategy) = &node.inheritance_strategy {
                fields.push(format!(
                    "{}: {strategy}",
                    rustphp_i18n::tr_static("Inheritance")
                ));
            }
            DiagramClass {
                id: node.id.clone(),
                name: format!(
                    "{} {}",
                    if node.kind == EntityKind::MappedSuperclass {
                        rustphp_i18n::tr_static("Mapped superclass")
                    } else {
                        rustphp_i18n::tr_static("Entity")
                    },
                    node.class
                ),
                path: node.location.path.clone(),
                range: node.location.range,
                bases: node
                    .parent
                    .iter()
                    .map(|p| p.trim_start_matches('\\').to_ascii_lowercase())
                    .filter(|p| ids.contains(p))
                    .collect(),
                fields,
                methods: vec![],
            }
        })
        .collect();
    let relations = graph
        .relations
        .iter()
        .map(|r| models::Relation {
            source: r.source.clone(),
            target: r.target.clone(),
            label: format!(
                "{}{}",
                r.field,
                r.mapped_by
                    .as_ref()
                    .map(|name| format!(" [mappedBy {name}]"))
                    .or_else(|| r
                        .inversed_by
                        .as_ref()
                        .map(|name| format!(" [inversedBy {name}]")))
                    .unwrap_or_default()
            ),
            cardinality: format!("{} → {}", r.source_cardinality, r.target_cardinality),
            kind: match r.kind {
                AssociationKind::OneToOne => models::Kind::OneToOne,
                AssociationKind::ManyToMany => models::Kind::ManyToMany,
                _ => models::Kind::Association,
            },
        })
        .collect();
    (classes, relations)
}
impl IdeApp {
    pub(super) fn show_doctrine_entity_diagram(&mut self) {
        if let Some(job) = self.doctrine_diagram.job.take() {
            job.cancel.cancel();
        }
        let Some(project) = &self.project else { return };
        let root = project.root.clone();
        let trusted = !self.project_safe_mode();
        let index = self.php_index.generation();
        let current = self.php_index.current_for(Some(&root));
        let mut paths: Vec<_> = current
            .as_ref()
            .map(|build| {
                build
                    .index
                    .files()
                    .iter()
                    .filter(|f| !matches!(f.origin, rustphp_index::php::PhpOrigin::Stub(_)))
                    .map(|f| f.path.clone())
                    .collect()
            })
            .unwrap_or_default();
        paths.sort_by_key(|p| (p.components().any(|c| c.as_os_str() == "vendor"), p.clone()));
        let source: Arc<dyn PhpSource> = current
            .map(|index| {
                let filter = index.plan.filter.clone();
                Arc::new(IndexSource { index, filter }) as Arc<dyn PhpSource>
            })
            .unwrap_or_else(|| Arc::new(MemorySource::new()));
        let source: Arc<dyn PhpSource> = if trusted {
            source
        } else {
            Arc::new(rustphp_semantic::php::WithoutMeta(source))
        };
        let mut overlays = BTreeMap::new();
        let mut excluded = BTreeSet::new();
        let mut overlay_bytes = 0;
        let mut documents = Vec::new();
        for tab in &self.tabs {
            let Some(path) = &tab.state.path else {
                continue;
            };
            if php_path(path)
                || path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with(".orm.xml"))
            {
                documents.push((path.clone(), tab.state.doc.version()));
                let bytes = usize::from(tab.state.doc.len());
                if bytes <= 2 * 1024 * 1024 && overlay_bytes + bytes <= 16 * 1024 * 1024 {
                    overlay_bytes += bytes;
                    overlays.insert(path.clone(), tab.state.doc.text().to_string());
                } else {
                    excluded.insert(path.clone());
                }
            }
        }
        documents.sort_by(|a, b| a.0.cmp(&b.0));
        self.diagram_panel.project_context(&root);
        let owner = self.diagram_panel.begin_source_capture();
        let model_helpers = self.php_model_helper_policy();
        let stamp = Stamp {
            root: root.clone(),
            owner,
            index,
            trusted,
            model_helpers: model_helpers.clone(),
            fs_revision: self.fs_revision.load(std::sync::atomic::Ordering::Acquire),
            documents,
        };
        let cancel = rustphp_core::CancellationToken::new();
        let token = cancel.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let graph = capture(
                source,
                &root,
                paths,
                overlays,
                excluded,
                model_helpers,
                token,
            );
            let _ = tx.send(graph);
        });
        self.doctrine_diagram.job = Some(Job {
            stamp,
            cancel,
            result: rx,
        });
    }
    pub(super) fn poll_doctrine_entity_diagram(&mut self) {
        if self.doctrine_diagram.job.is_none() {
            return;
        }
        let current_model_helpers = self.php_model_helper_policy();
        let Some(job) = &self.doctrine_diagram.job else {
            return;
        };
        let current = self.project.as_ref().map(|p| p.root.as_path());
        let mut documents: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let path = tab.state.path.as_ref()?;
                (php_path(path)
                    || path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().ends_with(".orm.xml")))
                .then(|| (path.clone(), tab.state.doc.version()))
            })
            .collect();
        documents.sort_by(|a, b| a.0.cmp(&b.0));
        let changed = !self.diagram_panel.source_capture_current(job.stamp.owner)
            || documents != job.stamp.documents
            || current != Some(job.stamp.root.as_path())
            || self.php_index.generation() != job.stamp.index
            || !self.project_safe_mode() != job.stamp.trusted
            || current_model_helpers != job.stamp.model_helpers
            || self.fs_revision.load(std::sync::atomic::Ordering::Acquire) != job.stamp.fs_revision;
        if changed {
            self.doctrine_diagram.job.take();
            return;
        }
        let graph = match job.result.try_recv() {
            Ok(graph) => graph,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.doctrine_diagram.job.take();
                return;
            }
        };
        let job = self.doctrine_diagram.job.take().unwrap();
        if graph.cancelled || job.cancel.is_cancelled() {
            return;
        }
        let (classes, relations) = diagram(&graph);
        self.diagram_panel.project_context(&job.stamp.root);
        self.diagram_panel.set_entity_capture(
            rustphp_i18n::tr_static("Doctrine Entity Diagram").into(),
            classes,
            relations,
            graph.issues,
            graph.sources,
        );
        self.bottom = Some(BottomTool::Diagram);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captured_mapping_overlays_replace_disk_and_reuse_existing_relation_renderer() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("entities.php");
        let original="<?php #[\\Doctrine\\ORM\\Mapping\\Entity]class User {#[\\Doctrine\\ORM\\Mapping\\Column(type:'string')]public $old;}";
        let changed = original.replace("$old", "$fresh");
        std::fs::write(&file, original).unwrap();
        let source = Arc::new(MemorySource::new());
        source.insert(file.clone(), original);
        let overlay = BTreeMap::from([(file.clone(), changed.clone())]);
        let graph = capture(
            source,
            root.path(),
            vec![file.clone()],
            overlay,
            BTreeSet::new(),
            None,
            rustphp_core::CancellationToken::new(),
        );
        let (classes, _) = diagram(&graph);
        assert_eq!(classes.len(), 1);
        assert!(classes[0].fields.iter().any(|s| s.contains("fresh")));
        assert!(!classes[0].fields.iter().any(|s| s.contains("old:")));
        assert_eq!(graph.sources[&file], changed);
        assert_eq!(std::fs::read_to_string(file).unwrap(), original);
    }
    #[test]
    fn stale_owner_cannot_replace_a_new_generic_or_er_diagram() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.php_language_server.automatic = false;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        let root = app.project.as_ref().unwrap().root.clone();
        app.diagram_panel.project_context(&root);
        let owner = app.diagram_panel.begin_source_capture();
        let cancel = rustphp_core::CancellationToken::new();
        let (tx, rx) = mpsc::channel();
        let model_helpers = app.php_model_helper_policy();
        tx.send(EntityGraph::default()).unwrap();
        app.doctrine_diagram.job = Some(Job {
            stamp: Stamp {
                root,
                index: app.php_index.generation(),
                trusted: !app.project_safe_mode(),
                model_helpers,
                fs_revision: app.fs_revision.load(std::sync::atomic::Ordering::Acquire),
                owner,
                documents: vec![],
            },
            cancel: cancel.clone(),
            result: rx,
        });
        app.diagram_panel.set("Newer diagram".into(), vec![]);
        assert!(!app.diagram_panel.source_capture_current(owner));
        app.poll_doctrine_entity_diagram();
        assert_eq!(app.diagram_panel.title, "Newer diagram");
        assert!(app.doctrine_diagram.job.is_none());
        assert!(cancel.is_cancelled());
    }
    #[test]
    fn xml_mapping_sources_are_captured_even_before_php_index_publication() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config/doctrine")).unwrap();
        let path = root.path().join("config/doctrine/Only.orm.xml");
        std::fs::write(
            &path,
            "<doctrine-mapping><entity name='App\\Only'/></doctrine-mapping>",
        )
        .unwrap();
        let graph = capture(
            Arc::new(MemorySource::new()),
            root.path(),
            vec![],
            BTreeMap::new(),
            BTreeSet::new(),
            None,
            rustphp_core::CancellationToken::new(),
        );
        assert_eq!(graph.nodes.len(), 1);
        assert_eq!(graph.nodes[0].location.path, path);
        assert!(graph.sources.contains_key(&path));
    }
    #[test]
    fn excluded_large_unsaved_overlay_never_falls_back_to_stale_disk_mapping() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("old.php");
        std::fs::write(
            &path,
            "<?php #[\\Doctrine\\ORM\\Mapping\\Entity]class Stale{}",
        )
        .unwrap();
        let graph = capture(
            Arc::new(MemorySource::new()),
            root.path(),
            vec![path.clone()],
            BTreeMap::new(),
            BTreeSet::from([path]),
            None,
            rustphp_core::CancellationToken::new(),
        );
        assert!(graph.nodes.is_empty());
        assert!(graph.truncated);
    }
}
