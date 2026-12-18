//! Native PHP inspections in the editor: the active PHP editor is inspected
//! in the background after a typing pause (with the project's PHP index and
//! runtime stubs as the semantic model's source), and the problems become
//! its annotations, Problems rows and Alt+Enter quick-fixes. Parser errors
//! come along as syntax diagnostics.

use super::*;
use rustphp_analysis::inspections::{infrastructure::Policy, Problem};
use rustphp_semantic::php::{PhpDb, PhpSource};

/// Declarations from the current PHP index build (no copy of the index).
struct BuildSource(Arc<crate::php_index::PhpIndexBuild>);

impl PhpSource for BuildSource {
    fn language_level(&self) -> Option<(u8, u8)> {
        self.0.plan.filter.language_level
    }
    fn namespace_files(
        &self,
        namespace: &str,
    ) -> Option<rustphp_semantic::php::db::NamespaceFiles> {
        Some(rustphp_semantic::php::db::NamespaceFiles {
            files: self
                .0
                .index
                .namespace_files(namespace, &self.0.plan.filter)
                .into_iter()
                .map(|file| file.path.clone())
                .collect(),
            complete: true,
        })
    }
    fn origin(&self, path: &Path) -> Option<rustphp_semantic::php::db::SymbolScope> {
        use rustphp_index::php::PhpOrigin;
        use rustphp_semantic::php::db::SymbolScope;
        self.0.index.file(path).map(|file| match file.origin {
            PhpOrigin::Project => SymbolScope::Project,
            PhpOrigin::Stub(_) => SymbolScope::Runtime,
            _ => SymbolScope::Library,
        })
    }

