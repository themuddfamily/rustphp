//! Per-editor immutable native parameter facts. A private DB lazily freezes
//! only queried declaration files; no shared mutable semantic DB is retained.
use super::*;
use rustphp_analysis::php::injections::{resolve_parameter_languages, ParameterLanguages};
use rustphp_core::{CancellationToken, TaskHandle, TaskManager};
use rustphp_semantic::php::db::{IndexSource, MemorySource, PhpDb, PhpSource, SymbolScope};
use std::collections::{BTreeMap, HashMap};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
const MAX_FILE: usize = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 32 * 1024 * 1024;
const MAX_FILES: usize = 256;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Owner {
    root: Option<PathBuf>,
    generation: u64,
    epoch: u64,
    session: u64,
    trusted: bool,
    model_helpers: Option<rustphp_semantic::php::laravel::model_helpers::ModelHelperPolicy>,
    documents: Vec<(Option<PathBuf>, rustphp_text::DocumentId, u64)>,
    active: rustphp_text::DocumentId,
    rules: Vec<rustphp_settings::editor_pages::InjectionRule>,
    enabled: bool,
    disabled: Vec<String>,
}
impl Owner {
    fn capture(app: &IdeApp, index: usize) -> Self {
        let state = &app.tabs[index].state;
        Self {
            root: app.project.as_ref().map(|p| p.root.clone()),
            generation: app.php_index.generation(),
            epoch: app.fs_revision.load(Ordering::Acquire),
            session: app.file_session,
            trusted: !app.project_safe_mode(),
            model_helpers: app.php_cached_model_helper_policy(),
            documents: app
                .tabs
                .iter()
                .filter(|t| t.state.language == Language::Php)
                .map(|t| {
                    (
                        t.state.path.clone(),
                        t.state.doc.identity(),
                        t.state.doc.version(),
                    )
                })
                .collect(),
            active: state.doc.identity(),
            rules: state
                .preferences
                .injection_rules
                .iter()
                .take(128)
                .cloned()
                .collect(),
            enabled: state.preferences.injections_enabled,
            disabled: state.preferences.injections_disabled.clone(),
        }
    }
}
#[derive(Default)]
pub(super) struct PhpInjectionState {
    owner: Option<Owner>,
    job: Option<TaskHandle<Option<ParameterLanguages>>>,
    empty: Arc<ParameterLanguages>,
    due: Option<std::time::Instant>,
}
impl Drop for PhpInjectionState {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel();
        }
    }
}
#[derive(Clone)]
struct Baseline {
    path: PathBuf,
    canonical: PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    bytes: Arc<[u8]>,
}
impl Baseline {
    fn current(&self) -> bool {
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return false;
        };
        if meta.len() != self.len
            || meta.modified().ok() != self.modified
            || self.path.canonicalize_plain().ok().as_ref() != Some(&self.canonical)
        {
            return false;
        }
        use std::io::Read;
        let Ok(file) = std::fs::File::open(&self.path) else {
            return false;
        };
        let mut bytes = Vec::new();
        file.take(self.bytes.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .is_ok()
            && bytes.as_slice() == self.bytes.as_ref()
    }
}
struct FrozenSource {
    base: Arc<dyn PhpSource>,
    overlays: BTreeMap<PathBuf, Arc<str>>,
    declarations: MemorySource,
    texts: Mutex<HashMap<PathBuf, Option<Arc<str>>>>,
    lookups: Mutex<HashMap<(u8, String), Vec<PathBuf>>>,
    disk: Mutex<BTreeMap<PathBuf, Baseline>>,
    archives: Mutex<HashMap<PathBuf, Arc<rustphp_index::php::phar::PharArchive>>>,
    bytes: Mutex<usize>,
    unavailable: AtomicBool,
    token: CancellationToken,
}
impl FrozenSource {
    fn new(
        base: Arc<dyn PhpSource>,
        overlays: BTreeMap<PathBuf, Arc<str>>,
        token: CancellationToken,
    ) -> Self {
        let declarations = MemorySource::new();
        let total = overlays
            .values()
            .try_fold(0usize, |sum, text| sum.checked_add(text.len()));
        let unavailable = overlays.len() > MAX_FILES
            || total.is_none_or(|n| n > MAX_TOTAL)
            || overlays.values().any(|text| text.len() > MAX_FILE);
        if !unavailable {
            for (path, text) in &overlays {
                declarations.insert(path.clone(), text.as_ref());
            }
        }
        Self {
            base,
            overlays,
            declarations,
            texts: Mutex::new(HashMap::new()),
            lookups: Mutex::new(HashMap::new()),
            disk: Mutex::new(BTreeMap::new()),
            archives: Mutex::new(HashMap::new()),
            bytes: Mutex::new(total.unwrap_or(MAX_TOTAL)),
            unavailable: AtomicBool::new(unavailable),
            token,
        }
    }
    fn fail<T>(&self) -> Option<T> {
        self.unavailable.store(true, Ordering::Release);
        None
    }
    fn charge(&self, n: usize) -> Option<()> {
        let mut bytes = self.bytes.lock().ok()?;
        *bytes = bytes.checked_add(n)?;
        if *bytes > MAX_TOTAL {
            return self.fail();
        }
        Some(())
    }
    fn physical(&self, path: &Path) -> Option<Arc<[u8]>> {
        if self.token.is_cancelled() {
            return self.fail();
        }
        if let Some(existing) = self.disk.lock().ok()?.get(path) {
            return Some(existing.bytes.clone());
        }
        let before = std::fs::metadata(path).ok()?;
        if !before.is_file() {
            return self.fail();
        }
        let canonical = path.canonicalize_plain().ok()?;
        if before.len() > MAX_TOTAL as u64 {
            return self.fail();
        }
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(MAX_TOTAL as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        self.charge(bytes.len())?;
        let after = std::fs::metadata(path).ok()?;
        if before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
            || path.canonicalize_plain().ok().as_ref() != Some(&canonical)
        {
            return self.fail();
        }
        let bytes: Arc<[u8]> = Arc::from(bytes);
        let mut disk = self.disk.lock().ok()?;
        if disk.len() >= MAX_FILES {
            return self.fail();
        }
        disk.insert(
            path.into(),
            Baseline {
                path: path.into(),
                canonical,
                len: after.len(),
                modified: after.modified().ok(),
                bytes: bytes.clone(),
            },
        );
        Some(bytes)
    }
    fn capture_text(&self, path: &Path) -> Option<Arc<str>> {
        if let Some(text) = self.overlays.get(path) {
            return (text.len() <= MAX_FILE).then(|| text.clone());
        }
        let bytes = if let Some((archive_path, entry)) =
            rustphp_index::php::phar::split_phar_url(&path.to_string_lossy())
        {
            let archive = { self.archives.lock().ok()?.get(&archive_path).cloned() };
            let archive = if let Some(archive) = archive {
                archive
            } else {
                let raw = self.physical(&archive_path)?;
                let limits = rustphp_index::php::phar::PharReadLimits {
                    max_archive_bytes: MAX_TOTAL,
                    max_entry_bytes: MAX_FILE,
                    max_total_bytes: MAX_TOTAL as u64,
                    max_entries: 4096,
                    max_metadata_bytes: MAX_FILE,
                };
                let archive = Arc::new(
                    rustphp_index::php::phar::PharArchive::parse_with_limits(
                        &archive_path,
                        raw.to_vec(),
                        limits,
                    )
                    .ok()?,
                );
                if matches!(
                    archive.signature(),
                    rustphp_index::php::phar::PharSignature::Invalid(_)
                        | rustphp_index::php::phar::PharSignature::Unchecked(_)
                ) {
                    return self.fail();
                }
                self.archives
                    .lock()
                    .ok()?
                    .insert(archive_path, archive.clone());
                archive
            };
            archive.read(archive.entry(&entry)?).ok()?
        } else if self.base.reads_disk() {
            self.physical(path)?.as_ref().to_vec()
        } else {
            self.base.read(path)?.as_bytes().to_vec()
        };
        if bytes.len() > MAX_FILE {
            return self.fail();
        }
        self.charge(bytes.len())?;
        let text = std::str::from_utf8(&bytes).ok()?;
        Some(Arc::from(text))
    }
    fn query_paths(&self, name: &str, kind: u8) -> Vec<PathBuf> {
        let (base, memory) = match kind {
            0 => (
                self.base.class_files(name),
                self.declarations.class_files(name),
            ),
            1 => (
                self.base.function_files(name),
                self.declarations.function_files(name),
            ),
            _ => (
                self.base.constant_files(name),
                self.declarations.constant_files(name),
            ),
        };
        let mut paths = base
            .into_iter()
            .filter(|p| !self.overlays.contains_key(p) || memory.contains(p))
            .collect::<Vec<_>>();
        for path in memory {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        if paths.len() > MAX_FILES {
            self.unavailable.store(true, Ordering::Release);
            paths.truncate(MAX_FILES);
        }
        paths
    }
    fn paths(&self, name: &str, kind: u8) -> Vec<PathBuf> {
        let key = (kind, name.to_owned());
        if let Some(paths) = self
            .lookups
            .lock()
            .ok()
            .and_then(|cache| cache.get(&key).cloned())
        {
            return paths;
        }
        if self.lookups.lock().is_ok_and(|cache| cache.len() >= 4096) {
            self.unavailable.store(true, Ordering::Release);
            return Vec::new();
        }
        let paths = self.query_paths(name, kind);
        if let Ok(mut cache) = self.lookups.lock() {
            cache.insert(key, paths.clone());
        }
        paths
    }
    fn validate(&self) -> bool {
        !self.unavailable.load(Ordering::Acquire)
            && !self.token.is_cancelled()
            && self
                .disk
                .lock()
                .is_ok_and(|disk| disk.values().all(Baseline::current))
            && self.lookups.lock().is_ok_and(|lookups| {
                lookups
                    .iter()
                    .all(|((kind, name), paths)| self.query_paths(name, *kind) == *paths)
            })
            && (self.base.reads_disk()
                || self.texts.lock().is_ok_and(|texts| {
                    texts.iter().all(|(path, text)| {
                        self.overlays.contains_key(path) || self.base.read(path) == *text
                    })
                }))
    }
}
impl PhpSource for FrozenSource {
    fn origin(&self, path: &Path) -> Option<SymbolScope> {
        self.base.origin(path)
    }
    fn class_files(&self, name: &str) -> Vec<PathBuf> {
        self.paths(name, 0)
    }
    fn function_files(&self, name: &str) -> Vec<PathBuf> {
        self.paths(name, 1)
    }
    fn constant_files(&self, name: &str) -> Vec<PathBuf> {
        self.paths(name, 2)
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        if self.token.is_cancelled() {
            return None;
        }
        if let Some(text) = self.texts.lock().ok()?.get(path) {
            return text.clone();
        }
        let text = self.capture_text(path);
        if text.is_none() {
            self.unavailable.store(true, Ordering::Release);
        }
        let mut cache = self.texts.lock().ok()?;
        if cache.len() >= MAX_FILES {
            return self.fail();
        }
        cache.insert(path.into(), text.clone());
        text
    }
}
impl IdeApp {
    pub(super) fn php_language_injections_pending(&self) -> bool {
        self.php_language_injections.due.is_some() || self.php_language_injections.job.is_some()
    }
    pub(super) fn poll_php_language_injections(&mut self) {
        let model_helpers = self.php_model_helper_policy();
        let active = self.active.filter(|i| {
            self.tabs[*i].state.language == Language::Php && !self.tabs[*i].state.is_large_file()
        });
        let owner = active.map(|i| Owner::capture(self, i));
        if self.php_language_injections.owner != owner {
            if let Some(job) = self.php_language_injections.job.take() {
                job.cancel();
            }
            self.php_language_injections.owner = owner.clone();
            let empty = self.php_language_injections.empty.clone();
            for tab in &mut self.tabs {
                tab.state.set_php_parameter_languages(empty.clone());
            }
            self.php_language_injections.due = active
                .filter(|_| owner.as_ref().is_some_and(|o| o.enabled))
                .map(|_| std::time::Instant::now() + std::time::Duration::from_millis(150));
        }
        if let Some(i) = active.filter(|_| {
            self.php_language_injections.job.is_none()
                && self
                    .php_language_injections
                    .due
                    .is_some_and(|due| std::time::Instant::now() >= due)
        }) {
            self.php_language_injections.due = None;
            let mut size = 0usize;
            let mut count = 0usize;
            for tab in self
                .tabs
                .iter()
                .filter(|tab| tab.state.language == Language::Php)
            {
                count += 1;
                let len = usize::from(tab.state.doc.len());
                size = size.saturating_add(len);
                if len > MAX_FILE || size > MAX_TOTAL || count > MAX_FILES {
                    return;
                }
            }
            let root = self.project.as_ref().map(|p| p.root.clone());
            let base: Arc<dyn PhpSource> = self
                .php_index
                .current_for(root.as_deref())
                .map(|index| {
                    let filter = index.plan.filter.clone();
                    Arc::new(IndexSource { index, filter }) as Arc<dyn PhpSource>
                })
                .unwrap_or_else(|| Arc::new(MemorySource::new()));
            let path = self.tabs[i].state.path.clone().unwrap_or_else(|| {
                self.project_root().join(format!(
                    ".rustphp/untitled-injection-{:?}.php",
                    self.tabs[i].state.doc.identity()
                ))
            });
            let source: Arc<str> = Arc::from(self.tabs[i].state.doc.text());
            let mut overlays: BTreeMap<PathBuf, Arc<str>> = BTreeMap::new();
            for tab in self
                .tabs
                .iter()
                .filter(|tab| tab.state.language == Language::Php)
            {
                let Some(path) = tab.state.path.clone() else {
                    continue;
                };
                let text: Arc<str> = Arc::from(tab.state.doc.text());
                if overlays.get(&path).is_some_and(|prior| prior != &text) {
                    return;
                }
                overlays.insert(path, text);
            }
            overlays.insert(path.clone(), source.clone());
            self.php_language_injections.job = Some(
                TaskManager::global()
                    .task(crate::i18n::tr_static("PHP language injection context"))
                    .spawn(move |progress| {
                        progress.check()?;
                        let frozen =
                            Arc::new(FrozenSource::new(base, overlays, progress.token().clone()));
                        let db = PhpDb::new(frozen.clone());
                        db.set_model_helper_policy(model_helpers);
                        let facts =
                            resolve_parameter_languages(&db, &path, &source, progress.token());
                        progress.check()?;
                        Ok(frozen.validate().then_some(facts))
                    }),
            );
        }
        let result = self
            .php_language_injections
            .job
            .as_mut()
            .and_then(TaskHandle::try_result);
        if let Some(result) = result {
            self.php_language_injections.job = None;
            if let (Some(i), Ok(Some(facts))) = (active, result) {
                if self.php_language_injections.owner.as_ref() == Some(&Owner::capture(self, i)) {
                    self.tabs[i]
                        .state
                        .set_php_parameter_languages(Arc::new(facts));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn memory() -> Arc<MemorySource> {
        Arc::new(MemorySource::new())
    }
    #[test]
    fn private_source_keeps_unsaved_callee_text_and_detects_changed_base_before_publication() {
        let base = memory();
        let caller = r#"<?php \Api\run('payload');"#;
        let expand = rustphp_index::php::stubs::expand_stub_names;
        let original =
            expand(r#"<?php namespace Api; function run(#[\@STUBNS@\Language('SQL')] $body) {}"#);
        let changed =
            expand(r#"<?php namespace Api; function run(#[\@STUBNS@\Language('JSON')] $body) {}"#);
        let (original, changed) = (original.as_str(), changed.as_str());
        base.insert("/project/caller.php", caller);
        base.insert("/project/api.php", original);
        let frozen = Arc::new(FrozenSource::new(
            base.clone(),
            BTreeMap::new(),
            CancellationToken::new(),
        ));
        let db = PhpDb::new(frozen.clone());
        let facts = resolve_parameter_languages(
            &db,
            Path::new("/project/caller.php"),
            caller,
            &CancellationToken::new(),
        );
        assert!(facts.languages.values().any(|value| value == "sql"));
        assert!(frozen.validate());
        base.insert("/project/api.php", changed);
        assert_eq!(
            frozen.read(Path::new("/project/api.php")).as_deref(),
            Some(original)
        );
        assert!(!frozen.validate());
        let overlays = BTreeMap::from([(
            PathBuf::from("/project/api.php"),
            Arc::<str>::from(original),
        )]);
        let frozen = Arc::new(FrozenSource::new(base, overlays, CancellationToken::new()));
        let db = PhpDb::new(frozen.clone());
        assert!(resolve_parameter_languages(
            &db,
            Path::new("/project/caller.php"),
            caller,
            &CancellationToken::new()
        )
        .languages
        .values()
        .any(|value| value == "sql"));
        assert!(frozen.validate());
    }
    #[test]
    fn disappearing_disk_dependency_or_cancelled_job_never_certifies_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api.php");
        std::fs::write(&path, "<?php function api() {}").unwrap();
        struct Disk;
        impl PhpSource for Disk {
            fn class_files(&self, _: &str) -> Vec<PathBuf> {
                Vec::new()
            }
            fn function_files(&self, _: &str) -> Vec<PathBuf> {
                Vec::new()
            }
            fn constant_files(&self, _: &str) -> Vec<PathBuf> {
                Vec::new()
            }
            fn reads_disk(&self) -> bool {
                true
            }
            fn read(&self, _: &Path) -> Option<Arc<str>> {
                None
            }
        }
        let token = CancellationToken::new();
        let frozen = FrozenSource::new(Arc::new(Disk), BTreeMap::new(), token.clone());
        assert!(frozen.read(&path).is_some());
        assert!(frozen.validate());
        std::fs::remove_file(&path).unwrap();
        assert!(!frozen.validate());
        token.cancel();
        assert!(frozen.read(&path).is_none());
        assert!(!frozen.validate());
    }
    #[test]
    fn owner_rejects_overlay_settings_project_and_watcher_changes_without_shared_db_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("caller.php");
        std::fs::write(&path, "<?php echo 'payload';").unwrap();
        let mut app = IdeApp::new(Settings::default(), Some(dir.path().to_path_buf()));
        app.open_file(&path);
        let i = app.active.unwrap();
        let owner = Owner::capture(&app, i);
        app.tabs[i].state.preferences.injections_enabled = false;
        assert_ne!(owner, Owner::capture(&app, i));
        app.tabs[i].state.preferences.injections_enabled = true;
        app.fs_revision.fetch_add(1, Ordering::AcqRel);
        assert_ne!(owner, Owner::capture(&app, i));
        let owner = Owner::capture(&app, i);
        app.tabs[i].state.path = Some(dir.path().join("renamed.php"));
        assert_ne!(owner, Owner::capture(&app, i));
    }
}
