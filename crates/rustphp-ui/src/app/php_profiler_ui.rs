//! Xdebug profiler in the IDE: "Run with Profile" of PHP configurations
//! (the launch gets `-dzend_extension=xdebug -dxdebug.mode=profile …` and
//! the snapshot becomes the Profiler tool window's report), Tools ›
//! Analyze Xdebug Profiler Snapshot, and opening `cachegrind.out.*`,
//! php-spx (`spx-full-*`, flat reports) and XHProf / Tideways (`.xhprof`,
//! `.xhprof.json`, `.tideways…`) snapshots in the Profiler with the selected
//! PHP server's path mappings. Also Tools › Deployment › Compare with
//! Deployed Version.

use rustphp_run::php::xdebug_profile;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

static REMOTE_SNAPSHOT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
struct RemoteSnapshotJob {
    root: PathBuf,
    cancelled: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<PathBuf, String>>>>,
}

fn remote_snapshot_job_id() -> egui::Id {
    egui::Id::new("php-remote-xdebug-snapshot-job")
}

/// Keep imported profiles outside the project (and hence outside its webroot).
/// A cancelled job removes its partial or completed file before exiting.
fn persist_remote_snapshot(
    bytes: &[u8],
    gzip: bool,
    cancelled: &AtomicBool,
) -> Result<PathBuf, String> {
    if bytes.len() > xdebug_profile::REMOTE_SNAPSHOT_LIMIT || cancelled.load(Ordering::Relaxed) {
        return Err("Remote snapshot cancelled or exceeds 8 MiB".into());
    }
    let dir = Settings::system_dir().join("remote-xdebug-profiles");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create profile directory: {e}"))?;
    let id = REMOTE_SNAPSHOT_ID.fetch_add(1, Ordering::Relaxed);
    let name = format!(
        "cachegrind.out.remote-{}-{id}{}",
        std::process::id(),
        if gzip { ".gz" } else { "" }
    );
    let path = dir.join(name);
    let write = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if cancelled.load(Ordering::Relaxed) || write.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    write.map_err(|e| format!("Cannot save remote snapshot: {e}"))?;
    if cancelled.load(Ordering::Relaxed) {
        return Err("Remote snapshot cancelled".into());
    }
    Ok(path)
}

fn retire_remote_snapshot_job(job: &RemoteSnapshotJob) {
    job.cancelled.store(true, Ordering::Relaxed);
    if let Some(Ok(path)) = job.result.lock().unwrap().take() {
        let _ = std::fs::remove_file(path);
    }
}

/// Where "Run with Profile" writes PHP snapshots.
pub(super) fn snapshot_dir(root: &Path) -> PathBuf {
    root.join(".rustphp").join("profiles")
}

/// The target-side path is deterministic so the bounded reader can fetch it
/// after the PHP process exits without listing unrelated remote profiles.
fn remote_profile_command(
    interpreter: &rustphp_project::php::PhpInterpreter,
    root: &Path,
    cwd: &Path,
    php_args: &[String],
    id: u64,
) -> Result<(rustphp_project::php::remote::CommandLine, String), String> {
    use rustphp_project::php::remote::PhpTarget;

    let remote_dir = match &interpreter.target {
        PhpTarget::Docker(_) | PhpTarget::ContainerExec(_) | PhpTarget::Compose(_) => {
            let local = snapshot_dir(root);
            let remote = interpreter.map_to_remote(root, &local).ok_or(
                "Map the project profile directory into the Docker container to collect snapshots",
            )?;
            std::fs::create_dir_all(&local)
                .map_err(|error| format!("Cannot create profile directory: {error}"))?;
            remote
        }
        PhpTarget::Ssh(_) | PhpTarget::Wsl(_) => "/tmp".into(),
        _ => return Err("Choose an SSH, Docker, Compose or WSL PHP interpreter".into()),
    };
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = format!(
        "cachegrind.out.rustphp-{}-{id}-{unique}",
        std::process::id()
    );
    let snapshot = format!("{}/{name}", remote_dir.trim_end_matches('/'));
    let mut args = xdebug_profile::profile_options(Path::new(&remote_dir), false);
    if let Some(output) = args
        .iter_mut()
        .find(|arg| arg.starts_with("-dxdebug.profiler_output_name="))
    {
        *output = format!("-dxdebug.profiler_output_name={name}");
    }
    args.extend_from_slice(php_args);
    let command = interpreter.command_line_with(root, &args, Some(cwd), true)?;
    Ok((command, snapshot))
}

