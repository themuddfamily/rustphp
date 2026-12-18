//! Concrete App owner for row101: real watcher/buffer generations, background
//! repository HEAD refresh, producer scheduling and exact-declaration clicks.
#[cfg(feature = "python")]
use super::inlay_code_vision::{Availability, Lenses, ProjectSnapshot, Request, Stamp};
#[cfg(feature = "python")]
use super::inlay_code_vision::{Options, RepoSnapshot, Scheduler};
use super::*;
use crate::editor::code_vision_view::{Display, FindUsagesTarget, PhpImplementorLens};
#[cfg(feature = "python")]
use rustphp_core::{TaskError, TaskHandle, TaskManager};
#[cfg(feature = "python")]
use rustphp_project::ProjectScope;
#[cfg(feature = "python")]
use rustphp_text::DocumentId;
#[cfg(feature = "python")]
use std::{path::PathBuf, time::Instant};
use std::{sync::Arc, time::Duration};

#[cfg(feature = "python")]
type Buffers = Vec<(DocumentId, u64, Option<PathBuf>)>;
#[cfg(feature = "python")]
#[derive(Default)]
struct ContentClock {
    generation: u64,
    repository: u64,
    scope: Option<ProjectScope>,
    buffers: Buffers,
}
#[cfg(feature = "python")]
fn advance(generation: &mut u64) {
    *generation = generation
        .checked_add(1)
        .expect("Code Vision generation exhausted");
}
#[cfg(feature = "python")]
impl ContentClock {
    fn observe(&mut self, scope: Option<ProjectScope>, mut buffers: Buffers) {
        buffers.sort();
        if self.scope != scope {
            self.scope = scope;
            advance(&mut self.generation);
            advance(&mut self.repository);
        }
        if self.buffers != buffers {
            self.buffers = buffers;
            advance(&mut self.generation);
        }
    }
    fn event(&mut self, event: &notify::Event) {
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        let git = event
            .paths
            .iter()
            .any(|path| path.components().any(|part| part.as_os_str() == ".git"));
        let source = event.need_rescan()
            || event.paths.iter().any(|path| {
                matches!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("py" | "pyi")
                ) || matches!(
                    event.kind,
                    notify::EventKind::Create(_)
                        | notify::EventKind::Remove(_)
                        | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                )
            });
        if source {
            advance(&mut self.generation);
        }
        if git {
            advance(&mut self.repository);
        }
    }
}
#[cfg(feature = "python")]
struct HeadJob {
    root: PathBuf,
    event_generation: u64,
    handle: TaskHandle<Option<String>>,
}
#[cfg(feature = "python")]
#[derive(Default)]
struct RepositoryCache {
    root: Option<PathBuf>,
    event_generation: u64,
    generation: u64,
    cached: Option<RepoSnapshot>,
    job: Option<HeadJob>,
    last_refresh: Option<Instant>,
}
#[cfg(feature = "python")]
impl RepositoryCache {
    fn maintain(&mut self, root: Option<PathBuf>, event_generation: u64) {
        if self.root != root || self.event_generation != event_generation {
            self.root = root;
            self.event_generation = event_generation;
            self.cached = None;
            self.last_refresh = None;
            advance(&mut self.generation);
            if let Some(job) = &self.job {
                job.handle.cancel();
            }
        }
        if let Some(result) = self.job.as_mut().and_then(|job| job.handle.try_result()) {
            let job = self.job.take().unwrap();
            if !job.handle.is_cancelled()
                && Some(&job.root) == self.root.as_ref()
                && job.event_generation == self.event_generation
            {
                match result {
                    Ok(head) => {
                        let changed = self
                            .cached
                            .as_ref()
                            .is_none_or(|cached| cached.head != head);
                        if changed {
                            advance(&mut self.generation);
                        }
                        self.cached = Some(RepoSnapshot {
                            root: job.root,
                            head,
                            generation: self.generation,
                        });
                    }
                    Err(_) => {
                        if self.cached.take().is_some() {
                            advance(&mut self.generation);
                        }
                    }
                }
            }
        }
        // Existing root watchers invalidate immediately. A periodic worker also
        // observes external shared-repository HEAD changes absent from that watcher.
        if self.job.is_none()
            && self
                .last_refresh
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
        {
            if let Some(root) = self.root.clone() {
                let expected = root.clone();
                let handle = TaskManager::global()
                    .task("Code Vision repository identity")
                    .hidden()
                    .spawn(move |progress| {
                        progress.check()?;
                        let repo = GitRepo::discover(&expected)
                            .ok_or_else(|| TaskError::from("Repository unavailable"))?;
                        if repo.root() != expected {
                            return Err(TaskError::from("Repository root changed"));
                        }
                        let head = repo.code_vision_head().map_err(TaskError::from)?;
                        progress.check()?;
                        Ok(head)
                    });
                self.last_refresh = Some(Instant::now());
                self.job = Some(HeadJob {
                    root,
                    event_generation: self.event_generation,
                    handle,
                });
            }
        }
    }
    fn cancel(&mut self) {
        if let Some(job) = &self.job {
            job.handle.cancel();
        }
        self.cached = None;
    }
}
#[cfg(feature = "python")]
struct FindJob {
    request: Request,
    target: FindUsagesTarget,
    handle: TaskHandle<Vec<Usage>>,
}
/// Root adds one Default Runtime field and temporarily takes it when calling
/// App methods. No source scans/blame/HEAD reads occur on the UI thread.
#[cfg(feature = "python")]
type CachedFiles = (u64, Arc<Vec<PathBuf>>, Arc<[PathBuf]>);

