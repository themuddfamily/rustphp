//! Laravel in the IDE (roadmap §8.1): completion and Ctrl+Click navigation
//! of route names, config keys, `.env` variables, views, translation keys
//! and container bindings in PHP files and Blade templates; unresolved-key
//! and route-parameter inspections; facade method navigation (`Cache::get`
//! → the cache manager); Tools › Run Artisan Command with command/option
//! completion and history; Laravel routes in the Endpoints tool window.
//! The model lives in `rustphp_semantic::php::laravel`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustphp_semantic::php::laravel::{
    self, artisan, context, KeyKind, LaravelIndex, LaravelProject, LaravelSettings,
};

use super::*;
use crate::a11y::{AccessibleCombo, DialogWindow};
use crate::endpoints_panel::{Endpoint, EndpointParam, ParamLocation};
use crate::i18n::tr_static;
use rustphp_semantic::endpoint_model::EndpointTarget;

/// How often the files behind the index are checked for changes.
const RESCAN: Duration = Duration::from_secs(2);

/// Laravel state of the open project.
#[derive(Default)]
pub(super) struct LaravelUi {
    /// `(root, project)` from the last detection, and when.
    project: Option<(PathBuf, Option<LaravelProject>)>,
    detected: Option<Instant>,
    /// The index and the file stamp it was built from.
    index: Option<(u64, Arc<LaravelIndex>)>,
    route_sources: Option<RouteSourcesKey>,
    checked: Option<Instant>,
    generation: u64,
    support_key: u64,
    validation: Option<(u64, Arc<laravel::validation::Index>)>,
    /// `(document identity, version, index generation)` the inspections ran for.
    inspected: Option<(rustphp_text::DocumentId, u64, u64)>,
    artisan: ArtisanPopup,
    /// Framework "Create …" fixes last offered in Alt+Enter (Laravel and
    /// Symfony), applied by title.
    pub(super) fix_plans: Vec<rustphp_core::file_fix::FileFix>,
}

