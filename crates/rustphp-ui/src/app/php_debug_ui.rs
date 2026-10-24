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
use rustphp_debug::php::launch::{
    debug_environment, xdebug_extension_to_load, DebuggerKind, INSTALL_XDEBUG_HINT,
};
use rustphp_debug::php::routing::{break_at_first_line, route, suggested_remote_root, Route};
use rustphp_debug::php::{
    request_info, start_bridge, DbgpBackend, DbgpConnection, DbgpOptions, PathMapper, RequestInfo,
    XdebugListener,
};
use rustphp_project::configuration_types::ConfigurationType;
use rustphp_project::php::remote::PathMapping;
use rustphp_project::php::{PhpProjectSettings, PhpServer};

/// A debug launch waiting for its engine to connect.
struct PhpLaunch {
    key: String,
    name: String,
    config: RunConfig,
    mappings: Vec<PathMapping>,
    run_session: u64,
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
    launches: Vec<PhpLaunch>,
    incoming: Vec<IncomingForm>,
    /// PHP debug sessions: `(session id, has paused)`.
    sessions: Vec<(u64, bool)>,
    next_key: u64,
}

impl PhpDebugState {
    pub(super) fn is_listening(&self) -> bool {
        self.listener.is_some()
    }
}

impl IdeApp {
    fn php_settings_snapshot(&mut self) -> PhpProjectSettings {
        let root = self.project.as_ref().map(|p| p.root.clone());
        self.settings_ui.php.ensure_loaded(root.as_deref());
        self.settings_ui.php.project.clone()
    }

    /// Toolbar toggle "Start / Stop Listening for PHP Debug Connections".
    pub(super) fn toggle_php_listening(&mut self) {
        if self.php_debug.listener.take().is_some() {
            self.php_debug_listening = None;
            self.set_status(tr_static("Stopped listening for PHP debug connections"));
        } else if let Some(port) = self.ensure_php_listening() {
            self.set_status(format!(
                "{} ({port})",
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
        let mut accepted = Vec::new();
        if let Some(listener) = &self.php_debug.listener {
            while let Some(incoming) = listener.try_next() {
                accepted.push(incoming.connection);
            }
        }
        for connection in accepted {
            self.route_php_connection(connection);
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
        self.php_debug.launches.retain(|launch| {
            let alive = running.contains(&launch.run_session);
            if !alive && launch.connections == 0 {
                missing.push(launch.name.clone());
            }
            alive
        });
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
                    .map(|r| server.path_mappings(r))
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
                    ..RunConfig::default()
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
                    ..RunConfig::default()
                };
                self.start_php_session(connection, Vec::new(), first, name, config);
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
        mut config: RunConfig,
    ) {
        let settings = self.settings_ui.php.project.debug.clone();
        let options = DbgpOptions {
            break_at_first_line: first_line,
            resolve_breakpoints: settings.resolve_breakpoints,
            ..Default::default()
        };
        let backend = match DbgpBackend::new(connection, PathMapper::new(mappings), options) {
            Ok(backend) => backend,
            Err(error) => {
                self.set_status(format!("PHP debug connection failed: {error}"));
                return;
            }
        };
        let port = match start_bridge(Box::new(backend), name.clone()) {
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
        let Some(port) = self.ensure_php_listening() else {
            return true;
        };
        self.php_debug.next_key += 1;
        let key = format!("RUSTPHP-{}-{}", std::process::id(), self.php_debug.next_key);
        let mut debug_cfg = cfg.clone();
        let php = cfg
            .type_options
            .as_ref()
            .and_then(|spec| rustphp_run::php::select_runtime(spec, &self.php_registry()).ok())
            .as_ref()
            .and_then(rustphp_run::php::local_php)
            .map(|(php, _)| php)
            .unwrap_or_else(|| PathBuf::from("php"));
        let load = xdebug_extension_to_load(&php);
        let environment = debug_environment(
            DebuggerKind::Xdebug3,
            "127.0.0.1",
            port,
            &key,
            load.as_deref(),
        );
        if let Some(spec) = debug_cfg.type_options.as_mut() {
            spec.php.use_xdebug = false;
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
        let run_session = self.next_session_id;
        self.php_debug.launches.push(PhpLaunch {
            key,
            name: cfg.name.clone(),
            config: cfg.clone(),
            mappings: Vec::new(),
            run_session,
            connections: 0,
        });
        self.launch_after_workflow(debug_cfg, crate::run_context::RunMode::Run, None);
        true
    }

    /// Debug for a PHP Web Page / HTTP Request: make sure the IDE listens
    /// (the URL carries `XDEBUG_SESSION_START`).
    pub(super) fn prepare_php_web_debug(&mut self) -> Option<u16> {
        self.ensure_php_listening()
    }

    /// "Incoming Connection From Xdebug".
    pub(super) fn php_incoming_dialog(&mut self, ctx: &egui::Context) {
        if self.php_debug.incoming.is_empty() {
            return;
        }
        let servers = self.settings_ui.php.project.servers.clone();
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
                    ui.label(format!("PHP_IDE_CONFIG serverName: {name}"));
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
        let first = self.settings_ui.php.project.debug.break_at_first_line;
        let config = RunConfig {
            name: server.name.clone(),
            ..RunConfig::default()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn php_with_xdebug() -> Option<PathBuf> {
        let php = which::which("php").ok()?;
        rustphp_debug::php::launch::xdebug_available(&php).then_some(php)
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
        let mut cfg = rustphp_run::php::script_config(&script);
        cfg.type_options.as_mut().unwrap().executable = php;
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
}