    fn class_files(&self, fqn: &str) -> Vec<PathBuf> {
        let build = &self.0;
        build
            .index
            .classes(fqn, &build.plan.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn function_files(&self, fqn: &str) -> Vec<PathBuf> {
        let build = &self.0;
        build
            .index
            .functions(fqn, &build.plan.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn constant_files(&self, fqn: &str) -> Vec<PathBuf> {
        let build = &self.0;
        build
            .index
            .constants(fqn, &build.plan.filter)
            .iter()
            .map(|h| h.file.path.clone())
            .collect()
    }
    fn read(&self, path: &Path) -> Option<Arc<str>> {
        if crate::archive_path::is_phar_url(path) {
            return crate::archive_path::read_entry(path).ok().map(Arc::from);
        }
        std::fs::read_to_string(path).ok().map(Arc::from)
    }
    fn meta_files(&self) -> Vec<PathBuf> {
        self.0
            .index
            .files()
            .iter()
            .map(|f| &f.path)
            .filter(|p| rustphp_semantic::php::meta::is_meta_file(p))
            .cloned()
            .collect()
    }
}

/// Problems and spelling typos of one document version.
type Found = (Vec<Problem>, Vec<rustphp_spell::Typo>);
type Job = (
    PathBuf,
    rustphp_text::DocumentId,
    u64,
    // The PHP index generation inspected against (`None`: no index yet).
    Option<u64>,
    u64, // Trace identity of this exact worker, shared with its cancellation event.
    rustphp_core::TaskHandle<Found>,
);

#[cfg(test)]
mod trust_tests {
    use super::*;

    #[test]
    fn an_edited_php_document_cancels_its_obsolete_worker_before_the_reparse_delay() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let path = root.join("source.php");
        std::fs::write(&path, "<?php $value = 1;\n").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.open_file(&path);
        let index = app.active.unwrap();
        // Warm root/framework/config snapshots before installing the old worker.
        // The typing debounce prevents admission of a replacement worker.
        let now = 100.0;
        app.last_edit_time = now;
        app.php_inspections_tick(index, now, None);
        let document = app.tabs[index].state.doc.identity();
        let version = app.tabs[index].state.doc.version();
        let handle = rustphp_core::TaskManager::global()
            .task("obsolete PHP inspection fixture")
            .hidden()
            .spawn(|progress| {
                // Running until cancelled: the obsolete worker is mid-run.
                while !progress.token().is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Ok((Vec::new(), Vec::new()))
            });
        let token = handle.token().clone();
        app.php_inspections.job = Some((path, document, version + 1, None, 77, handle));
        crate::performance_trace::take_recorded();
        app.php_inspections_tick(index, now, None);
        assert!(
            token.is_cancelled(),
            "obsolete work must be cancelled during the debounce"
        );
        assert!(
            app.php_inspections.job.is_none(),
            "typing must not admit a replacement yet"
        );
        assert!(crate::performance_trace::take_recorded()
            .iter()
            .any(|(kind, data)| {
                kind == "analysis_cancel" && data["id"] == 77 && data["language"] == "php"
            }));
    }

    #[test]
    fn same_frame_cancellation_requires_an_edit_to_the_inspected_document() {
        let doc = rustphp_text::Document::new("<?php");
        let other = rustphp_text::Document::new("<?php");
        let handle = rustphp_core::TaskManager::global()
            .task("PHP inspection edit fixture")
            .hidden()
            .spawn(|progress| {
                while !progress.token().is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Ok((Vec::new(), Vec::new()))
            });
        let token = handle.token().clone();
        let mut inspections = PhpInspections {
            job: Some((
                "test.php".into(),
                doc.identity(),
                doc.version(),
                None,
                79,
                handle,
            )),
            ..Default::default()
        };
        inspections.cancel_if_edited(&doc);
        assert!(!token.is_cancelled());
        inspections.job.as_mut().unwrap().2 += 1;
        inspections.cancel_if_edited(&other);
        assert!(!token.is_cancelled());
        inspections.cancel_if_edited(&doc);
        assert!(token.is_cancelled());
        assert!(!inspections.busy());
    }

    /// An obsolete worker that already ended (the edit arrived in the same
    /// frame as its result) is discarded, not cancelled: no cancellation
    /// event claims to have interrupted it.
    #[test]
    fn an_obsolete_worker_that_already_ended_is_discarded_without_a_cancellation() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let path = root.join("source.php");
        std::fs::write(&path, "<?php $value = 1;\n").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.open_file(&path);
        let index = app.active.unwrap();
        let now = 100.0;
        app.last_edit_time = now;
        app.php_inspections_tick(index, now, None);
        let document = app.tabs[index].state.doc.identity();
        let version = app.tabs[index].state.doc.version();
        let handle = rustphp_core::TaskManager::global()
            .task("finished PHP inspection fixture")
            .hidden()
            .spawn(|_| Ok((Vec::new(), Vec::new())));
        let ready = handle.token().clone();
        // The task leaves the running list after its result is sent: ready,
        // not yet collected.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while rustphp_core::TaskManager::global().is_running(handle.id()) {
            assert!(
                std::time::Instant::now() < deadline,
                "the fixture task never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        app.php_inspections.job = Some((path, document, version + 1, None, 78, handle));
        crate::performance_trace::take_recorded();
        app.php_inspections_tick(index, now, None);
        assert!(app.php_inspections.job.is_none());
        assert!(!ready.is_cancelled(), "finished work is not cancelled");
        assert!(!crate::performance_trace::take_recorded()
            .iter()
            .any(|(kind, data)| kind == "analysis_cancel" && data["id"] == 78));
    }

    /// A completion lookup being computed has the CPU first: the current
    /// document's running inspection is cancelled and none starts until the
    /// lookup is in; then inspection resumes.
    #[test]
    fn a_pending_completion_pauses_php_inspections() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let path = root.join("source.php");
        std::fs::write(&path, "<?php $value = 1;\n").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.open_file(&path);
        let index = app.active.unwrap();
        app.last_edit_time = 0.0;
        app.php_native.set_completion_pending_for_tests(true);
        app.php_inspections_tick(index, 100.0, None);
        assert!(
            !app.php_inspections.busy(),
            "no inspection starts during a lookup"
        );
        let document = app.tabs[index].state.doc.identity();
        let version = app.tabs[index].state.doc.version();
        let handle = rustphp_core::TaskManager::global()
            .task("running PHP inspection fixture")
            .hidden()
            .spawn(|progress| {
                while !progress.token().is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Ok((Vec::new(), Vec::new()))
            });
        let token = handle.token().clone();
        let generation = app.php_inspections_generation_for_tests();
        app.php_inspections.job = Some((path, document, version, generation, 79, handle));
        app.php_inspections_tick(index, 100.0, None);
        assert!(
            token.is_cancelled(),
            "the running inspection yields to the lookup"
        );
        assert!(!app.php_inspections.busy());
        app.php_native.set_completion_pending_for_tests(false);
        app.php_inspections_tick(index, 100.0, None);
        assert!(
            app.php_inspections.busy(),
            "inspection resumes after the lookup"
        );
    }

    #[test]
    fn revoking_trust_discards_metadata_findings_before_the_next_php_inspection() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize_plain().unwrap();
        let path = root.join("source.php");
        std::fs::write(&path, "<?php $value = 1;\n").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.open_file(&path);
        let index = app.active.unwrap();
        let version = app.tabs[index].state.doc.version();
        app.tabs[index].state.set_prose_diagnostics(
            vec![rustphp_core::Diagnostic::warning(
                TextRange::empty(0.into()),
                "metadata-test",
                "trusted metadata",
            )],
            Vec::new(),
        );
        assert!(app.tabs[index]
            .state
            .diagnostics()
            .iter()
            .any(|d| d.code == "metadata-test"));
        app.php_inspections.shown = Some((path, version, Some(1)));
        app.settings.trusted_projects.clear();
        app.refresh_project_trust();
        assert!(app.safe_mode);
        assert!(app.php_inspections.shown.is_none());
        assert!(!app.tabs[index]
            .state
            .diagnostics()
            .iter()
            .any(|d| d.code == "metadata-test"));
    }
}

#[derive(Clone)]
pub(super) struct CrossFileIntention {
    title: String,
    path: PathBuf,
    edits: Vec<(TextRange, String)>,
}

#[derive(Default)]
pub(super) struct PhpInspections {
    scope_root: Option<PathBuf>,
    blade_dependencies: u64,
    /// The semantic database for one PHP index generation.
    db: Option<(u64, Arc<PhpDb>)>,
    job: Option<Job>,
    /// The (file, document version, index generation) shown in the editor:
    /// a newer index re-inspects an unchanged document.
    shown: Option<(PathBuf, u64, Option<u64>)>,
    structural_key: Vec<u8>,
    structural_stamp: Option<(std::time::SystemTime, u64)>,
    /// Language level and Composer facts for one index generation.
    options: Option<(u64, Arc<rustphp_analysis::php::Options>)>,
    /// Intentions that create a file, by title (from the last Alt+Enter).
    pub(super) new_files: Vec<(String, PathBuf, String)>,
    /// Intentions that edit another file (create a member there), by title.
    pub(super) other_files: Vec<CrossFileIntention>,
    /// The import candidates folded into one "Import class '…'…" chooser
    /// entry (from the last Alt+Enter); applied from the choice popup.
    pub(super) import_choices: Vec<QuickFix>,
}

/// The chooser entry replacing several `Import class 'A\X'` candidates of
/// one short name: `(remaining fixes, folded candidates)`. With fewer than
/// two plain candidates nothing is folded.
pub(super) fn fold_import_choices(fixes: Vec<QuickFix>) -> (Vec<QuickFix>, Vec<QuickFix>) {
    let is_import = |title: &str| title.starts_with("Import class '") && title.ends_with('\'');
    let is_plain = |title: &str| is_import(title) && !title.contains("' as '");
    let short_of = |title: &str| -> String {
        title
            .trim_start_matches("Import class '")
            .split('\'')
            .next()
            .unwrap_or_default()
            .rsplit('\\')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    let plain = fixes.iter().filter(|fix| is_plain(&fix.title)).count();
    if plain < 2 {
        return (fixes, Vec::new());
    }
    let short = fixes
        .iter()
        .find(|fix| is_plain(&fix.title))
        .map(|fix| short_of(&fix.title))
        .unwrap_or_default();
    let mut remaining = Vec::new();
    let mut folded = Vec::new();
    let mut inserted = false;
    for fix in fixes {
        if is_import(&fix.title) {
            if !inserted {
                remaining.push(QuickFix {
                    title: format!("Import class '{short}'…"),
                    edits: Vec::new(),
                });
                inserted = true;
            }
            folded.push(fix);
        } else {
            remaining.push(fix);
        }
    }
    (remaining, folded)
}

impl PhpInspections {
    /// An inspection worker runs (or its result waits to be collected).
    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn cancel_if_edited(&mut self, doc: &rustphp_text::Document) {
        if self.job.as_ref().is_some_and(|(_, id, version, _, _, _)| {
            *id == doc.identity() && *version != doc.version()
        }) {
            self.cancel_pending();
        }
    }

    /// Stops the worker in flight. A worker that already ended (its result
    /// not yet collected) is not cancelled: its result is discarded, and no
    /// cancellation is recorded for work that was not interrupted.
    pub(super) fn cancel_pending(&mut self) {
        if let Some((_, _, _, _, measurement, mut handle)) = self.job.take() {
            if handle.try_result().is_some() {
                return;
            }
            crate::performance_trace::event(
                "analysis_cancel",
                serde_json::json!({"id": measurement, "language": "php"}),
            );
            handle.cancel();
        }
    }

    pub(super) fn reset_framework_snapshot(&mut self) {
        self.db = None;
        self.shown = None;
        self.cancel_pending();
    }
}

/// Inspects `path` (the overlay text is set by the caller) with parser errors.
/// `explicit`: an inspection run by name keeps its problems even when it
/// is off by default.
pub(super) fn inspect_php(
    db: &PhpDb,
    path: &Path,
    policy: Option<&Policy>,
    explicit: &str,
    options: &rustphp_analysis::php::Options,
) -> Vec<Problem> {
    let mut problems: Vec<Problem> = db
        .parse(path)
        .map(|parse| {
            parse
                .errors()
                .iter()
                .map(|d| Problem {
                    diagnostic: rustphp_core::Diagnostic::new(
                        d.range,
                        d.severity,
                        "syntax",
                        d.message.clone(),
                    ),
                    fixes: Vec::new(),
                })
                .collect()
        })
        .unwrap_or_default();
    problems.extend(rustphp_analysis::php::inspect_with(db, path, options));
    let rules =
        rustphp_search::structural::load_library(&super::structural_ui::structural_library_path())
            .unwrap_or_default();
    problems.extend(rustphp_analysis::php_structural::inspect(
        db,
        path,
        &rules,
        options.cancellation.as_ref(),
    ));
    match policy {
        Some(policy) => {
            // Opt-in inspections run only when the profile mentions them.
            problems.retain(|p| {
                rustphp_analysis::php::registry::enabled_by_default(&p.diagnostic.code)
                    || p.diagnostic.code == explicit
                    || policy.rule(&p.diagnostic.code).is_some()
            });
            policy.apply(path, &mut problems);
        }
        None => problems.retain(|p| {
            rustphp_analysis::php::registry::enabled_by_default(&p.diagnostic.code)
                || p.diagnostic.code == explicit
        }),
    }
    problems
}

impl IdeApp {
    /// The PHP semantic database over the current PHP index (None while the
    /// first index is being built).
    pub(super) fn php_index_db(&mut self) -> Option<Arc<PhpDb>> {
        self.sync_eloquent_cached_schema();
        self.sync_symfony_semantic_snapshot();
        let model_helpers = self.php_model_helper_policy();
        let build = self.php_index.current()?;
        let trusted = !self.project_safe_mode();
        let generation = self.php_index.generation() * 2 + u64::from(trusted);
        if let Some((cached, db)) = &self.php_inspections.db {
            if *cached == generation {
                db.set_model_helper_policy(model_helpers);
                return Some(db.clone());
            }
        }
        let source: Arc<dyn PhpSource> = Arc::new(BuildSource(build));
        let source: Arc<dyn PhpSource> = if trusted {
            source
        } else {
            Arc::new(rustphp_semantic::php::WithoutMeta(source))
        };
        crate::performance_trace::phase("before_index_db");
        let db = Arc::new(PhpDb::new(source));
        db.set_model_helper_policy(model_helpers);
        for extension in self.php_framework_extensions() {
            db.add_extension(extension);
        }
        crate::performance_trace::phase("index_db_extensions");
        if let Some((_, previous)) = self.php_inspections.db.replace((generation, db.clone())) {
            // The open buffers' parses and models depend on their text only:
            // a new index generation keeps them instead of parsing every
            // unsaved editor again inside this frame. The active editor has
            // an overlay whether it is saved or not, and gets its current
            // text set by the caller; a saved background editor is read
            // from the disk again (it may be what changed).
            let active = self.active;
            let open: std::collections::HashSet<&Path> = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(i, tab)| {
                    tab.state.language == Language::Php
                        && (tab.has_unsaved_changes() || active == Some(*i))
                })
                .filter_map(|(_, tab)| tab.state.path.as_deref())
                .collect();
            db.adopt_overlays_where(&previous, |path| open.contains(path));
            // Its caches are large: freed off the UI thread.
            crate::deferred_drop::drop_in_background(previous);
        }
        crate::performance_trace::phase("index_db_adopt");
        Some(db)
    }

    /// The project's language level and `composer.json` facts.
    pub(super) fn php_options(&mut self) -> Arc<rustphp_analysis::php::Options> {
        let generation = self.php_index.generation();
        if let Some((cached, options)) = &self.php_inspections.options {
            if *cached == generation
                && options.throws_depth
                    == Some(
                        self.settings
                            .inspections
                            .php_doc_throws_depth
                            .min(rustphp_settings::MAX_PHPDOC_THROWS_DEPTH),
                    )
                && options.unchecked_exceptions.as_ref()
                    == Some(&self.settings.inspections.php_unchecked_exceptions)
            {
                return options.clone();
            }
        }
        let root = self.project.as_ref().map(|p| p.root.clone());
        let mut options = match &root {
            Some(root) => {
                let settings =
                    rustphp_project::php::project_settings::PhpProjectSettings::load(root);
                let (major, minor) = settings.effective_level(root).version();
                rustphp_analysis::php::Options {
                    level: Some((major as u8, minor as u8)),
                    composer: rustphp_analysis::php::composer::ComposerFacts::load(root)
                        .map(Arc::new),
                    root_prefixes: self
                        .project
                        .as_ref()
                        .map(|p| {
                            p.tree
                                .model()
                                .package_prefixes
                                .iter()
                                .map(|(dir, prefix)| (prefix.clone(), dir.clone()))
                                .collect()
                        })
                        .unwrap_or_default(),
                    ..Default::default()
                }
            }
            None => Default::default(),
        };
        options.throws_depth = Some(
            self.settings
                .inspections
                .php_doc_throws_depth
                .min(rustphp_settings::MAX_PHPDOC_THROWS_DEPTH),
        );
        options.unchecked_exceptions =
            Some(self.settings.inspections.php_unchecked_exceptions.clone());
        let options = Arc::new(options);
        self.php_inspections.options = Some((generation, options.clone()));
        options
    }

    /// Forgets the cached options and re-inspects open PHP editors (after a
    /// language level or `composer.json` change).
    pub(super) fn php_options_changed(&mut self) {
        self.php_inspections.options = None;
        self.php_inspections.shown = None;
        for tab in &mut self.tabs {
            if matches!(tab.state.language, Language::Php | Language::Blade) {
                tab.state.semantic_version = None;
            }
        }
    }

    /// Invalidate trusted metadata-derived inspection results on revocation.
    pub(super) fn cancel_php_inspections_on_trust_loss(&mut self) {
        self.php_inspections.cancel_pending();
        self.php_inspections.db = None;
        self.php_inspections.shown = None;
        self.php_inspections.new_files.clear();
        self.php_inspections.other_files.clear();
        for tab in &mut self.tabs {
            if tab.state.language == Language::Php {
                tab.state.semantic_version = None;
                tab.state.set_prose_diagnostics(Vec::new(), Vec::new());
            }
        }
    }

    pub(super) fn php_policy(&self) -> Option<Policy> {
        Policy::from_settings(
            &self.settings.inspections.profiles,
            self.project.as_ref().map(|p| p.root.as_path()),
            false,
        )
        .ok()
    }

    /// The index generation a PHP (not Blade) inspection runs against now.
    #[cfg(test)]
    pub(super) fn php_inspections_generation_for_tests(&self) -> Option<u64> {
        (self.settings.php_language_server.native_inspections && self.php_index.current().is_some())
            .then(|| self.php_index.generation() * 2 + u64::from(!self.project_safe_mode()))
    }

    /// Per frame (from `sync_analysis`): inspects the active PHP editor `i`
    /// (spelling too, with `dictionary`).
    pub(super) fn php_inspections_tick(
        &mut self,
        i: usize,
        now: f64,
        dictionary: Option<Arc<rustphp_spell::Dictionary>>,
    ) {
        self.sync_symfony_semantic_snapshot();
        self.sync_eloquent_cached_schema();
        let blade_custom = if self
            .tabs
            .get(i)
            .is_some_and(|tab| tab.state.language == Language::Blade)
        {
            let custom = rustphp_project::php::blade::BladeSettings::load(&self.project_root())
                .custom_directives;
            self.tabs[i].state.set_blade_directives(custom.clone());
            custom
        } else {
            Vec::new()
        };
        let library_path = super::structural_ui::structural_library_path();
        let stamp = std::fs::metadata(&library_path).ok().and_then(|metadata| {
            metadata
                .modified()
                .ok()
                .map(|modified| (modified, metadata.len()))
        });
        if stamp != self.php_inspections.structural_stamp {
            self.php_inspections.structural_stamp = stamp;
            let rules = rustphp_search::structural::load_library(&library_path).unwrap_or_default();
            let structural_key = rustphp_search::structural::library_key(&rules);
            if structural_key != self.php_inspections.structural_key {
                self.php_inspections.structural_key = structural_key;
                self.php_inspections.shown = None;
                self.php_inspections.cancel_pending();
            }
        }
        let scope_root = self.project.as_ref().map(|project| project.root.clone());
        if self.php_inspections.scope_root != scope_root {
            self.php_inspections.cancel_pending();
            self.php_inspections.shown = None;
            self.php_inspections.db = None;
            self.php_inspections.options = None;
            self.php_inspections.scope_root = scope_root;
        }
        let Some(tab) = self.tabs.get(i) else { return };
        let blade = tab.state.language == Language::Blade;
        let native = self.settings.php_language_server.native_inspections || blade;
        if blade {
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            for tab in &self.tabs {
                if tab.state.language == Language::Php {
                    tab.state.path.hash(&mut hash);
                    tab.state.doc.version().hash(&mut hash);
                    tab.state.doc.identity().hash(&mut hash);
                }
            }
            blade_custom.hash(&mut hash);
            let dependencies = hash.finish();
            if self.php_inspections.blade_dependencies != dependencies {
                self.php_inspections.blade_dependencies = dependencies;
                self.php_inspections.shown = None;
                self.php_inspections.cancel_pending();
            }
        }
        let tab = &self.tabs[i];
        let Some(path) = tab.state.path.clone() else {
            return;
        };
        if tab.state.is_large_file()
            || !matches!(tab.state.language, Language::Php | Language::Blade)
        {
            return;
        }
        let version = tab.state.doc.version();
        let document = tab.state.doc.identity();
        let generation = (native && self.php_index.current().is_some())
            .then(|| self.php_index.generation() * 2 + u64::from(!self.project_safe_mode()));
        let superseded = self.php_inspections.job.as_ref().is_some_and(
            |(job_path, job_document, job_version, job_generation, _, _)| {
                *job_path != path
                    || *job_document != document
                    || *job_version != version
                    || *job_generation != generation
            },
        );
        if superseded {
            self.php_inspections.cancel_pending();
        }
        if let Some((job_path, job_document, job_version, job_generation, _, handle)) =
            self.php_inspections.job.as_mut()
        {
            if let Some(result) = handle.try_result() {
                let current = *job_path == path
                    && *job_document == document
                    && *job_version == version
                    && *job_generation == generation;
                let shown = (job_path.clone(), *job_version, *job_generation);
                self.php_inspections.job = None;
                if let (true, Ok((problems, typos))) = (current, result) {
                    let (mut diagnostics, mut fixes) = spelling_diagnostics(&typos);
                    fixes.extend(
                        problems
                            .iter()
                            .filter(|p| !p.fixes.is_empty())
                            .map(|p| (p.diagnostic.range, p.fixes.clone())),
                    );
                    diagnostics.extend(problems.into_iter().map(|p| p.diagnostic));
                    if !blade {
                        diagnostics.extend(self.php_sql_diagnostics(i));
                    }
                    self.tabs[i].state.set_prose_diagnostics(diagnostics, fixes);
                    self.php_inspections.shown = Some(shown);
                }
                return;
            }
            // A completion lookup being computed has the CPU first: the
            // running inspection is cancelled (and restarts after it).
            if self.php_native.completion_busy() {
                self.php_inspections.cancel_pending();
            }
            return;
        }
        if self.php_native.completion_busy() {
            return;
        }
        let delay = self.settings.editor.preferences.reparse_delay_ms.min(5000) as f64 / 1000.0;
        let up_to_date =
            self.php_inspections.shown.as_ref() == Some(&(path.clone(), version, generation));
        if (self.tabs[i].state.semantic_version == Some(version) && up_to_date)
            || now - self.last_edit_time <= delay
        {
            return;
        }
        let text = self.tabs[i].state.doc.text();
        // Without an index yet: parser errors and spelling only.
        let db = if blade {
            Some(self.php_db())
        } else if native {
            self.php_index_db()
        } else {
            None
        };
        if !blade {
            if let Some(db) = &db {
                db.set_overlay(path.clone(), &text);
            }
        }
        let overlays: Vec<_> = if blade {
            self.tabs
                .iter()
                .filter(|tab| tab.state.language == Language::Php && !tab.state.is_large_file())
                .filter_map(|tab| Some((tab.state.path.clone()?, tab.state.doc.text())))
                .collect()
        } else {
            Vec::new()
        };
        let extensions = if blade {
            self.php_framework_extensions()
        } else {
            Vec::new()
        };
        let policy = self.php_policy();
        let options = self.php_options();
        let job_path = path.clone();
        let measurement = crate::performance_trace::next_id();
        let handle = rustphp_core::TaskManager::global()
            .task("PHP inspections")
            .hidden()
            .spawn(move |progress| {
                crate::performance_trace::event("analysis_start", serde_json::json!({
                    "id": measurement, "language": "php", "cancelled": progress.token().is_cancelled()
                }));
                let result = (|| {
                let mut options = (*options).clone();
                options.cancellation = Some(progress.token().clone());
                let session = if blade {
                    db.as_ref().and_then(|db| {
                        rustphp_semantic::php::blade::Session::with_directives(
                            db.source().clone(),
                            &job_path,
                            &text,
                            &overlays,
                            extensions,
                            &blade_custom,
                            options.cancellation.as_ref(),
                        )
                    })
                } else {
                    None
                };
                let problems = if blade {
                    session
                        .as_ref()
                        .map(|session| {
                            super::php_native_ui::blade::mapped_problems(
                                session,
                                inspect_php(
                                    &session.db,
                                    &session.path,
                                    policy.as_ref(),
                                    "",
                                    &options,
                                ),
                            )
                        })
                        .unwrap_or_default()
                } else {
                    match &db {
                        Some(db) => inspect_php(db, &job_path, policy.as_ref(), "", &options),
                        None => Vec::new(),
                    }
                };
                progress.check()?;
                let typos = dictionary
                    .map(|dictionary| {
                        let source = session
                            .as_ref()
                            .map_or(text.as_str(), |session| session.projection.text.as_str());
                        let typos = rustphp_spell::check_php(
                            source,
                            &dictionary,
                            rustphp_spell::CheckOptions::default(),
                        );
                        if let Some(session) = &session {
                            typos
                                .into_iter()
                                .filter_map(|mut typo| {
                                    typo.range = session.projection.host_range(typo.range)?;
                                    Some(typo)
                                })
                                .collect()
                        } else {
                            typos
                        }
                    })
                    .unwrap_or_default();
                progress.check()?;
                Ok((problems, typos))
                })();
                crate::performance_trace::event("analysis_end", serde_json::json!({
                    "id": measurement, "language": "php", "cancelled": progress.token().is_cancelled()
                }));
                result
            });
        self.php_inspections.job = Some((path, document, version, generation, measurement, handle));
    }
}

impl IdeApp {
    /// Native PHP intentions at the caret of editor `i` (imports, create
    /// from usage, declarations, conversions). Intentions that create a
    /// file are remembered by title for [`Self::apply_php_intention`].
    pub(super) fn php_native_intentions(&mut self, i: usize) -> Vec<QuickFix> {
        let Some(tab) = self.tabs.get(i) else {
            return Vec::new();
        };
        if tab.state.language != Language::Php || tab.state.is_large_file() {
            return Vec::new();
        }
        let Some(path) = tab.state.path.clone() else {
            return Vec::new();
        };
        let text = tab.state.doc.text();
        let caret = tab.state.primary().head();
        let Some(db) = self.php_index_db() else {
            return Vec::new();
        };
        db.set_overlay(path.clone(), &text);
        let options = self.php_options();
        let build = self.php_index.current();
        let candidates = |short: &str| -> Vec<String> {
            let Some(build) = &build else {
                return Vec::new();
            };
            build
                .index
                .search(
                    short,
                    |k| {
                        k.is_class_like()
                            || matches!(
                                k,
                                rustphp_index::php::PhpSymbolKind::Function
                                    | rustphp_index::php::PhpSymbolKind::Constant
                            )
                    },
                    &build.plan.filter,
                    64,
                )
                .into_iter()
                .filter(|hit| hit.symbol.name.eq_ignore_ascii_case(short))
                .map(|hit| hit.symbol.fqn.trim_start_matches('\\').to_string())
                .collect()
        };
        let found = rustphp_analysis::php::intentions::intentions_at(
            &db,
            &path,
            caret,
            &options,
            &candidates,
        );
        self.php_inspections.new_files = found
            .iter()
            .filter_map(|i| i.new_file.clone().map(|(p, c)| (i.title.clone(), p, c)))
            .collect();
        self.php_inspections.other_files = found
            .iter()
            .filter_map(|i| {
                i.other_file
                    .clone()
                    .map(|(path, edits)| CrossFileIntention {
                        title: i.title.clone(),
                        path,
                        edits,
                    })
            })
            .collect();
        let fixes = found
            .into_iter()
            .map(|i| QuickFix {
                title: i.title,
                edits: i.edits,
            })
            .collect();
        let (fixes, choices) = fold_import_choices(fixes);
        self.php_inspections.import_choices = choices;
        fixes
    }