impl LaravelUi {
    /// Rebuild the index on next use (files were created or changed).
    pub(super) fn invalidate(&mut self) {
        self.index = None;
        self.checked = None;
        self.inspected = None;
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RouteSourcesKey {
    root: PathBuf,
    level: Option<(u8, u8)>,
    documents: Vec<(PathBuf, rustphp_text::DocumentId, u64, usize, bool)>,
    complete: bool,
}
fn route_options(root: &Path) -> laravel::routes::AttributeRouteOptions {
    let (major, minor) = rustphp_project::php::PhpProjectSettings::load(root)
        .effective_level(root)
        .version();
    laravel::routes::AttributeRouteOptions {
        php_level: Some((major as u8, minor as u8)),
    }
}

/// Tools › Run Artisan Command.
#[derive(Default)]
struct ArtisanPopup {
    open: bool,
    input: String,
    selected: usize,
    /// Frames left to (re)take the keyboard focus: the action that opens
    /// the popup may hand the focus back to the editor on the next frame.
    focus: u8,
    commands: Option<(PathBuf, Vec<artisan::ArtisanCommand>)>,
    loading: Option<crossbeam_channel::Receiver<Result<Vec<artisan::ArtisanCommand>, String>>>,
    error: Option<String>,
    /// A `make:*` generator waiting for its name (dialog mode).
    generator: Option<Generator>,
}

struct Generator {
    command: artisan::ArtisanCommand,
    name: String,
    /// Flag options (`--model`…) with their state.
    flags: Vec<(String, String, bool)>,
}

/// A stamp of the files the index reads (paths, sizes and times).
fn files_stamp(root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut stack: Vec<PathBuf> = [
        "config",
        "routes",
        "lang",
        "resources",
        "public",
        "app",
        "bootstrap",
    ]
    .iter()
    .map(|d| root.join(d))
    .collect();
    let mut files: Vec<PathBuf> = [
        ".env",
        ".env.example",
        "composer.json",
        "composer.lock",
        "webpack.mix.js",
        "vendor/laravel/framework/src/Illuminate/Validation/Concerns/ValidatesAttributes.php",
    ]
    .iter()
    .map(|f| root.join(f))
    .collect();
    let mut budget = 20_000usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            budget = budget.saturating_sub(1);
            if budget == 0 {
                break;
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    for file in files {
        if let Ok(meta) = std::fs::metadata(&file) {
            file.hash(&mut hasher);
            meta.len().hash(&mut hasher);
            meta.modified().ok().hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Completion proposals for a key: prefix matches first, then substrings.
fn key_proposals(index: &LaravelIndex, kind: KeyKind, typed: &str) -> Vec<CompletionItem> {
    let lower = typed.to_lowercase();
    let mut prefix = Vec::new();
    let mut substring = Vec::new();
    for key in index.of_kind(kind) {
        let candidate = key.key.to_lowercase();
        let item = CompletionItem {
            label: key.key.as_str().into(),
            insert: key.key.clone(),
            detail: key.detail.clone(),
            kind: match kind {
                KeyKind::Route => CompletionKind::Function,
                KeyKind::Config | KeyKind::Env => CompletionKind::Constant,
                KeyKind::View => CompletionKind::Module,
                KeyKind::Translation => CompletionKind::Property,
                KeyKind::Container => CompletionKind::Class,
                KeyKind::InertiaPage | KeyKind::Livewire => CompletionKind::Module,
            },
            caret_offset: None,
            priority: 0,
        };
        if candidate.starts_with(&lower) {
            prefix.push(item);
        } else if candidate.contains(&lower) {
            substring.push(item);
        }
    }
    prefix.extend(substring);
    prefix
}

impl IdeApp {
    /// The Laravel application of the open project (re-detected every few
    /// seconds: composer.json and the Laravel settings may change).
    pub(super) fn laravel_project(&mut self) -> Option<LaravelProject> {
        let root = self.project.as_ref()?.root.clone();
        let stale = self
            .laravel_ui
            .detected
            .is_none_or(|t| t.elapsed() > RESCAN * 3)
            || self.laravel_ui.project.as_ref().map(|(r, _)| r) != Some(&root);
        if stale {
            self.laravel_ui.project = Some((root.clone(), laravel::detect(&root)));
            self.laravel_ui.detected = Some(Instant::now());
        }
        self.laravel_ui
            .project
            .as_ref()
            .and_then(|(_, p)| p.clone())
    }

    /// PHP/JSON inputs may live outside the project through provider settings.
    /// Keep every relevant open path as an override, even when its content is
    /// over budget: a tombstone prevents stale disk source from resurfacing.
    fn laravel_route_inputs(
        &self,
        root: &Path,
        options: &laravel::routes::AttributeRouteOptions,
        capture: bool,
    ) -> (RouteSourcesKey, BTreeMap<PathBuf, Arc<str>>) {
        let mut key = RouteSourcesKey {
            root: root.into(),
            level: options.php_level,
            documents: Vec::new(),
            complete: true,
        };
        let mut overlays = BTreeMap::new();
        let mut bytes = 0usize;
        for tab in &self.tabs {
            let Some(path) = &tab.state.path else {
                continue;
            };
            let json = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if tab.state.language != Language::Php
                && !json
                && !rustphp_syntax::php::is_php_file(path.to_str().unwrap_or(""))
            {
                continue;
            }
            if key.documents.len() >= 4096 {
                key.complete = false;
                break;
            }
            let length = usize::from(tab.state.doc.len());
            key.documents.push((
                path.clone(),
                tab.state.doc.identity(),
                tab.state.doc.version(),
                length,
                tab.state.is_large_file(),
            ));
            if capture {
                let text: Arc<str> = if !tab.state.is_large_file()
                    && length <= 2 * 1024 * 1024
                    && bytes
                        .checked_add(length)
                        .is_some_and(|n| n <= 16 * 1024 * 1024)
                {
                    bytes += length;
                    Arc::from(tab.state.doc.text())
                } else {
                    Arc::from(if json {
                        "{invalid oversized route overlay"
                    } else {
                        "<?php \0"
                    })
                };
                overlays.insert(path.clone(), text);
            }
        }
        (key, overlays)
    }

    /// Base files keep their two-second stamp policy. Route source versions
    /// and the effective project PHP level refresh the route subset immediately.
    pub(super) fn laravel_index(&mut self) -> Option<Arc<LaravelIndex>> {
        let project = self.laravel_project()?;
        let options = route_options(&project.root);
        let (key, _) = self.laravel_route_inputs(&project.root, &options, false);
        let due = self.laravel_ui.checked.is_none_or(|t| t.elapsed() > RESCAN)
            || self
                .laravel_ui
                .index
                .as_ref()
                .is_none_or(|(_, index)| index.root != project.root);
        let stamp = if due {
            self.laravel_ui.checked = Some(Instant::now());
            files_stamp(&project.root)
        } else {
            self.laravel_ui
                .index
                .as_ref()
                .map(|(stamp, _)| *stamp)
                .unwrap_or(0)
        };
        let rebuild = self
            .laravel_ui
            .index
            .as_ref()
            .is_none_or(|(old, index)| *old != stamp || index.root != project.root);
        if rebuild || self.laravel_ui.route_sources.as_ref() != Some(&key) {
            let (_, overlays) = self.laravel_route_inputs(&project.root, &options, true);
            let mut index = if rebuild {
                LaravelIndex::build_with_route_options(&project.root, &overlays, &options)
            } else {
                let mut index = self.laravel_ui.index.as_ref().unwrap().1.as_ref().clone();
                index.refresh_route_sources(&overlays, &options);
                index
            };
            if !key.complete {
                index.routes.clear();
                index.keys.retain(|key| key.kind != KeyKind::Route);
            }
            self.laravel_ui.index = Some((stamp, Arc::new(index)));
            self.laravel_ui.route_sources = Some(key);
            self.laravel_ui.generation += 1;
        }
        self.laravel_ui
            .index
            .as_ref()
            .map(|(_, index)| index.clone())
    }

    fn laravel_validation_index(
        &mut self,
        overlays: &[(PathBuf, String)],
    ) -> Option<Arc<laravel::validation::Index>> {
        use std::hash::{Hash, Hasher};
        let project = self.laravel_project()?;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        project.root.hash(&mut hash);
        self.laravel_ui
            .index
            .as_ref()
            .map(|(stamp, _)| stamp)
            .hash(&mut hash);
        for (path, text) in overlays {
            let known_definition = self
                .laravel_ui
                .validation
                .as_ref()
                .is_some_and(|(_, index)| index.rules.iter().any(|rule| &rule.file == path));
            if path.starts_with(project.root.join("app/Providers"))
                || path.starts_with(project.root.join("bootstrap"))
                || path.starts_with(project.root.join("routes"))
                || path.ends_with("Validation/Concerns/ValidatesAttributes.php")
                || text.contains("extend")
                || known_definition
            {
                path.hash(&mut hash);
                text.hash(&mut hash);
            }
        }
        let key = hash.finish();
        if self
            .laravel_ui
            .validation
            .as_ref()
            .is_none_or(|(current, _)| *current != key)
        {
            self.laravel_ui.validation = Some((
                key,
                Arc::new(laravel::validation::Index::build(&project.root, overlays)),
            ));
        }
        self.laravel_ui
            .validation
            .as_ref()
            .map(|(_, index)| index.clone())
    }

    /// The key string at `offset` of the active PHP file or Blade template.
    fn laravel_key_at(&self, offset: usize) -> Option<context::KeyContext> {
        let tab = self.tabs.get(self.active?)?;
        if usize::from(tab.state.doc.len()) > 2 * 1024 * 1024 {
            return None;
        }
        let text = tab.state.doc.text();
        match tab.state.language {
            Language::Php => context::key_context(&text, offset),
            Language::Blade => context::blade_key_context(&text, offset),
            _ => None,
        }
    }

    /// Completion of route names, config keys, `.env` variables, views,
    /// translation keys and container bindings inside their strings.
    pub(super) fn open_laravel_completion(&mut self, explicit: bool) -> bool {
        let Some(index) = self.active else {
            return false;
        };
        if !matches!(
            self.tabs[index].state.language,
            Language::Php | Language::Blade
        ) {
            return false;
        }
        let caret = usize::from(self.tabs[index].state.primary().head());
        let Some(laravel) = self.laravel_index() else {
            return false;
        };
        let text = self.tabs[index].state.doc.text();
        let action =
            self.laravel_action_lookup(index, TextSize::new(caret as u32), &laravel, false);
        let (start, items) = if let Some((range, items, _)) = action {
            (usize::from(range.start()), items)
        } else if self.tabs[index].state.language == Language::Php {
            if let Some(rule) = laravel::validation::at(&text, caret) {
                let overlays = self.frontend_source_overlays();
                let Some(rules) = self.laravel_validation_index(&overlays) else {
                    return false;
                };
                let start = usize::from(rule.range.start());
                let typed = &text[start..caret];
                let items = rules
                    .rules
                    .iter()
                    .filter(|rule| rule.name.starts_with(typed))
                    .take(500)
                    .map(|rule| CompletionItem {
                        label: rule.name.as_str().into(),
                        insert: rule.name.clone(),
                        detail: if rule.custom {
                            crate::i18n::tr_static("Laravel custom validation rule")
                        } else {
                            crate::i18n::tr_static("Laravel validation rule")
                        }
                        .into(),
                        kind: CompletionKind::Function,
                        caret_offset: None,
                        priority: 0,
                    })
                    .collect();
                (start, items)
            } else {
                let Some(ctx) = self.laravel_key_at(caret) else {
                    return false;
                };
                let start = usize::from(ctx.range.start());
                (
                    start,
                    key_proposals(&laravel, ctx.kind, &text[start..caret.max(start)]),
                )
            }
        } else {
            let Some(ctx) = self.laravel_key_at(caret) else {
                return false;
            };
            let start = usize::from(ctx.range.start());
            (
                start,
                key_proposals(&laravel, ctx.kind, &text[start..caret.max(start)]),
            )
        };
        if items.is_empty() {
            return explicit;
        }
        let tab = &self.tabs[index];
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; items.len()],
            items,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: TextSize::new(start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.completion_ui.paths = true;
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    /// Request-local native action context, using the same Blade projection and
    /// editor overlays as native PHP. No action or route-name key cache is reused.
    fn laravel_action_lookup(
        &mut self,
        i: usize,
        caret: TextSize,
        index: &LaravelIndex,
        navigate: bool,
    ) -> Option<(
        rustphp_core::TextRange,
        Vec<CompletionItem>,
        Option<rustphp_semantic::php::model::Location>,
    )> {
        use laravel::actions::{ActionProject, ActionSlot};
        let language = self.tabs.get(i)?.state.language;
        if !matches!(language, Language::Php | Language::Blade) {
            return None;
        }
        let mut paths: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| t.state.language == Language::Php && !t.state.is_large_file())
            .filter_map(|t| t.state.path.clone())
            .take(128)
            .collect();
        let options = route_options(&index.root);
        let (key, overlays) = self.laravel_route_inputs(&index.root, &options, true);
        if !key.complete {
            return None;
        }
        let mut aliases = index.container.class_aliases.clone();
        if let Some(source) = overlays.get(&index.root.join("config/app.php")) {
            // Dynamic/partial aliases cannot retain stale cached URL/Redirect identities.
            if source.contains("'aliases'") || source.contains("\"aliases\"") {
                aliases.remove("URL");
                aliases.remove("Redirect");
                aliases.extend(laravel::facades::config_aliases(source));
            }
        }
        let query = |db: &rustphp_semantic::php::PhpDb,
                     path: &std::path::Path,
                     offset: TextSize,
                     paths: &[PathBuf]| {
            let project = ActionProject {
                db,
                routes: &[],
                facade_aliases: &aliases,
                source_paths: paths,
                cancellation: None,
            };
            let context = project.context(path, offset)?;
            let routes =
                laravel::routes::project_routes_with_options(&index.root, &overlays, &options);
            let project = ActionProject {
                routes: &routes,
                ..project
            };
            let location = if navigate {
                project.resolve(&context)
            } else {
                None
            };
            let is_class = matches!(&context.slot, ActionSlot::Controller);
            let items = if navigate {
                Vec::new()
            } else {
                project
                    .complete(&context)
                    .into_iter()
                    .map(|target| CompletionItem {
                        label: target.name.as_str().into(),
                        insert: target.insert,
                        detail: target.detail,
                        kind: if is_class {
                            CompletionKind::Class
                        } else {
                            CompletionKind::Method
                        },
                        caret_offset: None,
                        priority: 0,
                    })
                    .collect()
            };
            Some((context.range, items, location))
        };
        if language == Language::Blade {
            let session = self.blade_session(i, None)?;
            let (range, items, location) =
                query(&session.db, &session.path, session.offset(caret)?, &paths)?;
            Some((
                session.projection.host_range(range)?,
                items,
                location.and_then(|l| session.location(l)),
            ))
        } else {
            let path = self.tabs[i].state.path.clone().unwrap_or_else(|| {
                PathBuf::from(format!("untitled-{}.php", self.tabs[i].view.id.value()))
            });
            paths.push(path.clone());
            let db = self.php_db();
            if self.tabs[i].state.path.is_none() {
                let fork = rustphp_semantic::php::PhpDb::new(db.source().clone());
                fork.set_model_helper_policy(db.model_helper_policy());
                for tab in self
                    .tabs
                    .iter()
                    .filter(|t| t.state.language == Language::Php && !t.state.is_large_file())
                    .take(128)
                {
                    if let Some(path) = &tab.state.path {
                        fork.set_overlay(path, &tab.state.doc.text());
                    }
                }
                fork.set_overlay(&path, &self.tabs[i].state.doc.text());
                for extension in self.php_framework_extensions() {
                    fork.add_extension(extension);
                }
                query(&fork, &path, caret, &paths)
            } else {
                query(&db, &path, caret, &paths)
            }
        }
    }

    /// Ctrl+Click / Go to Declaration on a key string, a container binding
    /// or a facade method.
    pub(super) fn laravel_navigation(&mut self, offset: TextSize) -> bool {
        if let Some(i) = self.active.filter(|i| {
            matches!(
                self.tabs[*i].state.language,
                Language::Php | Language::Blade
            )
        }) {
            if let Some(index) = self.laravel_index() {
                if let Some((_, _, Some(location))) =
                    self.laravel_action_lookup(i, offset, &index, true)
                {
                    self.navigate_to(&location.path, location.range);
                    return true;
                }
            }
        }
        let offset = usize::from(offset);
        if let Some(tab) = self
            .active
            .and_then(|index| self.tabs.get(index))
            .filter(|tab| tab.state.language == Language::Php)
        {
            if let Some(context) = laravel::validation::at(&tab.state.doc.text(), offset) {
                let overlays = self.frontend_source_overlays();
                if let Some(index) = self.laravel_validation_index(&overlays) {
                    if let Some(rule) = index
                        .find(&context.name)
                        .filter(|rule| !rule.file.as_os_str().is_empty())
                    {
                        self.navigate_to(&rule.file, rule.range);
                        return true;
                    }
                }
                self.set_status(format!(
                    "No static declaration for validation rule '{}'",
                    context.name
                ));
                return true;
            }
        }
        if let Some(ctx) = self.laravel_key_at(offset) {
            let Some(laravel) = self.laravel_index() else {
                return false;
            };
            if ctx.kind == KeyKind::Container {
                let classes = laravel.container.resolve(&ctx.value);
                if self.navigate_to_php_class(&classes) {
                    return true;
                }
            }
            let mut found = laravel.find(ctx.kind, &ctx.value);
            // The application's locale (`config/app.php`) first.
            let locale = laravel
                .find(KeyKind::Config, "app.locale")
                .first()
                .map(|k| k.detail.trim_matches(|c| c == '\'' || c == '"').to_string())
                .filter(|l| !l.is_empty() && !l.contains('('))
                .unwrap_or_else(|| "en".into());
            found.sort_by_key(|k| !k.detail.starts_with(&format!("{locale}:")));
            match found.first() {
                Some(key) if !key.file.as_os_str().is_empty() => {
                    let (file, range) = (key.file.clone(), key.range);
                    self.navigate_to(&file, range);
                }
                _ => self.set_status(format!(
                    "Cannot find the declaration of {} '{}'",
                    ctx.kind.label(),
                    ctx.value
                )),
            }
            return true;
        }
        self.facade_navigation(offset)
    }

    /// Opens the first of `classes` the PHP index knows.
    fn navigate_to_php_class(&mut self, classes: &[String]) -> bool {
        let Some(build) = self.php_index.current() else {
            return false;
        };
        for class in classes {
            if let Some(hit) = build.index.class(class, &build.plan.filter) {
                let path = hit.file.path.clone();
                let range = TextRange::new(
                    TextSize::new(hit.symbol.start),
                    TextSize::new(hit.symbol.end),
                );
                self.navigate_to(&path, range);
                return true;
            }
        }
        false
    }

    /// `Facade::method` → the method of the service behind the facade
    /// (accessor binding, then `@see` classes, through their supertypes).
    fn facade_navigation(&mut self, offset: usize) -> bool {
        let Some(i) = self.active else { return false };
        if self.tabs[i].state.language != Language::Php {
            return false;
        }
        let text = self.tabs[i].state.doc.text();
        let (tokens, _) = rustphp_syntax::php::tokenize(&text);
        use rustphp_syntax::php::PhpTokenKind as T;
        let significant: Vec<_> = tokens.iter().filter(|t| !t.kind.is_trivia()).collect();
        let Some(at) = significant.iter().position(|t| {
            usize::from(t.range.start()) <= offset
                && offset <= usize::from(t.range.end())
                && t.kind.is_name()
        }) else {
            return false;
        };
        if at < 2
            || significant[at - 1].kind != T::DoubleColon
            || !significant[at - 2].kind.is_name()
        {
            return false;
        }
        let method = &text[significant[at].range];
        let written = &text[significant[at - 2].range];
        let Some(laravel) = self.laravel_index() else {
            return false;
        };
        let Some(build) = self.php_index.current() else {
            return false;
        };
        let filter = &build.plan.filter;
        let imports = laravel::Imports::parse(&text);
        let mut class = imports.resolve(written);
        if build.index.class(&class, filter).is_none() {
            match laravel
                .container
                .class_aliases
                .get(written.trim_start_matches('\\'))
            {
                Some(target) => class = target.clone(),
                None => return false,
            }
        }
        let Some(facade) = build.index.class(&class, filter) else {
            return false;
        };
        let Ok(source) = std::fs::read_to_string(&facade.file.path) else {
            return false;
        };
        let targets = laravel.container.facade_targets(&source);
        if targets.is_empty() {
            return false;
        }
        // Breadth-first through each target's supertypes.
        let mut queue: std::collections::VecDeque<String> = targets.into_iter().collect();
        let mut seen = std::collections::HashSet::new();
        while let Some(class) = queue.pop_front() {
            if !seen.insert(class.to_ascii_lowercase()) || seen.len() > 64 {
                continue;
            }
            let suffix = format!("::{}", method.to_ascii_lowercase());
            if let Some(hit) = build
                .index
                .members(&class, filter)
                .into_iter()
                .find(|m| m.symbol.fqn.to_ascii_lowercase().ends_with(&suffix))
            {
                let path = hit.file.path.clone();
                let range = TextRange::new(
                    TextSize::new(hit.symbol.start),
                    TextSize::new(hit.symbol.end),
                );
                self.navigate_to(&path, range);
                return true;
            }
            if let Some(hit) = build.index.class(&class, filter) {
                queue.extend(
                    hit.symbol
                        .extends
                        .iter()
                        .chain(&hit.symbol.implements)
                        .chain(&hit.symbol.uses)
                        .cloned(),
                );
            }
        }
        false
    }

    /// Per frame: inspections of the active PHP file / Blade template and
    /// the Run Artisan Command popup.
    pub(super) fn poll_laravel(&mut self, ctx: &egui::Context) {
        self.laravel_inspections();
        self.artisan_popup(ctx);
    }

    fn laravel_inspections(&mut self) {
        let Some(i) = self.active else { return };
        let Some(tab) = self.tabs.get(i) else { return };
        if !matches!(tab.state.language, Language::Php | Language::Blade)
            || usize::from(tab.state.doc.len()) > 2 * 1024 * 1024
        {
            return;
        }
        let root = self.project_root();
        if !tab
            .state
            .path
            .as_deref()
            .is_some_and(|p| p.starts_with(&root))
        {
            return;
        }
        let Some(laravel) = self.laravel_index() else {
            return;
        };
        let overlays = self.frontend_source_overlays();
        let rules = self.laravel_validation_index(&overlays);
        {
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            for (path, text) in &overlays {
                path.hash(&mut hash);
                text.hash(&mut hash);
            }
            let support_key = hash.finish();
            if self.laravel_ui.support_key != support_key {
                self.laravel_ui.support_key = support_key;
                self.laravel_ui.generation += 1;
            }
        }
        let tab = &mut self.tabs[i];
        let key = (
            tab.state.doc.identity(),
            tab.state.doc.version(),
            self.laravel_ui.generation,
        );
        if self.laravel_ui.inspected == Some(key) {
            return;
        }
        self.laravel_ui.inspected = Some(key);
        let text = tab.state.doc.text();
        let keys = if tab.state.language == Language::Blade {
            context::blade_key_strings(&text)
        } else {
            context::key_strings(&text)
        };
        let extra = if tab.state.language == Language::Php {
            rules
                .map(|rules| rules.problems(&laravel::validation::contexts(&text)))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let diagnostics = laravel::problems(&laravel, &keys)
            .into_iter()
            .chain(extra)
            .chain(rustphp_semantic::php::frontend::asset_problems(
                &root, &text, &overlays,
            ))
            .map(|p| {
                let severity = if p.message.starts_with("Route") || p.message.starts_with("View") {
                    rustphp_core::Severity::Warning
                } else {
                    rustphp_core::Severity::WeakWarning
                };
                let code = if p.message.starts_with("Missing required") {
                    "LaravelRouteParameters"
                } else {
                    "LaravelUnresolvedKey"
                };
                rustphp_core::Diagnostic::new(p.range, severity, code, p.message)
            })
            .collect();
        tab.state.framework_diagnostics = Some((tab.state.doc.version(), diagnostics));
    }

    /// Laravel routes for the Endpoints tool window.
    pub(super) fn laravel_endpoints(&mut self) -> Vec<Endpoint> {
        let Some(laravel) = self.laravel_index() else {
            return Vec::new();
        };
        laravel
            .routes
            .iter()
            .map(|r| Endpoint {
                framework: "Laravel",
                methods: r.methods.iter().filter(|m| *m != "HEAD").cloned().collect(),
                path: if r.uri == "/" {
                    "/".into()
                } else {
                    format!("/{}", r.uri)
                },
                handler: match &r.name {
                    Some(name) => format!("{} ({name})", r.action),
                    None => r.action.clone(),
                },
                file: r.file.clone(),
                line: r.line,
                params: r
                    .parameters()
                    .into_iter()
                    .map(|(name, optional)| EndpointParam {
                        name,
                        location: ParamLocation::Path,
                        annotation: if optional {
                            "optional".into()
                        } else {
                            String::new()
                        },
                    })
                    .collect(),
                body: None,
                target: Some(EndpointTarget {
                    domain: r.details.domain.clone(),
                    defaults: r.details.defaults.clone(),
                }),
            })
            .collect()
    }

    /// How many route files the routes come from.
    pub(super) fn laravel_route_files(&mut self) -> usize {
        self.laravel_index()
            .map(|index| {
                index
                    .routes
                    .iter()
                    .map(|r| r.file.clone())
                    .collect::<std::collections::HashSet<_>>()
                    .len()
            })
            .unwrap_or(0)
    }

    /// Settings › PHP › Frameworks: Laravel detection, Artisan and helpers.
    pub(super) fn page_php_frameworks(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        ui.heading(tr_static("Frameworks"));
        ui.label(
            egui::RichText::new(tr_static(
                "Laravel, Symfony, WordPress, Drupal and Joomla support.",
            ))
            .color(dim),
        );
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            ui.label(
                egui::RichText::new(tr_static("Open a project to configure frameworks."))
                    .color(dim),
            );
            return;
        };
        ui.add_space(6.0);
        ui.label(egui::RichText::new("Laravel").strong());
        let mut settings = LaravelSettings::load(&root);
        let before = settings.clone();
        // Detection without the override.
        let detected = {
            root.join("vendor/laravel/framework").is_dir()
                || std::fs::read_to_string(root.join("composer.json"))
                    .is_ok_and(|t| t.contains("\"laravel/framework\""))
        };
        egui::Grid::new("laravel-settings")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr_static("Support:"));
                let mut mode = match settings.enabled {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                egui::ComboBox::from_id_salt("laravel-enabled")
                    .selected_text(match mode {
                        0 => {
                            if detected {
                                tr_static("Detect (detected)")
                            } else {
                                tr_static("Detect (not detected)")
                            }
                        }
                        1 => tr_static("Enabled"),
                        _ => tr_static("Disabled"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut mode, 0, tr_static("Detect from composer.json"));
                        ui.selectable_value(&mut mode, 1, tr_static("Enabled"));
                        ui.selectable_value(&mut mode, 2, tr_static("Disabled"));
                    })
                    .response
                    .combo_named(tr_static("Laravel support"));
                settings.enabled = match mode {
                    0 => None,
                    1 => Some(true),
                    _ => Some(false),
                };
                ui.end_row();
                ui.label(tr_static("Artisan script:"));
                ui.add(egui::TextEdit::singleline(&mut settings.artisan).desired_width(260.0));
                ui.end_row();
            });
        let sail = rustphp_run::php::framework_console::sail_script(&root);
        ui.add_enabled(
            sail.is_some(),
            egui::Checkbox::new(
                &mut settings.sail,
                tr_static("Run Artisan through Laravel Sail (vendor/bin/sail artisan …)"),
            ),
        )
        .on_disabled_hover_text(tr_static("vendor/bin/sail is not installed"));
        ui.checkbox(
            &mut settings.generator_dialogs,
            tr_static("make:* generators ask for the class name in a dialog"),
        );
        ui.checkbox(
            &mut settings.use_ide_helpers,
            tr_static("Use _ide_helper.php / .reference-ide.meta.php when present"),
        );
        ui.label(tr_static(
            "Generated Eloquent model helper files (one project-relative path per line)",
        ));
        let mut helper_files = settings.model_helper_files.join("\n");
        if ui
            .add(
                egui::TextEdit::multiline(&mut helper_files)
                    .desired_rows(2)
                    .desired_width(360.0),
            )
            .changed()
        {
            settings.model_helper_files = helper_files
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
        }
        ui.label(tr_static("Generated model helpers add documentation to real models; they never replace model source"));
        if settings != before {
            if let Err(e) = settings.save(&root) {
                self.set_status(format!("Cannot save the Laravel settings: {e}"));
            }
            self.laravel_ui.detected = None;
            self.laravel_ui.checked = None;
            self.reset_php_framework_extensions();
        }
        self.eloquent_schema_settings_ui(ui, &root);
        match self.laravel_project() {
            Some(project) => {
                let routes = self.laravel_endpoints().len();
                let route_files = self.laravel_route_files();
                let index = self.laravel_index();
                let (configs, views) = index
                    .map(|i| {
                        (
                            i.of_kind(KeyKind::Config).count(),
                            i.of_kind(KeyKind::View).count(),
                        )
                    })
                    .unwrap_or_default();
                ui.label(
                    egui::RichText::new(format!(
                        "Laravel {} · {routes} routes in {route_files} files · {configs} config keys · {views} views",
                        project.version.as_deref().unwrap_or("(version unknown)")
                    ))
                    .color(dim),
                );
                if ui.button(Action::RunArtisanCommand.text()).clicked() {
                    self.open_artisan_popup();
                }
            }
            None => {
                ui.label(
                    egui::RichText::new(tr_static("Laravel support is off for this project."))
                        .color(dim),
                );
            }
        }
    }

    // ===== Artisan ==========================================================

    /// Tools › Run Artisan Command.
    pub(super) fn open_artisan_popup(&mut self) {
        let Some(project) = self.laravel_project() else {
            self.set_status("Run Artisan Command: the project is not a Laravel application");
            return;
        };
        let popup = &mut self.laravel_ui.artisan;
        popup.open = true;
        popup.focus = 5;
        popup.input.clear();
        popup.selected = 0;
        popup.generator = None;
        if popup
            .commands
            .as_ref()
            .is_none_or(|(root, _)| *root != project.root)
            && popup.loading.is_none()
        {
            self.load_artisan_commands(&project.root);
        }
    }

    /// `php artisan` through the project interpreter (local or remote).
    fn artisan_command(
        &mut self,
        root: &Path,
        args: &[String],
    ) -> Result<std::process::Command, String> {
        let settings = LaravelSettings::load(root);
        let artisan = settings.artisan_path(root);
        let mut argv = vec![artisan.display().to_string()];
        argv.extend(args.iter().cloned());
        match self.composer_launcher(root) {
            Some(launcher) => {
                let mapped: Vec<String> = std::iter::once(launcher.map_path(&artisan)?)
                    .chain(args.iter().cloned())
                    .collect();
                launcher.command(&launcher.php(), &mapped, root)
            }
            None if rustphp_project::php::PhpProjectSettings::load(root)
                .interpreter
                .is_some() =>
            {
                Err("Configured PHP interpreter is unavailable for Artisan".into())
            }
            None => {
                let mut command = std::process::Command::new("php");
                command.args(&argv).current_dir(root);
                Ok(command)
            }
        }
    }

    /// Lists the commands in the background (`artisan list --format=json`).
    fn load_artisan_commands(&mut self, root: &Path) {
        // Artisan boots the application: never in safe mode.
        if self.project_safe_mode() {
            self.laravel_ui.artisan.error =
                Some("The project is not trusted: Artisan is not run in safe mode".into());
            return;
        }
        let mut command = match self.artisan_command(root, &["list".into(), "--format=json".into()])
        {
            Ok(command) => command,
            Err(error) => {
                self.laravel_ui.artisan.error = Some(error);
                return;
            }
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let result = command
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|e| format!("Cannot run Artisan: {e}"))
                .and_then(|output| {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    artisan::parse_list_json(&stdout).map_err(|e| {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        format!("artisan list failed: {e} {}", stderr.trim())
                    })
                });
            let _ = tx.send(result);
            drop(root);
        });
        self.laravel_ui.artisan.loading = Some(rx);
        self.laravel_ui.artisan.error = None;
        self.laravel_ui.artisan.commands = Some((self.project_root(), Vec::new()));
    }

    /// An Artisan run configuration for a command line (`command [arguments]`),
    /// through Sail when Settings › PHP › Frameworks › Laravel says so and
    /// `vendor/bin/sail` exists.
    pub(super) fn artisan_run_config(&self, line: &str) -> Option<RunConfig> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let root = self.project_root();
        let settings = LaravelSettings::load(&root);
        let artisan = settings.artisan_path(&root);
        let (command, arguments) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(c, a)| (c, a.trim()));
        Some(rustphp_run::php::framework_console::artisan_run_config(
            &artisan,
            &root,
            command,
            arguments,
            settings.sail,
        ))
    }

