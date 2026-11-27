//! Deferred, captured native PHP framework Related Symbol navigation. Both
//! chooser publication and selection retain owner/source evidence; no FS scan
//! runs on the action/paint thread and no shared semantic DB is mutated.
use super::*;
use rustphp_core::{CancellationToken, ProgressReporter, TaskError, TaskHandle, TaskManager};
use rustphp_project::php::{blade::BladeSettings, twig::TwigSettings};
use rustphp_semantic::php::{
    db::{IndexSource, MemorySource, PhpSource},
    related, twig, PhpDb,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    root: PathBuf,
    session: u64,
    document: rustphp_text::DocumentId,
    version: u64,
    path: PathBuf,
    offset: TextSize,
    index: u64,
    files: u64,
    fs: u64,
    model_helpers: Option<rustphp_semantic::php::laravel::model_helpers::ModelHelperPolicy>,
    documents: Vec<(rustphp_text::DocumentId, u64, Option<PathBuf>)>,
}
#[derive(Clone)]
struct Request {
    stamp: Stamp,
    index: Arc<crate::php_index::PhpIndexBuild>,
    overlays: Arc<BTreeMap<PathBuf, Arc<str>>>,
}
impl Request {
    fn same(&self, other: &Self) -> bool {
        self.stamp == other.stamp && Arc::ptr_eq(&self.index, &other.index)
    }
}
struct Output {
    hits: Vec<related::Hit>,
    sources: BTreeMap<PathBuf, Option<Arc<str>>>,
    partial: bool,
}
impl Output {
    fn same_evidence(&self, other: &Self) -> bool {
        self.hits == other.hits && self.sources == other.sources && self.partial == other.partial
    }
}
#[derive(Clone)]
enum Purpose {
    Show,
    Select { row: usize, baseline: Arc<Output> },
}
struct Job {
    request: Request,
    purpose: Purpose,
    handle: TaskHandle<Output>,
}
#[derive(Default)]
pub(super) struct State {
    job: Option<Job>,
    queued: Option<(Request, Purpose)>,
    choices: Option<(Request, Arc<Output>)>,
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.handle.cancel()
        }
    }
}
impl State {
    fn start(&mut self) {
        if self.job.is_some() {
            return;
        }
        let Some((request, purpose)) = self.queued.take() else {
            return;
        };
        let worker = request.clone();
        let handle = TaskManager::global()
            .task("PHP related symbols")
            .hidden()
            .spawn(move |progress| capture(&worker, progress));
        self.job = Some(Job {
            request,
            purpose,
            handle,
        });
    }
    fn schedule(&mut self, request: Request, purpose: Purpose) {
        if let Some(job) = &self.job {
            job.handle.cancel()
        }
        self.queued = Some((request, purpose));
        self.start()
    }
}
struct Captured {
    base: Arc<dyn PhpSource>,
    overlays: Arc<BTreeMap<PathBuf, Arc<str>>>,
    memory: MemorySource,
    reads: Mutex<BTreeMap<PathBuf, Option<Arc<str>>>>,
    cancel: CancellationToken,
    deadline: Instant,
    failed: AtomicBool,
}
impl Captured {
    fn checked(&self, path: &Path) -> Option<Arc<str>> {
        let mut reads = self.reads.lock().unwrap();
        if let Some(text) = reads.get(path) {
            return text.clone();
        }
        if self.cancel.is_cancelled() || Instant::now() > self.deadline || reads.len() >= 4096 {
            self.failed.store(true, Ordering::Relaxed);
            return None;
        }
        let text = if let Some(text) = self.overlays.get(path) {
            Some(text.clone())
        } else {
            match std::fs::File::open(path) {
                Ok(file) => {
                    let mut text = String::new();
                    if file
                        .take(2 * 1024 * 1024 + 1)
                        .read_to_string(&mut text)
                        .is_err()
                        || text.len() > 2 * 1024 * 1024
                    {
                        self.failed.store(true, Ordering::Relaxed);
                        return None;
                    }
                    Some(Arc::<str>::from(text))
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => {
                    self.failed.store(true, Ordering::Relaxed);
                    return None;
                }
            }
        };
        if reads.values().flatten().map(|s| s.len()).sum::<usize>()
            + text.as_ref().map_or(0, |t| t.len())
            > 32 * 1024 * 1024
        {
            self.failed.store(true, Ordering::Relaxed);
            return None;
        }
        if path.extension().is_some_and(|e| e == "php")
            && !path.to_string_lossy().ends_with(".blade.php")
        {
            if let Some(text) = &text {
                self.memory.insert(path.to_path_buf(), text);
            }
        }
        reads.insert(path.into(), text.clone());
        text
    }
    fn declarations(&self, name: &str, kind: u8) -> Vec<PathBuf> {
        let mut paths = match kind {
            0 => self.memory.class_files(name),
            1 => self.memory.function_files(name),
            _ => self.memory.constant_files(name),
        };
        let disk = match kind {
            0 => self.base.class_files(name),
            1 => self.base.function_files(name),
            _ => self.base.constant_files(name),
        };
        paths.extend(disk.into_iter().filter(|p| !self.overlays.contains_key(p)));
        let mut seen = BTreeSet::new();
        paths.retain(|p| seen.insert(p.clone()));
        paths
    }
}
impl PhpSource for Captured {
    fn class_files(&self, n: &str) -> Vec<PathBuf> {
        self.declarations(n, 0)
    }
    fn function_files(&self, n: &str) -> Vec<PathBuf> {
        self.declarations(n, 1)
    }
    fn constant_files(&self, n: &str) -> Vec<PathBuf> {
        self.declarations(n, 2)
    }
    fn read(&self, p: &Path) -> Option<Arc<str>> {
        let text = self.checked(p);
        if text.is_none() {
            self.failed.store(true, Ordering::Relaxed)
        }
        text
    }
}
fn walk(
    root: &Path,
    suffixes: &[&str],
    cancel: &CancellationToken,
) -> Result<Vec<PathBuf>, TaskError> {
    let canonical = root.canonicalize_plain().unwrap_or_else(|_| root.into());
    let mut queue = vec![(root.to_path_buf(), 0)];
    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    while let Some((dir, depth)) = queue.pop() {
        if cancel.is_cancelled() {
            return Err(TaskError::Cancelled);
        }
        if depth > 24 || seen.len() >= 2048 || files.len() >= 2048 {
            return Err("Related Symbol file discovery limit exceeded".into());
        }
        let current = dir.canonicalize_plain().unwrap_or_else(|_| dir.clone());
        if !current.starts_with(&canonical) || !seen.insert(current) {
            continue;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string().into()),
        };
        let mut entries: Vec<_> = entries.take(4097).collect();
        if entries.len() > 4096 {
            return Err("Related Symbol directory limit exceeded".into());
        }
        entries.sort_by_key(|e| e.as_ref().ok().map(|e| e.path()));
        for e in entries {
            let e = e.map_err(|e| e.to_string())?;
            let path = e.path();
            let kind = e.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() {
                return Err("Related Symbol capture cannot follow an unproven symlink".into());
            }
            if kind.is_dir() {
                if !matches!(
                    e.file_name().to_str(),
                    Some(".git" | "node_modules" | "var" | "generated" | ".rustphp")
                ) {
                    queue.push((path, depth + 1));
                }
            } else if suffixes
                .iter()
                .any(|suffix| path.to_string_lossy().ends_with(suffix))
            {
                files.push(path)
            }
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}
fn json_setting<T: serde::de::DeserializeOwned + Default>(
    source: &Captured,
    path: &Path,
) -> Result<T, TaskError> {
    match source.checked(path) {
        Some(text) => serde_json::from_str(&text).map_err(|e| e.to_string().into()),
        None if source.reads.lock().unwrap().contains_key(path) => Ok(T::default()),
        None => Err("Cannot capture Related Symbol metadata".into()),
    }
}
fn capture(request: &Request, progress: &ProgressReporter) -> Result<Output, TaskError> {
    progress.check()?;
    let root = &request.stamp.root;
    let memory = MemorySource::new();
    for (path, text) in request.overlays.iter().filter(|(p, _)| {
        p.extension().is_some_and(|e| e == "php") && !p.to_string_lossy().ends_with(".blade.php")
    }) {
        memory.insert(path.clone(), text)
    }
    let source = Arc::new(Captured {
        base: Arc::new(IndexSource {
            index: request.index.clone(),
            filter: request.index.plan.filter.clone(),
        }),
        overlays: request.overlays.clone(),
        memory,
        reads: Mutex::new(BTreeMap::new()),
        cancel: progress.token().clone(),
        deadline: Instant::now() + Duration::from_secs(15),
        failed: AtomicBool::new(false),
    });
    let db = PhpDb::new(source.clone());
    db.set_model_helper_policy(request.stamp.model_helpers.clone());
    if let Some(policy) = &request.stamp.model_helpers {
        for path in &policy.files {
            source.checked(path);
        }
    }
    let composer: serde_json::Value = json_setting(&source, &root.join("composer.json"))?;
    let required = |name: &str| {
        ["require", "require-dev"]
            .iter()
            .any(|section| composer[section].get(name).is_some())
    };
    let laravel_settings: rustphp_semantic::php::laravel::LaravelSettings =
        json_setting(&source, &root.join(".rustphp/laravel.json"))?;
    let symfony_settings: rustphp_run::php::symfony::SymfonySettings =
        json_setting(&source, &root.join(".rustphp/symfony.json"))?;
    let laravel = laravel_settings
        .enabled
        .unwrap_or(required("laravel/framework") || root.join("vendor/laravel/framework").is_dir());
    let symfony = symfony_settings.enabled.unwrap_or(
        required("symfony/framework-bundle")
            || required("twig/twig")
            || required("doctrine/orm")
            || root.join("bin/console").is_file(),
    );
    let mut php_files: Vec<_> = request
        .index
        .index
        .files()
        .iter()
        .filter(|f| {
            matches!(f.origin, rustphp_index::php::PhpOrigin::Project)
                && !f.path.to_string_lossy().ends_with(".blade.php")
        })
        .map(|f| f.path.clone())
        .collect();
    for path in request.overlays.keys().filter(|p| {
        p.starts_with(root)
            && p.extension().is_some_and(|e| e == "php")
            && !p.to_string_lossy().ends_with(".blade.php")
    }) {
        if !php_files.contains(path) {
            php_files.push(path.clone())
        }
    }
    for dir in [root.join("database/migrations"), root.join("migrations")] {
        for path in walk(&dir, &[".php"], progress.token())? {
            if !php_files.contains(&path) {
                php_files.push(path)
            }
        }
    }
    php_files.sort();
    php_files.dedup();
    if php_files.len() > 2048 {
        return Err("Related Symbol PHP file limit exceeded".into());
    }
    for path in &php_files {
        progress.check()?;
        if source.checked(path).is_none() {
            return Err(format!("Cannot capture related PHP source {}", path.display()).into());
        }
    }
    let mut configs = BTreeMap::new();
    let mut doctrine_xml = BTreeMap::new();
    for path in walk(
        &root.join("config"),
        &[".yaml", ".yml", ".xml"],
        progress.token(),
    )? {
        if let Some(text) = source.checked(&path) {
            if path.extension().is_some_and(|e| e == "xml") {
                doctrine_xml.insert(path, text.to_string());
            } else {
                configs.insert(path, text.to_string());
            }
        } else {
            return Err("Cannot capture Twig loader configuration".into());
        }
    }
    for path in [root.join(".env"), root.join(".env.local")] {
        if let Some(text) = source.checked(&path) {
            configs.insert(path, text.to_string());
        }
    }
    for (path, text) in request.overlays.iter().filter(|(p, _)| {
        p.starts_with(root)
            && (p.extension().is_some_and(|e| e == "yaml" || e == "yml")
                || p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(".env")))
    }) {
        configs.insert(path.clone(), text.to_string());
        source.checked(path);
    }
    let configs: Vec<_> = configs
        .into_iter()
        .map(|(path, text)| twig::loader::ConfigInput { path, text })
        .collect();
    let twig_settings: TwigSettings = json_setting(&source, &TwigSettings::path(root))?;
    twig_settings.validate().map_err(TaskError::Failed)?;
    let loader = twig::loader::discover(&twig::loader::LoaderProject {
        root,
        db: &db,
        php_files: &php_files,
        configs: &configs,
        environment: twig_settings.environment.as_deref(),
        cancellation: Some(progress.token()),
    });
    let mut template_paths = Vec::new();
    if laravel {
        template_paths.extend(walk(
            &root.join("resources/views"),
            &[".blade.php", ".php"],
            progress.token(),
        )?)
    }
    if symfony {
        for dir in loader.all_roots() {
            template_paths.extend(walk(&dir, &[".twig"], progress.token())?)
        }
    }
    for path in request.overlays.keys().filter(|p| {
        p.to_string_lossy().ends_with(".blade.php") || p.extension().is_some_and(|e| e == "twig")
    }) {
        template_paths.push(path.clone())
    }
    if !template_paths.contains(&request.stamp.path)
        && request.stamp.path.to_string_lossy().ends_with(".php")
        && !php_files.contains(&request.stamp.path)
    {
        template_paths.push(request.stamp.path.clone());
    }
    template_paths.sort();
    template_paths.dedup();
    if template_paths.len() > 1024 {
        return Err("Related Symbol template limit exceeded".into());
    }
    let mut templates = Vec::new();
    for path in template_paths {
        if let Some(text) = source.checked(&path) {
            templates.push((path, text.to_string()))
        } else {
            return Err("Cannot capture a related template".into());
        }
    }
    for (path, text) in request.overlays.iter().filter(|(path, _)| {
        path.starts_with(root.join("config")) && path.extension().is_some_and(|e| e == "xml")
    }) {
        doctrine_xml.insert(path.clone(), text.to_string());
        source.checked(path);
    }
    let doctrine_xml: Vec<_> = doctrine_xml.into_iter().collect();
    let blade: BladeSettings = json_setting(&source, &BladeSettings::path(root))?;
    if blade.version != 1 {
        return Err("Unsupported Blade settings version".into());
    }
    rustphp_syntax::blade::validate_directives(&blade.custom_directives)
        .map_err(TaskError::Failed)?;
    let project = related::Project {
        root,
        db: &db,
        php_files: &php_files,
        templates: &templates,
        doctrine_xml: &doctrine_xml,
        twig_loader: Some(&loader),
        laravel,
        symfony,
        blade_directives: &blade.custom_directives,
        cancellation: Some(progress.token()),
    };
    let graph = related::collect(&project);
    progress.check()?;
    let hits = graph.related(&project, &request.stamp.path, request.stamp.offset);
    let reads = source.reads.lock().unwrap().clone();
    for (path, expected) in &reads {
        progress.check()?;
        let now = if let Some(text) = request.overlays.get(path) {
            Some(text.clone())
        } else {
            match std::fs::File::open(path) {
                Ok(file) => {
                    let mut text = String::new();
                    file.take(2 * 1024 * 1024 + 1)
                        .read_to_string(&mut text)
                        .map_err(|e| e.to_string())?;
                    Some(Arc::from(text))
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.to_string().into()),
            }
        };
        if &now != expected {
            return Err("Related Symbol source changed during capture".into());
        }
    }
    if Instant::now() > source.deadline {
        return Err("Related Symbol capture time limit exceeded".into());
    }
    Ok(Output {
        hits,
        sources: reads,
        partial: graph.partial || source.failed.load(Ordering::Relaxed),
    })
}
impl IdeApp {
    fn related_stamp(&mut self) -> Option<Stamp> {
        let model_helpers = self.php_model_helper_policy();
        let i = self.active?;
        let tab = self.tabs.get(i)?;
        if !matches!(
            tab.state.language,
            Language::Php | Language::Blade | Language::Twig
        ) || tab.state.is_large_file()
            || self.project_safe_mode()
            || self.non_text_source_hidden()
            || !matches!(self.dialog, Dialog::None)
            || tab.state.doc.len() > TextSize::new(2 * 1024 * 1024)
            || self.php_index.is_dumb()
        {
            return None;
        }
        let root = self.project.as_ref()?.root.clone();
        let path = tab.state.path.clone()?;
        let documents = self
            .tabs
            .iter()
            .map(|t| {
                (
                    t.state.doc.identity(),
                    t.state.doc.version(),
                    t.state.path.clone(),
                )
            })
            .collect();
        Some(Stamp {
            root,
            session: self.file_session,
            document: tab.state.doc.identity(),
            version: tab.state.doc.version(),
            path,
            offset: tab.state.primary().head(),
            index: self.php_index.generation(),
            files: self.project_index.files.generation(),
            fs: self.fs_revision.load(Ordering::Acquire),
            model_helpers,
            documents,
        })
    }
    fn related_request(&mut self) -> Option<Request> {
        let stamp = self.related_stamp()?;
        let index = self.php_index.current_for(Some(&stamp.root))?;
        let mut overlays = BTreeMap::new();
        let mut bytes = 0;
        for tab in &self.tabs {
            let Some(path) = &tab.state.path else {
                continue;
            };
            if tab.state.is_large_file() || tab.state.doc.len() > TextSize::new(2 * 1024 * 1024) {
                continue;
            }
            let text = tab.state.doc.text();
            bytes += text.len();
            if bytes > 16 * 1024 * 1024 || overlays.len() >= 128 {
                return None;
            }
            overlays.insert(path.clone(), Arc::from(text));
        }
        Some(Request {
            stamp,
            index,
            overlays: Arc::new(overlays),
        })
    }
    pub(super) fn php_related_symbol(&mut self) -> bool {
        let supported = self.active.and_then(|i| self.tabs.get(i)).is_some_and(|t| {
            matches!(
                t.state.language,
                Language::Php | Language::Blade | Language::Twig
            )
        });
        if !supported {
            return false;
        }
        let Some(request) = self.related_request() else {
            self.set_status(crate::i18n::tr_static(
                "Related Symbol requires a current PHP index and captured source",
            ));
            return false;
        };
        self.php_related.choices = None;
        self.choice = None;
        self.php_related.schedule(request, Purpose::Show);
        self.set_status(crate::i18n::tr_static("Finding PHP related symbols…"));
        true
    }
    fn publish_related(&mut self, request: Request, output: Arc<Output>) {
        if output.hits.is_empty() {
            self.php_related.choices = None;
            self.go_to_test();
            return;
        }
        let rows = output
            .hits
            .iter()
            .map(|hit| {
                (
                    crate::i18n::tr_static(hit.kind.label()).to_string(),
                    format!(
                        "{}:{}",
                        hit.location
                            .path
                            .strip_prefix(&request.stamp.root)
                            .unwrap_or(&hit.location.path)
                            .display(),
                        output
                            .sources
                            .get(&hit.location.path)
                            .and_then(|s| s.as_ref())
                            .and_then(|s| s.get(..usize::from(hit.location.range.start())))
                            .map_or(1, |s| s.bytes().filter(|b| *b == b'\n').count() + 1)
                    ),
                )
            })
            .collect();
        self.php_related.choices = Some((request, output.clone()));
        self.choice = Some(ChoicePopup::new(
            ChoiceKind::PhpRelated,
            crate::i18n::tr_static("Related Symbols").into(),
            rows,
        ));
        if output.partial {
            self.set_status(crate::i18n::tr_static("Related Symbol results are partial"));
        }
    }
    pub(super) fn apply_php_related_choice(&mut self, row: usize) {
        let Some((request, baseline)) = self.php_related.choices.take() else {
            return;
        };
        let Some(current) = self.related_request() else {
            return;
        };
        if !request.same(&current) || row >= baseline.hits.len() {
            self.set_status(crate::i18n::tr_static(
                "Related sources changed; invoke Go to Related Symbol again",
            ));
            return;
        }
        self.php_related
            .schedule(current, Purpose::Select { row, baseline });
        self.set_status(crate::i18n::tr_static("Finding PHP related symbols…"));
    }
    pub(super) fn poll_php_related(&mut self, ctx: &egui::Context) {
        let foreign_choice = self
            .choice
            .as_ref()
            .is_some_and(|choice| !matches!(choice.kind, ChoiceKind::PhpRelated));
        let stamp = if foreign_choice {
            None
        } else {
            self.related_stamp()
        };
        if let Some(job) = &self.php_related.job {
            if stamp.as_ref() != Some(&job.request.stamp) {
                job.handle.cancel()
            }
        }
        if self
            .php_related
            .queued
            .as_ref()
            .is_some_and(|(r, _)| stamp.as_ref() != Some(&r.stamp))
        {
            self.php_related.queued = None
        }
        if self
            .php_related
            .choices
            .as_ref()
            .is_some_and(|(r, _)| stamp.as_ref() != Some(&r.stamp))
        {
            self.php_related.choices = None;
            if self
                .choice
                .as_ref()
                .is_some_and(|c| matches!(c.kind, ChoiceKind::PhpRelated))
            {
                self.choice = None
            }
        }
        let result = self
            .php_related
            .job
            .as_mut()
            .and_then(|job| job.handle.try_result());
        if let Some(result) = result {
            let job = self.php_related.job.take().unwrap();
            if !job.handle.is_cancelled()
                && stamp.as_ref() == Some(&job.request.stamp)
                && self
                    .php_index
                    .current_for(Some(&job.request.stamp.root))
                    .is_some_and(|index| Arc::ptr_eq(&index, &job.request.index))
            {
                match result {
                    Ok(output) => {
                        let output = Arc::new(output);
                        match job.purpose {
                            Purpose::Show => self.publish_related(job.request, output),
                            Purpose::Select { row, baseline } => {
                                if !output.same_evidence(&baseline) {
                                    self.set_status(crate::i18n::tr_static("Related sources changed; invoke Go to Related Symbol again"));
                                    self.php_related.choices = None;
                                } else if let Some(hit) = output.hits.get(row) {
                                    self.navigate_to(&hit.location.path, hit.location.range);
                                }
                            }
                        }
                    }
                    Err(TaskError::Cancelled) => {}
                    Err(error) => self.set_status(format!("Related Symbol: {error}")),
                }
            }
            self.php_related.start();
        }
        if self.php_related.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }
}
#[cfg(test)]
#[path = "php_related_navigation_tests.rs"]
mod tests;
