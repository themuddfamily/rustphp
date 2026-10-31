//! Captured HTTP configuration, editor and endpoint consumers.
use super::*;
use rustphp_http::HttpRequest;
impl IdeApp {
    pub(super) fn handle_http_events(&mut self, events: Vec<HttpEvent>, ctx: &egui::Context) {
        for event in events {
            match event {
                HttpEvent::Status(message) => self.set_status(message),
                HttpEvent::CreateRequest(text) => self.create_http_request_buffer(&text),
                HttpEvent::OpenBrowser(url) => self.open_url(&url),
                HttpEvent::NetworkSettings => self.handle_action(Action::Settings, ctx),
                HttpEvent::RunWithPhpDebugger(request, profile) => {
                    self.run_http_with_xdebug(*request, profile);
                }
                HttpEvent::OpenXdebugSnapshot(path) => self.open_xdebug_snapshot(&path),
                HttpEvent::Navigate(path, line) => {
                    self.mark_nav_jump();
                    self.open_file(&path);
                    if let Some(tab) = self
                        .opened_editor_index(&path)
                        .and_then(|index| self.tabs.get_mut(index))
                    {
                        tab.view.cancel_session_restore();
                        tab.state.go_to_line(line, None);
                    }
                }
            }
        }
    }
    pub(super) fn poll_http_workspace(&mut self, ctx: &egui::Context) {
        let root = self
            .project
            .as_ref()
            .map(|project| project.root.clone())
            .unwrap_or_default();
        if self.http_panel.poll(&root) {
            ctx.request_repaint();
        }
        self.finish_http_xdebug_runs();
        if self.http_panel.is_running() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    pub(super) fn run_http_configuration(
        &mut self,
        configuration: &RunConfig,
        path: &Path,
        text: &str,
        line: usize,
        root: &Path,
    ) -> Result<u64, String> {
        let project_safe_mode = self.project_safe_mode();
        if project_safe_mode {
            return Err("Trust the project before running HTTP configurations".into());
        }
        self.http_panel.trusted = true;
        let (variables, errors) = configuration.load_env(root);
        if let Some(error) = errors.first() {
            return Err(error.clone());
        }
        let environment = rustphp_http::runtime::ProcessEnvironment {
            inherit: configuration.workflow.inherit_environment,
            variables: variables.into_iter().collect(),
            working_dir: configuration.working_dir.as_ref().map(|path| {
                if path.is_absolute() {
                    path.clone()
                } else {
                    root.join(path)
                }
            }),
        };
        self.http_panel.set_file(path, text);
        if let Some(name) = configuration
            .type_options
            .as_ref()
            .map(|spec| spec.environment.as_str())
            .filter(|name| !name.is_empty())
        {
            if !self
                .http_panel
                .env_names
                .iter()
                .any(|available| available == name)
            {
                return Err(format!(
                    "HTTP environment '{name}' was not found for {}",
                    path.display()
                ));
            }
            self.http_panel.env_name = name.into();
        }
        let id = self.http_panel.run_configuration_with_environment(
            path,
            text,
            line,
            root,
            &configuration.name,
            configuration.workflow.allow_parallel,
            environment,
        )?;
        self.bottom = Some(BottomTool::HttpClient);
        Ok(id)
    }
    pub(super) fn create_http_request_buffer(&mut self, text: &str) {
        if text.len() > 2 * 1024 * 1024 {
            self.set_status("Generated HTTP file exceeds 2 MiB");
            return;
        }
        let directory = crate::scratches::scratch_dir();
        match crate::scratches::create(&directory, "http") {
            Ok(path) => match std::fs::write(&path, text) {
                Ok(()) => {
                    self.open_file(&path);
                    self.http_panel.set_file(&path, text);
                    self.bottom = Some(BottomTool::HttpClient);
                }
                Err(error) => self.set_status(format!("Cannot create HTTP request: {error}")),
            },
            Err(error) => self.set_status(error.to_string()),
        }
    }
    pub(super) fn http_editor_events(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(index) = self.active.filter(|index| {
            self.tabs
                .get(*index)
                .is_some_and(|tab| tab.state.language == Language::Http && tab.view.focused)
        }) else {
            return false;
        };
        if !self.editor_controls_available() {
            return false;
        }
        ui.input_mut(|input| {
            for event in &mut input.events {
                if let egui::Event::Paste(text) = event {
                    if text.trim_start().starts_with("curl ") {
                        if let Ok(request) = rustphp_http::workspace::from_curl(text.trim()) {
                            *text = rustphp_http::workspace::to_http(&request);
                        }
                    }
                }
            }
        });
        if !ui.input(|input| input.key_pressed(egui::Key::Tab) && input.modifiers.is_none()) {
            return false;
        }
        let tab = &self.tabs[index];
        let offset = tab.state.primary().head();
        if tab.state.primary().has_selection() {
            return false;
        }
        let source = tab.state.doc.text();
        let position = usize::from(offset);
        let start = source[..position]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let abbreviation = source[start..position].trim();
        if !["gtr", "ptr", "mptr"].contains(&abbreviation) {
            return false;
        }
        let Ok(expansion) =
            rustphp_http::workspace::template(abbreviation, "http://localhost:8000/")
        else {
            return false;
        };
        if !self.refresh_file_permissions(index) {
            return false;
        }
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
            self.tabs[index].state.apply_text_edits(
                vec![(
                    TextRange::new(TextSize::new(start as u32), offset),
                    expansion,
                )],
                "Expand HTTP request template",
            );
            return true;
        }
        false
    }
    pub(super) fn stop_http_request(&mut self, id: u64) -> bool {
        self.http_panel.stop(id)
    }
    pub(super) fn show_http_request(&mut self, id: u64) -> bool {
        if self.http_panel.show_execution(id) {
            self.bottom = Some(BottomTool::HttpClient);
            true
        } else {
            false
        }
    }
}

