//! Async opt-in Composer usage inventory. Editor diagnostics only read this
//! cache; directory walks, package metadata and source parsing run on workers.
use super::*;
use rustphp_analysis::{inspections::infrastructure::Policy, php::composer::unused as analysis};
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Cached {
    manifest: String,
    diagnostics: Vec<rustphp_core::Diagnostic>,
}
static CACHE: OnceLock<Mutex<BTreeMap<PathBuf, Cached>>> = OnceLock::new();
static REVISION: AtomicU64 = AtomicU64::new(1);
fn cache() -> &'static Mutex<BTreeMap<PathBuf, Cached>> {
    CACHE.get_or_init(Mutex::default)
}
fn clear(root: &Path) {
    if let Ok(mut cache) = cache().lock() {
        if cache.remove(root).is_some() {
            REVISION.fetch_add(1, Ordering::Relaxed);
        }
    }
}
pub(super) fn revision(path: Option<&Path>) -> u64 {
    if path.is_some_and(|p| p.file_name().is_some_and(|n| n == "composer.json")) {
        REVISION.load(Ordering::Relaxed)
    } else {
        0
    }
}
pub(super) fn diagnostics(root: &Path, manifest: &str) -> Vec<rustphp_core::Diagnostic> {
    cache()
        .lock()
        .ok()
        .and_then(|cache| {
            cache
                .get(root)
                .filter(|c| c.manifest == manifest)
                .map(|c| c.diagnostics.clone())
        })
        .unwrap_or_default()
}
type Result = Option<(String, Vec<rustphp_core::Diagnostic>)>;
#[derive(Default)]
pub(super) struct State {
    root: Option<PathBuf>,
    key: Option<u64>,
    launched: Option<Instant>,
    job: Option<rustphp_core::TaskHandle<Result>>,
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
        if let Some(root) = &self.root {
            clear(root);
        }
    }
}