type PhpVisionEditorStamp = (std::path::PathBuf, rustphp_text::DocumentId, u64);
type PhpImplementorJob = (
    u64,
    Vec<PhpVisionEditorStamp>,
    rustphp_core::TaskHandle<Vec<PhpImplementorLens>>,
    Option<Vec<PhpImplementorLens>>,
);

#[derive(Default)]
pub(super) struct Runtime {
    #[cfg(feature = "python")]
    scheduler: Scheduler,
    #[cfg(feature = "python")]
    clock: ContentClock,
    #[cfg(feature = "python")]
    repo: RepositoryCache,
    #[cfg(feature = "python")]
    request: Option<Request>,
    display: Option<Display>,
    /// Editor identities/versions and index generation invalidate hierarchy counts.
    php_implementors: Option<PhpImplementorJob>,
    #[cfg(feature = "python")]
    find: Option<FindJob>,
    #[cfg(feature = "python")]
    queued_find: Option<(Request, FindUsagesTarget)>,
    #[cfg(feature = "python")]
    files: Option<CachedFiles>,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl Runtime {
    #[cfg(feature = "python")]
    pub(super) fn gutter_catalogue(&mut self, index: &rustphp_search::FileIndex) -> Arc<[PathBuf]> {
        self.catalogue(index)
    }
    /// Shared watcher/buffer authority remains usable with all Code Vision flags off.
    #[cfg(feature = "python")]
    pub(super) fn gutter_content_generation(
        &mut self,
        scope: Option<ProjectScope>,
        buffers: Vec<(DocumentId, u64, Option<PathBuf>)>,
    ) -> u64 {
        self.clock.observe(scope, buffers);
        self.clock.generation
    }
    /// Root calls for every drained non-Access event BEFORE its .git/.rustphp
    /// filtering, and calls note_rescan for errors/overflow/manual refresh.
    pub fn note_fs_event(&mut self, event: &notify::Event) {
        #[cfg(feature = "python")]
        self.clock.event(event);
        #[cfg(not(feature = "python"))]
        let _ = event;
    }
    pub fn note_rescan(&mut self) {
        #[cfg(feature = "python")]
        {
            advance(&mut self.clock.generation);
            advance(&mut self.clock.repository);
        }
    }
    pub fn cancel(&mut self) {
        #[cfg(feature = "python")]
        {
            self.scheduler.cancel();
            self.repo.cancel();
        }
        #[cfg(feature = "python")]
        {
            self.request = None;
            self.queued_find = None;
            if let Some(job) = &self.find {
                job.handle.cancel();
            }
        }
        if let Some((_, _, job, _)) = self.php_implementors.take() {
            job.cancel();
        }
        self.display = None;
    }
    pub fn display_for(&self, state: &EditorState) -> Option<&Display> {
        self.display
            .as_ref()
            .filter(|display| display.matches(state))
    }
    #[cfg(feature = "python")]
    fn catalogue(&mut self, index: &rustphp_search::FileIndex) -> Arc<[PathBuf]> {
        let generation = index.generation();
        let Some(files) = index.files() else {
            return Arc::from([]);
        };
        if let Some((old_generation, old, filtered)) = &self.files {
            if *old_generation == generation && Arc::ptr_eq(old, &files) {
                return filtered.clone();
            }
        }
        let filtered: Arc<[PathBuf]> = files
            .iter()
            .filter(|path| {
                matches!(
                    path.extension().and_then(|extension| extension.to_str()),
                    Some("py" | "pyi")
                )
            })
            .cloned()
            .collect();
        self.files = Some((generation, files, filtered.clone()));
        filtered
    }
    #[cfg(feature = "python")]
    fn adopt(&mut self, request: &Request, lenses: Lenses) {
        fn ready<T>(availability: Availability<Vec<T>>) -> Vec<T> {
            match availability {
                Availability::Ready(value) => value,
                _ => Vec::new(),
            }
        }
        let stamp = &request.stamp;
        self.display = Some(Display {
            document: stamp.document,
            version: stamp.version,
            path: stamp.path.clone(),
            source: stamp.source.clone(),
            returns: ready(lenses.returns),
            usages: ready(lenses.usages),
            php_implementors: Vec::new(),
            authors: ready(lenses.authors),
            repo_head: stamp.repo.as_ref().and_then(|repo| repo.head.clone()),
        });
    }
}
impl IdeApp {
    /// Once per frame AFTER watcher drain/index maintenance/open-buffer sync.
    /// Runtime is passed explicitly so Root can integrate without borrow splitting.
    pub(super) fn code_vision_tick(&mut self, runtime: &mut Runtime, ctx: &egui::Context) {
        let usages_enabled = self.settings.editor.code_vision_usages;
        let inheritors_enabled = self.settings.editor.preferences.code_vision_inheritors;
        #[cfg(feature = "python")]
        let options = Options {
            returns: self.settings.editor.inlay_return_hints,
            usages: usages_enabled,
            authors: self.settings.editor.code_vision_author,
        };
        let Some(index) = self.active.filter(|index| self.tabs.get(*index).is_some()) else {
            runtime.cancel();
            return;
        };
        if self.tabs[index].state.language == Language::Php {
            self.php_code_vision_tick(runtime, index, usages_enabled, inheritors_enabled, ctx);
            return;
        }
        #[cfg(feature = "python")]
        self.python_code_vision_tick(runtime, index, options, ctx);
        #[cfg(not(feature = "python"))]
        runtime.cancel();
    }
    #[cfg(feature = "python")]
    fn python_code_vision_tick(
        &mut self,
        runtime: &mut Runtime,
        index: usize,
        options: Options,
        ctx: &egui::Context,
    ) {
        if !(options.returns || options.usages || options.authors)
            || self.safe_mode
            || self.settings.power_save_mode
            || self.tabs[index].state.language != Language::Python
            || self.tabs[index].state.is_large_file()
            || self.is_large_file_placeholder(index)
        {
            runtime.cancel();
            return;
        }
        let Some(project) = self.project.as_ref() else {
            runtime.cancel();
            return;
        };
        let scope = self.project_scope();
        let buffers = self
            .tabs
            .iter()
            .filter(|tab| tab.state.language == Language::Python)
            .map(|tab| {
                (
                    tab.state.doc.identity(),
                    tab.state.doc.version(),
                    tab.state.path.clone(),
                )
            })
            .collect();
        runtime.clock.observe(scope.clone(), buffers);
        let repo_root = project.git.as_ref().map(|repo| repo.root().to_path_buf());
        let analysis = project.analysis.clone();
        let project_root = project.root.clone();
        // The actual model's watcher-coverage/scope/build guard, made pub(super)
        // by Root's one visibility bridge; never call scoped_project_files here.
        let complete = scope
            .as_ref()
            .is_some_and(|scope| self.cached_list_is_current(scope));
        let Some(path) = self.tabs[index].state.path.clone() else {
            runtime.cancel();
            return;
        };
        let state = &self.tabs[index].state;
        let source = runtime
            .request
            .as_ref()
            .filter(|request| {
                request.stamp.document == state.doc.identity()
                    && request.stamp.version == state.doc.version()
                    && request.stamp.path == path
            })
            .map(|request| request.stamp.source.clone())
            .unwrap_or_else(|| Arc::from(state.doc.text()));
        if options.authors {
            runtime.repo.maintain(repo_root, runtime.clock.repository);
        } else {
            runtime.repo.cancel();
        }
        let before_generation = self.project_index.files.generation();
        let files = runtime.catalogue(&self.project_index.files);
        let after_generation = self.project_index.files.generation();
        let request = Request {
            analysis: analysis.clone(),
            stamp: Stamp {
                document: state.doc.identity(),
                version: state.doc.version(),
                path: path.clone(),
                source,
                semantic_revision: analysis.revision_excluding(&path),
                project: ProjectSnapshot {
                    root: project_root,
                    index_generation: after_generation,
                    content_generation: runtime.clock.generation,
                    complete: complete && before_generation == after_generation,
                    files,
                },
                repo: runtime.repo.cached.clone(),
                options,
                trusted: true,
                large_file: false,
            },
        };
        let old = runtime.display.clone();
        // Existing annotation/open-buffer lifecycle supplies the parse. This
        // frame must not parse or overwrite the database merely to show a lens.
        let parsed_current = analysis
            .cached_file_for_path(&path)
            .is_some_and(|file| file.is_open && file.text == request.stamp.source);
        let lenses = if parsed_current {
            runtime.scheduler.request(request.clone())
        } else {
            runtime.scheduler.cancel();
            fn pending<T>(enabled: bool) -> Availability<T> {
                if enabled {
                    Availability::Pending
                } else {
                    Availability::Disabled
                }
            }
            Lenses {
                returns: pending(options.returns),
                usages: pending(options.usages),
                authors: pending(options.authors),
            }
        };
        if matches!(lenses.returns, Availability::Pending)
            || matches!(lenses.usages, Availability::Pending)
            || matches!(lenses.authors, Availability::Pending)
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        runtime.adopt(&request, lenses);
        if let Some(lenses) = parsed_current
            .then(|| runtime.scheduler.poll(&request))
            .flatten()
        {
            runtime.adopt(&request, lenses);
        }
        if old != runtime.display {
            self.tabs[index].view.wrap_cache = None;
            ctx.request_repaint();
        }
        self.code_vision_poll_find(runtime, &request);
        runtime.request = Some(request);
        if runtime.repo.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Includes periodic repository identity maintenance without continuous redraw.
        if options.authors {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
    /// PHP: usage counts from the native engine (the other lenses are Python's).
    fn php_code_vision_tick(
        &mut self,
        runtime: &mut Runtime,
        index: usize,
        usages_enabled: bool,
        inheritors_enabled: bool,
        ctx: &egui::Context,
    ) {
        if !(usages_enabled || inheritors_enabled)
            || self.safe_mode
            || self.settings.power_save_mode
            || self.tabs[index].state.is_large_file()
            || !self.settings.php_language_server.native_code_insight()
        {
            runtime.cancel();
            return;
        }
        let Some(path) = self.tabs[index].state.path.clone() else {
            runtime.cancel();
            return;
        };
        if self.php_editor.edit_pending {
            return;
        }
        let index_tab = index;
        let mut editors: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| t.state.language == Language::Php)
            .filter_map(|t| {
                Some((
                    t.state.path.clone()?,
                    t.state.doc.identity(),
                    t.state.doc.version(),
                ))
            })
            .collect();
        editors.push((
            path.clone(),
            self.tabs[index].state.doc.identity(),
            self.tabs[index].state.doc.version(),
        ));
        let generation = self.php_index.generation();
        if !inheritors_enabled {
            if let Some((_, _, job, _)) = runtime.php_implementors.take() {
                job.cancel();
            }
        } else {
            if runtime
                .php_implementors
                .as_ref()
                .is_none_or(|(g, open, _, _)| *g != generation || *open != editors)
            {
                if let Some((_, _, job, _)) = runtime.php_implementors.take() {
                    job.cancel();
                }
                let (build, open) = self.php_vision_inputs();
                let text = self.tabs[index_tab].state.doc.text();
                let path_for_job = path.clone();
                let job = rustphp_core::TaskManager::global()
                    .task("PHP implementor counts")
                    .hidden()
                    .spawn(move |progress| {
                        progress.check()?;
                        let result = Self::php_implementor_lenses(build, open, path_for_job, text);
                        progress.check()?;
                        Ok(result)
                    });
                runtime.php_implementors = Some((generation, editors, job, None));
            }
            if let Some((_, _, job, cached)) = runtime.php_implementors.as_mut() {
                if cached.is_none() {
                    if let Some(result) = job.try_result() {
                        *cached = Some(result.unwrap_or_default());
                    }
                }
            }
        }
        let implementations = if inheritors_enabled {
            runtime
                .php_implementors
                .as_ref()
                .and_then(|(_, _, _, cached)| cached.clone())
        } else {
            Some(Vec::new())
        };
        let pending = implementations.is_none();
        let usage_lenses = if usages_enabled {
            self.php_code_vision_usages(index_tab)
        } else {
            Some(Vec::new())
        };
        match usage_lenses {
            Some(usages) => {
                let state = &self.tabs[index_tab].state;
                let php_implementors = implementations.unwrap_or_default();
                if runtime.display.as_ref().is_some_and(|d| {
                    d.matches(state) && d.usages == usages && d.php_implementors == php_implementors
                }) {
                    if pending {
                        ctx.request_repaint_after(Duration::from_millis(150));
                    }
                    return;
                }
                let display = Display {
                    document: state.doc.identity(),
                    version: state.doc.version(),
                    path,
                    source: Arc::from(state.doc.text()),
                    returns: Vec::new(),
                    usages,
                    php_implementors,
                    authors: Vec::new(),
                    repo_head: None,
                };
                if runtime.display.as_ref() != Some(&display) {
                    runtime.display = Some(display);
                    self.tabs[index_tab].view.wrap_cache = None;
                    ctx.request_repaint();
                }
                if pending {
                    ctx.request_repaint_after(Duration::from_millis(150));
                }
            }
            None => ctx.request_repaint_after(Duration::from_millis(150)),
        }
    }

    /// An actual header event chooses the definition offset, not the current
    /// caret. The ordinary Find tool receives resolver-backed search results.
    pub(super) fn code_vision_find_usages(
        &mut self,
        runtime: &mut Runtime,
        target: FindUsagesTarget,
    ) {
        if self.safe_mode || self.settings.power_save_mode {
            return;
        }
        if rustphp_syntax::php::is_php_file(&target.path.to_string_lossy()) {
            if runtime.display.as_ref().is_some_and(|display| {
                display.document == target.document
                    && display.version == target.version
                    && display.path == target.path
                    && display
                        .php_implementors
                        .iter()
                        .any(|lens| lens.declaration == target.range && lens.name == target.name)
            }) {
                self.php_code_vision_find_implementors(target);
            } else {
                self.php_code_vision_find(target);
            }
            return;
        }
        #[cfg(feature = "python")]
        self.python_code_vision_find_usages(runtime, target);
        #[cfg(not(feature = "python"))]
        let _ = runtime;
    }
    #[cfg(feature = "python")]
    fn python_code_vision_find_usages(&mut self, runtime: &mut Runtime, target: FindUsagesTarget) {
        let Some(request) = runtime.request.clone() else {
            return;
        };
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.state.doc.identity() == target.document)
        else {
            return;
        };
        let state = &self.tabs[index].state;
        if state.doc.version() != target.version
            || state.path.as_ref() != Some(&target.path)
            || target.range.end() > state.doc.len()
            || state.doc.slice(target.range) != target.name
            || !request.stamp.project.complete
            || request.stamp.document != target.document
            || request.stamp.version != target.version
        {
            return;
        }
        if request.stamp.project.content_generation != runtime.clock.generation
            || request.stamp.project.index_generation != self.project_index.files.generation()
            || request.stamp.repo != runtime.repo.cached
            || request.analysis.revision_excluding(&target.path) != request.stamp.semantic_revision
            || self
                .project
                .as_ref()
                .is_none_or(|project| !Arc::ptr_eq(&project.analysis, &request.analysis))
            || self
                .project_scope()
                .is_none_or(|scope| !self.cached_list_is_current(&scope))
        {
            return;
        }
        // Accept only a range that this current rendered declaration supplied.
        if runtime.display.as_ref().is_none_or(|display| {
            !display
                .usages
                .iter()
                .any(|usage| usage.range == target.range && usage.name == target.name)
        }) {
            return;
        }
        if let Some(job) = &runtime.find {
            job.handle.cancel();
        }
        runtime.queued_find = Some((request, target));
        self.code_vision_start_find(runtime);
    }
    #[cfg(feature = "python")]
    fn code_vision_start_find(&mut self, runtime: &mut Runtime) {
        if runtime.find.is_some() {
            return;
        }
        let Some((request, target)) = runtime.queued_find.take() else {
            return;
        };
        let worker = request.clone();
        let offset = target.range.start();
        let handle = TaskManager::global()
            .task(format!("Finding usages of '{}'", target.name))
            .hidden()
            .spawn(move |progress| {
                progress.check()?;
                let snapshot = worker
                    .analysis
                    .snapshot(&worker.stamp.project.files, progress.token())
                    .map_err(|error| {
                        TaskError::Failed(format!("Code Vision snapshot unavailable: {error:?}"))
                    })?;
                let file = snapshot
                    .analysis()
                    .file_for_path(&worker.stamp.path)
                    .ok_or_else(|| TaskError::from("Declaration unavailable"))?;
                if file.text != worker.stamp.source {
                    return Err(TaskError::from("Declaration changed"));
                }
                let usages = rustphp_search::usages::find_usages_with_progress(
                    snapshot.analysis(),
                    &file,
                    offset,
                    &worker.stamp.project.files,
                    progress,
                )?;
                if !snapshot.complete() {
                    return Err(TaskError::from("Usage dependencies unavailable"));
                }
                Ok(usages)
            });
        self.set_status(format!("Finding usages of '{}'…", target.name));
        runtime.find = Some(FindJob {
            request,
            target,
            handle,
        });
    }
    #[cfg(feature = "python")]
    fn code_vision_poll_find(&mut self, runtime: &mut Runtime, current: &Request) {
        let Some(job) = runtime.find.as_mut() else {
            return;
        };
        if job.request.stamp != current.stamp
            || !Arc::ptr_eq(&job.request.analysis, &current.analysis)
        {
            job.handle.cancel();
        }
        let Some(result) = job.handle.try_result() else {
            return;
        };
        let job = runtime.find.take().unwrap();
        if job.handle.is_cancelled() {
            if runtime.queued_find.as_ref().is_some_and(|(queued, _)| {
                queued.stamp != current.stamp || !Arc::ptr_eq(&queued.analysis, &current.analysis)
            }) {
                runtime.queued_find = None;
            }
            self.code_vision_start_find(runtime);
            return;
        }
        match result {
            Ok(usages) => {
                self.usages_title = format!("Usages of '{}' ({})", job.target.name, usages.len());
                self.set_status(format!(
                    "{} usage(s) of '{}'",
                    usages.len(),
                    job.target.name
                ));
                self.usages = usages;
                self.bottom = Some(BottomTool::Find);
            }
            Err(TaskError::Failed(error)) => {
                self.set_status(format!("Find Usages unavailable: {error}"))
            }
            Err(TaskError::Cancelled) => {}
        }
    }
}

#[cfg(all(test, feature = "python"))]
mod tests {
    use super::*;
    use rustphp_core::{TextRange, TextSize};
    fn fixture() -> (tempfile::TempDir, IdeApp, Runtime, egui::Context) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let path = root.join("main.py");
        let source = "def π():\n    return 42\n\nπ()\n";
        std::fs::write(&path, source).unwrap();
        let mut settings = Settings::default();
        settings.editor.inlay_return_hints = true;
        settings.editor.code_vision_usages = true;
        let mut app = IdeApp::new(settings, None);
        app.project = Some(Project {
            root: root.clone(),
            tree: ProjectTree::new(root.clone()),
            analysis: Arc::new(Analysis::for_project(&root)),
            run_configs: RunConfigStore::default(),
            interpreters: vec![],
            interpreter: None,
            interpreter_rx: None,
            git: None,
            git_refreshed: -100.0,
            git_branch: None,
        });
        let mut state = EditorState::from_text(source, Language::Python);
        state.path = Some(path);
        app.push_tab(state);
        app.sync_open_tabs_now();
        app.start_fs_watcher(&root);
        app.project_index
            .files
            .rebuild_now(app.project_scope().unwrap());
        (directory, app, Runtime::default(), egui::Context::default())
    }
    fn ready(app: &mut IdeApp, runtime: &mut Runtime, ctx: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            app.code_vision_tick(runtime, ctx);
            if runtime
                .display
                .as_ref()
                .is_some_and(|display| !display.returns.is_empty() && !display.usages.is_empty())
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "connected Code Vision did not publish"
            );
            std::thread::yield_now();
        }
    }
    #[cfg(feature = "python")]
    #[test]
    fn actual_app_tick_publishes_flags_and_hides_on_safe_mode_edit_and_incomplete_index() {
        let (_directory, mut app, mut runtime, ctx) = fixture();
        ready(&mut app, &mut runtime, &ctx);
        let display = runtime.display_for(&app.tabs[0].state).unwrap();
        assert_eq!(display.returns[0].label, " -> int");
        assert_eq!(display.usages[0].usages, 1);
        let generation = runtime.clock.generation;
        app.tabs[0]
            .state
            .insert_text("# changed\n", &EditOptions::default());
        app.code_vision_tick(&mut runtime, &ctx);
        assert!(runtime.clock.generation > generation);
        assert!(runtime
            .display_for(&app.tabs[0].state)
            .unwrap()
            .usages
            .is_empty());
        app.safe_mode = true;
        app.code_vision_tick(&mut runtime, &ctx);
        assert!(runtime.display_for(&app.tabs[0].state).is_none());
        app.safe_mode = false;
        app.sync_open_tabs_now();
        app.project_index.structure_changed = true;
        app.code_vision_tick(&mut runtime, &ctx);
        assert!(!runtime.request.as_ref().unwrap().stamp.project.complete);
        assert!(runtime
            .display_for(&app.tabs[0].state)
            .unwrap()
            .usages
            .is_empty());
    }
    #[cfg(feature = "python")]
    #[test]
    fn uncached_or_stale_parse_stays_pending_without_ui_parsing() {
        let (_directory, mut app, mut runtime, ctx) = fixture();
        let analysis = app.project.as_ref().unwrap().analysis.clone();
        let path = app.tabs[0].state.path.clone().unwrap();
        let missing = path.with_file_name("uncaptured.py");
        std::fs::write(&missing, "value = 42\n").unwrap();
        assert!(analysis.cached_file_for_path(&missing).is_none());
        app.tabs[0]
            .state
            .insert_text("# changed\n", &EditOptions::default());
        let old = analysis.cached_file_for_path(&path).unwrap();
        app.code_vision_tick(&mut runtime, &ctx);
        assert!(Arc::ptr_eq(
            &old,
            &analysis.cached_file_for_path(&path).unwrap()
        ));
        assert!(runtime.display.as_ref().unwrap().returns.is_empty());
        assert!(runtime.display.as_ref().unwrap().usages.is_empty());
        assert!(analysis.cached_file_for_path(&missing).is_none());
        // The existing lifecycle, not this lens tick, installs the current parse.
        app.sync_open_tabs_now();
        ready(&mut app, &mut runtime, &ctx);
    }
    #[cfg(feature = "python")]
    #[test]
    fn real_owned_watcher_changes_content_authority_without_index_membership_change() {
        let (directory, mut app, mut runtime, ctx) = fixture();
        ready(&mut app, &mut runtime, &ctx);
        let index_generation = app.project_index.files.generation();
        let content_generation = runtime.clock.generation;
        let path = directory.path().join("main.py");
        std::fs::write(&path, "def π():\n    return 41\n\nπ()\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut observed = false;
        while !observed {
            if let Some(receiver) = &app.fs_events {
                while let Ok(Ok(event)) = receiver.try_recv() {
                    if !matches!(event.kind, notify::EventKind::Access(_))
                        && event.paths.iter().any(|event_path| event_path == &path)
                    {
                        runtime.note_fs_event(&event);
                        observed = true;
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "owned watcher did not observe change"
            );
            std::thread::yield_now();
        }
        app.code_vision_tick(&mut runtime, &ctx);
        assert_eq!(app.project_index.files.generation(), index_generation);
        assert!(runtime.clock.generation > content_generation);
        assert!(runtime
            .display_for(&app.tabs[0].state)
            .unwrap()
            .usages
            .is_empty());
    }
    #[cfg(feature = "python")]
    #[test]
    fn exact_declaration_click_runs_real_app_find_tool_without_replaying_caret() {
        let (_directory, mut app, mut runtime, ctx) = fixture();
        ready(&mut app, &mut runtime, &ctx);
        let usage = runtime.display.as_ref().unwrap().usages[0].clone();
        let end = app.tabs[0].state.doc.len();
        app.tabs[0]
            .state
            .set_carets(vec![crate::editor::state::Caret::at(end)]);
        let before = app.tabs[0].state.carets.clone();
        let source = app.tabs[0].state.doc.text();
        let target = FindUsagesTarget {
            document: app.tabs[0].state.doc.identity(),
            version: app.tabs[0].state.doc.version(),
            path: app.tabs[0].state.path.clone().unwrap(),
            range: usage.range,
            name: usage.name,
        };
        app.code_vision_find_usages(&mut runtime, target);
        let deadline = Instant::now() + Duration::from_secs(3);
        while runtime.find.is_some() {
            app.code_vision_tick(&mut runtime, &ctx);
            assert!(
                Instant::now() < deadline,
                "actual Find Usages did not complete"
            );
            std::thread::yield_now();
        }
        assert!(matches!(app.bottom, Some(BottomTool::Find)));
        let call = source.rfind("π()").unwrap() as u32;
        assert!(app.usages.iter().any(|usage| !usage.is_definition
            && usage.range == TextRange::new(TextSize::new(call), TextSize::new(call + 2))));
        assert_eq!(app.tabs[0].state.carets, before);
        assert_eq!(app.tabs[0].state.doc.text(), source);
    }
    #[cfg(feature = "python")]
    #[test]
    fn actual_unborn_git_head_is_loaded_on_worker_and_rescan_invalidates_cached_identity() {
        let (directory, mut app, mut runtime, ctx) = fixture();
        app.project.as_mut().unwrap().git = Some(GitRepo::init(directory.path()).unwrap());
        app.settings.editor.code_vision_author = true;
        ready(&mut app, &mut runtime, &ctx);
        let deadline = Instant::now() + Duration::from_secs(3);
        while runtime.repo.cached.is_none() {
            app.code_vision_tick(&mut runtime, &ctx);
            assert!(
                Instant::now() < deadline,
                "background real Git HEAD did not finish"
            );
            std::thread::yield_now();
        }
        assert_eq!(runtime.repo.cached.as_ref().unwrap().head, None);
        let generation = runtime.repo.cached.as_ref().unwrap().generation;
        runtime.note_rescan();
        app.code_vision_tick(&mut runtime, &ctx);
        assert!(runtime.repo.cached.is_none());
        assert!(runtime.repo.generation > generation);
        assert!(runtime.request.as_ref().unwrap().stamp.repo.is_none());
    }
}

#[cfg(all(test, not(feature = "python")))]
mod php_only_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn php_inheritor_counts_work_without_usage_lenses_or_a_cached_index() {
        let mut settings = Settings::default();
        settings.editor.code_vision_usages = false;
        settings.editor.preferences.code_vision_inheritors = true;
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, None);
        for (name, source) in [
            ("A.php", "<?php namespace App; class A implements Contract { public function run(): void {} }"),
            ("B.php", "<?php namespace App; class B implements Contract { public function run(): void {} }"),
            ("Contract.php", "<?php namespace App; interface Contract { public function run(): void; }"),
        ] {
            let mut state = EditorState::from_text(source, Language::Php);
            state.path = Some(PathBuf::from("/cold/project/src").join(name));
            app.push_tab(state);
        }
        let index = app.active.unwrap();
        assert!(app.php_index.current().is_none());
        let mut runtime = Runtime::default();
        let ctx = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            app.code_vision_tick(&mut runtime, &ctx);
            if let Some(display) = runtime.display_for(&app.tabs[index].state) {
                if let Some(lens) = display
                    .php_implementors
                    .iter()
                    .find(|lens| lens.name == "Contract")
                {
                    assert_eq!(lens.count, 2);
                    assert!(display.usages.is_empty());
                    break;
                }
            }
            assert!(
                Instant::now() < deadline,
                "PHP inheritor lenses were not published"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn native_php_code_vision_tick_and_find_keep_working_without_python_analysis() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("main.php");
        let source = "<?php\nfunction run() {}\nrun();\n";
        let mut settings = Settings::default();
        settings.editor.code_vision_usages = true;
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, None);
        let mut state = EditorState::from_text(source, Language::Php);
        state.path = Some(path.clone());
        app.push_tab(state);
        let mut runtime = Runtime::default();
        let ctx = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        let usage = loop {
            app.code_vision_tick(&mut runtime, &ctx);
            if let Some(display) = runtime.display_for(&app.tabs[0].state) {
                if let Some(usage) = display.usages.iter().find(|usage| usage.name == "run") {
                    assert_eq!(usage.usages, 1);
                    assert!(display.returns.is_empty());
                    assert!(display.authors.is_empty());
                    break usage.clone();
                }
            }
            assert!(
                Instant::now() < deadline,
                "native PHP Code Vision unavailable"
            );
            std::thread::yield_now();
        };
        let state = &app.tabs[0].state;
        app.code_vision_find_usages(
            &mut runtime,
            FindUsagesTarget {
                document: state.doc.identity(),
                version: state.doc.version(),
                path,
                range: usage.range,
                name: usage.name,
            },
        );
        assert!(matches!(app.bottom, Some(BottomTool::Find)));
        assert!(app
            .usages
            .iter()
            .any(|usage| usage.line_text.contains("run();")));
    }
}