    /// Saves a command line as a permanent Artisan run configuration and opens
    /// the Run/Debug Configurations dialog on it.
    pub(super) fn create_artisan_run_configuration(&mut self, line: &str) {
        let Some(mut cfg) = self.artisan_run_config(line) else {
            return;
        };
        cfg.temporary = false;
        let Some(project) = self.project.as_mut() else {
            self.set_status("Open a project to create a run configuration");
            return;
        };
        let name = project.run_configs.add_new(cfg);
        let saved = project.run_configs.save(&project.root);
        if let Err(error) = saved {
            self.set_status(error.to_string());
        } else {
            self.set_status(format!("Created the Artisan run configuration \"{name}\""));
        }
        self.dialog = Dialog::RunConfigurations;
    }

    /// Runs a command line in the Run tool window and remembers it.
    pub(super) fn run_artisan(&mut self, line: &str) {
        if self.project_safe_mode() {
            self.set_status("The project is not trusted: Artisan is not run in safe mode");
            return;
        }
        let root = self.project_root();
        let words = artisan::split_command_line(line);
        if words.is_empty() {
            return;
        }
        let mut settings = LaravelSettings::load(&root);
        settings.remember(line);
        let _ = settings.save(&root);
        let sail =
            settings.sail && rustphp_run::php::framework_console::sail_script(&root).is_some();
        let local = self.composer_launcher(&root).is_none()
            && rustphp_project::php::PhpProjectSettings::load(&root)
                .interpreter
                .is_none();
        if sail || local {
            // Sail runs the command in the application container; a local
            // `php artisan` runs as a temporary Artisan run configuration
            // (Run tool window tab "artisan <command>", rerunnable, editable).
            // Remote/Docker interpreters keep the path-mapped launcher below.
            if let Some(cfg) = self.artisan_run_config(line) {
                self.launch_context(cfg, crate::run_context::RunMode::Run);
                self.laravel_ui.checked = None;
            }
            return;
        }
        let command = match self.artisan_command(&root, &words) {
            Ok(command) => command,
            Err(error) => {
                self.set_status(error);
                return;
            }
        };
        let spec = crate::run_anything::CommandSpec {
            program: PathBuf::from(command.get_program()),
            args: command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
            cwd: command
                .get_current_dir()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone()),
            env: command
                .get_envs()
                .filter_map(|(k, v)| {
                    Some((
                        k.to_string_lossy().into_owned(),
                        v?.to_string_lossy().into_owned(),
                    ))
                })
                .collect(),
        };
        self.spawn_command_session(&format!("artisan {line}"), spec);
        // Generators and migrations change the files the index reads.
        self.laravel_ui.checked = None;
    }

    fn artisan_popup(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.laravel_ui.artisan.loading {
            if let Ok(result) = rx.try_recv() {
                self.laravel_ui.artisan.loading = None;
                match result {
                    Ok(commands) => {
                        let root = self.project_root();
                        self.laravel_ui.artisan.commands = Some((root, commands));
                    }
                    Err(e) => {
                        self.laravel_ui.artisan.commands = None;
                        self.laravel_ui.artisan.error = Some(e);
                    }
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if !self.laravel_ui.artisan.open {
            return;
        }
        let root = self.project_root();
        let history = LaravelSettings::load(&root).history;
        let theme = self.theme.clone();
        let mut run: Option<String> = None;
        let mut save: Option<String> = None;
        let mut close = false;
        let mut start_generator: Option<artisan::ArtisanCommand> = None;
        let popup = &mut self.laravel_ui.artisan;
        let commands: &[artisan::ArtisanCommand] = popup
            .commands
            .as_ref()
            .map(|(_, c)| c.as_slice())
            .unwrap_or(&[]);
        let screen = ctx.content_rect();
        egui::Window::new(tr_static("Run Artisan Command"))
            .id(egui::Id::new("laravel-artisan-popup"))
            .collapsible(false)
            .resizable(false)
            .fixed_pos(egui::pos2(screen.center().x - 260.0, screen.top() + 80.0))
            .fixed_size(egui::vec2(520.0, 320.0))
            .show_modal(ctx, |ui| {
                if let Some(generator) = &mut popup.generator {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} — {}",
                            generator.command.name, generator.command.description
                        ))
                        .strong(),
                    );
                    ui.horizontal(|ui| {
                        ui.label(tr_static("Name:"));
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut generator.name)
                                .desired_width(360.0)
                                .hint_text("e.g. Blog/PostController"),
                        );
                        if popup.focus > 0 {
                            response.request_focus();
                            popup.focus -= 1;
                        }
                    });
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .show(ui, |ui| {
                            for (name, description, on) in &mut generator.flags {
                                ui.checkbox(on, name.as_str())
                                    .on_hover_text(description.as_str());
                            }
                        });
                    ui.horizontal(|ui| {
                        let ready = !generator.name.trim().is_empty();
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui
                            .add_enabled(ready, egui::Button::new(tr_static("Run")))
                            .clicked()
                            || (ready && enter)
                        {
                            let mut line = format!(
                                "{} {}",
                                generator.command.name,
                                quote_word(generator.name.trim())
                            );
                            for (name, _, on) in &generator.flags {
                                if *on {
                                    line.push(' ');
                                    line.push_str(name);
                                }
                            }
                            run = Some(line);
                        }
                        if ui.button(tr_static("Cancel")).clicked() {
                            close = true;
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                    return;
                }
                let response = ui.add(
                    egui::TextEdit::singleline(&mut popup.input)
                        .desired_width(f32::INFINITY)
                        .hint_text("command [arguments] [--options]"),
                );
                if popup.focus > 0 {
                    response.request_focus();
                    popup.focus -= 1;
                }
                if response.changed() {
                    popup.selected = 0;
                }
                let proposals: Vec<(String, String, bool)> = if popup.input.trim().is_empty() {
                    history
                        .iter()
                        .map(|h| (h.clone(), tr_static("recent").to_string(), true))
                        .chain(
                            artisan::complete(commands, "")
                                .into_iter()
                                .map(|p| (p.insert, p.description, false)),
                        )
                        .collect()
                } else {
                    artisan::complete(commands, &popup.input)
                        .into_iter()
                        .map(|p| (p.insert, p.description, false))
                        .collect()
                };
                if popup.loading.is_some() {
                    ui.horizontal(|ui| {
                        crate::a11y::spinner(ui);
                        ui.label(tr_static("Loading commands (artisan list)…"));
                    });
                }
                if let Some(error) = &popup.error {
                    ui.colored_label(theme.error, error);
                }
                let (up, down, tab, enter, escape) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                        i.key_pressed(egui::Key::Tab),
                        i.key_pressed(egui::Key::Enter),
                        i.key_pressed(egui::Key::Escape),
                    )
                });
                if !proposals.is_empty() {
                    if down {
                        popup.selected = (popup.selected + 1) % proposals.len();
                    }
                    if up {
                        popup.selected = (popup.selected + proposals.len() - 1) % proposals.len();
                    }
                    popup.selected = popup.selected.min(proposals.len() - 1);
                }
                let accept = |input: &mut String, insert: &str, history: bool| {
                    if history {
                        *input = insert.to_string();
                        return;
                    }
                    // Replace the last word (or append after a space).
                    if !input.ends_with(char::is_whitespace) {
                        let cut = input.rfind(char::is_whitespace).map_or(0, |i| i + 1);
                        input.truncate(cut);
                    }
                    input.push_str(insert);
                    if !insert.ends_with('=') {
                        input.push(' ');
                    }
                };
                let mut picked: Option<usize> = None;
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for (n, (insert, description, recent)) in proposals.iter().enumerate() {
                            let selected = n == popup.selected;
                            let text = if *recent {
                                format!("⟲ {insert}")
                            } else {
                                insert.clone()
                            };
                            let row = ui
                                .horizontal(|ui| {
                                    let r = ui.selectable_label(selected, text);
                                    ui.label(
                                        egui::RichText::new(description)
                                            .color(theme.text_dim)
                                            .small(),
                                    );
                                    r
                                })
                                .inner;
                            if selected && (up || down) {
                                row.scroll_to_me(None);
                            }
                            if row.clicked() {
                                picked = Some(n);
                            }
                        }
                    });
                if tab {
                    if let Some((insert, _, recent)) = proposals.get(popup.selected) {
                        accept(&mut popup.input, insert, *recent);
                        popup.selected = 0;
                    }
                    response.request_focus();
                }
                if let Some(n) = picked {
                    let (insert, _, recent) = &proposals[n];
                    accept(&mut popup.input, insert, *recent);
                    popup.selected = 0;
                    response.request_focus();
                }
                if enter {
                    let words = artisan::split_command_line(&popup.input);
                    // A bare `make:*`: ask for the name in a dialog.
                    let generator = words
                        .first()
                        .filter(|_| words.len() == 1)
                        .and_then(|w| commands.iter().find(|c| &c.name == w))
                        .filter(|c| {
                            c.name.starts_with("make:")
                                && c.arguments.iter().any(|a| a.required && a.name == "name")
                        });
                    if let Some(command) = generator {
                        start_generator = Some(command.clone());
                    } else if !popup.input.trim().is_empty() {
                        run = Some(popup.input.trim().to_string());
                    } else if let Some((insert, _, true)) = proposals.get(popup.selected) {
                        run = Some(insert.clone());
                    }
                }
                ui.horizontal(|ui| {
                    let ready = !popup.input.trim().is_empty();
                    if ui
                        .add_enabled(ready, egui::Button::new(tr_static("Run")))
                        .clicked()
                    {
                        run = Some(popup.input.trim().to_string());
                    }
                    if ui
                        .add_enabled(
                            ready,
                            egui::Button::new(tr_static("Create Run Configuration")),
                        )
                        .on_hover_text(tr_static(
                            "Saves the command line as an Artisan run configuration (Ctrl+Enter)",
                        ))
                        .clicked()
                        || (ready && enter && ui.input(|i| i.modifiers.command))
                    {
                        save = Some(popup.input.trim().to_string());
                        run = None;
                    }
                    if ui.button(tr_static("Cancel")).clicked() {
                        close = true;
                    }
                });
                if escape {
                    close = true;
                }
            });
        let generator_dialogs = LaravelSettings::load(&root).generator_dialogs;
        if let Some(command) = start_generator {
            if generator_dialogs {
                let flags = command
                    .options
                    .iter()
                    .filter(|o| {
                        !o.accepts_value
                            && ![
                                "--help",
                                "--quiet",
                                "--verbose",
                                "--version",
                                "--ansi",
                                "--no-ansi",
                                "--no-interaction",
                                "--env",
                            ]
                            .contains(&o.name.as_str())
                    })
                    .map(|o| (o.name.clone(), o.description.clone(), false))
                    .collect();
                self.laravel_ui.artisan.generator = Some(Generator {
                    command,
                    name: String::new(),
                    flags,
                });
                self.laravel_ui.artisan.focus = 5;
            } else {
                run = Some(command.name);
            }
        }
        if let Some(line) = save {
            self.laravel_ui.artisan.open = false;
            self.laravel_ui.artisan.generator = None;
            self.create_artisan_run_configuration(&line);
        } else if let Some(line) = run {
            self.laravel_ui.artisan.open = false;
            self.laravel_ui.artisan.generator = None;
            self.run_artisan(&line);
        } else if close {
            self.laravel_ui.artisan.open = false;
            self.laravel_ui.artisan.generator = None;
        }
    }
}