pub(super) fn poll(app: &mut IdeApp, ctx: &egui::Context) {
    let root = app.project.as_ref().map(|p| p.root.clone());
    let policy =
        Policy::from_settings(&app.settings.inspections.profiles, root.as_deref(), false).ok();
    let active = root.as_ref().is_some_and(|root| {
        !app.settings.power_save_mode
            && analysis::enabled(policy.as_ref(), root)
            && app
                .tabs
                .iter()
                .any(|t| t.state.path.as_deref() == Some(root.join("composer.json").as_path()))
    });
    let key = if active {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        root.hash(&mut hash);
        policy.hash(&mut hash);
        app.php_index.generation().hash(&mut hash);
        for tab in &app.tabs {
            tab.state.path.hash(&mut hash);
            tab.state.doc.identity().hash(&mut hash);
            tab.state.doc.version().hash(&mut hash);
        }
        Some(hash.finish())
    } else {
        None
    };
    let state = &mut app.composer_ui.unused;
    if state.root != root || state.key != key {
        if let Some(job) = state.job.take() {
            job.cancel();
        }
        if let Some(root) = &state.root {
            clear(root);
        }
        if let Some(root) = &root {
            clear(root);
        }
        state.root = root.clone();
        state.key = key;
        state.launched = None;
    }
    if !active {
        return;
    }
    if let Some(result) = state.job.as_mut().and_then(|job| job.try_result()) {
        state.job = None;
        state.launched = Some(Instant::now());
        if let Ok(Some((manifest, diagnostics))) = result {
            if let Some(root) = &root {
                if let Ok(mut cache) = cache().lock() {
                    if cache.len() >= 8 {
                        cache.clear();
                    }
                    cache.insert(
                        root.clone(),
                        Cached {
                            manifest,
                            diagnostics,
                        },
                    );
                    REVISION.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        ctx.request_repaint();
    }
    if state.job.is_some() {
        ctx.request_repaint_after(Duration::from_millis(100));
        return;
    }
    if state
        .launched
        .is_some_and(|when| when.elapsed() < Duration::from_secs(3))
    {
        ctx.request_repaint_after(Duration::from_millis(500));
        return;
    }
    let Some(root) = root else {
        return;
    };
    clear(&root);
    let mut overlays = BTreeMap::new();
    let mut bytes = 0;
    for tab in &app.tabs {
        if let Some(path) = tab.state.path.as_ref().filter(|path| {
            path.starts_with(&root)
                && (analysis::is_usage_path(path) || **path == root.join("composer.lock"))
        }) {
            let len = tab.state.doc.len();
            bytes += usize::from(len);
            if usize::from(len) > 2 * 1024 * 1024 || bytes > 32 * 1024 * 1024 {
                state.launched = Some(Instant::now());
                return;
            }
            overlays.insert(path.clone(), tab.state.doc.text());
        }
    }
    state.launched = Some(Instant::now());
    state.job = Some(
        rustphp_core::TaskManager::global()
            .task("Composer dependency usage")
            .hidden()
            .spawn(move |progress| {
                let result =
                    analysis::project_problems(&root, &overlays, policy.as_ref(), progress.token())
                        .map(|(manifest, problems)| {
                            (
                                manifest,
                                problems.into_iter().map(|p| p.diagnostic).collect(),
                            )
                        });
                progress.check()?;
                Ok(result)
            }),
    );
    ctx.request_repaint_after(Duration::from_millis(100));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app(root: &Path, manifest: &str) -> IdeApp {
        let mut app = IdeApp::new(Settings::default(), None);
        app.project = Some(Project {
            tree: ProjectTree::new(root.to_path_buf()),
            #[cfg(feature = "python")]
            analysis: Arc::new(Analysis::for_project(root)),
            root: root.to_path_buf(),
            run_configs: RunConfigStore::default(),
            interpreters: vec![],
            interpreter: None,
            interpreter_rx: None,
            git: None,
            git_refreshed: -100.0,
            git_branch: None,
        });
        let mut editor = EditorState::from_text(manifest, Language::Json);
        editor.path = Some(root.join("composer.json"));
        app.push_tab(editor);
        app.settings.inspections.profiles.ide[0].inspections.insert(
            analysis::ID.into(),
            rustphp_settings::inspection_profiles::Rule::default(),
        );
        app
    }
    fn put(root: &Path, manifest: &str) {
        cache().lock().unwrap().insert(
            root.to_path_buf(),
            Cached {
                manifest: manifest.into(),
                diagnostics: vec![rustphp_core::Diagnostic::new(
                    TextRange::empty(TextSize::from(0)),
                    rustphp_core::Severity::WeakWarning,
                    analysis::ID,
                    "No statically found usages; dynamic usage may remain",
                )],
            },
        );
    }
    #[test]
    fn synchronous_cache_requires_exact_project_and_manifest_and_never_walks() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let manifest = "{\"require\":{\"acme/lib\":\"*\"}}";
        put(root, manifest);
        assert_eq!(diagnostics(root, manifest).len(), 1);
        assert!(diagnostics(root, "{}").is_empty());
        assert!(diagnostics(&root.join("different"), manifest).is_empty());
        let before = revision(Some(&root.join("composer.json")));
        clear(root);
        assert_ne!(revision(Some(&root.join("composer.json"))), before);
        assert!(diagnostics(root, manifest).is_empty());
    }
    #[test]
    fn editor_policy_and_project_changes_clear_cached_results_before_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let manifest = "{}";
        std::fs::write(root.join("composer.json"), manifest).unwrap();
        let mut app = app(root, manifest);
        let ctx = egui::Context::default();
        poll(&mut app, &ctx);
        // Stabilize the launch key; an old publish must disappear immediately
        // when any editor or the effective profile changes.
        put(root, manifest);
        app.tabs[0].state.apply_text_edits(
            vec![(TextRange::empty(TextSize::from(1)), " ".into())],
            "Typing",
        );
        poll(&mut app, &ctx);
        assert!(diagnostics(root, manifest).is_empty());
        put(root, manifest);
        app.settings.inspections.profiles.ide[0]
            .inspections
            .get_mut(analysis::ID)
            .unwrap()
            .enabled = false;
        poll(&mut app, &ctx);
        assert!(diagnostics(root, manifest).is_empty());
        put(root, manifest);
        app.project = None;
        poll(&mut app, &ctx);
        assert!(diagnostics(root, manifest).is_empty());
    }
    #[test]
    fn power_save_retires_dependency_inventory_and_cached_findings() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::write(root.join("composer.json"), "{}").unwrap();
        let mut app = app(root, "{}");
        let ctx = egui::Context::default();
        poll(&mut app, &ctx);
        put(root, "{}");
        app.settings.power_save_mode = true;
        poll(&mut app, &ctx);
        assert!(app.composer_ui.unused.job.is_none());
        assert!(diagnostics(root, "{}").is_empty());
    }
    #[test]
    fn complete_background_inventory_publishes_manifest_diagnostics() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let manifest = "{\"require\":{\"acme/lib\":\"*\"}}";
        std::fs::create_dir_all(root.join("vendor/composer")).unwrap();
        std::fs::create_dir_all(root.join("vendor/acme/lib")).unwrap();
        std::fs::write(root.join("composer.json"), manifest).unwrap();
        let package = serde_json::json!({"name":"acme/lib","version":"1.0.0","autoload":{"psr-4":{"Unused\\":"src/"}}});
        std::fs::write(
            root.join("composer.lock"),
            serde_json::json!({"packages":[package],"packages-dev":[]}).to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join("vendor/composer/installed.json"),
            serde_json::json!({"packages":[package]}).to_string(),
        )
        .unwrap();
        std::fs::write(root.join("main.php"), "<?php echo 'project';").unwrap();
        let mut app = app(root, manifest);
        let ctx = egui::Context::default();
        let began = Instant::now();
        while diagnostics(root, manifest).is_empty() && began.elapsed() < Duration::from_secs(10) {
            poll(&mut app, &ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(diagnostics(root, manifest).len(), 1);
        let diagnostics = super::super::composer_json_diagnostics(manifest, Some(root), false);
        assert_eq!(
            diagnostics
                .iter()
                .filter(|d| d.code.as_str() == analysis::ID)
                .count(),
            1
        );
    }
}
