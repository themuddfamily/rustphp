//! Native PHP code insight in the editor (roadmap "PHP basic completion",
//! "PHP smart / type-matching completion", "Second basic completion &
//! auto-import settings", the native parts of "PHP Parameter Info" and "PHP
//! Quick Documentation", and the "Stopgap hand-over"): completion,
//! Parameter Info and Quick Documentation from `rustphp_semantic::php` for
//! PHP files. The native engine answers these unless Settings › PHP ›
//! Language Server chooses the server for them; the two sources are never
//! merged.

use super::*;
use rustphp_semantic::php::completion::{self, CompletionOptions};
use rustphp_semantic::php::db::{IndexHandle, IndexSource, MemorySource, PhpDb};

/// Match lookup labels against the method name while the replacement range
/// also covers its declaration header (visibility/static/reference contract).
pub(super) fn method_match_prefix(prefix: &str) -> &str {
    if !prefix
        .split(|c| !rustphp_core::is_ident_continue(c))
        .any(|word| word == "function")
    {
        return prefix;
    }
    let start = prefix
        .char_indices()
        .rev()
        .take_while(|(_, c)| rustphp_core::is_ident_continue(*c))
        .last()
        .map_or(prefix.len(), |(at, _)| at);
    &prefix[start..]
}

#[path = "blade_php_ui.rs"]
pub(super) mod blade;

impl IndexHandle for crate::php_index::PhpIndexBuild {
    fn php_index(&self) -> &rustphp_index::php::PhpIndex {
        &self.index
    }
}

type ModelHelperPolicy = rustphp_semantic::php::laravel::model_helpers::ModelHelperPolicy;

#[derive(Clone, PartialEq, Eq)]
struct HelperPolicyOwner {
    root: Option<PathBuf>,
    trusted: bool,
    generation: u64,
    fs_revision: u64,
    session: u64,
}

/// The semantic database over the current PHP index (rebuilt when a new
/// index generation lands).
#[derive(Default)]
pub(super) struct PhpNativeUi {
    db: Option<(u64, Option<PathBuf>, Arc<PhpDb>)>,
    cold_overlay: Option<PathBuf>,
    model_helpers: Option<(HelperPolicyOwner, Option<ModelHelperPolicy>)>,
    /// The completion request being computed off the UI thread.
    completion_job: Option<PhpCompletionJob>,
    /// A newer request `(explicit, smart)` made while the job ran: it is
    /// issued again when the job ends (one computation at a time).
    completion_pending: Option<(bool, bool)>,
    /// Unit tests compute on the UI thread (they inspect the popup at once)
    /// unless they exercise the background path.
    pub(super) async_in_tests: bool,
}

/// A native PHP completion computed by a worker thread for one exact
/// editor state; the popup opens only if the editor is still in it.
struct PhpCompletionJob {
    /// A hidden background task: the task manager repaints the UI when it
    /// ends, so no frames are spent polling for it meanwhile.
    result: rustphp_core::TaskHandle<completion::PhpCompletion>,
    view: egui::Id,
    version: u64,
    caret: TextSize,
    text: String,
    offset: usize,
    explicit: bool,
    smart: bool,
    second: bool,
}

impl PhpNativeUi {
    /// A completion is being computed (or a newer request waits for it):
    /// background analyses of the editor wait (the lookup has the CPU).
    /// Tests: a completion request waits for the one in flight.
    #[cfg(test)]
    pub(super) fn set_completion_pending_for_tests(&mut self, pending: bool) {
        self.completion_pending = pending.then_some((true, false));
    }

    pub(super) fn completion_busy(&self) -> bool {
        self.completion_job.is_some() || self.completion_pending.is_some()
    }

    /// Drops the database (the next one is built with the current
    /// framework extensions).
    pub(super) fn reset(&mut self) {
        self.db = None;
        self.cold_overlay = None;
        self.model_helpers = None;
    }
}

impl IdeApp {
    /// Project policy is captured at the UI entry boundary, then reused until
    /// project/trust/index/watch ownership or framework settings are replaced.
    pub(super) fn php_model_helper_policy(&mut self) -> Option<ModelHelperPolicy> {
        let owner = HelperPolicyOwner {
            root: self.project.as_ref().map(|p| p.root.clone()),
            trusted: !self.project_safe_mode(),
            generation: self.php_index.generation(),
            fs_revision: self.fs_revision.load(std::sync::atomic::Ordering::Acquire),
            session: self.file_session,
        };
        if let Some((cached, policy)) = &self.php_native.model_helpers {
            if *cached == owner {
                return policy.clone();
            }
        }
        let policy = owner
            .root
            .as_deref()
            .and_then(|root| ModelHelperPolicy::from_project(root, owner.trusted));
        self.php_native.model_helpers = Some((owner, policy.clone()));
        policy
    }