/// The default deployment server and the remote path of `path` on it.
pub(super) fn deployed_location(
    root: &Path,
    path: &Path,
) -> Result<(rustphp_deploy::config::Server, String), String> {
    let config = rustphp_deploy::DeploymentConfig::load_or_default(root);
    let server = config
        .default_server_entry()
        .cloned()
        .ok_or("No default deployment server (Tools › Deployment › Configuration)")?;
    let remote = rustphp_deploy::remote_path(&server, root, path).ok_or_else(|| {
        format!(
            "{} is outside the mappings of {}",
            path.display(),
            server.name
        )
    })?;
    Ok((server, remote))
}

impl IdeApp {
    /// Start importing a remote cachegrind path using a configured PHP interpreter.
    /// An empty interpreter name selects the project's default PHP interpreter.
    /// Call `poll_remote_xdebug_snapshot` every frame, including while the
    /// Profiler panel is hidden, so project changes cancel pending retrieval.
    pub(super) fn start_remote_xdebug_snapshot(
        &mut self,
        ctx: &egui::Context,
        interpreter_name: &str,
        remote_path: &str,
    ) {
        self.start_remote_xdebug_snapshot_with_reader(
            ctx,
            interpreter_name,
            remote_path,
            xdebug_profile::read_remote_snapshot,
        );
    }

