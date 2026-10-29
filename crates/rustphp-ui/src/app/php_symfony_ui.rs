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
    job: Option<(PathBuf, TaskHandle<SymfonyProject>)>,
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
        || path.extension().is_some_and(|e| e == "yaml" || e == "yml")
}

impl IdeApp {
    fn symfony_settings(&mut self) -> Option<(PathBuf, SymfonySettings)> {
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

    /// The Symfony model of the open project (`None` when it is not a
    /// Symfony application, or the first load is still running).
    pub(super) fn symfony_project(&mut self) -> Option<SymfonyProject> {
        let (root, settings) = self.symfony_settings()?;
        if !symfony::enabled(&root, &settings) || self.project_safe_mode() {
            return None;
        }
        let fresh = self
            .symfony
            .model
            .as_ref()
            .is_some_and(|(owner, _, at)| owner == &root && at.elapsed() < STALE);
        if !fresh && self.symfony.job.is_none() {
            let php = PathBuf::from("php");
            let owner = root.clone();
            let handle = TaskManager::global()
                .task("Loading the Symfony application")
                .spawn(move |_| Ok(symfony::load(&owner, &settings, &php)));
            self.symfony.job = Some((root.clone(), handle));
        }
        self.symfony
            .model
            .as_ref()
            .filter(|(owner, _, _)| owner == &root)
            .map(|(_, project, _)| project.clone())
    }

    /// Per frame: a finished load, and the unknown-reference inspection of the active editor.
    pub(super) fn poll_symfony(&mut self) {
        if let Some((root, handle)) = &mut self.symfony.job {
            if let Some(result) = handle.try_result() {
                let root = root.clone();
                self.symfony.job = None;
                match result {
                    Ok(project) => {
                        if let Some(error) = project.errors.first() {
                            log::warn!("Symfony: {error}");
                        }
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
        if self.symfony.inspected == Some(key) {
            return;
        }
        let Some(project) = self.symfony_project() else {
            return;
        };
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
                insert: label.clone(),
                label: label.into(),
                detail,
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
            .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p8sf/app"));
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
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        loaded(&mut app);
        assert!(app
            .symfony_project()
            .is_some_and(|p| p.route("blog_show").is_some()));
        let controller = root.join("src/Controller/BlogController.php");
        app.open_file(&controller);
        let index = app.active.unwrap();
        let text = app.tabs[index].state.doc.text();
        // Completion inside generateUrl('…').
        let at = text.find("'blog_show'").unwrap() + 1 + "blog_".len();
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
            labels.contains(&"blog_show".to_string()) && labels.contains(&"blog_index".to_string()),
            "{labels:?}"
        );
        // Go to Declaration on the route name.
        assert!(app.symfony_navigation(TextSize::new(at as u32)));
        let active = &app.tabs[app.active.unwrap()].state;
        assert_eq!(active.doc.line_of(active.primary().head()), 18);
        // The unknown-route inspection on an edited copy.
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
            .find(|e| e.path == "/blog/{slug}")
            .expect("endpoint");
        assert_eq!(endpoint.methods, ["GET", "HEAD"]);
        assert_eq!(endpoint.framework, "Symfony");
        assert!(endpoint.file.starts_with(&root));
        assert!(endpoint.file.is_file());
        assert_eq!(endpoint.params[0].name, "slug");
        assert_eq!(endpoint.line, 18);
    }
}