    pub(super) fn php_cached_model_helper_policy(&self) -> Option<ModelHelperPolicy> {
        self.php_native
            .model_helpers
            .as_ref()
            .and_then(|(_, policy)| policy.clone())
    }

    /// The active PHP editor when the native engine answers code insight.
    pub(super) fn php_native_tab(&self) -> Option<usize> {
        if self.non_text_source_hidden() || !self.settings.php_language_server.native_code_insight()
        {
            return None;
        }
        let i = self.active?;
        let tab = self.tabs.get(i)?;
        (tab.state.language == Language::Php
            && !tab.state.is_large_file()
            && usize::from(tab.state.doc.len()) <= 2 * 1024 * 1024)
            .then_some(i)
    }

    /// The tab's path (an untitled buffer gets a stable stand-in).
    fn php_native_path(&self, i: usize) -> PathBuf {
        self.tabs[i].state.path.clone().unwrap_or_else(|| {
            PathBuf::from(format!("untitled-{}.php", self.tabs[i].view.id.value()))
        })
    }

    /// The database for the current index, with the open PHP editors'
    /// unsaved text over the files on disk.
    pub(super) fn php_db(&mut self) -> Arc<PhpDb> {
        self.sync_eloquent_cached_schema();
        self.sync_symfony_semantic_snapshot();
        // The trust state is part of the key: an untrusted project's
        // `.rustphp.meta.php` does not reach code insight.
        let trusted = !self.project_safe_mode();
        let project_root = self.project.as_ref().map(|project| project.root.clone());
        let current = self.php_index.current_for(project_root.as_deref());
        let generation = self.php_index.generation() * 2 + u64::from(trusted);
        let db = match &self.php_native.db {
            Some((g, root, db)) if *g == generation && *root == project_root => db.clone(),
            _ => {
                let source: Arc<dyn rustphp_semantic::php::PhpSource> = match current.clone() {
                    Some(build) => {
                        let filter = build.plan.filter.clone();
                        Arc::new(IndexSource {
                            index: build,
                            filter,
                        })
                    }
                    None => Arc::new(MemorySource::new()),
                };
                let source: Arc<dyn rustphp_semantic::php::PhpSource> = if trusted {
                    source
                } else {
                    Arc::new(rustphp_semantic::php::WithoutMeta(source))
                };
                crate::performance_trace::phase("before_php_db");
                let db = Arc::new(PhpDb::new(source));
                // Eloquent, Doctrine, container and `.rustphp.meta.php` typing.
                for extension in self.php_framework_extensions() {
                    db.add_extension(extension);
                }
                crate::performance_trace::phase("php_db_extensions");
                let previous =
                    self.php_native
                        .db
                        .replace((generation, project_root.clone(), db.clone()));
                if let Some((_, previous_root, previous)) = previous {
                    // The open buffers' parses and models depend on their
                    // text only: a new index generation keeps them.
                    if previous_root == project_root {
                        db.adopt_overlays(&previous);
                    }
                    // Its caches are large: freed off the UI thread.
                    crate::deferred_drop::drop_in_background(previous);
                }
                crate::performance_trace::phase("php_db_adopt");
                db
            }
        };
        db.set_model_helper_policy(self.php_model_helper_policy());
        let cold = current.is_none();
        let cold_path = cold
            .then(|| self.active.and_then(|i| self.tabs.get(i)))
            .flatten()
            .filter(|tab| {
                tab.state.language == Language::Php
                    && !tab.state.is_large_file()
                    && usize::from(tab.state.doc.len()) <= 2 * 1024 * 1024
            })
            .and_then(|tab| tab.state.path.clone());
        if let Some(previous) = self.php_native.cold_overlay.take() {
            if cold_path.as_ref() != Some(&previous)
                && !self.tabs.iter().any(|tab| {
                    tab.state.path.as_ref() == Some(&previous) && tab.has_unsaved_changes()
                })
            {
                db.remove_overlay(&previous);
            }
        }
        self.php_native.cold_overlay = cold_path.clone();
        for (index, tab) in self.tabs.iter().enumerate() {
            let current_file =
                self.active == Some(index) && cold_path.as_ref() == tab.state.path.as_ref();
            if tab.state.language == Language::Php && (tab.has_unsaved_changes() || current_file) {
                if let Some(path) = &tab.state.path {
                    db.set_overlay(path.clone(), &tab.state.doc.text());
                }
            }
        }
        db
    }

