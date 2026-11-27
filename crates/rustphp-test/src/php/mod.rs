//! PHPUnit and Pest (roadmap §3.4): static discovery, run planning, the
//! TeamCity output parser, coverage drivers and Go to Test.
//!
//! Test ids follow the node-id shape of the other frameworks, relative to
//! the project root, with `::` between parts:
//! * PHPUnit: `tests/Unit/CalcTest.php::Tests\Unit\CalcTest::testAdd`, data
//!   sets `…::testSums["one plus one"]` / `…::testSums[#0]`;
//! * Pest: `tests/Feature/X.php::it adds`, inside `describe('math')` blocks
//!   `tests/Feature/X.php::math::it adds`, datasets `…::it adds["(1, 2)"]`.
pub mod behat;
mod debug;
pub mod discover;
pub mod profile;
pub mod related;
pub mod report;
pub mod settings;
pub mod teamcity;

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

pub use discover::{
    discover_pest, discover_pest_in_project, discover_php_file, discover_php_project,
    discover_phpunit, is_php_test_file, PhpTest,
};
pub use teamcity::{id_from_location, parse_message, TeamCityParser};

use crate::{Framework, TestEvent, TestRun, TestRunOptions};

/// How line coverage is collected for "Run with Coverage".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverageDriver {
    /// Pick a driver for the interpreter when the run starts: PCOV when it
    /// is loaded, else Xdebug when it is loaded or its extension is
    /// installed, else phpdbg (see [`CoverageDriver::resolve`]).
    #[default]
    Auto,
    /// Xdebug 3 (`xdebug.mode=coverage`; loaded with `-dzend_extension=xdebug` when needed).
    Xdebug,
    /// PCOV (`-dpcov.enabled=1 -dpcov.directory=<root>`; loaded with `-dextension=pcov` when needed).
    Pcov,
    /// phpdbg (`phpdbg -qrr`; PHPUnit ≤ 9 / php-code-coverage ≤ 9 only).
    Phpdbg,
}

impl CoverageDriver {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Xdebug, Self::Pcov, Self::Phpdbg];
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (PCOV, Xdebug, phpdbg)",
            Self::Xdebug => "Xdebug",
            Self::Pcov => "PCOV",
            Self::Phpdbg => "phpdbg",
        }
    }

    /// The concrete driver of `Auto` for an interpreter: PCOV when loaded,
    /// else Xdebug when loaded or installed (`xdebug.so` next to the other
    /// extensions), else phpdbg. Other drivers resolve to themselves.
    pub fn resolve(self, pcov_loaded: bool, xdebug_available: bool) -> Self {
        match self {
            Self::Auto if pcov_loaded => Self::Pcov,
            Self::Auto if xdebug_available => Self::Xdebug,
            Self::Auto => Self::Phpdbg,
            other => other,
        }
    }

    /// Resolves `Auto` by probing a local PHP (`php -m`, then whether
    /// `-dzend_extension=xdebug` loads).
    pub fn detect(self, php: &Path, prefix: &[String]) -> Self {
        if self != Self::Auto {
            return self;
        }
        let pcov = has_module(php, prefix, "pcov");
        let xdebug = !pcov
            && (has_module(php, prefix, "xdebug") || {
                let mut with_xdebug = prefix.to_vec();
                with_xdebug.push("-dzend_extension=xdebug".into());
                has_module(php, &with_xdebug, "xdebug")
            });
        self.resolve(pcov, xdebug)
    }
}