    fn start_remote_xdebug_snapshot_with_reader<F>(
        &mut self,
        ctx: &egui::Context,
        interpreter_name: &str,
        remote_path: &str,
        reader: F,
    ) where
        F: FnOnce(
                &rustphp_project::php::PhpInterpreter,
                &Path,
                &str,
                &AtomicBool,
            ) -> anyhow::Result<Vec<u8>>
            + Send
            + 'static,
    {
        if self.project_safe_mode() {
            self.notify_safe_mode("Remote PHP profiler snapshot retrieval");
            return;
        }
        let Some(root) = self.project.as_ref().map(|project| project.root.clone()) else {
            self.set_status("Open a project before importing a remote profile");
            return;
        };
        let registry = self.php_registry();
        let name = if interpreter_name.trim().is_empty() {
            registry.project.as_deref().unwrap_or("")
        } else {
            interpreter_name.trim()
        };
        let Some(interpreter) = registry.interpreters.find(name).cloned() else {
            self.set_status(format!(
                "Configure the PHP interpreter '{name}' before importing a remote profile"
            ));
            return;
        };
        if !matches!(
            &interpreter.target,
            rustphp_project::php::remote::PhpTarget::Ssh(_)
                | rustphp_project::php::remote::PhpTarget::Docker(_)
                | rustphp_project::php::remote::PhpTarget::ContainerExec(_)
                | rustphp_project::php::remote::PhpTarget::Compose(_)
                | rustphp_project::php::remote::PhpTarget::Wsl(_)
        ) {
            self.set_status("Select an SSH, Docker, Compose or WSL PHP interpreter");
            return;
        }
        // Validate before scheduling, not just in the transport, so a bad
        // path cannot leave a worker pending for a full remote timeout.
        let remote_path = remote_path.trim();
        if remote_path.len() > 4096
            || !remote_path.starts_with('/')
            || remote_path.contains('\0')
            || !Path::new(remote_path)
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("cachegrind.out"))
        {
            self.set_status("Enter an absolute remote cachegrind.out path");
            return;
        }
        if let Some(old) =
            ctx.data(|data| data.get_temp::<RemoteSnapshotJob>(remote_snapshot_job_id()))
        {
            retire_remote_snapshot_job(&old);
            ctx.data_mut(|data| data.remove::<RemoteSnapshotJob>(remote_snapshot_job_id()));
        }
        let job = RemoteSnapshotJob {
            root: root.clone(),
            cancelled: Arc::new(AtomicBool::new(false)),
            result: Arc::new(Mutex::new(None)),
        };
        ctx.data_mut(|data| data.insert_temp(remote_snapshot_job_id(), job.clone()));
        let path = remote_path.to_owned();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = reader(&interpreter, &root, &path, &job.cancelled)
                .map_err(|error| error.to_string())
                .and_then(|bytes| {
                    persist_remote_snapshot(&bytes, path.ends_with(".gz"), &job.cancelled)
                });
            if job.cancelled.load(Ordering::Relaxed) {
                if let Ok(path) = result {
                    let _ = std::fs::remove_file(path);
                }
            } else {
                *job.result.lock().unwrap() = Some(result);
                // Closing or switching projects is handled by the next poll.
                if job.cancelled.load(Ordering::Relaxed) {
                    retire_remote_snapshot_job(&job);
                }
            }
            wake.request_repaint();
        });
        self.set_status("Retrieving remote Xdebug snapshot…");
    }

    /// Retire completed imports on the UI thread and discard results from an
    /// old project. This must run each frame, not only while Profiler is open.
    pub(super) fn poll_remote_xdebug_snapshot(&mut self, ctx: &egui::Context) {
        let Some(job) =
            ctx.data(|data| data.get_temp::<RemoteSnapshotJob>(remote_snapshot_job_id()))
        else {
            return;
        };
        if self.project.as_ref().map(|project| &project.root) != Some(&job.root)
            || self.project_safe_mode()
        {
            retire_remote_snapshot_job(&job);
            ctx.data_mut(|data| data.remove::<RemoteSnapshotJob>(remote_snapshot_job_id()));
            return;
        }
        let result = job.result.lock().unwrap().take();
        if let Some(result) = result {
            ctx.data_mut(|data| data.remove::<RemoteSnapshotJob>(remote_snapshot_job_id()));
            match result {
                Ok(path) => self.open_xdebug_snapshot(&path),
                Err(message) => self.set_status(format!("Cannot import remote profile: {message}")),
            }
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Profiles a PHP launch under Xdebug; `false` when `launch` is not a
    /// PHP configuration (the caller profiles it as Python).
    pub(super) fn start_php_profile(&mut self, id: u64, launch: &RunConfig, name: &str) -> bool {
        if !launch
            .type_options
            .as_ref()
            .is_some_and(|spec| spec.kind.is_php())
        {
            return false;
        }
        let root = self.project_root();
        let runtime = rustphp_run::php::select_runtime(
            launch.type_options.as_ref().unwrap(),
            &self.php_registry(),
        );
        let remote_interpreter = match runtime {
            Ok(rustphp_run::php::PhpRuntime::Interpreter(interpreter))
                if interpreter.target.is_remote() =>
            {
                Some(*interpreter)
            }
            Ok(_) => None,
            Err(error) => {
                self.set_status(format!("Cannot profile: {error}"));
                return true;
            }
        };
        if let Some(interpreter) = remote_interpreter {
            if self.project_safe_mode() {
                self.notify_safe_mode("Remote PHP profiling");
                return true;
            }
            let RunConfigKind::Program { args, .. } = &launch.kind else {
                self.set_status("Cannot profile this PHP configuration");
                return true;
            };
            let mut php_args = args.clone();
            php_args.extend(RunConfig::split_args(&launch.parameters));
            let cwd = launch.working_dir_in(&root);
            let (command, snapshot) =
                match remote_profile_command(&interpreter, &root, &cwd, &php_args, id) {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        self.set_status(format!("Cannot profile: {error}"));
                        return true;
                    }
                };
            let mut prepared = command.to_command();
            let credentials = match command.prepare_credentials(&mut prepared) {
                Ok(credentials) => credentials,
                Err(error) => {
                    self.set_status(format!("Cannot profile: {error}"));
                    return true;
                }
            };
            let (mut env, _) = launch.load_env(&root);
            env.extend(prepared.get_envs().filter_map(|(key, value)| {
                Some((
                    key.to_string_lossy().into_owned(),
                    value?.to_string_lossy().into_owned(),
                ))
            }));
            let working_dir = command.cwd.unwrap_or(cwd);
            match rustphp_run::profile::run_with_remote_xdebug_profiler(
                id,
                name,
                &command.program,
                &command.args,
                &working_dir,
                &env,
                launch.workflow.inherit_environment,
                interpreter,
                root,
                snapshot,
            ) {
                Ok(run) => {
                    if let Some(credentials) = credentials {
                        run.retain_until_retired(Box::new(credentials));
                    }
                    self.begin_measurement(super::run_configuration_sessions::Kind::Profile, name);
                    self.profiler_panel.start(run);
                    if self.settings.profiler.activate_view {
                        self.bottom = Some(BottomTool::Profiler);
                    }
                }
                Err(error) => self.set_status(format!("Cannot profile: {error}")),
            }
            return true;
        }
        let bound = match self.bind_php_launch(launch.clone()) {
            Ok((cfg, _)) => cfg,
            Err(e) => {
                self.set_status(format!("Cannot profile: {e}"));
                return true;
            }
        };
        let RunConfigKind::Program { program, args } = &bound.kind else {
            self.set_status("Cannot profile this PHP configuration");
            return true;
        };
        let program = rustphp_run::process::resolve_program(program);
        let dir = snapshot_dir(&root);
        let load = !xdebug_profile::xdebug_loaded(&program);
        if load && !xdebug_profile::xdebug_loadable(&program) {
            self.set_status(format!(
                "Xdebug is not installed for {} (install php-xdebug to profile)",
                program.display()
            ));
            return true;
        }
        let mut php_args = args.clone();
        php_args.extend(RunConfig::split_args(&bound.parameters));
        let Some(args) = xdebug_profile::with_profile_options(&program, &php_args, &dir, load)
        else {
            self.set_status("Profiling is available for local PHP interpreters");
            return true;
        };
        let (env, _) = bound.load_env(&root);
        let cwd = bound.working_dir_in(&root);
        match rustphp_run::profile::run_with_xdebug_profiler(
            id,
            name,
            &program,
            &args,
            &cwd,
            &env,
            &dir,
            bound.workflow.inherit_environment,
        ) {
            Ok(run) => {
                self.begin_measurement(super::run_configuration_sessions::Kind::Profile, name);
                self.profiler_panel.start(run);
                if self.settings.profiler.activate_view {
                    self.bottom = Some(BottomTool::Profiler);
                }
            }
            Err(e) => self.set_status(format!("Cannot profile: {e}")),
        }
        true
    }

    /// Shows an Xdebug, SPX or XHProf / Tideways snapshot in the Profiler
    /// tool window, mapping recorded paths through the Profiler's selected
    /// PHP server (or the single mapped server).
    pub(super) fn open_xdebug_snapshot(&mut self, path: &Path) {
        let root = self.project_root();
        let server = self.profiler_panel.php_snapshot_server(&root);
        match rustphp_run::php::snapshots::load_for_project_server(path, &root, server) {
            Ok(report) => {
                let message = format!("{} snapshot {}", report.engine, path.display());
                self.profiler_panel.show_report(report, message);
                self.bottom = Some(BottomTool::Profiler);
            }
            Err(e) => self.set_status(format!("Cannot read {}: {e:#}", path.display())),
        }
    }

    /// Tools › Deployment › Compare with Deployed Version: the active file
    /// against its copy on the default deployment server (path mappings).
    pub(super) fn compare_with_deployed(&mut self) {
        if self.project_safe_mode() {
            self.notify_safe_mode("Deployment connections and transfers");
            return;
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            self.set_status("Open a project first");
            return;
        };
        let Some(path) = self.active.and_then(|i| self.tabs[i].state.path.clone()) else {
            self.set_status("Open a file to compare");
            return;
        };
        match deployed_location(&root, &path) {
            Ok((server, remote)) => {
                self.deploy
                    .remote_operation(&root, server, remote, "Compare with local")
            }
            Err(message) => self.set_status(message),
        }
    }

    /// Tools › Analyze Xdebug Profiler Snapshot: the newest Xdebug, SPX or
    /// XHProf snapshot of the project (`.rustphp/profiles`), else of the
    /// profilers' default output directories; the Profiler's path field opens
    /// any other.
    pub(super) fn analyze_xdebug_snapshot(&mut self) {
        let root = self.project_root();
        let since = std::time::UNIX_EPOCH;
        let found = rustphp_run::php::snapshots::default_snapshot_dirs(&root)
            .iter()
            .find_map(|dir| rustphp_run::php::snapshots::newest_snapshot(dir, since));
        match found {
            Some(path) => self.open_xdebug_snapshot(&path),
            None => {
                self.bottom = Some(BottomTool::Profiler);
                self.set_status(
                    "No cachegrind.out.*, spx-full-* or .xhprof snapshot found: enter its path in the Profiler and choose Open",
                );
            }
        }
    }
}