    fn php_completion_options(
        &self,
        explicit: bool,
        second: bool,
        smart: bool,
    ) -> CompletionOptions {
        let auto = &self.settings.editor.preferences.php_auto_import;
        let level = self
            .project
            .as_ref()
            .map(|project| {
                rustphp_project::php::project_settings::PhpProjectSettings::load(&project.root)
                    .effective_level(&project.root)
            })
            .unwrap_or_default();
        let (major, minor) = level.version();
        CompletionOptions {
            php_version: (major as u8, minor as u8),
            explicit,
            second_press: second,
            smart,
            import_in_namespace: auto.in_namespace_scope,
            import_in_file: auto.in_file_scope,
            fqn_global_functions: auto.prefer_fqn_global_functions,
            excluded: auto.excluded.clone(),
        }
    }

    /// Ctrl+Space / Ctrl+Shift+Space / the auto-popup in a PHP editor.
    /// True when the native engine owns the request (also with no items).
    pub(super) fn open_php_completion(&mut self, explicit: bool, smart: bool) -> bool {
        // Blade's directive/view-name provider owns its specific strings and
        // markup contexts before generic PHP-expression completion.
        if !smart
            && self
                .active
                .is_some_and(|i| self.tabs[i].state.language == Language::Blade)
            && self.open_template_php_completion(explicit)
        {
            return true;
        }
        if self.blade_php_completion(explicit, smart) {
            return true;
        }
        let Some(i) = self.php_native_tab() else {
            return false;
        };
        let tab = &self.tabs[i];
        let caret = tab.state.primary().head();
        let text = tab.state.doc.text();
        let offset = usize::from(caret).min(text.len());
        // HTML around the PHP code belongs to the web providers.
        if crate::editor::php_editing::in_html(&text, offset) {
            return false;
        }
        let second = explicit
            && self.completion.explicit
            && (self.completion.visible
                || (self.completion.doc_version == tab.state.doc.version()
                    && self.completion.caret == caret));
        let options = self.php_completion_options(explicit, second, smart);
        let path = self.php_native_path(i);
        let db = self.php_db();
        if cfg!(test) && !self.php_native.async_in_tests {
            let result = completion::complete(&db, &path, &text, offset, &options);
            self.show_php_completion(i, result, &text, offset, explicit, smart, second);
            return true;
        }
        // Off the UI thread: keystrokes never wait for the engine. One
        // computation runs at a time; a request made meanwhile is issued
        // again with the editor's state when it ends.
        if self.php_native.completion_job.is_some() {
            self.php_native.completion_pending = Some((explicit, smart));
            return true;
        }
        let job_text = text.clone();
        let receive = rustphp_core::TaskManager::global()
            .task("PHP completion")
            .hidden()
            .spawn(move |_| {
                let started = std::time::Instant::now();
                let result = completion::complete(&db, &path, &job_text, offset, &options);
                if std::env::var("RUSTPHP_DEBUG_COMPLETION").is_ok() {
                    log::info!(
                        "debug-completion: php native {} items in {:?} (second={second}, smart={smart})",
                        result.items.len(),
                        started.elapsed()
                    );
                }
                Ok(result)
            });
        let tab = &self.tabs[i];
        self.php_native.completion_job = Some(PhpCompletionJob {
            result: receive,
            view: tab.view.id,
            version: tab.state.doc.version(),
            caret,
            text,
            offset,
            explicit,
            smart,
            second,
        });
        true
    }