/// Why phpdbg cannot produce line coverage with the project's PHPUnit:
/// php-code-coverage 10 (PHPUnit 10) removed the phpdbg driver, so PHPUnit
/// reports "No code coverage driver available" and writes no Clover file.
/// `None` when the installed version is unknown or still supports phpdbg.
pub fn phpdbg_unsupported(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("vendor/composer/installed.json")).ok()?;
    let installed: serde_json::Value = serde_json::from_str(&text).ok()?;
    let packages = installed
        .get("packages")
        .and_then(|p| p.as_array())
        .or_else(|| installed.as_array())?;
    let version_of = |name: &str| {
        packages
            .iter()
            .find(|p| p["name"].as_str() == Some(name))
            .and_then(|p| p["version"].as_str())
            .map(|v| v.trim_start_matches('v').to_string())
    };
    let major = |version: &str| {
        version
            .split('.')
            .next()
            .and_then(|m| m.parse::<u32>().ok())
            .unwrap_or(0)
    };
    let coverage = version_of("phpunit/php-code-coverage");
    let phpunit = version_of("phpunit/phpunit");
    let unsupported = coverage.as_deref().is_some_and(|v| major(v) >= 10)
        || (coverage.is_none() && phpunit.as_deref().is_some_and(|v| major(v) >= 10));
    unsupported.then(|| {
        let versions = [
            phpunit.map(|v| format!("PHPUnit {v}")),
            coverage.map(|v| format!("php-code-coverage {v}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" / ");
        format!(
            "phpdbg is not supported by this PHPUnit/php-code-coverage version ({versions}: the phpdbg driver was removed in php-code-coverage 10); use PCOV or Xdebug as the coverage driver"
        )
    })
}

/// PHPUnit / Pest process options (from Settings › PHP › Test Frameworks and
/// the run configuration).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhpTestOptions {
    /// Configured PHP interpreter name (blank: the project interpreter, else `php` on PATH).
    pub interpreter: String,
    /// PHPUnit/Pest script or `phpunit.phar` (blank: `vendor/bin/…`, then `phpunit.phar`, then PATH).
    pub runner: Option<PathBuf>,
    /// `--configuration` (blank: PHPUnit finds `phpunit.xml(.dist)` itself).
    pub configuration: Option<PathBuf>,
    /// `--bootstrap`.
    pub bootstrap: Option<PathBuf>,
    /// `--testsuite`.
    pub test_suite: String,
    /// Behat --profile (blank: runtime default).
    pub behat_profile: String,
    /// `--group` / `--exclude-group`.
    pub groups: Vec<String>,
    pub exclude_groups: Vec<String>,
    /// `-d name=value` interpreter directives.
    pub directives: Vec<(String, String)>,
    /// Run with coverage through this driver, writing Clover XML to `coverage_file`.
    pub coverage: Option<CoverageDriver>,
    pub coverage_file: Option<PathBuf>,
    /// IDE-owned Xdebug profile output directory (local PHPUnit/Pest only).
    pub profile_dir: Option<PathBuf>,
    /// Pest `--parallel` / ParaTest (`vendor/bin/paratest`) for PHPUnit.
    pub parallel: bool,
    /// An explicit serial/parallel request, distinct from inherited defaults.
    pub parallel_override: Option<bool>,
    /// Framework paths and parallel mode have already been resolved for a run.
    pub framework_defaults_applied: bool,
    /// Debug seam (the Xdebug client is owned by the debugger): localhost for
    /// local PHP, target-aware host/owned forwarding for remote interpreters.
    pub debug: Option<(u16, String)>,
    pub debugger_kind: Option<rustphp_run::php::debug_connection::DebuggerKind>,
}

/// The test framework a PHP project uses: Pest when `pestphp/pest` is
/// required or installed, else PHPUnit when available.
pub fn detect_php_framework(root: &Path) -> Option<Framework> {
    let composer = std::fs::read_to_string(root.join("composer.json")).unwrap_or_default();
    let manifest: serde_json::Value = serde_json::from_str(&composer).unwrap_or_default();
    let requires = |name: &str| {
        ["require", "require-dev"]
            .iter()
            .any(|section| manifest[*section].get(name).is_some())
    };
    if requires("pestphp/pest") || root.join("vendor/bin/pest").is_file() {
        Some(Framework::Pest)
    } else if requires("phpunit/phpunit")
        || root.join("vendor/bin/phpunit").is_file()
        || root.join("phpunit.phar").is_file()
        || root.join("phpunit.xml").is_file()
        || root.join("phpunit.xml.dist").is_file()
    {
        Some(Framework::PhpUnit)
    } else {
        None
    }
}

/// The framework of one file: Pest files call `it()`/`test()` without a test class.
pub fn file_framework(root: &Path, path: &Path, source: &str) -> Framework {
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let no_classes = discover_phpunit(source, &rel).is_empty();
    if no_classes
        && (!discover_pest(source, &rel).is_empty()
            || detect_php_framework(root) == Some(Framework::Pest))
    {
        Framework::Pest
    } else {
        Framework::PhpUnit
    }
}

/// The runner script: explicit, else `vendor/bin/{pest,phpunit}`, else
/// `phpunit.phar`; `None` means `phpunit`/`pest` on PATH.
pub fn runner_script(
    root: &Path,
    framework: Framework,
    options: &PhpTestOptions,
) -> Option<PathBuf> {
    if let Some(runner) = options
        .runner
        .as_ref()
        .filter(|r| !r.as_os_str().is_empty())
    {
        return Some(if runner.is_absolute() {
            runner.clone()
        } else {
            root.join(runner)
        });
    }
    let name = match framework {
        Framework::Pest => "pest",
        _ if options.parallel && root.join("vendor/bin/paratest").is_file() => "paratest",
        _ => "phpunit",
    };
    let vendor = root.join("vendor").join("bin").join(name);
    if vendor.is_file() {
        return Some(vendor);
    }
    let phar = root.join("phpunit.phar");
    (framework == Framework::PhpUnit && phar.is_file()).then_some(phar)
}

/// PCRE-escapes `text` for a PHPUnit / Pest `--filter`.
fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#/-".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The `--filter` alternative selecting one test id (without the file part).
fn filter_for(framework: Framework, id: &str) -> Option<String> {
    let mut parts: Vec<&str> = id.split("::").collect();
    if parts.len() < 2 {
        return None;
    }
    parts.remove(0);
    let last = parts.pop()?;
    let (name, data_set) = match last.find('[') {
        Some(index) if last.ends_with(']') => {
            (&last[..index], Some(&last[index + 1..last.len() - 1]))
        }
        _ => (last, None),
    };
    let data = match data_set {
        Some(set) => format!(" with data set {}$", regex_escape(set)),
        None => "(?: with data set .*)?$".to_string(),
    };
    Some(match framework {
        Framework::Pest => {
            let mut text = String::new();
            for group in &parts {
                text.push_str(&regex_escape(&format!("`{group}` → ")));
            }
            text.push_str(&regex_escape(name));
            text.push_str(&data);
            if data_set.is_none() {
                // The id may also be a `describe` group: everything inside it.
                let mut group = String::new();
                for outer in &parts {
                    group.push_str(&regex_escape(&format!("`{outer}` → ")));
                }
                group.push_str(&regex_escape(&format!("`{name}` → ")));
                text = format!("{text}|{group}");
            }
            text
        }
        _ => {
            if parts.is_empty() {
                // A class: all of its tests.
                return Some(format!("{}::", regex_escape(name)));
            }
            format!(
                "{}::{}{}",
                regex_escape(&parts.join("::")),
                regex_escape(name),
                data
            )
        }
    })
}

/// Path arguments and the `--filter` for test targets (ids, files or directories).
pub fn target_args(
    framework: Framework,
    root: &Path,
    targets: &[String],
) -> (Vec<String>, Option<String>) {
    let mut paths: Vec<String> = Vec::new();
    let mut filters: Vec<String> = Vec::new();
    let mut whole_file = false;
    for target in targets {
        let relative = target
            .strip_prefix(&format!("{}/", root.display()))
            .unwrap_or(target);
        let file = relative.split("::").next().unwrap_or(relative).to_string();
        if !paths.contains(&file) {
            paths.push(file);
        }
        match relative
            .contains("::")
            .then(|| filter_for(framework, relative))
            .flatten()
        {
            Some(filter) => filters.push(filter),
            None => whole_file = true,
        }
    }
    let filter = (!whole_file && !filters.is_empty()).then(|| {
        if framework == Framework::Pest {
            filters.join("|")
        } else {
            format!("/(?:{})/", filters.join("|"))
        }
    });
    (paths, filter)
}

/// Is the extension loaded in this PHP (`php -m`)?
fn has_module(php: &Path, prefix: &[String], module: &str) -> bool {
    let mut command = std::process::Command::new(php);
    command.args(prefix).arg("-m");
    command
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.trim().eq_ignore_ascii_case(module))
        })
        .unwrap_or(false)
}

