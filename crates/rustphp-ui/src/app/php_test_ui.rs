//! PHPUnit and Pest in the IDE (roadmap §3.4): launching PHPUnit/Pest
//! configurations in the Test Runner (Run, Run with Coverage, the Debug
//! seam), Clover coverage import, Go to Test for PHP, the Create Test dialog
//! and Settings › PHP › Test Frameworks.
use super::navigation::NavChoice;
use super::*;
use crate::a11y::{AccessibleCombo, DialogWindow};
use crate::test_panel::LastRun;
use rustphp_project::configuration_types::ConfigurationType;
use rustphp_test::php::related::{self as php_related, NewTest, TestFlavour};
use rustphp_test::php::settings::{
    self as framework_settings, PhpTestFrameworkDefaults, PhpTestFrameworks, PhpUnitSource,
};
use rustphp_test::php::{CoverageDriver, PhpTestOptions};
use rustphp_test::{Framework, TestRunOptions};

/// Resolve the same interpreter identity used by the backend before reading
/// a framework profile. The returned name pins configured launches and reruns.
fn effective_test_frameworks(
    root: &Path,
    explicit: &str,
) -> Result<(Option<String>, PhpTestFrameworkDefaults), String> {
    let registry = rustphp_run::php::PhpInterpreterRegistry::load(root);
    let selected = framework_settings::effective_interpreter(&registry, explicit)?;
    let name = selected.map(|interpreter| interpreter.name);
    let defaults = PhpTestFrameworks::load(root)
        .effective(name.as_deref())
        .clone();
    Ok((name, defaults))
}

/// Default Xdebug client port and IDE key of the test Debug seam.
static NEXT_PHP_COVERAGE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// State of PHP test features kept on the app.
#[derive(Default)]
pub(crate) struct PhpTests {
    /// Clover file of a running "Run with Coverage", its suite name and driver.
    coverage: Option<(PathBuf, String, CoverageDriver)>,
    profile: Option<TestProfile>,
    create: Option<CreateTest>,
    /// Settings › PHP › Test Frameworks being edited, per project root.
    settings: Option<(PathBuf, PhpTestFrameworks)>,
    settings_interpreter: String,
    behat: Option<BehatDiscoveryJob>,
}

#[derive(Clone, PartialEq, Eq)]
struct BehatDiscoveryRequest {
    root: PathBuf,
    cwd: PathBuf,
    configuration: String,
    overlays: rustphp_test::php::behat::Overlays,
}
struct BehatDiscoveryJob {
    request: BehatDiscoveryRequest,
    snapshot: Option<rustphp_test::php::behat::Discovery>,
    receiver: Option<
        std::sync::mpsc::Receiver<(
            BehatDiscoveryRequest,
            Option<rustphp_test::php::behat::Discovery>,
        )>,
    >,
    refreshed: std::time::Instant,
}

impl BehatDiscoveryJob {
    fn publish(
        &mut self,
        completed: BehatDiscoveryRequest,
        snapshot: Option<rustphp_test::php::behat::Discovery>,
    ) {
        if completed == self.request {
            self.snapshot = snapshot.filter(|s| s.disk_is_current());
        }
    }
}

struct TestProfile {
    root: PathBuf,
    directory: PathBuf,
    name: String,
    epoch: u64,
    previous_report: Option<rustphp_run::profile::ProfileReport>,
    remote: Option<rustphp_project::php::PhpInterpreter>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    receiver:
        Option<std::sync::mpsc::Receiver<Result<rustphp_run::profile::ProfileReport, String>>>,
}