    /// The import chooser: one row per candidate of the ambiguous class.
    pub(super) fn open_php_import_chooser(&mut self, title: &str) -> bool {
        if !title.starts_with("Import class '")
            || !title.ends_with("'…")
            || self.php_inspections.import_choices.is_empty()
        {
            return false;
        }
        let items = self
            .php_inspections
            .import_choices
            .iter()
            .map(|fix| {
                let name = fix
                    .title
                    .trim_start_matches("Import class '")
                    .trim_end_matches('\'')
                    .to_string();
                let description = if fix.title.contains("' as '") {
                    "alias".to_string()
                } else {
                    String::new()
                };
                (name, description)
            })
            .collect();
        self.choice = Some(ChoicePopup::new(
            ChoiceKind::PhpImport,
            title.trim_end_matches('…').to_string(),
            items,
        ));
        true
    }

    /// Applies the chosen import candidate to the active editor.
    pub(super) fn apply_php_import_choice(&mut self, idx: usize) {
        let Some(fix) = self.php_inspections.import_choices.get(idx).cloned() else {
            return;
        };
        if let Some(tab) = self.active.and_then(|i| self.tabs.get_mut(i)) {
            tab.state.apply_text_edits(fix.edits.clone(), &fix.title);
        }
        self.set_status(fix.title);
        self.focus_editor = true;
    }