/// Program, arguments and extra environment of a PHP test process.
pub type PhpCommand = (PathBuf, Vec<String>, Vec<(String, String)>);

/// The PHP command line (`php [-d…] runner --teamcity …`) of a run, before
/// wrapping for a remote interpreter. `php` is the local executable;
/// `xdebug_loaded` / `pcov_loaded` say which coverage extensions it already
/// has (see [`PhpTestOptions::coverage`], resolved from `Auto` by the caller).
#[allow(clippy::too_many_arguments)]
pub fn command_args(
    framework: Framework,
    php: &Path,
    root: &Path,
    targets: &[String],
    extra_args: &[String],
    options: &PhpTestOptions,
    xdebug_loaded: bool,
    pcov_loaded: bool,
) -> anyhow::Result<PhpCommand> {
    profile::validate(framework, options, extra_args)?;
    let mut program = php.to_path_buf();
    let mut args: Vec<String> = Vec::new();
    let mut env: Vec<(String, String)> = Vec::new();
    for (name, value) in &options.directives {
        if !name.trim().is_empty() {
            args.push(format!("-d{}={value}", name.trim()));
        }
    }
    let load_xdebug = |args: &mut Vec<String>| {
        if !xdebug_loaded {
            args.push("-dzend_extension=xdebug".into());
        }
    };
    if let Some((port, key)) = &options.debug {
        let kind = options
            .debugger_kind
            .unwrap_or(rustphp_run::php::debug_connection::DebuggerKind::Xdebug3);
        if kind != rustphp_run::php::debug_connection::DebuggerKind::ZendDebugger {
            load_xdebug(&mut args);
        }
        args.extend(rustphp_run::php::debug_connection::directives(
            kind,
            "127.0.0.1",
            *port,
            key,
            options.coverage == Some(CoverageDriver::Xdebug),
        )?);
        env.extend(debug::local_environment(options)?);
    }
    if let Some(directory) = &options.profile_dir {
        args.extend(rustphp_run::php::xdebug_profile::profile_options(
            directory,
            !xdebug_loaded,
        ));
        env.push(("XDEBUG_MODE".into(), "profile".into()));
    }
    match (options.coverage, options.debug.is_some()) {
        (Some(CoverageDriver::Xdebug), false) => {
            load_xdebug(&mut args);
            args.push("-dxdebug.mode=coverage".into());
            env.push(("XDEBUG_MODE".into(), "coverage".into()));
        }
        (Some(CoverageDriver::Pcov), _) => {
            // Loading an extension twice is a PHP warning on every run.
            if !pcov_loaded {
                args.push("-dextension=pcov".into());
            }
            args.push("-dpcov.enabled=1".into());
            args.push(format!("-dpcov.directory={}", root.display()));
        }
        (Some(CoverageDriver::Phpdbg), _) => {
            // phpdbg next to php (php8.4 → phpdbg8.4), else on PATH.
            let name = php
                .file_name()
                .map(|n| n.to_string_lossy().replace("php", "phpdbg"))
                .unwrap_or_else(|| "phpdbg".into());
            let sibling = php.with_file_name(&name);
            program = if sibling.is_file() {
                sibling
            } else {
                PathBuf::from("phpdbg")
            };
            args.insert(0, "-qrr".into());
        }
        _ => {}
    }
    match runner_script(root, framework, options) {
        Some(script) => args.push(script.to_string_lossy().into_owned()),
        None => {
            // A runner on PATH is its own program (its shebang picks PHP).
            let name = if framework == Framework::Pest {
                "pest"
            } else {
                "phpunit"
            };
            let found = which::which(name)
                .with_context(|| format!("{name} not found: install it with Composer (vendor/bin/{name}) or set it in Settings › PHP › Test Frameworks"))?;
            args.push(found.to_string_lossy().into_owned());
        }
    }
    args.push("--teamcity".into());
    if framework == Framework::Pest {
        args.push("--colors=never".into());
        if options.parallel {
            args.push("--parallel".into());
        }
    }
    if let Some(configuration) = &options.configuration {
        args.extend([
            "--configuration".into(),
            configuration.to_string_lossy().into_owned(),
        ]);
    }
    if let Some(bootstrap) = &options.bootstrap {
        args.extend([
            "--bootstrap".into(),
            bootstrap.to_string_lossy().into_owned(),
        ]);
    }
    if !options.test_suite.trim().is_empty() {
        args.extend(["--testsuite".into(), options.test_suite.trim().into()]);
    }
    for group in &options.groups {
        args.extend(["--group".into(), group.clone()]);
    }
    for group in &options.exclude_groups {
        args.extend(["--exclude-group".into(), group.clone()]);
    }
    if options.coverage.is_some() {
        if let Some(file) = &options.coverage_file {
            args.extend([
                "--coverage-clover".into(),
                file.to_string_lossy().into_owned(),
            ]);
        }
    }
    let (paths, filter) = target_args(framework, root, targets);
    if let Some(filter) = filter {
        args.extend(["--filter".into(), filter]);
    }
    args.extend(extra_args.iter().cloned());
    args.extend(paths);
    Ok((program, args, env))
}

