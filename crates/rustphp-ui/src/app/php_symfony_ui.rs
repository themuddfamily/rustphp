//! Symfony in the IDE (roadmap §8): the application model (routes,
//! services, parameters, commands, templates) loaded in the background,
//! completion and Go to Declaration of route names / service ids /
//! parameters / templates in PHP, Twig and YAML, unknown-reference
//! inspections, the Endpoints tool window, the "Run Symfony Command…"
//! popup and Settings › PHP › Frameworks › Symfony.
use super::*;
use crate::endpoints_panel::{Endpoint, EndpointParam, ParamLocation};
use rustphp_core::{TaskError, TaskHandle, TaskManager};
use rustphp_run::php::symfony::{self, context, SymfonyProject, SymfonySettings};

/// How long a loaded model is used before it is refreshed in the background.
const STALE: std::time::Duration = std::time::Duration::from_secs(120);

#[derive(Default)]
pub(crate) struct Symfony {
    /// The model of a project root and when it was loaded.
    model: Option<(PathBuf, SymfonyProject, std::time::Instant)>,
    job: Option<(PathBuf, u64, TaskHandle<SymfonyProject>)>,
    source_key: u64,
    /// Container snapshot installed in the current native semantic database.
    semantic_stamp: Option<(PathBuf, u64)>,
    /// `(document, version)` whose references were inspected.
    inspected: Option<(rustphp_text::DocumentId, u64)>,
    /// The "Run Symfony Command…" popup: filter, arguments.
    console: Option<(String, String)>,
    settings: Option<(PathBuf, SymfonySettings)>,
}

fn is_symfony_document(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    rustphp_run::php::is_php_script(path)
        || name.ends_with(".twig")
        || path
            .extension()
            .is_some_and(|e| e == "yaml" || e == "yml" || e == "xml")
}

impl IdeApp {
    /// Refresh static sources before consulting the native database cache.
    /// A missing/stale/disabled snapshot also removes the previous extension.
    pub(super) fn sync_symfony_semantic_snapshot(&mut self) {
        let stamp = self.symfony_project().and_then(|project| {
            self.project
                .as_ref()
                .map(|owner| (owner.root.clone(), project.container.stamp))
        });
        if self.symfony.semantic_stamp != stamp {
            self.symfony.semantic_stamp = stamp;
            self.php_native.reset();
            self.php_inspections.reset_framework_snapshot();
        }
    }

    pub(super) fn symfony_semantic_extension(
        &mut self,
    ) -> Option<std::sync::Arc<dyn rustphp_semantic::php::PhpExtension>> {
        self.sync_symfony_semantic_snapshot();
        let (owner, stamp) = self.symfony.semantic_stamp.as_ref()?;
        let (root, project, _) = self.symfony.model.as_ref()?;
        if root != owner || project.container.stamp != *stamp {
            return None;
        }
        Some(std::sync::Arc::new(
            rustphp_semantic::php::symfony_di::SymfonyDi::new(
                project.container.type_bindings(),
                *stamp,
            ),
        ))
    }

    pub(super) fn symfony_settings(&mut self) -> Option<(PathBuf, SymfonySettings)> {
        let root = self.project.as_ref().map(|p| p.root.clone())?;
        if self
            .symfony
            .settings
            .as_ref()
            .is_none_or(|(owner, _)| owner != &root)
        {
            self.symfony.settings = Some((root.clone(), SymfonySettings::load(&root)));
        }
        self.symfony.settings.clone()
    }

