//! Bounded, cancellable Eloquent mapping capture. Private native PHP database,
//! editor overlays and immutable index handle; no project/runtime execution.
use super::*;
use rustphp_semantic::php::{
    db::{IndexSource, MemorySource, PhpSource},
    eloquent_diagram::{self, EntityGraph, Kind, Limits},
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
    schema_revision: Option<u64>,
    cancel: rustphp_core::CancellationToken,
    result: mpsc::Receiver<EntityGraph>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
#[derive(Default)]
pub(super) struct EloquentDiagramUi {
    job: Option<Job>,
}
fn mapping_paths(root: &Path, cancel: &rustphp_core::CancellationToken) -> (Vec<PathBuf>, bool) {
    let mut stack = vec![(root.join("app"), 0), (root.join("database/migrations"), 0)];
    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    let mut truncated = false;
    while let Some((dir, depth)) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        if depth > 24 || seen.len() >= 2048 || files.len() >= 512 {
            truncated = true;
            break;
        }
        let canonical = dir.canonicalize_plain().unwrap_or_else(|_| dir.clone());
        if !canonical.starts_with(root.canonicalize_plain().unwrap_or_else(|_| root.into()))
            || !seen.insert(canonical)
        {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.take(4097).filter_map(Result::ok).collect();
        if entries.len() > 4096 {
            truncated = true;
            entries.truncate(4096)
        }
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push((path, depth + 1))
            } else if kind.is_file() && php_path(&path) {
                files.push(path)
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
#[derive(Default)]
struct CaptureContext {
    cached: Option<Arc<rustphp_semantic::php::laravel::eloquent::CachedSchema>>,
    model_helpers: Option<ModelHelperPolicy>,
}
fn is_vendor(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "vendor")
}
/// Capture order: project files, then the files declaring the supertypes of
/// project classes (so `User extends Illuminate\Foundation\Auth\User` is
/// known to be a model within the capture bounds), then the other vendor files.
fn capture_order(
    index: &rustphp_index::php::PhpIndex,
    filter: &rustphp_index::php::PhpIndexFilter,
) -> Vec<PathBuf> {
    let files: Vec<_> = index
        .files()
        .iter()
        .filter(|f| !matches!(f.origin, rustphp_index::php::PhpOrigin::Stub(_)))
        .collect();
    let mut project: Vec<PathBuf> = files
        .iter()
        .filter(|f| !is_vendor(&f.path))
        .map(|f| f.path.clone())
        .collect();
    project.sort();
    let mut ordered = project.clone();
    let mut seen: BTreeSet<PathBuf> = project.iter().cloned().collect();
    let mut queue: Vec<(String, usize)> = files
        .iter()
        .filter(|f| !is_vendor(&f.path))
        .flat_map(|f| f.symbols.iter())
        .filter(|s| s.kind.is_class_like())
        .flat_map(|s| s.extends.iter().map(|p| (p.clone(), 0)))
        .collect();
    let mut visited = BTreeSet::new();
    while let Some((fqn, depth)) = queue.pop() {
        if depth > 16 || visited.len() > 1024 || !visited.insert(fqn.to_ascii_lowercase()) {
            continue;
        }
        let Some(hit) = index.class(&fqn, filter) else {
            continue;
        };
        if !matches!(hit.file.origin, rustphp_index::php::PhpOrigin::Stub(_))
            && seen.insert(hit.file.path.clone())
        {
            ordered.push(hit.file.path.clone());
        }
        queue.extend(hit.symbol.extends.iter().map(|p| (p.clone(), depth + 1)));
    }
    let mut rest: Vec<PathBuf> = files
        .iter()
        .map(|f| f.path.clone())
        .filter(|p| !seen.contains(p))
        .collect();
    rest.sort();
    ordered.extend(rest);
    ordered
}
fn capture(
    source: Arc<dyn PhpSource>,
    root: &Path,
    paths: Vec<PathBuf>,
    overlays: BTreeMap<PathBuf, String>,
    excluded: BTreeSet<PathBuf>,
    context: CaptureContext,
    cancel: rustphp_core::CancellationToken,
) -> EntityGraph {
    let (discovered, mut truncated) = mapping_paths(root, &cancel);
    truncated |= !excluded.is_empty();
    let mut ordered: Vec<_> = overlays.keys().cloned().collect();
    ordered.extend(discovered);
    ordered.extend(paths);
    if let Some(policy) = &context.model_helpers {
        ordered.extend(policy.files.iter().cloned());
    }
    let mut text = BTreeMap::new();
    let mut bytes = 0;
    let mut seen = BTreeSet::new();
    for path in ordered {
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
        if seen.len() > 512 {
            truncated = true;
            break;
        }
        let Some(value) = overlays
            .get(&path)
            .cloned()
            .or_else(|| bounded_read(source.as_ref(), &path))
        else {
            truncated = true;
            continue;
        };
        if value.len() > 2 * 1024 * 1024 || bytes + value.len() > 16 * 1024 * 1024 {
            truncated = true;
            continue;
        }
        bytes += value.len();
        text.insert(path, value);
    }
    let memory = MemorySource::new();
    for (path, value) in &text {
        memory.insert(path, value)
    }
    let db = PhpDb::new(Arc::new(CapturedSource {
        base: source.clone(),
        text: memory,
        paths: text.keys().cloned().collect(),
    }));
    db.set_model_helper_policy(context.model_helpers);
    let (migrations, php): (Vec<_>, Vec<_>) = text
        .into_iter()
        .partition(|(path, _)| path.starts_with(root.join("database/migrations")));
    let mut graph = eloquent_diagram::capture(&eloquent_diagram::CaptureInput {
        db: &db,
        php: &php,
        migrations: &migrations,
        cached: context.cached.as_deref(),
        cancellation: Some(&cancel),
        limits: Limits::default(),
    });
    let captured: BTreeSet<_> = graph.sources.keys().cloned().collect();
    graph.nodes.retain(|node| {
        let keep = db
            .class_declaration_files(&node.class)
            .first()
            .is_none_or(|p| captured.contains(p));
        truncated |= !keep;
        keep
    });
    let ids: BTreeSet<_> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    graph
        .relations
        .retain(|r| ids.contains(&r.source) && ids.contains(&r.target));
    graph.truncated |= truncated;
    if truncated {
        graph
            .issues
            .push("Eloquent diagram is limited to the captured source subset".into())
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
            let mut fields = Vec::new();
            if let Some(table) = &node.table {
                fields.push(format!("{}: {table}", rustphp_i18n::tr_static("Table")))
            }
            if let Some(connection) = &node.connection {
                fields.push(format!(
                    "{}: {connection}",
                    rustphp_i18n::tr_static("Connection")
                ))
            }
            fields.extend(node.columns.iter().map(|column| {
                format!(
                    "{}{}: {}{}",
                    if node.primary_key.as_ref() == Some(&column.name) {
                        "PK "
                    } else {
                        ""
                    },
                    column.name,
                    column.ty,
                    if column.nullable { " ?" } else { "" }
                )
            }));
            DiagramClass {
                id: node.id.clone(),
                name: format!("{} {}", rustphp_i18n::tr_static("Model"), node.class),
                path: node.location.path.clone(),
                range: node.location.range,
                bases: node
                    .parent
                    .iter()
                    .map(|p| p.trim_start_matches('\\').to_ascii_lowercase())
                    .filter(|p| ids.contains(p))
                    .collect(),
                fields,
                methods: graph
                    .relations
                    .iter()
                    .filter(|r| r.source == node.id)
                    .map(|r| format!("{}()", r.name))
                    .collect(),
            }
        })
        .collect();
    let relations = graph
        .relations
        .iter()
        .map(|r| {
            let (from, to) = r.kind.cardinality();
            let mut detail = r
                .keys
                .iter()
                .map(|(a, b)| format!("{a} → {b}"))
                .collect::<Vec<_>>();
            if let Some(pivot) = &r.pivot {
                detail.push(format!(
                    "{}: {pivot}",
                    rustphp_i18n::tr_static("Pivot table")
                ))
            }
            if let Some(through) = &r.through {
                detail.push(format!(
                    "{}: {through}",
                    rustphp_i18n::tr_static("Through model")
                ))
            }
            if let Some(kind) = &r.morph_type {
                detail.push(format!("{}: {kind}", rustphp_i18n::tr_static("Morph type")))
            }
            models::Relation {
                source: r.source.clone(),
                target: r.target.clone(),
                label: if detail.is_empty() {
                    r.name.clone()
                } else {
                    format!("{} [{}]", r.name, detail.join(", "))
                },
                cardinality: format!("{from} → {to}"),
                kind: match r.kind {
                    Kind::BelongsTo => models::Kind::ForeignKey,
                    Kind::HasOne | Kind::HasOneThrough | Kind::MorphOne => models::Kind::OneToOne,
                    Kind::BelongsToMany | Kind::MorphToMany | Kind::MorphedByMany => {
                        models::Kind::ManyToMany
                    }
                    _ => models::Kind::Association,
                },
            }
        })
        .collect();
    (classes, relations)
}
impl IdeApp {
    pub(super) fn show_eloquent_entity_diagram(&mut self) {
        if let Some(job) = self.eloquent_diagram.job.take() {
            job.cancel.cancel();
        }
        let Some(project) = &self.project else { return };
        let root = project.root.clone();
        let trusted = !self.project_safe_mode();
        let index = self.php_index.generation();
        let current = self.php_index.current_for(Some(&root));
        let paths = current
            .as_ref()
            .map(|build| capture_order(&build.index, &build.plan.filter))
            .unwrap_or_default();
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
            if php_path(path) {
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
        self.sync_eloquent_cached_schema();
        let cached = self
            .orm_ui
            .eloquent
            .as_ref()
            .and_then(|p| p.cached_schema_snapshot());
        let schema_revision = cached.as_ref().map(|c| c.revision);
        let token = cancel.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let context = CaptureContext {
                cached,
                model_helpers,
            };
            let graph = capture(source, &root, paths, overlays, excluded, context, token);
            let _ = tx.send(graph);
        });
        self.eloquent_diagram.job = Some(Job {
            stamp,
            schema_revision,
            cancel,
            result: rx,
        });
    }
    pub(super) fn poll_eloquent_entity_diagram(&mut self) {
        if self.eloquent_diagram.job.is_none() {
            return;
        }
        self.sync_eloquent_cached_schema();
        let current_model_helpers = self.php_model_helper_policy();
        let Some(job) = &self.eloquent_diagram.job else {
            return;
        };
        let current = self.project.as_ref().map(|p| p.root.as_path());
        let mut documents: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let path = tab.state.path.as_ref()?;
                php_path(path).then(|| (path.clone(), tab.state.doc.version()))
            })
            .collect();
        documents.sort_by(|a, b| a.0.cmp(&b.0));
        let changed = self
            .orm_ui
            .eloquent
            .as_ref()
            .and_then(|p| p.cached_schema_snapshot())
            .as_ref()
            .map(|c| c.revision)
            != job.schema_revision
            || !self.diagram_panel.source_capture_current(job.stamp.owner)
            || documents != job.stamp.documents
            || current != Some(job.stamp.root.as_path())
            || self.php_index.generation() != job.stamp.index
            || !self.project_safe_mode() != job.stamp.trusted
            || current_model_helpers != job.stamp.model_helpers
            || self.fs_revision.load(std::sync::atomic::Ordering::Acquire) != job.stamp.fs_revision;
        if changed {
            self.eloquent_diagram.job.take();
            return;
        }
        let graph = match job.result.try_recv() {
            Ok(graph) => graph,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.eloquent_diagram.job.take();
                return;
            }
        };
        let job = self.eloquent_diagram.job.take().unwrap();
        if graph.cancelled || job.cancel.is_cancelled() {
            return;
        }
        let (classes, relations) = diagram(&graph);
        self.diagram_panel.project_context(&job.stamp.root);
        self.diagram_panel.set_entity_capture(
            rustphp_i18n::tr_static("Eloquent Entity Diagram").into(),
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
    fn overlays_and_migrations_produce_existing_entity_renderer_without_touching_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("app/Models")).unwrap();
        std::fs::create_dir_all(dir.path().join("database/migrations")).unwrap();
        let path = dir.path().join("app/Models/User.php");
        let original = "<?php class User extends \\Illuminate\\Database\\Eloquent\\Model{}";
        std::fs::write(&path, original).unwrap();
        std::fs::write(
            dir.path().join("database/migrations/001.php"),
            "<?php Schema::create('people',function($t){$t->id();$t->string('name');});",
        )
        .unwrap();
        let overlay="<?php class User extends \\Illuminate\\Database\\Eloquent\\Model{protected $table='people';}";
        let graph = capture(
            Arc::new(MemorySource::new()),
            dir.path(),
            vec![],
            BTreeMap::from([(path.clone(), overlay.into())]),
            BTreeSet::new(),
            CaptureContext::default(),
            rustphp_core::CancellationToken::new(),
        );
        let (classes, _) = diagram(&graph);
        assert_eq!(classes.len(), 1);
        assert!(classes[0].fields.iter().any(|f| f.contains("people")));
        assert!(classes[0].fields.iter().any(|f| f.contains("name:")));
        assert_eq!(graph.sources[&path], overlay);
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }
    #[test]
    fn capture_order_puts_project_supertype_files_before_other_vendor_files() {
        let mut index = rustphp_index::php::PhpIndex::default();
        let vendor = |name: &str| rustphp_index::php::PhpOrigin::Vendor(name.into());
        index.insert(
            "/p/vendor/a/Aaa.php".into(),
            vendor("a/a"),
            rustphp_index::php::scan("<?php namespace A; class Aaa {}"),
        );
        index.insert(
            "/p/vendor/z/Model.php".into(),
            vendor("z/z"),
            rustphp_index::php::scan("<?php namespace Z; class Model {}"),
        );
        index.insert(
            "/p/vendor/z/AuthUser.php".into(),
            vendor("z/z"),
            rustphp_index::php::scan("<?php namespace Z; class AuthUser extends Model {}"),
        );
        index.insert(
            "/p/app/User.php".into(),
            rustphp_index::php::PhpOrigin::Project,
            rustphp_index::php::scan("<?php namespace App; class User extends \\Z\\AuthUser {}"),
        );
        let order = capture_order(&index, &Default::default());
        assert_eq!(
            order,
            [
                PathBuf::from("/p/app/User.php"),
                PathBuf::from("/p/vendor/z/AuthUser.php"),
                PathBuf::from("/p/vendor/z/Model.php"),
                PathBuf::from("/p/vendor/a/Aaa.php"),
            ]
        );
    }
    #[test]
    fn newer_diagram_owner_retires_pending_eloquent_capture_even_when_hidden() {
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
        app.eloquent_diagram.job = Some(Job {
            stamp: Stamp {
                root,
                index: app.php_index.generation(),
                trusted: !app.project_safe_mode(),
                model_helpers,
                fs_revision: app.fs_revision.load(std::sync::atomic::Ordering::Acquire),
                owner,
                documents: vec![],
            },
            schema_revision: None,
            cancel: cancel.clone(),
            result: rx,
        });
        app.diagram_panel.set("Newer diagram".into(), vec![]);
        app.poll_eloquent_entity_diagram();
        assert!(cancel.is_cancelled());
        assert!(app.eloquent_diagram.job.is_none());
        assert_eq!(app.diagram_panel.title, "Newer diagram");
    }

    /// Real Laravel application (with `_ide_helper_models.php`): the captured
    /// diagram contains its models and their literal relations.
    /// `RUSTPHP_ELOQUENT_PROJECT=<laravel app with App\Models\Post> cargo test -p rustphp-ui real_laravel_eloquent -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a real Laravel project (RUSTPHP_ELOQUENT_PROJECT)"]
    fn real_laravel_eloquent_entity_diagram() {
        let root = PathBuf::from(std::env::var_os("RUSTPHP_ELOQUENT_PROJECT").unwrap());
        let cache = tempfile::tempdir().unwrap();
        let build = Arc::new(crate::php_index::build(&root, &[], cache.path(), None));
        let paths = capture_order(&build.index, &build.plan.filter);
        let filter = build.plan.filter.clone();
        let source: Arc<dyn PhpSource> = Arc::new(IndexSource {
            index: build,
            filter,
        });
        let context = CaptureContext {
            cached: None,
            model_helpers: ModelHelperPolicy::from_project(&root, true),
        };
        let graph = capture(
            source,
            &root,
            paths,
            BTreeMap::new(),
            BTreeSet::new(),
            context,
            rustphp_core::CancellationToken::new(),
        );
        let nodes: Vec<_> = graph.nodes.iter().map(|n| n.class.clone()).collect();
        eprintln!("nodes {nodes:?}\nissues {:?}", graph.issues);
        assert!(nodes.iter().any(|n| n == "App\\Models\\User"), "{nodes:?}");
        assert!(nodes.iter().any(|n| n == "App\\Models\\Post"), "{nodes:?}");
        assert!(!graph.relations.is_empty(), "{:?}", graph.issues);
    }
}
