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
    rustphp_core::TaskHandle<Found>,
);

#[derive(Default)]
pub(super) struct PhpInspections {
    /// The semantic database for one PHP index generation.
    db: Option<(u64, Arc<PhpDb>)>,
    job: Option<Job>,
    /// The (file, document version, index generation) shown in the editor:
    /// a newer index re-inspects an unchanged document.
    shown: Option<(PathBuf, u64, Option<u64>)>,
}

/// Inspects `path` (the overlay text is set by the caller) with parser errors.
/// `explicit`: an inspection run by name keeps its problems even when it
/// is off by default.
pub(super) fn inspect_php(
    db: &PhpDb,
    path: &Path,
    policy: Option<&Policy>,
    explicit: &str,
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
    problems.extend(rustphp_analysis::php::inspect(db, path));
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
        let build = self.php_index.current()?;
        let generation = self.php_index.generation();
        if let Some((cached, db)) = &self.php_inspections.db {
            if *cached == generation {
                return Some(db.clone());
            }
        }
        let db = Arc::new(PhpDb::new(Arc::new(BuildSource(build))));
        self.php_inspections.db = Some((generation, db.clone()));
        Some(db)
    }

    fn php_policy(&self) -> Option<Policy> {
        Policy::from_settings(
            &self.settings.inspections.profiles,
            self.project.as_ref().map(|p| p.root.as_path()),
            false,
        )
        .ok()
    }

    /// Per frame (from `sync_analysis`): inspects the active PHP editor `i`
    /// (spelling too, with `dictionary`).
    pub(super) fn php_inspections_tick(
        &mut self,
        i: usize,
        now: f64,
        dictionary: Option<Arc<rustphp_spell::Dictionary>>,
    ) {
        let native = self.settings.php_language_server.native_inspections;
        let Some(tab) = self.tabs.get(i) else { return };
        let Some(path) = tab.state.path.clone() else {
            return;
        };
        if tab.state.is_large_file() || tab.state.language != Language::Php {
            return;
        }
        let version = tab.state.doc.version();
        let document = tab.state.doc.identity();
        let generation =
            (native && self.php_index.current().is_some()).then(|| self.php_index.generation());
        if let Some((job_path, job_document, job_version, job_generation, handle)) =
            self.php_inspections.job.as_mut()
        {
            if let Some(result) = handle.try_result() {
                let current =
                    *job_path == path && *job_document == document && *job_version == version;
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
                    self.tabs[i].state.set_prose_diagnostics(diagnostics, fixes);
                    self.php_inspections.shown = Some(shown);
                }
                return;
            }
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
        let db = if native { self.php_index_db() } else { None };
        if let Some(db) = &db {
            db.set_overlay(path.clone(), &text);
        }
        let policy = self.php_policy();
        let job_path = path.clone();
        let handle = rustphp_core::TaskManager::global()
            .task("PHP inspections")
            .hidden()
            .spawn(move |progress| {
                let problems = match &db {
                    Some(db) => inspect_php(db, &job_path, policy.as_ref(), ""),
                    None => Vec::new(),
                };
                let typos = dictionary
                    .map(|dictionary| {
                        rustphp_spell::check_php(
                            &text,
                            &dictionary,
                            rustphp_spell::CheckOptions::default(),
                        )
                    })
                    .unwrap_or_default();
                progress.check()?;
                Ok((problems, typos))
            });
        self.php_inspections.job = Some((path, document, version, generation, handle));
    }
}