#[cfg(test)]
mod snapshot_import_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../rustphp-run/tests/fixtures/php-profilers")
    }

    const SPX_KEY: &str = "spx-full-20261031_190852-2ec06ba967af-1-1804289383";

    fn app_with_servers(root: &Path, servers: &[(&str, &str)]) -> IdeApp {
        let mut settings = rustphp_project::php::PhpProjectSettings::default();
        for (name, remote) in servers {
            settings.servers.push(rustphp_project::php::PhpServer {
                name: (*name).into(),
                host: "localhost".into(),
                port: 80,
                use_path_mappings: true,
                mappings: vec![("$PROJECT_DIR$".into(), (*remote).into())],
                ..Default::default()
            });
        }
        settings.save(root).unwrap();
        std::fs::copy(
            fixtures().join("profile_me.php"),
            root.join("profile_me.php"),
        )
        .unwrap();
        super::super::php_run_ui::tests::app_with_project(root)
    }

    fn file_of(app: &IdeApp, name: &str) -> String {
        app.profiler_panel
            .report
            .as_ref()
            .expect("report shown")
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name}"))
            .file
            .clone()
    }

    #[test]
    fn spx_and_xhprof_snapshots_open_in_the_profiler_with_the_chosen_server_mapping() {
        let dir = crate::run_context::tests::ScratchDir::new("profiler-spx-open");
        let root = dir.0.clone();
        let mut app = app_with_servers(&root, &[("staging", "/var/www/html"), ("docker", "/work")]);
        app.bottom = None;
        let spx = fixtures().join(format!("{SPX_KEY}.json"));
        app.open_xdebug_snapshot(&spx);
        assert_eq!(app.bottom, Some(BottomTool::Profiler));
        assert_eq!(
            file_of(&app, "/work/profile_me.php"),
            "/work/profile_me.php",
            "two mapped servers: paths stay as recorded until one is chosen"
        );
        assert!(app
            .profiler_panel
            .log
            .iter()
            .any(|(line, _)| line.starts_with("spx snapshot ")));
        app.profiler_panel
            .select_php_snapshot_server(&root, Some("docker"));
        app.open_xdebug_snapshot(&spx);
        let local = root.join("profile_me.php").display().to_string();
        assert_eq!(file_of(&app, "/work/profile_me.php"), local);
        let report = app.profiler_panel.report.as_ref().unwrap();
        assert_eq!(report.engine, "spx");
        assert_eq!(report.total_calls, 1979);
        assert_eq!(
            report
                .functions
                .iter()
                .find(|f| f.name == "App\\work")
                .unwrap()
                .callers[0]
                .file,
            local
        );
        app.profiler_panel
            .select_php_snapshot_server(&root, Some("staging"));
        app.open_xdebug_snapshot(&spx);
        assert_eq!(
            file_of(&app, "/work/profile_me.php"),
            "/work/profile_me.php"
        );

        for name in [
            "profile_me.xhprof.json",
            "profile_me.tideways",
            "spx-flat.txt",
        ] {
            app.open_xdebug_snapshot(&fixtures().join(name));
            let report = app.profiler_panel.report.as_ref().unwrap();
            assert!(
                report
                    .functions
                    .iter()
                    .any(|f| f.name.ends_with("App\\Greeter::greet")),
                "{name}"
            );
        }
        app.open_xdebug_snapshot(&root.join("profile_me.php"));
        assert!(
            format!("{:?}", app.status).contains("not an Xdebug, SPX or XHProf"),
            "{:?}",
            app.status
        );
    }

    #[test]
    fn tools_analyze_opens_the_newest_project_snapshot_of_any_format() {
        let dir = crate::run_context::tests::ScratchDir::new("profiler-analyze-newest");
        let root = dir.0.clone();
        let mut app = app_with_servers(&root, &[("docker", "/work")]);
        let profiles = snapshot_dir(&root);
        std::fs::create_dir_all(&profiles).unwrap();
        for name in [format!("{SPX_KEY}.json"), format!("{SPX_KEY}.txt.gz")] {
            std::fs::copy(fixtures().join(&name), profiles.join(&name)).unwrap();
        }
        app.analyze_xdebug_snapshot();
        assert_eq!(
            file_of(&app, "/work/profile_me.php"),
            root.join("profile_me.php").display().to_string()
        );
        std::fs::copy(
            fixtures().join("profile_me.xhprof.json"),
            profiles.join("later.xhprof.json"),
        )
        .unwrap();
        let later = std::fs::OpenOptions::new()
            .write(true)
            .open(profiles.join("later.xhprof.json"))
            .unwrap();
        later
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(120))
            .unwrap();
        app.analyze_xdebug_snapshot();
        assert_eq!(app.profiler_panel.report.as_ref().unwrap().engine, "xhprof");
    }

    /// Real "Run with Profile" through a Docker PHP interpreter whose image
    /// loads Xdebug (`RUSTPHP_DOCKER_PROFILE_ACCEPTANCE=1`, image from
    /// `RUSTPHP_XDEBUG_IMAGE`, default `rustphp-xdebug:8.3` = php:8.3-cli +
    /// `pecl install xdebug`). The snapshot is written inside the container,
    /// fetched after exit and its `/opt/project` paths map to host files.
    #[test]
    fn docker_run_with_profile_collects_and_maps_the_container_snapshot() {
        if std::env::var_os("RUSTPHP_DOCKER_PROFILE_ACCEPTANCE").is_none() {
            eprintln!("skipped: set RUSTPHP_DOCKER_PROFILE_ACCEPTANCE=1 with Docker available");
            return;
        }
        use rustphp_project::php::remote::{DockerTarget, PhpTarget};
        let image =
            std::env::var("RUSTPHP_XDEBUG_IMAGE").unwrap_or_else(|_| "rustphp-xdebug:8.3".into());
        let dir = crate::run_context::tests::ScratchDir::new("profiler-docker-run");
        let root = dir.0.clone();
        rustphp_project::php::PhpInterpreterList {
            interpreters: vec![rustphp_project::php::PhpInterpreter::remote(
                "Docker Xdebug",
                PhpTarget::Docker(DockerTarget {
                    image,
                    ..Default::default()
                }),
                "php",
            )],
        }
        .save(&rustphp_project::php::project_store_path(&root))
        .unwrap();
        let mut settings = rustphp_project::php::PhpProjectSettings::default();
        settings.interpreter = Some("Docker Xdebug".into());
        settings.save(&root).unwrap();
        std::fs::copy(
            fixtures().join("profile_me.php"),
            root.join("profile_me.php"),
        )
        .unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        let launch =
            rustphp_project::configuration_types::php_script_config(&root.join("profile_me.php"));
        // The toolbar / Run menu path: typed-configuration gate, materialize,
        // then `start_php_profile` wraps the remote command exactly once.
        app.launch_config(launch, crate::run_context::RunMode::Profile);
        assert!(app.profiler_panel.is_running(), "{:?}", app.status);
        let command = app
            .profiler_panel
            .log
            .first()
            .map(|(line, _)| line.clone())
            .unwrap_or_default();
        assert_eq!(command.matches("--entrypoint").count(), 1, "{command}");
        assert!(
            command.find("-dxdebug.mode=profile") > command.find("--entrypoint"),
            "{command}"
        );
        let start = Instant::now();
        while app.profiler_panel.is_running() {
            assert!(
                start.elapsed() < Duration::from_secs(180),
                "{:?}",
                app.profiler_panel.log
            );
            app.profiler_panel.poll();
            std::thread::sleep(Duration::from_millis(100));
        }
        app.profiler_panel.poll();
        let report = app
            .profiler_panel
            .report
            .clone()
            .unwrap_or_else(|| panic!("{:?}", app.profiler_panel.log));
        let fib = report
            .functions
            .iter()
            .find(|f| f.name == "App\\fib")
            .unwrap();
        assert_eq!(fib.ncalls, 1973);
        assert_eq!(fib.file, root.join("profile_me.php").display().to_string());
        assert_eq!(fib.line, 5);
        assert!(fib
            .callers
            .iter()
            .all(|c| !c.file.starts_with("/opt/project")));
        assert!(
            report
                .functions
                .iter()
                .all(|f| !f.file.starts_with("/opt/project")),
            "unmapped container paths"
        );
        assert!(root
            .join(".rustphp/profiles")
            .read_dir()
            .unwrap()
            .next()
            .is_some());
        assert!(app
            .profiler_panel
            .log
            .iter()
            .any(|(line, _)| line.contains("Profile: ")));
    }
}

