//! WordPress, Drupal, Joomla!, Magento 2, Smarty and Latte in the IDE
//! (roadmap §8.3/§8.4): WordPress hook completion, navigation (`add_action`
//! ↔ `do_action`, callbacks) and Find Usages over the project and the
//! WordPress core; Drupal hook implementations (completion, Implement
//! Hook…, navigation to `*.api.php`), `.routing.yml` / `.services.yml` /
//! `.info.yml` support and service / route references in PHP; Magento
//! `di.xml` class navigation; Smarty / Latte tag, modifier, variable and
//! `{include}` completion and navigation; the WP-CLI / Drush / Magento
//! command popup; and Settings › PHP › Frameworks / Smarty.
use super::*;

fn integration_label(framework: &str, detected: bool) -> String {
    crate::i18n::tr_fmt(
        if detected {
            "Enable {framework} integration (detected)"
        } else {
            "Enable {framework} integration"
        },
        &[("framework", &framework)],
    )
}

use crate::a11y::AccessibleCombo;
use crate::endpoints_panel::{Endpoint, EndpointParam, ParamLocation};
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::framework_console::{self as console, Tool};
use rustphp_semantic::php::cms::{self, drupal, magento, scan, wordpress, CmsSettings};

/// How long a loaded Drupal model is used before it is refreshed.
const STALE: std::time::Duration = std::time::Duration::from_secs(120);

type Commands = Result<Vec<(String, String)>, String>;

#[derive(Default)]
pub(crate) struct Cms {
    settings: Option<(PathBuf, CmsSettings)>,
    /// The hook index and the PHP index generation it was built from.
    hooks: Option<(u64, Arc<wordpress::HookIndex>)>,
    hooks_job: Option<(u64, TaskHandle<wordpress::HookIndex>)>,
    drupal: Option<(PathBuf, Arc<drupal::DrupalProject>, std::time::Instant)>,
    drupal_job: Option<(PathBuf, TaskHandle<drupal::DrupalProject>)>,
    /// Smarty variables assigned in the project's PHP files.
    smarty_vars: Option<(u64, Arc<Vec<String>>)>,
    smarty_job: Option<(u64, TaskHandle<Vec<String>>)>,
    /// The "Run Framework Command" popup: tool, filter, arguments.
    console: Option<(Tool, String, String)>,
    commands: std::collections::HashMap<Tool, Commands>,
    commands_job: Option<(Tool, TaskHandle<Commands>)>,
    /// The "Implement Drupal Hook" popup: filter.
    implement_hook: Option<String>,
    /// WordPress / Drupal support on (settings or detection), per settings load.
    wordpress_on: bool,
    drupal_on: bool,
}

fn is_php_like(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(rustphp_syntax::php::is_php_file)
}

fn location_at(path: &Path, range: std::ops::Range<usize>) -> features::Location {
    features::Location {
        path: path.to_path_buf(),
        range: TextRange::new(
            TextSize::new(range.start as u32),
            TextSize::new(range.end as u32),
        ),
        is_stub: false,
    }
}

impl IdeApp {
    pub(super) fn cms_settings(&mut self) -> Option<(PathBuf, CmsSettings)> {
        let root = self.project.as_ref().map(|p| p.root.clone())?;
        if self
            .cms
            .settings
            .as_ref()
            .is_none_or(|(owner, _)| owner != &root)
        {
            let settings = CmsSettings::load(&root);
            crate::editor::state::set_smarty_options(settings.smarty_options());
            self.cms.wordpress_on = settings.wordpress_enabled(&root);
            self.cms.drupal_on = settings.drupal_enabled(&root);
            self.cms.settings = Some((root, settings));
        }
        self.cms.settings.clone()
    }

    fn save_cms_settings(&mut self, root: &Path, settings: CmsSettings) {
        if let Err(error) = settings.save(root) {
            self.set_status(format!("Cannot save the framework settings: {error}"));
        }
        crate::editor::state::set_smarty_options(settings.smarty_options());
        self.cms.wordpress_on = settings.wordpress_enabled(root);
        self.cms.drupal_on = settings.drupal_enabled(root);
        self.cms.settings = Some((root.to_path_buf(), settings));
        self.cms.hooks = None;
        self.cms.drupal = None;
        if let Some((_, job)) = self.cms.drupal_job.take() {
            job.cancel();
        }
        self.php_native.reset();
        self.php_inspections.reset_framework_snapshot();
    }

    /// PHP files to scan: the PHP index's files (project, vendor, include
    /// path — the WordPress core once it is on the include path), else the
    /// project and the installation on disk.
    fn cms_php_files(&self, extra: &[PathBuf]) -> (u64, Vec<PathBuf>) {
        if let Some(build) = self.php_index.current() {
            let mut files: Vec<PathBuf> = build
                .index
                .files()
                .iter()
                .filter(|f| !matches!(f.origin, rustphp_index::php::PhpOrigin::Stub(_)))
                .filter(|f| !f.path.to_string_lossy().starts_with("phar://"))
                .map(|f| f.path.clone())
                .collect();
            // An installation outside the include path is scanned too.
            for dir in extra {
                if !files.iter().any(|f| f.starts_with(dir)) {
                    walk_php(dir, &mut files);
                }
            }
            return (self.php_index.generation(), files);
        }
        let mut files = Vec::new();
        walk_php(&self.project_root(), &mut files);
        for dir in extra {
            if !dir.starts_with(self.project_root()) {
                walk_php(dir, &mut files);
            }
        }
        (u64::MAX, files)
    }

    /// The WordPress hook index (`None` when WordPress support is off, or
    /// the first scan is still running).
    pub(super) fn wp_hooks(&mut self) -> Option<Arc<wordpress::HookIndex>> {
        let (root, settings) = self.cms_settings()?;
        if !self.cms.wordpress_on || self.project_safe_mode() {
            return None;
        }
        let generation = if self.php_index.current().is_some() {
            self.php_index.generation()
        } else {
            u64::MAX
        };
        let fresh = self
            .cms
            .hooks
            .as_ref()
            .is_some_and(|(g, _)| *g == generation);
        let running = self
            .cms
            .hooks_job
            .as_ref()
            .is_some_and(|(g, _)| *g == generation);
        if !fresh && !running {
            let extra: Vec<PathBuf> = settings.wordpress_install(&root).into_iter().collect();
            let (generation, files) = self.cms_php_files(&extra);
            let handle = TaskManager::global()
                .task("Indexing WordPress hooks")
                .spawn(move |_| Ok(wordpress::HookIndex::build(&files)));
            self.cms.hooks_job = Some((generation, handle));
        }
        self.cms.hooks.as_ref().map(|(_, h)| h.clone())
    }

    /// The hook index with the active editor's unsaved text.
    fn wp_hooks_live(&mut self) -> Option<Arc<wordpress::HookIndex>> {
        let hooks = self.wp_hooks()?;
        let Some(i) = self.active else {
            return Some(hooks);
        };
        let tab = &self.tabs[i];
        match &tab.state.path {
            Some(path) if tab.has_unsaved_changes() && is_php_like(path) => {
                let mut index = (*hooks).clone();
                index.update_file(path, &tab.state.doc.text());
                Some(Arc::new(index))
            }
            _ => Some(hooks),
        }
    }

    /// The Drupal model (`None` when Drupal support is off or loading).
    pub(super) fn drupal_project(&mut self) -> Option<Arc<drupal::DrupalProject>> {
        let Some((root, settings)) = self.cms_settings() else {
            if let Some((_, job)) = self.cms.drupal_job.take() {
                job.cancel();
            }
            return None;
        };
        if self
            .cms
            .drupal_job
            .as_ref()
            .is_some_and(|(owner, _)| owner != &root)
        {
            if let Some((_, job)) = self.cms.drupal_job.take() {
                job.cancel();
            }
        }
        if !self.cms.drupal_on || self.project_safe_mode() {
            return None;
        }
        let fresh = self
            .cms
            .drupal
            .as_ref()
            .is_some_and(|(owner, _, at)| owner == &root && at.elapsed() < STALE);
        if !fresh && self.cms.drupal_job.is_none() {
            let drupal_root = settings.drupal_root(&root);
            let owner = root.clone();
            let handle = TaskManager::global()
                .task("Loading the Drupal hooks, routes and services")
                .spawn(move |_| Ok(drupal::load(&owner, drupal_root.as_deref())));
            self.cms.drupal_job = Some((root.clone(), handle));
        }
        self.cms
            .drupal
            .as_ref()
            .filter(|(owner, _, _)| owner == &root)
            .map(|(_, p, _)| p.clone())
    }

