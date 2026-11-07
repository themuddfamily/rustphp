//! PHP debugging in the IDE (roadmap phase 3): "Start Listening for PHP
//! Debug Connections", routing of incoming Xdebug connections (IDE launches,
//! configured servers, local scripts), the "Incoming Connection From Xdebug"
//! dialog with path-mapping setup, and Debug for PHP Script, the built-in
//! server, Composer scripts and web pages. Every accepted connection becomes
//! an ordinary [`DebugSession`] through the DBGp→DAP bridge, so the Debug
//! tool window, breakpoints, watches and stepping are shared with the other
//! debuggers.

use super::*;
use crate::a11y::DialogWindow;
use crate::i18n::tr_static;
#[cfg(test)]
use rustphp_debug::php::launch::xdebug_extension_to_load;
use rustphp_debug::php::launch::{debug_environment, DebuggerKind, INSTALL_XDEBUG_HINT};
use rustphp_debug::php::routing::{break_at_first_line, route, suggested_remote_root, Route};
use rustphp_debug::php::{
    request_info, start_bridge, DbgpBackend, DbgpConnection, DbgpOptions, PathMapper, RequestInfo,
    XdebugListener,
};
use rustphp_project::configuration_types::ConfigurationType;
use rustphp_project::php::remote::PathMapping;
use rustphp_project::php::{PhpProjectSettings, PhpServer};

/// The path mappings of the deployment server (Settings › Deployment) that
/// maps `remote_file` to an existing project file: `(server name, mappings)`.
pub(super) fn deployment_mappings(
    project_root: &Path,
    remote_file: &str,
) -> Option<(String, Vec<PathMapping>)> {
    let config = rustphp_deploy::config::DeploymentConfig::load_or_default(project_root);
    config.servers.iter().find_map(|server| {
        let local = rustphp_deploy::paths::local_path(server, project_root, remote_file)?;
        if !local.is_file() {
            return None;
        }
        let mappings = server
            .effective_mappings()
            .iter()
            .map(|m| {
                PathMapping::new(
                    rustphp_deploy::paths::mapping_local_root(project_root, m),
                    rustphp_deploy::paths::mapping_remote_root(server, m),
                )
            })
            .collect();
        Some((server.name.clone(), mappings))
    })
}

/// Only the project's explicitly selected remote interpreter may identify an
/// incoming connection. Never infer a target from the global interpreter list.
fn selected_interpreter_mappings(
    project_root: &Path,
    remote_file: &str,
    settings: &PhpProjectSettings,
    interpreters: &rustphp_project::php::PhpInterpreters,
) -> Option<(String, Vec<PathMapping>)> {
    let selected = settings.interpreter.as_deref()?;
    let mut matches = interpreters
        .interpreters
        .iter()
        .filter(|i| i.name == selected);
    let interpreter = matches.next()?;
    if matches.next().is_some() || !interpreter.target.is_remote() {
        return None;
    }
    let mappings = interpreter.mappings(project_root);
    let local = interpreter.map_to_local(project_root, remote_file)?;
    if !local.starts_with(project_root) || !local.is_file() {
        return None;
    }
    Some((interpreter.name.clone(), mappings))
}

fn incoming_fallback_mappings(
    project_root: &Path,
    remote_file: &str,
    settings: &PhpProjectSettings,
) -> Option<(String, Vec<PathMapping>)> {
    deployment_mappings(project_root, remote_file).or_else(|| {
        selected_interpreter_mappings(
            project_root,
            remote_file,
            settings,
            &rustphp_project::php::PhpInterpreters::load(Some(project_root)),
        )
    })
}

fn incoming_server_mappings(
    project_root: &Path,
    remote_file: &str,
    settings: &PhpProjectSettings,
    server: &PhpServer,
) -> Vec<PathMapping> {
    let explicit = server.path_mappings(project_root);
    if explicit.is_empty() {
        incoming_fallback_mappings(project_root, remote_file, settings)
            .map(|(_, mappings)| mappings)
            .unwrap_or_default()
    } else {
        explicit
    }
}

/// A debug launch waiting for its engine to connect.
struct PhpLaunch {
    key: String,
    name: String,
    config: RunConfig,
    mappings: Vec<PathMapping>,
    /// The Run session of the launched process; `None` for PHP Remote Debug
    /// configurations, which wait until listening stops.
    run_session: Option<u64>,
    /// A PHPUnit / Pest run in the Test Runner: kept while tests run.
    test_run: bool,
    connections: usize,
}

/// An unknown connection waiting in the Incoming Connection dialog.
pub(super) struct IncomingForm {
    connection: DbgpConnection,
    fileuri: String,
    info: RequestInfo,
    /// 0: create a new server; `i + 1`: existing server `i`.
    choice: usize,
    name: String,
    host: String,
    port: u16,
    remote_root: String,
    local_root: String,
}

#[derive(Default)]
pub(super) struct PhpDebugState {
    listener: Option<XdebugListener>,
    /// Zend Debugger listener (Settings › PHP › Debug › Zend Debugger port).
    pub(super) zend: Option<rustphp_debug::php::zend::ZendListener>,
    launches: Vec<PhpLaunch>,
    incoming: Vec<IncomingForm>,
    /// PHP debug sessions: `(session id, has paused)`.
    sessions: Vec<(u64, bool)>,
    next_key: u64,
    auto_listener: bool,
    /// Connections accepted so far (HTTP Client debug runs compare counts).
    pub(super) accepted: u64,
    /// HTTP Client requests sent with an Xdebug trigger cookie, until their
    /// response arrives.
    pub(super) http_runs: Vec<super::http_workspace::HttpXdebugRun>,
}

impl PhpDebugState {
    pub(super) fn is_listening(&self) -> bool {
        self.listener.is_some() || self.zend.is_some()
    }
}

impl IdeApp {
    /// The project's PHP settings with the deployment servers that have a web
    /// URL appended as PHP servers (Settings › Deployment → Settings › PHP ›
    /// Servers). A working view: never saved back to `.rustphp/php.xml`.
    pub(super) fn php_settings_snapshot(&mut self) -> PhpProjectSettings {
        let root = self.project.as_ref().map(|p| p.root.clone());
        self.settings_ui.php.ensure_loaded(root.as_deref());
        let mut settings = self.settings_ui.php.project.clone();
        if let Some(root) = &root {
            let config = rustphp_deploy::config::DeploymentConfig::load_or_default(root);
            rustphp_deploy::php_servers::merge_into(&mut settings.servers, &config, root);
        }
        settings
    }

    /// Toolbar toggle "Start / Stop Listening for PHP Debug Connections".
    pub(super) fn toggle_php_listening(&mut self) {
        self.php_debug.auto_listener = false;
        if self.php_debug.is_listening() {
            self.php_debug.listener = None;
            self.php_debug_listening = None;
            self.php_debug.zend = None;
            // Remote Debug configurations wait only while listening.
            self.php_debug.launches.retain(|l| l.run_session.is_some());
            self.set_status(tr_static("Stopped listening for PHP debug connections"));
            // A DBGp proxy registration would forward to the closed port.
            self.release_php_proxy_registration();
        } else if let Some(port) = self.ensure_php_listening() {
            let proxy = self
                .php_proxy
                .registered
                .as_ref()
                .filter(|registration| registration.ide_port == port)
                .map(|registration| {
                    format!(
                        "; the DBGp proxy {} forwards IDE key '{}'",
                        registration.proxy, registration.idekey
                    )
                })
                .unwrap_or_default();
            self.set_status(format!(
                "{} ({port}){proxy}",
                tr_static("Listening for PHP debug connections")
            ));
        }
    }

    /// Starts listening on the configured ports when not listening yet.
    pub(super) fn ensure_php_listening(&mut self) -> Option<u16> {
        if let Some(listener) = &self.php_debug.listener {
            return Some(listener.port());
        }
        let settings = self.php_settings_snapshot().debug;
        match XdebugListener::start(
            &settings.xdebug_ports,
            !settings.accept_external,
            settings.max_connections,
        ) {
            Ok(listener) => {
                let port = listener.port();
                self.php_debug.listener = Some(listener);
                if settings.zend_port != 0 {
                    match rustphp_debug::php::zend::ZendListener::bind(
                        settings.zend_port,
                        !settings.accept_external,
                    ) {
                        Ok(zend) => self.php_debug.zend = Some(zend),
                        Err(error) => {
                            log::info!("Zend Debugger port {}: {error}", settings.zend_port)
                        }
                    }
                }
                self.php_debug_listening = Some(port);
                Some(port)
            }
            Err(error) => {
                self.set_status(format!("Cannot listen for PHP debug connections: {error}"));
                None
            }
        }
    }

