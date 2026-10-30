//! Single-worker, snapshot-owned Magento declaration gutter. No PHP execution,
//! shared mutable semantic DB or filesystem access from the glyph paint path.
use super::php_magento_ui::{self, Link, Marker};
use super::*;
use crate::a11y::DialogWindow;
use crate::php_index::PhpIndexBuild;
use rustphp_core::{ProgressReporter, TaskError, TaskHandle, TaskManager};
use rustphp_semantic::php::cms::{magento::di, CmsSettings};
use rustphp_text::DocumentId;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
#[derive(Clone, Debug, PartialEq, Eq)]
struct Buffer {
    id: DocumentId,
    version: u64,
    path: PathBuf,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    root: PathBuf,
    session: u64,
    path: PathBuf,
    document: DocumentId,
    version: u64,
    index: u64,
    files: u64,
    content: u64,
    settings: CmsSettings,
    buffers: Vec<Buffer>,
}
#[derive(Clone)]
struct Request {
    key: Key,
    index: Arc<PhpIndexBuild>,
    source: Arc<str>,
    overlays: Arc<[(PathBuf, String)]>,
}
impl Request {
    fn matches(&self, other: &Self) -> bool {
        self.key == other.key && Arc::ptr_eq(&self.index, &other.index)
    }
}
struct ResultSet {
    snapshot: di::Snapshot,
    php: BTreeMap<PathBuf, Arc<str>>,
    admission: BTreeMap<PathBuf, Option<Arc<str>>>,
    markers: Vec<Marker>,
}
impl ResultSet {
    fn same_evidence(&self, other: &Self) -> bool {
        self.snapshot.sources == other.snapshot.sources
            && self.snapshot.relations == other.snapshot.relations
            && self.snapshot.incomplete == other.snapshot.incomplete
            && self.snapshot.errors == other.snapshot.errors
            && self.php == other.php
            && self.admission == other.admission
    }
    fn links(&self, offset: TextSize) -> Option<&[Link]> {
        self.markers
            .iter()
            .find(|m| m.offset == offset)
            .map(|m| m.links.as_slice())
    }
}
#[derive(Clone)]
enum Purpose {
    Publish,
    Popup {
        offset: TextSize,
        baseline: Arc<ResultSet>,
    },
    Navigate {
        offset: TextSize,
        row: usize,
        baseline: Arc<ResultSet>,
    },
}
struct Job {
    request: Request,
    purpose: Purpose,
    handle: TaskHandle<ResultSet>,
}
struct Popup {
    request: Request,
    result: Arc<ResultSet>,
    offset: TextSize,
}
#[derive(Default)]
pub(super) struct State {
    content: u64,
    job: Option<Job>,
    queued: Option<(Request, Purpose)>,
    published: Option<(Request, Arc<ResultSet>)>,
    popup: Option<Popup>,
    unavailable: Option<Request>,
    captured: Option<Request>,
}
impl Drop for State {
    fn drop(&mut self) {
        self.cancel()
    }
}
impl State {
    /// Root forwards watcher events before filtering. Any non-access event is a
    /// conservative content invalidation, including new/deleted module directories.
    pub(super) fn note_fs_event(&mut self, event: &notify::Event) {
        if !matches!(event.kind, notify::EventKind::Access(_)) {
            self.note_rescan()
        }
    }
    pub(super) fn note_rescan(&mut self) {
        self.content = self.content.wrapping_add(1);
        self.cancel()
    }
    fn cancel(&mut self) {
        if let Some(job) = &self.job {
            job.handle.cancel()
        }
        self.queued = None;
        self.published = None;
        self.popup = None;
        self.unavailable = None;
    }
    fn start(&mut self) {
        if self.job.is_some() {
            return;
        }
        let Some((request, purpose)) = self.queued.take() else {
            return;
        };
        let worker = request.clone();
        let handle = TaskManager::global()
            .task("Magento DI declarations")
            .hidden()
            .spawn(move |progress| compute(&worker, progress));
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
    fn sync(&mut self, current: Option<&Request>) {
        if current.is_none() {
            self.captured = None;
        }
        let matches = |r: &Request| current.is_some_and(|c| r.matches(c));
        if self.unavailable.as_ref().is_some_and(|r| !matches(r)) {
            self.unavailable = None;
        }
        if self.published.as_ref().is_some_and(|(r, _)| !matches(r)) {
            self.published = None;
            self.popup = None
        }
        if self.popup.as_ref().is_some_and(|p| !matches(&p.request)) {
            self.popup = None
        }
        if self.queued.as_ref().is_some_and(|(r, _)| !matches(r)) {
            self.queued = None
        }
        if let Some(job) = &self.job {
            if !matches(&job.request) {
                job.handle.cancel()
            }
        }
        if let Some(request) = current {
            if self.published.is_none()
                && self
                    .unavailable
                    .as_ref()
                    .is_none_or(|r| !r.matches(request))
                && self.queued.is_none()
                && self
                    .job
                    .as_ref()
                    .is_none_or(|j| !j.request.matches(request) || j.handle.is_cancelled())
            {
                self.queued = Some((request.clone(), Purpose::Publish));
            }
        }
        self.start();
    }
    /// Cached paint-only data. Full root/settings/index authority is invalidated
    /// each unconditional tick; source identity guards the tick/paint boundary.
    pub(super) fn offsets_for(&self, state: &EditorState) -> Vec<TextSize> {
        self.published
            .as_ref()
            .filter(|(r, _)| {
                r.key.document == state.doc.identity()
                    && r.key.version == state.doc.version()
                    && state.path.as_ref() == Some(&r.key.path)
            })
            .map_or_else(Vec::new, |(_, result)| {
                result.markers.iter().map(|m| m.offset).collect()
            })
    }
}
fn relevant(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| matches!(e.to_str(), Some("php" | "phtml" | "xml")))
        || path.ends_with(".rustphp/cms.json")
        || path.file_name().is_some_and(|n| n == "composer.json")
}
fn bounded_read(path: &Path) -> Result<Arc<str>, TaskError> {
    let file = std::fs::File::open(path)
        .map_err(|e| TaskError::Failed(format!("{}: {e}", path.display())))?;
    let mut text = String::new();
    file.take(1024 * 1024 + 1)
        .read_to_string(&mut text)
        .map_err(|e| TaskError::Failed(e.to_string()))?;
    if text.len() > 1024 * 1024 {
        return Err(TaskError::Failed(
            "Magento gutter source exceeds 1 MiB".into(),
        ));
    }
    Ok(Arc::from(text))
}
fn captured_source(request: &Request, path: &Path) -> Result<Arc<str>, TaskError> {
    if let Some((_, text)) = request.overlays.iter().find(|(p, _)| p == path) {
        Ok(Arc::from(text.as_str()))
    } else {
        bounded_read(path)
    }
}
fn admission(request: &Request) -> Result<BTreeMap<PathBuf, Option<Arc<str>>>, TaskError> {
    let mut inputs = BTreeMap::new();
    for path in [
        request.key.root.join(".rustphp/cms.json"),
        request.key.root.join("composer.json"),
        request.key.root.join("registration.php"),
    ] {
        let text = if let Some((_, text)) = request.overlays.iter().find(|(p, _)| p == &path) {
            Some(Arc::from(text.as_str()))
        } else {
            match std::fs::metadata(&path) {
                Ok(_) => Some(bounded_read(&path)?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(TaskError::Failed(e.to_string())),
            }
        };
        inputs.insert(path, text);
    }
    Ok(inputs)
}
fn compute(request: &Request, progress: &ProgressReporter) -> Result<ResultSet, TaskError> {
    progress.check()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let stop = || progress.token().is_cancelled() || Instant::now() > deadline;
    let before = admission(request)?;
    // Admission is immutable source metadata. A stored Settings edit is checked
    // against current disk settings too; detection never executes registration.php.
    let settings = match before
        .get(&request.key.root.join(".rustphp/cms.json"))
        .and_then(|s| s.as_ref())
    {
        Some(text) => serde_json::from_str::<CmsSettings>(text)
            .map_err(|e| TaskError::Failed(format!("Magento settings: {e}")))?,
        None => CmsSettings::default(),
    };
    let composer = before
        .get(&request.key.root.join("composer.json"))
        .and_then(|s| s.as_ref())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    let composer_detected = composer.as_ref().is_some_and(|json| {
        ["require", "require-dev"].iter().any(|section| {
            json[section].as_object().is_some_and(|deps| {
                [
                    "magento/framework",
                    "magento/product-community-edition",
                    "magento/magento2-base",
                ]
                .iter()
                .any(|name| deps.contains_key(*name))
            })
        })
    });
    let detected = request.key.root.join("app/etc/di.xml").is_file()
        || before
            .get(&request.key.root.join("registration.php"))
            .is_some_and(|text| text.is_some())
            && request.key.root.join("etc/module.xml").is_file()
        || composer_detected;
    let admitted = request.key.settings.magento.enabled != Some(false)
        && settings.magento.enabled.unwrap_or(detected);
    let snapshot = if admitted {
        di::capture_with_cancel(&request.key.root, &request.overlays, stop)
    } else {
        di::Snapshot::default()
    };
    progress.check()?;
    if Instant::now() > deadline {
        return Err(TaskError::Failed(
            "Magento gutter capture time limit exceeded".into(),
        ));
    }
    let mut php = BTreeMap::new();
    php.insert(request.key.path.clone(), request.source.clone());
    let mut bytes = request.source.len();
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let active = rustphp_index::php::scan(&request.source).symbols;
    // Resolve ancestor headers privately. Index is an immutable path/name catalogue;
    // every participating file is rescanned from captured overlay/current bytes.
    for symbol in active.iter().filter(|s| s.kind.is_class_like()) {
        progress.check()?;
        let mut queue: Vec<String> = symbol
            .extends
            .iter()
            .chain(&symbol.implements)
            .cloned()
            .collect();
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        while let Some(name) = queue.pop() {
            if stop() {
                progress.check()?;
                return Err(TaskError::Failed(
                    "Magento gutter capture time limit exceeded".into(),
                ));
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            if seen.len() > 128 {
                return Err(TaskError::Failed("Magento ancestor limit exceeded".into()));
            }
            let local = active
                .iter()
                .find(|s| s.kind.is_class_like() && s.fqn.eq_ignore_ascii_case(&name))
                .cloned();
            let owner = if local.is_none() {
                request
                    .index
                    .index
                    .class(&name, &request.index.plan.filter)
                    .map(|h| h.file.path.clone())
            } else {
                None
            };
            let declaration = if let Some(local) = local {
                Some(local)
            } else if let Some(path) = owner {
                if path.to_string_lossy().starts_with("phar://") {
                    continue;
                }
                if !php.contains_key(&path) {
                    if php.len() >= 128 {
                        return Err(TaskError::Failed(
                            "Magento PHP baseline limit exceeded".into(),
                        ));
                    }
                    let text = captured_source(request, &path)?;
                    bytes += text.len();
                    if bytes > 8 * 1024 * 1024 {
                        return Err(TaskError::Failed(
                            "Magento PHP baseline exceeds 8 MiB".into(),
                        ));
                    }
                    php.insert(path.clone(), text);
                }
                rustphp_index::php::scan(&php[&path])
                    .symbols
                    .into_iter()
                    .find(|s| s.kind.is_class_like() && s.fqn.eq_ignore_ascii_case(&name))
            } else {
                None
            };
            if let Some(declaration) = declaration {
                found.push(declaration.fqn);
                queue.extend(declaration.extends);
                queue.extend(declaration.implements);
            }
        }
        parents.insert(symbol.fqn.clone(), found);
    }
    let markers = if admitted {
        php_magento_ui::markers(&snapshot, &request.source, |class| {
            parents.get(class).cloned().unwrap_or_default()
        })
    } else {
        Vec::new()
    };
    // Original editor and every participating PHP header must remain stable during
    // capture. Full DI discovery is repeated on each action, not per frame/glyph.
    for (path, text) in &php {
        progress.check()?;
        if captured_source(request, path)?.as_ref() != text.as_ref() {
            return Err(TaskError::Failed(
                "Magento PHP source changed during capture".into(),
            ));
        }
    }
    if !snapshot.is_current(|path| {
        captured_source(request, path)
            .ok()
            .map(|text| text.to_string())
    }) {
        return Err(TaskError::Failed(
            "Magento DI source changed during capture".into(),
        ));
    }
    if before != admission(request)? {
        return Err(TaskError::Failed(
            "Magento metadata changed during capture".into(),
        ));
    }
    progress.check()?;
    Ok(ResultSet {
        snapshot,
        php,
        admission: before,
        markers,
    })
}
impl IdeApp {
    fn magento_gutter_request(&mut self) -> Option<Request> {
        if self.php_index.is_dumb()
            || self.project_safe_mode()
            || self.settings.power_save_mode
            || self.non_text_source_hidden()
        {
            return None;
        }
        let index = self.active?;
        let state = &self.tabs.get(index)?.state;
        if state.language != Language::Php
            || state.is_large_file()
            || state.doc.len() > TextSize::new(1024 * 1024)
        {
            return None;
        }
        let root = self.project.as_ref()?.root.clone();
        let path = state.path.clone()?;
        if !path.starts_with(&root) {
            return None;
        }
        let build = self.php_index.current_for(Some(&root))?;
        let buffers: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|t| {
                t.state
                    .path
                    .as_ref()
                    .filter(|p| relevant(p))
                    .map(|p| Buffer {
                        id: t.state.doc.identity(),
                        version: t.state.doc.version(),
                        path: p.clone(),
                    })
            })
            .collect();
        if buffers.len() > 64 {
            return None;
        }
        let document = state.doc.identity();
        let version = state.doc.version();
        let (_, settings) = self.cms_settings()?;
        if settings.magento.enabled == Some(false) {
            return None;
        }
        let key = Key {
            root,
            session: self.file_session,
            path,
            document,
            version,
            index: self.php_index.generation(),
            files: self.project_index.files.generation(),
            content: self.magento_gutter.content,
            settings,
            buffers,
        };
        if let Some(old) = self
            .magento_gutter
            .captured
            .as_ref()
            .filter(|r| r.key == key && Arc::ptr_eq(&r.index, &build))
        {
            return Some(old.clone());
        }
        let mut overlays = Vec::new();
        let mut bytes = 0;
        for b in &key.buffers {
            let tab = self.tabs.iter().find(|t| t.state.doc.identity() == b.id)?;
            if tab.state.is_large_file() || tab.state.doc.len() > TextSize::new(1024 * 1024) {
                return None;
            }
            let text = tab.state.doc.text();
            bytes += text.len();
            if bytes > 16 * 1024 * 1024 {
                return None;
            }
            overlays.push((b.path.clone(), text));
        }
        let source: Arc<str> = Arc::from(overlays.iter().find(|(p, _)| p == &key.path)?.1.as_str());
        let request = Request {
            key,
            index: build,
            source,
            overlays: Arc::from(overlays),
        };
        self.magento_gutter.captured = Some(request.clone());
        Some(request)
    }
    /// Root calls unconditionally, including while editor focus/project changes.
    /// This also drains cancelled workers before starting their queued replacement.
    pub(super) fn magento_gutter_tick(&mut self, ctx: &egui::Context) {
        let current = self.magento_gutter_request();
        self.magento_gutter.sync(current.as_ref());
        let result = self
            .magento_gutter
            .job
            .as_mut()
            .and_then(|j| j.handle.try_result());
        if let Some(result) = result {
            let job = self.magento_gutter.job.take().unwrap();
            if !job.handle.is_cancelled()
                && current.as_ref().is_some_and(|r| r.matches(&job.request))
            {
                match result {
                    Ok(result) => {
                        let result = Arc::new(result);
                        let equivalent = match &job.purpose {
                            Purpose::Publish => true,
                            Purpose::Popup { baseline, .. }
                            | Purpose::Navigate { baseline, .. } => result.same_evidence(baseline),
                        };
                        self.magento_gutter.published = Some((job.request.clone(), result.clone()));
                        if equivalent {
                            match job.purpose {
                                Purpose::Publish => {}
                                Purpose::Popup { offset, .. } => {
                                    if result.links(offset).is_some_and(|l| !l.is_empty()) {
                                        self.magento_gutter.popup = Some(Popup {
                                            request: job.request,
                                            result,
                                            offset,
                                        })
                                    }
                                }
                                Purpose::Navigate { offset, row, .. } => {
                                    if let Some(link) =
                                        result.links(offset).and_then(|links| links.get(row))
                                    {
                                        let location = link.location.clone();
                                        self.magento_gutter.popup = None;
                                        self.navigate_to(&location.path, location.range);
                                    }
                                }
                            }
                        } else {
                            self.magento_gutter.popup = None;
                            self.set_status(crate::i18n::tr_static(
                                "Magento DI metadata changed; markers refreshed",
                            ));
                        }
                    }
                    Err(TaskError::Cancelled) => {}
                    Err(error) => {
                        self.magento_gutter.published = None;
                        self.magento_gutter.unavailable = Some(job.request.clone());
                        self.magento_gutter.popup = None;
                        self.set_status(format!("Magento: {error}"));
                    }
                }
            }
            self.magento_gutter.start();
        }
        if self.magento_gutter.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40))
        }
        self.magento_gutter_popup(ctx);
    }
    pub(super) fn magento_gutter_intent(&mut self, index: usize, offset: TextSize) {
        if self.active != Some(index) {
            return;
        }
        let Some(current) = self.magento_gutter_request() else {
            self.magento_gutter.cancel();
            return;
        };
        let Some((request, result)) = self
            .magento_gutter
            .published
            .as_ref()
            .filter(|(r, _)| r.matches(&current))
            .cloned()
        else {
            return;
        };
        if result.links(offset).is_none() {
            return;
        }
        self.magento_gutter.popup = None;
        self.magento_gutter.schedule(
            request,
            Purpose::Popup {
                offset,
                baseline: result,
            },
        );
        self.set_status(crate::i18n::tr_static(
            "Refreshing Magento DI declarations…",
        ));
    }
    fn magento_gutter_popup(&mut self, ctx: &egui::Context) {
        let Some(popup) = self.magento_gutter.popup.as_ref() else {
            return;
        };
        let mut open = true;
        let mut selected = None;
        egui::Window::new(crate::i18n::tr_static("Magento DI declarations"))
            .id(egui::Id::new("magento_di_gutter"))
            .collapsible(false)
            .open(&mut open)
            .show_modeless(ctx, |ui| {
                ui.label(crate::i18n::tr_static(
                    "Static DI declarations; runtime interception is not inferred",
                ));
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        if let Some(links) = popup.result.links(popup.offset) {
                            for (row, link) in links.iter().enumerate() {
                                let kind = match &link.kind {
                                    di::Kind::Preference => crate::i18n::tr_static("Preference"),
                                    di::Kind::Plugin { .. } => crate::i18n::tr_static("Plugin"),
                                };
                                let area = if link.area.is_empty() {
                                    crate::i18n::tr_static("Global").to_string()
                                } else {
                                    link.area.clone()
                                };
                                let mut label = format!(
                                    "{kind}: {} → {} · {area}",
                                    link.subject, link.implementation
                                );
                                if let Some(module) = &link.module {
                                    label.push_str(&format!(" · {module}"))
                                }
                                if let di::Kind::Plugin {
                                    name,
                                    disabled,
                                    sort_order,
                                } = &link.kind
                                {
                                    label.push_str(&format!(" · {name}"));
                                    if *disabled {
                                        label.push_str(&format!(
                                            " · {}",
                                            crate::i18n::tr_static("Disabled")
                                        ))
                                    }
                                    if let Some(order) = sort_order {
                                        label.push_str(&format!(" · sortOrder={order}"))
                                    }
                                }
                                if !link.certain {
                                    label.push_str(&format!(
                                        " · {}",
                                        crate::i18n::tr_static("Declaration only")
                                    ))
                                }
                                let path = link
                                    .location
                                    .path
                                    .strip_prefix(&popup.request.key.root)
                                    .unwrap_or(&link.location.path);
                                let line = link.baseline
                                    [..usize::from(link.location.range.start())]
                                    .bytes()
                                    .filter(|b| *b == b'\n')
                                    .count()
                                    + 1;
                                if ui
                                    .selectable_label(false, label)
                                    .on_hover_text(format!("{}:{line}", path.display()))
                                    .clicked()
                                {
                                    selected = Some(row)
                                }
                            }
                        }
                    });
            });
        if !open {
            self.magento_gutter.popup = None;
            return;
        }
        if let Some(row) = selected {
            let Some(current) = self.magento_gutter_request() else {
                self.magento_gutter.cancel();
                return;
            };
            let Some(popup) = self.magento_gutter.popup.take() else {
                return;
            };
            if !popup.request.matches(&current) {
                return;
            }
            self.magento_gutter.schedule(
                current,
                Purpose::Navigate {
                    offset: popup.offset,
                    row,
                    baseline: popup.result,
                },
            );
            self.set_status(crate::i18n::tr_static(
                "Refreshing Magento DI declarations…",
            ));
        }
    }
}
#[cfg(test)]
#[path = "php_magento_gutter_tests.rs"]
mod tests;