    /// Smarty variables from `assign()` calls in the project.
    fn smarty_variables(&mut self) -> Arc<Vec<String>> {
        let generation = self.php_index.generation();
        if self
            .cms
            .smarty_vars
            .as_ref()
            .is_none_or(|(g, _)| *g != generation)
            && self
                .cms
                .smarty_job
                .as_ref()
                .is_none_or(|(g, _)| *g != generation)
        {
            let root = self.project_root();
            let files: Vec<PathBuf> = match self.php_index.current() {
                Some(build) => build
                    .index
                    .files()
                    .iter()
                    .filter(|f| f.origin == rustphp_index::php::PhpOrigin::Project)
                    .map(|f| f.path.clone())
                    .collect(),
                None => {
                    let mut files = Vec::new();
                    walk_php(&root, &mut files);
                    files
                }
            };
            let handle = TaskManager::global()
                .task("Collecting Smarty variables")
                .spawn(move |_| {
                    let mut vars: Vec<String> = files
                        .iter()
                        .filter_map(|p| std::fs::read_to_string(p).ok())
                        .flat_map(|t| scan::assigned_variables(&t))
                        .collect();
                    vars.sort();
                    vars.dedup();
                    Ok(vars)
                });
            self.cms.smarty_job = Some((generation, handle));
        }
        self.cms
            .smarty_vars
            .as_ref()
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    /// Per frame: finished background jobs, and the hook index / Drupal
    /// model warmed up while a PHP file is open.
    pub(super) fn poll_cms(&mut self) {
        let php_open = self
            .active
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.state.path.as_deref())
            .is_some_and(is_php_like);
        if php_open && self.cms_settings().is_some() {
            if self.cms.wordpress_on {
                self.wp_hooks();
            }
            if self.cms.drupal_on {
                self.drupal_project();
            }
        }
        if let Some((generation, handle)) = &mut self.cms.hooks_job {
            if let Some(result) = handle.try_result() {
                let generation = *generation;
                self.cms.hooks_job = None;
                match result {
                    Ok(index) => self.cms.hooks = Some((generation, Arc::new(index))),
                    Err(TaskError::Failed(error)) => self.set_status(format!("WordPress: {error}")),
                    Err(TaskError::Cancelled) => {}
                }
            }
        }
        if let Some((root, handle)) = &mut self.cms.drupal_job {
            if let Some(result) = handle.try_result() {
                let root = root.clone();
                self.cms.drupal_job = None;
                if self
                    .project
                    .as_ref()
                    .is_some_and(|project| project.root == root)
                {
                    match result {
                        Ok(project) => {
                            self.cms.drupal =
                                Some((root, Arc::new(project), std::time::Instant::now()));
                            self.php_native.reset();
                            self.php_inspections.reset_framework_snapshot();
                        }
                        Err(TaskError::Failed(error)) => {
                            self.set_status(format!("Drupal: {error}"))
                        }
                        Err(TaskError::Cancelled) => {}
                    }
                }
            }
        }
        if let Some((generation, handle)) = &mut self.cms.smarty_job {
            if let Some(result) = handle.try_result() {
                let generation = *generation;
                self.cms.smarty_job = None;
                if let Ok(vars) = result {
                    self.cms.smarty_vars = Some((generation, Arc::new(vars)));
                }
            }
        }
        if let Some((tool, handle)) = &mut self.cms.commands_job {
            if let Some(result) = handle.try_result() {
                let tool = *tool;
                self.cms.commands_job = None;
                let commands = match result {
                    Ok(commands) => commands,
                    Err(TaskError::Failed(error)) => Err(error),
                    Err(TaskError::Cancelled) => Err("Cancelled".into()),
                };
                self.cms.commands.insert(tool, commands);
            }
        }
    }

    fn active_text(&self) -> Option<(usize, PathBuf, String, usize)> {
        let i = self.active?;
        let tab = self.tabs.get(i)?;
        let path = tab.state.path.clone()?;
        let text = tab.state.doc.text();
        let caret = usize::from(tab.state.primary().head()).min(text.len());
        Some((i, path, text, caret))
    }

