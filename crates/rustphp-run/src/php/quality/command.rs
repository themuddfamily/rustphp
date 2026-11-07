//! Command lines of the quality tools (analysis, fix, format) on a local or
//! remote PHP interpreter, and running them with a timeout.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::{tool_executable, Finding, QualityTool, ToolConfig};
use crate::php::{PathMapper, PhpInterpreterLookup};

/// What a tool is run for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose<'a> {
    /// Report problems in these files (or directories).
    Analyze(&'a [PathBuf]),
    /// Rewrite this file in place.
    Fix(&'a Path),
}

/// A prepared tool process.
#[derive(Clone)]
pub struct ToolCommand {
    pub tool: QualityTool,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Remote → local paths of the reported files.
    pub mapper: PathMapper,
    /// Safe key only; passwords are supplied by an owned askpass bridge.
    pub password_key: Option<String>,
    /// Unsaved formatter source travels through stdin, never command arguments.
    pub input: Option<Vec<u8>>,
}

impl std::fmt::Debug for ToolCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolCommand")
            .field("tool", &self.tool)
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("password_key", &self.password_key)
            .field("input_bytes", &self.input.as_ref().map(Vec::len))
            .finish_non_exhaustive()
    }
}

impl ToolCommand {
    fn transport(&self) -> rustphp_project::php::CommandLine {
        rustphp_project::php::CommandLine {
            program: self.program.clone(),
            args: self.args.clone(),
            cwd: Some(self.cwd.clone()),
            env: self.env.clone(),
            password_key: self.password_key.clone(),
        }
    }

    pub fn to_command(&self) -> Command {
        self.transport().to_command()
    }

    pub fn prepare_credentials(
        &self,
        process: &mut Command,
    ) -> Result<Option<rustphp_project::php::credentials::SshPasswordBridge>, String> {
        self.transport().prepare_credentials(process)
    }

    pub(crate) fn prepare_credentials_with_helper(
        &self,
        process: &mut Command,
        helper: &Path,
    ) -> Result<Option<rustphp_project::php::credentials::SshPasswordBridge>, String> {
        self.transport()
            .prepare_credentials_with_helper(process, helper)
    }