fn quote(arg: &str) -> String {
    if arg.contains(' ') || arg.is_empty() {
        format!("\"{arg}\"")
    } else {
        arg.to_string()
    }
}

/// Starts a PHPUnit / Pest run (see [`TestRun::start_with`]). `interpreter`
/// is the local PHP executable used when no configured interpreter applies.
pub(crate) fn start(
    id: u64,
    framework: Framework,
    interpreter: &Path,
    root: &Path,
    targets: &[String],
    extra_args: &[String],
    options: &TestRunOptions,
) -> anyhow::Result<TestRun> {
    let mut php_options = options.php.clone().unwrap_or_default();
    let configured = settings::resolve_framework_options(root, framework, &mut php_options)
        .map_err(anyhow::Error::msg)?;
    php_options.debugger_kind = configured
        .as_ref()
        .and_then(|interpreter| interpreter.debugger_kind)
        .or(php_options.debugger_kind);
    let remote = configured
        .as_ref()
        .filter(|i| i.target.is_remote())
        .cloned();
    if php_options.debug.is_some()
        && remote.as_ref().is_some_and(|interpreter| {
            matches!(
                interpreter.target,
                rustphp_project::php::PhpTarget::Docker(_)
                    | rustphp_project::php::PhpTarget::ContainerExec(_)
                    | rustphp_project::php::PhpTarget::Compose(_)
                    | rustphp_project::php::PhpTarget::Wsl(_)
            )
        })
    {
        anyhow::ensure!(rustphp_project::php::PhpProjectSettings::load(root).debug.accept_external,
            "Enable accepting external PHP debug connections before debugging container or WSL tests");
    }
    let local_php = match &configured {
        Some(interpreter) if !interpreter.target.is_remote() => PathBuf::from(&interpreter.php),
        _ if !interpreter.as_os_str().is_empty() => interpreter.to_path_buf(),
        _ => PathBuf::from("php"),
    };
    let interpreter_options: Vec<String> = configured
        .as_ref()
        .filter(|i| !i.target.is_remote())
        .map(|i| {
            i.php_prefix(php_options.debug.is_some())
                .into_iter()
                .skip(1)
                .collect()
        })
        .unwrap_or_default();
    if let Some(directory) = &php_options.profile_dir {
        profile::validate(framework, &php_options, extra_args)?;
        std::fs::create_dir_all(directory)?;
    }
    if php_options.coverage == Some(CoverageDriver::Auto) {
        // A remote interpreter cannot be probed: Xdebug, like the debugger.
        php_options.coverage = Some(if remote.is_some() {
            CoverageDriver::Xdebug
        } else {
            CoverageDriver::Auto.detect(&local_php, &interpreter_options)
        });
    }
    if php_options.coverage == Some(CoverageDriver::Phpdbg) && remote.is_none() {
        if let Some(reason) = phpdbg_unsupported(root) {
            anyhow::bail!(reason);
        }
    }
    let xdebug_loaded = (php_options.profile_dir.is_some()
        || php_options.coverage == Some(CoverageDriver::Xdebug)
        || php_options.debug.is_some())
        && remote.is_none()
        && has_module(&local_php, &interpreter_options, "xdebug");
    let pcov_loaded = php_options.coverage == Some(CoverageDriver::Pcov)
        && remote.is_none()
        && has_module(&local_php, &interpreter_options, "pcov");
    let reporter_dir = tempfile::Builder::new()
        .prefix("rustphp-phptest-")
        .tempdir()
        .context("cannot create a temporary directory for the test run")?;
    let (program, mut args, env, report) = if uses_reports(framework) {
        report_command(
            framework,
            &local_php,
            root,
            targets,
            extra_args,
            &php_options,
            xdebug_loaded || remote.is_some(),
            reporter_dir.path(),
        )?
    } else {
        let (program, args, env) = command_args(
            framework,
            &local_php,
            root,
            targets,
            extra_args,
            &php_options,
            xdebug_loaded || remote.is_some(),
            pcov_loaded,
        )?;
        (program, args, env, None)
    };
    args.splice(0..0, interpreter_options.iter().cloned());
    args.splice(0..0, options.interpreter_options.iter().cloned());
    let cwd = options
        .cwd
        .as_ref()
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| {
            if d.is_absolute() {
                d.clone()
            } else {
                root.join(d)
            }
        })
        .unwrap_or_else(|| root.to_path_buf());
    if (php_options.profile_dir.is_some() || php_options.debug.is_some())
        && remote.is_none()
        && (php_options.parallel
            || extra_args
                .iter()
                .any(|a| a == "--parallel" || a.starts_with("--parallel=")))
    {
        let flags: Vec<String> = args
            .iter()
            .filter(|a| {
                a.starts_with("-dxdebug.")
                    || a.starts_with("-dzend_debugger.")
                    || a.starts_with("-dzend_extension=")
            })
            .cloned()
            .collect();
        profile::worker_arguments(&mut args, &flags, cfg!(windows));
    }
    let mut mapper = rustphp_run::php::PathMapper::default();
    let mut transport_command = None;
    let (program, args, cwd, mut env) = match &remote {
        Some(interpreter) => {
            let command = if let Some(directory) = &php_options.profile_dir {
                profile::prepare_remote_output(interpreter, root, directory)?;
                profile::remote_command(interpreter, root, &cwd, &args, &env, options)?
            } else if php_options.debug.is_some() {
                {
                    let mut resolved = options.clone();
                    resolved.php = Some(php_options.clone());
                    debug::remote_command(interpreter, root, &cwd, &args, &env, &resolved)?
                }
            } else {
                interpreter
                    .command_line(root, &args, Some(&cwd))
                    .map_err(anyhow::Error::msg)?
            };
            transport_command = Some(command.clone());
            let mappings = interpreter.mappings(root);
            mapper = rustphp_run::php::PathMapper::new(
                mappings
                    .iter()
                    .map(|m| (m.local.to_str().unwrap_or_default(), m.remote.as_str())),
            );
            let mut all_env = env;
            all_env.extend(command.env);
            (
                command.program,
                command.args,
                command.cwd.unwrap_or(cwd),
                all_env,
            )
        }
        None => (program, args, cwd, env),
    };
    env.extend(options.env.iter().cloned());
    if php_options.debug.is_some() {
        env.extend(debug::local_environment(&php_options)?);
    }
    // A launch environment must not silently disable the requested profiler.
    if php_options.profile_dir.is_some() {
        env.push(("XDEBUG_MODE".into(), "profile".into()));
    }

    let command_line =
        if (php_options.profile_dir.is_some() || php_options.debug.is_some()) && remote.is_some() {
            // Remote env assignments can contain secrets. Keep those assignments
            // out of the Test Runner header and retained run history output.
            format!(
                "{}: remote Xdebug test {} (environment omitted)",
                framework.label(),
                if php_options.debug.is_some() {
                    "debug"
                } else {
                    "profile"
                }
            )
        } else {
            std::iter::once(program.to_string_lossy().into_owned())
                .chain(args.iter().cloned())
                .map(|a| quote(&a))
                .collect::<Vec<_>>()
                .join(" ")
        };
    let mut cmd = std::process::Command::new(&program);
    if !options.inherit_environment {
        cmd.env_clear();
    }
    cmd.args(&args).current_dir(&cwd).envs(env);
    let credentials = transport_command
        .as_ref()
        .map(|command| command.prepare_credentials(&mut cmd))
        .transpose()
        .map_err(anyhow::Error::msg)?
        .flatten();
    // Statically known tests appear in the tree before they run.
    let pending: Vec<TestEvent> = Vec::new();
    let mode = match report {
        Some(report) => crate::runner::Mode::Report(Box::new(report)),
        None => {
            let mut parser = TeamCityParser::new(root);
            if !mapper.is_empty() {
                parser.set_mapper(mapper);
            }
            crate::runner::Mode::TeamCity(Box::new(parser))
        }
    };
    TestRun::spawn_owned(
        id,
        framework,
        cmd,
        command_line,
        root,
        &program,
        mode,
        pending,
        reporter_dir,
        None,
        credentials,
    )
}