    /// The class (and member) location from the PHP index (or Drupal's PSR-4 layout).
    fn php_class_location(&self, fqn: &str, member: Option<&str>) -> Option<features::Location> {
        let hit_location = |hit: rustphp_index::php::PhpHit<'_>| features::Location {
            path: hit.file.path.clone(),
            range: TextRange::new(
                TextSize::new(hit.symbol.start),
                TextSize::new(hit.symbol.end),
            ),
            is_stub: false,
        };
        if let Some(build) = self.php_index.current() {
            let filter = &build.plan.filter;
            if let Some(m) = member {
                if let Some(hit) =
                    rustphp_index::php::hierarchy::method_of(&build.index, filter, fqn, m)
                {
                    return Some(hit_location(hit));
                }
            }
            if let Some(hit) = build.index.class(fqn, filter) {
                return Some(hit_location(hit));
            }
        }
        let file = self
            .cms
            .drupal
            .as_ref()
            .and_then(|(_, p, _)| p.class_file(fqn))?;
        let text = std::fs::read_to_string(&file).ok()?;
        let name = member.unwrap_or_else(|| fqn.rsplit('\\').next().unwrap_or(fqn));
        let needle = match member {
            Some(_) => format!("function {name}"),
            None => format!("class {name}"),
        };
        let at = text
            .find(&needle)
            .map_or(0, |i| i + needle.len() - name.len());
        let end = at + name.len();
        Some(location_at(&file, at..end.min(text.len())))
    }

    fn php_function_location(&self, name: &str) -> Option<features::Location> {
        let build = self.php_index.current()?;
        let hit = build
            .index
            .functions(name, &build.plan.filter)
            .into_iter()
            .next()?;
        Some(features::Location {
            path: hit.file.path.clone(),
            range: TextRange::new(
                TextSize::new(hit.symbol.start),
                TextSize::new(hit.symbol.end),
            ),
            is_stub: false,
        })
    }

    // ----- navigation -------------------------------------------------------------------------

    /// Go to Declaration on WordPress hooks and callbacks, Drupal hooks,
    /// services, routes and YAML classes, Magento XML classes and Smarty /
    /// Latte includes. False when the caret is on none of them.
    pub(super) fn cms_navigation(&mut self, offset: TextSize) -> bool {
        if self.drupal_native_yaml_navigation(offset) {
            return true;
        }
        let Some((i, path, text, _)) = self.active_text() else {
            return false;
        };
        let offset = usize::from(offset).min(text.len());
        let language = self.tabs[i].state.language;
        if matches!(language, Language::Smarty | Language::Latte) {
            return self.template_include_navigation(&path, &text, offset, language);
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".xml") {
            let Some((root, settings)) = self.cms_settings() else {
                return false;
            };
            if !settings.magento_enabled(&root) {
                return false;
            }
            let Some((class, _)) = magento::class_at(&text, offset) else {
                return false;
            };
            match self.php_class_location(&class, None) {
                Some(l) => self.navigate_to(&l.path, l.range),
                None => self.set_status(format!("Magento: class {class} is not in the index")),
            }
            return true;
        }
        if name.ends_with(".yml") {
            return self.drupal_yaml_navigation(&path, &text, offset);
        }
        if !is_php_like(&path) {
            return false;
        }
        if self.wordpress_navigation(&text, offset) {
            return true;
        }
        self.drupal_php_navigation(&path, &text, offset)
    }

    /// Captured static config using every open document, including inactive
    /// unsaved wp-config.php. Caller imports/connects only after explicit action.
    pub(in crate::app) fn wp_config_snapshot(
        &mut self,
    ) -> Option<rustphp_project::php::wordpress_config::Config> {
        let (root, settings) = self.cms_settings()?;
        if !settings.wordpress_enabled(&root) {
            return None;
        }
        let install = settings.wordpress_install(&root)?;
        let overlays = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let path = tab.state.path.as_ref()?;
                (path
                    .file_name()
                    .is_some_and(|name| name == "wp-config.php" || name == "wp-settings.php"))
                .then(|| (path.clone(), Some(tab.state.doc.text())))
            })
            .collect();
        rustphp_project::php::wordpress_config::load(&install, &overlays)
            .ok()
            .flatten()
    }

    fn wordpress_navigation(&mut self, text: &str, offset: usize) -> bool {
        if let Some((name, _)) = wordpress::config::reference_at(text, offset) {
            if let Some(config) = self.wp_config_snapshot() {
                if let Some(declaration) = config.declaration(&name) {
                    let location = location_at(&config.path, declaration.range.clone());
                    self.navigate_to(&location.path, location.range);
                    return true;
                }
            }
        }
        if let Some(hook) = wordpress::hook_at(text, offset) {
            let Some(index) = self.wp_hooks_live() else {
                if self.cms.hooks_job.is_some() {
                    self.set_status("WordPress hooks are being indexed…");
                    return true;
                }
                return false;
            };
            let (sites, what) = if hook.role == wordpress::HookRole::Fire {
                (index.handlers(&hook.name), "callbacks")
            } else {
                (
                    index.declarations(&hook.name),
                    "do_action / apply_filters calls",
                )
            };
            let locations: Vec<features::Location> = sites
                .iter()
                .map(|s| location_at(&s.path, s.range.clone()))
                .collect();
            self.navigate_locations(
                locations,
                &format!("WordPress: no {what} of hook '{}' found", hook.name),
            );
            return true;
        }
        let Some((callback, _)) = wordpress::callback_at(text, offset) else {
            return false;
        };
        if self.wp_hooks().is_none() {
            return false;
        }
        let location = match &callback {
            wordpress::Callback::Function(name) => self.php_function_location(name),
            wordpress::Callback::Method { class, method } => {
                let class = if class.is_empty() {
                    rustphp_index::php::extract::class_name_at(text, offset as u32)
                        .unwrap_or_default()
                } else {
                    class.clone()
                };
                self.php_class_location(&class, Some(method))
            }
        };
        match location {
            Some(l) => self.navigate_to(&l.path, l.range),
            None => self.set_status("WordPress: the callback is not in the index"),
        }
        true
    }

    fn drupal_hook_location(&mut self, hook: &str) -> bool {
        let Some(project) = self.drupal_project() else {
            return false;
        };
        match project.hook(hook) {
            Some(def) => {
                let (path, line) = (def.path.clone(), def.line);
                self.goto_file_line(&path, line);
            }
            None => self.set_status(format!(
                "Drupal: hook_{hook} is not declared in an *.api.php file"
            )),
        }
        true
    }

    fn drupal_target(&mut self, target: drupal::Target) -> bool {
        let Some(project) = self.drupal_project() else {
            return false;
        };
        match target {
            drupal::Target::Hook(hook) => return self.drupal_hook_location(&hook),
            drupal::Target::Service(id) => match project.service(&id) {
                Some(s) => self.goto_file_line(&s.path.clone(), s.line),
                None => self.set_status(format!("Drupal: unknown service '{id}'")),
            },
            drupal::Target::Route(name) => match project.route(&name) {
                Some(r) => self.goto_file_line(&r.file.clone(), r.line),
                None => self.set_status(format!("Drupal: unknown route '{name}'")),
            },
            drupal::Target::Class { fqn, member } => {
                match self.php_class_location(&fqn, member.as_deref()) {
                    Some(l) => self.navigate_to(&l.path, l.range),
                    None => self.set_status(format!("Drupal: class {fqn} not found")),
                }
            }
        }
        true
    }

    fn drupal_yaml_navigation(&mut self, path: &Path, text: &str, offset: usize) -> bool {
        match drupal::yaml_reference_at(path, text, offset) {
            Some((drupal::Target::Class { .. }, _))
                if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    n.ends_with(".services.yml") || n.ends_with(".routing.yml")
                }) =>
            {
                false
            }
            Some((target, _)) => self.drupal_target(target),
            None => false,
        }
    }

    fn drupal_php_navigation(&mut self, path: &Path, text: &str, offset: usize) -> bool {
        if let Some((target, _)) = drupal::php_reference_at(text, offset) {
            return self.drupal_target(target);
        }
        if let Some((hook, _)) = drupal::hook_in_comment_at(text, offset) {
            return self.drupal_hook_location(&hook);
        }
        // On an implementation's name: the hook it implements.
        let implementation = drupal::scan_implementations(path, text, None)
            .into_iter()
            .find(|i| i.range.start <= offset && offset <= i.range.end);
        if let Some(implementation) = implementation {
            let known = self
                .drupal_project()
                .is_some_and(|p| p.hook(&implementation.hook).is_some());
            if known {
                return self.drupal_hook_location(&implementation.hook);
            }
        }
        // On a hook declaration in an *.api.php file: its implementations.
        if path.to_string_lossy().ends_with(".api.php") {
            let declared = drupal::scan_api(path, text).into_iter().find(|d| {
                let line = scan::line_of(text, offset);
                d.line == line
            });
            if let Some(def) = declared {
                let Some(project) = self.drupal_project() else {
                    return false;
                };
                let locations = project
                    .implementations_of(&def.name)
                    .iter()
                    .map(|i| location_at(&i.path, i.range.clone()))
                    .collect();
                self.navigate_locations(
                    locations,
                    &format!("Drupal: hook_{} has no implementations", def.name),
                );
                return true;
            }
        }
        false
    }

    fn template_include_navigation(
        &mut self,
        path: &Path,
        text: &str,
        offset: usize,
        language: Language,
    ) -> bool {
        let opts = self.template_options(language);
        let tokens = rustphp_syntax::smarty::tokenize(text, &opts);
        let Some(reference) = rustphp_syntax::smarty::template_references(text, &tokens)
            .into_iter()
            .find(|r| r.range.start <= offset && offset <= r.range.end)
        else {
            return false;
        };
        let dirs = self.template_dirs();
        match rustphp_syntax::smarty::template_path(path, &dirs, &reference.name) {
            Some(target) => self.goto_file_line(&target, 0),
            None => self.set_status(format!("Template '{}' not found", reference.name)),
        }
        true
    }

    fn template_options(&mut self, language: Language) -> rustphp_syntax::smarty::Options {
        if language == Language::Latte {
            rustphp_syntax::smarty::Options::latte()
        } else {
            self.cms_settings()
                .map(|(_, s)| s.smarty_options())
                .unwrap_or_default()
        }
    }

    fn template_dirs(&mut self) -> Vec<PathBuf> {
        let root = self.project_root();
        let mut dirs: Vec<PathBuf> = self
            .cms_settings()
            .map(|(_, s)| s.smarty.template_dirs)
            .unwrap_or_default()
            .iter()
            .map(|d| root.join(d))
            .collect();
        dirs.push(root.clone());
        dirs
    }

    // ----- completion -------------------------------------------------------------------------

    fn show_cms_items(
        &mut self,
        index: usize,
        items: Vec<CompletionItem>,
        prefix_start: usize,
        explicit: bool,
    ) -> bool {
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
            prefix_start: TextSize::new(prefix_start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    /// Completion of WordPress hook names, Drupal hooks / services / routes /
    /// `.info.yml` keys, and Smarty / Latte tags, modifiers and variables.
    pub(super) fn open_cms_completion(&mut self, explicit: bool) -> bool {
        if self.open_drupal_native_yaml_completion(explicit) {
            return true;
        }
        let Some((i, path, text, caret)) = self.active_text() else {
            return false;
        };
        let language = self.tabs[i].state.language;
        if matches!(language, Language::Smarty | Language::Latte) {
            return self.template_tag_completion(i, &text, caret, language, explicit);
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".info.yml") {
            return self.drupal_info_completion(i, &text, caret, explicit);
        }
        if name.ends_with(".services.yml") || name.ends_with(".routing.yml") {
            return self.drupal_yaml_completion(i, &path, &text, caret, explicit);
        }
        if !is_php_like(&path) {
            return false;
        }
        if let Some(hook) = wordpress::hook_at(&text, caret) {
            let Some(index) = self.wp_hooks_live() else {
                return false;
            };
            let prefix = &text[hook.range.start..caret.max(hook.range.start)];
            let items: Vec<CompletionItem> = index
                .names(Some(hook.kind))
                .into_iter()
                .filter(|(n, _, _)| n.starts_with(prefix) || n.contains(prefix))
                .take(1000)
                .map(|(n, _, detail)| CompletionItem {
                    insert: n.replace('*', ""),
                    label: n.into(),
                    detail,
                    kind: CompletionKind::Variable,
                    caret_offset: None,
                    priority: 0,
                })
                .collect();
            return self.show_cms_items(i, items, hook.range.start, explicit);
        }
        // wp-config names only in WordPress projects: other projects skip
        // the parse behind `completion_at` on every keystroke.
        let wordpress = self
            .cms_settings()
            .is_some_and(|(root, settings)| settings.wordpress_enabled(&root));
        if let Some((prefix, range)) = wordpress
            .then(|| wordpress::config::completion_at(&text, caret))
            .flatten()
        {
            if let Some(config) = self.wp_config_snapshot() {
                let mut names: Vec<String> = config
                    .declarations
                    .iter()
                    .map(|item| item.name.clone())
                    .collect();
                if config.table_prefix.is_some() {
                    names.push("$table_prefix".into());
                }
                names.sort();
                names.dedup();
                let items: Vec<CompletionItem> = names
                    .into_iter()
                    .filter(|name| name.starts_with(&prefix))
                    .map(|name| CompletionItem {
                        insert: name.clone(),
                        label: name.into(),
                        detail: "wp-config.php".into(),
                        kind: CompletionKind::Variable,
                        caret_offset: None,
                        priority: 0,
                    })
                    .collect();
                if !items.is_empty() && self.show_cms_items(i, items, range.start, explicit) {
                    return true;
                }
            }
        }
        self.drupal_php_completion(i, &path, &text, caret, explicit)
    }

    fn drupal_php_completion(
        &mut self,
        i: usize,
        path: &Path,
        text: &str,
        caret: usize,
        explicit: bool,
    ) -> bool {
        // `function demo_|` in a module file: hook implementations.
        if let Some((module, range)) = drupal::declared_function_at(path, text, caret) {
            let Some(project) = self.drupal_project() else {
                return false;
            };
            let typed = &text[range.clone()];
            let items: Vec<CompletionItem> = project
                .hooks
                .iter()
                .filter_map(|def| {
                    let function = format!("{module}_{}", def.name);
                    function.starts_with(typed).then(|| {
                        let insert = format!("{function}({}) {{\n  \n}}", def.params);
                        let caret_offset = insert.find("\n  ").map(|p| p + 3);
                        CompletionItem {
                            label: function.into(),
                            detail: format!("hook_{} · {}", def.name, def.summary),
                            insert,
                            kind: CompletionKind::Function,
                            caret_offset,
                            priority: 0,
                        }
                    })
                })
                .take(1000)
                .collect();
            if items.is_empty() {
                return false;
            }
            return self.show_cms_items(i, items, range.start, explicit);
        }
        let Some((target, range)) = drupal::php_reference_at(text, caret) else {
            return false;
        };
        let Some(project) = self.drupal_project() else {
            return false;
        };
        let candidates: Vec<(String, String)> = match target {
            drupal::Target::Hook(_) => project
                .hooks
                .iter()
                .map(|h| (h.name.clone(), h.summary.clone()))
                .collect(),
            drupal::Target::Service(_) => project
                .services
                .iter()
                .map(|s| (s.id.clone(), s.class.clone()))
                .collect(),
            drupal::Target::Route(_) => project
                .routes
                .iter()
                .map(|r| (r.name.clone(), r.path.clone()))
                .collect(),
            drupal::Target::Class { .. } => return false,
        };
        let prefix = &text[range.start..caret.max(range.start)];
        let items = candidates
            .into_iter()
            .filter(|(n, _)| n.contains(prefix))
            .take(1000)
            .map(|(n, detail)| CompletionItem {
                insert: n.clone(),
                label: n.into(),
                detail,
                kind: CompletionKind::Variable,
                caret_offset: None,
                priority: 0,
            })
            .collect();
        self.show_cms_items(i, items, range.start, explicit)
    }

    fn drupal_info_completion(
        &mut self,
        i: usize,
        text: &str,
        caret: usize,
        explicit: bool,
    ) -> bool {
        let line_start = text[..caret].rfind('\n').map_or(0, |p| p + 1);
        let typed = &text[line_start..caret];
        if typed.contains(':') || typed.starts_with(char::is_whitespace) {
            return false;
        }
        let items = drupal::INFO_KEYS
            .iter()
            .filter(|k| k.starts_with(typed))
            .map(|k| CompletionItem {
                label: (*k).into(),
                insert: format!("{k}: "),
                detail: "Drupal .info.yml".into(),
                kind: CompletionKind::Keyword,
                caret_offset: None,
                priority: 0,
            })
            .collect();
        self.show_cms_items(i, items, line_start, explicit)
    }

    fn drupal_yaml_completion(
        &mut self,
        i: usize,
        path: &Path,
        text: &str,
        caret: usize,
        explicit: bool,
    ) -> bool {
        // `'@…'` service references.
        let line_start = text[..caret].rfind('\n').map_or(0, |p| p + 1);
        let Some(at) = text[line_start..caret].rfind('@') else {
            return false;
        };
        let start = line_start + at + 1;
        let typed = &text[start..caret];
        if typed.contains(|c: char| c.is_whitespace() || c == '\'' || c == '"' || c == ',') {
            return false;
        }
        let _ = path;
        let Some(project) = self.drupal_project() else {
            return false;
        };
        let items = project
            .services
            .iter()
            .filter(|s| s.id.contains(typed))
            .take(1000)
            .map(|s| CompletionItem {
                label: s.id.clone().into(),
                insert: s.id.clone(),
                detail: s.class.clone(),
                kind: CompletionKind::Variable,
                caret_offset: None,
                priority: 0,
            })
            .collect();
        self.show_cms_items(i, items, start, explicit)
    }

    fn template_tag_completion(
        &mut self,
        i: usize,
        text: &str,
        caret: usize,
        language: Language,
        explicit: bool,
    ) -> bool {
        use rustphp_syntax::smarty::{self as sm, Kind};
        let opts = self.template_options(language);
        let tokens = sm::tokenize(text, &opts);
        let word_start = text[..caret]
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
            .map_or(0, |p| p + 1);
        let before = &text[..word_start];
        let typed = &text[word_start..caret];
        let in_tag = tokens.iter().any(|t| {
            !matches!(t.kind, Kind::Text | Kind::Comment | Kind::Literal)
                && t.range.start < caret
                && caret <= t.range.end
        }) || before.ends_with(opts.left.as_str())
            || before.ends_with(&format!("{}/", opts.left));
        let mk = |label: &str, kind: CompletionKind, detail: &str| CompletionItem {
            label: label.into(),
            insert: label.to_string(),
            detail: detail.into(),
            kind,
            caret_offset: None,
            priority: 0,
        };
        let items: Vec<CompletionItem> = if before.ends_with('$') && in_tag {
            let mut vars: Vec<String> = if language == Language::Smarty {
                self.smarty_variables().iter().cloned().collect()
            } else {
                Vec::new()
            };
            // Variables of this template (`{assign var=…}`, `{var $x}`, `$x` uses).
            for t in tokens.iter().filter(|t| t.kind == Kind::Variable) {
                let name = &text[t.range.start + 1..t.range.end];
                if !name.is_empty() && t.range.end != caret {
                    vars.push(name.to_string());
                }
            }
            vars.sort();
            vars.dedup();
            vars.iter()
                .filter(|v| v.starts_with(typed))
                .map(|v| mk(v, CompletionKind::Variable, "template variable"))
                .collect()
        } else if before.ends_with('|') && in_tag {
            sm::modifiers_of(opts.dialect)
                .iter()
                .filter(|m| m.starts_with(typed))
                .map(|m| mk(m, CompletionKind::Function, "modifier"))
                .collect()
        } else if before.ends_with(&format!("{}/", opts.left)) {
            sm::blocks_of(opts.dialect)
                .iter()
                .filter(|m| m.starts_with(typed))
                .map(|m| mk(m, CompletionKind::Keyword, "closing tag"))
                .collect()
        } else if before.ends_with(opts.left.as_str()) {
            sm::tags_of(opts.dialect)
                .iter()
                .filter(|m| m.starts_with(typed))
                .map(|m| mk(m, CompletionKind::Keyword, "tag"))
                .collect()
        } else {
            return false;
        };
        self.show_cms_items(i, items, word_start, explicit)
    }

    // ----- Find Usages ------------------------------------------------------------------------

    /// Find Usages of the WordPress hook or Drupal hook at the caret. False
    /// when the caret is on neither.
    pub(super) fn cms_find_usages(&mut self) -> bool {
        let Some((_, path, text, caret)) = self.active_text() else {
            return false;
        };
        if !is_php_like(&path) {
            return false;
        }
        if let Some(hook) = wordpress::hook_at(&text, caret) {
            let Some(index) = self.wp_hooks_live() else {
                return false;
            };
            let matches: Vec<rustphp_search::SearchMatch> = index
                .sites_of(&hook.name)
                .iter()
                .map(|s| rustphp_search::SearchMatch {
                    path: s.path.clone(),
                    line: s.line,
                    start: s.column,
                    end: s.column + s.range.len(),
                    line_text: s.line_text.clone(),
                })
                .collect();
            let n = matches.len();
            self.pin_find_results(format!("Usages of hook '{}' ({n})", hook.name), matches);
            return true;
        }
        let hook = drupal::hook_in_comment_at(&text, caret)
            .map(|h| h.0)
            .or_else(|| {
                path.to_string_lossy()
                    .ends_with(".api.php")
                    .then(|| {
                        let line = scan::line_of(&text, caret);
                        drupal::scan_api(&path, &text)
                            .into_iter()
                            .find(|d| d.line == line)
                            .map(|d| d.name)
                    })
                    .flatten()
            });
        let Some(hook) = hook else {
            return false;
        };
        let Some(project) = self.drupal_project() else {
            return false;
        };
        let matches: Vec<rustphp_search::SearchMatch> = project
            .implementations_of(&hook)
            .iter()
            .map(|i| {
                let source = std::fs::read_to_string(&i.path).unwrap_or_default();
                let line_start = source[..i.range.start.min(source.len())]
                    .rfind('\n')
                    .map_or(0, |p| p + 1);
                rustphp_search::SearchMatch {
                    path: i.path.clone(),
                    line: i.line,
                    start: i.range.start - line_start,
                    end: i.range.end - line_start,
                    line_text: source.lines().nth(i.line).unwrap_or("").to_string(),
                }
            })
            .collect();
        let n = matches.len();
        self.pin_find_results(format!("Implementations of hook_{hook} ({n})"), matches);
        true
    }

    // ----- Endpoints --------------------------------------------------------------------------

    /// Drupal routes in the Endpoints tool window. False for other projects.
    pub(super) fn cms_endpoints(&mut self) -> bool {
        let Some(project) = self.drupal_project() else {
            return self.cms.drupal_job.is_some();
        };
        self.endpoints_panel.endpoints = project
            .routes
            .iter()
            .filter(|r| !r.path.is_empty())
            .map(|route| Endpoint {
                target: None,
                framework: "Drupal",
                methods: vec!["GET".into()],
                path: route.path.clone(),
                handler: if route.handler.is_empty() {
                    route.name.clone()
                } else {
                    format!("{} ({})", route.handler, route.name)
                },
                file: route.file.clone(),
                line: route.line,
                params: route
                    .path
                    .split('{')
                    .skip(1)
                    .filter_map(|part| part.split_once('}'))
                    .map(|(name, _)| EndpointParam {
                        name: name.to_string(),
                        location: ParamLocation::Path,
                        annotation: String::new(),
                    })
                    .collect(),
                body: None,
            })
            .collect();
        self.endpoints_panel.files_scanned = project.routes.len();
        self.endpoints_panel.scanned = true;
        true
    }

    // ----- Implement Drupal Hook --------------------------------------------------------------

    pub(super) fn open_drupal_implement_hook(&mut self) {
        let module = self
            .active_text()
            .and_then(|(_, path, _, _)| drupal::module_of(&path));
        if module.is_none() {
            self.set_status(
                "Implement Drupal Hook works in .module / .install / .theme / .inc files",
            );
            return;
        }
        if self.drupal_project().is_none() && self.cms.drupal_job.is_none() {
            self.set_status(
                "This project is not a Drupal site or module (Settings › PHP › Frameworks)",
            );
            return;
        }
        self.cms.implement_hook = Some(String::new());
    }

    /// Inserts the implementation of `hook` at the caret line.
    fn implement_drupal_hook(&mut self, hook: &str) {
        let Some((i, path, _, _)) = self.active_text() else {
            return;
        };
        let (Some(module), Some(project)) = (drupal::module_of(&path), self.drupal_project())
        else {
            return;
        };
        let Some(def) = project.hooks.iter().find(|h| h.name == hook) else {
            return;
        };
        let stub = def.implementation(&format!("{module}_{}", def.name));
        let state = &mut self.tabs[i].state;
        let line = state.doc.line_of(state.primary().head());
        state.move_primary_to(rustphp_core::Position::new(line as u32, 0));
        state.insert_text(&format!("{stub}\n"), &crate::editor::EditOptions::default());
    }

    // ----- the framework command popup --------------------------------------------------------

    /// The framework console of the project: WP-CLI, Drush or the Magento CLI.
    fn detected_console(&mut self) -> Option<Tool> {
        let (root, settings) = self.cms_settings()?;
        if settings.wordpress_enabled(&root) {
            Some(Tool::WpCli)
        } else if settings.drupal_enabled(&root) {
            Some(Tool::Drush)
        } else if settings.magento_enabled(&root) {
            Some(Tool::Magento)
        } else {
            None
        }
    }

    /// The script and working directory of `tool`.
    fn console_script(&mut self, tool: Tool) -> (PathBuf, PathBuf) {
        let root = self.project_root();
        let settings = self.cms_settings().map(|(_, s)| s).unwrap_or_default();
        match tool {
            Tool::WpCli => {
                let install = settings.wordpress_install(&root);
                let script =
                    console::script(tool, &root, install.as_deref(), &settings.wordpress.wp_cli);
                (script, install.unwrap_or(root))
            }
            Tool::Drush => {
                let drupal_root = settings.drupal_root(&root);
                let script =
                    console::script(tool, &root, drupal_root.as_deref(), &settings.drupal.drush);
                (script, root)
            }
            Tool::Magento | Tool::Artisan => (console::script(tool, &root, None, ""), root),
        }
    }

    pub(super) fn open_framework_console(&mut self) {
        let Some(tool) = self.detected_console() else {
            self.set_status(
                "No WordPress, Drupal or Magento project detected (Settings › PHP › Frameworks)",
            );
            return;
        };
        self.cms.console = Some((tool, String::new(), String::new()));
        self.load_console_commands(tool);
    }

    fn load_console_commands(&mut self, tool: Tool) {
        if self.cms.commands.contains_key(&tool) || self.cms.commands_job.is_some() {
            return;
        }
        let (script, dir) = self.console_script(tool);
        let php = PathBuf::from("php");
        let handle = TaskManager::global()
            .task(format!("Listing {} commands", tool.name()))
            .spawn(move |_| Ok(console::list_commands(tool, &script, &dir, &php)));
        self.cms.commands_job = Some((tool, handle));
    }

    /// Runs `command arguments` with `tool` in the Run tool window.
    pub(super) fn run_framework_command(&mut self, tool: Tool, command: &str, arguments: &str) {
        let (script, dir) = self.console_script(tool);
        let cfg = console::run_config(tool, &script, &dir, command, arguments);
        self.launch_context(cfg, crate::run_context::RunMode::Run);
    }

    /// Per frame: the "Run Framework Command" and "Implement Drupal Hook" popups.
    pub(super) fn cms_popups_ui(&mut self, ctx: &egui::Context) {
        self.implement_hook_ui(ctx);
        let Some((tool, filter, arguments)) = &mut self.cms.console else {
            return;
        };
        let tool_now = *tool;
        let commands = self.cms.commands.get(&tool_now).cloned();
        let mut open = true;
        let mut run: Option<String> = None;
        let mut switch: Option<Tool> = None;
        egui::Window::new(crate::i18n::tr_fmt(
            "Run {tool} Command",
            &[("tool", &tool_now.name())],
        ))
        .collapsible(false)
        .default_width(600.0)
        .open(&mut open)
        .show_modal(ctx, |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("framework_console_tool")
                    .selected_text(tool_now.name())
                    .show_ui(ui, |ui| {
                        for t in [Tool::WpCli, Tool::Drush, Tool::Magento] {
                            if ui.selectable_label(t == tool_now, t.name()).clicked() {
                                switch = Some(t);
                            }
                        }
                    })
                    .combo_named(crate::i18n::tr_static("Console tool"));
                ui.label(tool_now.prompt());
                ui.add(
                    egui::TextEdit::singleline(filter)
                        .hint_text(crate::i18n::tr_static("command"))
                        .desired_width(220.0),
                )
                .request_focus();
                ui.add(
                    egui::TextEdit::singleline(arguments)
                        .hint_text(crate::i18n::tr_static("arguments"))
                        .desired_width(180.0),
                );
            });
            match &commands {
                None => {
                    ui.label(crate::i18n::tr_static("Loading the commands…"));
                }
                Some(Err(error)) => {
                    ui.label(egui::RichText::new(error).small());
                }
                Some(Ok(list)) => {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            let query = filter.trim().to_string();
                            for (name, description) in list
                                .iter()
                                .filter(|(n, _)| query.is_empty() || n.contains(&query))
                                .take(300)
                            {
                                let response =
                                    ui.selectable_label(false, format!("{name}    {description}"));
                                if response.clicked() {
                                    *filter = name.clone();
                                }
                                if response.double_clicked() {
                                    run = Some(name.clone());
                                }
                            }
                        });
                }
            }
            ui.horizontal(|ui| {
                if ui.button(crate::i18n::tr_static("Run")).clicked() && !filter.trim().is_empty() {
                    run = Some(filter.trim().to_string());
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !filter.trim().is_empty() {
                run = Some(filter.trim().to_string());
            }
        });
        if let Some(t) = switch {
            self.cms.console = Some((t, String::new(), String::new()));
            self.load_console_commands(t);
            return;
        }
        if !open {
            self.cms.console = None;
            return;
        }
        if let Some(command) = run {
            let arguments = arguments.clone();
            self.cms.console = None;
            self.run_framework_command(tool_now, &command, &arguments);
        }
    }

    fn implement_hook_ui(&mut self, ctx: &egui::Context) {
        let Some(filter) = &mut self.cms.implement_hook else {
            return;
        };
        let hooks: Vec<(String, String)> = self
            .cms
            .drupal
            .as_ref()
            .map(|(_, p, _)| {
                p.hooks
                    .iter()
                    .map(|h| (h.name.clone(), h.summary.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut open = true;
        let mut chosen = None;
        egui::Window::new(crate::i18n::tr_static("Implement Drupal Hook"))
            .collapsible(false)
            .default_width(560.0)
            .open(&mut open)
            .show_modal(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(filter)
                        .hint_text(crate::i18n::tr_static("hook name, e.g. form_alter"))
                        .desired_width(400.0),
                )
                .request_focus();
                if hooks.is_empty() {
                    ui.label(crate::i18n::tr_static("Loading the hooks…"));
                }
                let query = filter.trim().to_string();
                let shown: Vec<&(String, String)> = hooks
                    .iter()
                    .filter(|(n, _)| query.is_empty() || n.contains(&query))
                    .take(300)
                    .collect();
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (name, summary) in &shown {
                            if ui
                                .selectable_label(false, format!("hook_{name}    {summary}"))
                                .clicked()
                            {
                                chosen = Some(name.clone());
                            }
                        }
                    });
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    chosen = shown.first().map(|(n, _)| n.clone());
                }
            });
        if !open {
            self.cms.implement_hook = None;
        }
        if let Some(hook) = chosen {
            self.cms.implement_hook = None;
            self.implement_drupal_hook(&hook);
        }
    }

    // ----- settings ---------------------------------------------------------------------------

    /// Settings › PHP › Frameworks: Symfony, WordPress, Drupal, Joomla!, Magento.
    pub(super) fn page_php_frameworks_all(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Symfony")
            .default_open(true)
            .show(ui, |ui| self.page_php_symfony(ui));
        let Some((root, mut settings)) = self.cms_settings() else {
            return;
        };
        let before = settings.clone();
        let mut quality: Option<&'static str> = None;
        let mut style: Option<&'static str> = None;
        let dim = self.theme.text_dim;
        egui::CollapsingHeader::new("WordPress")
            .default_open(true)
            .show(ui, |ui| {
                let detected = wordpress::detect(&root);
                let mut enabled = settings.wordpress.enabled.unwrap_or(detected);
                let label = integration_label("WordPress", detected);
                if ui.checkbox(&mut enabled, label).changed() {
                    settings.wordpress.enabled = Some(enabled);
                }
                egui::Grid::new("wordpress_settings")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr_static("Installation path"));
                        ui.add(
                            egui::TextEdit::singleline(&mut settings.wordpress.install_path)
                                .hint_text(crate::i18n::tr_static("blank: found from the project"))
                                .desired_width(320.0),
                        );
                        ui.end_row();
                        ui.label("WP-CLI");
                        ui.add(
                            egui::TextEdit::singleline(&mut settings.wordpress.wp_cli)
                                .hint_text("wp, vendor/bin/wp or wp-cli.phar")
                                .desired_width(320.0),
                        );
                        ui.end_row();
                    });
                if let Some(install) = settings.wordpress_install(&root) {
                    ui.label(
                        egui::RichText::new(format!(
                            "WordPress {} at {} (on the include path)",
                            wordpress::version(&install).unwrap_or_default(),
                            install.display()
                        ))
                        .color(dim)
                        .small(),
                    );
                }
                if ui
                    .button(crate::i18n::tr_static("Open wp-config.php"))
                    .clicked()
                {
                    if let Some(config) = self.wp_config_snapshot() {
                        self.navigate_to(&config.path, TextRange::empty(TextSize::from(0)));
                    } else {
                        self.set_status(crate::i18n::tr_static(
                            "No readable WordPress configuration found",
                        ));
                    }
                }
                ui.horizontal(|ui| {
                    if ui
                        .button(crate::i18n::tr_static("WordPress code style"))
                        .clicked()
                    {
                        style = Some("WordPress");
                    }
                    if ui
                        .button(crate::i18n::tr_static("WordPress Coding Standards (PHPCS)"))
                        .clicked()
                    {
                        quality = Some("WordPress");
                    }
                });
            });
        egui::CollapsingHeader::new("Drupal")
            .default_open(true)
            .show(ui, |ui| {
                let detected = drupal::detect(&root);
                let mut enabled = settings.drupal.enabled.unwrap_or(detected);
                let label = integration_label("Drupal", detected);
                if ui.checkbox(&mut enabled, label).changed() {
                    settings.drupal.enabled = Some(enabled);
                }
                egui::Grid::new("drupal_settings")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr_static("Drupal root"));
                        ui.add(
                            egui::TextEdit::singleline(&mut settings.drupal.install_path)
                                .hint_text(crate::i18n::tr_static(
                                    "blank: web/, docroot/ or the project",
                                ))
                                .desired_width(320.0),
                        );
                        ui.end_row();
                        ui.label(crate::i18n::tr_static("Version"));
                        ui.add(
                            egui::TextEdit::singleline(&mut settings.drupal.version)
                                .hint_text(crate::i18n::tr_static(
                                    "blank: from core/lib/Drupal.php",
                                ))
                                .desired_width(120.0),
                        );
                        ui.end_row();
                        ui.label("Drush");
                        ui.add(
                            egui::TextEdit::singleline(&mut settings.drupal.drush)
                                .hint_text("vendor/bin/drush")
                                .desired_width(320.0),
                        );
                        ui.end_row();
                    });
                if let Some(dr) = settings.drupal_root(&root) {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr_fmt(
                            "Drupal {version} at {path}",
                            &[
                                ("version", &drupal::version(&dr).unwrap_or_default()),
                                ("path", &dr.display()),
                            ],
                        ))
                        .color(dim)
                        .small(),
                    );
                }
                ui.horizontal(|ui| {
                    if ui
                        .button(crate::i18n::tr_static("Drupal code style"))
                        .clicked()
                    {
                        style = Some("Drupal");
                    }
                    if ui
                        .button(crate::i18n::tr_static("Drupal coding standard (PHPCS)"))
                        .clicked()
                    {
                        quality = Some("Drupal");
                    }
                });
            });
        egui::CollapsingHeader::new("Joomla!").show(ui, |ui| {
            let detected = magento::detect_joomla(&root);
            let mut enabled = settings.joomla.enabled.unwrap_or(detected);
            if ui
                .checkbox(&mut enabled, integration_label("Joomla!", detected))
                .changed()
            {
                settings.joomla.enabled = Some(enabled);
            }
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr_static("Installation path"));
                ui.add(
                    egui::TextEdit::singleline(&mut settings.joomla.install_path)
                        .hint_text(crate::i18n::tr_static("blank: the project or an ancestor"))
                        .desired_width(320.0),
                );
            });
            if ui
                .button(crate::i18n::tr_static("Joomla code style"))
                .clicked()
            {
                style = Some("Joomla");
            }
        });
        egui::CollapsingHeader::new("Magento 2").show(ui, |ui| {
            let detected = magento::detect(&root);
            let mut enabled = settings.magento.enabled.unwrap_or(detected);
            if ui
                .checkbox(&mut enabled, integration_label("Magento 2", detected))
                .changed()
            {
                settings.magento.enabled = Some(enabled);
            }
            let modules = magento::modules(&root);
            if !modules.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "Modules: {}",
                        modules
                            .iter()
                            .map(|m| m.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                    .color(dim)
                    .small(),
                );
            }
            if ui
                .button(crate::i18n::tr_static("Magento 2 code style"))
                .clicked()
            {
                style = Some("Magento2");
            }
        });
        if settings != before {
            // The WordPress / Joomla! core goes on the include path.
            let mut php_settings =
                rustphp_project::php::project_settings::PhpProjectSettings::load(&root);
            let mut added = false;
            if settings.wordpress_enabled(&root) {
                if let Some(install) = settings.wordpress_install(&root) {
                    if !install.starts_with(&root) {
                        added |= php_settings.add_include_path(&root, &install);
                    }
                }
            }
            if settings.joomla_enabled(&root) {
                if let Some(install) = cms::configured(&root, &settings.joomla.install_path) {
                    if !install.starts_with(&root) && install.is_dir() {
                        added |= php_settings.add_include_path(&root, &install);
                    }
                }
            }
            if added {
                if let Err(error) = php_settings.save(&root) {
                    self.set_status(format!("Cannot update the include path: {error}"));
                }
                self.php_index.files_changed();
            }
            self.save_cms_settings(&root, settings);
        }
        if let Some(name) = style {
            if let Some(mut preset) = rustphp_settings::php_style::PhpStyle::preset(name) {
                preset.arrangement = self.settings.code_style.php.arrangement.clone();
                self.settings.code_style.php = preset;
                self.set_status(format!("PHP code style set from {name}"));
            }
        }
        if let Some(standard) = quality {
            use rustphp_run::php::quality::{QualityTool, QualityToolsSettings, ToolConfig};
            let mut quality = QualityToolsSettings::load(&root);
            let config = quality
                .tools
                .entry(QualityTool::Phpcs)
                .or_insert_with(|| ToolConfig::for_tool(QualityTool::Phpcs));
            config.enabled = true;
            config.ruleset = standard.into();
            match quality.save(&root) {
                Ok(()) => self.set_status(format!(
                    "PHP_CodeSniffer uses the {standard} standard (install it with Composer: {})",
                    if standard == "WordPress" {
                        "wp-coding-standards/wpcs"
                    } else {
                        "drupal/coder"
                    }
                )),
                Err(error) => self.set_status(format!("Cannot save the quality tools: {error}")),
            }
        }
    }

    /// Settings › PHP › Smarty.
    pub(super) fn page_php_smarty(&mut self, ui: &mut egui::Ui) {
        let Some((root, mut settings)) = self.cms_settings() else {
            ui.label(crate::i18n::tr_static(
                "Open a project to configure Smarty.",
            ));
            return;
        };
        let before = settings.clone();
        ui.strong("Smarty");
        egui::Grid::new("smarty_settings")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(crate::i18n::tr_static("Left delimiter"));
                ui.add(
                    egui::TextEdit::singleline(&mut settings.smarty.left_delimiter)
                        .desired_width(80.0),
                );
                ui.end_row();
                ui.label(crate::i18n::tr_static("Right delimiter"));
                ui.add(
                    egui::TextEdit::singleline(&mut settings.smarty.right_delimiter)
                        .desired_width(80.0),
                );
                ui.end_row();
                ui.label(crate::i18n::tr_static("Template directories"));
                let mut dirs = settings.smarty.template_dirs.join("\n");
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut dirs)
                            .desired_rows(3)
                            .desired_width(320.0),
                    )
                    .changed()
                {
                    settings.smarty.template_dirs = dirs
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                ui.end_row();
            });
        if settings != before {
            self.save_cms_settings(&root, settings);
            // Re-highlight open templates.
            for tab in &mut self.tabs {
                if tab.state.language == Language::Smarty {
                    tab.state.invalidate_highlight();
                }
            }
        }
    }
}

