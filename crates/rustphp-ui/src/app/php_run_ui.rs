//! PHP run configurations in the IDE (roadmap §3.1): PHP Web Page and legacy
//! PHP HTTP Request launches, "Open in browser on start" of the built-in
//! server; Debug of PHP processes goes to `php_debug_ui.rs`. PHP Script and the built-in server
//! themselves run through the ordinary process pipeline (Run tool window,
//! Services) after `ConfigurationSpec::materialize` lowers them to `php …`.
use super::*;
use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};
use rustphp_project::php::{PhpProjectSettings, PhpServerDebugger};
use rustphp_run::php::{BuiltinServer, ServerPoll};

fn web_page_spec_for_server(
    spec: &ConfigurationSpec,
    settings: &PhpProjectSettings,
    deployments: &rustphp_deploy::DeploymentConfig,
    root: Option<&Path>,
) -> Result<ConfigurationSpec, String> {
    let name = spec.php.server_name.trim();
    let mut resolved = spec.clone();
    if name.is_empty() {
        return Ok(resolved);
    }
    if let Some(server) = deployments.server(name) {
        let base = server
            .web_url
            .as_deref()
            .map(str::trim)
            .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
            .ok_or_else(|| format!("Deployment server '{name}' has no HTTP web URL"))?;
        resolved.php.server_url = base.into();
        if let Some(root) = root {
            let (path, suffix) = spec
                .target
                .find(['?', '#'])
                .map_or((spec.target.as_str(), ""), |at| spec.target.split_at(at));
            let local = if Path::new(path).starts_with(root) {
                PathBuf::from(path)
            } else {
                let relative = path
                    .strip_prefix("$PROJECT_DIR$/")
                    .unwrap_or_else(|| path.trim_start_matches('/'));
                root.join(relative)
            };
            if local.is_file()
                && local.strip_prefix(root).ok().is_some_and(|relative| {
                    !relative
                        .components()
                        .any(|component| component == std::path::Component::ParentDir)
                })
            {
                let mapped = rustphp_deploy::web_url(server, root, &local).ok_or_else(|| {
                    format!("Deployment server '{name}' does not map the start file")
                })?;
                resolved.target = format!("{mapped}{suffix}");
            }
        }
        return Ok(resolved);
    }
    let server = settings
        .servers
        .iter()
        .find(|server| server.name == name)
        .ok_or_else(|| format!("PHP server '{name}' is not configured"))?;
    resolved.php.server_url = server
        .browser_base_url(spec.php.server_url.trim().starts_with("https://"))
        .ok_or_else(|| format!("PHP server '{name}' has an invalid host"))?;
    Ok(resolved)
}

fn web_debugger(spec: &ConfigurationSpec, settings: &PhpProjectSettings) -> PhpServerDebugger {
    let named = spec.php.server_name.trim();
    if !named.is_empty() {
        return settings
            .servers
            .iter()
            .find(|server| server.name == named)
            .map_or(PhpServerDebugger::Xdebug, |server| server.debugger);
    }
    let url = rustphp_run::php::web_page_url(spec, false).ok();
    let parsed = url.as_deref().and_then(|url| url::Url::parse(url).ok());
    let Some(parsed) = parsed else {
        return PhpServerDebugger::Xdebug;
    };
    let host = parsed.host_str().unwrap_or_default();
    settings
        .servers
        .iter()
        .find(|server| server.matches(None, Some(host), parsed.port_or_known_default()))
        .map_or(PhpServerDebugger::Xdebug, |server| server.debugger)
}

fn zend_web_debug_url(spec: &ConfigurationSpec, port: u16) -> Result<String, String> {
    zend_web_session_url(spec, port, None)
}

/// The Zend `start_debug` URL of a local web page; with `session_id`, the
/// request also carries `debug_session_id` (so the engine's session is routed
/// to this configuration) and `original_url`.
fn zend_web_session_url(
    spec: &ConfigurationSpec,
    port: u16,
    session_id: Option<&str>,
) -> Result<String, String> {
    let plain = rustphp_run::php::web_page_url(spec, false)?;
    let parsed = url::Url::parse(&plain).map_err(|error| error.to_string())?;
    if !matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "::1")) {
        return Err("For remote Zend web servers, enter the server-reachable IDE host in Tools › PHP Browser Debugger Helper before opening the debug URL".into());
    }
    let mut trigger = rustphp_debug::php::zend_web::ZendTrigger::new("127.0.0.1", port)?;
    if let Some(session_id) = session_id {
        // The fragment never reaches the server; `original_url` is the request.
        let original = plain
            .split_once('#')
            .map_or(plain.as_str(), |(base, _)| base);
        trigger = trigger.with_session(session_id).with_original_url(original);
    }
    trigger.url(&plain)
}