/// An HTTP Client request sent with an Xdebug trigger cookie ("Run with PHP
/// debugger" / "Run with the Xdebug profiler"), tracked until its response.
pub(super) struct HttpXdebugRun {
    /// The HTTP panel execution.
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) profile: bool,
    /// Debug connections accepted before the request was sent.
    pub(super) accepted_before: u64,
    /// Snapshots are searched from this wall-clock moment on.
    pub(super) started: std::time::SystemTime,
}

impl IdeApp {
    /// The IDE key the Xdebug trigger cookies carry: the key registered with
    /// the DBGp proxy when one is configured, else the product default.
    pub(super) fn http_xdebug_idekey(&self) -> String {
        let proxy = self.settings_ui.php.project.debug.proxy_idekey.trim();
        if proxy.is_empty() {
            rustphp_project::php_run::DEFAULT_IDE_KEY.into()
        } else {
            proxy.into()
        }
    }

    /// "Run with PHP debugger" (`profile == false`): starts listening when the
    /// listener is off (as the toolbar toggle does; it stays on afterwards) and
    /// sends the request with the `XDEBUG_SESSION` cookie, so the engine's
    /// DBGp connection is routed like any incoming connection. "Run with the
    /// Xdebug profiler" sends `XDEBUG_PROFILE` and offers the produced
    /// snapshot. Returns the execution id.
    pub(super) fn run_http_with_xdebug(
        &mut self,
        request: HttpRequest,
        profile: bool,
    ) -> Option<u64> {
        if self.project_safe_mode() {
            self.notify_safe_mode("HTTP requests and PHP debugging");
            return None;
        }
        self.http_panel.trusted = true;
        let root = self.project_root();
        self.settings_ui.php.ensure_loaded(Some(&root));
        let listening_port = if profile {
            None
        } else {
            let port = self.ensure_php_listening()?;
            Some(port)
        };
        let idekey = self.http_xdebug_idekey();
        let trigger = self
            .settings_ui
            .php
            .project
            .debug
            .trigger_value
            .trim()
            .to_string();
        let request = crate::http_panel::with_xdebug_cookie(
            request,
            &idekey,
            profile,
            (!trigger.is_empty()).then_some(trigger.as_str()),
        );
        let name = request
            .name
            .clone()
            .unwrap_or_else(|| format!("{} {}", request.method, request.url));
        let text = self.http_panel.file_text.clone();
        let id = match self.http_panel.run_request(request, &text, &root) {
            Ok(id) => id,
            Err(error) => {
                self.set_status(error);
                return None;
            }
        };
        self.php_debug.http_runs.push(HttpXdebugRun {
            id,
            name: name.clone(),
            profile,
            accepted_before: self.php_debug.accepted,
            started: std::time::SystemTime::now(),
        });
        self.bottom = Some(BottomTool::HttpClient);
        self.set_status(match listening_port {
            Some(port) => format!(
                "{name}: sent with XDEBUG_SESSION={idekey}; listening for the debug connection on port {port}"
            ),
            None => format!("{name}: sent with XDEBUG_PROFILE={idekey}"),
        });
        Some(id)
    }