/// PHP-like files below `dir` (not `vendor`, `node_modules`, VCS folders).
fn walk_php(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let name = entry.file_name();
                if !matches!(
                    name.to_string_lossy().as_ref(),
                    ".git" | "node_modules" | ".rustphp" | ".idea" | "vendor"
                ) {
                    stack.push(path);
                }
            } else if kind.is_file() && is_php_like(&path) {
                out.push(path);
                if out.len() > 50_000 {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(app: &mut IdeApp, done: impl Fn(&IdeApp) -> bool) {
        let start = std::time::Instant::now();
        while !done(app) && start.elapsed().as_secs() < 120 {
            app.poll_cms();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app.poll_cms();
    }

    fn caret(app: &mut IdeApp, at: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(at as u32))]);
    }

    fn labels(app: &IdeApp) -> Vec<String> {
        app.completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect()
    }

    #[test]
    fn wordpress_config_uses_inactive_unsaved_documents_in_safe_mode() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("wp-includes")).unwrap();
        std::fs::write(
            root.join("wp-includes/version.php"),
            "<?php $wp_version = '6.8';",
        )
        .unwrap();
        let config = root.join("wp-config.php");
        let initial = "<?php define('CUSTOM_CONFIG', 'disk'); $table_prefix = 'site_';";
        std::fs::write(&config, initial).unwrap();
        let plugin = root.join("plugin.php");
        let code = "<?php echo CUSTOM_CONFIG; echo $table_prefix;";
        std::fs::write(&plugin, code).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.safe_mode = true;
        app.open_file(&config);
        let index = app.active.unwrap();
        app.tabs[index].state.apply_text_edits(
            vec![(
                TextRange::new(TextSize::new(0), TextSize::new(initial.len() as u32)),
                "<?php define('CUSTOM_CONFIG', 'unsaved'); $table_prefix = 'edited_';".into(),
            )],
            "fixture",
        );
        app.open_file(&plugin);
        let snapshot = app.wp_config_snapshot().unwrap();
        assert_eq!(snapshot.string("CUSTOM_CONFIG"), Some("unsaved"));
        caret(&mut app, code.find("CUSTOM_CONFIG").unwrap() + 6);
        assert!(app.open_cms_completion(true));
        assert!(labels(&app).contains(&"CUSTOM_CONFIG".to_string()));
        assert!(app
            .completion
            .items
            .iter()
            .all(|item| !item.detail.contains("unsaved")));
        assert!(app.cms_navigation(TextSize::new(
            (code.find("CUSTOM_CONFIG").unwrap() + 3) as u32
        )));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(config.as_path())
        );
        assert_eq!(std::fs::read_to_string(&config).unwrap(), initial);
    }

    #[test]
    fn wordpress_hooks_complete_navigate_and_find_usages() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("wp-includes")).unwrap();
        std::fs::write(
            root.join("wp-includes/version.php"),
            "<?php\n$wp_version = '6.8.3';\n",
        )
        .unwrap();
        std::fs::write(
            root.join("wp-includes/post.php"),
            "<?php\nfunction wp_insert_post() {\n  do_action( 'init' );\n  do_action( \"save_post_{$post->post_type}\", $id );\n  return apply_filters( 'the_title', $t, $id );\n}\n",
        )
        .unwrap();
        let plugin = root.join("wp-content/plugins/demo");
        std::fs::create_dir_all(&plugin).unwrap();
        let code = "<?php\n/* Plugin Name: Demo */\nadd_action( 'init', 'demo_init' );\nadd_filter( 'the_title', 'demo_title' );\nadd_action( 'save_post_page', 'demo_saved' );\nfunction demo_init() {}\n";
        std::fs::write(plugin.join("demo.php"), code).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.wp_hooks();
        wait(&mut app, |a| a.cms.hooks.is_some());
        assert!(app.wp_hooks().is_some_and(|h| !h.sites.is_empty()));
        app.open_file(&plugin.join("demo.php"));
        // Completion in add_filter( '…' ): filters only.
        caret(&mut app, code.find("'the_title'").unwrap() + 4);
        assert!(app.open_cms_completion(true));
        let l = labels(&app);
        assert!(l.contains(&"the_title".to_string()), "{l:?}");
        assert!(!l.contains(&"init".to_string()), "{l:?}");
        // add_action → do_action in the core.
        let at = code.find("'init'").unwrap() + 2;
        assert!(app.cms_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert_eq!(
            active.path.as_deref(),
            Some(root.join("wp-includes/post.php").as_path())
        );
        assert_eq!(active.doc.line_of(active.primary().head()), 2);
        // A dynamic core hook.
        app.open_file(&plugin.join("demo.php"));
        let at = code.find("save_post_page").unwrap() + 2;
        assert!(app.cms_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert_eq!(active.doc.line_of(active.primary().head()), 3);
        // Find Usages of 'init'.
        app.open_file(&plugin.join("demo.php"));
        caret(&mut app, code.find("'init'").unwrap() + 2);
        assert!(app.cms_find_usages());
        let (title, matches) = app.nav.pinned.clone().unwrap();
        assert!(title.contains("'init'"), "{title}");
        assert_eq!(matches.len(), 2);
        // The callback.
        let at = code.find("demo_init'").unwrap() + 2;
        assert!(app.cms_navigation(TextSize::new(at as u32)));
    }

    /// The real checkout (RUSTPHP_DRUPAL_ROOT with modules/custom/acme/acme.module).
    #[test]
    #[ignore = "needs a Drupal checkout (RUSTPHP_DRUPAL_ROOT)"]
    fn real_drupal_untyped_hook_argument_completes_members() {
        let root = PathBuf::from(std::env::var("RUSTPHP_DRUPAL_ROOT").unwrap());
        let cache = tempfile::tempdir().unwrap();
        let module = root.join("modules/custom/acme/acme.module");
        let code = std::fs::read_to_string(&module).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(&root);
        let mut app = IdeApp::new(settings, Some(root.clone()));
        app.php_index.sync(Some(&root), std::iter::empty());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
        while app.php_index.current().is_none() {
            app.php_index.maintain(cache.path());
            assert!(std::time::Instant::now() < deadline, "PHP index");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.drupal_project();
        wait(&mut app, |a| a.cms.drupal.is_some());
        let project = app.drupal_project().unwrap();
        eprintln!(
            "hooks {} extensions {} form_alter {:?} acme {:?}",
            project.hooks.len(),
            project.extensions.len(),
            project
                .hooks
                .iter()
                .filter(|h| h.name == "form_alter")
                .map(|h| h.path.clone())
                .collect::<Vec<_>>(),
            project
                .extensions
                .iter()
                .filter(|e| e.name == "acme")
                .map(|e| e.dir.clone())
                .collect::<Vec<_>>(),
        );
        let db = app.php_db();
        eprintln!(
            "indexed hook_form_alter: {:?}",
            db.source().function_files("hook_form_alter")
        );
        app.open_file(&module);
        let at = code.find("$form_state->").unwrap() + "$form_state->".len();
        caret(&mut app, at);
        let path = app.tabs[app.active.unwrap()].state.path.clone().unwrap();
        let db = app.php_db();
        eprintln!(
            "type {:?}",
            rustphp_semantic::php::query::type_at(&db, &path, TextSize::new((at - 3) as u32))
        );
        app.open_completion(true);
        let l = labels(&app);
        assert!(l.contains(&"getValue".to_string()), "{l:?}");
    }

    /// The real checkout (RUSTPHP_DRUPAL_ROOT with modules/custom/acme/acme.services.yml
    /// ending in `class: Drupal\acme\Gr` and src/Greeter.php).
    #[test]
    #[ignore = "needs a Drupal checkout (RUSTPHP_DRUPAL_ROOT)"]
    fn real_drupal_services_yaml_completes_module_class() {
        let root = PathBuf::from(std::env::var("RUSTPHP_DRUPAL_ROOT").unwrap());
        let cache = tempfile::tempdir().unwrap();
        let services = root.join("modules/custom/acme/acme.services.yml");
        let code = std::fs::read_to_string(&services).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(&root);
        let mut app = IdeApp::new(settings, Some(root.clone()));
        app.php_index.sync(Some(&root), std::iter::empty());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
        while app.php_index.current().is_none() {
            app.php_index.maintain(cache.path());
            assert!(std::time::Instant::now() < deadline, "PHP index");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.drupal_project();
        wait(&mut app, |a| a.cms.drupal.is_some());
        let project = app.drupal_project().unwrap();
        app.open_file(&services);
        let at = code.trim_end().len();
        caret(&mut app, at);
        let context =
            rustphp_semantic::php::cms::drupal_native::yaml_context(&project, &services, &code, at);
        eprintln!("context {:?}", context.as_ref().map(|c| c.prefix.clone()));
        let db = app.php_db();
        eprintln!(
            "declared {:?} namespace files {:?}",
            db.declared_class("Drupal\\acme\\Greeter")
                .map(|c| c.fqn.clone()),
            db.source().namespace_files("Drupal\\acme").map(|n| n.files)
        );
        app.open_completion(true);
        let l = labels(&app);
        assert!(l.contains(&"Drupal\\acme\\Greeter".to_string()), "{l:?}");
    }

    #[test]
    fn drupal_untyped_hook_argument_completes_api_contract_members() {
        let dir = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("composer.json", "{\"name\": \"acme/site\"}");
        write(
            "core/lib/Drupal.php",
            "<?php\nclass Drupal {\n  const VERSION = '11.2.5';\n}\n",
        );
        write(
            "core/lib/Drupal/Core/Form/FormStateInterface.php",
            "<?php\nnamespace Drupal\\Core\\Form;\ninterface FormStateInterface {\n  public function getValue($key, $default = NULL);\n}\n",
        );
        write(
            "core/lib/Drupal/Core/Form/form.api.php",
            "<?php\n/**\n * Perform alterations before a form is rendered.\n */\nfunction hook_form_alter(&$form, \\Drupal\\Core\\Form\\FormStateInterface $form_state, $form_id): void {\n}\n",
        );
        write(
            "modules/custom/acme/acme.info.yml",
            "name: Acme\ntype: module\n",
        );
        let code = "<?php\nfunction acme_form_alter(&$form, $form_state, $form_id) {\n  $form_state->\n}\n";
        write("modules/custom/acme/acme.module", code);
        let mut settings = Settings::default();
        settings.trust_project(root);
        let mut app = IdeApp::new(settings, Some(root.to_path_buf()));
        app.php_index.sync(Some(root), std::iter::empty());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while app.php_index.current().is_none() {
            app.php_index.maintain(cache.path());
            assert!(std::time::Instant::now() < deadline, "PHP index");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.drupal_project();
        wait(&mut app, |a| a.cms.drupal.is_some());
        app.open_file(&root.join("modules/custom/acme/acme.module"));
        caret(&mut app, code.find("->").unwrap() + 2);
        app.open_completion(true);
        let l = labels(&app);
        assert!(l.contains(&"getValue".to_string()), "{l:?}");
    }

    #[test]
    fn drupal_hooks_yaml_and_completion() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("web/core/lib")).unwrap();
        std::fs::write(
            root.join("web/core/lib/Drupal.php"),
            "<?php\nclass Drupal {\n  const VERSION = '11.2.5';\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("web/core/core.api.php"),
            "<?php\n/**\n * Perform alterations before a form is rendered.\n */\nfunction hook_form_alter(&$form, $form_state, $form_id) {\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("web/core/core.services.yml"),
            "services:\n  current_user:\n    class: Drupal\\Core\\Session\\AccountProxy\n",
        )
        .unwrap();
        let module = root.join("web/modules/custom/demo");
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(module.join("demo.info.yml"), "name: Demo\ntype: module\n").unwrap();
        let code = "<?php\n/**\n * Implements hook_form_alter().\n */\nfunction demo_form_alter(&$form, $form_state, $form_id) {\n  $u = \\Drupal::service('current_user');\n}\nfunction demo_fo";
        std::fs::write(module.join("demo.module"), code).unwrap();
        let services = "services:\n  demo.greeter:\n    class: Drupal\\demo\\Greeter\n    arguments: ['@current_user']\n";
        std::fs::write(module.join("demo.services.yml"), services).unwrap();
        std::fs::write(
            module.join("demo.routing.yml"),
            "demo.view:\n  path: '/demo/{item}'\n  defaults:\n    _controller: '\\Drupal\\demo\\Controller\\Demo::view'\n",
        )
        .unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.drupal_project();
        wait(&mut app, |a| a.cms.drupal.is_some());
        let project = app.drupal_project().unwrap();
        assert_eq!(project.version, "11.2.5");
        assert_eq!(project.implementations_of("form_alter").len(), 1);
        assert!(app.cms_endpoints());
        let endpoint = app
            .endpoints_panel
            .endpoints
            .iter()
            .find(|e| e.path == "/demo/{item}")
            .expect("Drupal route in the shared endpoints panel");
        assert_eq!(endpoint.framework, "Drupal");
        assert_eq!(endpoint.file, module.join("demo.routing.yml"));
        assert_eq!(endpoint.line, 0);
        assert_eq!(endpoint.params[0].name, "item");
        app.open_file(&module.join("demo.module"));
        // The implementation → hook_form_alter().
        let at = code.find("demo_form_alter").unwrap() + 3;
        assert!(app.cms_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert!(active.path.as_ref().unwrap().ends_with("core.api.php"));
        assert_eq!(active.doc.line_of(active.primary().head()), 4);
        // \Drupal::service('…') → core.services.yml.
        app.open_file(&module.join("demo.module"));
        let at = code.find("current_user").unwrap() + 2;
        assert!(app.cms_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert!(active.path.as_ref().unwrap().ends_with("core.services.yml"));
        // `function demo_fo|`: hook implementation completion.
        app.open_file(&module.join("demo.module"));
        caret(&mut app, code.len());
        assert!(app.open_cms_completion(true));
        let item = app.completion.items.first().cloned().unwrap();
        assert_eq!(item.label, "demo_form_alter");
        assert!(item
            .insert
            .starts_with("demo_form_alter(&$form, $form_state, $form_id) {"));
        // '@current_user' in YAML.
        app.open_file(&module.join("demo.services.yml"));
        let at = services.find("current_user").unwrap() + 1;
        assert!(app.cms_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert!(active.path.as_ref().unwrap().ends_with("core.services.yml"));
        assert_eq!(active.doc.line_of(active.primary().head()), 1);
    }

    #[test]
    fn smarty_templates_complete_and_include() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("templates")).unwrap();
        std::fs::write(
            root.join("index.php"),
            "<?php\n$smarty->assign('title', 'Hi');\n",
        )
        .unwrap();
        std::fs::write(root.join("templates/footer.tpl"), "<footer/>\n").unwrap();
        let tpl = "{include file='footer.tpl'}\n{$ti}\n{$title|up}\n{";
        std::fs::write(root.join("templates/index.tpl"), tpl).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        app.smarty_variables();
        wait(&mut app, |a| a.cms.smarty_vars.is_some());
        app.open_file(&root.join("templates/index.tpl"));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.language,
            Language::Smarty
        );
        caret(&mut app, tpl.find("$ti").unwrap() + 3);
        assert!(app.open_cms_completion(true));
        assert_eq!(labels(&app), ["title"]);
        caret(&mut app, tpl.find("|up").unwrap() + 3);
        assert!(app.open_cms_completion(true));
        assert_eq!(labels(&app), ["upper"]);
        caret(&mut app, tpl.len());
        assert!(app.open_cms_completion(true));
        assert!(labels(&app).contains(&"foreach".to_string()));
        let at = tpl.find("footer").unwrap() + 2;
        assert!(app.cms_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert!(active.path.as_ref().unwrap().ends_with("footer.tpl"));
    }
}

#[cfg(test)]
mod drupal_snapshot_guards {
    use super::*;
    #[test]
    fn saving_settings_and_project_changes_retire_pending_snapshot_publishers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        let job = TaskManager::global()
            .task("synthetic Drupal snapshot")
            .spawn(|_| Ok(drupal::DrupalProject::default()));
        let token = job.token().clone();
        app.cms.drupal_job = Some((root.into(), job));
        let mut settings = CmsSettings::default();
        settings.drupal.enabled = Some(false);
        app.save_cms_settings(root, settings);
        assert!(token.is_cancelled());
        assert!(app.cms.drupal_job.is_none());
        assert!(app.cms.drupal.is_none());
        let job = TaskManager::global()
            .task("old project snapshot")
            .spawn(|_| Ok(drupal::DrupalProject::default()));
        let token = job.token().clone();
        app.cms.drupal_job = Some((root.join("previous-project"), job));
        assert!(app.drupal_project().is_none());
        assert!(token.is_cancelled());
        assert!(app.cms.drupal_job.is_none());
        let job = TaskManager::global()
            .task("late old project snapshot")
            .spawn(|_| Ok(drupal::DrupalProject::default()));
        app.cms.drupal_job = Some((root.join("previous-project"), job));
        for _ in 0..200 {
            app.poll_cms();
            if app.cms.drupal_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.cms.drupal_job.is_none());
        assert!(app.cms.drupal.is_none());
    }
}
