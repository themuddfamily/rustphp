//! Native debug launch selection and Composer transport binding.
use super::*;
use rustphp_project::php::{model::DebuggerKind, PhpInterpreter};

impl IdeApp {
    pub(in crate::app) fn php_debugger_kind(
        &mut self,
        interpreter: Option<&PhpInterpreter>,
    ) -> DebuggerKind {
        let root = self.project_root();
        self.settings_ui.php.ensure_loaded(Some(&root));
        DebuggerKind::select(
            interpreter.and_then(|interpreter| interpreter.debugger_kind),
            interpreter.and_then(|interpreter| self.settings_ui.php.probe_for(&root, interpreter)),
        )
    }
    pub(in crate::app) fn php_debug_port(&mut self, kind: DebuggerKind) -> Option<u16> {
        if kind == DebuggerKind::ZendDebugger {
            if self.php_debug.zend.is_none() {
                let settings = self.php_settings_snapshot().debug;
                if settings.zend_port == 0 {
                    self.set_status("Enable the Zend Debugger listener in Settings › PHP › Debug");
                    return None;
                }
                match rustphp_debug::php::zend::ZendListener::bind(
                    settings.zend_port,
                    !settings.accept_external,
                ) {
                    Ok(listener) => self.php_debug.zend = Some(listener),
                    Err(error) => {
                        self.set_status(format!("Cannot start Zend Debugger listener: {error}"));
                        return None;
                    }
                }
            }
            let port = self.php_debug.zend.as_ref().map(|listener| listener.port());
            self.php_debug_listening = port;
            port
        } else {
            self.ensure_php_listening()
        }
    }
    pub(super) fn composer_debug_target(
        &self,
        cfg: &RunConfig,
    ) -> Result<(PhpInterpreter, Option<PathBuf>), String> {
        use rustphp_packages::composer::{ComposerChoice, ComposerSettings};
        let root = self.project_root();
        let settings = ComposerSettings::load(&root);
        let registry = self.php_registry();
        // This legacy field is an executable path, never an interpreter name.
        let explicit = if let Some(path) = cfg
            .interpreter
            .as_deref()
            .filter(|path| !path.as_os_str().is_empty())
        {
            let resolved = if path.is_absolute() || path.components().count() > 1 {
                let path = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    root.join(path)
                };
                if !path.is_file() {
                    return Err(format!(
                        "Explicit Composer PHP executable does not exist: {}",
                        path.display()
                    ));
                }
                path
            } else {
                which::which(path).map_err(|_| {
                    format!(
                        "Explicit Composer PHP executable was not found: {}",
                        path.display()
                    )
                })?
            };
            let matches: Vec<_> = registry
                .interpreters
                .interpreters
                .iter()
                .filter(|interpreter| {
                    !interpreter.target.is_remote()
                        && which::which(&interpreter.php)
                            .ok()
                            .and_then(|path| path.canonicalize_plain().ok())
                            == resolved.canonicalize_plain().ok()
                })
                .collect();
            if matches.len() > 1 {
                return Err("Explicit Composer PHP executable matches multiple configured interpreters; choose one project interpreter".into());
            }
            Some(if matches.len() == 1 {
                matches[0].clone()
            } else {
                PhpInterpreter::local("Explicit Composer PHP", resolved)
            })
        } else {
            None
        };
        let choice = match &cfg.kind {
            RunConfigKind::ComposerScript {
                composer: Some(path),
                ..
            } => {
                if rustphp_index::php::phar::is_phar_path(path) {
                    ComposerChoice::Phar { path: path.clone() }
                } else {
                    ComposerChoice::Executable { path: path.clone() }
                }
            }
            _ => settings.executable.clone(),
        };
        match choice {
            ComposerChoice::Interpreter { phar } => {
                let interpreter = explicit
                    .or_else(|| {
                        registry
                            .project
                            .as_deref()
                            .and_then(|name| registry.interpreters.find(name))
                            .cloned()
                    })
                    .ok_or("Select a PHP interpreter for Composer debugging")?;
                Ok((interpreter, phar))
            }
            ComposerChoice::Phar { path } => Ok((
                explicit.unwrap_or_else(|| {
                    PhpInterpreter::local(
                        "Composer PHP",
                        cfg.interpreter
                            .as_ref()
                            .map(PathBuf::from)
                            .or(settings.php)
                            .unwrap_or_else(|| "php".into()),
                    )
                }),
                Some(path),
            )),
            ComposerChoice::Executable { path } => {
                // PHP Composer binaries can be located by PHP inside the target.
                // Keep an explicit configured interpreter, otherwise this is a local executable.
                Ok((
                    explicit.unwrap_or_else(|| {
                        PhpInterpreter::local(
                            "Composer PHP",
                            cfg.interpreter
                                .as_ref()
                                .map(PathBuf::from)
                                .or(settings.php)
                                .unwrap_or_else(|| "php".into()),
                        )
                    }),
                    Some(path),
                ))
            }
            ComposerChoice::Auto => {
                match rustphp_packages::composer::detect(&root).ok_or("Composer not found")? {
                    rustphp_packages::composer::ComposerExecutable::Phar { phar, php } => Ok((
                        explicit.unwrap_or_else(|| {
                            PhpInterpreter::local(
                                "Composer PHP",
                                php.or(settings.php).unwrap_or_else(|| "php".into()),
                            )
                        }),
                        Some(phar),
                    )),
                    rustphp_packages::composer::ComposerExecutable::Binary(path) => Ok((
                        explicit.unwrap_or_else(|| {
                            PhpInterpreter::local(
                                "Composer PHP",
                                cfg.interpreter
                                    .as_ref()
                                    .map(PathBuf::from)
                                    .or(settings.php)
                                    .unwrap_or_else(|| "php".into()),
                            )
                        }),
                        Some(path),
                    )),
                    _ => Err("Choose an explicit Composer interpreter".into()),
                }
            }
        }
    }
    pub(in crate::app) fn bind_composer_debug_launch(
        &self,
        mut cfg: RunConfig,
    ) -> Result<
        (
            RunConfig,
            Option<rustphp_run::php::PathMapper>,
            Option<rustphp_project::php::credentials::SshPasswordBridge>,
        ),
        String,
    > {
        if self.project_safe_mode() {
            return Err("Trust the project before debugging Composer scripts".into());
        }
        let (interpreter, program) = self.composer_debug_target(&cfg)?;
        let root = self.project_root();
        if cfg
            .env
            .get("RUSTPHP_DEBUG_INTERPRETER")
            .is_some_and(|expected| expected != &interpreter_fingerprint(&interpreter))
        {
            return Err("Composer interpreter changed before launch; start debugging again".into());
        }
        let key = cfg
            .env
            .get("RUSTPHP_DEBUG_KEY")
            .cloned()
            .ok_or("Missing Composer debug key")?;
        let port = cfg
            .env
            .get("RUSTPHP_DEBUG_PORT")
            .and_then(|port| port.parse().ok())
            .ok_or("Missing Composer debug port")?;
        let kind: DebuggerKind = serde_json::from_str(
            cfg.env
                .get("RUSTPHP_DEBUG_KIND")
                .ok_or("Missing Composer debugger kind")?,
        )
        .map_err(|error| error.to_string())?;
        let RunConfigKind::ComposerScript { script, .. } = &cfg.kind else {
            return Err("Not a Composer script".into());
        };
        let args = if let Some(program) = program {
            let path = if program.is_absolute() {
                program
            } else {
                root.join(program)
            };
            if interpreter.target.is_remote() && interpreter.map_to_remote(&root, &path).is_none() {
                return Err(
                    "Composer executable/phar has no selected interpreter path mapping".into(),
                );
            }
            vec![path.to_string_lossy().into_owned()]
        } else {
            // Resolve the target's Composer PHP entrypoint without a local lookup or shell.
            vec!["-r".into(), "$p=false;foreach(explode(PATH_SEPARATOR,(string)getenv('PATH')) as $d){$f=$d.DIRECTORY_SEPARATOR.'composer';if(is_file($f)&&is_executable($f)){$p=$f;break;}}if($p===false){fwrite(STDERR,'Composer not found in target PATH');exit(127);}$h=@file_get_contents($p,false,null,0,4096);if($h===false||strpos($h,'<?php')===false){fwrite(STDERR,'Composer entrypoint is not a PHP script; configure composer.phar');exit(126);}$argv[0]=$p;$_SERVER['argv']=$argv;$_SERVER['SCRIPT_FILENAME']=$p;require $p;".into(),"--".into()]
        };
        let mut interpreter_options = RunConfig::split_args(&cfg.interpreter_options);
        interpreter_options.extend(args);
        let mut args = interpreter_options;
        args.extend(["run-script".into(), script.clone()]);
        let parameters = RunConfig::split_args(&cfg.parameters);
        if !parameters.is_empty() {
            args.push("--".into());
            args.extend(parameters);
        }
        let cwd = cfg.working_dir_in(&root);
        let env: Vec<_> = cfg.load_env(&root).0.into_iter().collect();
        let mut command = if interpreter.target.is_remote() {
            rustphp_run::php::debug_connection::command_with_kind(
                &interpreter,
                &root,
                &cwd,
                &args,
                &env,
                &[],
                true,
                port,
                &key,
                false,
                kind,
                true,
            )
            .map_err(|error| error.to_string())?
        } else {
            let mut args_with_directives = rustphp_run::php::debug_connection::directives(
                kind,
                "127.0.0.1",
                port,
                &key,
                false,
            )
            .map_err(|e| e.to_string())?;
            args_with_directives.extend(args);
            let mut command =
                interpreter.command_line_with(&root, &args_with_directives, Some(&cwd), true)?;
            command.env.extend(
                rustphp_run::php::debug_connection::environment_with_kind(
                    kind,
                    "127.0.0.1",
                    port,
                    &key,
                    false,
                )
                .map_err(|e| e.to_string())?,
            );
            command
        };
        let mappings = interpreter.mappings(&root);
        let mapper = rustphp_run::php::PathMapper::new(
            mappings
                .iter()
                .map(|m| (m.local.to_str().unwrap_or_default(), m.remote.as_str())),
        );
        cfg.kind = RunConfigKind::Program {
            program: command.program.clone(),
            args: command.args.clone(),
        };
        cfg.parameters.clear();
        cfg.interpreter_options.clear();
        cfg.working_dir = command.cwd.clone();
        cfg.env.extend(command.env.drain(..));
        let mut bound = rustphp_run::php::interpreter::BoundLaunch {
            config: cfg,
            mapper,
            password_command: command.password_key.is_some().then_some(command),
            managed_server: None,
        };
        let credentials = bound.prepare_credentials()?;
        Ok((
            bound.config,
            (!bound.mapper.is_empty()).then_some(bound.mapper),
            credentials,
        ))
    }
}