#[cfg(test)]
mod remote_import_tests {
    use super::*;
    use rustphp_project::php::remote::{PhpTarget, WslTarget};

    fn configured_app(root: &Path) -> IdeApp {
        rustphp_project::php::PhpInterpreterList {
            interpreters: vec![rustphp_project::php::PhpInterpreter::remote(
                "Remote PHP",
                PhpTarget::Wsl(WslTarget::default()),
                "php",
            )],
        }
        .save(&rustphp_project::php::project_store_path(root))
        .unwrap();
        let mut settings = rustphp_project::php::PhpProjectSettings::default();
        settings.interpreter = Some("Remote PHP".into());
        settings.save(root).unwrap();
        super::super::php_run_ui::tests::app_with_project(root)
    }

    #[test]
    fn injected_reader_is_background_and_project_switch_discards_its_result() {
        let dir = crate::run_context::tests::ScratchDir::new("remote-profiler-job");
        let mut app = configured_app(&dir.0);
        let ctx = egui::Context::default();
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = std::sync::mpsc::sync_channel(1);
        app.start_remote_xdebug_snapshot_with_reader(
            &ctx,
            "",
            "/remote/cachegrind.out.42",
            move |interpreter, root, remote, cancelled| {
                assert_eq!(interpreter.name, "Remote PHP");
                assert_eq!(root, dir.0);
                assert_eq!(remote, "/remote/cachegrind.out.42");
                started_tx.send(()).unwrap();
                resume_rx.recv().unwrap();
                assert!(cancelled.load(Ordering::Relaxed));
                Ok(b"events: Time_(10ns)\nfl=/remote/test.php\nfn={main}\n1 10\n".to_vec())
            },
        );
        started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let job = ctx
            .data(|data| data.get_temp::<RemoteSnapshotJob>(remote_snapshot_job_id()))
            .unwrap();
        assert!(job.result.lock().unwrap().is_none());
        app.project = None;
        app.poll_remote_xdebug_snapshot(&ctx);
        assert!(job.cancelled.load(Ordering::Relaxed));
        assert!(ctx
            .data(|data| data.get_temp::<RemoteSnapshotJob>(remote_snapshot_job_id()))
            .is_none());
        resume_tx.send(()).unwrap();
    }