    /// Finished Xdebug-triggered requests: a debug run whose response arrived
    /// without any connection gets the Xdebug hint; a profiled run offers the
    /// newest snapshot written since it started.
    pub(super) fn finish_http_xdebug_runs(&mut self) {
        let finished: Vec<HttpXdebugRun> = {
            let panel = &self.http_panel;
            let (done, pending): (Vec<_>, Vec<_>) = std::mem::take(&mut self.php_debug.http_runs)
                .into_iter()
                .partition(|run| panel.is_finished(run.id) || panel.execution(run.id).is_none());
            self.php_debug.http_runs = pending;
            done
        };
        for run in finished {
            let Some((_, response)) = self.http_panel.execution(run.id) else {
                continue;
            };
            let failed = response.is_none_or(|response| response.error.is_some());
            if run.profile {
                match self.http_xdebug_snapshot_since(run.started) {
                    Some(path) => {
                        self.set_status(format!(
                            "{}: Xdebug snapshot {} — open it in the Profiler from the HTTP Client",
                            run.name,
                            path.display()
                        ));
                        self.http_panel.xdebug_snapshot = Some((run.id, path));
                    }
                    None if failed => {}
                    None => self.set_status(format!(
                        "{}: no cachegrind.out.* snapshot appeared in {} or /tmp — the server needs xdebug.mode=profile and xdebug.start_with_request=trigger; use Tools › Analyze Xdebug Profiler Snapshot for another xdebug.output_dir",
                        run.name,
                        super::php_profiler_ui::snapshot_dir(&self.project_root()).display()
                    )),
                }
            } else if self.php_debug.accepted == run.accepted_before && !failed {
                self.set_status(format!(
                    "{}: the response arrived without a debug connection — the server needs Xdebug with xdebug.mode=debug, xdebug.start_with_request=trigger and xdebug.client_host/client_port pointing at this IDE",
                    run.name
                ));
            }
        }
    }

    /// The newest `cachegrind.out.*` written since `since` into a directory
    /// the IDE knows: the project profile directory ("Run with Profile"),
    /// the project root, the system temporary directory (Xdebug's default
    /// `xdebug.output_dir`) and `/tmp`.
    fn http_xdebug_snapshot_since(&self, since: std::time::SystemTime) -> Option<PathBuf> {
        let root = self.project_root();
        // File timestamps are whole seconds on some file systems.
        let since = since
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or(since);
        let mut directories = vec![
            super::php_profiler_ui::snapshot_dir(&root),
            root,
            std::env::temp_dir(),
            PathBuf::from("/tmp"),
        ];
        directories.dedup();
        directories
            .iter()
            .find_map(|dir| rustphp_run::php::xdebug_profile::newest_snapshot(dir, since))
    }
}

#[cfg(test)]
#[path = "http_php_debug_tests.rs"]
mod php_debug_tests;