    fn symfony_source_snapshot(
        &self,
        root: &Path,
        settings: &SymfonySettings,
    ) -> (u64, Vec<(PathBuf, String)>) {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        root.hash(&mut hash);
        self.project_safe_mode().hash(&mut hash);
        let registry = self.php_registry();
        registry.project.hash(&mut hash);
        serde_json::to_string(&registry.interpreters.interpreters)
            .unwrap_or_default()
            .hash(&mut hash);
        // PATH participates when the selected runtime resolves a native executable.
        std::env::var_os("PATH").hash(&mut hash);
        serde_json::to_string(settings)
            .unwrap_or_default()
            .hash(&mut hash);
        let mut overlays: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| !tab.state.is_large_file())
            .filter_map(|tab| {
                let path = tab.state.path.as_ref()?;
                // An explicitly imported route file may be outside the project.
                // The backend admits overlays only within declared static targets.
                if !is_symfony_document(path) {
                    return None;
                }
                path.hash(&mut hash);
                tab.state.doc.identity().hash(&mut hash);
                tab.state.doc.version().hash(&mut hash);
                Some((path.clone(), tab.state.doc.text()))
            })
            .collect();
        overlays.sort_by(|a, b| a.0.cmp(&b.0));
        (hash.finish(), overlays)
    }
    fn start_symfony_refresh(&mut self, root: PathBuf, settings: SymfonySettings, runtime: bool) {
        if self.project_safe_mode() {
            return;
        }
        let (key, overlays) = self.symfony_source_snapshot(&root, &settings);
        let previous = runtime
            .then(|| {
                self.symfony
                    .model
                    .as_ref()
                    .filter(|(owner, _, _)| owner == &root && self.symfony.source_key == key)
                    .and_then(|(_, project, _)| project.runtime_container.clone())
            })
            .flatten();
        let mut editor_inputs = symfony::container_json::EditorInputs::default();
        if runtime {
            for tab in &self.tabs {
                if let Some(path) = tab
                    .state
                    .path
                    .as_ref()
                    .filter(|path| is_symfony_document(path))
                {
                    editor_inputs.dirty |= tab.state.doc.is_modified();
                    if !tab.state.is_large_file() {
                        match tab.state.doc.to_bytes() {
                            Ok(bytes) => {
                                editor_inputs.record(path, &bytes, tab.state.doc.is_modified())
                            }
                            Err(_) => editor_inputs.dirty = true,
                        }
                    }
                }
            }
        }

        if let Some((_, _, handle)) = self.symfony.job.take() {
            handle.cancel();
        }
        let mut settings = settings;
        // Project code runs only after an explicit runtime refresh click.
        settings.use_console = runtime;
        let mut launches = Vec::new();
        if runtime {
            let registry = self.php_registry();
            for args in symfony::runtime::refresh_commands() {
                match symfony::runtime::prepare(&root, &settings, args, &registry) {
                    Ok(launch) => launches.push(launch),
                    Err(error) => {
                        self.set_status(format!("Symfony: {error}"));
                        return;
                    }
                }
            }
        }
        let owner = root.clone();
        let handle = TaskManager::global()
            .task("Loading the Symfony application")
            .spawn(move |progress| {
                if progress.token().is_cancelled() {
                    return Err(TaskError::Cancelled);
                }
                let mut launches = launches.into_iter();
                let project = symfony::load_with_console_and_container(
                    &owner,
                    &settings,
                    &overlays,
                    previous,
                    Some(editor_inputs),
                    |_args| {
                        let launch = launches
                            .next()
                            .ok_or("No captured Symfony runtime launch")?;
                        symfony::runtime::capture(launch, &owner, progress.token())
                    },
                );
                if progress.token().is_cancelled() {
                    return Err(TaskError::Cancelled);
                }
                Ok(project)
            });
        self.symfony.job = Some((root, key, handle));
    }
    /// One shared source snapshot feeds routes in completion, navigation,
    /// unknown-reference inspections and Endpoints. No automatic console execution.
    /// Project files were changed outside the editor buffers (a quick fix):
    /// reload the model in the background and inspect again.
    pub(super) fn symfony_sources_changed(&mut self) {
        if let Some((_, _, loaded)) = &mut self.symfony.model {
            if let Some(stale) = std::time::Instant::now().checked_sub(STALE) {
                *loaded = stale;
            }
        }
        self.symfony.inspected = None;
    }

    pub(super) fn symfony_project(&mut self) -> Option<SymfonyProject> {
        let (root, settings) = self.symfony_settings()?;
        if !symfony::enabled(&root, &settings) || self.project_safe_mode() {
            return None;
        }
        let (key, _) = self.symfony_source_snapshot(&root, &settings);
        let fresh = self.symfony.model.as_ref().is_some_and(|(owner, _, at)| {
            owner == &root && self.symfony.source_key == key && at.elapsed() < STALE
        });
        if !fresh
            && self
                .symfony
                .job
                .as_ref()
                .is_none_or(|(owner, pending, _)| owner != &root || *pending != key)
        {
            self.start_symfony_refresh(root.clone(), settings, false);
        }
        self.symfony
            .model
            .as_ref()
            .filter(|(owner, _, _)| owner == &root && self.symfony.source_key == key)
            .map(|(_, project, _)| project.clone())
    }

    /// Cheap unconditional frame hook, including when Symfony panels are hidden.
    pub(super) fn cancel_stale_symfony_refresh(&mut self) {
        let stale_job = self.symfony.job.as_ref().is_some_and(|(owner, key, _)| {
            self.project_safe_mode()
                || self
                    .project
                    .as_ref()
                    .is_none_or(|project| &project.root != owner)
                || self
                    .symfony
                    .settings
                    .as_ref()
                    .is_some_and(|(root, settings)| {
                        root != owner || self.symfony_source_snapshot(root, settings).0 != *key
                    })
        });
        if stale_job {
            if let Some((_, _, handle)) = self.symfony.job.take() {
                handle.cancel();
            }
        }
    }
    /// Per frame: a finished load, and the unknown-reference inspection of the active editor.
    pub(super) fn poll_symfony(&mut self) {
        self.cancel_stale_symfony_refresh();
        if let Some((root, source_key, handle)) = &mut self.symfony.job {
            if let Some(result) = handle.try_result() {
                let root = root.clone();
                let source_key = *source_key;
                self.symfony.job = None;
                let current = self.symfony_settings().map(|(owner, settings)| {
                    (
                        owner.clone(),
                        self.symfony_source_snapshot(&owner, &settings).0,
                    )
                });
                if current != Some((root.clone(), source_key)) {
                    return;
                }
                match result {
                    Ok(project) => {
                        if let Some(error) = project.errors.first() {
                            log::warn!("Symfony: {error}");
                        }
                        self.symfony.source_key = source_key;
                        self.symfony.model = Some((root, project, std::time::Instant::now()));
                        self.symfony.inspected = None;
                    }
                    Err(TaskError::Failed(error)) => self.set_status(format!("Symfony: {error}")),
                    Err(TaskError::Cancelled) => {}
                }
            }
        }
        let Some(index) = self.active.filter(|&i| i < self.tabs.len()) else {
            return;
        };
        let Some(path) = self.tabs[index]
            .state
            .path
            .clone()
            .filter(|p| is_symfony_document(p))
        else {
            return;
        };
        let key = (
            self.tabs[index].state.doc.identity(),
            self.tabs[index].state.doc.version(),
        );
        let Some(project) = self.symfony_project() else {
            return;
        };
        if self.symfony.inspected == Some(key) {
            return;
        }
        self.symfony.inspected = Some(key);
        let templates = self
            .symfony_settings()
            .map(|(root, s)| s.templates_dir(&root))
            .unwrap_or_default();
        let state = &mut self.tabs[index].state;
        let text = state.doc.text();
        let mut diagnostics: Vec<rustphp_core::Diagnostic> =
            context::unknown_references(&path, &text, &project, &templates)
                .into_iter()
                .map(|(range, message)| {
                    rustphp_core::Diagnostic::new(
                        TextRange::new((range.start as u32).into(), (range.end as u32).into()),
                        rustphp_core::Severity::Warning,
                        "symfony:unknown",
                        message,
                    )
                })
                .collect();
        // Other external annotators keep their findings.
        if let Some((version, previous)) = &state.external_diagnostics {
            if *version == key.1 {
                diagnostics.extend(
                    previous
                        .iter()
                        .filter(|d| !d.code.starts_with("symfony:"))
                        .cloned(),
                );
            }
        }
        state.external_diagnostics = Some((key.1, diagnostics));
    }

    /// Completion of route names, service ids, parameters and templates.
    pub(super) fn open_symfony_completion(&mut self, explicit: bool) -> bool {
        if self.open_symfony_form_options_completion(explicit) {
            return true;
        }
        let Some(index) = self.active else {
            return false;
        };
        let Some(path) = self.tabs[index]
            .state
            .path
            .clone()
            .filter(|p| is_symfony_document(p))
        else {
            return false;
        };
        // Outside Symfony projects no reference completes: skip finding the
        // references (a parse of the file) on every keystroke.
        let enabled = self
            .symfony_settings()
            .is_some_and(|(root, settings)| symfony::enabled(&root, &settings));
        if !enabled || self.project_safe_mode() {
            return false;
        }
        let text = self.tabs[index].state.doc.text();
        let caret = usize::from(self.tabs[index].state.primary().head());
        let Some(reference) = context::reference_at(&path, &text, caret) else {
            return false;
        };
        let Some(project) = self.symfony_project() else {
            return false;
        };
        let prefix = &text[reference.range.start..caret.max(reference.range.start)];
        let items: Vec<CompletionItem> = context::candidates(&project, reference.kind)
            .into_iter()
            .filter(|(label, _)| label.starts_with(prefix) || label.contains(prefix))
            .take(500)
            .map(|(label, detail)| CompletionItem {
                insert: context::insertion(&path, &text, &reference.range, &label),
                label: label.into(),
                detail: match reference.kind {
                    context::RefKind::Class => crate::i18n::tr_static("Service class").into(),
                    context::RefKind::Tag => crate::i18n::tr_static("Service tag").into(),
                    context::RefKind::InjectionTarget => {
                        crate::i18n::tr_static("Autowiring target").into()
                    }
                    _ => detail,
                },
                kind: CompletionKind::Variable,
                caret_offset: None,
                priority: 0,
            })
            .collect();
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
            prefix_start: TextSize::new(reference.range.start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    /// Go to Declaration on a route name, service id or template path.
    pub(super) fn symfony_navigation(&mut self, offset: TextSize) -> bool {
        if self.symfony_form_option_navigation(offset) {
            return true;
        }
        let Some(index) = self.active else {
            return false;
        };
        let Some(path) = self.tabs[index]
            .state
            .path
            .clone()
            .filter(|p| is_symfony_document(p))
        else {
            return false;
        };
        let text = self.tabs[index].state.doc.text();
        let Some(reference) = context::reference_at(&path, &text, usize::from(offset)) else {
            return false;
        };
        let Some(project) = self.symfony_project() else {
            return false;
        };
        let templates = self
            .symfony_settings()
            .map(|(root, s)| s.templates_dir(&root))
            .unwrap_or_default();
        match context::declaration(&project, &templates, &reference) {
            Some(location) => {
                let target = if location.path.is_absolute() {
                    location.path.clone()
                } else {
                    self.project_root().join(&location.path)
                };
                self.goto_file_line(&target, location.line.saturating_sub(1));
            }
            None => self.set_status(format!(
                "Symfony: '{}' has no declaration in the project",
                reference.name
            )),
        }
        true
    }

    /// The Endpoints tool window for a Symfony application. False otherwise.
    pub(super) fn symfony_endpoints(&mut self) -> bool {
        let Some(project) = self.symfony_project() else {
            return self.symfony.job.is_some();
        };
        let root = self.project_root();
        self.endpoints_panel.endpoints = project
            .routes
            .iter()
            .filter(|route| !route.name.starts_with('_'))
            .map(|route| Endpoint {
                target: None,
                framework: "Symfony",
                methods: route.methods.split('|').map(str::to_string).collect(),
                path: route.path.clone(),
                handler: if route.controller.is_empty() {
                    route.name.clone()
                } else {
                    format!("{} ({})", route.controller, route.name)
                },
                file: route
                    .location
                    .as_ref()
                    .map(|l| {
                        if l.path.is_absolute() {
                            l.path.clone()
                        } else {
                            root.join(&l.path)
                        }
                    })
                    .unwrap_or_default(),
                line: route
                    .location
                    .as_ref()
                    .map(|l| l.line.saturating_sub(1))
                    .unwrap_or(0),
                params: route
                    .path
                    .split('{')
                    .skip(1)
                    .filter_map(|part| part.split_once('}'))
                    .map(|(name, _)| EndpointParam {
                        name: name.trim_start_matches('?').to_string(),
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

    pub(super) fn open_symfony_console(&mut self) {
        if self.symfony_project().is_none() && self.symfony.job.is_none() {
            self.set_status(
                "This project is not a Symfony application (Settings › PHP › Frameworks)",
            );
            return;
        }
        self.symfony.console = Some((String::new(), String::new()));
    }

    /// Runs `php bin/console <command> <arguments>` in the Run tool window.
    pub(super) fn run_symfony_command(&mut self, command: &str, arguments: &str) {
        let Some((root, settings)) = self.symfony_settings() else {
            return;
        };
        let mut cfg = rustphp_run::php::script_config(&settings.console_path(&root));
        cfg.name = format!("bin/console {command}");
        cfg.working_dir = Some(root.clone());
        if let Some(spec) = cfg.type_options.as_mut() {
            spec.arguments = std::iter::once(command.to_string())
                .chain(RunConfig::split_args(arguments))
                .collect();
        }
        if let Some(Ok(lowered)) = cfg.type_options.as_ref().map(|spec| spec.materialize(&cfg)) {
            cfg.kind = lowered.kind;
        }
        self.launch_context(cfg, crate::run_context::RunMode::Run);
    }

    /// Per frame: the "Run Symfony Command…" popup.
    pub(super) fn symfony_console_ui(&mut self, ctx: &egui::Context) {
        let Some((filter, arguments)) = &mut self.symfony.console else {
            return;
        };
        let commands = self
            .symfony
            .model
            .as_ref()
            .map(|(_, project, _)| project.commands.clone())
            .unwrap_or_default();
        let mut open = true;
        let mut run: Option<String> = None;
        egui::Window::new(crate::i18n::tr_static("Run Symfony Command"))
            .collapsible(false)
            .default_width(560.0)
            .open(&mut open)
            .show_modal(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("bin/console");
                    let response = ui.add(
                        egui::TextEdit::singleline(filter)
                            .hint_text(crate::i18n::tr_static("command, e.g. cache:clear"))
                            .desired_width(240.0),
                    );
                    response.request_focus();
                    ui.add(
                        egui::TextEdit::singleline(arguments)
                            .hint_text(crate::i18n::tr_static("arguments"))
                            .desired_width(200.0),
                    );
                });
                if commands.is_empty() {
                    ui.label(crate::i18n::tr_static("Loading the commands…"));
                }
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        let query = filter.trim().to_string();
                        for command in commands
                            .iter()
                            .filter(|c| query.is_empty() || c.name.contains(&query))
                            .take(200)
                        {
                            let response = ui.selectable_label(
                                false,
                                format!("{}    {}", command.name, command.description),
                            );
                            if response.clicked() {
                                *filter = command.name.clone();
                            }
                            if response.double_clicked() {
                                run = Some(command.name.clone());
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr_static("Run")).clicked()
                        && !filter.trim().is_empty()
                    {
                        run = Some(filter.trim().to_string());
                    }
                    if let Some(location) = commands
                        .iter()
                        .find(|c| c.name == filter.trim())
                        .and_then(|c| c.location.clone())
                    {
                        if ui
                            .button(crate::i18n::tr_static("Go to command class"))
                            .clicked()
                        {
                            run = Some(format!(
                                "\u{0}{}\u{0}{}",
                                location.path.display(),
                                location.line
                            ));
                        }
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !filter.trim().is_empty() {
                    run = Some(filter.trim().to_string());
                }
            });
        if !open {
            self.symfony.console = None;
            return;
        }
        let Some(action) = run else { return };
        let arguments = arguments.clone();
        self.symfony.console = None;
        if let Some(rest) = action.strip_prefix('\u{0}') {
            let (path, line) = rest.split_once('\u{0}').unwrap_or((rest, "1"));
            let path = PathBuf::from(path);
            let target = if path.is_absolute() {
                path
            } else {
                self.project_root().join(path)
            };
            self.goto_file_line(
                &target,
                line.parse::<usize>().unwrap_or(1).saturating_sub(1),
            );
        } else {
            self.run_symfony_command(&action, &arguments);
        }
    }

    /// Settings › PHP › Frameworks: Symfony.
    pub(super) fn page_php_symfony(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        let Some((root, mut settings)) = self.symfony_settings() else {
            ui.label(
                egui::RichText::new(crate::i18n::tr_static(
                    "Open a project to configure Symfony support.",
                ))
                .color(dim),
            );
            return;
        };
        let before = settings.clone();
        ui.strong("Symfony");
        let detected = symfony::detect(&root);
        let mut enabled = settings.enabled.unwrap_or(detected);
        if ui
            .checkbox(
                &mut enabled,
                crate::i18n::tr_static(if detected {
                    "Enable Symfony support (detected)"
                } else {
                    "Enable Symfony support"
                }),
            )
            .changed()
        {
            settings.enabled = Some(enabled);
        }
        egui::Grid::new("symfony_settings")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(crate::i18n::tr_static("Symfony environment"));
                ui.add(
                    egui::TextEdit::singleline(&mut settings.route_environment).hint_text("dev"),
                );
                ui.end_row();
                ui.label(crate::i18n::tr_static("Routing entrypoints"));
                let mut entrypoints = settings.route_entrypoints.join("\n");
                if ui.text_edit_multiline(&mut entrypoints).changed() {
                    settings.route_entrypoints = entrypoints
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                ui.end_row();
                ui.label(crate::i18n::tr_static("Bundle import roots"));
                let mut roots = settings
                    .route_import_roots
                    .iter()
                    .map(|(name, path)| format!("{name}={path}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                if ui.text_edit_multiline(&mut roots).changed() {
                    settings.route_import_roots = roots
                        .lines()
                        .filter_map(|line| {
                            let (name, path) = line.split_once('=')?;
                            Some((
                                name.trim().trim_start_matches('@').to_string(),
                                path.trim().to_string(),
                            ))
                        })
                        .collect();
                }
                ui.end_row();
                ui.label(crate::i18n::tr_static("Service entrypoints"));
                let mut entrypoints = settings.service_entrypoints.join("\n");
                if ui.text_edit_multiline(&mut entrypoints).changed() {
                    settings.service_entrypoints = entrypoints
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                ui.end_row();
                ui.label(crate::i18n::tr_static("Service import roots"));
                let mut roots = settings
                    .service_import_roots
                    .iter()
                    .map(|(name, path)| format!("{name}={path}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                if ui.text_edit_multiline(&mut roots).changed() {
                    settings.service_import_roots = roots
                        .lines()
                        .filter_map(|line| {
                            let (name, path) = line.split_once('=')?;
                            Some((
                                name.trim().trim_start_matches('@').to_string(),
                                path.trim().to_string(),
                            ))
                        })
                        .collect();
                }
                ui.end_row();
                ui.label(crate::i18n::tr_static("Console"));
                ui.add(
                    egui::TextEdit::singleline(&mut settings.console)
                        .hint_text("bin/console")
                        .desired_width(320.0),
                );
                ui.end_row();
                ui.label(crate::i18n::tr_static("Container XML"));
                ui.add(
                    egui::TextEdit::singleline(&mut settings.container_xml)
                        .hint_text("var/cache/dev/*Container.xml")
                        .desired_width(320.0),
                );
                ui.end_row();
                ui.label(crate::i18n::tr_static("Templates"));
                ui.add(
                    egui::TextEdit::singleline(&mut settings.templates)
                        .hint_text("templates")
                        .desired_width(320.0),
                );
                ui.end_row();
                ui.label("");
                ui.checkbox(
                    &mut settings.use_console,
                    crate::i18n::tr_static("Read routes and commands with bin/console"),
                );
                ui.end_row();
            });
        if settings != before {
            if let Err(error) = settings.save(&root) {
                self.set_status(format!("Cannot save the Symfony settings: {error}"));
            }
            self.symfony.settings = Some((root.clone(), settings));
            self.symfony.model = None;
        }
        ui.add_space(6.0);
        match self.symfony_project() {
            Some(project) => {
                ui.label(crate::i18n::tr_fmt(
                    "{routes} routes · {services} services · {parameters} parameters · {commands} commands · {templates} templates",
                    &[("routes", &project.routes.len()), ("services", &project.services.len()), ("parameters", &project.parameters.len()), ("commands", &project.commands.len()), ("templates", &project.templates.len())],
                ));
                for error in &project.errors {
                    ui.label(egui::RichText::new(error).color(self.theme.warning).small());
                }
            }
            None if self.symfony.job.is_some() => {
                ui.label(crate::i18n::tr_static("Loading the application…"));
            }
            None => {}
        }
        if ui
            .button(crate::i18n::tr_static("Refresh Symfony runtime metadata"))
            .clicked()
        {
            if let Some((root, settings)) = self.symfony_settings() {
                self.start_symfony_refresh(root, settings, true);
            }
        }
        if ui
            .button(crate::i18n::tr_static("Reload the application model"))
            .clicked()
        {
            self.symfony.model = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Option<PathBuf> {
        let dir = std::env::var_os("RUSTPHP_SYMFONY_PROJECT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/root/.local/share/rustphp-tools/symfony-app"));
        dir.join("bin/console").is_file().then_some(dir)
    }

    fn loaded(app: &mut IdeApp) {
        app.symfony_project();
        let start = std::time::Instant::now();
        while app.symfony.job.is_some() && start.elapsed().as_secs() < 120 {
            app.poll_symfony();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }

    #[test]
    fn routes_complete_navigate_and_feed_the_endpoints_window() {
        let Some(root) = fixture() else { return };
        let controller = root.join("src/Controller/PostController.php");
        if !controller.is_file() {
            return;
        }
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        loaded(&mut app);
        assert!(app
            .symfony_project()
            .is_some_and(|p| p.route("post_index").is_some()));
        app.open_file(&controller);
        let index = app.active.unwrap();
        // Opening a PHP overlay changes the source snapshot even before edits.
        // Await that exact capture rather than completing against the previous
        // disk-only project model.
        loaded(&mut app);
        let text = app.tabs[index].state.doc.text();
        // `#[Route('/', name: 'index', …)]` under the `post_` class prefix.
        let declaration = text[..text.find("name: 'index'").unwrap()]
            .matches('\n')
            .count();
        // Completion inside redirectToRoute('…').
        let at = text.find("'post_show'").unwrap() + 1 + "post_".len();
        app.tabs[index]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(at as u32))]);
        assert!(app.open_symfony_completion(true));
        let labels: Vec<String> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect();
        assert!(
            labels.contains(&"post_show".to_string()) && labels.contains(&"post_index".to_string()),
            "{labels:?}"
        );
        // Go to Declaration on the route name lands on the show route.
        assert!(app.symfony_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        let show = text[..text.find("name: 'show'").unwrap()]
            .matches('\n')
            .count();
        let line = active.doc.line_of(active.primary().head());
        assert!(line == show || line == show + 1, "{line} vs {show}");
        assert!(declaration < show);
        // No unknown-route diagnostics on the controller.
        app.poll_symfony();
        assert!(app.tabs[index]
            .state
            .external_diagnostics
            .as_ref()
            .is_none_or(|(_, d)| d.is_empty()));
        // Endpoints.
        assert!(app.symfony_endpoints());
        let endpoint = app
            .endpoints_panel
            .endpoints
            .iter()
            .find(|e| e.path == "/post/{id}")
            .expect("endpoint");
        assert_eq!(endpoint.framework, "Symfony");
        assert!(endpoint.file.starts_with(&root));
        assert!(endpoint.file.is_file());
        assert_eq!(endpoint.params[0].name, "id");
        assert!(
            endpoint.line == show || endpoint.line == show + 1,
            "{} vs {show}",
            endpoint.line
        );
    }
}

#[cfg(test)]
mod routing_snapshot_tests {
    use super::*;
    #[test]
    fn xml_overlay_snapshot_feeds_completion_navigation_endpoints_and_invalidates_model() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        let config = root.path().join("config/routes.xml");
        let xml="<routes>\n<route id=\"xml_route\" path=\"/xml/{id}\" methods=\"GET|HEAD\"/>\n</routes>";
        std::fs::write(&config, xml).unwrap();
        let caller = root.path().join("src/caller.php");
        let code = "<?php $this->generateUrl('xml_route');";
        std::fs::write(&caller, code).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root.path());
        app.open_file(&config);
        let config_tab = app.active.unwrap();
        app.open_file(&caller);
        let caller_tab = app.active.unwrap();
        let settings = SymfonySettings {
            enabled: Some(true),
            use_console: false,
            ..Default::default()
        };
        app.symfony.settings = Some((root.path().into(), settings.clone()));
        let (key, overlays) = app.symfony_source_snapshot(root.path(), &settings);
        let project = symfony::load_with_overlays(
            root.path(),
            &settings,
            Path::new("/php-must-not-run"),
            &overlays,
        );
        app.symfony.source_key = key;
        app.symfony.model = Some((root.path().into(), project, std::time::Instant::now()));
        let caret = code.find("xml_route").unwrap() + 3;
        app.tabs[caller_tab]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(caret as u32))]);
        assert!(app.open_symfony_completion(true));
        assert!(app
            .completion
            .items
            .iter()
            .any(|item| item.label == "xml_route"));
        assert!(app.symfony_endpoints());
        let endpoint = app
            .endpoints_panel
            .endpoints
            .iter()
            .find(|e| e.path == "/xml/{id}")
            .unwrap();
        assert_eq!(endpoint.methods, ["GET", "HEAD"]);
        assert_eq!(endpoint.file, config);
        assert_eq!(endpoint.params[0].name, "id");
        assert!(app.symfony_navigation(TextSize::new(caret as u32)));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_ref(),
            Some(&config)
        );
        let changed = xml.replace("/xml/", "/unsaved/");
        app.tabs[config_tab].state.apply_text_edits(
            vec![(
                TextRange::new(TextSize::new(0), TextSize::new(xml.len() as u32)),
                changed,
            )],
            "fixture overlay",
        );
        let (changed_key, overlays) = app.symfony_source_snapshot(root.path(), &settings);
        assert_ne!(key, changed_key);
        let changed = symfony::load_with_overlays(
            root.path(),
            &settings,
            Path::new("/php-must-not-run"),
            &overlays,
        );
        assert_eq!(changed.route("xml_route").unwrap().path, "/unsaved/{id}");
        assert!(app
            .symfony
            .model
            .as_ref()
            .is_some_and(|(_, _, _)| app.symfony.source_key != changed_key));
    }
}

#[cfg(test)]
mod container_semantic_snapshot_tests {
    use super::*;
    use rustphp_semantic::php::{Callee, PhpType};

    fn capture(app: &mut IdeApp, root: &Path, settings: &SymfonySettings) {
        if let Some((_, _, job)) = app.symfony.job.take() {
            job.cancel();
        }
        let (key, overlays) = app.symfony_source_snapshot(root, settings);
        let project =
            symfony::load_with_overlays(root, settings, Path::new("/php-must-not-run"), &overlays);
        app.symfony.source_key = key;
        app.symfony.model = Some((root.into(), project, std::time::Instant::now()));
    }

    fn lookup(db: &rustphp_semantic::php::PhpDb) -> Option<PhpType> {
        db.extension_call_type(
            &Callee::Method {
                receiver: &PhpType::named("Psr\\Container\\ContainerInterface"),
                name: "get",
            },
            Some("mailer"),
            &[],
        )
    }

    #[test]
    fn container_overlay_and_disable_replace_the_cached_native_extension() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        let classes = root.path().join("src/Mail.php");
        std::fs::write(
            &classes,
            "<?php namespace App; class MailA {} class MailB {}",
        )
        .unwrap();
        let config = root.path().join("config/services.yaml");
        let text = "services:\n  mailer:\n    class: App\\MailA\n";
        std::fs::write(&config, text).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root.path());
        app.open_file(&config);
        let config_tab = app.active.unwrap();
        // The active PHP overlay supplies declarations even before indexing.
        app.open_file(&classes);
        let settings = SymfonySettings {
            enabled: Some(true),
            use_console: false,
            ..Default::default()
        };
        app.symfony.settings = Some((root.path().into(), settings.clone()));
        capture(&mut app, root.path(), &settings);
        let first = app.php_db();
        assert_eq!(lookup(&first), Some(PhpType::named("App\\MailA")));
        assert!(std::sync::Arc::ptr_eq(&first, &app.php_db()));

        app.tabs[config_tab].state.apply_text_edits(
            vec![(
                TextRange::new(TextSize::new(0), TextSize::new(text.len() as u32)),
                text.replace("MailA", "MailB"),
            )],
            "container overlay",
        );
        let pending = app.php_db();
        assert!(!std::sync::Arc::ptr_eq(&first, &pending));
        assert_eq!(lookup(&pending), None);
        capture(&mut app, root.path(), &settings);
        let changed = app.php_db();
        assert_eq!(lookup(&changed), Some(PhpType::named("App\\MailB")));
        let mut disabled = settings;
        disabled.enabled = Some(false);
        app.symfony.settings = Some((root.path().into(), disabled));
        let without = app.php_db();
        assert!(!std::sync::Arc::ptr_eq(&changed, &without));
        assert_eq!(lookup(&without), None);
    }
}