impl Drop for TestProfile {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

struct CreateTest {
    test: NewTest,
    /// The subject file (to recompute defaults when the flavour changes).
    subject: PathBuf,
    source: String,
    directory: String,
    methods: Vec<(String, bool)>,
}

impl IdeApp {
    /// Bounded static configuration discovery runs off the render thread. A
    /// request owns its root/config/overlay snapshot; replacement invalidates
    /// publication while retaining the single bounded worker retirement slot.
    pub(in crate::app) fn php_behat_dialog_snapshot(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<rustphp_test::php::behat::Discovery> {
        let project = self.project.as_ref()?;
        let selected = project.run_configs.selected.as_ref().and_then(|name| {
            project
                .run_configs
                .configs
                .iter()
                .find(|cfg| &cfg.name == name)
        })?;
        let config = selected
            .type_options
            .as_ref()
            .filter(|spec| spec.kind == ConfigurationType::Behat)?;
        let cwd = selected
            .working_dir
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| project.root.join(p))
            .unwrap_or_else(|| project.root.clone());
        let mut overlays = rustphp_test::php::behat::Overlays::new();
        let mut bytes = 0usize;
        for tab in &self.tabs {
            if let Some(path) = &tab.state.path {
                let name = path.to_string_lossy();
                if name.ends_with(".yml")
                    || name.ends_with(".yaml")
                    || name.ends_with(".yml.dist")
                    || name.ends_with(".yaml.dist")
                    || name.ends_with(".php") && name.contains("behat")
                {
                    let text = tab.state.doc.text();
                    bytes = bytes.saturating_add(text.len());
                    if bytes > 1024 * 1024 || overlays.len() >= 64 {
                        self.php_tests.behat = None;
                        return None;
                    }
                    overlays.insert(path.clone(), text);
                }
            }
        }
        let request = BehatDiscoveryRequest {
            root: project.root.clone(),
            cwd,
            configuration: config.php.test_configuration.clone(),
            overlays,
        };
        let changed = self
            .php_tests
            .behat
            .as_ref()
            .is_none_or(|job| job.request != request);
        if changed && self.php_tests.behat.is_some() {
            let job = self.php_tests.behat.as_mut()?;
            job.request = request.clone();
            job.snapshot = None;
            job.refreshed = std::time::Instant::now() - std::time::Duration::from_secs(2);
        }
        if self.php_tests.behat.is_none() {
            self.php_tests.behat = Some(BehatDiscoveryJob {
                request: request.clone(),
                snapshot: None,
                receiver: None,
                refreshed: std::time::Instant::now() - std::time::Duration::from_secs(2),
            });
        }
        let job = self.php_tests.behat.as_mut()?;
        if let Some(receiver) = &job.receiver {
            match receiver.try_recv() {
                Ok((completed, snapshot)) => {
                    job.publish(completed, snapshot);
                    job.receiver = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => job.receiver = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if job.snapshot.as_ref().is_some_and(|s| !s.disk_is_current()) {
            job.snapshot = None;
        }
        if job.receiver.is_none() && job.refreshed.elapsed() >= std::time::Duration::from_secs(1) {
            let (sender, receiver) = std::sync::mpsc::channel();
            let request = job.request.clone();
            std::thread::spawn(move || {
                let snapshot = rustphp_test::php::behat::discover_at(
                    &request.root,
                    &request.cwd,
                    &request.configuration,
                    &request.overlays,
                );
                let stable =
                    snapshot.is_current(&request.root, &request.configuration, &request.overlays);
                let _ = sender.send((request, stable.then_some(snapshot)));
            });
            job.receiver = Some(receiver);
            job.refreshed = std::time::Instant::now();
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        job.snapshot.clone()
    }

    fn configure_php_test_coverage(
        &mut self,
        name: &str,
        php: &mut PhpTestOptions,
        driver: CoverageDriver,
    ) {
        let sequence = NEXT_PHP_COVERAGE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let file = Settings::system_dir().join("php-coverage").join(format!(
            "{}-{}.xml",
            std::process::id(),
            sequence
        ));
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&file);
        self.php_tests.profile = None;
        php.profile_dir = None;
        php.coverage = Some(driver);
        php.coverage_file = Some(file.clone());
        php.debug = None;
        self.php_tests.coverage = Some((file, name.to_string(), driver));
    }

    /// PHPUnit / Pest configurations run in the Test Runner. Returns true when consumed.
    pub(super) fn launch_php_tests(
        &mut self,
        cfg: &RunConfig,
        mode: crate::run_context::RunMode,
    ) -> bool {
        use crate::run_context::RunMode;
        let Some(spec) = cfg
            .type_options
            .clone()
            .filter(|spec| spec.kind.is_php_test())
        else {
            return false;
        };
        if !matches!(
            mode,
            RunMode::Run | RunMode::Debug | RunMode::Coverage | RunMode::Profile
        ) {
            self.set_status(format!("{} is not available for PHP tests", mode.label()));
            return true;
        }
        if !self.save_all() {
            return true;
        }
        let root = self.project_root();
        let framework = match spec.kind {
            ConfigurationType::Pest => Framework::Pest,
            ConfigurationType::Codeception => Framework::Codeception,
            ConfigurationType::Behat => Framework::Behat,
            ConfigurationType::PhpSpec => Framework::PhpSpec,
            ConfigurationType::Infection => Framework::Infection,
            _ => Framework::PhpUnit,
        };
        let (selected, frameworks) =
            match effective_test_frameworks(&root, &spec.php.interpreter_id) {
                Ok(settings) => settings,
                Err(error) => {
                    self.set_status(error);
                    return true;
                }
            };
        let mut php = frameworks.framework_options(
            framework,
            &spec.php.test_configuration,
            &spec.php.test_bootstrap,
            &spec.php.test_groups,
            &spec.php.test_suite,
        );
        php.behat_profile = spec.php.behat_profile.clone();
        php.interpreter = selected.unwrap_or_default();
        php.framework_defaults_applied = true;
        php.directives = spec
            .php
            .directives
            .iter()
            .map(|d| (d.name.clone(), d.value.clone()))
            .collect();
        if mode == RunMode::Coverage {
            self.configure_php_test_coverage(&cfg.name, &mut php, frameworks.coverage_driver);
        }
        if mode == RunMode::Debug {
            let selected_interpreter = self
                .php_registry()
                .interpreters
                .find(&php.interpreter)
                .cloned();
            let kind = self.php_debugger_kind(selected_interpreter.as_ref());
            php.debugger_kind = Some(kind);
            php.debug = Some(self.php_test_debug_started_kind(
                &cfg.name,
                kind,
                selected_interpreter.as_ref(),
            ));
        }
        if mode == RunMode::Profile {
            if let Err(error) = self.configure_php_test_profile(&cfg.name, &root, &mut php) {
                self.set_status(error);
                return true;
            }
        }
        let launch = self.launch_cfg(cfg);
        let (env, errors) = launch.load_env(&root);
        if let Some(error) = errors.into_iter().next() {
            self.set_status(error);
        }
        let options = TestRunOptions {
            inherit_environment: cfg.workflow.inherit_environment,
            env: env.into_iter().collect(),
            cwd: launch.working_dir.clone(),
            interpreter_options: RunConfig::split_args(&launch.interpreter_options),
            collect_runtime_types: false,
            php: Some(php),
        };
        let targets: Vec<String> = Some(spec.target.trim())
            .filter(|t| !t.is_empty())
            .map(|t| vec![t.to_string()])
            .unwrap_or_default();
        let mut args = spec.arguments.clone();
        args.extend(RunConfig::split_args(&launch.parameters));
        let interpreter = if spec.executable.as_os_str().is_empty() {
            PathBuf::from("php")
        } else {
            spec.executable.clone()
        };
        self.bottom = Some(BottomTool::Tests);
        if let Err(error) =
            self.test_panel
                .start_with(framework, &interpreter, &root, targets, args, options)
        {
            self.php_tests.coverage = None;
            self.php_tests.profile = None;
            self.set_status(error);
        } else if let Some(profile) = &mut self.php_tests.profile {
            profile.epoch = self.test_panel.next_id;
        }
        true
    }

    /// The Tests tool window's Coverage action reuses the PHP runner and
    /// imports its Clover report; it must not launch Python's coverage.py.
    pub(super) fn measure_php_tests(&mut self, last: LastRun, targets: Vec<String>, profile: bool) {
        if self.project_safe_mode() {
            self.set_status("Trust the project before measuring tests");
            return;
        }
        if !self.save_all() {
            return;
        }
        let mut options = last.options.clone();
        let php = options.php.get_or_insert_with(PhpTestOptions::default);
        let selected =
            framework_settings::resolve_framework_options(&last.root, last.framework, php);
        let selected = match selected {
            Ok(selected) => selected,
            Err(error) => {
                self.set_status(error);
                return;
            }
        };
        let default_driver = if matches!(last.framework, Framework::PhpUnit | Framework::Pest) {
            PhpTestFrameworks::load(&last.root)
                .effective(
                    selected
                        .as_ref()
                        .map(|interpreter| interpreter.name.as_str()),
                )
                .coverage_driver
        } else {
            CoverageDriver::default()
        };
        let driver = php.coverage.unwrap_or(default_driver);
        let name = format!("{} tests", last.framework.label());
        if profile {
            if let Err(error) = self.configure_php_test_profile(
                &name,
                &last.root,
                options.php.get_or_insert_with(PhpTestOptions::default),
            ) {
                self.set_status(error);
                return;
            }
        } else {
            self.configure_php_test_coverage(
                &name,
                options.php.get_or_insert_with(PhpTestOptions::default),
                driver,
            );
        }
        self.bottom = Some(BottomTool::Tests);
        if let Err(error) = self.test_panel.start_with(
            last.framework,
            &last.interpreter,
            &last.root,
            targets,
            last.args,
            options,
        ) {
            if let Some((file, _, _)) = self.php_tests.coverage.take() {
                let _ = std::fs::remove_file(file);
            }
            self.php_tests.profile = None;
            self.set_status(error);
        } else if let Some(profile) = &mut self.php_tests.profile {
            profile.epoch = self.test_panel.next_id;
        }
    }

    fn configure_php_test_profile(
        &mut self,
        name: &str,
        root: &Path,
        php: &mut PhpTestOptions,
    ) -> Result<(), String> {
        if self.profiler_panel.is_running() {
            return Err(crate::i18n::tr_static(
                "Wait for the active profiler before profiling tests",
            )
            .to_string());
        }
        use rustphp_run::php::PhpInterpreterLookup;
        let registry = rustphp_run::php::PhpInterpreterRegistry::load(root);
        let selected = if php.interpreter.trim().is_empty() {
            registry.project_interpreter()
        } else {
            Some(
                registry
                    .interpreter(php.interpreter.trim())
                    .ok_or_else(|| {
                        format!("PHP interpreter '{}' is not configured", php.interpreter)
                    })?,
            )
        };
        let remote = selected.filter(|interpreter| {
            interpreter.target.is_remote()
                && !rustphp_test::php::profile::ephemeral_docker(interpreter)
        });
        let directory = root.join(".rustphp").join("php-test-profiles");
        std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let temporary = tempfile::Builder::new()
            .prefix("session-")
            .tempdir_in(directory)
            .map_err(|e| e.to_string())?;
        let directory = temporary.keep();
        php.coverage = None;
        php.coverage_file = None;
        php.debug = None;
        php.profile_dir = Some(directory.clone());
        self.php_tests.coverage = None;
        self.php_tests.profile = Some(TestProfile {
            root: root.into(),
            directory,
            name: name.into(),
            epoch: self.test_panel.next_id,
            previous_report: self.profiler_panel.report.clone(),
            remote,
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            receiver: None,
        });
        Ok(())
    }

    fn poll_php_test_profile(&mut self) {
        let Some(mut profile) = self.php_tests.profile.take() else {
            return;
        };
        if self.project_root() != profile.root
            || self.test_panel.next_id != profile.epoch
            || self.project_safe_mode()
        {
            return;
        }
        if self.test_panel.is_running() {
            self.php_tests.profile = Some(profile);
            return;
        }
        if profile.receiver.is_none() {
            let (sender, receiver) = std::sync::mpsc::channel();
            let directory = profile.directory.clone();
            let root = profile.root.clone();
            let remote = profile.remote.clone();
            let cancelled = std::sync::Arc::clone(&profile.cancelled);
            std::thread::spawn(move || {
                let result = match remote {
                    Some(interpreter) => rustphp_test::php::profile::load_remote_report(
                        &interpreter,
                        &root,
                        &directory,
                        &cancelled,
                    ),
                    None => rustphp_test::php::profile::load_report(&directory),
                }
                .map_err(|e| e.to_string());
                let _ = sender.send(result);
            });
            profile.receiver = Some(receiver);
        }
        let result = profile.receiver.as_ref().unwrap().try_recv();
        match result {
            Ok(Ok(report)) => {
                if self.profiler_panel.is_running()
                    || self.profiler_panel.report != profile.previous_report
                {
                    self.set_status(crate::i18n::tr_static("Test profiling completed; a newer Profiler view is active. Open the saved test snapshot to inspect it"));
                    return;
                }
                self.profiler_panel.show_report(
                    report,
                    crate::i18n::tr_fmt(
                        "Xdebug PHP test profile: {path}",
                        &[("path", &profile.name)],
                    ),
                );
                self.bottom = Some(BottomTool::Profiler);
            }
            Ok(Err(error)) => self.set_status(crate::i18n::tr_fmt(
                "Cannot profile PHP tests: {error}",
                &[("error", &error)],
            )),
            Err(std::sync::mpsc::TryRecvError::Empty) => self.php_tests.profile = Some(profile),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.set_status(
                crate::i18n::tr_static("Test profile import ended unexpectedly"),
            ),
        }
    }

    /// Debug for PHP tests: listen for PHP debug connections and register a
    /// test launch under a fresh IDE key, so the test process's Xdebug
    /// connection opens a debug session. Returns the `(port, IDE key)` the
    /// run's Xdebug directives use (the defaults when listening failed).
    pub(super) fn php_test_debug_started_kind(
        &mut self,
        name: &str,
        kind: rustphp_run::php::debug_connection::DebuggerKind,
        interpreter: Option<&rustphp_project::php::PhpInterpreter>,
    ) -> (u16, String) {
        match self.php_debug_port(kind) {
            Some(port) => {
                let mappings = interpreter
                    .map(|interpreter| interpreter.mappings(&self.project_root()))
                    .unwrap_or_default();
                let key = self.register_php_test_debug_kind(name, kind, mappings);
                (port, key)
            }
            None => (0, String::new()),
        }
    }

    /// Debug one node of the Tests tool window (PHPUnit / Pest).
    pub(super) fn debug_php_test_node(&mut self, id: String) {
        let Some(last) = self.test_panel.last_run().cloned() else {
            return;
        };
        let mut options = last.options.clone();
        let mut php = options.php.clone().unwrap_or_default();
        php.coverage = None;
        php.profile_dir = None;
        self.php_tests.profile = None;
        let selected_interpreter = self
            .php_registry()
            .interpreters
            .find(&php.interpreter)
            .cloned();
        let kind = self.php_debugger_kind(selected_interpreter.as_ref());
        php.debugger_kind = Some(kind);
        php.debug =
            Some(self.php_test_debug_started_kind(&id, kind, selected_interpreter.as_ref()));
        options.php = Some(php);
        if let Err(error) = self.test_panel.start_with(
            last.framework,
            &last.interpreter,
            &last.root,
            vec![id],
            last.args.clone(),
            options,
        ) {
            self.set_status(error);
        }
    }
}

/// PHPUnit's runner warning when neither PCOV nor Xdebug is loaded (php-code-coverage ≥ 10).
const NO_LINE_COVERAGE_DRIVER: &str =
    "No code coverage driver available that supports line coverage";

/// The status shown when a "Run with Coverage" test run wrote no Clover
/// report: names the driver that failed instead of a generic hint.
fn missing_coverage_message(
    driver: CoverageDriver,
    error: &str,
    no_driver_warning: bool,
) -> String {
    match driver {
        CoverageDriver::Phpdbg => {
            "No coverage report from the PHP test run: phpdbg is not supported by this PHPUnit/php-code-coverage version (the phpdbg driver was removed in php-code-coverage 10); use PCOV or Xdebug in Settings › PHP › Test Frameworks › Coverage driver".to_string()
        }
        driver if no_driver_warning => format!(
            "No coverage report from the PHP test run: PHPUnit found no line-coverage driver ({} is not loaded for this interpreter); install PCOV or Xdebug, or pick another driver in Settings › PHP › Test Frameworks",
            driver.label()
        ),
        driver => format!(
            "No coverage report from the PHP test run ({error}); check that the {} coverage driver is installed",
            driver.label()
        ),
    }
}

impl IdeApp {
    /// Per frame: import the Clover report once a "Run with Coverage" test run ends.
    pub(super) fn poll_php_test_coverage(&mut self) {
        self.poll_php_test_profile();
        if self.test_panel.is_running() {
            return;
        }
        let Some((file, name, driver)) = self.php_tests.coverage.take() else {
            return;
        };
        let root = self.project_root();
        match std::fs::read_to_string(&file)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                rustphp_run::coverage_clover::load_clover_xml(&text, &root)
                    .map_err(|error| error.to_string())
            }) {
            Ok(report) => {
                self.coverage_panel.accept_external(name, report);
                self.set_status("Coverage of the PHP test run is shown in the editor gutter and the Coverage tool window");
            }
            Err(error) => {
                let message = missing_coverage_message(
                    driver,
                    &error,
                    self.test_panel.output_contains(NO_LINE_COVERAGE_DRIVER),
                );
                self.set_status(message);
            }
        }
        let _ = std::fs::remove_file(&file);
    }

    /// Go to Test (Ctrl+Shift+T) on a PHP file: class ↔ PHPUnit/Pest test by
    /// PSR-4 mirroring; offers Create New Test… when there is none.
    pub(super) fn php_go_to_test(&mut self, path: PathBuf) {
        let root = self.project_root();
        let is_test = php_related::is_php_test(&root, &path);
        let targets = if is_test {
            php_related::subject_candidates(&root, &path)
        } else {
            php_related::test_candidates(&root, &path)
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match targets.as_slice() {
            [] if is_test => self.set_status(format!("No test subject found for {name}")),
            [] => self.open_php_create_test(path),
            [one] => {
                let one = one.clone();
                self.mark_nav_jump();
                self.open_file(&one);
            }
            _ => {
                let mut items: Vec<(String, String)> = Vec::new();
                let mut choices: Vec<NavChoice> = Vec::new();
                for target in &targets {
                    let file = target
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    items.push((file, self.display_path(target)));
                    choices.push(NavChoice::GoLine(target.clone(), 0, 0));
                }
                if !is_test {
                    items.push(("Create New Test…".into(), String::new()));
                    choices.push(NavChoice::CreateTest);
                    self.nav.create_test = Some((path.clone(), Vec::new()));
                }
                self.nav.choices = choices;
                let title = if is_test {
                    format!("Choose Test Subject for {name}")
                } else {
                    format!("Choose Test for {name}")
                };
                self.choice = Some(ChoicePopup::new(ChoiceKind::Nav, title, items));
            }
        }
    }

    /// Opens the Create Test dialog for a PHP class file.
    pub(super) fn open_php_create_test(&mut self, subject: PathBuf) {
        let root = self.project_root();
        let source = self
            .tabs
            .iter()
            .find(|tab| tab.state.path.as_deref() == Some(subject.as_path()))
            .map(|tab| tab.state.doc.text())
            .or_else(|| std::fs::read_to_string(&subject).ok())
            .unwrap_or_default();
        let flavour = TestFlavour::default_for(&root);
        let test = NewTest::for_subject(&root, &subject, &source, flavour);
        self.php_tests.create = Some(CreateTest {
            directory: test.directory.display().to_string(),
            methods: test.methods.iter().map(|m| (m.clone(), false)).collect(),
            test,
            subject,
            source,
        });
    }

    /// Per frame: the Create Test dialog.
    pub(super) fn php_create_test_ui(&mut self, ctx: &egui::Context) {
        let Some(state) = &mut self.php_tests.create else {
            return;
        };
        let root = self
            .project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_default();
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        let flavour_before = state.test.flavour;
        egui::Window::new(crate::i18n::tr_static("Create Test"))
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .open(&mut open)
            .show_modal(ctx, |ui| {
                egui::Grid::new("php_create_test")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr_static("Test framework"));
                        ui.horizontal(|ui| {
                            ui.radio_value(
                                &mut state.test.flavour,
                                TestFlavour::PhpUnit,
                                "PHPUnit",
                            );
                            ui.radio_value(&mut state.test.flavour, TestFlavour::Pest, "Pest");
                            ui.radio_value(
                                &mut state.test.flavour,
                                TestFlavour::Cest,
                                "Codeception Cest",
                            );
                            ui.radio_value(&mut state.test.flavour, TestFlavour::Spec, "PHPSpec");
                        });
                        ui.end_row();
                        ui.label(crate::i18n::tr_static("Test class / file name"));
                        ui.text_edit_singleline(&mut state.test.class);
                        ui.end_row();
                        ui.label(crate::i18n::tr_static("Directory"));
                        ui.text_edit_singleline(&mut state.directory);
                        ui.end_row();
                        if state.test.flavour == TestFlavour::PhpUnit {
                            ui.label(crate::i18n::tr_static("Namespace"));
                            ui.text_edit_singleline(&mut state.test.namespace);
                            ui.end_row();
                            ui.label(crate::i18n::tr_static("Superclass"));
                            ui.text_edit_singleline(&mut state.test.superclass);
                            ui.end_row();
                        }
                        ui.label(crate::i18n::tr_static("Generate"));
                        ui.horizontal(|ui| {
                            let (set_up, tear_down) = if state.test.flavour == TestFlavour::Pest {
                                ("beforeEach", "afterEach")
                            } else {
                                ("setUp/@before", "tearDown/@after")
                            };
                            ui.checkbox(&mut state.test.set_up, set_up);
                            ui.checkbox(&mut state.test.tear_down, tear_down);
                        });
                        ui.end_row();
                    });
                ui.separator();
                ui.label(crate::i18n::tr_fmt(
                    "Test methods for {subject}",
                    &[("subject", &state.test.subject)],
                ));
                egui::ScrollArea::vertical()
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for (method, checked) in &mut state.methods {
                            ui.checkbox(checked, format!("{method}()"));
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    create = ui.button(crate::i18n::tr_static("OK")).clicked();
                    cancel = ui.button(crate::i18n::tr_static("Cancel")).clicked();
                });
            });
        if state.test.flavour != flavour_before {
            // Switching the flavour keeps an edited directory but moves the
            // default one (PHPSpec specs live under `spec/`, Cests under tests).
            let previous =
                NewTest::for_subject(&root, &state.subject, &state.source, flavour_before);
            let next =
                NewTest::for_subject(&root, &state.subject, &state.source, state.test.flavour);
            if state.directory.trim() == previous.directory.display().to_string() {
                state.directory = next.directory.display().to_string();
            }
        }
        if cancel || !open {
            self.php_tests.create = None;
            return;
        }
        if !create {
            return;
        }
        let Some(mut state) = self.php_tests.create.take() else {
            return;
        };
        state.test.directory = PathBuf::from(state.directory.trim());
        state.test.methods = state
            .methods
            .iter()
            .filter(|(_, checked)| *checked)
            .map(|(method, _)| method.clone())
            .collect();
        let file = state.test.file();
        if file.exists() {
            self.open_file(&file);
            self.set_status(format!("{} already exists", file.display()));
            return;
        }
        let written = std::fs::create_dir_all(&state.test.directory)
            .and_then(|_| std::fs::write(&file, state.test.source()));
        match written {
            Ok(()) => {
                self.open_file(&file);
                self.set_status(format!("Created {}", file.display()));
            }
            Err(error) => self.set_status(format!("Cannot create {}: {error}", file.display())),
        }
    }

    /// Settings › PHP › Test Frameworks.
    pub(super) fn page_php_test_frameworks(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            ui.label(crate::i18n::tr_static(
                "Open a project to configure its PHP test frameworks.",
            ));
            return;
        };
        if self
            .php_tests
            .settings
            .as_ref()
            .is_none_or(|(owner, _)| owner != &root)
        {
            self.php_tests.settings = Some((root.clone(), PhpTestFrameworks::load(&root)));
            self.php_tests.settings_interpreter.clear();
        }
        let detected = rustphp_test::php::detect_php_framework(&root);
        let mut interpreter_names = rustphp_run::php::PhpInterpreterRegistry::load(&root).names();
        let Some((_, settings)) = &mut self.php_tests.settings else {
            return;
        };
        let before = settings.clone();
        ui.label(
            egui::RichText::new(crate::i18n::tr_fmt(
                "Detected: {framework}. Stored in .rustphp/php-test-frameworks.json; run configurations can override the configuration file, bootstrap, groups and suite.",
                &[("framework", &detected.map(|f| f.label()).unwrap_or(crate::i18n::tr_static("no PHPUnit or Pest")))]
            ))
            .color(dim)
            .small(),
        );
        ui.add_space(6.0);
        interpreter_names.extend(settings.interpreters.keys().cloned());
        interpreter_names.sort();
        interpreter_names.dedup();
        let selected = &mut self.php_tests.settings_interpreter;
        let label = ui.label(crate::i18n::tr_static("PHP interpreter"));
        egui::ComboBox::from_id_salt("php_test_framework_interpreter")
            .selected_text(if selected.is_empty() {
                crate::i18n::tr_static("Project defaults")
            } else {
                selected.as_str()
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    selected,
                    String::new(),
                    crate::i18n::tr_static("Project defaults"),
                );
                for name in interpreter_names {
                    ui.selectable_value(selected, name.clone(), name);
                }
            })
            .combo_labelled(&label);
        if !selected.is_empty() {
            let mut inherit = !settings.interpreters.contains_key(selected.as_str());
            if ui
                .checkbox(
                    &mut inherit,
                    crate::i18n::tr_static("Inherit project defaults"),
                )
                .changed()
            {
                if inherit {
                    settings.inherit(selected);
                } else {
                    settings.customize(selected);
                }
            }
            if ui
                .button(crate::i18n::tr_static("Reset to project defaults"))
                .clicked()
            {
                settings.inherit(selected);
            }
        }
        let editable = selected.is_empty() || settings.interpreters.contains_key(selected.as_str());
        let mut profile = settings
            .effective((!selected.is_empty()).then_some(selected.as_str()))
            .clone();
        ui.add_enabled_ui(editable, |ui| {
            let settings = &mut profile;
            ui.strong(crate::i18n::tr_static("PHPUnit library"));
            ui.horizontal(|ui| {
                ui.radio_value(
                    &mut settings.phpunit_source,
                    PhpUnitSource::Composer,
                    crate::i18n::tr_static("Use Composer autoloader (vendor/bin/phpunit)"),
                );
                ui.radio_value(
                    &mut settings.phpunit_source,
                    PhpUnitSource::Phar,
                    crate::i18n::tr_static("Path to phpunit.phar"),
                );
                ui.radio_value(
                    &mut settings.phpunit_source,
                    PhpUnitSource::Path,
                    crate::i18n::tr_static("Executable / include path"),
                );
            });
            if settings.phpunit_source != PhpUnitSource::Composer {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr_static("Path:"));
                    ui.add(
                        egui::TextEdit::singleline(&mut settings.phpunit_path)
                            .desired_width(380.0)
                            .hint_text("tools/phpunit.phar"),
                    );
                });
            }
            egui::Grid::new("php_test_framework_defaults")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label(crate::i18n::tr_static("Default configuration file"));
                    ui.add(
                        egui::TextEdit::singleline(&mut settings.default_configuration)
                            .desired_width(380.0)
                            .hint_text(crate::i18n::tr_static(
                                "blank: phpunit.xml / phpunit.xml.dist",
                            )),
                    );
                    ui.end_row();
                    ui.label(crate::i18n::tr_static("Default bootstrap file"));
                    ui.add(
                        egui::TextEdit::singleline(&mut settings.default_bootstrap)
                            .desired_width(380.0)
                            .hint_text("vendor/autoload.php"),
                    );
                    ui.end_row();
                    ui.label(crate::i18n::tr_static("Pest executable"));
                    ui.add(
                        egui::TextEdit::singleline(&mut settings.pest_path)
                            .desired_width(380.0)
                            .hint_text(crate::i18n::tr_static("blank: vendor/bin/pest")),
                    );
                    ui.end_row();
                    let label = ui.label(crate::i18n::tr_static("Coverage driver"));
                    egui::ComboBox::from_id_salt("php_coverage_driver")
                        .selected_text(settings.coverage_driver.label())
                        .show_ui(ui, |ui| {
                            for driver in CoverageDriver::ALL {
                                ui.selectable_value(
                                    &mut settings.coverage_driver,
                                    driver,
                                    driver.label(),
                                );
                            }
                        })
                        .combo_labelled(&label);
                    ui.end_row();
                    ui.label(crate::i18n::tr_static("Parallel"));
                    ui.checkbox(
                        &mut settings.parallel,
                        crate::i18n::tr_static("Run in parallel (ParaTest / pest --parallel)"),
                    );
                    ui.end_row();
                });
            ui.add_space(8.0);
            for (title, tool, executable, configuration) in [
                (
                    "Codeception",
                    &mut settings.codeception,
                    "blank: vendor/bin/codecept",
                    "blank: codeception.yml",
                ),
                (
                    "Behat",
                    &mut settings.behat,
                    "blank: vendor/bin/behat",
                    "blank: behat.yml / behat.yml.dist",
                ),
                (
                    "PHPSpec",
                    &mut settings.phpspec,
                    "blank: vendor/bin/phpspec",
                    "blank: phpspec.yml / .phpspec.yml",
                ),
                (
                    "Infection",
                    &mut settings.infection,
                    "blank: vendor/bin/infection",
                    "blank: infection.json5 / infection.json",
                ),
            ] {
                ui.strong(crate::i18n::tr_static(title));
                egui::Grid::new(("php_test_framework_runner", title))
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr_static("Executable"));
                        ui.add(
                            egui::TextEdit::singleline(&mut tool.executable)
                                .desired_width(380.0)
                                .hint_text(crate::i18n::tr(executable)),
                        );
                        ui.end_row();
                        ui.label(crate::i18n::tr_static("Default configuration file"));
                        ui.add(
                            egui::TextEdit::singleline(&mut tool.configuration)
                                .desired_width(380.0)
                                .hint_text(crate::i18n::tr(configuration)),
                        );
                        ui.end_row();
                    });
                ui.add_space(4.0);
            }
        });
        if editable {
            if selected.is_empty() {
                settings.defaults = profile;
            } else {
                settings.interpreters.insert(selected.clone(), profile);
            }
        }
        if *settings != before {
            if let Err(error) = settings.save(&root) {
                self.set_status(format!("Cannot save the test framework settings: {error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_context::{self, GutterTarget, RunMode};

    #[test]
    fn test_profile_import_preserves_reports_and_rejects_stale_generations() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        let previous = rustphp_run::profile::ProfileReport {
            engine: "previous".into(),
            ..Default::default()
        };
        app.profiler_panel.report = Some(previous.clone());
        let mut options = PhpTestOptions {
            debug: Some((9003, "test".into())),
            coverage: Some(CoverageDriver::Xdebug),
            ..Default::default()
        };
        app.configure_php_test_profile("unit tests", root, &mut options)
            .unwrap();
        assert!(options.profile_dir.is_some());
        assert!(options.coverage.is_none() && options.debug.is_none());
        assert_eq!(app.profiler_panel.report, Some(previous.clone()));
        let (sender, receiver) = std::sync::mpsc::channel();
        app.php_tests.profile.as_mut().unwrap().receiver = Some(receiver);
        let report = rustphp_run::profile::ProfileReport {
            engine: "xdebug".into(),
            total_calls: 3,
            ..Default::default()
        };
        sender.send(Ok(report.clone())).unwrap();
        app.poll_php_test_profile();
        assert_eq!(app.profiler_panel.report, Some(report));
        assert_eq!(app.bottom, Some(BottomTool::Profiler));
        app.configure_php_test_profile("stale", root, &mut options)
            .unwrap();
        let cancelled = app.php_tests.profile.as_ref().unwrap().cancelled.clone();
        app.test_panel.next_id += 1;
        app.poll_php_test_profile();
        assert!(app.php_tests.profile.is_none());
        assert!(cancelled.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn failed_test_profile_import_keeps_previous_profile() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        let previous = rustphp_run::profile::ProfileReport {
            engine: "previous".into(),
            ..Default::default()
        };
        app.profiler_panel.report = Some(previous.clone());
        app.configure_php_test_profile("broken", root, &mut PhpTestOptions::default())
            .unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        app.php_tests.profile.as_mut().unwrap().receiver = Some(receiver);
        sender.send(Err("No Xdebug snapshot".into())).unwrap();
        app.poll_php_test_profile();
        assert_eq!(app.profiler_panel.report, Some(previous));
        assert!(app.php_tests.profile.is_none());
    }

    /// The PHPUnit/Pest fixture project (`rustphp-test/tests/fixtures/php/project`
    /// with Composer dependencies installed).
    fn fixture() -> Option<PathBuf> {
        let dir = std::env::var_os("RUSTPHP_PHP_TEST_PROJECT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/rustpy-work/tmp/p3fx"));
        dir.join("vendor/bin/phpunit").is_file().then_some(dir)
    }

    #[test]
    fn missing_clover_report_names_the_failed_driver() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        let mut options = PhpTestOptions::default();
        app.configure_php_test_coverage("unit tests", &mut options, CoverageDriver::Phpdbg);
        assert_eq!(options.coverage, Some(CoverageDriver::Phpdbg));
        // PHPUnit 13 ran under phpdbg: a runner warning and no Clover file.
        app.test_panel
            .push_output(&format!("1) {NO_LINE_COVERAGE_DRIVER}"), false);
        app.poll_php_test_coverage();
        let status = app.status.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        assert!(
            status.contains("phpdbg is not supported by this PHPUnit/php-code-coverage version")
                && status.contains("use PCOV or Xdebug"),
            "{status}"
        );
        assert!(app.php_tests.coverage.is_none());

        let message = missing_coverage_message(CoverageDriver::Pcov, "No such file", true);
        assert!(
            message.contains("no line-coverage driver (PCOV is not loaded"),
            "{message}"
        );
        let message = missing_coverage_message(CoverageDriver::Xdebug, "No such file", false);
        assert!(
            message.contains("(No such file)") && message.contains("Xdebug coverage driver"),
            "{message}"
        );
    }

    #[test]
    fn php_coverage_reports_have_unique_paths_across_windows() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut first = super::super::php_run_ui::tests::app_with_project(root);
        let mut second = super::super::php_run_ui::tests::app_with_project(root);
        first.configure_php_test_coverage(
            "first",
            &mut PhpTestOptions::default(),
            CoverageDriver::Xdebug,
        );
        second.configure_php_test_coverage(
            "second",
            &mut PhpTestOptions::default(),
            CoverageDriver::Xdebug,
        );
        assert_ne!(
            first.php_tests.coverage.as_ref().unwrap().0,
            second.php_tests.coverage.as_ref().unwrap().0,
            "simultaneous test windows must not overwrite each other's Clover output"
        );
    }

    fn wait(app: &mut IdeApp) {
        let start = std::time::Instant::now();
        while app.test_panel.is_running() && start.elapsed().as_secs() < 120 {
            app.test_panel.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app.test_panel.poll();
    }

    #[test]
    fn test_window_coverage_of_pest_uses_clover_without_python_coverage_runner() {
        let Some(root) = fixture().filter(|root| root.join("vendor/bin/pest").is_file()) else {
            eprintln!("SKIP Pest Coverage action: installed Pest fixture unavailable");
            return;
        };
        let Ok(php) = which::which("php") else {
            eprintln!("SKIP Pest Coverage action: PHP CLI unavailable");
            return;
        };
        if !rustphp_debug::php::launch::xdebug_available(&php) {
            eprintln!("SKIP Pest Coverage action: Xdebug extension unavailable");
            return;
        }
        let test_file = root.join("tests/Pest/CalcPestTest.php");
        let cfg = run_context::config_for_target(
            &root,
            &test_file,
            &GutterTarget::Test {
                id: "tests/Pest/CalcPestTest.php::it adds numbers".into(),
                name: "it adds numbers".into(),
                kind: rustphp_test::TestKind::Function,
            },
        );
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.launch_context(cfg, RunMode::Run);
        wait(&mut app);
        assert_eq!(app.test_panel.commit_check_result(), Some(Ok(())));

        // The Tests window's Coverage action must reuse the PHP runner, not
        // lower the last run to `php -m coverage run ...`.
        app.measure_test_run(false, None);
        assert_eq!(app.bottom, Some(BottomTool::Tests));
        assert!(
            app.coverage_panel.run.is_none(),
            "Python coverage runner started"
        );
        assert!(
            app.php_tests.coverage.is_some(),
            "Clover import was not scheduled"
        );
        let last = app.test_panel.last_run().unwrap();
        assert_eq!(last.framework, Framework::Pest);
        assert_eq!(
            last.options.php.as_ref().unwrap().coverage,
            Some(CoverageDriver::Auto),
            "the Test Frameworks default driver (Auto: PCOV, Xdebug, phpdbg)"
        );
        assert_eq!(
            last.targets,
            ["tests/Pest/CalcPestTest.php::it adds numbers"]
        );
        wait(&mut app);
        assert_eq!(app.test_panel.commit_check_result(), Some(Ok(())));
        app.poll_php_test_coverage();
        assert!(app.php_tests.coverage.is_none());
        assert!(app.coverage_panel.run.is_none());
        assert!(app.coverage_panel.report.as_ref().is_some_and(|report| {
            report
                .file(&root.join("src/Calc.php"))
                .is_some_and(|file| file.executed.contains(&8))
        }));
        assert!(app
            .coverage_panel
            .lines_for(&root.join("src/Calc.php"))
            .iter()
            .any(|(line, _)| *line == 7));

        app.measure_test_run(true, None);
        assert!(
            app.profiler_panel.run.is_none(),
            "Python profiler started for Pest"
        );
    }

    #[test]
    fn gutter_tests_run_phpunit_with_coverage_in_the_test_runner() {
        let Some(root) = fixture() else { return };
        let test_file = root.join("tests/Unit/CalcTest.php");
        let text = std::fs::read_to_string(&test_file).unwrap();
        let targets = run_context::php_gutter_targets(&root, &test_file, &text);
        let class = "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest";
        let ids: Vec<(usize, String)> = targets
            .iter()
            .filter_map(|(line, target)| match target {
                GutterTarget::Test { id, .. } => Some((*line, id.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(ids[0], (8, class.to_string()));
        assert!(ids.contains(&(10, format!("{class}::testAddPasses"))));
        assert!(ids.contains(&(37, format!("{class}::testSums"))));
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        // ▶ on testAddFails: one failed test, in the Tests tool window.
        let cfg = run_context::config_for_target(
            &root,
            &test_file,
            &GutterTarget::Test {
                id: format!("{class}::testAddFails"),
                name: "testAddFails".into(),
                kind: rustphp_test::TestKind::Function,
            },
        );
        assert_eq!(cfg.name, "CalcTest::testAddFails (PHPUnit)");
        app.launch_context(cfg, RunMode::Run);
        assert_eq!(app.bottom, Some(BottomTool::Tests));
        wait(&mut app);
        assert_eq!(
            app.test_panel.last_run().map(|run| run.framework),
            Some(Framework::PhpUnit)
        );
        let check = app.test_panel.commit_check_result().unwrap();
        assert!(check.is_err_and(|e| e.contains("1 failures")));
        // Run with Coverage on the passing test: Clover → Coverage view and gutter.
        let cfg = run_context::config_for_target(
            &root,
            &test_file,
            &GutterTarget::Test {
                id: format!("{class}::testAddPasses"),
                name: "testAddPasses".into(),
                kind: rustphp_test::TestKind::Function,
            },
        );
        app.launch_context(cfg, RunMode::Coverage);
        wait(&mut app);
        assert_eq!(app.test_panel.commit_check_result(), Some(Ok(())));
        app.poll_php_test_coverage();
        let report = app
            .coverage_panel
            .report
            .clone()
            .expect("coverage imported");
        let calc = root.join("src/Calc.php");
        assert!(report.file(&calc).is_some_and(|f| f.executed == [8]));
        assert!(
            !app.coverage_panel.lines_for(&calc).is_empty(),
            "gutter marks"
        );
        // Debug: the run connects to the IDE's listener under its own IDE key
        // and stops at the breakpoint in the code under test.
        app.settings_ui.php.ensure_loaded(Some(&root));
        app.settings_ui.php.project.debug.xdebug_ports = vec![0];
        app.breakpoints.toggle(&calc, 8);
        app.debug_php_test_node(format!("{class}::testAddPasses"));
        let php = app
            .test_panel
            .last_run()
            .unwrap()
            .options
            .php
            .clone()
            .unwrap();
        let (port, key) = php.debug.clone().expect("debug directives");
        assert_eq!(Some(port), app.php_debug_listening);
        assert!(key.starts_with("RUSTPHP-TEST-"), "{key}");
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        loop {
            assert!(
                start.elapsed().as_secs() < 60,
                "no stop: {:?} {:?}",
                app.status,
                app.debug.as_ref().map(|d| d.state.clone())
            );
            app.test_panel.poll();
            app.poll_php_debug(&ctx);
            if let Some(session) = app.debug.as_mut() {
                session.poll();
                if session.is_stopped() && !session.frames.is_empty() {
                    assert_eq!(session.frames[0].path.as_deref(), Some(calc.as_path()));
                    assert_eq!(session.frames[0].line, 8);
                    assert_eq!(session.frames[0].name, "App\\Calc->add");
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app.debug.as_mut().unwrap().stop();
        wait(&mut app);
        app.breakpoints.toggle(&calc, 8);
    }

    #[test]
    fn go_to_test_and_create_test_for_php_classes() {
        let dir = crate::run_context::tests::ScratchDir::new("php-create-test");
        let root = dir.0.clone();
        std::fs::write(
            root.join("composer.json"),
            r#"{"autoload":{"psr-4":{"App\\":"src/"}},"autoload-dev":{"psr-4":{"Tests\\":"tests/"}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join("src/Shop")).unwrap();
        let subject = root.join("src/Shop/Cart.php");
        std::fs::write(
            &subject,
            "<?php\nnamespace App\\Shop;\n\nclass Cart\n{\n    public function add(): void {}\n}\n",
        )
        .unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(&root);
        app.php_go_to_test(subject.clone());
        let state = app.php_tests.create.as_mut().expect("Create Test offered");
        assert_eq!(state.test.namespace, "Tests\\Shop");
        state.methods[0].1 = true;
        // OK: write the file through the dialog's own code path.
        let mut state = app.php_tests.create.take().unwrap();
        state.test.directory = PathBuf::from(&state.directory);
        state.test.methods = vec!["add".into()];
        let file = state.test.file();
        std::fs::create_dir_all(&state.test.directory).unwrap();
        std::fs::write(&file, state.test.source()).unwrap();
        assert_eq!(file, root.join("tests/Shop/CartTest.php"));
        app.php_go_to_test(subject.clone());
        assert!(app
            .tabs
            .iter()
            .any(|tab| tab.state.path.as_deref() == Some(file.as_path())));
        app.php_go_to_test(file.clone());
        assert!(app
            .tabs
            .iter()
            .any(|tab| tab.state.path.as_deref() == Some(subject.as_path())));
        let _ = std::fs::remove_dir_all(&root);
    }
    fn framework_fixture(root: &Path) {
        use rustphp_project::php::{PhpInterpreter, PhpInterpreterList, PhpProjectSettings};
        PhpInterpreterList {
            interpreters: vec![
                PhpInterpreter::local("Fixture PHP A", "/fixture/php-a"),
                PhpInterpreter::local("Fixture PHP B", "/fixture/php-b"),
            ],
        }
        .save(&rustphp_project::php::project_store_path(root))
        .unwrap();
        let mut project = PhpProjectSettings::default();
        project.interpreter = Some("Fixture PHP A".into());
        project.save(root).unwrap();
        let mut settings = PhpTestFrameworks::default();
        settings.defaults.phpunit_source = PhpUnitSource::Phar;
        settings.defaults.phpunit_path = "project.phar".into();
        settings.defaults.default_bootstrap = "project.php".into();
        settings.customize("Fixture PHP A");
        settings
            .interpreters
            .get_mut("Fixture PHP A")
            .unwrap()
            .phpunit_path = "a.phar".into();
        settings.customize("Fixture PHP B");
        settings
            .interpreters
            .get_mut("Fixture PHP B")
            .unwrap()
            .phpunit_path = "b.phar".into();
        settings.save(root).unwrap();
    }

    #[test]
    fn framework_ui_resolves_project_and_explicit_interpreters_before_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        framework_fixture(root);
        let (name, profile) = effective_test_frameworks(root, "").unwrap();
        assert_eq!(name.as_deref(), Some("Fixture PHP A"));
        assert_eq!(profile.phpunit_path, "a.phar");
        let (_, profile) = effective_test_frameworks(root, "Fixture PHP B").unwrap();
        assert_eq!(profile.phpunit_path, "b.phar");
        assert!(effective_test_frameworks(root, "missing interpreter").is_err());
        for framework in [
            Framework::Codeception,
            Framework::Behat,
            Framework::PhpSpec,
            Framework::Infection,
        ] {
            let (_, profile) = effective_test_frameworks(root, "Fixture PHP B").unwrap();
            let options =
                profile.framework_options(framework, "custom.xml", "custom.php", "fast", "Unit");
            assert!(
                options.runner.is_none(),
                "the PHPUnit phar never runs {framework:?}"
            );
            assert_eq!(options.configuration, Some("custom.xml".into()));
            assert_eq!(options.bootstrap, Some("custom.php".into()));
        }
    }

    #[test]
    fn framework_settings_page_lists_every_php_test_framework() {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        let ctx = egui::Context::default();
        let mut seen = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(f32::INFINITY)
                        .show(ui, |ui| app.page_php_test_frameworks(ui))
                });
            });
            output.textures_delta.clear();
            seen.clear();
            for clipped in &output.shapes {
                texts(&clipped.shape, &mut seen);
            }
        }
        for title in [
            "PHPUnit library",
            "Pest executable",
            "Codeception",
            "Behat",
            "PHPSpec",
            "Infection",
        ] {
            let title = crate::i18n::tr(title);
            assert!(
                seen.iter().any(|t| t.as_str() == title.as_ref()),
                "{title}: {seen:?}"
            );
        }
    }

    #[test]
    fn framework_settings_page_preserves_inherited_and_independent_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        framework_fixture(root);
        let mut settings = PhpTestFrameworks::load(root);
        settings.inherit("Fixture PHP A");
        settings.save(root).unwrap();
        let before = std::fs::read(framework_settings::settings_path(root)).unwrap();
        let mut app = super::super::php_run_ui::tests::app_with_project(root);
        let ctx = egui::Context::default();
        for selected in ["Fixture PHP A", "Fixture PHP B", ""] {
            app.php_tests.settings = Some((root.to_path_buf(), settings.clone()));
            app.php_tests.settings_interpreter = selected.into();
            let mut output = ctx.run_ui(Default::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.page_php_test_frameworks(ui));
            });
            // This headless fixture has no renderer to upload/free the atlas.
            // Retire its payload before assertions can unwind the output.
            output.textures_delta.clear();
            assert_eq!(app.php_tests.settings.as_ref().unwrap().1, settings);
        }
        assert_eq!(
            std::fs::read(framework_settings::settings_path(root)).unwrap(),
            before
        );
    }
}

#[cfg(test)]
mod behat_discovery_tests {
    use super::*;
    #[test]
    fn pending_old_project_or_overlay_result_cannot_supply_current_choices() {
        let old = BehatDiscoveryRequest {
            root: "/old".into(),
            cwd: "/old".into(),
            configuration: String::new(),
            overlays: Default::default(),
        };
        let mut current = old.clone();
        current.root = "/new".into();
        current.cwd = "/new".into();
        let mut job = BehatDiscoveryJob {
            request: current.clone(),
            snapshot: None,
            receiver: None,
            refreshed: std::time::Instant::now(),
        };
        job.publish(old, Some(Default::default()));
        assert!(job.snapshot.is_none());
        let mut edited = current.clone();
        edited
            .overlays
            .insert("/new/behat.yml".into(), "ci: {}".into());
        job.request = edited.clone();
        job.publish(current, Some(Default::default()));
        assert!(job.snapshot.is_none());
        job.publish(edited, Some(Default::default()));
        assert!(job.snapshot.is_some());
    }
}