    /// Per frame: accept connections, watch launches and finished sessions.
    pub(super) fn poll_php_debug(&mut self, ctx: &egui::Context) {
        self.poll_php_proxy();
        let mut accepted = Vec::new();
        if let Some(listener) = &self.php_debug.listener {
            while let Some(incoming) = listener.try_next() {
                accepted.push(incoming.connection);
            }
        }
        self.php_debug.accepted += accepted.len() as u64;
        for connection in accepted {
            self.route_php_connection(connection);
        }
        let zend: Vec<_> = self
            .php_debug
            .zend
            .as_ref()
            .map(|listener| std::iter::from_fn(|| listener.try_accept()).collect())
            .unwrap_or_default();
        for stream in zend {
            self.start_zend_session(stream);
        }
        // Launches whose process ended without a connection: Xdebug missing.
        let running: Vec<u64> = self
            .run_panel
            .sessions
            .iter()
            .filter(|s| s.is_running())
            .map(|s| s.id)
            .collect();
        let mut missing = Vec::new();
        let tests_running = self.test_panel.is_running();
        let queued_debug = self.php_debug_queued_workflow_keys();
        self.php_debug.launches.retain(|launch| {
            if launch.test_run {
                return tests_running;
            }
            let Some(run_session) = launch.run_session else {
                return !launch.config.env.contains_key("RUSTPHP_DEBUG_KEY")
                    || queued_debug.contains(&launch.key);
            };
            let alive = running.contains(&run_session);
            if !alive && launch.connections == 0 {
                missing.push(launch.name.clone());
            }
            alive
        });
        self.retire_unused_php_debug_listener();
        for name in missing {
            self.set_status(format!("{name}: {}", tr_static(INSTALL_XDEBUG_HINT)));
        }
        // "Notify if debug session was finished without being paused".
        let notify = self.settings_ui.php.project.debug.notify_not_paused;
        let mut finished_unpaused = Vec::new();
        let sessions = std::mem::take(&mut self.php_debug.sessions);
        for (id, mut paused) in sessions {
            let state = self
                .debug
                .iter()
                .chain(self.debug_sessions.iter().map(|(s, _)| s))
                .find(|s| s.id == id)
                .map(|s| (s.is_stopped(), s.is_active(), s.name.clone()));
            if let Some((stopped, active, name)) = state {
                paused |= stopped;
                if active {
                    self.php_debug.sessions.push((id, paused));
                } else if !paused {
                    finished_unpaused.push(name);
                }
            }
        }
        if notify {
            for name in finished_unpaused {
                self.set_status(format!(
                    "{name}: {}",
                    tr_static("Debug session was finished without being paused: check breakpoints and path mappings")
                ));
            }
        }
        if self.php_debug.listener.is_some() || !self.php_debug.launches.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn route_php_connection(&mut self, mut connection: DbgpConnection) {
        let settings = self.php_settings_snapshot();
        let root = self.project.as_ref().map(|p| p.root.clone());
        let keys: Vec<String> = self
            .php_debug
            .launches
            .iter()
            .map(|l| l.key.clone())
            .collect();
        let fileuri = connection.init.fileuri.clone();
        let idekey = connection.init.idekey.clone();
        let launched = idekey.as_ref().is_some_and(|k| keys.contains(k));
        let info = if launched {
            RequestInfo::default()
        } else {
            request_info(&mut connection)
        };
        let script = rustphp_debug::php::mapping::uri_to_path(&fileuri).unwrap_or_default();
        let name = Path::new(&script)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "PHP".into());
        match route(
            &fileuri,
            idekey.as_deref(),
            &info,
            &keys,
            &settings.servers,
            &settings.debug,
        ) {
            Route::Launch(i) => {
                let launch = &mut self.php_debug.launches[i];
                launch.connections += 1;
                let (mappings, name, config) = (
                    launch.mappings.clone(),
                    launch.name.clone(),
                    launch.config.clone(),
                );
                let first = settings.debug.break_at_first_line;
                self.start_php_session(connection, mappings, first, name, config);
            }
            Route::Server(i) => {
                let server = settings.servers[i].clone();
                let mappings = root
                    .as_deref()
                    .map(|r| incoming_server_mappings(r, &script, &settings, &server))
                    .unwrap_or_default();
                let mapper = PathMapper::new(mappings.clone());
                let local = mapper.to_local(&fileuri);
                let inside = local
                    .as_ref()
                    .zip(root.as_ref())
                    .is_some_and(|(l, r)| l.starts_with(r));
                let first =
                    break_at_first_line(&settings.debug, mapper.is_mapped(&fileuri), inside);
                let config = RunConfig {
                    name: server.name.clone(),
                    ..Default::default()
                };
                self.start_php_session(
                    connection,
                    mappings,
                    first,
                    format!("{} ({name})", server.name),
                    config,
                );
            }
            Route::Local => {
                let inside = root
                    .as_ref()
                    .is_some_and(|r| Path::new(&script).starts_with(r));
                let first = break_at_first_line(&settings.debug, true, inside);
                let config = RunConfig {
                    name: name.clone(),
                    ..Default::default()
                };
                self.start_php_session(connection, Vec::new(), first, name, config);
            }
            Route::Ask
                if root.as_ref().is_some_and(|r| {
                    incoming_fallback_mappings(r, &script, &settings).is_some()
                }) =>
            {
                // A deployment server or the selected interpreter maps the file into the project.
                let root = root.clone().unwrap_or_default();
                let (server, mappings) =
                    incoming_fallback_mappings(&root, &script, &settings).unwrap_or_default();
                let mapper = PathMapper::new(mappings.clone());
                let inside = mapper
                    .to_local(&fileuri)
                    .is_some_and(|local| local.starts_with(&root));
                let first = break_at_first_line(&settings.debug, true, inside);
                let config = RunConfig {
                    name: server.clone(),
                    ..Default::default()
                };
                self.start_php_session(
                    connection,
                    mappings,
                    first,
                    format!("{server} ({name})"),
                    config,
                );
            }
            Route::Ask => {
                let remote_root = suggested_remote_root(&fileuri);
                let host = info.host.clone().unwrap_or_else(|| "localhost".into());
                self.php_debug.incoming.push(IncomingForm {
                    name: info.server_name.clone().unwrap_or_else(|| host.clone()),
                    port: info.port.unwrap_or(80),
                    host,
                    choice: 0,
                    remote_root,
                    local_root: root
                        .as_ref()
                        .map(|r| r.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    connection,
                    fileuri,
                    info,
                });
            }
            Route::Ignore => {
                log::info!("ignored PHP debug connection for {fileuri} (unregistered server)");
            }
        }
    }

    /// Wraps an accepted connection into a debug session.
    fn start_php_session(
        &mut self,
        connection: DbgpConnection,
        mappings: Vec<PathMapping>,
        first_line: bool,
        name: String,
        config: RunConfig,
    ) {
        let settings = self.settings_ui.php.project.debug.clone();
        let root = self.project_root();
        let expand = |path: &str| -> PathBuf {
            match path.strip_prefix(rustphp_project::php::project_settings::PROJECT_DIR_MACRO) {
                Some(rest) => root.join(rest.trim_start_matches(['/', '\\'])),
                None if Path::new(path).is_absolute() => PathBuf::from(path),
                None => root.join(path),
            }
        };
        let options = DbgpOptions {
            break_at_first_line: first_line,
            resolve_breakpoints: settings.resolve_breakpoints,
            // The Debug window's Console shows the script's output.
            redirect_output: true,
            skipped_paths: if settings.step_filters {
                settings.skipped_paths.iter().map(|p| expand(p)).collect()
            } else {
                Vec::new()
            },
            skipped_functions: if settings.step_filters {
                settings.skipped_functions.clone()
            } else {
                Vec::new()
            },
            ..Default::default()
        };
        match DbgpBackend::new(connection, PathMapper::new(mappings), options) {
            Ok(backend) => self.start_php_backend(Box::new(backend), name, config),
            Err(error) => self.set_status(format!("PHP debug connection failed: {error}")),
        }
    }

    /// A Zend Debugger connection: mapped through the server whose mappings
    /// cover the script, else a deployment server, else as is.
    fn start_zend_session(&mut self, stream: std::net::TcpStream) {
        let mut backend =
            match rustphp_debug::php::zend::ZendBackend::handshake(stream, PathMapper::default()) {
                Ok(backend) => backend,
                Err(error) => {
                    self.set_status(format!("Zend Debugger connection failed: {error}"));
                    return;
                }
            };
        let settings = self.php_settings_snapshot();
        let root = self.project_root();
        let script = backend.script.clone();
        let uri_for_launch = rustphp_debug::php::mapping::path_to_uri(&script);
        // A web trigger / toolbar cookie with the launch's `debug_session_id`
        // names its configuration outright, like an Xdebug IDE key.
        let session_id = backend.session_id().map(str::to_string);
        let by_session: Vec<_> = self
            .php_debug
            .launches
            .iter()
            .enumerate()
            .filter(|(_, launch)| session_id.as_deref().is_some_and(|id| launch.key == id))
            .collect();
        let candidates: Vec<_> = if by_session.is_empty() {
            self.php_debug
                .launches
                .iter()
                .enumerate()
                .filter(|(_, launch)| {
                    let zend = launch
                        .config
                        .env
                        .get("RUSTPHP_DEBUG_KIND")
                        .is_some_and(|kind| kind == "\"ZendDebugger\"");
                    let local = PathMapper::new(launch.mappings.clone()).to_local(&uri_for_launch);
                    zend && local.is_some_and(|path| path.starts_with(&root))
                })
                .collect()
        } else {
            by_session
        };
        if candidates.len() == 1 {
            let (index, launch) = candidates[0];
            let mappings = launch.mappings.clone();
            let config = launch.config.clone();
            let name = launch.name.clone();
            self.php_debug.launches[index].connections += 1;
            backend.set_mapper(PathMapper::new(mappings));
            self.start_php_backend(Box::new(backend), name, config);
            return;
        }

        let uri = rustphp_debug::php::mapping::path_to_uri(&script);
        let mappings = settings
            .servers
            .iter()
            .map(|s| s.path_mappings(&root))
            .find(|m| {
                PathMapper::new(m.clone())
                    .to_local(&uri)
                    .is_some_and(|p| p.is_file())
            })
            .or_else(|| incoming_fallback_mappings(&root, &script, &settings).map(|(_, m)| m))
            .unwrap_or_default();
        backend.set_mapper(PathMapper::new(mappings));
        let name = Path::new(&script)
            .file_name()
            .map(|n| format!("Zend: {}", n.to_string_lossy()))
            .unwrap_or_else(|| "Zend Debugger".into());
        self.start_php_backend(Box::new(backend), name, RunConfig::default());
    }

    /// Serves `backend` through the DAP bridge to a new debug session.
    fn start_php_backend(
        &mut self,
        backend: Box<dyn rustphp_debug::php::DebugBackend>,
        name: String,
        mut config: RunConfig,
    ) {
        let port = match start_bridge(backend, name.clone()) {
            Ok(port) => port,
            Err(error) => {
                self.set_status(format!("Cannot start the PHP debugger: {error}"));
                return;
            }
        };
        let setup = self.debug_launch_setup();
        match DebugSession::attach_adapter(
            "127.0.0.1",
            port,
            setup.options,
            setup.breakpoints,
            "php",
        ) {
            Ok(mut session) => {
                session.id = self.next_session_id;
                self.next_session_id += 1;
                session.name = name.clone();
                if config.name.is_empty() {
                    config.name = name;
                }
                session.config = config;
                session.exceptions = setup.exceptions;
                session.muted = setup.muted;
                self.php_debug.auto_listener = false;
                self.php_debug.sessions.push((session.id, false));
                self.retain_debug_session();
                self.debug = Some(session);
                self.debug_panel = DebugPanel::default();
                self.bottom = Some(BottomTool::Debug);
            }
            Err(error) => self.set_status(format!("Cannot attach the PHP debugger: {error}")),
        }
    }

    /// Debug for PHP Script / built-in server configurations and Composer
    /// scripts: run the process with Xdebug pointed at the listener.
    /// Returns false for other configurations.
    pub(super) fn launch_php_debug(&mut self, cfg: &RunConfig) -> bool {
        let kind = cfg.type_options.as_ref().map(|spec| spec.kind);
        let composer =
            matches!(cfg.kind, RunConfigKind::ComposerScript { .. }) && cfg.type_options.is_none();
        if !composer
            && !matches!(
                kind,
                Some(ConfigurationType::PhpScript | ConfigurationType::PhpBuiltInServer)
            )
        {
            return false;
        }
        if self.project_safe_mode() {
            self.set_status("Trust the project before launching or probing execution backends");
            return true;
        }
        self.php_debug.next_key += 1;
        let key = format!("RUSTPHP-{}-{}", std::process::id(), self.php_debug.next_key);
        let mut debug_cfg = cfg.clone();
        // Remote interpreters (Docker, Compose, SSH, WSL, Vagrant) connect back
        // through their host address and map their paths to the project.
        let root = self.project_root();
        let registry = self.php_registry();
        let runtime = match cfg
            .type_options
            .as_ref()
            .map(|spec| rustphp_run::php::select_runtime(spec, &registry))
            .transpose()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                self.set_status(error);
                return true;
            }
        };
        let composer_target = if composer {
            match self.composer_debug_target(cfg) {
                Ok(target) => Some(target.0),
                Err(error) => {
                    self.set_status(error);
                    return true;
                }
            }
        } else {
            None
        };
        let selected = composer_target.as_ref().or(match &runtime {
            Some(rustphp_run::php::PhpRuntime::Interpreter(interpreter)) => Some(interpreter),
            _ => None,
        });
        let debugger_kind = self.php_debugger_kind(selected);
        let listener_was_running = self.php_debug.is_listening();
        let Some(port) = self.php_debug_port(debugger_kind) else {
            return true;
        };
        self.php_debug.auto_listener |= !listener_was_running;
        if selected.is_some_and(|interpreter| {
            interpreter.target.is_remote()
                && matches!(
                    interpreter.target,
                    rustphp_project::php::PhpTarget::Docker(_)
                        | rustphp_project::php::PhpTarget::ContainerExec(_)
                        | rustphp_project::php::PhpTarget::Compose(_)
                        | rustphp_project::php::PhpTarget::Wsl(_)
                )
        }) && !self.php_settings_snapshot().debug.accept_external
        {
            self.set_status("Enable accepting external PHP debug connections before debugging container or WSL scripts");
            self.retire_unused_php_debug_listener();
            return true;
        }
        let (_php, client_host, mut mappings) = match &runtime {
            Some(rustphp_run::php::PhpRuntime::Interpreter(interpreter))
                if interpreter.target.is_remote() =>
            {
                (
                    None,
                    rustphp_debug::php::launch::client_host_for(&interpreter.target),
                    interpreter.mappings(&root),
                )
            }
            Some(runtime) => (
                rustphp_run::php::local_php(runtime).map(|(php, _)| php),
                "127.0.0.1",
                Vec::new(),
            ),
            None => (Some(PathBuf::from("php")), "127.0.0.1", Vec::new()),
        };
        if let Some(spec) = &cfg.type_options {
            mappings.extend(
                spec.path_mappings
                    .iter()
                    .map(|(local, remote)| PathMapping::new(local, remote.as_str())),
            );
        }
        // Configured extensions are loaded by the interpreter's owned launcher;
        // command planning never probes or executes a PHP binary.
        let load: Option<String> = None;
        let environment =
            debug_environment(debugger_kind, client_host, port, &key, load.as_deref());
        debug_cfg.env.extend(environment.env.iter().cloned());
        debug_cfg
            .env
            .insert("RUSTPHP_DEBUG_KEY".into(), key.clone());
        debug_cfg
            .env
            .insert("RUSTPHP_DEBUG_PORT".into(), port.to_string());
        debug_cfg.env.insert(
            "RUSTPHP_DEBUG_KIND".into(),
            serde_json::to_string(&debugger_kind).unwrap(),
        );
        if let Some(interpreter) = &composer_target {
            debug_cfg.env.insert(
                "RUSTPHP_DEBUG_INTERPRETER".into(),
                debug_launch::interpreter_fingerprint(interpreter),
            );
            mappings = interpreter.mappings(&root);
        }
        if let Some(spec) = debug_cfg.type_options.as_mut() {
            spec.php.use_xdebug = false;
            if debugger_kind == DebuggerKind::ZendDebugger {
                spec.php
                    .directives
                    .push(rustphp_project::php_run::PhpDirective {
                        name: "xdebug.idekey".into(),
                        value: key.clone(),
                    });
            }
            for arg in &environment.php_args {
                if let Some((name, value)) = arg.trim_start_matches("-d").split_once('=') {
                    spec.php.directives.retain(|d| d.name != name);
                    spec.php
                        .directives
                        .push(rustphp_project::php_run::PhpDirective {
                            name: name.into(),
                            value: value.into(),
                        });
                }
            }
        } else {
            for (name, value) in &environment.env {
                debug_cfg.env.insert(name.clone(), value.clone());
            }
            if let Some(extension) = &load {
                // Composer starts PHP itself: load Xdebug through an extra ini directory.
                let dir = rustphp_settings::Settings::config_dir().join("php-debug-ini");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(
                    dir.join("90-rustphp-xdebug.ini"),
                    format!("zend_extension={extension}\n"),
                );
                debug_cfg
                    .env
                    .insert("PHP_INI_SCAN_DIR".into(), format!(":{}", dir.display()));
            }
        }
        self.php_debug.launches.push(PhpLaunch {
            key: key.clone(),
            name: cfg.name.clone(),
            config: {
                let mut original = cfg.clone();
                original.env.insert("RUSTPHP_DEBUG_KEY".into(), key.clone());
                original.env.insert(
                    "RUSTPHP_DEBUG_KIND".into(),
                    serde_json::to_string(&debugger_kind).unwrap(),
                );
                original
            },
            mappings,
            run_session: None,
            test_run: false,
            connections: 0,
        });
        self.launch_after_workflow(debug_cfg, crate::run_context::RunMode::Run, None);
        // Synchronous refusal/binding/save failure has no process owner. Only
        // an explicitly queued replacement may keep a registration without one.
        self.finish_php_debug_registration(&key);
        true
    }

    /// Registers a PHPUnit / Pest debug run: its Xdebug connections (by the
    /// returned IDE key) open debug sessions while the tests run.
    pub(super) fn register_php_test_debug(&mut self, name: &str) -> String {
        self.php_debug.next_key += 1;
        let key = format!(
            "RUSTPHP-TEST-{}-{}",
            std::process::id(),
            self.php_debug.next_key
        );
        self.php_debug.launches.retain(|l| !l.test_run);
        self.php_debug.launches.push(PhpLaunch {
            key: key.clone(),
            name: name.to_string(),
            config: RunConfig {
                name: name.to_string(),
                ..RunConfig::default()
            },
            mappings: Vec::new(),
            run_session: None,
            test_run: true,
            connections: 0,
        });
        key
    }

    pub(super) fn register_php_test_debug_kind(
        &mut self,
        name: &str,
        kind: DebuggerKind,
        mappings: Vec<PathMapping>,
    ) -> String {
        let key = self.register_php_test_debug(name);
        if let Some(launch) = self.php_debug.launches.last_mut() {
            launch.mappings = mappings;
            launch.config.env.insert(
                "RUSTPHP_DEBUG_KIND".into(),
                serde_json::to_string(&kind).unwrap(),
            );
        }
        key
    }

    /// PHP Remote Debug: listen and route connections with the configured
    /// IDE key to a session with the configured server's path mappings.
    pub(super) fn start_php_remote_debug(&mut self, cfg: &RunConfig) {
        let Some(spec) = cfg.type_options.as_ref() else {
            return;
        };
        let Some(port) = self.ensure_php_listening() else {
            return;
        };
        let settings = self.php_settings_snapshot();
        let root = self.project_root();
        let server_name = spec.php.server_name.trim().to_string();
        let mappings = settings
            .servers
            .iter()
            .find(|s| s.name == server_name)
            .map(|s| s.path_mappings(&root))
            .unwrap_or_default();
        let key = spec.php.ide_key.trim().to_string();
        if spec.php.filter_by_ide_key {
            self.php_debug.launches.retain(|l| l.key != key);
            self.php_debug.launches.push(PhpLaunch {
                key: key.clone(),
                name: cfg.name.clone(),
                config: cfg.clone(),
                mappings,
                run_session: None,
                test_run: false,
                connections: 0,
            });
            self.set_status(format!(
                "{}: waiting for Xdebug connections with IDE key '{key}' on port {port}",
                cfg.name
            ));
        } else {
            self.set_status(format!(
                "{}: listening for PHP debug connections on port {port}",
                cfg.name
            ));
        }
        // DBGp proxy: register this IDE's port under the proxy IDE key so the
        // proxy forwards matching engine connections here.
        if let Some(proxy) = spec.php.proxy_endpoint() {
            let proxy_key = spec.php.proxy_registration_key().to_string();
            let status = match rustphp_debug::php::proxy::register(&proxy, port, &proxy_key) {
                Ok(reply) => format!(
                    "{}; registered IDE key '{proxy_key}' with the DBGp proxy {proxy}{}",
                    self.status
                        .as_ref()
                        .map(|(message, _)| message.clone())
                        .unwrap_or_default(),
                    reply
                        .address
                        .as_deref()
                        .filter(|a| !a.is_empty())
                        .map(|a| format!(" (seen as {a})"))
                        .unwrap_or_default()
                ),
                Err(error) => format!(
                    "{}: listening on port {port}, but the DBGp proxy {proxy} refused '{proxy_key}': {error}",
                    cfg.name
                ),
            };
            self.set_status(status);
        }
    }

    /// Debug for a PHP Web Page / HTTP Request: make sure the IDE listens
    /// (the URL carries `XDEBUG_SESSION_START`).
    pub(super) fn prepare_php_web_debug(&mut self) -> Option<u16> {
        self.ensure_php_listening()
    }

    /// A Zend web request started with `debug_session_id`: the session the
    /// engine opens for it is named after `cfg` and uses `mappings`.
    pub(super) fn expect_zend_web_session(
        &mut self,
        session_id: &str,
        cfg: &RunConfig,
        mappings: Vec<PathMapping>,
    ) {
        let mut config = cfg.clone();
        config
            .env
            .insert("RUSTPHP_DEBUG_KIND".into(), "\"ZendDebugger\"".into());
        self.php_debug.launches.retain(|l| l.key != session_id);
        self.php_debug.launches.push(PhpLaunch {
            key: session_id.to_string(),
            name: cfg.name.clone(),
            config,
            mappings,
            run_session: None,
            test_run: false,
            connections: 0,
        });
    }

    /// "Incoming Connection From Xdebug".
    pub(super) fn php_incoming_dialog(&mut self, ctx: &egui::Context) {
        if self.php_debug.incoming.is_empty() {
            return;
        }
        let servers = self.php_settings_snapshot().servers;
        let mut accept = false;
        let mut ignore = false;
        let form = &mut self.php_debug.incoming[0];
        egui::Window::new(tr_static("Incoming Connection From Xdebug"))
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .show_modal(ctx, |ui| {
                ui.label(format!(
                    "{} {}",
                    tr_static("File path on server:"),
                    rustphp_debug::php::mapping::uri_to_path(&form.fileuri).unwrap_or_default()
                ));
                if let Some(name) = &form.info.server_name {
                    ui.label(crate::i18n::tr_fmt(
                        "PHP_IDE_CONFIG serverName: {name}",
                        &[("name", name)],
                    ));
                }
                ui.label(format!(
                    "{} {}:{}",
                    tr_static("Server:"),
                    form.info.host.as_deref().unwrap_or("(CLI)"),
                    form.info.port.map(|p| p.to_string()).unwrap_or_default()
                ));
                ui.separator();
                ui.radio_value(
                    &mut form.choice,
                    0,
                    tr_static("Create a new server with path mapping"),
                );
                for (i, server) in servers.iter().enumerate() {
                    ui.radio_value(
                        &mut form.choice,
                        i + 1,
                        format!("{} ({}:{})", server.name, server.host, server.port),
                    );
                }
                ui.add_enabled_ui(form.choice == 0, |ui| {
                    egui::Grid::new("php-incoming-server")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.label(tr_static("Name"));
                            ui.text_edit_singleline(&mut form.name);
                            ui.end_row();
                            ui.label(tr_static("Host"));
                            ui.text_edit_singleline(&mut form.host);
                            ui.end_row();
                            ui.label(tr_static("Port"));
                            ui.add(egui::DragValue::new(&mut form.port).range(1..=65535));
                            ui.end_row();
                        });
                });
                ui.label(tr_static("Path mapping"));
                egui::Grid::new("php-incoming-mapping")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label(tr_static("Remote path"));
                        ui.text_edit_singleline(&mut form.remote_root);
                        ui.end_row();
                        ui.label(tr_static("Local path"));
                        ui.text_edit_singleline(&mut form.local_root);
                        ui.end_row();
                    });
                ui.horizontal(|ui| {
                    accept = ui.button(tr_static("Accept")).clicked();
                    ignore = ui.button(tr_static("Ignore")).clicked();
                });
            });
        if !(accept || ignore) {
            return;
        }
        let form = self.php_debug.incoming.remove(0);
        if ignore {
            return;
        }
        let root = self.project.as_ref().map(|p| p.root.clone());
        let mut mapping = (
            form.local_root.trim().to_string(),
            form.remote_root.trim().to_string(),
        );
        if let Some(root) = &root {
            if let Ok(rest) = Path::new(&mapping.0).strip_prefix(root) {
                let rest = rest.to_string_lossy();
                mapping.0 = if rest.is_empty() {
                    rustphp_project::php::project_settings::PROJECT_DIR_MACRO.to_string()
                } else {
                    format!(
                        "{}/{rest}",
                        rustphp_project::php::project_settings::PROJECT_DIR_MACRO
                    )
                };
            }
        }
        let index = if form.choice == 0 {
            self.settings_ui.php.project.servers.push(PhpServer {
                name: form.name.trim().to_string(),
                host: form.host.trim().to_string(),
                port: form.port,
                use_path_mappings: true,
                mappings: vec![mapping],
                ..Default::default()
            });
            self.settings_ui.php.project.servers.len() - 1
        } else {
            let index = form.choice - 1;
            let server = &mut self.settings_ui.php.project.servers[index];
            server.use_path_mappings = true;
            if !server.mappings.iter().any(|m| m.1 == mapping.1) {
                server.mappings.push(mapping);
            }
            index
        };
        if let Some(root) = &root {
            if let Err(error) = self.settings_ui.php.project.save(root) {
                self.set_status(format!("Cannot save .rustphp/php.xml: {error}"));
            }
        }
        let server = self.settings_ui.php.project.servers[index].clone();
        let mappings = root
            .as_deref()
            .map(|r| server.path_mappings(r))
            .unwrap_or_default();
        // The same first-line rules as a known server: the "force" options
        // apply when the accepted mapping still misses the file or maps it
        // outside the project.
        let mapper = PathMapper::new(mappings.clone());
        let inside = mapper
            .to_local(&form.fileuri)
            .zip(root.as_ref())
            .is_some_and(|(local, root)| local.starts_with(root));
        let first = break_at_first_line(
            &self.settings_ui.php.project.debug,
            mapper.is_mapped(&form.fileuri),
            inside,
        );
        let config = RunConfig {
            name: server.name.clone(),
            ..Default::default()
        };
        self.start_php_session(
            form.connection,
            mappings,
            first,
            server.name.clone(),
            config,
        );
    }
}