fn zend_http_request_text(spec: &ConfigurationSpec, port: u16) -> Result<String, String> {
    let text = rustphp_run::php::http_request_text(spec, false)?;
    let request_line = text.lines().nth(1).ok_or("Missing HTTP request URL")?;
    let original = request_line
        .split_once(' ')
        .map(|(_, url)| url)
        .ok_or("Missing HTTP request URL")?;
    let mut target = spec.clone();
    target.target = original.to_string();
    let triggered = zend_web_debug_url(&target, port)?;
    Ok(text.replacen(original, &triggered, 1))
}

type PhpRunBinding = (
    RunConfig,
    Option<rustphp_run::php::PathMapper>,
    Option<rustphp_project::php::credentials::SshPasswordBridge>,
);

impl IdeApp {
    /// The PHP interpreters of the open project (Settings › PHP › CLI Interpreter).
    pub(super) fn php_registry(&self) -> rustphp_run::php::PhpInterpreterRegistry {
        self.project
            .as_ref()
            .map(|project| rustphp_run::php::PhpInterpreterRegistry::load(&project.root))
            .unwrap_or_default()
    }

    /// Binds a lowered PHP launch to its interpreter; the second value maps
    /// remote paths in its console output back to project files.
    pub(super) fn bind_php_launch(
        &self,
        cfg: RunConfig,
    ) -> Result<(RunConfig, Option<rustphp_run::php::PathMapper>), String> {
        if !cfg
            .type_options
            .as_ref()
            .is_some_and(|spec| spec.kind.is_php())
        {
            return Ok((cfg, None));
        }
        let bound = rustphp_run::php::bind_launch(cfg, &self.php_registry(), &self.project_root())?;
        let mapper = (!bound.mapper.is_empty()).then_some(bound.mapper);
        Ok((bound.config, mapper))
    }

    /// Prepare authentication only for the owned native process launcher.
    pub(super) fn bind_php_run_launch(&self, cfg: RunConfig) -> Result<PhpRunBinding, String> {
        if matches!(cfg.kind, RunConfigKind::ComposerScript { .. })
            && cfg.env.contains_key("RUSTPHP_DEBUG_KEY")
        {
            return self.bind_composer_debug_launch(cfg);
        }
        if !cfg
            .type_options
            .as_ref()
            .is_some_and(|spec| spec.kind.is_php())
        {
            return Ok((cfg, None, None));
        }
        let mut bound = rustphp_run::php::interpreter::bind_launch_owned(
            cfg,
            &self.php_registry(),
            &self.project_root(),
        )?;
        let credentials = bound.prepare_credentials()?;
        let mapper = (!bound.mapper.is_empty()).then_some(bound.mapper);
        Ok((bound.config, mapper, credentials))
    }

    /// "Open in browser" for a PHP file: the default deployment server's web
    /// URL when one is configured, else the project served by the PHP built-in
    /// server (live reload on save).
    pub(super) fn open_php_preview(
        &mut self,
        path: &Path,
        profile: Option<String>,
        embedded: bool,
    ) {
        if self.project_safe_mode() {
            self.set_status("Trust the project before serving PHP previews");
            return;
        }
        let root = self
            .project
            .as_ref()
            .filter(|project| path.starts_with(&project.root))
            .map(|project| project.root.clone())
            .or_else(|| path.parent().map(Path::to_path_buf));
        let Some(root) = root else {
            return;
        };
        if let Some(url) = rustphp_deploy::DeploymentConfig::load_or_default(&root)
            .default_server_entry()
            .and_then(|server| rustphp_deploy::web_url(server, &root, path))
        {
            self.open_web_url(&url, profile, embedded);
            return;
        }
        let reload = self.settings.web_browsers.reload_on_save;
        let runtime = match rustphp_run::php::select_runtime(
            &rustphp_project::configuration_types::ConfigurationSpec::new(
                ConfigurationType::PhpBuiltInServer,
            ),
            &self.php_registry(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                self.php_preview = None;
                self.set_status(format!("Cannot serve the PHP preview: {error}"));
                return;
            }
        };
        let canonical = root.canonicalize().unwrap_or(root.clone());
        let reuse = self.php_preview.as_mut().is_some_and(|server| {
            server.root == canonical && server.uses_runtime(&runtime, reload) && server.running()
        });
        if !reuse {
            self.php_preview = None;
            let state = rustphp_settings::Settings::system_dir()
                .join("php-preview")
                .join(std::process::id().to_string());
            let started = match runtime {
                rustphp_run::php::PhpRuntime::Interpreter(interpreter)
                    if interpreter.target.is_remote() =>
                {
                    rustphp_run::php::PreviewServer::start_remote(
                        &interpreter,
                        &root,
                        &state,
                        reload,
                    )
                }
                runtime => {
                    let (php, options) = rustphp_run::php::local_php(&runtime)
                        .expect("the selected preview interpreter is local");
                    rustphp_run::php::PreviewServer::start(&php, &options, &root, &state, reload)
                }
            };
            match started {
                Ok(server) => self.php_preview = Some(server),
                Err(error) => {
                    self.set_status(format!("Cannot serve the PHP preview: {error}"));
                    return;
                }
            }
        }
        let url = self.php_preview.as_ref().map(|server| server.url(path));
        match url {
            Some(Ok(url)) => self.open_web_url(&url, profile, embedded),
            Some(Err(error)) => self.set_status(error),
            None => {}
        }
    }

