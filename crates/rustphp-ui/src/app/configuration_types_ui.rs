//! Genuine launch dispatch for typed configuration intents that are not a
//! single ordinary subprocess: compound graphs, HTTP and DAP attachments.
use super::*;
use rustphp_project::configuration_types::{ConfigurationSpec, ConfigurationType};

/// A PHP Web Page + browser DAP pair shares one browser launch. The PHP
/// listener must be ready before js-debug navigates to the Xdebug trigger URL.
fn php_browser_debug_launch(
    members: &[RunConfig],
    root: &Path,
) -> Result<Option<RunConfig>, String> {
    if members.len() != 2 {
        return Ok(None);
    }
    let web = members.iter().find(|cfg| {
        cfg.type_options
            .as_ref()
            .is_some_and(|spec| spec.kind == ConfigurationType::PhpWebPage)
    });
    let browser = members.iter().find(|cfg| {
        cfg.type_options
            .as_ref()
            .is_some_and(|spec| spec.kind == ConfigurationType::JavaScriptDebug)
    });
    let (Some(web), Some(browser)) = (web, browser) else {
        return Ok(None);
    };
    let url = rustphp_run::php::web_page_url(web.type_options.as_ref().unwrap(), true)?;
    let mut browser = browser.clone();
    let spec = browser.type_options.as_mut().unwrap();
    if spec.debug_request != "launch" {
        return Err(
            "PHP + browser debugging requires a JavaScript DAP launch configuration".into(),
        );
    }
    let options = spec
        .debug_options
        .as_object_mut()
        .ok_or("DAP options must be a JSON object")?;
    match options.get("type").and_then(serde_json::Value::as_str) {
        Some("pwa-node") => {
            options.remove("program");
            options.remove("runtimeExecutable");
            options.remove("skipFiles");
            options.insert("type".into(), serde_json::json!("pwa-chrome"));
        }
        Some("pwa-chrome" | "pwa-msedge") => {}
        _ => {
            return Err(
                "PHP + browser debugging requires a Chrome or Edge js-debug DAP launch".into(),
            )
        }
    }
    options.insert("url".into(), serde_json::json!(url));
    options
        .entry("webRoot")
        .or_insert_with(|| serde_json::json!(web_root(web.type_options.as_ref().unwrap(), root)));
    Ok(Some(browser))
}

/// The directory the server's URL root serves, which js-debug needs to map
/// bundled scripts (and their source maps' relative sources) to files: the
/// configuration's document root, else `public/` of a front-controller
/// project (Laravel, Symfony), else the project root.
fn web_root(web: &ConfigurationSpec, root: &Path) -> PathBuf {
    let document_root = web.php.document_root.trim();
    if !document_root.is_empty() {
        let path = Path::new(document_root);
        return if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
    }
    if root.join("public/index.php").is_file() {
        return root.join("public");
    }
    root.to_path_buf()
}