    #[test]
    fn remote_profile_preserves_password_metadata_for_owned_launch() {
        use rustphp_project::php::remote::{SshAuth, SshTarget};
        let interpreter = rustphp_project::php::PhpInterpreter::remote(
            "SSH PHP",
            PhpTarget::Ssh(SshTarget {
                host: "profile-fixture.invalid".into(),
                auth: SshAuth::Password,
                ..Default::default()
            }),
            "php",
        );
        let (command, snapshot) = remote_profile_command(
            &interpreter,
            Path::new("/project"),
            Path::new("/project"),
            &[],
            99,
        )
        .unwrap();
        assert!(command.password_key.is_some());
        assert!(snapshot.contains("cachegrind.out"));
        assert!(command.env.iter().all(|(key, _)| !key.contains("PASSWORD")));
    }

    #[test]
    fn remote_run_profiles_mapped_directory_with_fetchable_unique_name() {
        use rustphp_project::php::remote::{ComposeTarget, DockerTarget};

        let dir = crate::run_context::tests::ScratchDir::new("remote-run-profile");
        let root = &dir.0;
        let docker = rustphp_project::php::PhpInterpreter::remote(
            "Docker PHP",
            PhpTarget::Docker(DockerTarget {
                image: "php:8.3-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        let script = root.join("index.php").display().to_string();
        let (command, snapshot) =
            remote_profile_command(&docker, root, root, &[script, "--example".into()], 42).unwrap();
        assert!(snapshot.starts_with("/opt/project/.rustphp/profiles/cachegrind.out.rustphp-"));
        assert!(snapshot.contains("-42-"));
        assert!(snapshot_dir(root).is_dir());
        assert_eq!(command.program, PathBuf::from("docker"));
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "-dxdebug.mode=profile"));
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "-dxdebug.output_dir=/opt/project/.rustphp/profiles"));
        assert!(command.args.iter().any(|arg| arg
            == &format!(
                "-dxdebug.profiler_output_name={}",
                Path::new(&snapshot).file_name().unwrap().to_string_lossy()
            )));
        assert!(command
            .args
            .iter()
            .any(|arg| arg == "/opt/project/index.php"));

        let compose = rustphp_project::php::PhpInterpreter::remote(
            "Compose PHP",
            PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                ..Default::default()
            }),
            "php",
        );
        assert!(remote_profile_command(&compose, root, root, &[], 43)
            .unwrap_err()
            .contains("Map the project profile directory"));
    }
}