/// Frameworks whose results come from report files (JUnit, Infection JSON).
pub fn uses_reports(framework: Framework) -> bool {
    matches!(
        framework,
        Framework::Codeception | Framework::Behat | Framework::PhpSpec | Framework::Infection
    )
}

/// All PHP test frameworks the project has installed or configured.
pub fn detect_php_frameworks(root: &Path) -> Vec<Framework> {
    let mut found: Vec<Framework> = detect_php_framework(root).into_iter().collect();
    let bin = |name: &str| root.join("vendor/bin").join(name).is_file();
    if bin("codecept")
        || root.join("codeception.yml").is_file()
        || root.join("codeception.dist.yml").is_file()
    {
        found.push(Framework::Codeception);
    }
    if bin("behat")
        || behat::candidates()
            .iter()
            .any(|path| root.join(path).is_file())
    {
        found.push(Framework::Behat);
    }
    if bin("phpspec")
        || root.join("phpspec.yml").is_file()
        || root.join("phpspec.yml.dist").is_file()
    {
        found.push(Framework::PhpSpec);
    }
    if bin("infection")
        || root.join("infection.json5").is_file()
        || root.join("infection.json").is_file()
        || root.join("infection.json.dist").is_file()
    {
        found.push(Framework::Infection);
    }
    found
}