impl IdeApp {
    /// Debug window › Jump to Type Source: the class of a PHP object
    /// variable, through the PHP index.
    pub(super) fn php_jump_to_class(&mut self, class: &str) {
        let db = self.php_db();
        match db.class(class.trim_start_matches('\\')) {
            Some(info) => {
                let location = rustphp_semantic::features::Location {
                    path: info.location.path.clone(),
                    range: info.location.range,
                    is_stub: false,
                };
                self.navigate_locations(vec![location], "Class not found");
            }
            None => self.set_status(format!("Class {class} is not in the PHP index")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn php_with_xdebug() -> Option<PathBuf> {
        let php = which::which("php").ok()?;
        rustphp_debug::php::launch::xdebug_available(&php).then_some(php)
    }

    // Configure only this fixture's child interpreter. Availability includes
    // installed-but-disabled modules; command planning deliberately never probes
    // or enables those globally.
    fn selected_xdebug_interpreter(php: &Path, root: &Path) -> String {
        use rustphp_project::php::{model::InterpreterScope, PhpInterpreter, PhpInterpreters};
        let mut interpreter = PhpInterpreter::local("fixture-xdebug", php);
        interpreter.scope = InterpreterScope::Project;
        interpreter.debugger_extension = xdebug_extension_to_load(php);
        let mut probe = interpreter.clone();
        if let Some(extension) = &interpreter.debugger_extension {
            probe.options.push(rustphp_project::php::IniDirective::new(
                "zend_extension",
                extension,
            ));
        }
        let info = rustphp_project::php::probe::probe(&probe, root)
            .expect("probe the exact fixture interpreter with its child-only extension");
        assert!(
            info.xdebug.is_some(),
            "selected interpreter has no Xdebug: {info:?}"
        );
        interpreter.debugger_kind = Some(DebuggerKind::select(None, Some(&info)));
        let name = interpreter.name.clone();
        PhpInterpreters {
            interpreters: vec![interpreter],
        }
        .save_to(
            &root.join("isolated-shared.json"),
            Some(&rustphp_project::php::model::project_store_path(root)),
        )
        .unwrap();
        name
    }

    /// Debug of a PHP Script configuration: the run starts with Xdebug, the
    /// connection is routed by IDE key to a debug session that stops at the
    /// breakpoint and shows variables; Stop ends the script.
    #[test]
    fn debug_php_script_stops_at_a_breakpoint() {
        let Some(php) = php_with_xdebug() else {
            eprintln!("skipped: php with Xdebug not available");
            return;
        };
        let dir = crate::run_context::tests::ScratchDir::new("php-debug");
        let script = dir.0.join("calc.php");
        std::fs::write(
            &script,
            "<?php\nfunction add($a, $b) {\n    $sum = $a + $b;\n    return $sum;\n}\n$items = ['x' => 1, 'y' => [2, 3]];\necho add(2, 3), \"\\n\";\n",
        )
        .unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.breakpoints.toggle(&script, 4);
        let interpreter = selected_xdebug_interpreter(&php, &dir.0);
        let mut cfg = rustphp_run::php::script_config(&script);
        cfg.type_options.as_mut().unwrap().php.interpreter_id = interpreter;
        assert!(app.launch_php_debug(&cfg));
        assert!(app.php_debug.is_listening());
        assert!(app.php_debug_listening.is_some());
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        let mut requested = false;
        loop {
            assert!(
                start.elapsed().as_secs() < 30,
                "no stop: status {:?}, debug {:?}",
                app.status,
                app.debug.as_ref().map(|d| d.state.clone())
            );
            app.poll_php_debug(&ctx);
            for session in &mut app.run_panel.sessions {
                session.poll();
            }
            if let Some(session) = app.debug.as_mut() {
                session.poll();
                if session.is_stopped() && !session.frames.is_empty() && !session.scopes.is_empty()
                {
                    let reference = session.scopes[0].variables_reference;
                    if !requested {
                        session.request_variables(reference);
                        requested = true;
                    }
                    if let Some(vars) = session.variables.get(&reference) {
                        assert!(
                            vars.iter().any(|v| v.name == "$sum" && v.value == "5"),
                            "{vars:?}"
                        );
                        break;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let session = app.debug.as_mut().unwrap();
        assert_eq!(session.frames[0].name, "add");
        assert_eq!(session.frames[0].line, 4);
        assert_eq!(session.frames[0].path.as_deref(), Some(script.as_path()));
        assert_eq!(session.config.name, cfg.name);
        session.stop();
        app.toggle_php_listening();
        assert!(!app.php_debug.is_listening());
        for session in &mut app.run_panel.sessions {
            session.stop();
        }
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    #[test]
    fn unknown_connections_open_the_incoming_dialog_and_create_a_server() {
        let Some(php) = php_with_xdebug() else {
            return;
        };
        let dir = crate::run_context::tests::ScratchDir::new("php-incoming");
        // The script runs from a directory the project does not contain.
        let remote = tempfile::tempdir().unwrap();
        let script = remote.path().join("index.php");
        std::fs::write(&script, "<?php\necho 'hi';\n").unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        let port = app.ensure_php_listening().unwrap();
        let env = debug_environment(
            DebuggerKind::Xdebug3,
            "127.0.0.1",
            port,
            "SOMEONE",
            xdebug_extension_to_load(&php).as_deref(),
        );
        let mut child = std::process::Command::new(&php)
            .args(&env.php_args)
            .arg(&script)
            .env("PHP_IDE_CONFIG", "serverName=web")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        while app.php_debug.incoming.is_empty() {
            assert!(start.elapsed().as_secs() < 20, "no incoming connection");
            app.poll_php_debug(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let form = &app.php_debug.incoming[0];
        assert_eq!(form.info.server_name.as_deref(), Some("web"));
        assert_eq!(form.name, "web");
        assert_eq!(
            Path::new(&form.remote_root),
            remote.path(),
            "suggested remote root is the script directory"
        );
        // Accept as a new server mapping the remote directory to the project root.
        app.php_debug.incoming[0].choice = 0;
        let form = app.php_debug.incoming.remove(0);
        let server = PhpServer {
            name: form.name.clone(),
            host: form.host.clone(),
            port: form.port,
            use_path_mappings: true,
            mappings: vec![(
                dir.0.to_string_lossy().into_owned(),
                form.remote_root.clone(),
            )],
            ..Default::default()
        };
        app.settings_ui.php.project.servers.push(server.clone());
        app.start_php_session(
            form.connection,
            server.path_mappings(&dir.0),
            true,
            "web".into(),
            RunConfig::default(),
        );
        let start = std::time::Instant::now();
        loop {
            assert!(start.elapsed().as_secs() < 20, "no stop");
            let session = app.debug.as_mut().unwrap();
            session.poll();
            if session.is_stopped() && !session.frames.is_empty() {
                // Stopped at the first line; the frame maps into the project.
                assert_eq!(
                    session.frames[0].path.as_deref(),
                    Some(dir.0.join("index.php").as_path())
                );
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app.debug.as_mut().unwrap().stop();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    /// A fake DBGp proxy answering one command; returns what it received.
    fn fake_dbgp_proxy() -> (std::net::SocketAddr, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut byte = [0u8; 1];
            while stream.read(&mut byte).unwrap() == 1 && byte[0] != 0 {
                got.push(byte[0]);
            }
            let reply =
                r#"<proxyinit success="1" idekey="team-ada" address="127.0.0.1" port="9003"/>"#;
            stream
                .write_all(format!("{}\0{reply}\0", reply.len()).as_bytes())
                .unwrap();
            String::from_utf8(got).unwrap()
        });
        (address, handle)
    }

    /// PHP Remote Debug with DBGp proxy settings: Debug starts listening and
    /// registers the proxy IDE key (not the session key) with the proxy port.
    #[test]
    fn remote_debug_configuration_registers_its_proxy_ide_key_with_the_proxy() {
        let dir = crate::run_context::tests::ScratchDir::new("php-remote-debug-proxy");
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        let (proxy, received) = fake_dbgp_proxy();
        let mut cfg = RunConfig {
            name: "Remote".into(),
            ..Default::default()
        };
        let mut spec = rustphp_project::configuration_types::ConfigurationSpec::new(
            ConfigurationType::PhpRemoteDebug,
        );
        spec.php.ide_key = "SESSION".into();
        spec.php.proxy_host = proxy.ip().to_string();
        spec.php.proxy_port = proxy.port();
        spec.php.proxy_ide_key = "team-ada".into();
        cfg.type_options = Some(spec);
        assert!(app.launch_php_configuration(&cfg, crate::run_context::RunMode::Debug));
        let port = app.php_debug_listening.expect("listening");
        let command = received.join().unwrap();
        assert_eq!(command, format!("proxyinit -p {port} -k team-ada -m 1"));
        let status = app
            .status
            .as_ref()
            .map(|(message, _)| message.clone())
            .unwrap_or_default();
        assert!(
            status.contains("registered IDE key 'team-ada'") && status.contains("SESSION"),
            "{status}"
        );
        assert_eq!(app.php_debug.launches.len(), 1);
        assert_eq!(app.php_debug.launches[0].key, "SESSION");
        app.toggle_php_listening();
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    /// A deployment server with a web URL is a PHP server: an incoming
    /// connection reporting its name (`PHP_IDE_CONFIG="serverName=staging"`)
    /// routes to it and its deployment mappings map the remote script to the
    /// project file, without any entry in Settings › PHP › Servers.
    #[test]
    fn deployment_server_is_offered_as_php_server_for_incoming_connections() {
        let dir = crate::run_context::tests::ScratchDir::new("php-deploy-server");
        std::fs::create_dir_all(dir.0.join("public")).unwrap();
        std::fs::write(dir.0.join("public/index.php"), "<?php\n").unwrap();
        let mut config = rustphp_deploy::config::DeploymentConfig::default();
        config.upsert_server(
            rustphp_deploy::config::Server::sftp(
                "staging",
                "staging.example.com",
                "deploy",
                "/var/www/app",
            )
            .with_mapping("public", "/htdocs")
            .with_web_url("https://staging.example.com"),
        );
        config.save(&dir.0).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        let settings = app.php_settings_snapshot();
        assert!(
            app.settings_ui.php.project.servers.is_empty(),
            "derived servers are not persisted settings"
        );
        let info = RequestInfo {
            server_name: Some("staging".into()),
            host: None,
            port: None,
            http_host: None,
        };
        let Route::Server(index) = route(
            "file:///var/www/app/htdocs/index.php",
            None,
            &info,
            &[],
            &settings.servers,
            &settings.debug,
        ) else {
            panic!("deployment server not routed: {:?}", settings.servers);
        };
        let server = &settings.servers[index];
        assert_eq!(
            (server.name.as_str(), server.host.as_str(), server.port),
            ("staging", "staging.example.com", 443)
        );
        let mappings =
            incoming_server_mappings(&dir.0, "/var/www/app/htdocs/index.php", &settings, server);
        assert_eq!(
            PathMapper::new(mappings).to_local("file:///var/www/app/htdocs/index.php"),
            Some(dir.0.join("public/index.php"))
        );
        // Host/port of the web URL also identify the server when no serverName is sent.
        let by_host = RequestInfo {
            server_name: None,
            host: Some("staging.example.com".into()),
            port: Some(443),
            http_host: None,
        };
        assert_eq!(
            route(
                "file:///var/www/app/htdocs/index.php",
                None,
                &by_host,
                &[],
                &settings.servers,
                &settings.debug
            ),
            Route::Server(index)
        );
    }

    /// PHP Remote Debug: connections with the configured IDE key get the
    /// configured server's mappings without asking.
    #[test]
    fn remote_debug_configuration_routes_its_ide_key_through_the_server() {
        let Some(php) = php_with_xdebug() else {
            return;
        };
        let dir = crate::run_context::tests::ScratchDir::new("php-remote-debug");
        std::fs::write(dir.0.join("job.php"), "<?php\n$n = 1;\necho $n;\n").unwrap();
        let remote = tempfile::tempdir().unwrap();
        let script = remote.path().join("job.php");
        std::fs::copy(dir.0.join("job.php"), &script).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.settings_ui.php.project.servers.push(PhpServer {
            name: "box".into(),
            host: "box".into(),
            port: 80,
            use_path_mappings: true,
            mappings: vec![(
                "$PROJECT_DIR$".into(),
                remote.path().to_string_lossy().into_owned(),
            )],
            ..Default::default()
        });
        app.breakpoints.toggle(&dir.0.join("job.php"), 3);
        let mut cfg = RunConfig {
            name: "Remote".into(),
            ..Default::default()
        };
        let mut spec = rustphp_project::configuration_types::ConfigurationSpec::new(
            ConfigurationType::PhpRemoteDebug,
        );
        spec.php.server_name = "box".into();
        spec.php.ide_key = "TEAM".into();
        cfg.type_options = Some(spec);
        app.start_php_remote_debug(&cfg);
        let port = app.php_debug_listening.expect("listening");
        let env = debug_environment(
            DebuggerKind::Xdebug3,
            "127.0.0.1",
            port,
            "TEAM",
            xdebug_extension_to_load(&php).as_deref(),
        );
        let mut child = std::process::Command::new(&php)
            .args(&env.php_args)
            .arg(&script)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        loop {
            assert!(start.elapsed().as_secs() < 20, "no stop: {:?}", app.status);
            app.poll_php_debug(&ctx);
            assert!(
                app.php_debug.incoming.is_empty(),
                "the dialog was not needed"
            );
            if let Some(session) = app.debug.as_mut() {
                session.poll();
                if session.is_stopped() && !session.frames.is_empty() {
                    assert_eq!(
                        session.frames[0].path.as_deref(),
                        Some(dir.0.join("job.php").as_path())
                    );
                    assert_eq!(session.frames[0].line, 3);
                    assert!(session.is_php());
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app.debug.as_mut().unwrap().stop();
        let _ = child.wait();
        app.toggle_php_listening();
        assert!(
            app.php_debug.launches.is_empty(),
            "remote debug waits only while listening"
        );
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    /// A scripted DBGp peer connecting to the IDE's listener like Xdebug:
    /// `init` with `fileuri`/`idekey`, `eval` answers for `request_info`
    /// (`PHP_IDE_CONFIG` = `ide_config`, no web request), every run/step
    /// command ends the script. Returns the commands it received.
    fn scripted_engine(
        port: u16,
        fileuri: &str,
        idekey: Option<&str>,
        ide_config: &str,
    ) -> std::thread::JoinHandle<Vec<String>> {
        use std::io::{BufRead, BufReader, Write};
        let fileuri = fileuri.to_string();
        let idekey = idekey.map(str::to_string);
        let ide_config = ide_config.to_string();
        std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(20)))
                .unwrap();
            let idekey = idekey
                .map(|k| format!(r#" idekey="{k}""#))
                .unwrap_or_default();
            let init = format!(
                r#"<init fileuri="{fileuri}" language="PHP" protocol_version="1.0" appid="1"{idekey}><engine version="3.5.3">Xdebug</engine></init>"#
            );
            write!(stream, "{}\0{init}\0", init.len()).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut commands = Vec::new();
            let mut status = "starting";
            loop {
                let mut bytes = Vec::new();
                match reader.read_until(0, &mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let command = String::from_utf8_lossy(&bytes[..bytes.len() - 1]).into_owned();
                let words: Vec<&str> = command.split_whitespace().collect();
                let name = words[0];
                let tid = words
                    .iter()
                    .position(|w| *w == "-i")
                    .map(|i| words[i + 1])
                    .unwrap_or("0");
                let response = match name {
                    "status" => format!(
                        r#"<response command="status" transaction_id="{tid}" status="{status}" reason="ok"/>"#
                    ),
                    "run" | "step_into" | "step_over" | "step_out" | "stop" => {
                        status = "stopped";
                        format!(
                            r#"<response command="{name}" transaction_id="{tid}" status="stopped" reason="ok"/>"#
                        )
                    }
                    "eval" => {
                        // The expression travels base64 encoded after `--`.
                        let code = command
                            .rsplit("-- ")
                            .next()
                            .and_then(rustphp_debug::php::dbgp::base64_decode)
                            .map(|b| String::from_utf8_lossy(&b).into_owned())
                            .unwrap_or_default();
                        let value = if code.contains("PHP_IDE_CONFIG") {
                            ide_config.as_str()
                        } else {
                            ""
                        };
                        let encoded = rustphp_debug::php::dbgp::base64_encode(value.as_bytes());
                        format!(
                            r#"<response command="eval" transaction_id="{tid}"><property type="string" size="{}" encoding="base64"><![CDATA[{encoded}]]></property></response>"#,
                            value.len()
                        )
                    }
                    "breakpoint_set" => format!(
                        r#"<response command="breakpoint_set" transaction_id="{tid}" id="7"/>"#
                    ),
                    "breakpoint_list" => {
                        format!(r#"<response command="breakpoint_list" transaction_id="{tid}"/>"#)
                    }
                    "feature_get" => format!(
                        r#"<response command="feature_get" transaction_id="{tid}" feature_name="breakpoint_types" supported="1">line conditional call return exception</response>"#
                    ),
                    _ => format!(
                        r#"<response command="{name}" transaction_id="{tid}" success="1"/>"#
                    ),
                };
                let _ = write!(stream, "{}\0{response}\0", response.len());
                commands.push(command);
                if status == "stopped" {
                    // Like Xdebug, an ended script closes the connection.
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    break;
                }
            }
            commands
        })
    }

    /// Drives the IDE until the scripted peer finished; returns its commands.
    fn drive_until_finished(
        app: &mut IdeApp,
        engine: std::thread::JoinHandle<Vec<String>>,
    ) -> Vec<String> {
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        while !engine.is_finished() {
            assert!(
                start.elapsed().as_secs() < 20,
                "scripted engine never finished"
            );
            app.poll_php_debug(&ctx);
            if let Some(session) = app.debug.as_mut() {
                session.poll();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        engine.join().unwrap()
    }

    fn resume_commands(commands: &[String]) -> Vec<&str> {
        commands
            .iter()
            .filter_map(|c| c.split_whitespace().next())
            .filter(|name| matches!(*name, "run" | "step_into" | "step_over" | "step_out"))
            .collect()
    }

    /// "Ignore external connections through unregistered server
    /// configurations": an unknown web connection is dropped without the
    /// Incoming Connection dialog; otherwise the dialog is offered.
    #[test]
    fn ignore_unregistered_setting_drops_unknown_connections() {
        let dir = crate::run_context::tests::ScratchDir::new("php-ignore");
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.settings_ui.php.project.debug.ignore_unregistered = true;
        let port = app.ensure_php_listening().unwrap();
        let engine = scripted_engine(port, "file:///srv/app/index.php", None, "serverName=web");
        let commands = drive_until_finished(&mut app, engine);
        assert!(app.php_debug.incoming.is_empty());
        assert!(app.debug.is_none());
        assert!(resume_commands(&commands).is_empty(), "{commands:?}");

        app.settings_ui.php.project.debug.ignore_unregistered = false;
        let engine = scripted_engine(port, "file:///srv/app/index.php", None, "serverName=web");
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        while app.php_debug.incoming.is_empty() {
            assert!(start.elapsed().as_secs() < 20, "no incoming dialog");
            app.poll_php_debug(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let form = &app.php_debug.incoming[0];
        assert_eq!(form.info.server_name.as_deref(), Some("web"));
        assert_eq!(form.name, "web");
        assert_eq!(form.remote_root, "/srv/app");
        app.php_debug.incoming.clear();
        drop(engine);
        app.toggle_php_listening();
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    /// "Break at first line", "Force break … when no path mapping specified"
    /// and "… when a script is outside the project" decide whether a local
    /// script starts with `step_into` or `run`.
    #[test]
    fn first_line_settings_pick_step_into_or_run() {
        let dir = crate::run_context::tests::ScratchDir::new("php-first-line");
        let inside = dir.0.join("inside.php");
        std::fs::write(&inside, "<?php echo 1;\n").unwrap();
        let outside_dir = tempfile::tempdir().unwrap();
        let outside = outside_dir.path().join("outside.php");
        std::fs::write(&outside, "<?php echo 2;\n").unwrap();
        let uri = |p: &Path| rustphp_debug::php::mapping::path_to_uri(&p.to_string_lossy());
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        let port = app.ensure_php_listening().unwrap();
        let run = |app: &mut IdeApp, script: &Path| {
            let engine = scripted_engine(port, &uri(script), None, "");
            let commands = drive_until_finished(app, engine);
            resume_commands(&commands)
                .first()
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        // Defaults: force options on, break at first line off.
        assert_eq!(run(&mut app, &inside), "run");
        assert_eq!(run(&mut app, &outside), "step_into");
        app.settings_ui
            .php
            .project
            .debug
            .force_break_outside_project = false;
        app.settings_ui.php.project.debug.force_break_no_mapping = false;
        assert_eq!(run(&mut app, &outside), "run");
        app.settings_ui.php.project.debug.break_at_first_line = true;
        assert_eq!(run(&mut app, &inside), "step_into");
        app.toggle_php_listening();
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    /// "Resolve breakpoints if unavailable on current line" is negotiated as
    /// the engine's `resolved_breakpoints` feature; "Notify if debug session
    /// was finished without being paused" reports a session that ended
    /// without a stop.
    #[test]
    fn resolve_and_notify_settings_reach_the_engine_and_status() {
        let dir = crate::run_context::tests::ScratchDir::new("php-resolve-notify");
        let script = dir.0.join("run.php");
        std::fs::write(&script, "<?php echo 1;\n").unwrap();
        let uri = rustphp_debug::php::mapping::path_to_uri(&script.to_string_lossy());
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.settings_ui.php.project.debug.resolve_breakpoints = false;
        app.settings_ui.php.project.debug.notify_not_paused = false;
        let port = app.ensure_php_listening().unwrap();
        let feature = |commands: &[String]| {
            commands
                .iter()
                .find(|c| c.starts_with("feature_set") && c.contains("-n resolved_breakpoints"))
                .cloned()
                .unwrap_or_default()
        };
        let commands = drive_until_finished(&mut app, scripted_engine(port, &uri, None, ""));
        assert!(feature(&commands).ends_with("-v 0"), "{commands:?}");
        let ctx = egui::Context::default();
        let settle = |app: &mut IdeApp| {
            for _ in 0..30 {
                app.poll_php_debug(&ctx);
                if let Some(session) = app.debug.as_mut() {
                    session.poll();
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        settle(&mut app);
        assert!(
            !app.status
                .as_ref()
                .is_some_and(|(m, _)| m.contains("without being paused")),
            "{:?}",
            app.status
        );
        assert!(
            app.php_debug.sessions.is_empty(),
            "the ended session is retired"
        );

        app.settings_ui.php.project.debug.resolve_breakpoints = true;
        app.settings_ui.php.project.debug.notify_not_paused = true;
        let commands = drive_until_finished(&mut app, scripted_engine(port, &uri, None, ""));
        assert!(feature(&commands).ends_with("-v 1"), "{commands:?}");
        settle(&mut app);
        assert!(
            app.status
                .as_ref()
                .is_some_and(|(m, _)| m.contains("without being paused")),
            "{:?}",
            app.status
        );
        app.toggle_php_listening();
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    /// A real `php -S` web request with Xdebug: `PHP_IDE_CONFIG
    /// serverName=web` matches the configured server, its path mappings turn
    /// the document root into the project and the breakpoint in the project
    /// file stops the request.
    #[test]
    fn php_web_server_request_matches_the_server_by_name_and_maps_paths() {
        let Some(php) = php_with_xdebug() else {
            return;
        };
        let dir = crate::run_context::tests::ScratchDir::new("php-server-match");
        let local = dir.0.join("index.php");
        let source = "<?php\n$greeting = 'hi';\n$answer = strlen($greeting) + 40;\necho $answer;\n";
        std::fs::write(&local, source).unwrap();
        let docroot = tempfile::tempdir().unwrap();
        std::fs::write(docroot.path().join("index.php"), source).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.settings_ui.php.project.debug.break_at_first_line = false;
        app.settings_ui.php.project.servers.push(PhpServer {
            name: "web".into(),
            host: "127.0.0.1".into(),
            port: 0,
            use_path_mappings: true,
            mappings: vec![(
                rustphp_project::php::project_settings::PROJECT_DIR_MACRO.into(),
                docroot.path().to_string_lossy().into_owned(),
            )],
            ..Default::default()
        });
        app.breakpoints.toggle(&local, 3);
        let port = app.ensure_php_listening().unwrap();
        let web_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut args: Vec<String> = Vec::new();
        if let Some(extension) = xdebug_extension_to_load(&php) {
            args.push(format!("-dzend_extension={extension}"));
        }
        args.extend([
            "-dxdebug.mode=debug".into(),
            "-dxdebug.start_with_request=trigger".into(),
            "-dxdebug.client_host=127.0.0.1".into(),
            format!("-dxdebug.client_port={port}"),
            "-S".into(),
            format!("127.0.0.1:{web_port}"),
            "-t".into(),
            docroot.path().to_string_lossy().into_owned(),
        ]);
        let mut server = std::process::Command::new(&php)
            .args(&args)
            .env("PHP_IDE_CONFIG", "serverName=web")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", web_port)).is_err() {
            assert!(start.elapsed().as_secs() < 20, "php -S did not start");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // The request blocks while the session is paused: send it aside.
        let request = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", web_port)).unwrap();
            write!(
                stream,
                "GET /index.php?XDEBUG_TRIGGER=1 HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n"
            )
            .unwrap();
            let mut body = String::new();
            let _ = stream.read_to_string(&mut body);
            body
        });
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        loop {
            assert!(
                start.elapsed().as_secs() < 30,
                "no stop: status {:?}, incoming {}",
                app.status,
                app.php_debug.incoming.len()
            );
            app.poll_php_debug(&ctx);
            if let Some(session) = app.debug.as_mut() {
                session.poll();
                if session.is_stopped() && !session.frames.is_empty() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let session = app.debug.as_mut().unwrap();
        assert_eq!(session.config.name, "web");
        assert_eq!(session.frames[0].line, 3);
        assert_eq!(session.frames[0].path.as_deref(), Some(local.as_path()));
        assert!(
            app.php_debug.incoming.is_empty(),
            "no dialog for a known server"
        );
        session.continue_();
        let body = request.join().unwrap();
        assert!(body.ends_with("42"), "{body:?}");
        app.toggle_php_listening();
        let _ = server.kill();
        let _ = server.wait();
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    /// `RUSTPHP_DOCKER_TESTS=1` with an image that has Xdebug enabled
    /// (`RUSTPHP_XDEBUG_IMAGE`, default `rustphp-xdebug:8.3` built from
    /// `php:8.3-cli` + `pecl install xdebug`): Debug of a PHP Script through
    /// the Docker interpreter reaches the listener on `host.docker.internal`
    /// and stops at the breakpoint with the container path mapped back.
    #[test]
    fn docker_debug_php_script_stops_at_a_mapped_breakpoint() {
        use rustphp_project::php::{
            project_store_path, DockerTarget, PhpInterpreter, PhpInterpreterList, PhpTarget,
        };
        if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
            return;
        }
        let image = std::env::var("RUSTPHP_XDEBUG_IMAGE")
            .unwrap_or_else(|_| "rustphp-xdebug:8.3".to_string());
        let present = std::process::Command::new("docker")
            .args(["image", "inspect", &image])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !present {
            eprintln!("SKIP Docker Xdebug: image {image} is not available");
            return;
        }
        // A snap Docker cannot bind-mount /tmp: a mountable scratch project.
        let dir = super::acceptance_tests::Scratch::new("php-docker-debug");
        let script = dir.0.join("calc.php");
        std::fs::write(
            &script,
            "<?php\nfunction add($a, $b) {\n    $sum = $a + $b;\n    return $sum;\n}\necho add(2, 3), \"\\n\";\n",
        )
        .unwrap();
        let name = "Docker Xdebug";
        PhpInterpreterList {
            interpreters: vec![PhpInterpreter::remote(
                name,
                PhpTarget::Docker(DockerTarget {
                    image,
                    ..Default::default()
                }),
                "php",
            )],
        }
        .save(&project_store_path(&dir.0))
        .unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&dir.0);
        app.settings_ui.php.ensure_loaded(Some(&dir.0));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.settings_ui.php.project.debug.accept_external = true;
        app.breakpoints.toggle(&script, 4);
        let mut cfg = rustphp_run::php::script_config(&script);
        cfg.type_options.as_mut().unwrap().php.interpreter_id = name.into();
        assert!(app.launch_php_debug(&cfg));
        assert!(app.php_debug.is_listening(), "{:?}", app.status);
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        let mut requested = false;
        loop {
            assert!(
                start.elapsed().as_secs() < 120,
                "no stop: status {:?}, debug {:?}, run output {:?}",
                app.status,
                app.debug.as_ref().map(|d| d.state.clone()),
                app.run_panel
                    .sessions
                    .iter()
                    .map(|s| (s.command_line.clone(), s.console.text()))
                    .collect::<Vec<_>>()
            );
            app.poll_php_debug(&ctx);
            for session in &mut app.run_panel.sessions {
                session.poll();
            }
            if let Some(session) = app.debug.as_mut() {
                session.poll();
                if session.is_stopped() && !session.frames.is_empty() && !session.scopes.is_empty()
                {
                    let reference = session.scopes[0].variables_reference;
                    if !requested {
                        session.request_variables(reference);
                        requested = true;
                    }
                    if let Some(vars) = session.variables.get(&reference) {
                        assert!(
                            vars.iter().any(|v| v.name == "$sum" && v.value == "5"),
                            "{vars:?}"
                        );
                        break;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let session = app.debug.as_mut().unwrap();
        assert_eq!(session.frames[0].name, "add");
        assert_eq!(session.frames[0].line, 4);
        assert_eq!(
            session.frames[0].path.as_deref(),
            Some(script.as_path()),
            "container path mapped back to the project"
        );
        session.stop();
        app.toggle_php_listening();
        for session in &mut app.run_panel.sessions {
            session.stop();
        }
        let _ = std::fs::remove_dir_all(&dir.0);
    }
}

#[cfg(test)]
#[path = "php_debug_mapping_tests.rs"]
mod mapping_tests;

#[cfg(test)]
#[path = "php_debug_acceptance_tests.rs"]
mod acceptance_tests;

#[path = "php_debug_launch.rs"]
mod debug_launch;

impl IdeApp {
    fn finish_php_debug_registration(&mut self, key: &str) {
        if !self.php_debug_workflow_queued(key) {
            self.php_debug
                .launches
                .retain(|launch| launch.key != key || launch.run_session.is_some());
            self.retire_unused_php_debug_listener();
        }
    }
    pub(super) fn php_debug_process_started(&mut self, cfg: &RunConfig, id: u64, succeeded: bool) {
        let Some(key) = cfg.env.get("RUSTPHP_DEBUG_KEY") else {
            return;
        };
        if succeeded {
            if let Some(launch) = self
                .php_debug
                .launches
                .iter_mut()
                .find(|launch| &launch.key == key)
            {
                launch.run_session = Some(id);
            }
        } else {
            self.php_debug.launches.retain(|launch| &launch.key != key);
        }
        self.retire_unused_php_debug_listener();
    }
    pub(super) fn retire_unused_php_debug_listener(&mut self) {
        if self.php_debug.auto_listener
            && self.php_debug.launches.is_empty()
            && self.php_debug.sessions.is_empty()
        {
            self.php_debug.auto_listener = false;
            self.php_debug.listener = None;
            self.php_debug.zend = None;
            self.php_debug_listening = None;
        }
    }
}

#[cfg(test)]
mod registration_lifecycle_tests {
    use super::*;
    fn registered() -> (IdeApp, RunConfig) {
        let mut app = IdeApp::new(Settings::default(), None);
        let mut cfg = RunConfig::default();
        cfg.env
            .insert("RUSTPHP_DEBUG_KEY".into(), "RUSTPHP-owned".into());
        app.php_debug.auto_listener = true;
        app.php_debug_listening = Some(9003);
        app.php_debug.launches.push(PhpLaunch {
            key: "RUSTPHP-owned".into(),
            name: "owned".into(),
            config: cfg.clone(),
            mappings: Vec::new(),
            run_session: None,
            test_run: false,
            connections: 0,
        });
        (app, cfg)
    }
    #[test]
    fn save_or_binding_refusal_retires_unowned_registration_and_auto_listener() {
        let (mut app, _) = registered();
        app.finish_php_debug_registration("RUSTPHP-owned");
        assert!(app.php_debug.launches.is_empty());
        assert!(!app.php_debug.auto_listener);
        assert!(app.php_debug_listening.is_none());
    }
    #[test]
    fn actual_spawn_notification_supplies_identity_and_failed_spawn_retires_it() {
        let (mut app, cfg) = registered();
        app.next_session_id = 7;
        app.php_debug_process_started(&cfg, 4321, true);
        app.finish_php_debug_registration("RUSTPHP-owned");
        assert_eq!(app.php_debug.launches[0].run_session, Some(4321));
        app.php_debug_process_started(&cfg, 4321, false);
        assert!(app.php_debug.launches.is_empty());
        assert!(app.php_debug_listening.is_none());
    }
    #[test]
    fn failed_owned_launch_does_not_stop_manually_owned_listener() {
        let (mut app, cfg) = registered();
        app.php_debug.auto_listener = false;
        app.php_debug_process_started(&cfg, 9, false);
        assert_eq!(app.php_debug_listening, Some(9003));
    }
}