    /// A saved file reloads PHP preview pages.
    pub(super) fn php_preview_saved(&mut self, path: &Path) {
        if let Some(server) = &mut self.php_preview {
            server.note_saved(path);
        }
    }

    /// Launches the PHP configuration types that are not a process, and
    /// answers Debug for PHP processes. Returns true when `cfg` was consumed.
    pub(super) fn launch_php_configuration(
        &mut self,
        cfg: &RunConfig,
        mode: crate::run_context::RunMode,
    ) -> bool {
        let Some(spec) = cfg.type_options.as_ref().filter(|spec| spec.kind.is_php()) else {
            return false;
        };
        if spec.kind.is_php_test() {
            return self.launch_php_tests(cfg, mode);
        }
        let debug = mode == crate::run_context::RunMode::Debug;
        match spec.kind {
            ConfigurationType::PhpRemoteDebug => {
                self.start_php_remote_debug(cfg);
                true
            }
            ConfigurationType::PhpWebPage => {
                let root = self.project.as_ref().map(|project| project.root.clone());
                self.settings_ui.php.ensure_loaded(root.as_deref());
                let deployments = root
                    .as_deref()
                    .map(rustphp_deploy::DeploymentConfig::load_or_default)
                    .unwrap_or_default();
                let selected = match web_page_spec_for_server(
                    spec,
                    &self.settings_ui.php.project,
                    &deployments,
                    root.as_deref(),
                ) {
                    Ok(selected) => selected,
                    Err(error) => {
                        self.set_status(error);
                        return true;
                    }
                };
                let spec = &selected;
                // Bind before opening: a fast local server can connect as soon as
                // the browser sends its triggered request.
                let zend = debug
                    && web_debugger(spec, &self.settings_ui.php.project)
                        == PhpServerDebugger::ZendDebugger;
                if debug && self.prepare_php_web_debug().is_none() {
                    return true;
                }
                if zend && self.php_debug.zend.is_none() {
                    self.set_status(
                        "The Zend Debugger listener did not start; check Settings › PHP › Debug",
                    );
                    return true;
                }
                let zend_session = zend.then(rustphp_debug::php::zend_web::new_session_id);
                let url = if zend {
                    zend_web_session_url(
                        spec,
                        self.settings_ui.php.project.debug.zend_port,
                        zend_session.as_deref(),
                    )
                } else {
                    rustphp_run::php::web_page_url(spec, debug)
                };
                match url {
                    Ok(url) => {
                        if let Some(session_id) = &zend_session {
                            let root = self.project_root();
                            let mappings = self
                                .settings_ui
                                .php
                                .project
                                .servers
                                .iter()
                                .find(|server| server.name == spec.php.server_name.trim())
                                .map(|server| server.path_mappings(&root))
                                .unwrap_or_default();
                            self.expect_zend_web_session(session_id, cfg, mappings);
                        }
                        let profile = Some(spec.php.browser.trim())
                            .filter(|browser| !browser.is_empty())
                            .map(str::to_string);
                        self.open_web_url(&url, profile, false);
                        if debug {
                            let port = if zend {
                                self.settings_ui.php.project.debug.zend_port
                            } else {
                                self.php_debug_listening.unwrap_or_default()
                            };
                            self.set_status(format!(
                                "Opened {url} with the {} trigger; listening for PHP debug connections on {port}",
                                if zend { "Zend Debugger" } else { "Xdebug" }
                            ));
                        }
                    }
                    Err(error) => self.set_status(error),
                }
                true
            }
            ConfigurationType::PhpHttpRequest => {
                let root = self.project.as_ref().map(|project| project.root.as_path());
                self.settings_ui.php.ensure_loaded(root);
                let zend = debug
                    && web_debugger(spec, &self.settings_ui.php.project)
                        == PhpServerDebugger::ZendDebugger;
                if debug && self.prepare_php_web_debug().is_none() {
                    return true;
                }
                if zend && self.php_debug.zend.is_none() {
                    self.set_status(
                        "The Zend Debugger listener did not start; check Settings › PHP › Debug",
                    );
                    return true;
                }
                let root = self.project_root();
                let text = if zend {
                    zend_http_request_text(spec, self.settings_ui.php.project.debug.zend_port)
                } else {
                    rustphp_run::php::http_request_text(spec, debug)
                };
                let text = match text {
                    Ok(text) => text,
                    Err(error) => {
                        self.set_status(error);
                        return true;
                    }
                };
                // Run through the inherited HTTP Client (preferred over the legacy type).
                let path = cfg.working_dir_in(&root).join(format!("{}.http", cfg.name));
                if let Err(error) = self.run_http_configuration(cfg, &path, &text, 1, &root) {
                    self.set_status(error);
                }
                true
            }
            ConfigurationType::PhpBuiltInServer if mode == crate::run_context::RunMode::Run => {
                self.launch_configured_remote_php_server(cfg)
            }
            ConfigurationType::PhpScript | ConfigurationType::PhpBuiltInServer if debug => {
                self.launch_php_debug(cfg)
            }
            // Run with Profile: the generic launch path binds the interpreter
            // and `start_php_profile` runs the script under Xdebug.
            ConfigurationType::PhpScript if mode == crate::run_context::RunMode::Profile => false,
            ConfigurationType::PhpScript | ConfigurationType::PhpBuiltInServer
                if mode != crate::run_context::RunMode::Run =>
            {
                self.set_status(format!(
                    "{} is not available for PHP configurations yet",
                    mode.label()
                ));
                true
            }
            _ => false,
        }
    }

