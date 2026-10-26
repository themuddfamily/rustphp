//! PHP run configurations in the IDE (roadmap §3.1): PHP Web Page and legacy
//! PHP HTTP Request launches, "Open in browser on start" of the built-in
//! server; Debug of PHP processes goes to `php_debug_ui.rs`. PHP Script and the built-in server
//! themselves run through the ordinary process pipeline (Run tool window,
//! Services) after `ConfigurationSpec::materialize` lowers them to `php …`.
use super::*;
use rustphp_project::configuration_types::ConfigurationType;
use rustphp_run::php::{BuiltinServer, ServerPoll};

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
        let canonical = root.canonicalize().unwrap_or(root.clone());
        let reuse = self
            .php_preview
            .as_mut()
            .is_some_and(|server| server.root == canonical && server.running());
        if !reuse {
            self.php_preview = None;
            let runtime = rustphp_run::php::select_runtime(
                &rustphp_project::configuration_types::ConfigurationSpec::new(
                    ConfigurationType::PhpBuiltInServer,
                ),
                &self.php_registry(),
            );
            // Remote interpreters cannot serve the local loopback: use local PHP.
            let (php, options) = runtime
                .ok()
                .as_ref()
                .and_then(rustphp_run::php::local_php)
                .unwrap_or_else(|| ("php".into(), Vec::new()));
            let state = rustphp_settings::Settings::system_dir()
                .join("php-preview")
                .join(std::process::id().to_string());
            match rustphp_run::php::PreviewServer::start(&php, &options, &root, &state, reload) {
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
                // Bind before opening: a fast local server can connect as soon as
                // the browser sends its triggered request.
                if debug && self.prepare_php_web_debug().is_none() {
                    return true;
                }
                match rustphp_run::php::web_page_url(spec, debug) {
                    Ok(url) => {
                        let profile = Some(spec.php.browser.trim())
                            .filter(|browser| !browser.is_empty())
                            .map(str::to_string);
                        self.open_web_url(&url, profile, false);
                        if debug {
                            if let Some(port) = self.php_debug_listening {
                                self.set_status(format!(
                                    "Opened {url} with the Xdebug trigger; listening for PHP debug connections on {port}"
                                ));
                            }
                        }
                    }
                    Err(error) => self.set_status(error),
                }
                true
            }
            ConfigurationType::PhpHttpRequest => {
                if debug && self.prepare_php_web_debug().is_none() {
                    return true;
                }
                let root = self.project_root();
                let text = match rustphp_run::php::http_request_text(spec, debug) {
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
            ConfigurationType::PhpScript | ConfigurationType::PhpBuiltInServer if debug => {
                self.launch_php_debug(cfg)
            }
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
                    self.open_web_url(&server.url, profile, false);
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
}
