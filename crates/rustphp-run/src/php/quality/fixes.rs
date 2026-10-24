//! Quality-tool quick-fixes: suppression comments (`@phpstan-ignore`,
//! `@psalm-suppress`, `phpcs:ignore`) and baselines (PHPStan, Psalm).
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::command::{run_tool, tool_command, Purpose};
use super::{Finding, QualityTool, ToolConfig};
use crate::php::PhpInterpreterLookup;

/// An insertion that suppresses one finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suppression {
    pub title: String,
    /// Byte offset of the insertion (the start of the finding's line).
    pub offset: usize,
    pub insert: String,
}

/// The comment line that suppresses `finding`, inserted above its line with
/// the same indentation; `None` when the tool has no line suppression.
pub fn suppression_fix(finding: &Finding, text: &str) -> Option<Suppression> {
    let (comment, title) = match finding.tool {
        QualityTool::Phpstan if !finding.rule.is_empty() => (
            format!("// @phpstan-ignore {}", finding.rule),
            format!("Ignore this error (@phpstan-ignore {})", finding.rule),
        ),
        QualityTool::Psalm if !finding.rule.is_empty() => (
            format!("/** @psalm-suppress {} */", finding.rule),
            format!("Suppress with @psalm-suppress {}", finding.rule),
        ),
        QualityTool::Phpcs if !finding.rule.is_empty() => {
            // `Sniff.Code` without the message code suffix keeps the sniff.
            (
                format!("// phpcs:ignore {}", finding.rule),
                format!("Suppress with phpcs:ignore {}", finding.rule),
            )
        }
        _ => return None,
    };
    let line = finding.line.max(1);
    let mut offset = 0usize;
    for (index, row) in text.split_inclusive('\n').enumerate() {
        if index + 1 == line {
            let indent: String = row
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            return Some(Suppression {
                title,
                offset,
                insert: format!("{indent}{comment}\n"),
            });
        }
        offset += row.len();
    }
    None
}

/// The baseline file a tool writes (`phpstan-baseline.neon`, `psalm-baseline.xml`).
pub fn baseline_file(tool: QualityTool, root: &Path) -> Option<PathBuf> {
    match tool {
        QualityTool::Phpstan => Some(root.join("phpstan-baseline.neon")),
        QualityTool::Psalm => Some(root.join("psalm-baseline.xml")),
        _ => None,
    }
}

/// Generates or updates the tool's baseline for the project; returns its file.
pub fn baseline_command(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
) -> Result<PathBuf, String> {
    let file =
        baseline_file(tool, root).ok_or_else(|| format!("{} has no baseline", tool.label()))?;
    // Without a configuration file PHPStan needs paths: `src`, else the project.
    let configured = ["phpstan.neon", "phpstan.neon.dist", "phpstan.dist.neon"]
        .iter()
        .any(|name| root.join(name).is_file())
        || !config.config.trim().is_empty();
    let paths: Vec<PathBuf> = if tool == QualityTool::Phpstan && !configured {
        vec![if root.join("src").is_dir() {
            root.join("src")
        } else {
            root.to_path_buf()
        }]
    } else {
        Vec::new()
    };
    let mut command = tool_command(
        tool,
        config,
        root,
        Purpose::Analyze(&paths),
        lookup,
        trusted,
    )?;
    let name = file.to_string_lossy().into_owned();
    match tool {
        QualityTool::Phpstan => command.args.push(format!("--generate-baseline={name}")),
        _ => command.args.push(format!("--set-baseline={name}")),
    }
    let output = run_tool(&command, Duration::from_secs(config.timeout_secs.max(120)))?;
    if file.is_file() {
        Ok(file)
    } else {
        Err(format!(
            "{} did not write a baseline ({:?}): {}",
            tool.label(),
            output.code,
            output.stderr.trim().lines().last().unwrap_or("")
        ))
    }
}