    /// A built-in server about to start as session `session`: open its URL
    /// once it listens when "Open in browser on start" is set.
    pub(super) fn watch_php_server(&mut self, session: u64, cfg: &RunConfig) {
        let Some(spec) = cfg.type_options.as_ref().filter(|spec| {
            spec.kind == ConfigurationType::PhpBuiltInServer && spec.php.open_in_browser
        }) else {
            return;
        };
        let mut spec = spec.clone();
        let debug_key = rustphp_run::php::debug_launch_key(&spec).map(str::to_owned);
        if let Some(key) = &debug_key {
            spec.php.ide_key = key.clone();
        }
        if let Some(server) = BuiltinServer::from_spec(session, &spec, debug_key.is_some()) {
            self.php_servers
                .retain(|pending| pending.session != session);
            self.php_servers.push(server);
        }
    }

    /// Per frame: open the browser for built-in servers that started listening.
    pub(super) fn poll_php_servers(&mut self, ctx: &egui::Context) {
        if self.php_servers.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.php_servers);
        for server in pending {
            let alive = self
                .run_panel
                .sessions
                .iter()
                .any(|session| session.id == server.session && session.is_running());
            if !alive {
                continue;
            }
            match server.poll() {
                ServerPoll::Ready => {
                    let profile = Some(server.browser.trim())
                        .filter(|browser| !browser.is_empty())
                        .map(str::to_string);
                    self.open_web_url(&server.browser_url(), profile, false);
                }
                ServerPoll::TimedOut => self.set_status(format!(
                    "The PHP built-in server did not start listening on {}",
                    server.url
                )),
                ServerPoll::Waiting => self.php_servers.push(server),
            }
        }
        if !self.php_servers.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::run_context::RunMode;

    pub(in crate::app) fn app_with_project(root: &Path) -> IdeApp {
        let mut settings = Settings::default();
        settings.trust_project(root);
        let mut app = IdeApp::new(settings, None);
        app.project_trust_identity = rustphp_settings::trust::DirectoryIdentity::capture(root).ok();
        app.project = Some(Project {
            root: root.to_path_buf(),
            tree: ProjectTree::new(root.to_path_buf()),
            #[cfg(feature = "python")]
            analysis: Arc::new(Analysis::for_project(root)),
            run_configs: RunConfigStore::load(root),
            interpreters: Vec::new(),
            interpreter: None,
            interpreter_rx: None,
            git: None,
            git_refreshed: -100.0,
            git_branch: None,
        });
        app
    }