/// Quotes a command-line word containing spaces.
fn quote_word(word: &str) -> String {
    if word.contains(char::is_whitespace) {
        format!("\"{}\"", word.replace('"', "\\\""))
    } else {
        word.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laravel_app() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "composer.json",
            r#"{"require": {"laravel/framework": "^11.0"}}"#,
        );
        write(
            "config/app.php",
            "<?php\nreturn [\n    'name' => env('APP_NAME', 'Laravel'),\n    'locale' => 'en',\n];\n",
        );
        write(".env.example", "APP_NAME=Laravel\n");
        write(
            "routes/web.php",
            "<?php\nuse Illuminate\\Support\\Facades\\Route;\nRoute::get('/', fn () => view('welcome'))->name('home');\nRoute::get('/users/{user}', fn () => 1)->name('users.show');\n",
        );
        write(
            "resources/views/welcome.blade.php",
            "<p>{{ route('home') }}</p>\n",
        );
        write(
            "lang/en/messages.php",
            "<?php\nreturn ['welcome' => 'Welcome!'];\n",
        );
        dir
    }

    fn app_with(root: &Path, file: &str, text: &str) -> IdeApp {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(root);
        let mut app = IdeApp::new(settings, Some(root.to_path_buf()));
        app.open_file(&path);
        app
    }

    fn caret_at(app: &mut IdeApp, offset: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }

    /// Ctrl+Space through the whole completion chain: the Laravel keys win
    /// over the native PHP engine inside key strings.
    #[test]
    fn key_completion_comes_before_native_php_completion() {
        let dir = laravel_app();
        let root = dir.path();
        let src = "<?php\nreturn redirect()->route('us');\n$n = config('app.');\n";
        let mut app = app_with(root, "app/Http/Controllers/HomeController.php", src);
        caret_at(&mut app, src.find("'us").unwrap() + 3);
        app.open_completion(true);
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect();
        assert_eq!(labels, ["users.show"]);
        caret_at(&mut app, src.find("'app.").unwrap() + 5);
        app.open_completion(true);
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect();
        assert_eq!(labels, ["app.name", "app.locale"]);
    }

    #[test]
    fn completes_navigates_and_inspects_keys_in_php_and_blade() {
        let dir = laravel_app();
        let root = dir.path();
        let src = "<?php\nreturn redirect()->route('us');\n$n = config('app.');\n$v = view('welcome');\n__('messages.nope');\n";
        let mut app = app_with(root, "app/Http/Controllers/HomeController.php", src);
        let at = src.find("'us").unwrap() + 3;
        caret_at(&mut app, at);
        assert!(app.open_laravel_completion(true));
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect();
        assert_eq!(labels, ["users.show"]);
        assert_eq!(usize::from(app.completion.prefix_start), at - 2);
        assert_eq!(app.completion.items[0].detail, "GET|HEAD /users/{user}");
        let at = src.find("'app.").unwrap() + 5;
        caret_at(&mut app, at);
        assert!(app.open_laravel_completion(false));
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect();
        assert_eq!(labels, ["app.name", "app.locale"]);
        // Outside key strings: no Laravel completion.
        caret_at(&mut app, 3);
        assert!(!app.open_laravel_completion(true));
        // Ctrl+Click on a view opens it.
        let at = src.find("welcome").unwrap() + 2;
        assert!(app.laravel_navigation(TextSize::new(at as u32)));
        let active = app.tabs[app.active.unwrap()].state.path.clone().unwrap();
        assert!(active.ends_with("resources/views/welcome.blade.php"));
        // Back in the controller: inspections.
        app.open_file(&root.join("app/Http/Controllers/HomeController.php"));
        let ctx = egui::Context::default();
        app.poll_laravel(&ctx);
        let i = app.active.unwrap();
        let messages: Vec<String> = app.tabs[i]
            .state
            .framework_diagnostics
            .as_ref()
            .unwrap()
            .1
            .iter()
            .map(|d| d.message.clone())
            .collect();
        assert_eq!(
            messages,
            [
                "Route 'us' is not defined",
                "Config key 'app.' is not defined",
                "Translation key 'messages.nope' not found"
            ]
        );
        assert!(app.tabs[i]
            .state
            .diagnostics()
            .iter()
            .any(|d| d.code == "LaravelUnresolvedKey"));
        // A route name navigates to its declaration in routes/web.php.
        let blade = root.join("resources/views/welcome.blade.php");
        app.open_file(&blade);
        let text = std::fs::read_to_string(&blade).unwrap();
        let at = text.find("home").unwrap() + 1;
        caret_at(&mut app, at);
        assert!(app.open_laravel_completion(true));
        assert_eq!(app.completion.items[0].label.as_str(), "home");
        assert!(app.laravel_navigation(TextSize::new(at as u32)));
        let i = app.active.unwrap();
        assert!(app.tabs[i]
            .state
            .path
            .as_ref()
            .unwrap()
            .ends_with("routes/web.php"));
        let head = usize::from(app.tabs[i].state.primary().head());
        let routes = std::fs::read_to_string(root.join("routes/web.php")).unwrap();
        // The name is selected.
        assert_eq!(head, routes.find("'home'").unwrap() + 1 + "home".len());
    }

    #[test]
    fn routes_feed_the_endpoints_tool_window() {
        let dir = laravel_app();
        let mut app = app_with(dir.path(), "routes/api.php", "<?php\n");
        let endpoints = app.laravel_endpoints();
        let summary: Vec<_> = endpoints
            .iter()
            .map(|e| format!("{} {} {}", e.methods.join("|"), e.path, e.handler))
            .collect();
        assert_eq!(
            summary,
            [
                "GET / Closure (home)",
                "GET /users/{user} Closure (users.show)"
            ]
        );
        assert_eq!(endpoints[1].framework, "Laravel");
        assert_eq!(endpoints[1].file, dir.path().join("routes/web.php"));
        assert_eq!(endpoints[1].params[0].name, "user");
        // Not a Laravel project: no routes, no completion.
        let other = tempfile::tempdir().unwrap();
        let mut app = app_with(other.path(), "index.php", "<?php\nroute('x');\n");
        assert!(app.laravel_endpoints().is_empty());
        caret_at(&mut app, 14);
        assert!(!app.open_laravel_completion(true));
    }

    #[test]
    fn untrusted_projects_never_run_artisan() {
        let dir = laravel_app();
        let mut app = IdeApp::new(Settings::default(), Some(dir.path().to_path_buf()));
        app.safe_mode = true;
        app.open_artisan_popup();
        assert!(app.laravel_ui.artisan.open);
        assert!(app.laravel_ui.artisan.loading.is_none());
        assert!(app
            .laravel_ui
            .artisan
            .error
            .as_deref()
            .is_some_and(|e| e.contains("not trusted")));
        app.run_artisan("migrate");
        assert!(app
            .status
            .as_ref()
            .is_some_and(|(message, _)| message.contains("not trusted")));
    }

    #[test]
    fn artisan_run_configurations_are_created_from_the_popup_line() {
        let dir = laravel_app();
        let root = dir.path();
        std::fs::write(root.join("artisan"), "#!/usr/bin/env php\n<?php\n").unwrap();
        let mut settings = Settings::default();
        settings.trust_project(root);
        let mut app = IdeApp::new(settings, Some(root.to_path_buf()));
        let cfg = app.artisan_run_config("route:list --json").unwrap();
        assert_eq!(cfg.name, "artisan route:list");
        assert_eq!(cfg.kind_label(), "Artisan");
        assert_eq!(
            cfg.type_options.as_ref().map(|s| s.kind),
            Some(rustphp_project::configuration_types::ConfigurationType::Artisan)
        );
        match &cfg.kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, &PathBuf::from("php"));
                assert_eq!(args[0], root.join("artisan").to_string_lossy());
                assert_eq!(args[1..], ["route:list".to_string(), "--json".to_string()]);
            }
            other => panic!("{other:?}"),
        }
        app.create_artisan_run_configuration("route:list --json");
        let project = app.project.as_ref().unwrap();
        let stored = project
            .run_configs
            .configs
            .iter()
            .find(|c| c.name == "artisan route:list")
            .expect("stored configuration");
        assert!(!stored.temporary);
        assert!(matches!(app.dialog, Dialog::RunConfigurations));
        // Sail is used only when selected and installed.
        let mut laravel = LaravelSettings::load(root);
        laravel.sail = true;
        laravel.save(root).unwrap();
        assert!(
            !app.artisan_run_config("migrate")
                .unwrap()
                .type_options
                .unwrap()
                .php
                .sail
        );
        std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
        std::fs::write(root.join("vendor/bin/sail"), "#!/usr/bin/env bash\n").unwrap();
        let sail = app.artisan_run_config("migrate --seed").unwrap();
        assert!(sail.type_options.as_ref().unwrap().php.sail);
        match &sail.kind {
            RunConfigKind::Program { program, args } => {
                assert_eq!(program, &root.join("vendor/bin/sail"));
                assert_eq!(
                    args,
                    &[
                        "artisan".to_string(),
                        "migrate".to_string(),
                        "--seed".to_string()
                    ]
                );
            }
            other => panic!("{other:?}"),
        }
    }

    /// Ctrl+B on `Route::get` lands on `Router::get()` behind the facade
    /// (accessor `router` → the core container alias, through the PHP index).
    #[test]
    fn facade_method_navigation_opens_the_service_method() {
        let dir = laravel_app();
        let root = dir.path();
        let cache = tempfile::tempdir().unwrap();
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "app/Support/Facades/Route.php",
            "<?php\nnamespace Illuminate\\Support\\Facades;\n/**\n * @method static \\Illuminate\\Routing\\Route get(string $uri, $action = null)\n * @see \\Illuminate\\Routing\\Router\n */\nclass Route extends Facade\n{\n    protected static function getFacadeAccessor()\n    {\n        return 'router';\n    }\n}\n",
        );
        write(
            "app/Support/Facades/Facade.php",
            "<?php\nnamespace Illuminate\\Support\\Facades;\nabstract class Facade {}\n",
        );
        let router = "<?php\nnamespace Illuminate\\Routing;\nclass Router\n{\n    public function get($uri, $action = null)\n    {\n        return $this->addRoute(['GET', 'HEAD'], $uri, $action);\n    }\n    public function addRoute($methods, $uri, $action) {}\n}\n";
        write("app/Routing/Router.php", router);
        let src = "<?php\nuse Illuminate\\Support\\Facades\\Route;\nRoute::get('/health', fn () => 'ok');\n";
        let mut app = app_with(root, "routes/api.php", src);
        app.php_index.sync(Some(root), std::iter::empty());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.php_index.current().is_none() {
            app.php_index.maintain(cache.path());
            assert!(
                std::time::Instant::now() < deadline,
                "PHP index did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let at = src.find("::get").unwrap() + 3;
        assert!(
            app.laravel_navigation(TextSize::new(at as u32)),
            "facade navigation"
        );
        let i = app.active.unwrap();
        let opened = app.tabs[i].state.path.clone().unwrap();
        assert!(opened.ends_with("app/Routing/Router.php"), "{opened:?}");
        let caret = usize::from(app.tabs[i].state.primary().head());
        let method = router.find("function get").unwrap() + "function ".len();
        // The method name is selected; the caret sits at either end of it.
        assert!(
            (method..=method + 3).contains(&caret),
            "caret {caret} is not on Router::get ({method})"
        );
    }

    #[test]
    fn quotes_generator_names_with_spaces() {
        assert_eq!(quote_word("Blog Post"), "\"Blog Post\"");
        assert_eq!(quote_word("Post"), "Post");
    }
    fn action_controller(app: &mut IdeApp, root: &Path) {
        let path = root.join("app/Users.php");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "<?php namespace App;class Users{public function show(){}} ",
        )
        .unwrap();
        app.open_file(&path);
        let i = app.active.unwrap();
        let end = app.tabs[i].state.doc.len();
        app.tabs[i].state.apply_text_edits(
            vec![(rustphp_core::TextRange::empty(end), "\n".into())],
            "Captured controller overlay",
        );
        app.settings.php_language_server.automatic = false;
        app.settings.php_language_server.engine =
            rustphp_settings::php_language_server::Engine::Native;
    }
    #[test]
    fn controller_array_action_completion_and_navigation_use_native_overlay_declarations() {
        let dir = laravel_app();
        let root = dir.path();
        let src = "<?php action([\\App\\Users::class,'sh']);action([\\App\\Users::class,'show']);";
        let mut app = app_with(root, "app/use.php", src);
        action_controller(&mut app, root);
        app.open_file(&root.join("app/use.php"));
        let caret = src.find("'sh'").unwrap() + 3;
        caret_at(&mut app, caret);
        assert!(app.open_laravel_completion(true));
        assert_eq!(app.completion.items[0].label.as_str(), "show");
        assert_eq!(usize::from(app.completion.prefix_start), caret - 2);
        assert!(app.laravel_navigation(TextSize::new((src.find("'show'").unwrap() + 2) as u32)));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(root.join("app/Users.php").as_path())
        );
    }
    #[test]
    fn blade_action_completion_keeps_host_prefix_ranges_and_navigates_to_php_source() {
        let dir = laravel_app();
        let root = dir.path();
        let src="<h1>Header</h1>\n{{ action([\\App\\Users::class,'sh']) }} {{ action([\\App\\Users::class,'show']) }}";
        let mut app = app_with(root, "resources/views/actions.blade.php", src);
        action_controller(&mut app, root);
        app.open_file(&root.join("resources/views/actions.blade.php"));
        let caret = src.find("'sh'").unwrap() + 3;
        caret_at(&mut app, caret);
        assert!(app.open_laravel_completion(true));
        assert_eq!(app.completion.items[0].label.as_str(), "show");
        assert_eq!(usize::from(app.completion.prefix_start), caret - 2);
        assert!(app.laravel_navigation(TextSize::new((src.find("'show'").unwrap() + 2) as u32)));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(root.join("app/Users.php").as_path())
        );
    }
    #[test]
    fn route_overlays_and_effective_level_refresh_without_resetting_base_stamp() {
        use rustphp_project::php::{language_level::PhpLanguageLevel, PhpProjectSettings};
        let dir = laravel_app();
        let root = dir.path();
        let mut app = app_with(
            root,
            "routes/web.php",
            "<?php Route::get('/old',fn()=>1)->name('old');",
        );
        let initial = app.laravel_index().unwrap();
        let checked = app.laravel_ui.checked;
        assert!(initial
            .routes
            .iter()
            .any(|r| r.name.as_deref() == Some("old")));
        let active = app.active.unwrap();
        app.tabs[active].state.doc =
            rustphp_text::Document::new("<?php Route::get('/fresh',fn()=>1)->name('fresh');");
        let changed = app.laravel_index().unwrap();
        assert!(changed
            .routes
            .iter()
            .any(|r| r.name.as_deref() == Some("fresh")));
        assert!(!changed
            .routes
            .iter()
            .any(|r| r.name.as_deref() == Some("old")));
        assert_eq!(app.laravel_ui.checked, checked);
        assert!(initial
            .routes
            .iter()
            .any(|r| r.name.as_deref() == Some("old")));
        let mut settings = PhpProjectSettings::load(root);
        settings.synchronize_with_composer = false;
        settings.language_level = PhpLanguageLevel::Php74;
        settings.save(root).unwrap();
        app.laravel_index().unwrap();
        assert_eq!(
            app.laravel_ui.route_sources.as_ref().unwrap().level,
            Some((7, 4))
        );
        assert_eq!(app.laravel_ui.checked, checked);
    }
    #[test]
    fn external_json_and_oversize_php_are_captured_without_stale_disk_fallback() {
        let dir = laravel_app();
        let root = dir.path();
        let external = tempfile::tempdir().unwrap();
        let json = external.path().join("attribute-provider.json");
        std::fs::write(&json, "{}").unwrap();
        let mut app = app_with(
            root,
            "routes/web.php",
            "<?php Route::get('/stale',fn()=>1)->name('stale');",
        );
        app.laravel_index().unwrap();
        app.open_file(&json);
        let options = route_options(root);
        let (_, overlays) = app.laravel_route_inputs(root, &options, true);
        assert_eq!(overlays[&json].as_ref(), "{}");
        let route = root.join("routes/web.php");
        let index = app
            .tabs
            .iter()
            .position(|t| t.state.path.as_ref() == Some(&route))
            .unwrap();
        app.tabs[index].state.doc = rustphp_text::Document::new(&format!(
            "<?php /*{}*/ Route::get('/unsaved',fn()=>1);",
            "x".repeat(2 * 1024 * 1024)
        ));
        let (_, overlays) = app.laravel_route_inputs(root, &options, true);
        assert!(overlays[&route].len() < 128);
        assert!(!app
            .laravel_index()
            .unwrap()
            .routes
            .iter()
            .any(|r| r.name.as_deref() == Some("stale")));
        assert!(std::fs::read_to_string(route).unwrap().contains("stale"));
    }
}