/// The framework that runs a test file: Codeception for Cests and
/// `Codeception\Test\Unit` classes, PHPSpec for specs, Behat for features,
/// else PHPUnit/Pest ([`file_framework`]).
pub fn framework_for_file(root: &Path, path: &Path, source: &str) -> Framework {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let installed = detect_php_frameworks(root);
    if name.ends_with(".feature") {
        return Framework::Behat;
    }
    if installed.contains(&Framework::Codeception)
        && (name.ends_with("Cest.php") || source.contains("Codeception\\Test\\Unit"))
    {
        return Framework::Codeception;
    }
    if installed.contains(&Framework::PhpSpec)
        && (name.ends_with("Spec.php") || source.contains("ObjectBehavior"))
    {
        return Framework::PhpSpec;
    }
    file_framework(root, path, source)
}

fn method_line(root: &Path, file: &str, method: &str) -> Option<usize> {
    std::fs::read_to_string(root.join(file))
        .ok()?
        .lines()
        .position(|line| line.contains(&format!("function {method}(")))
        .map(|index| index + 1)
}

/// Program, arguments, environment and report of a report-based run.
type ReportCommand = (
    PathBuf,
    Vec<String>,
    Vec<(String, String)>,
    Option<report::ReportRun>,
);

/// The command line of a Codeception / Behat / PHPSpec / Infection run and
/// the report it writes into `dir`.
#[allow(clippy::too_many_arguments)]
fn report_command(
    framework: Framework,
    php: &Path,
    root: &Path,
    targets: &[String],
    extra_args: &[String],
    options: &PhpTestOptions,
    xdebug_loaded: bool,
    dir: &Path,
) -> anyhow::Result<ReportCommand> {
    let mut args: Vec<String> = options
        .directives
        .iter()
        .filter(|(name, _)| !name.trim().is_empty())
        .map(|(name, value)| format!("-d{}={value}", name.trim()))
        .collect();
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some((port, key)) = &options.debug {
        if !xdebug_loaded {
            args.push("-dzend_extension=xdebug".into());
        }
        args.extend([
            "-dxdebug.mode=debug".into(),
            "-dxdebug.start_with_request=yes".into(),
            "-dxdebug.client_host=127.0.0.1".into(),
            format!("-dxdebug.client_port={port}"),
            format!("-dxdebug.idekey={key}"),
        ]);
        env.extend(debug::local_environment(options)?);
    } else if options.coverage == Some(CoverageDriver::Xdebug)
        && framework == Framework::Codeception
    {
        if !xdebug_loaded {
            args.push("-dzend_extension=xdebug".into());
        }
        args.push("-dxdebug.mode=coverage".into());
        env.push(("XDEBUG_MODE".into(), "coverage".into()));
    }
    let name = match framework {
        Framework::Codeception => "codecept",
        Framework::Behat => "behat",
        Framework::PhpSpec => "phpspec",
        _ => "infection",
    };
    let script = options
        .runner
        .as_ref()
        .filter(|r| !r.as_os_str().is_empty())
        .map(|r| {
            if r.is_absolute() {
                r.clone()
            } else {
                root.join(r)
            }
        })
        .or_else(|| Some(root.join("vendor").join("bin").join(name)).filter(|p| p.is_file()))
        .or_else(|| which::which(name).ok())
        .with_context(|| {
            format!("{name} not found: install it with Composer (vendor/bin/{name})")
        })?;
    args.push(script.to_string_lossy().into_owned());
    let mut report = report::ReportRun::new(framework, root);
    let ids: Vec<&String> = targets.iter().filter(|t| t.contains("::")).collect();
    let paths: Vec<String> = targets
        .iter()
        .map(|t| t.split("::").next().unwrap_or(t).to_string())
        .collect();
    match framework {
        Framework::Codeception => {
            let xml = dir.join("codeception.xml");
            args.extend([
                "run".into(),
                "--no-colors".into(),
                "--no-interaction".into(),
            ]);
            args.push(format!("--xml={}", xml.display()));
            if let Some(config) = &options.configuration {
                args.extend(["-c".into(), config.to_string_lossy().into_owned()]);
            }
            for group in &options.groups {
                args.extend(["-g".into(), group.clone()]);
            }
            if options.coverage.is_some() {
                if let Some(file) = &options.coverage_file {
                    args.push(format!("--coverage-xml={}", file.display()));
                }
            }
            args.extend(extra_args.iter().cloned());
            match (ids.as_slice(), paths.as_slice()) {
                ([id], _) => {
                    let parts: Vec<&str> = id.split("::").collect();
                    args.push(format!("{}:{}", parts[0], parts.last().unwrap_or(&"")));
                }
                (ids, _) if ids.len() > 1 => {
                    // `--filter` needs the suite (`tests/Unit/…` → `Unit`).
                    if let Some(suite) = paths.first().and_then(|path| {
                        let mut parts = path.split('/');
                        let (_, suite) = (parts.next()?, parts.next()?);
                        root.join("tests")
                            .join(format!("{suite}.suite.yml"))
                            .is_file()
                            .then(|| suite.to_string())
                    }) {
                        args.push(suite);
                    }
                    let methods: Vec<String> = ids
                        .iter()
                        .filter_map(|id| id.rsplit("::").next())
                        .map(regex_escape)
                        .collect();
                    args.push(format!("--filter=/({})$/", methods.join("|")));
                }
                (_, [path, ..]) => args.push(path.clone()),
                _ if !options.test_suite.trim().is_empty() => {
                    args.push(options.test_suite.trim().to_string())
                }
                _ => {}
            }
            report.junit.push(xml);
        }
        Framework::Behat => {
            args.extend(behat::selection_arguments(options));
            let out = dir.join("behat");
            args.extend([
                "--no-colors".into(),
                "--no-interaction".into(),
                "--no-snippets".into(),
                "--format=progress".into(),
                "--out=std".into(),
                "--format=junit".into(),
                format!("--out={}", out.display()),
            ]);
            args.extend(extra_args.iter().cloned());
            if ids.len() == 1 {
                let parts: Vec<&str> = ids[0].split("::").collect();
                let text = std::fs::read_to_string(root.join(parts[0])).unwrap_or_default();
                match parts
                    .last()
                    .and_then(|name| report::scenario_line(&text, name))
                {
                    Some(line) if parts.len() >= 3 => args.push(format!("{}:{line}", parts[0])),
                    _ => args.push(parts[0].to_string()),
                }
                // One outline row runs as row #1 of its own run.
                if let Some((base, row)) = ids[0].rsplit_once(" #") {
                    if row != "1" && row.chars().all(|c| c.is_ascii_digit()) {
                        report
                            .rename
                            .push((format!("{base} #1"), ids[0].to_string()));
                    }
                }
            } else if ids.len() > 1 {
                let names: Vec<String> = ids
                    .iter()
                    .filter_map(|id| id.rsplit("::").next())
                    .map(|name| regex_escape(name.rsplit_once(" #").map_or(name, |(base, _)| base)))
                    .collect();
                args.push(format!("--name=/^({})$/", names.join("|")));
                let files: std::collections::BTreeSet<&String> = paths.iter().collect();
                if files.len() == 1 {
                    args.push(paths[0].clone());
                }
            } else if let Some(path) = paths.first() {
                args.push(path.clone());
            }
            report.junit.push(out);
        }
        Framework::PhpSpec => {
            args.extend([
                "run".into(),
                "--no-interaction".into(),
                "--format=junit".into(),
            ]);
            if let Some(config) = &options.configuration {
                args.push(format!("--config={}", config.display()));
            }
            args.extend(extra_args.iter().cloned());
            let files: std::collections::BTreeSet<&String> = paths.iter().collect();
            if ids.len() == 1 {
                let parts: Vec<&str> = ids[0].split("::").collect();
                match parts.last().and_then(|m| method_line(root, parts[0], m)) {
                    Some(line) if parts.len() >= 3 => args.push(format!("{}:{line}", parts[0])),
                    _ => args.push(parts[0].to_string()),
                }
            } else if files.len() == 1 {
                args.push(paths[0].clone());
            }
            report.junit_stdout = true;
        }
        _ => {
            let gitlab = dir.join("infection.json");
            let summary = dir.join("summary.json");
            args.extend([
                "--no-interaction".into(),
                "--no-progress".into(),
                format!("--logger-gitlab={}", gitlab.display()),
                format!("--logger-summary-json={}", summary.display()),
                format!(
                    "--logger-html={}",
                    root.join(".rustphp")
                        .join("infection-report.html")
                        .display()
                ),
            ]);
            if !xdebug_loaded && options.coverage != Some(CoverageDriver::Pcov) {
                // The initial test run needs a coverage driver.
                args.push(
                    "--initial-tests-php-options=-dzend_extension=xdebug -dxdebug.mode=coverage"
                        .into(),
                );
            }
            if let Some(config) = &options.configuration {
                args.push(format!("--configuration={}", config.display()));
            }
            if !paths.is_empty() {
                args.push(format!("--filter={}", paths.join(",")));
            }
            args.extend(extra_args.iter().cloned());
            report.gitlab = Some(gitlab);
            report.summary = Some(summary);
        }
    }
    let _ = std::fs::create_dir_all(root.join(".rustphp"));
    Ok((php.to_path_buf(), args, env, Some(report)))
}

#[cfg(test)]
mod tests;