    /// Each frame: shows a finished background completion if its editor is
    /// still where it was requested, else drops it (and issues the request
    /// made meanwhile). The job's end wakes the UI (no polling frames).
    pub(super) fn poll_php_completion(&mut self, ctx: &egui::Context) {
        let Some(job) = self.php_native.completion_job.as_mut() else {
            return;
        };
        let result = match job.result.try_result() {
            Some(Ok(result)) => result,
            None => {
                // The task's end repaints the UI; this only guards against
                // a missed wake-up.
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            Some(Err(_)) => {
                self.php_native.completion_job = None;
                return;
            }
        };
        let job = self.php_native.completion_job.take().unwrap();
        if let Some((explicit, smart)) = self.php_native.completion_pending.take() {
            if smart {
                self.open_php_completion(explicit, true);
            } else {
                self.open_completion(explicit);
            }
            ctx.request_repaint();
            return;
        }
        let current = self.tabs.iter().position(|tab| {
            tab.view.id == job.view
                && tab.state.doc.version() == job.version
                && tab.state.primary().head() == job.caret
        });
        if let Some(i) = current.filter(|i| self.active == Some(*i)) {
            self.show_php_completion(
                i,
                result,
                &job.text,
                job.offset,
                job.explicit,
                job.smart,
                job.second,
            );
            ctx.request_repaint();
        }
    }

    /// Opens the lookup for a native result computed at `offset` of `text`
    /// (tab `i`'s current text), with the plugin, postfix and live-template
    /// contributions of that context.
    #[allow(clippy::too_many_arguments)]
    fn show_php_completion(
        &mut self,
        i: usize,
        result: completion::PhpCompletion,
        text: &str,
        offset: usize,
        explicit: bool,
        smart: bool,
        second: bool,
    ) {
        let caret = self.tabs[i].state.primary().head();
        let mut items = result.items;
        let mut imports = result.imports;
        // Plugin completion contributors for this context.
        let typed =
            method_match_prefix(&text[usize::from(result.prefix_start).min(offset)..offset])
                .to_lowercase();
        for item in self.plugin_php_completions(&result.context, &result.receiver) {
            if typed.is_empty() || item.label.to_lowercase().contains(&typed) {
                items.push(item);
                imports.push(None);
            }
        }
        if !smart {
            for item in self.php_postfix_items(&text[..offset], usize::from(result.prefix_start)) {
                items.push(item);
                imports.push(None);
            }
        }
        // Live templates by abbreviation in code.
        let prefix = &text[usize::from(result.prefix_start).min(offset)..offset];
        if !prefix.is_empty() && !smart && prefix.chars().all(rustphp_core::is_ident_continue) {
            let ctx = self.template_context(i);
            for t in self.templates.iter().filter(|t| {
                t.abbreviation.starts_with(prefix) && t.applies_in(ctx) && !t.is_surround()
            }) {
                items.push(CompletionItem {
                    label: t.abbreviation.clone().into(),
                    kind: CompletionKind::Template,
                    detail: t.description.clone(),
                    insert: t.abbreviation.clone(),
                    caret_offset: None,
                    priority: 150,
                });
                imports.push(None);
            }
        }
        self.web_forget_completion();
        self.import_completion = None;
        self.completion_ui.due = None;
        self.completion_ui.paths = false;
        let version = self.tabs[i].state.doc.version();
        self.completion = CompletionPopup {
            visible: !items.is_empty(),
            items,
            imports,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: result.prefix_start,
            doc_version: version,
            caret,
            explicit,
            rect: None,
        };
        self.refresh_completion_order();
        if explicit {
            if !self.completion.visible {
                self.set_status(if smart {
                    "No suggestions of the expected type"
                } else {
                    "No suggestions"
                });
            } else if result.more_on_second_press && !second {
                self.set_status("Press Ctrl+Space again to include library classes and functions");
            }
        }
    }

    /// Commits a native PHP item that needs a `use` statement: the name and
    /// the import go in as one edit.
    pub(super) fn accept_php_import(&mut self, item: &CompletionItem, replace: bool) -> bool {
        let Some(Some((kind, fqn))) = self
            .completion
            .imports
            .get(self.completion.selected)
            .cloned()
        else {
            return false;
        };
        if !kind.starts_with("use") {
            return false;
        }
        let Some(i) = self
            .active
            .filter(|i| self.tabs[*i].state.language == Language::Php)
        else {
            return false;
        };
        self.completion.visible = false;
        self.import_completion = None;
        let tab = &self.tabs[i];
        let text = tab.state.doc.text();
        let caret = tab.state.primary().head();
        let start = self.completion.prefix_start.min(caret);
        let end = if replace {
            TextSize::new(rustphp_semantic::basic_completion::replacement_end(
                &text,
                usize::from(caret),
                false,
            ) as u32)
        } else {
            caret
        };
        let (insert, insert_caret) = features::insert_text_for(
            item,
            self.settings
                .editor
                .preferences
                .php_smart_keys
                .completion_insert_parentheses,
            tab.state.doc.char_at(end),
        );
        let mut edits = vec![(TextRange::new(start, end), insert.clone())];
        let mut shift = 0i64;
        if let Some((range, statement)) =
            completion::use_edit(&text, usize::from(start), &kind, &fqn)
        {
            if range.end() <= start {
                shift = statement.len() as i64 - i64::from(u32::from(range.len()));
            }
            edits.push((range, statement));
        }
        let desired =
            (i64::from(u32::from(start)) + shift + insert_caret.unwrap_or(insert.len()) as i64)
                .max(0) as u32;
        self.tabs[i]
            .state
            .apply_text_edits(edits, "Complete with import");
        let target = self.tabs[i].state.doc.clamp(TextSize::new(desired));
        self.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(target)]);
        self.set_status(format!("Added {kind} {fqn};"));
        if self.settings.completion.show_parameter_info && insert.contains('(') {
            self.update_param_info(false);
        }
        true
    }

    /// Parameter Info (Ctrl+P, or after typing `(`/`,`) in a PHP editor.
    pub(super) fn php_parameter_info(&mut self, explicit: bool) -> bool {
        if self.blade_php_parameter_info(explicit) {
            return true;
        }
        let Some(i) = self.php_native_tab() else {
            return false;
        };
        let path = self.php_native_path(i);
        let db = self.php_db();
        let tab = &self.tabs[i];
        let caret = tab.state.primary().head();
        db.set_overlay(path.clone(), &tab.state.doc.text());
        let here = (tab.view.id, tab.state.doc.version(), caret);
        match rustphp_semantic::php::signature::signature_help(&db, &path, caret) {
            Some(mut help) => {
                let start = db
                    .parse(&path)
                    .and_then(|parse| {
                        rustphp_semantic::php::signature::call_at(&parse.syntax_node(), caret)
                    })
                    .map(|(call, _, _)| call.text_range().start())
                    .unwrap_or(caret);
                self.parameter_info_ui.update_php(
                    tab.state.doc.identity(),
                    start,
                    &mut help,
                    explicit,
                );
                self.param_info = Some(help);
                self.param_info_at = Some(here);
            }
            None => {
                self.close_parameter_info();
                if explicit {
                    self.set_status("No parameter info available");
                }
            }
        }
        true
    }

    /// Parameter Info for PHP editors outside the Python editor frame:
    /// shown after `(`/`,`, following the caret while open, drawn at it.
    pub(super) fn php_parameter_info_frame(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
        typed: &str,
        caret_rect: Option<Rect>,
    ) {
        if self.active != Some(i)
            || (self.php_native_tab() != Some(i) && self.tabs[i].state.language != Language::Blade)
        {
            return;
        }
        let tab = &self.tabs[i];
        let here = Some((
            tab.view.id,
            tab.state.doc.version(),
            tab.state.primary().head(),
        ));
        if self.settings.completion.show_parameter_info
            && (typed.ends_with('(')
                || typed.ends_with(',')
                || (self.param_info.is_some() && self.param_info_at != here))
        {
            self.php_parameter_info(false);
        }
        if self.param_info.is_some() {
            if let Some(rect) = caret_rect {
                self.draw_parameter_info_with_cycle(ui, rect);
            }
        }
    }

    /// Quick Documentation (Ctrl+Q) in a PHP editor.
    pub(super) fn php_native_documentation(&mut self) -> bool {
        if let Some(i) = self
            .active
            .filter(|i| self.tabs[*i].state.language == Language::Blade)
        {
            let caret = self.tabs[i].state.primary().head();
            return self.blade_php_documentation(i, caret);
        }
        let Some(i) = self.php_native_tab() else {
            return false;
        };
        let path = self.php_native_path(i);
        let db = self.php_db();
        let tab = &self.tabs[i];
        let caret = tab.state.primary().head();
        db.set_overlay(path.clone(), &tab.state.doc.text());
        match rustphp_semantic::php::docs::documentation(&db, &path, caret) {
            Some(doc) => {
                let origin = if doc.origin.is_empty() {
                    "PHP".to_string()
                } else {
                    doc.origin
                };
                self.show_language_server_documentation(i, caret, &doc.contents, origin);
            }
            None => self.set_status("No documentation found"),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn php_app(text: &str) -> (IdeApp, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.php");
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&path);
        (app, dir)
    }

    fn caret_at(app: &mut IdeApp, offset: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }

    #[test]
    fn method_lookup_matches_name_but_replaces_complete_declaration_header() {
        for explicit in [false, true] {
            let code = "<?php class Example { private function __ca }";
            let (mut app, _dir) = php_app(code);
            app.settings.completion.case_sensitive = true;
            let offset = code.find("__ca").unwrap() + "__ca".len();
            caret_at(&mut app, offset);
            assert!(app.open_php_completion(explicit, false));
            assert!(app.completion.visible);
            let index = app
                .completion
                .items
                .iter()
                .position(|item| item.label == "__callStatic")
                .unwrap();
            assert_eq!(
                usize::from(app.completion.prefix_start),
                code.find("private").unwrap()
            );
            app.completion.selected = index;
            app.accept_completion(false);
            let text = app.tabs[app.active.unwrap()].state.doc.text();
            assert!(
                text.contains(
                    "public static function __callStatic(string $name, array $arguments): mixed"
                ),
                "{text}"
            );
            assert!(!text.contains("private function"), "{text}");
        }
        assert_eq!(method_match_prefix("protected static function &sel"), "sel");
        assert_eq!(method_match_prefix("function "), "");
        assert_eq!(method_match_prefix("ordinary"), "ordinary");
    }

    #[test]
    fn native_completion_options_use_project_language_level() {
        let (app, dir) = php_app("<?php class Example { function }");
        let mut project = rustphp_project::php::project_settings::PhpProjectSettings::default();
        project.language_level = rustphp_project::php::PhpLanguageLevel::Php56;
        project.synchronize_with_composer = false;
        project.save(dir.path()).unwrap();
        assert_eq!(
            app.php_completion_options(true, false, false).php_version,
            (5, 6)
        );
        project.language_level = rustphp_project::php::PhpLanguageLevel::Php85;
        project.save(dir.path()).unwrap();
        assert_eq!(
            app.php_completion_options(true, false, false).php_version,
            (8, 5)
        );
    }

    const CODE: &str = "<?php\nnamespace App;\n\nclass User {\n    /** The display name. */\n    public function name(string $format = 'full'): string { return ''; }\n}\n\nclass Repo {\n    public function find(int $id, bool $lock = false): User {}\n}\n\n$repo = new Repo();\n$user = $repo->find(1);\n$user->\n";

    #[test]
    fn cold_php_db_indexes_only_the_current_saved_editor_as_a_bounded_overlay() {
        let (mut app, dir) = php_app("<?php namespace App; class Current {}\n");
        let other = dir.path().join("other.php");
        std::fs::write(&other, "<?php namespace App; class Other {}\n").unwrap();
        assert!(app.php_index.current().is_none());
        let db = app.php_db();
        assert!(db.class("App\\Current").is_some());
        assert!(db.class("App\\Other").is_none());
        app.open_file(&other);
        let db = app.php_db();
        assert!(db.class("App\\Other").is_some());
        assert!(db.class("App\\Current").is_none());
    }

    #[test]
    fn php_smart_completion_uses_known_comparison_operand_type() {
        let source = "<?php\nfunction compare(int $left, int $other, string $label): void { if ($left === ) {} }\n";
        let (mut app, _dir) = php_app(source);
        let at = source.find(" === ").unwrap() + " === ".len();
        caret_at(&mut app, at);
        app.open_smart_completion();
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert!(labels.contains(&"$other"), "{labels:?}");
        assert!(!labels.contains(&"$label"), "{labels:?}");
    }

    #[test]
    fn default_php_completion_offers_postfix_on_an_incomplete_expression() {
        let source = "<?php\nfunction check(): void {\n    $value = 3;\n    $value.if\n}\n";
        let (mut app, _dir) = php_app(source);
        app.settings.php_language_server =
            rustphp_settings::php_language_server::PhpLanguageServer::default();
        let at = source.find("$value.if").unwrap() + "$value.if".len();
        caret_at(&mut app, at);
        app.open_completion(true);
        assert!(app
            .completion
            .items
            .iter()
            .any(|item| { item.kind == CompletionKind::Postfix && item.label == "if" }));
        let top: Vec<_> = app
            .completion
            .items
            .iter()
            .take(10)
            .map(|item| item.label.as_str())
            .collect();
        assert!(
            top.contains(&"if"),
            "postfix template hidden behind unrelated symbols: {top:?}"
        );
        assert_eq!(
            app.completion.items[app.completion.selected].kind,
            CompletionKind::Postfix,
            "the popup must start on the contextual postfix suggestion"
        );
    }

    #[test]
    fn postfix_completion_uses_the_typed_key_after_a_php_expression() {
        let source = "<?php\nfunction check(): void {\n    $value = 3;\n    $value.if\n}\n";
        let (mut app, _dir) = php_app(source);
        let at = source.find("$value.if").unwrap() + "$value.if".len();
        caret_at(&mut app, at);
        assert!(app.open_php_completion(true, false));
        let postfix = app
            .completion
            .items
            .iter()
            .position(|item| item.kind == CompletionKind::Postfix && item.label == "if")
            .expect("PHP postfix key must be offered ahead of generic symbols");
        assert_eq!(usize::from(app.completion.prefix_start), at - 2);
        app.completion.selected = postfix;
        app.accept_completion(false);
        assert!(app.tabs[app.active.unwrap()]
            .state
            .doc
            .text()
            .contains("if ($value)"));
    }

    /// Off the UI thread: the request returns at once, the lookup opens when
    /// the worker's result arrives for the same editor state, and a result
    /// for a state the editor has left is dropped (its request issued again).
    #[test]
    fn background_completion_opens_only_for_the_requested_editor_state() {
        let (mut app, _dir) = php_app(CODE);
        app.php_native.async_in_tests = true;
        let ctx = egui::Context::default();
        let wait = |app: &mut IdeApp| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while app.php_native.completion_job.is_some()
                || app.php_native.completion_pending.is_some()
            {
                assert!(
                    std::time::Instant::now() < deadline,
                    "completion worker hung"
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
                app.poll_php_completion(&ctx);
            }
        };
        let at = CODE.rfind("$user->").unwrap() + "$user->".len();
        caret_at(&mut app, at);
        assert!(app.open_php_completion(true, false));
        assert!(
            !app.completion.visible,
            "the request must not block on the engine"
        );
        wait(&mut app);
        assert!(app.completion.visible);
        assert!(app.completion.items.iter().any(|item| item.label == "name"));
        // The caret moves before the result arrives: nothing opens for it.
        app.completion.visible = false;
        assert!(app.open_php_completion(true, false));
        caret_at(&mut app, at - 1);
        wait(&mut app);
        assert!(!app.completion.visible);
        // A request made while one runs is answered for the newest state.
        caret_at(&mut app, at);
        assert!(app.open_php_completion(true, false));
        assert!(app.open_php_completion(true, false));
        assert!(app.php_native.completion_pending.is_some());
        wait(&mut app);
        assert!(app.completion.visible);
        assert_eq!(app.completion.caret, TextSize::new(at as u32));
    }

    /// While the completion task runs, frames are not kept coming to poll
    /// for it (each would cost a full repaint while the engine needs the
    /// CPU): the task's end wakes the UI.
    #[test]
    fn a_running_completion_does_not_keep_frames_coming() {
        let script = super::super::php_typing_latency_tests::driver_script();
        let (mut app, _dir) = php_app(&script);
        app.php_native.async_in_tests = true;
        let ctx = egui::Context::default();
        // egui's first passes schedule their own repaint.
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .drop_without_applying_deltas();
        }
        caret_at(&mut app, script.len());
        assert!(app.open_php_completion(true, false));
        let poll = |app: &mut IdeApp| {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.poll_php_completion(ui.ctx())
            });
            let delay = output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map_or(std::time::Duration::MAX, |v| v.repaint_delay);
            output.drop_without_applying_deltas();
            delay
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let mut pending_polls = 0;
        loop {
            let delay = poll(&mut app);
            if !app.php_native.completion_busy() {
                break;
            }
            pending_polls += 1;
            assert!(
                delay >= std::time::Duration::from_millis(50),
                "polling a running completion asked for a frame after {delay:?}"
            );
            assert!(
                std::time::Instant::now() < deadline,
                "completion worker hung"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            pending_polls > 0,
            "the 5,000-line completion finished at once"
        );
        assert!(app.completion.visible);
    }

    #[test]
    fn native_completion_parameter_info_and_documentation_in_a_php_editor() {
        let (mut app, _dir) = php_app(CODE);
        let at = CODE.rfind("$user->").unwrap() + "$user->".len();
        caret_at(&mut app, at);
        assert!(app.open_php_completion(true, false));
        let labels: Vec<&str> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.as_str())
            .collect();
        assert!(labels.contains(&"name"), "{labels:?}");
        assert!(app.completion.visible);
        // Commit: `name()` with the caret inside its parentheses.
        app.completion.selected = app
            .completion
            .items
            .iter()
            .position(|i| i.label == "name")
            .unwrap();
        app.accept_completion(false);
        let i = app.active.unwrap();
        assert!(app.tabs[i].state.doc.text().contains("$user->name()\n"));
        // Parameter Info inside the call.
        app.update_param_info(true);
        let help = app.param_info.clone().expect("parameter info");
        assert_eq!(help.label, "User::name(string $format = 'full'): string");
        assert_eq!(help.active, Some(0));
        // Quick Documentation on the method name.
        let text = app.tabs[i].state.doc.text();
        caret_at(&mut app, text.rfind("name()").unwrap() + 1);
        assert!(app.php_native_documentation());
        let doc = app.quick_doc.clone().expect("documentation");
        assert_eq!(
            doc.signature,
            "public function name(string $format = 'full'): string"
        );
        assert!(doc
            .docstring
            .unwrap_or_default()
            .contains("The display name."));
    }

    #[test]
    fn native_php_overload_popup_tracks_named_arguments_and_manual_choice() {
        let source = "<?php namespace App;\n/** @method static find(int $id, string $by) */\nclass Repo { public function find(int $id) {} }\n(new Repo)->find(by: 'name', id: 1);\n";
        let (mut app, _dir) = php_app(source);
        let named = source.find("'name'").unwrap() + 1;
        caret_at(&mut app, named);
        app.update_param_info(true);
        let help = app.param_info.as_ref().expect("native Parameter Info");
        assert_eq!(help.overloads, 2);
        assert_eq!((help.active_signature, help.active), (1, Some(1)));
        assert!(help.label.contains("string $by"));

        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        for time in [0.0, 0.02] {
            ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    focused: true,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 650.0))),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.editor_area(ui));
                },
            )
            .drop_without_applying_deltas();
        }
        assert!(app.tabs[app.active.unwrap()]
            .view
            .caret_screen_rect
            .is_some());
        assert_eq!(app.param_info.as_ref().unwrap().active_signature, 1);

        app.update_param_info(true);
        assert_eq!(
            app.param_info.as_ref().unwrap().active_signature,
            0,
            "a second Ctrl+P cycles to the real declaration"
        );
        caret_at(&mut app, source.find("id: 1").unwrap() + "id: ".len());
        app.update_param_info(false);
        assert_eq!(
            app.param_info.as_ref().unwrap().active_signature,
            0,
            "manual choice survives moving within the same call"
        );
        assert_eq!(app.param_info.as_ref().unwrap().active, Some(0));
        caret_at(&mut app, source.rfind(";\n").unwrap() + 1);
        app.update_param_info(false);
        assert!(
            app.param_info.is_none(),
            "leaving the call closes the popup"
        );
        caret_at(&mut app, named);
        app.update_param_info(false);
        assert_eq!(
            app.param_info.as_ref().unwrap().active_signature,
            1,
            "a new popup chooses the named-argument overload again"
        );
    }

    #[test]
    fn completing_a_class_from_another_namespace_adds_its_import() {
        let code = "<?php\nnamespace App\\Http;\n\nuse App\\Models\\Post;\n\n$x = new Cli\n";
        let (mut app, dir) = php_app(code);
        // A second file declares the class (found through the open buffer).
        let other = dir.path().join("Client.php");
        std::fs::write(&other, "<?php\nnamespace Acme;\nclass Client { public function __construct(string $url) {} }\n").unwrap();
        app.open_file(&other);
        let main = app
            .tabs
            .iter()
            .position(|t| t.state.path.as_deref() == Some(&dir.path().join("main.php")))
            .unwrap();
        app.active = Some(main);
        // Unsaved edit of the other file is what the database sees.
        let o = app
            .tabs
            .iter()
            .position(|t| t.state.path.as_deref() == Some(&other))
            .unwrap();
        let end = app.tabs[o].state.doc.len();
        app.tabs[o]
            .state
            .apply_text_edits(vec![(TextRange::empty(end), "\n".into())], "edit");
        let db = app.php_db();
        let _ = db;
        caret_at(&mut app, code.len() - 1);
        assert!(app.open_php_completion(true, false));
        // Without an index, classes of other files are not candidates: the
        // file's own declarations and keywords still are.
        let labels: Vec<&str> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.as_str())
            .collect();
        assert!(
            !labels.contains(&"Client") || app.completion.imports.iter().any(|i| i.is_some()),
            "{labels:?}"
        );
        // The import path itself: a selected item carrying an import.
        app.completion.items = vec![CompletionItem {
            label: "Client".into(),
            kind: CompletionKind::Class,
            detail: "Acme".into(),
            insert: "Client()".into(),
            caret_offset: Some(7),
            priority: 25,
        }];
        app.completion.imports = vec![Some(("use".into(), "Acme\\Client".into()))];
        app.completion.selected = 0;
        app.completion.visible = true;
        app.accept_completion(false);
        let text = app.tabs[main].state.doc.text();
        assert!(
            text.contains("use Acme\\Client;\nuse App\\Models\\Post;"),
            "{text}"
        );
        assert!(text.contains("$x = new Client()\n"), "{text}");
        let caret = usize::from(app.tabs[main].state.primary().head());
        assert_eq!(&text[caret - "new Client(".len()..caret], "new Client(");
    }

    #[test]
    fn the_language_server_answers_when_chosen_for_code_insight() {
        let (mut app, _dir) = php_app(CODE);
        app.settings.php_language_server.engine =
            rustphp_settings::php_language_server::Engine::Intelephense;
        app.settings.php_language_server.lsp_code_insight = true;
        assert!(app.php_native_tab().is_none());
        assert!(!app.open_php_completion(true, false));
        assert!(!app.php_native_documentation());
        app.settings.php_language_server.lsp_code_insight = false;
        assert!(
            app.php_native_tab().is_some(),
            "native is the default with a server"
        );
    }
}

#[cfg(test)]
#[path = "php_model_helper_ui_tests.rs"]
mod model_helper_tests;
