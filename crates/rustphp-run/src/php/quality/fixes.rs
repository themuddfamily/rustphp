//! Quality-tool quick-fixes: suppression comments (`@phpstan-ignore`,
//! `@psalm-suppress`, `phpcs:ignore`) and baselines (PHPStan, Psalm).
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::command::{tool_command, Purpose};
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
        QualityTool::Phpmd if !finding.rule.is_empty() => {
            return phpmd_suppression(finding, text);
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

/// PHPMD: `@SuppressWarnings(PHPMD.Rule)` in the docblock of the method or
/// class around the finding (a new docblock when there is none).
fn phpmd_suppression(finding: &Finding, text: &str) -> Option<Suppression> {
    let annotation = format!("@SuppressWarnings(PHPMD.{})", finding.rule);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let starts: Vec<usize> = lines
        .iter()
        .scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some(start)
        })
        .collect();
    let declaration = (0..finding.line.min(lines.len())).rev().find(|&index| {
        let code = lines[index].trim_start();
        !code.starts_with("//")
            && !code.starts_with('*')
            && code
                .split_whitespace()
                .any(|word| matches!(word, "function" | "class" | "trait" | "interface" | "enum"))
    })?;
    let indent: String = lines[declaration]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let title = format!("Suppress with {annotation}");
    // Attributes between the docblock and the declaration stay where they are.
    let mut above = declaration;
    while above > 0 && lines[above - 1].trim_start().starts_with("#[") {
        above -= 1;
    }
    if above > 0 && lines[above - 1].trim_end().ends_with("*/") {
        let close = above - 1;
        let row = lines[close];
        if row.trim_start().starts_with("/**") {
            // One-line docblock `/** … */`: insert before its `*/`.
            let at = starts[close] + row.rfind("*/")?;
            return Some(Suppression {
                title,
                offset: at,
                insert: format!("{annotation} "),
            });
        }
        return Some(Suppression {
            title,
            offset: starts[close],
            insert: format!("{indent} * {annotation}\n"),
        });
    }
    Some(Suppression {
        title,
        offset: starts[above],
        insert: format!("{indent}/**\n{indent} * {annotation}\n{indent} */\n"),
    })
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
    baseline_command_cancellable(
        tool,
        config,
        root,
        lookup,
        trusted,
        &rustphp_core::CancellationToken::new(),
    )
}

/// [`baseline_command`] whose process tree is killed when `cancel` is cancelled.
pub fn baseline_command_cancellable(
    tool: QualityTool,
    config: &ToolConfig,
    root: &Path,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
    cancel: &rustphp_core::CancellationToken,
) -> Result<PathBuf, String> {
    let file =
        baseline_file(tool, root).ok_or_else(|| format!("{} has no baseline", tool.label()))?;
    // Without a configuration file PHPStan needs paths: `src`, else the project.
    let configured =
        super::detected_config(root, tool).is_some() || !config.config.trim().is_empty();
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
    let output = super::execution::run_tool_cancellable(
        &command,
        Duration::from_secs(config.timeout_secs.max(120)),
        cancel,
    )?;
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
