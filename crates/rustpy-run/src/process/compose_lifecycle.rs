//! Explicit isolated Compose sessions. Creation completes before start/Stop can
//! retire the project. Startup completes before read-only log following.
use super::*;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
const PROJECT: &str = "com.docker.compose.project";
struct PrivateDirectory(PathBuf);
impl PrivateDirectory {
    fn path(&self) -> &Path {
        &self.0
    }
    fn new(project: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("rustpy-compose-owner-{project}"));
        std::fs::create_dir(&path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(error) =
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            {
                let _ = std::fs::remove_dir(&path);
                return Err(error.to_string());
            }
        }
        Ok(Self(path))
    }
}
impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("effective-compose.json"));
        let _ = std::fs::remove_dir(&self.0);
    }
}
struct Plan {
    program: PathBuf,
    cwd: PathBuf,
    project_dir: PathBuf,
    environment: BTreeMap<String, String>,
    project: String,
    file: PathBuf,
    service: String,
    directory: PrivateDirectory,
}
fn validate(cfg: &RunConfig, args: &[String]) -> Result<(), String> {
    let spec = cfg
        .type_options
        .as_ref()
        .ok_or("Missing Compose configuration")?;
    if cfg.emulate_terminal || cfg.run_with_console || cfg.redirect_input.is_some() {
        return Err("Isolated Compose currently supports streamed output without redirected input or terminal emulation".into());
    }
    if spec.service.is_empty() || spec.service.starts_with('-') || !cfg.parameters.trim().is_empty()
    {
        return Err(
            "Isolated Compose requires one explicit service and structured supported options"
                .into(),
        );
    }
    let mut expected = vec![
        "compose".into(),
        "-f".into(),
        spec.target.clone(),
        "up".into(),
    ];
    expected.extend(spec.arguments.clone());
    expected.push(spec.service.clone());
    if args != expected {
        return Err("Isolated Compose command changed after materialization".into());
    }
    let mut index = 0;
    while index < spec.arguments.len() {
        match spec.arguments[index].as_str() {
            "--no-build" | "--abort-on-container-exit" => index += 1,
            "--pull" if spec.arguments.get(index + 1).is_some_and(|v| v == "never") => index += 2,
            "--exit-code-from" if spec.arguments.get(index + 1) == Some(&spec.service) => {
                index += 2
            }
            other => return Err(format!("Unsupported isolated Compose up option: {other}")),
        }
    }
    Ok(())
}
impl Plan {
    fn spec(&self, args: &[String], compose: bool) -> Command {
        let mut command = Command::new(&self.program);
        if compose {
            command
                .args(["compose", "--project-directory"])
                .arg(&self.project_dir)
                .args(["--project-name", &self.project, "--file"])
                .arg(&self.file);
        }
        command
            .args(args)
            .current_dir(&self.cwd)
            .env_clear()
            .envs(&self.environment)
            .stdin(Stdio::null());
        command
    }
    fn query(&self, args: &[String], compose: bool) -> Result<String, String> {
        let mut command = self.spec(args, compose);
        let (status, out, err) = rustpy_project::native_skeleton::supervise_tool_status(
            &mut command,
            &rustpy_core::CancellationToken::new(),
            Duration::from_secs(20),
            2 * 1024 * 1024,
        )
        .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!(
                "Compose ownership transport {status}: {}",
                String::from_utf8_lossy(&err)
                    .chars()
                    .take(2048)
                    .collect::<String>()
            ));
        }
        String::from_utf8(out).map_err(|_| "Non-UTF8 Compose response".into())
    }
    fn inventory(&self, kind: &str) -> Result<Vec<String>, String> {
        let args = match kind {
            "container" => vec!["ps", "-aq", "--no-trunc", "--filter"],
            "network" => vec!["network", "ls", "-q", "--no-trunc", "--filter"],
            _ => vec!["volume", "ls", "-q", "--filter"],
        };
        let args = args
            .into_iter()
            .map(str::to_owned)
            .chain(std::iter::once(format!("label={PROJECT}={}", self.project)))
            .collect::<Vec<_>>();
        self.query(&args, false)?
            .lines()
            .filter(|v| !v.is_empty())
            .map(|id| {
                if id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                {
                    Ok(id.to_owned())
                } else {
                    Err("Invalid owned resource identity".into())
                }
            })
            .collect()
    }
    fn absent(&self) -> Result<bool, String> {
        for kind in ["container", "network", "volume"] {
            if !self.inventory(kind)?.is_empty() {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn cleanup(&self) -> Result<(), String> {
        for kind in ["container", "network", "volume"] {
            for id in self.inventory(kind)? {
                let template = if kind == "container" {
                    format!("{{{{index .Config.Labels \"{PROJECT}\"}}}}")
                } else {
                    format!("{{{{index .Labels \"{PROJECT}\"}}}}")
                };
                let label = self.query(
                    &[
                        kind.into(),
                        "inspect".into(),
                        "--format".into(),
                        template,
                        id.clone(),
                    ],
                    false,
                )?;
                if label.trim() != self.project {
                    return Err("Compose ownership label changed; removal refused".into());
                }
                let mut args = vec![kind.into(), "rm".into()];
                if kind == "container" {
                    args.push("-f".into());
                }
                args.push(id);
                self.query(&args, false)?;
            }
        }
        if !self.absent()? {
            return Err("Owned Compose resources have not physically retired".into());
        }
        Ok(())
    }
    fn capture(&mut self) -> Result<(), String> {
        if !self.absent()? {
            return Err("Isolated Compose project already has resources; ownership refused".into());
        }
        let text = self.query(&["config".into(), "--format".into(), "json".into()], true)?;
        let mut config: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let services = config["services"]
            .as_object()
            .ok_or("Compose services missing")?;
        let selected = services
            .get(&self.service)
            .ok_or("Selected Compose service missing")?;
        if selected
            .get("depends_on")
            .is_some_and(|v| v.as_object().is_none_or(|m| !m.is_empty()))
        {
            return Err(
                "Isolated Compose currently requires an independent service without dependencies"
                    .into(),
            );
        }
        if selected.get("container_name").is_some() || selected.get("build").is_some() {
            return Err(
                "Isolated Compose refuses explicit container names and image builds".into(),
            );
        }
        let image = selected["image"]
            .as_str()
            .ok_or("Choose an existing pinned service image")?;
        let hash = image
            .split_once("@sha256:")
            .map(|(_, hash)| hash)
            .ok_or("Isolated Compose requires a pinned local image")?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid pinned image digest".into());
        }
        self.query(&["image".into(), "inspect".into(), image.into()], false)?;
        for kind in ["networks", "volumes"] {
            if let Some(entries) = config[kind].as_object() {
                for entry in entries.values() {
                    if entry["external"].as_bool().unwrap_or(false)
                        || entry["name"]
                            .as_str()
                            .is_none_or(|name| !name.starts_with(&format!("{}_", self.project)))
                    {
                        return Err("Isolated Compose refuses external or explicitly shared networks/volumes".into());
                    }
                }
            }
        }
        // The selected independent service is the complete captured workload.
        let service = selected.clone();
        config["services"] =
            serde_json::Value::Object([(self.service.clone(), service)].into_iter().collect());
        let file = self.directory.path().join("effective-compose.json");
        std::fs::write(
            &file,
            serde_json::to_vec(&config).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        self.file = file;
        Ok(())
    }
    fn service_exit(&self) -> Result<Option<i32>, String> {
        let ids = self.inventory("container")?;
        if ids.len() != 1 {
            return Err("Expected exactly one owned Compose container".into());
        }
        let state = self.query(
            &[
                "container".into(),
                "inspect".into(),
                "--format".into(),
                "{{json .State}}".into(),
                ids[0].clone(),
            ],
            false,
        )?;
        let state: serde_json::Value = serde_json::from_str(&state).map_err(|e| e.to_string())?;
        if state["Running"] == true {
            return Ok(None);
        }
        match state["Status"].as_str() {
            Some("exited" | "dead") => state["ExitCode"]
                .as_i64()
                .and_then(|code| i32::try_from(code).ok())
                .map(Some)
                .ok_or("Invalid Compose service exit code".into()),
            _ => Err("Compose start returned without starting the service".into()),
        }
    }
    fn stage(
        &self,
        args: &[String],
        output: &Sender<OutputChunk>,
        stop: Option<&AtomicBool>,
    ) -> (SessionStatus, bool) {
        let mut command_args = vec![
            "compose".into(),
            "--project-directory".into(),
            self.project_dir.to_string_lossy().into_owned(),
            "--project-name".into(),
            self.project.clone(),
            "--file".into(),
            self.file.to_string_lossy().into_owned(),
        ];
        command_args.extend_from_slice(args);
        let mut child = RunSession::spawn_command_with_environment(
            0,
            "Compose owned stage",
            &self.program,
            &command_args,
            &self.cwd,
            &self.environment,
            CommandInput {
                stdin: None,
                inherit_environment: false,
            },
        );
        let following = args.first().is_some_and(|arg| arg == "logs");
        let mut observation = Instant::now();
        let mut completed = None;
        while child.owns_process() {
            child.poll();
            for chunk in child.output.drain(..) {
                let _ = output.send(chunk);
            }
            child.clear_output();
            if stop.is_some_and(|stop| stop.load(Ordering::Acquire)) {
                child.stop();
            } else if following && observation.elapsed() >= Duration::from_millis(100) {
                observation = Instant::now();
                match self.service_exit() {
                    Ok(Some(code)) => {
                        completed = Some(SessionStatus::Exited(code)); /* let logs drain at EOF */
                    }
                    Ok(None) => {}
                    Err(error) => {
                        completed = Some(SessionStatus::Failed(error));
                        child.stop();
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        child.poll();
        for chunk in child.output.drain(..) {
            let _ = output.send(chunk);
        }
        child.clear_output();
        if following
            && completed.is_none()
            && !stop.is_some_and(|stop| stop.load(Ordering::Acquire))
        {
            completed = Some(match self.service_exit() {
                Ok(Some(code)) => SessionStatus::Exited(code),
                Ok(None) => SessionStatus::Failed(
                    "Compose log stream ended while service remains running".into(),
                ),
                Err(error) => SessionStatus::Failed(error),
            });
        }
        (
            completed.unwrap_or_else(|| child.status.clone()),
            child.launched,
        )
    }
}
pub(super) fn spawn(
    id: u64,
    cfg: &RunConfig,
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
) -> RunSession {
    if let Err(error) = validate(cfg, args) {
        return RunSession::failed_preparation(id, &cfg.name, error);
    }
    let mut session = RunSession::failed_preparation(id, &cfg.name, String::new());
    session.clear_output();
    session.status = SessionStatus::Running;
    session.finished_at = None;
    session.config = Some(cfg.clone());
    session.command_line = std::iter::once(program.to_string_lossy().into_owned())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    let (output, rx) = unbounded();
    let (status, status_rx) = unbounded();
    session.rx = rx;
    session.status_rx = status_rx;
    session.local_retired.store(false, Ordering::Release);
    let stop = Arc::new(AtomicBool::new(false));
    let retired = Arc::new(AtomicBool::new(false));
    let detail = Arc::new(Mutex::new("Compose preflight pending".into()));
    let unresolved = Arc::new(AtomicBool::new(false));
    session.docker_owner = Some(docker_lifecycle::Owner {
        stop: stop.clone(),
        retired: retired.clone(),
        detail: detail.clone(),
        unresolved: unresolved.clone(),
    });
    let mut environment = if cfg.workflow.inherit_environment {
        std::env::vars().collect()
    } else {
        BTreeMap::new()
    };
    environment.extend(env.clone());
    let captured = (
        resolve_program(program),
        cwd.to_path_buf(),
        cfg.type_options.as_ref().unwrap().target.clone(),
        cfg.type_options.as_ref().unwrap().service.clone(),
    );
    let local_done = session.local_retired.clone();
    rustpy_core::TaskManager::global()
        .task("Owned Compose lifecycle")
        .cancellable(false)
        .spawn(move |progress| {
            let preflight = (|| -> Result<Plan, String> {
                let project = format!(
                    "rustpyowned{}{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|e| e.to_string())?
                        .as_nanos()
                );
                let directory = PrivateDirectory::new(&project)?;
                let source = captured.1.join(&captured.2).canonicalize().map_err(|e|e.to_string())?;
                let project_dir = source.parent().ok_or("Compose file has no parent")?.to_path_buf();
                let mut plan = Plan {
                    program: captured.0,
                    cwd: captured.1.clone(),
                    project_dir,
                    environment,
                    project,
                    file: source,
                    service: captured.3,
                    directory,
                };
                plan.capture()?;
                Ok(plan)
            })();
            let mut final_status = SessionStatus::Killed;
            match preflight {
                Err(error) => final_status = SessionStatus::Failed(error),
                Ok(plan) => {
                    if let Ok(mut state) = detail.lock() {
                        *state = format!("Compose owned project {}", plan.project);
                    }
                    let _ = output.send(OutputChunk {
                        kind: OutputKind::System,
                        text: format!("RUSTPY_COMPOSE_OWNED_PROJECT={}\n", plan.project),
                    });
                    let mut creation_fenced = true;
                    if !stop.load(Ordering::Acquire) {
                        if let Ok(mut state) = detail.lock() { *state = format!("Compose owned project {} awaiting creation fence", plan.project); }
                        // Never interrupt create: its completion is the creation fence.
                        let (created, launched) = plan.stage(
                            &[
                                "create".into(),
                                "--pull".into(),
                                "never".into(),
                                "--no-build".into(),
                                plan.service.clone(),
                            ],
                            &output,
                            None,
                        );
                        creation_fenced = creation_is_fenced(&created, launched);
                        if created == SessionStatus::Exited(0) && !stop.load(Ordering::Acquire) {
                            // `compose start` has no --attach flag. Await all
                            // startup requests, then follow logs read-only.
                            let (started, launched) = plan.stage(&["start".into(), plan.service.clone()],&output,None);
                            creation_fenced = creation_is_fenced(&started,launched);
                            if started==SessionStatus::Exited(0) && !stop.load(Ordering::Acquire) {
                                final_status = plan.stage(&["logs".into(),"--follow".into(),"--no-color".into(),plan.service.clone()],&output,Some(&stop)).0;
                            } else if started!=SessionStatus::Exited(0) { final_status=started; }
                        } else if created != SessionStatus::Exited(0) {
                            final_status = created;
                        }
                    }
                    // Only a successful create (or a child never launched) is
                    // a creation fence. A failed HTTP exchange can outlive its CLI.
                    loop {
                        match plan.cleanup() {
                            Ok(()) if creation_fenced => break,
                            Ok(()) => {
                                unresolved.store(true, Ordering::Release);
                                let error = "Compose create transport outcome unresolved; empty inventory is not a creation fence";
                                if let Ok(mut state) = detail.lock() { *state = error.into(); }
                                progress.set_text(error);
                                std::thread::sleep(Duration::from_secs(2));
                            },
                            Err(error) => {
                                unresolved.store(true, Ordering::Release);
                                if let Ok(mut state) = detail.lock() {
                                    *state = error.clone();
                                }
                                progress.set_text(error);
                                std::thread::sleep(Duration::from_secs(2));
                            }
                        }
                    }
                }
            }
            retired.store(true, Ordering::Release);
            local_done.store(true, Ordering::Release);
            let _ = status.send(final_status);
            Ok(())
        });
    session
}

fn creation_is_fenced(status: &SessionStatus, launched: bool) -> bool {
    !launched || *status == SessionStatus::Exited(0)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_create_failure_keeps_authority_despite_empty_inventory() {
        assert!(creation_is_fenced(&SessionStatus::Exited(0), true));
        assert!(creation_is_fenced(
            &SessionStatus::Failed("spawn refused".into()),
            false
        ));
        assert!(!creation_is_fenced(&SessionStatus::Exited(1), true));
        assert!(!creation_is_fenced(
            &SessionStatus::Failed("transport EOF".into()),
            true
        ));
        assert!(!creation_is_fenced(&SessionStatus::Killed, true));
    }
    #[test]
    fn unsupported_flags_are_refused_before_any_provider_mutation() {
        let mut spec = rustpy_project::configuration_types::ConfigurationSpec::new(
            rustpy_project::configuration_types::ConfigurationType::DockerCompose,
        );
        spec.compose_owned_project = true;
        spec.service = "python".into();
        for flag in [
            "--project-name",
            "--scale",
            "--build",
            "--detach",
            "--unknown",
        ] {
            spec.arguments = vec![flag.into()];
            let cfg = RunConfig {
                type_options: Some(spec.clone()),
                ..Default::default()
            };
            let mut args = vec![
                "compose".into(),
                "-f".into(),
                spec.target.clone(),
                "up".into(),
            ];
            args.extend(spec.arguments.clone());
            args.push(spec.service.clone());
            assert!(validate(&cfg, &args).is_err());
        }
    }
}