    #[test]
    fn zend_web_session_url_carries_session_id_and_original_url() {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
        spec.php.server_url = "http://localhost:8080/".into();
        spec.target = "shop/?page=2#cart".into();
        assert_eq!(
            zend_web_session_url(&spec, 10137, Some("4711")).unwrap(),
            "http://localhost:8080/shop/?page=2&start_debug=1&debug_host=127.0.0.1&debug_port=10137&debug_stop=1&debug_session_id=4711&debug_start_session=1&send_sess_end=1&original_url=http%3A%2F%2Flocalhost%3A8080%2Fshop%2F%3Fpage%3D2#cart"
        );
        assert_eq!(
            zend_web_session_url(&spec, 10137, None).unwrap(),
            zend_web_debug_url(&spec, 10137).unwrap()
        );
        spec.php.server_url = "http://example.test/".into();
        assert!(zend_web_session_url(&spec, 10137, Some("4711")).is_err());
    }

    #[test]
    fn configured_zend_web_server_uses_zend_trigger_not_xdebug_cookie() {
        let mut settings = PhpProjectSettings::default();
        settings.servers.push(rustphp_project::php::PhpServer {
            name: "local-zend".into(),
            host: "localhost".into(),
            port: 8080,
            debugger: PhpServerDebugger::ZendDebugger,
            ..Default::default()
        });
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
        spec.php.server_url = "http://localhost:8080/".into();
        spec.target = "shop/?page=2#cart".into();
        assert_eq!(
            web_debugger(&spec, &settings),
            PhpServerDebugger::ZendDebugger
        );
        assert_eq!(
            zend_web_debug_url(&spec, 10137).unwrap(),
            "http://localhost:8080/shop/?page=2&start_debug=1&debug_host=127.0.0.1&debug_port=10137&debug_stop=1#cart"
        );
        spec.php.server_name = "other".into();
        assert_eq!(web_debugger(&spec, &settings), PhpServerDebugger::Xdebug);
        spec.php.server_name = "local-zend".into();
        spec.php.server_url = "https://remote.example/".into();
        assert!(zend_web_debug_url(&spec, 10137)
            .unwrap_err()
            .contains("remote"));
    }

    #[test]
    fn named_php_server_drives_web_page_url_and_debugger_without_stale_fallback() {
        let mut settings = PhpProjectSettings::default();
        settings.servers.push(rustphp_project::php::PhpServer {
            name: "shop".into(),
            host: "staging.example.test".into(),
            port: 443,
            debugger: PhpServerDebugger::ZendDebugger,
            ..Default::default()
        });
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
        spec.php.server_name = "shop".into();
        spec.php.server_url = "http://localhost:8000".into();
        spec.php.browser = "private-profile".into();
        spec.target = "/orders/?page=2#cart".into();
        let selected = web_page_spec_for_server(
            &spec,
            &settings,
            &rustphp_deploy::DeploymentConfig::default(),
            None,
        )
        .unwrap();
        assert_eq!(selected.php.browser, "private-profile");
        assert_eq!(
            web_debugger(&selected, &settings),
            PhpServerDebugger::ZendDebugger
        );
        assert_eq!(
            rustphp_run::php::web_page_url(&selected, false).unwrap(),
            "https://staging.example.test:443/orders/?page=2#cart"
        );
        settings.servers.push(rustphp_project::php::PhpServer {
            name: "local-xdebug".into(),
            host: "127.0.0.1".into(),
            port: 8137,
            ..Default::default()
        });
        spec.php.server_name = "local-xdebug".into();
        spec.php.ide_key = "RUSTPHP-LOCAL-1".into();
        let local = web_page_spec_for_server(
            &spec,
            &settings,
            &rustphp_deploy::DeploymentConfig::default(),
            None,
        )
        .unwrap();
        assert_eq!(web_debugger(&local, &settings), PhpServerDebugger::Xdebug);
        assert_eq!(
            rustphp_run::php::web_page_url(&local, true).unwrap(),
            "http://127.0.0.1:8137/orders/?page=2&XDEBUG_SESSION_START=RUSTPHP-LOCAL-1#cart"
        );
        spec.php.server_name = "removed".into();
        assert!(web_page_spec_for_server(
            &spec,
            &settings,
            &rustphp_deploy::DeploymentConfig::default(),
            None,
        )
        .unwrap_err()
        .contains("not configured"));
    }