    /// Applies the PHP intentions and quick-fixes that are not text edits:
    /// create a file, switch the language level, run Composer, require an
    /// extension. Returns whether `title` was one of them.
    pub(super) fn apply_php_intention(&mut self, title: &str) -> bool {
        use rustphp_analysis::php::composer::{RUN_COMPOSER_INSTALL, RUN_COMPOSER_UPDATE};
        if let Some(class_name) = title
            .strip_prefix(rustphp_analysis::php::registry::MOVE_PSR4_FILE_PREFIX)
            .and_then(|name| name.strip_suffix(".php"))
        {
            let source = self
                .active
                .and_then(|index| self.tabs.get(index))
                .and_then(|tab| {
                    tab.state
                        .path
                        .clone()
                        .map(|path| (path, tab.state.doc.is_modified()))
                });
            let root = self.project.as_ref().map(|project| project.root.clone());
            match (source, root) {
                (Some((path, unsaved)), Some(root)) => {
                    let plan = self
                        .php_project_model()
                        .ok_or_else(|| "No PHP project model".to_string())
                        .and_then(|model| {
                            rustphp_refactor::php::file_move::move_class_file(
                                &model.ws(),
                                &root,
                                &path,
                                class_name,
                                unsaved,
                            )
                        });
                    match plan {
                        Ok(plan) => self.preview_file_ops(plan.ops, &plan.title),
                        Err(error) => self.set_status(error),
                    }
                }
                _ => self.set_status("Open a PHP project file before moving it"),
            }
            return true;
        }
        if self.open_php_import_chooser(title) {
            return true;
        }
        if let Some(CrossFileIntention { path, edits, .. }) = self
            .php_inspections
            .other_files
            .iter()
            .find(|item| item.title == title)
            .cloned()
        {
            // Open the class's file and edit it there (one undo step).
            self.open_file(&path);
            if let Some(i) = self
                .tabs
                .iter()
                .position(|t| t.state.path.as_deref() == Some(path.as_path()))
            {
                if let Some((range, _)) = edits.first() {
                    let caret = range.start();
                    self.tabs[i].state.apply_text_edits(edits, title);
                    self.tabs[i]
                        .state
                        .set_carets(vec![crate::editor::Caret::at(caret)]);
                }
            }
            return true;
        }
        if let Some((_, path, content)) = self
            .php_inspections
            .new_files
            .iter()
            .find(|(t, _, _)| t == title)
            .cloned()
        {
            if path.exists() {
                self.set_status(format!("{} already exists", path.display()));
                return true;
            }
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|_| std::fs::write(&path, content));
            match written {
                Ok(()) => {
                    self.open_file(&path);
                    self.php_index.files_changed();
                }
                Err(e) => self.set_status(format!("Cannot create {}: {e}", path.display())),
            }
            return true;
        }
        if let Some(level) = title
            .strip_prefix(rustphp_analysis::php::SWITCH_LEVEL_PREFIX)
            .and_then(|t| t.strip_suffix(rustphp_analysis::php::SWITCH_LEVEL_SUFFIX))
        {
            let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
                return true;
            };
            let Some(level) = rustphp_project::php::PhpLanguageLevel::parse(level) else {
                return true;
            };
            let page = &mut self.settings_ui.php;
            page.ensure_loaded(Some(&root));
            page.project.language_level = level;
            page.project.synchronize_with_composer = false;
            match page.project.save(&root) {
                Ok(()) => {
                    self.set_status(format!("PHP language level: {}", level.label()));
                    self.php_index.files_changed();
                    self.php_options_changed();
                }
                Err(e) => self.set_status(format!("Cannot save .rustphp/php.xml: {e}")),
            }
            return true;
        }
        if title == RUN_COMPOSER_INSTALL {
            self.composer_run(rustphp_packages::composer::ComposerAction::Install);
            return true;
        }
        if let Some(package) = title
            .strip_prefix(RUN_COMPOSER_UPDATE)
            .and_then(|t| t.strip_suffix('\''))
        {
            self.composer_run(rustphp_packages::composer::ComposerAction::Update {
                packages: vec![package.to_string()],
            });
            return true;
        }
        if let Some(key) = title
            .strip_prefix("Add '\"")
            .and_then(|t| t.split_once("\": \"*\"' to composer.json"))
            .map(|(k, _)| k.to_string())
        {
            let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
                return true;
            };
            let manifest = root.join("composer.json");
            let added = std::fs::read_to_string(&manifest)
                .ok()
                .and_then(|text| {
                    let mut json: serde_json::Value = serde_json::from_str(&text).ok()?;
                    let require = json
                        .as_object_mut()?
                        .entry("require")
                        .or_insert_with(|| serde_json::json!({}));
                    require
                        .as_object_mut()?
                        .insert(key.clone(), serde_json::json!("*"));
                    serde_json::to_string_pretty(&json).ok()
                })
                .map(|new| std::fs::write(&manifest, new + "\n"));
            match added {
                Some(Ok(())) => {
                    self.set_status(format!("Added \"{key}\" to composer.json"));
                    self.php_options_changed();
                }
                _ => self.set_status("Cannot update composer.json"),
            }
            return true;
        }
        false
    }
}