    pub fn command_line(&self) -> String {
        std::iter::once(self.program.to_string_lossy().into_owned())
            .chain(self.args.iter().cloned())
            .map(|arg| {
                if arg.contains(' ') {
                    format!("\"{arg}\"")
                } else {
                    arg
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Output of a finished tool process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

fn path_arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The tool's own arguments (after the executable).
pub fn tool_args(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    purpose: Purpose,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let custom = config.config.trim();
    let files: Vec<String> = match purpose {
        Purpose::Analyze(files) => files.iter().map(|f| path_arg(f)).collect(),
        Purpose::Fix(file) => vec![path_arg(file)],
    };
    let analyze = matches!(purpose, Purpose::Analyze(_));
    match tool {
        QualityTool::Phpcs => {
            if analyze {
                args.extend(["--report=json".into(), "-q".into(), "--no-colors".into()]);
            } else {
                args.extend(["-q".into(), "--no-colors".into()]);
            }
            if !custom.is_empty() {
                args.push(format!("--standard={custom}"));
            } else if super::detected_config(root, tool).is_none() {
                let standard = if config.ruleset.trim().is_empty() {
                    "PSR12"
                } else {
                    config.ruleset.trim()
                };
                args.push(format!("--standard={standard}"));
            }
            if !config.installed_paths.trim().is_empty() {
                args.extend([
                    "--runtime-set".into(),
                    "installed_paths".into(),
                    config.installed_paths.trim().into(),
                ]);
            }
            args.extend(files);
        }
        QualityTool::PhpCsFixer => {
            args.push("fix".into());
            if analyze {
                args.extend(["--dry-run".into(), "--format=json".into(), "--diff".into()]);
            }
            args.extend([
                "--using-cache=no".into(),
                "--show-progress=none".into(),
                "--no-interaction".into(),
            ]);
            if !custom.is_empty() {
                args.push(format!("--config={custom}"));
            } else if super::detected_config(root, tool).is_none() {
                let rules = if config.ruleset.trim().is_empty() {
                    "@PSR12"
                } else {
                    config.ruleset.trim()
                };
                args.push(format!("--rules={rules}"));
            }
            if config.allow_risky {
                args.push("--allow-risky=yes".into());
            }
            args.push("--path-mode=override".into());
            args.extend(files);
        }
        QualityTool::Phpstan => {
            args.extend([
                "analyse".into(),
                "--error-format=json".into(),
                "--no-progress".into(),
                "--no-interaction".into(),
            ]);
            let has_config = !custom.is_empty() || super::detected_config(root, tool).is_some();
            if !custom.is_empty() {
                args.push(format!("--configuration={custom}"));
            }
            if !config.level.trim().is_empty() && (!has_config || config.override_level) {
                args.push(format!("--level={}", config.level.trim()));
            }
            if !config.memory_limit.trim().is_empty() {
                args.push(format!("--memory-limit={}", config.memory_limit.trim()));
            }
            if !config.autoload.trim().is_empty() {
                args.push(format!("--autoload-file={}", config.autoload.trim()));
            }
            args.extend(files);
        }
        QualityTool::Psalm => {
            args.extend(["--output-format=json".into(), "--no-progress".into()]);
            if !custom.is_empty() {
                args.push(format!("--config={custom}"));
            }
            args.push(format!("--show-info={}", config.show_info));
            if config.threads > 1 {
                args.push(format!("--threads={}", config.threads));
            }
            if config.find_unused && files.is_empty() {
                args.push("--find-unused-code".into());
            }
            args.extend(files);
        }
        QualityTool::Phpmd => {
            args.push(files.join(","));
            args.push("json".into());
            // PHPMD has no configuration lookup: a project `phpmd.xml` is its ruleset.
            let project = super::detected_config(root, tool)
                .filter(|_| custom.is_empty() && config.ruleset.trim().is_empty());
            args.push(if !custom.is_empty() {
                custom.to_string()
            } else if let Some(project) = project {
                path_arg(&project)
            } else if config.ruleset.trim().is_empty() {
                "cleancode,codesize,unusedcode,naming".into()
            } else {
                config.ruleset.trim().to_string()
            });
        }
        QualityTool::Rector => {
            args.push("process".into());
            if analyze {
                args.extend(["--dry-run".into(), "--output-format=json".into()]);
            } else {
                args.push("--no-diffs".into());
            }
            args.push("--no-progress-bar".into());
            if !custom.is_empty() {
                args.push(format!("--config={custom}"));
            }
            args.extend(files);
        }
        QualityTool::Deptrac => {
            args.extend([
                "analyse".into(),
                "--formatter=json".into(),
                "--no-progress".into(),
                "--no-interaction".into(),
            ]);
            if !custom.is_empty() {
                args.push(format!("--config-file={custom}"));
            }
        }
        QualityTool::Pint => {
            if analyze {
                args.extend(["--test".into(), "--format=json".into()]);
            }
            if !custom.is_empty() {
                args.push(format!("--config={custom}"));
            } else if !config.ruleset.trim().is_empty() && !root.join("pint.json").is_file() {
                args.push(format!("--preset={}", config.ruleset.trim()));
            }
            args.extend(files);
        }
    }
    args
}

/// Is `path` a PHP script to run with the interpreter (a Composer proxy, `.phar`)?
fn php_script(path: &Path) -> bool {
    if path.extension().is_some_and(|e| e == "phar" || e == "php") {
        return true;
    }
    let mut head = [0u8; 64];
    let read = std::fs::File::open(path)
        .and_then(|mut file| file.read(&mut head))
        .unwrap_or(0);
    let head = String::from_utf8_lossy(&head[..read]);
    head.starts_with("<?php")
        || (head.starts_with("#!") && head.lines().next().is_some_and(|l| l.contains("php")))
}

pub(super) fn remote_arg(
    interpreter: &rustphp_project::php::PhpInterpreter,
    root: &Path,
    arg: String,
) -> String {
    let map = |path: &str| {
        interpreter
            .map_to_remote(root, Path::new(path))
            .unwrap_or_else(|| path.into())
    };
    if let Some((name, value)) = arg.split_once('=') {
        if Path::new(value).is_absolute() {
            return format!("{name}={}", map(value));
        }
    }
    if Path::new(&arg).is_absolute() {
        map(&arg)
    } else {
        arg
    }
}

/// The tool process for `purpose`, on the configured interpreter.
pub fn tool_command(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    purpose: Purpose,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
) -> Result<ToolCommand, String> {
    let name = match purpose {
        Purpose::Fix(_) => tool.fixer_binary(),
        Purpose::Analyze(_) => tool.binary(),
    };
    // An explicit phpcs path implies its sibling phpcbf for fixes.
    let explicit = match (tool, purpose) {
        (QualityTool::Phpcs, Purpose::Fix(_)) if !config.path.trim().is_empty() => {
            Path::new(config.path.trim())
                .with_file_name("phpcbf")
                .to_string_lossy()
                .into_owned()
        }
        _ => config.path.clone(),
    };
    let executable = tool_executable(root, name, &explicit, trusted).ok_or_else(|| {
        format!(
            "{} not found: install it with Composer (vendor/bin/{name}) or set its path in Settings › PHP › Quality Tools",
            tool.label()
        )
    })?;
    let tool_args = tool_args(tool, config, root, purpose);
    let interpreter = if config.interpreter.trim().is_empty() {
        lookup.project_interpreter()
    } else {
        Some(
            lookup
                .interpreter(config.interpreter.trim())
                .ok_or_else(|| {
                    format!(
                        "PHP interpreter '{}' is not configured",
                        config.interpreter.trim()
                    )
                })?,
        )
    };
    let mut php_options: Vec<String> = Vec::new();
    if !config.memory_limit.trim().is_empty() && tool != QualityTool::Phpstan {
        php_options.push(format!("-dmemory_limit={}", config.memory_limit.trim()));
    }
    // PHP_CodeSniffer 4 treats a `/dev/null` stdin as source to fix (phpcbf
    // then prints the file instead of rewriting it): give it an empty pipe.
    let input = (tool == QualityTool::Phpcs).then(Vec::new);
    let mut argv: Vec<String> = php_options.clone();
    argv.push(executable.to_string_lossy().into_owned());
    argv.extend(tool_args.iter().cloned());
    match interpreter {
        Some(interpreter) if interpreter.target.is_remote() => {
            if !trusted {
                return Err("Trust the project before running remote PHP quality tools".into());
            }
            if interpreter.map_to_remote(root, root).is_none() {
                return Err("The PHP quality project has no interpreter path mapping".into());
            }
            let argv = argv
                .into_iter()
                .map(|arg| remote_arg(&interpreter, root, arg))
                .collect::<Vec<_>>();
            let line = interpreter.command_line(root, &argv, Some(root))?;
            let mappings = interpreter.mappings(root);
            Ok(ToolCommand {
                tool,
                program: line.program,
                args: line.args,
                cwd: line.cwd.unwrap_or_else(|| root.to_path_buf()),
                env: line.env,
                password_key: line.password_key,
                input,
                mapper: PathMapper::new(
                    mappings
                        .iter()
                        .map(|m| (m.local.to_str().unwrap_or_default(), m.remote.as_str())),
                ),
            })
        }
        interpreter => {
            let (program, args) = if php_script(&executable) {
                let mut prefix = interpreter
                    .map(|i| i.php_prefix(false))
                    .unwrap_or_else(|| vec!["php".into()]);
                let php = PathBuf::from(prefix.remove(0));
                prefix.extend(argv);
                (php, prefix)
            } else {
                (executable, tool_args)
            };
            Ok(ToolCommand {
                tool,
                program,
                args,
                cwd: root.to_path_buf(),
                env: Vec::new(),
                mapper: PathMapper::default(),
                password_key: None,
                input,
            })
        }
    }
}

/// Runs a tool command, killing it after `timeout`.
pub fn run_tool(command: &ToolCommand, timeout: Duration) -> Result<ToolOutput, String> {
    super::execution::run_tool_cancellable(
        command,
        timeout,
        &rustphp_core::CancellationToken::new(),
    )
}

/// Analyses `files` with `tool` and returns its findings (local paths).
pub fn analyze(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    files: &[PathBuf],
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
) -> Result<Vec<Finding>, String> {
    analyze_cancellable(
        tool,
        config,
        root,
        files,
        lookup,
        trusted,
        &rustphp_core::CancellationToken::new(),
    )
}

/// [`analyze`] whose owned process tree is killed as soon as `cancel` is
/// cancelled (for example when project trust is revoked).
pub fn analyze_cancellable(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    files: &[PathBuf],
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
    cancel: &rustphp_core::CancellationToken,
) -> Result<Vec<Finding>, String> {
    let command = tool_command(tool, config, root, Purpose::Analyze(files), lookup, trusted)?;
    let output = super::execution::run_tool_cancellable(
        &command,
        Duration::from_secs(config.timeout_secs.max(1)),
        cancel,
    )?;
    let mut findings =
        super::parse_output(tool, &output.stdout, root, config).map_err(|error| {
            let detail = output
                .stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            format!("{}: {error} {detail}", tool.label())
        })?;
    if !command.mapper.is_empty() {
        for finding in &mut findings {
            finding.path = command.mapper.map(&finding.path);
        }
    }
    Ok(findings)
}

/// Did the fixer of `tool` run (whether or not problems remain)? phpcbf 3
/// exits 1 when it fixed everything and 2 when unfixable problems remain;
/// phpcbf 4 exits with a bit mask (1 problems found, 2 fixable problems
/// remain, 4 some could not be fixed) and 16 or more on processing errors.
pub fn fixer_succeeded(tool: QualityTool, code: Option<i32>) -> bool {
    match tool {
        QualityTool::Phpcs => matches!(code, Some(0..=7)),
        _ => code == Some(0),
    }
}

/// Fixes `file` in place with the tool's fixer (`phpcbf`, `php-cs-fixer fix`, `pint`).
pub fn fix_file(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    file: &Path,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
) -> Result<(), String> {
    fix_file_cancellable(
        tool,
        config,
        root,
        file,
        lookup,
        trusted,
        &rustphp_core::CancellationToken::new(),
    )
}

/// [`fix_file`] whose owned fixer process tree is killed as soon as `cancel`
/// is cancelled. An untrusted project never starts a project-local fixer.
pub fn fix_file_cancellable(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    file: &Path,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
    cancel: &rustphp_core::CancellationToken,
) -> Result<(), String> {
    if !tool.fixes() {
        return Err(format!("{} does not fix files", tool.label()));
    }
    let command = tool_command(tool, config, root, Purpose::Fix(file), lookup, trusted)?;
    let output = super::execution::run_tool_cancellable(
        &command,
        Duration::from_secs(config.timeout_secs.max(1)),
        cancel,
    )?;
    if fixer_succeeded(tool, output.code) {
        Ok(())
    } else {
        Err(format!(
            "{} failed ({:?}): {}",
            tool.label(),
            output.code,
            output
                .stderr
                .trim()
                .lines()
                .last()
                .unwrap_or(output.stdout.trim())
        ))
    }
}

/// Formats `text` (the content of `path`) with a fixer as an external
/// formatter: the text is written to a temporary copy next to nothing in the
/// project, fixed with the project's configuration, and read back.
pub fn format_text(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    path: &Path,
    text: &str,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
) -> Result<String, String> {
    format_text_cancellable(
        tool,
        config,
        root,
        path,
        text,
        lookup,
        trusted,
        &rustphp_core::CancellationToken::new(),
    )
}

/// The synchronous [`format_text`] bound to `cancel`: the call returns
/// `Err("… cancelled")` promptly once the token is cancelled (project trust
/// revoked, editor closed), its owned formatter process tree is killed, and
/// no result produced after the cancellation is ever returned, so the caller's
/// text stays as it was. Untrusted projects never start a project-local
/// formatter binary.
#[allow(clippy::too_many_arguments)]
pub fn format_text_cancellable(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    path: &Path,
    text: &str,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
    cancel: &rustphp_core::CancellationToken,
) -> Result<String, String> {
    const CANCELLED: &str = "PHP formatter cancelled";
    if cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    if let Some(command) =
        super::remote_format::format_command(tool, config, root, path, text, lookup, trusted)?
    {
        let output = super::execution::run_tool_cancellable(
            &command,
            Duration::from_secs(config.timeout_secs.max(1)),
            cancel,
        )?;
        if cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        return super::remote_format::formatted_output(tool, output);
    }
    let dir = tempfile::Builder::new()
        .prefix("rustphp-format-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "file.php".into());
    let copy = dir.path().join(name);
    std::fs::write(&copy, text).map_err(|error| error.to_string())?;
    fix_file_cancellable(tool, config, root, &copy, lookup, trusted, cancel)?;
    // A fixer that finished in the same instant as the cancellation must not
    // publish its output either: the caller's document is left unchanged.
    if cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    std::fs::read_to_string(&copy).map_err(|error| error.to_string())
}