    #[test]
    fn named_deployment_server_maps_project_file_and_preserves_debug_query() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("public/shop.php");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "<?php echo 'ok';").unwrap();
        let mut server = rustphp_deploy::Server::local("site", root.path().join("deployed"));
        server.web_url = Some("https://deploy.example.test/site".into());
        server.mappings.push(rustphp_deploy::Mapping {
            local: "public".into(),
            remote: "site".into(),
            web_path: "assets".into(),
        });
        let mut deployments = rustphp_deploy::DeploymentConfig::default();
        deployments.upsert_server(server);
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
        spec.php.server_name = "site".into();
        spec.php.ide_key = "RUSTPHP-WEB-1".into();
        spec.target = "public/shop.php?lang=en#top".into();
        let selected = web_page_spec_for_server(
            &spec,
            &PhpProjectSettings::default(),
            &deployments,
            Some(root.path()),
        )
        .unwrap();
        assert_eq!(
            rustphp_run::php::web_page_url(&selected, true).unwrap(),
            "https://deploy.example.test/site/assets/shop.php?lang=en&XDEBUG_SESSION_START=RUSTPHP-WEB-1#top"
        );
        spec.target = "/missing.php?lang=en".into();
        let fallback = web_page_spec_for_server(
            &spec,
            &PhpProjectSettings::default(),
            &deployments,
            Some(root.path()),
        )
        .unwrap();
        assert_eq!(
            rustphp_run::php::web_page_url(&fallback, false).unwrap(),
            "https://deploy.example.test/site/missing.php?lang=en"
        );
    }

    #[test]
    fn zend_http_request_preserves_query_and_body_without_xdebug_cookie() {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpHttpRequest);
        spec.php.method = "post".into();
        spec.target = "api/items".into();
        spec.php.query = "?page=2".into();
        spec.php.body = "{\"item\": 1}".into();
        let text = zend_http_request_text(&spec, 10137).unwrap();
        assert!(text.contains("POST http://localhost:8000/api/items?page=2&start_debug=1&debug_host=127.0.0.1&debug_port=10137&debug_stop=1\n"));
        assert!(text.contains("Content-Type: application/json\n\n{\"item\": 1}\n"));
        assert!(!text.contains("XDEBUG_SESSION"));
    }

    #[test]
    fn debug_server_browser_uses_the_launch_key_after_readiness() {
        let dir = crate::run_context::tests::ScratchDir::new("php-debug-server-url");
        let mut app = app_with_project(&dir.0);
        let mut cfg = RunConfig::default();
        let mut spec = rustphp_project::configuration_types::ConfigurationSpec::new(
            ConfigurationType::PhpBuiltInServer,
        );
        spec.port = 8137;
        spec.php.open_in_browser = true;
        spec.php.directives.extend([
            rustphp_project::php_run::PhpDirective {
                name: "xdebug.mode".into(),
                value: "debug".into(),
            },
            rustphp_project::php_run::PhpDirective {
                name: "xdebug.idekey".into(),
                value: "RUSTPHP-42-1".into(),
            },
        ]);
        cfg.type_options = Some(spec);
        app.watch_php_server(42, &cfg);
        assert_eq!(
            app.php_servers[0].url,
            "http://localhost:8137/?XDEBUG_SESSION_START=RUSTPHP-42-1"
        );
        assert_eq!(app.php_servers[0].session, 42);
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    #[test]
    fn project_view_run_starts_a_php_script_session() {
        if std::process::Command::new("php")
            .arg("-v")
            .output()
            .is_err()
        {
            return;
        }
        let dir = crate::run_context::tests::ScratchDir::new("php-run");
        let script = dir.0.join("hello.php");
        std::fs::write(
            &script,
            "<?php\necho 'hello ', PHP_SAPI, ' memory=', ini_get('memory_limit'), \"\\n\";\n",
        )
        .unwrap();
        // The project interpreter (.rustphp/php.xml + project interpreters) runs it.
        let php = String::from_utf8(
            std::process::Command::new("sh")
                .args(["-c", "command -v php"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let mut interpreter =
            rustphp_project::php::PhpInterpreter::local("Project PHP", php.trim());
        interpreter
            .options
            .push(rustphp_project::php::IniDirective::new(
                "memory_limit",
                "55M",
            ));
        rustphp_project::php::PhpInterpreterList {
            interpreters: vec![interpreter],
        }
        .save(&rustphp_project::php::project_store_path(&dir.0))
        .unwrap();
        let mut settings = rustphp_project::php::PhpProjectSettings::default();
        settings.interpreter = Some("Project PHP".into());
        settings.save(&dir.0).unwrap();
        let mut app = app_with_project(&dir.0);
        app.launch_path(&script, RunMode::Run);
        let session = app
            .run_panel
            .sessions
            .iter_mut()
            .find(|session| session.name == "hello.php")
            .expect("a Run session named after the file");
        let start = std::time::Instant::now();
        while session.is_running() && start.elapsed().as_secs() < 20 {
            session.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        session.poll();
        assert!(
            session.text().contains("hello cli memory=55M"),
            "{}",
            session.text()
        );
        assert!(session.command_line.contains("hello.php"));
        // The temporary configuration is reused, not duplicated, on the next run.
        app.launch_path(&script, RunMode::Run);
        let configs = &app.project.as_ref().unwrap().run_configs.configs;
        assert_eq!(
            configs
                .iter()
                .filter(|cfg| cfg.name.starts_with("hello.php"))
                .count(),
            1
        );
        for session in &mut app.run_panel.sessions {
            session.stop();
        }
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    #[test]
    fn open_in_browser_serves_php_files_through_the_builtin_server() {
        if std::process::Command::new("php")
            .arg("-v")
            .output()
            .is_err()
        {
            return;
        }
        let dir = crate::run_context::tests::ScratchDir::new("php-preview");
        let page = dir.0.join("index.php");
        std::fs::write(&page, "<html><body><?= 6 * 7 ?></body></html>").unwrap();
        let mut app = app_with_project(&dir.0);
        // The built-in browser view: no external browser process in tests.
        app.settings.web_browsers.default = rustphp_settings::web_browsers::DefaultBrowser::BuiltIn;
        app.open_web_file(&page, None, false);
        let server = app.php_preview.as_ref().expect("a PHP preview server");
        let url = server.url(&page).unwrap();
        assert!(url.starts_with("http://127.0.0.1:") && url.ends_with("/index.php"));
        let port = server.port;
        let response = {
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(stream, "GET /index.php HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut text = String::new();
            let _ = stream.read_to_string(&mut text);
            text
        };
        assert!(response.contains("<body>42<script>"), "{response}");
        // Saving reloads; opening again reuses the server.
        app.web_preview_saved(&page);
        assert_eq!(app.php_preview.as_ref().unwrap().revision(), 2);
        app.open_web_file(&page, None, false);
        assert_eq!(app.php_preview.as_ref().unwrap().port, port);
        app.php_preview = None;
        assert!(!rustphp_run::php::is_listening(
            "127.0.0.1",
            port,
            std::time::Duration::from_millis(200)
        ));
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    #[test]
    fn selecting_unmapped_remote_preview_retires_local_server_without_local_fallback() {
        let php = match which::which("php") {
            Ok(php) => php,
            Err(_) => return,
        };
        let dir = crate::run_context::tests::ScratchDir::new("php-preview-selected-target");
        let page = dir.0.join("index.php");
        std::fs::write(&page, "<?php echo 'selected preview';").unwrap();
        let mut app = app_with_project(&dir.0);
        app.php_preview = Some(
            rustphp_run::php::PreviewServer::start(&php, &[], &dir.0, &dir.0.join("state"), true)
                .unwrap(),
        );
        let old_port = app.php_preview.as_ref().unwrap().port;
        let interpreter = rustphp_project::php::PhpInterpreter::remote(
            "Selected SSH",
            rustphp_project::php::PhpTarget::Ssh(rustphp_project::php::SshTarget {
                host: "preview.invalid".into(),
                ..Default::default()
            }),
            "php",
        );
        rustphp_project::php::PhpInterpreterList {
            interpreters: vec![interpreter],
        }
        .save(&rustphp_project::php::project_store_path(&dir.0))
        .unwrap();
        let mut settings = rustphp_project::php::PhpProjectSettings::default();
        settings.interpreter = Some("Selected SSH".into());
        settings.save(&dir.0).unwrap();
        app.open_php_preview(&page, None, false);
        assert!(
            app.php_preview.is_none(),
            "remote preview must not fall back to local PHP"
        );
        assert!(!rustphp_run::php::is_listening(
            "127.0.0.1",
            old_port,
            std::time::Duration::from_millis(100)
        ));
        assert!(format!("{:?}", app.status).contains("Map the PHP preview root"));
    }
}

impl IdeApp {
    fn launch_configured_remote_php_server(&mut self, cfg: &RunConfig) -> bool {
        let root = self.project_root();
        let plan = match rustphp_run::php::configured_server::plan(cfg, &self.php_registry(), &root)
        {
            Ok(Some(plan)) => plan,
            Ok(None) => return false,
            Err(error) => {
                self.set_status(error);
                return true;
            }
        };
        if self.project_safe_mode() {
            self.set_status("Trust the project before starting a remote PHP server");
            return true;
        }
        if !self.save_all() {
            return true;
        }
        let id = self.next_session_id;
        self.next_session_id += 1;
        let mapper = plan.mapper.clone();
        let (mut session, readiness, debug_host) =
            rustphp_run::php::configured_server::spawn(id, cfg, plan);
        session.config = Some(cfg.clone());
        self.php_debug_process_started(
            cfg,
            id,
            !matches!(session.status, rustphp_run::SessionStatus::Failed(_)),
        );
        self.run_panel.link_mappers.insert(id, mapper);
        self.run_panel.add_session(session);
        self.run_panel.record_launch(id, cfg.clone());
        self.bottom = Some(BottomTool::Run);
        if let Some(spec) = cfg
            .type_options
            .as_ref()
            .filter(|spec| spec.php.open_in_browser)
        {
            let mut spec = spec.clone();
            spec.host = "127.0.0.1".into();
            let debug = cfg.env.contains_key("RUSTPHP_DEBUG_KEY");
            if let Some(key) = cfg.env.get("RUSTPHP_DEBUG_KEY") {
                spec.php.ide_key = key.clone();
            }
            if let Some(mut browser) = BuiltinServer::from_spec(id, &spec, debug) {
                if cfg
                    .env
                    .get("RUSTPHP_DEBUG_KIND")
                    .is_some_and(|kind| kind == "\"ZendDebugger\"")
                {
                    let port = cfg
                        .env
                        .get("RUSTPHP_DEBUG_PORT")
                        .and_then(|port| port.parse().ok())
                        .unwrap_or(10137);
                    if let Ok(url) =
                        rustphp_run::php::web::zend_web_page_url(&spec, "127.0.0.1", port)
                    {
                        browser.url = url;
                    }
                }
                browser.readiness = Some(readiness);
                browser.resolved_debug_host = Some(debug_host);
                self.php_servers.push(browser);
            }
        }
        true
    }
}

#[cfg(test)]
mod configured_remote_server_ui_tests {
    use super::*;
    #[test]
    fn untrusted_configured_server_never_creates_a_run_owner_or_browser_watch() {
        use rustphp_project::php::{
            PathMapping, PhpInterpreter, PhpInterpreters, PhpProjectSettings, PhpTarget, SshTarget,
        };
        let root = tempfile::tempdir().unwrap();
        let mut interpreter = PhpInterpreter::remote(
            "ssh",
            PhpTarget::Ssh(SshTarget {
                host: "fixture.invalid".into(),
                ..Default::default()
            }),
            "php",
        );
        interpreter.scope = rustphp_project::php::model::InterpreterScope::Project;
        interpreter.path_mappings = vec![PathMapping::new(root.path(), "/srv/app")];
        let mut list = PhpInterpreters::default();
        list.interpreters.push(interpreter);
        list.save_to(
            &root.path().join("isolated-shared.json"),
            Some(&rustphp_project::php::model::project_store_path(
                root.path(),
            )),
        )
        .unwrap();
        let mut settings = PhpProjectSettings::default();
        settings.interpreter = Some("ssh".into());
        settings.save(root.path()).unwrap();
        let mut app = super::tests::app_with_project(root.path());
        let registry = app.php_registry();
        assert_eq!(registry.project.as_deref(), Some("ssh"));
        assert!(matches!(
            registry.interpreters.find("ssh").unwrap().target,
            PhpTarget::Ssh(_)
        ));
        app.safe_mode = true;
        let mut cfg = RunConfig::default();
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpBuiltInServer);
        spec.host = "127.0.0.1".into();
        spec.port = 8091;
        spec.php.open_in_browser = true;
        cfg.type_options = Some(spec);
        assert!(app.launch_configured_remote_php_server(&cfg));
        assert!(app.run_panel.sessions.is_empty());
        assert!(app.php_servers.is_empty());
    }
}