pub(super) fn interpreter_fingerprint(interpreter: &PhpInterpreter) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(interpreter).expect("interpreter serializes"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configured_composer_interpreter_is_not_replaced_with_local_php() {
        use rustphp_packages::composer::{ComposerChoice, ComposerSettings};
        use rustphp_project::php::{
            PathMapping, PhpInterpreters, PhpProjectSettings, PhpTarget, SshTarget,
        };
        let root = tempfile::tempdir().unwrap();
        let mut remote = PhpInterpreter::remote(
            "remote",
            PhpTarget::Ssh(SshTarget {
                host: "fixture.invalid".into(),
                ..Default::default()
            }),
            "/usr/bin/php",
        );
        remote.scope = rustphp_project::php::model::InterpreterScope::Project;
        remote.path_mappings = vec![PathMapping::new(root.path(), "/srv/app")];
        remote.debugger_kind = Some(DebuggerKind::Xdebug2);
        let mut list = PhpInterpreters::default();
        list.interpreters.push(remote.clone());
        let project_store = rustphp_project::php::model::project_store_path(root.path());
        list.save_to(
            &root.path().join("isolated-shared.json"),
            Some(&project_store),
        )
        .unwrap();
        assert!(
            project_store.is_file(),
            "fixture stores interpreter JSON, not the project directory"
        );
        let mut settings = PhpProjectSettings::default();
        settings.interpreter = Some("remote".into());
        settings.save(root.path()).unwrap();
        ComposerSettings {
            executable: ComposerChoice::Interpreter { phar: None },
            ..Default::default()
        }
        .save(root.path())
        .unwrap();
        let mut app = crate::app::php_run_ui::tests::app_with_project(root.path());
        let cfg = RunConfig::for_composer_script("test", root.path(), None);
        let (actual, phar) = app.composer_debug_target(&cfg).unwrap();
        assert_eq!(actual, remote);
        assert!(phar.is_none());
        assert_eq!(app.php_debugger_kind(Some(&actual)), DebuggerKind::Xdebug2);
        let mut cfg = cfg;
        cfg.env.extend([
            ("RUSTPHP_DEBUG_KEY".into(), "RUSTPHP-1".into()),
            ("RUSTPHP_DEBUG_PORT".into(), "9011".into()),
            ("RUSTPHP_DEBUG_KIND".into(), "\"Xdebug2\"".into()),
            (
                "RUSTPHP_DEBUG_INTERPRETER".into(),
                interpreter_fingerprint(&actual),
            ),
        ]);
        let (bound, mapper, credentials) = app.bind_composer_debug_launch(cfg.clone()).unwrap();
        let RunConfigKind::Program { program, args } = bound.kind else {
            panic!("bound command");
        };
        assert!(program.to_string_lossy().contains("ssh"));
        assert!(args
            .iter()
            .any(|arg| arg == "127.0.0.1:9011:127.0.0.1:9011"));
        assert!(mapper.is_some());
        assert!(credentials.is_none());
        app.safe_mode = true;
        assert!(app.bind_composer_debug_launch(cfg).is_err());
    }
}