impl IdeApp {
    /// SQL injected into the PHP editor `i` resolved against the file's
    /// database resolution scope: unresolved tables and views. Nothing
    /// without an introspected data source.
    pub(super) fn php_sql_diagnostics(&mut self, i: usize) -> Vec<rustphp_core::Diagnostic> {
        if !self.builtin_plugin_enabled("database") {
            return Vec::new();
        }
        let Some(tab) = self.tabs.get_mut(i) else {
            return Vec::new();
        };
        let path = tab.state.path.clone();
        // Without a schema nothing is unresolved: skip finding the
        // injections (a parse of the whole file per keystroke).
        if !self.db_panel.has_sql_schema(path.as_deref()) {
            return Vec::new();
        }
        let source = tab.state.doc.text();
        let injections = tab.state.php_injections();
        let mut out = Vec::new();
        for injection in injections
            .iter()
            .filter(|i| i.language == crate::editor::language_injections::Language::Sql)
            .take(64)
        {
            let Some(php) = &injection.php else { continue };
            let sql = rustphp_analysis::php::injections::decode(&source, php);
            let (_, issues) = self.db_panel.sql_schema_hints(path.as_deref(), &sql);
            let content = &source
                [usize::from(injection.content.start())..usize::from(injection.content.end())];
            for issue in issues {
                let Some(name) = issue
                    .strip_prefix("Unresolved object ")
                    .and_then(|r| r.split_whitespace().next())
                else {
                    continue;
                };
                let range = content
                    .find(name)
                    .map(|at| {
                        let start = injection.content.start() + TextSize::new(at as u32);
                        rustphp_core::TextRange::at(start, TextSize::new(name.len() as u32))
                    })
                    .unwrap_or(injection.content);
                out.push(rustphp_core::Diagnostic::warning(
                    range,
                    "SqlResolveInspection",
                    format!("Unable to resolve table '{name}' in the data source"),
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod phpdoc_depth_tests {
    use super::*;

    #[test]
    fn ambiguous_import_candidates_fold_into_one_chooser_entry() {
        let fix = |title: &str| QuickFix {
            title: title.into(),
            edits: Vec::new(),
        };
        let (remaining, folded) = fold_import_choices(vec![
            fix("Import class 'Carbon\\Carbon'"),
            fix("Import class 'Carbon\\Carbon' as 'CarbonAlias'"),
            fix("Import class 'Illuminate\\Support\\Carbon'"),
            fix("Import class 'Illuminate\\Support\\Carbon' as 'SupportCarbon'"),
            fix("Create class 'Carbon' in src/Carbon.php"),
        ]);
        let titles: Vec<&str> = remaining.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Import class 'Carbon'…",
                "Create class 'Carbon' in src/Carbon.php"
            ]
        );
        assert_eq!(folded.len(), 4);
        // One candidate stays a direct entry.
        let (remaining, folded) = fold_import_choices(vec![
            fix("Import class 'Carbon\\Carbon'"),
            fix("Import class 'Carbon\\Carbon' as 'CarbonAlias'"),
        ]);
        assert_eq!(remaining.len(), 2);
        assert!(folded.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(dir.path());
        assert!(!app.open_php_import_chooser("Import class 'Carbon'…"));
        app.php_inspections.import_choices = vec![fix("Import class 'Carbon\\Carbon'")];
        assert!(app.open_php_import_chooser("Import class 'Carbon'…"));
        let choice = app.choice.as_ref().unwrap();
        assert!(matches!(choice.kind, ChoiceKind::PhpImport));
        assert_eq!(choice.items[0].0, "Carbon\\Carbon");
    }

    #[test]
    fn changing_depth_refreshes_cached_options_without_an_index_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(dir.path());
        let before = app.php_options();
        assert_eq!(before.exception_call_depth(), 16);
        app.settings.inspections.php_doc_throws_depth = 0;
        let zero = app.php_options();
        assert_eq!(zero.exception_call_depth(), 0);
        assert!(!Arc::ptr_eq(&before, &zero));
        app.settings.inspections.php_doc_throws_depth = u32::MAX;
        let bounded = app.php_options();
        assert_eq!(bounded.exception_call_depth(), 64);
        assert!(
            bounded.cancellation.is_none(),
            "project cache must remain task-token free"
        );
    }
}
