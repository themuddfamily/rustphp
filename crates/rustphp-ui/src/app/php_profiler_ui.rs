//! Xdebug profiler in the IDE: "Run with Profile" of PHP configurations
//! (the launch gets `-dzend_extension=xdebug -dxdebug.mode=profile …` and
//! the snapshot becomes the Profiler tool window's report), Tools ›
//! Analyze Xdebug Profiler Snapshot, and opening `cachegrind.out.*` files in
//! the Profiler. Also Tools › Deployment › Compare with Deployed Version.

use rustphp_run::php::xdebug_profile;

use super::*;

/// Where "Run with Profile" writes PHP snapshots.
pub(super) fn snapshot_dir(root: &Path) -> PathBuf {
    root.join(".rustphp").join("profiles")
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

    /// Shows an Xdebug snapshot in the Profiler tool window.
    pub(super) fn open_xdebug_snapshot(&mut self, path: &Path) {
        let root = self.project_root();
        let server = self.profiler_panel.php_snapshot_server(&root);
        match xdebug_profile::load_snapshot_for_project_server(path, &root, server) {
            Ok(report) => {
                self.profiler_panel
                    .show_report(report, format!("Xdebug snapshot {}", path.display()));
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

    /// Tools › Analyze Xdebug Profiler Snapshot: the newest snapshot of the
    /// project (`.rustphp/profiles`), else of Xdebug's default output
    /// directory; the Profiler's path field opens any other.
    pub(super) fn analyze_xdebug_snapshot(&mut self) {
        let root = self.project_root();
        let since = std::time::UNIX_EPOCH;
        let found = [
            snapshot_dir(&root),
            root.clone(),
            std::env::temp_dir(),
            PathBuf::from("/tmp"),
        ]
        .iter()
        .find_map(|dir| xdebug_profile::newest_snapshot(dir, since));
        match found {
            Some(path) => self.open_xdebug_snapshot(&path),
            None => {
                self.bottom = Some(BottomTool::Profiler);
                self.set_status(
                    "No cachegrind.out.* snapshot found: enter its path in the Profiler and choose Open",
                );
            }
        }
    }
}
