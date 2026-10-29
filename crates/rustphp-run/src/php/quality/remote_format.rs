//! Stage unsaved formatter text on the selected remote interpreter via stdin.
//! Never hand a host temporary-file path to SSH or fall back to a local PHP.
use std::path::Path;

use super::*;
use crate::php::{PathMapper, PhpInterpreterLookup};

const SCRIPT: &str = include_str!("remote_format.php");

pub fn format_command(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    path: &Path,
    text: &str,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
) -> Result<Option<ToolCommand>, String> {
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
    let Some(interpreter) = interpreter.filter(|interpreter| interpreter.target.is_remote()) else {
        return Ok(None);
    };
    if interpreter.map_to_remote(root, root).is_none() {
        return Err("The PHP formatter project has no interpreter path mapping".into());
    }
    if !trusted {
        return Err("Trust the project before running a remote PHP formatter".into());
    }
    if !tool.fixes() {
        return Err(format!("{} does not fix files", tool.label()));
    }
    if text.len() > super::execution::MAX_OUTPUT {
        return Err("PHP formatter input exceeds the 16 MiB limit".into());
    }
    let explicit = if tool == QualityTool::Phpcs && !config.path.trim().is_empty() {
        Path::new(config.path.trim())
            .with_file_name("phpcbf")
            .to_string_lossy()
            .into_owned()
    } else {
        config.path.clone()
    };
    let executable = super::tool_executable(root, tool.fixer_binary(), &explicit, trusted)
        .ok_or_else(|| {
            format!(
                "{} not found for the selected remote interpreter",
                tool.label()
            )
        })?;
    let mut argv = interpreter.php_prefix(false);
    if !config.memory_limit.trim().is_empty() {
        argv.push(format!("-dmemory_limit={}", config.memory_limit.trim()));
    }
    argv.push(executable.to_string_lossy().into_owned());
    argv.extend(super::tool_args(
        tool,
        config,
        root,
        super::Purpose::Fix(Path::new("__RUSTPHP_FORMAT_FILE__")),
    ));
    let argv = argv
        .into_iter()
        .map(|arg| super::command::remote_arg(&interpreter, root, arg))
        .collect::<Vec<_>>();
    let args = vec![
        "-r".into(),
        SCRIPT.into(),
        "--".into(),
        serde_json::to_string(&argv).map_err(|error| error.to_string())?,
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        tool.id().into(),
        config.timeout_secs.max(1).to_string(),
    ];
    let line = interpreter.command_line(root, &args, Some(root))?;
    Ok(Some(ToolCommand {
        tool,
        program: line.program,
        args: line.args,
        cwd: line.cwd.unwrap_or_else(|| root.into()),
        env: line.env,
        password_key: line.password_key,
        input: Some(text.as_bytes().to_vec()),
        mapper: PathMapper::default(),
    }))
}

pub fn formatted_output(tool: QualityTool, output: ToolOutput) -> Result<String, String> {
    if output.code == Some(0) {
        Ok(output.stdout)
    } else {
        Err(format!(
            "{} failed ({:?}): {}",
            tool.label(),
            output.code,
            output.stderr.trim()
        ))
    }
}