impl IdeApp {
    /// Returns true after consuming a special intent. Ordinary factories are
    /// lowered by launch_now and retain the existing run/test/debug pipelines.
    pub(super) fn launch_configuration_type(
        &mut self,
        cfg: &RunConfig,
        mode: crate::run_context::RunMode,
    ) -> bool {
        if self.project_safe_mode() {
            self.set_status("Trust the project before starting configurations");
            return true;
        }
        let Some(spec) = cfg.type_options.as_ref() else {
            return false;
        };
        let builtin = match spec.kind {
            ConfigurationType::Docker
            | ConfigurationType::DockerCompose
            | ConfigurationType::DockerImage => Some("docker"),
            ConfigurationType::Jupyter => Some("jupyter"),
            _ => None,
        };
        if builtin.is_some_and(|id| !self.builtin_plugin_enabled(id)) {
            self.set_status("This configuration's bundled capability is disabled in Plugins");
            return true;
        }
        if let Err(error) = spec.validate() {
            self.set_status(error);
            return true;
        }
        if self.launch_php_configuration(cfg, mode) {
            return true;
        }
        match spec.kind {
            ConfigurationType::Compound => {
                let configs = self
                    .project
                    .as_ref()
                    .map(|project| project.run_configs.configs.clone())
                    .unwrap_or_default();
                match rustphp_project::configuration_types::compound_members(&cfg.name, &configs) {
                    Ok(members) => {
                        let members = members.into_iter().cloned().collect::<Vec<_>>();
                        if mode == crate::run_context::RunMode::Debug {
                            match php_browser_debug_launch(&members, &self.project_root()) {
                                Ok(Some(browser)) => {
                                    if self.ensure_php_listening().is_some() {
                                        self.start_configuration_adapter(browser);
                                    }
                                    return true;
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    self.set_status(error);
                                    return true;
                                }
                            }
                        }
                        for member in members {
                            self.launch_config(member, mode);
                        }
                    }
                    Err(error) => self.set_status(error),
                }
                true
            }
            ConfigurationType::HttpRequest => {
                let cfg = self.launch_cfg(cfg);
                let root = self
                    .project
                    .as_ref()
                    .map(|p| p.root.clone())
                    .unwrap_or_default();
                let base = cfg
                    .working_dir
                    .as_ref()
                    .map(|path| {
                        if path.is_absolute() {
                            path.clone()
                        } else {
                            root.join(path)
                        }
                    })
                    .unwrap_or_else(|| root.clone());
                let target = cfg
                    .type_options
                    .as_ref()
                    .map(|spec| spec.target.clone())
                    .unwrap_or_default();
                let path = if Path::new(&target).is_absolute() {
                    PathBuf::from(&target)
                } else {
                    base.join(&target)
                };
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        if let Err(error) = self.run_http_configuration(
                            &cfg,
                            &path,
                            &text,
                            spec.request_line,
                            &root,
                        ) {
                            self.set_status(error);
                        }
                    }
                    Err(error) => self.set_status(format!("Cannot open HTTP request: {error}")),
                }
                true
            }
            ConfigurationType::AttachProcess
            | ConfigurationType::PythonDebugServer
            | ConfigurationType::JavaScriptDebug => {
                self.start_configuration_adapter(cfg.clone());
                true
            }
            _ => false,
        }
    }
    pub(super) fn attach_run_process(&mut self, pid: u32, interpreter: Option<PathBuf>) {
        let project_safe_mode = self.project_safe_mode();
        if project_safe_mode {
            self.set_status("Trust the project before attaching a debugger");
            return;
        }
        let mut spec = ConfigurationSpec::new(ConfigurationType::AttachProcess);
        spec.process_id = pid;
        let cfg = RunConfig {
            name: format!("Attach to process {pid}"),
            type_options: Some(spec),
            interpreter,
            ..Default::default()
        };
        self.start_configuration_adapter(cfg);
    }
    fn start_configuration_adapter(&mut self, mut cfg: RunConfig) {
        let Some(spec) = cfg.type_options.clone() else {
            return;
        };
        if let Err(error) = spec.validate() {
            self.set_status(error);
            return;
        }
        if !self.save_all() {
            return;
        }
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_default();
        if spec.debug_options["subProcessId"].as_u64().is_some() {
            let owner = self
                .debug
                .iter()
                .chain(self.debug_sessions.iter().map(|(session, _)| session))
                .find(|session| {
                    session.is_active()
                        && session
                            .protocol
                            .endpoint
                            .as_ref()
                            .is_some_and(|(host, port, _)| host == &spec.host && *port == spec.port)
                });
            let attached = owner.map(|owner| {
                owner.attach_subprocess(&serde_json::json!({
                    "connect":{"host":spec.host,"port":spec.port},
                    "subProcessId":spec.debug_options["subProcessId"], "name":cfg.name
                }))
            });
            if let Some(result) = attached {
                match result {
                    Ok(mut session) => {
                        session.id = self.next_session_id;
                        self.next_session_id += 1;
                        session.config = cfg;
                        self.retain_debug_session();
                        self.debug = Some(session);
                        self.bottom = Some(BottomTool::Debug);
                    }
                    Err(error) => self.set_status(format!("Cannot reconnect subprocess: {error}")),
                }
                return;
            }
        }
        let setup = self.debug_launch_setup();
        let direct_pydevd = spec.kind == ConfigurationType::PythonDebugServer
            && spec.listen
            && (spec.pydevd || spec.pydevd_legacy);
        let local_adapter =
            !direct_pydevd && (spec.kind != ConfigurationType::PythonDebugServer || spec.listen);
        let (host, port) = if local_adapter {
            match std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|listener| listener.local_addr())
            {
                Ok(address) => ("127.0.0.1".to_string(), address.port()),
                Err(error) => {
                    self.set_status(format!("Cannot reserve adapter port: {error}"));
                    return;
                }
            }
        } else {
            (spec.host.clone(), spec.port)
        };
        if local_adapter {
            let mut adapter = cfg.clone();
            adapter.type_options = None;
            adapter.name = format!("{} adapter", cfg.name);
            adapter.parameters.clear();
            adapter.run_with_console = false;
            adapter.kind = if spec.kind == ConfigurationType::JavaScriptDebug {
                RunConfigKind::Program {
                    program: spec.executable.clone(),
                    args: spec
                        .adapter_arguments
                        .iter()
                        .map(|arg| {
                            arg.replace("$Port$", &port.to_string())
                                .replace("$Host$", &host)
                        })
                        .collect(),
                }
            } else {
                adapter.parameters = crate::run_anything::quote_args(&[
                    "--host".into(),
                    host.clone(),
                    "--port".into(),
                    port.to_string(),
                ]);
                RunConfigKind::PythonModule {
                    module: "debugpy.adapter".into(),
                }
            };
            let interpreter = self
                .project
                .as_ref()
                .and_then(|project| project.interpreter.as_ref());
            let id = self.next_session_id;
            self.next_session_id += 1;
            let session = RunSession::spawn(id, &adapter, interpreter, &root);
            if let rustphp_run::SessionStatus::Failed(error) = &session.status {
                self.set_status(format!("Cannot start debug adapter: {error}"));
                return;
            }
            self.run_panel.add_session(session);
        }
        if cfg.working_dir.is_none() {
            cfg.working_dir = Some(root);
        }
        let adapter_id = if spec.kind == ConfigurationType::JavaScriptDebug {
            "javascript"
        } else {
            "debugpy"
        };
        self.retain_debug_session();
        let attached = if spec.pydevd_legacy {
            rustphp_debug::DebugSession::listen_pydevd_legacy(
                &host,
                port,
                setup.options,
                setup.breakpoints,
            )
        } else if direct_pydevd {
            rustphp_debug::DebugSession::listen_pydevd(
                &host,
                port,
                setup.options,
                setup.breakpoints,
            )
        } else {
            rustphp_debug::DebugSession::attach_adapter(
                &host,
                port,
                setup.options,
                setup.breakpoints,
                adapter_id,
            )
        };
        match attached {
            Ok(mut session) => {
                session.id = self.next_session_id;
                self.next_session_id += 1;
                session.name = cfg.name.clone();
                session.config = cfg;
                session.exceptions = setup.exceptions;
                session.muted = setup.muted;
                self.debug = Some(session);
                self.debug_panel = DebugPanel::default();
                self.bottom = Some(BottomTool::Debug);
            }
            Err(error) => self.set_status(format!("Cannot connect debug adapter: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> Vec<RunConfig> {
        let mut web = ConfigurationSpec::new(ConfigurationType::PhpWebPage);
        web.target = "/cart?item=7".into();
        web.php.ide_key = "SHOP".into();
        let mut browser = ConfigurationSpec::new(ConfigurationType::JavaScriptDebug);
        browser.executable = "node".into();
        browser.adapter_arguments = vec!["dapDebugServer.js".into(), "$Port$".into()];
        vec![
            RunConfig {
                name: "browser".into(),
                type_options: Some(browser),
                ..Default::default()
            },
            RunConfig {
                name: "web".into(),
                type_options: Some(web),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn php_browser_compound_launches_one_browser_with_php_trigger() {
        let members = pair();
        let browser = php_browser_debug_launch(&members, Path::new("/shop"))
            .unwrap()
            .unwrap();
        let options = &browser.type_options.as_ref().unwrap().debug_options;
        let web = members[1].type_options.as_ref().unwrap();
        assert_eq!(options["type"], "pwa-chrome");
        assert_eq!(
            options["url"],
            rustphp_run::php::web_page_url(web, true).unwrap()
        );
        assert!(options["url"]
            .as_str()
            .unwrap()
            .contains("XDEBUG_SESSION_START=SHOP"));
        assert_eq!(options["webRoot"], "/shop");
        assert_eq!(
            members[0].type_options.as_ref().unwrap().debug_options["type"],
            "pwa-node"
        );
    }

    #[test]
    fn php_browser_compound_maps_the_web_root_to_the_served_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("public")).unwrap();
        std::fs::write(dir.path().join("public/index.php"), "<?php\n").unwrap();
        let members = pair();
        let browser = php_browser_debug_launch(&members, dir.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            browser.type_options.as_ref().unwrap().debug_options["webRoot"],
            serde_json::json!(dir.path().join("public"))
        );
        let mut members = pair();
        members[1].type_options.as_mut().unwrap().php.document_root = "web".into();
        let browser = php_browser_debug_launch(&members, dir.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            browser.type_options.as_ref().unwrap().debug_options["webRoot"],
            serde_json::json!(dir.path().join("web"))
        );
    }

    #[test]
    fn php_browser_compound_preserves_explicit_browser_settings_and_rejects_attach() {
        let mut members = pair();
        let spec = members[0].type_options.as_mut().unwrap();
        spec.debug_options = serde_json::json!({"type":"pwa-msedge","userDataDir":"/private-profile","webRoot":"/custom","url":"http://old"});
        let browser = php_browser_debug_launch(&members, Path::new("/shop"))
            .unwrap()
            .unwrap();
        let options = &browser.type_options.as_ref().unwrap().debug_options;
        assert_eq!(options["type"], "pwa-msedge");
        assert_eq!(options["userDataDir"], "/private-profile");
        assert_eq!(options["webRoot"], "/custom");
        assert_ne!(options["url"], "http://old");
        members[0].type_options.as_mut().unwrap().debug_request = "attach".into();
        assert!(php_browser_debug_launch(&members, Path::new("/shop")).is_err());
        members[0].type_options.as_mut().unwrap().debug_request = "launch".into();
        members[1].type_options.as_mut().unwrap().kind = ConfigurationType::PhpRemoteDebug;
        assert!(php_browser_debug_launch(&members, Path::new("/shop"))
            .unwrap()
            .is_none());
    }
}
