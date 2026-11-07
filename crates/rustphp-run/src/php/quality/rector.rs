//! Project-wide Rector preview (Code › Run Rector (Preview Changes)…): one
//! `rector process --dry-run` over the paths of the project's `rector.php`,
//! a unified diff per file, and applying exactly the previewed diffs of the
//! files the user selects.
use std::path::Path;
use std::time::Duration;

use super::command::{tool_command, Purpose};
use super::parse::{rector_diffs, RectorDiff};
use super::{QualityTool, ToolConfig};
use crate::php::PhpInterpreterLookup;

/// Proposed Rector changes of the whole project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RectorPreview {
    pub diffs: Vec<RectorDiff>,
    /// Files Rector could not process (`file:line: message`).
    pub errors: Vec<String>,
}

/// Runs Rector in dry-run mode over the project (the paths of `rector.php`,
/// or of the configured file) and returns the proposed diff of each file.
pub fn rector_preview(
    config: &ToolConfig,
    root: &Path,
    lookup: &dyn PhpInterpreterLookup,
    trusted: bool,
    cancel: &rustphp_core::CancellationToken,
) -> Result<RectorPreview, String> {
    if config.config.trim().is_empty()
        && super::detected_config(root, QualityTool::Rector).is_none()
    {
        return Err(
            "No rector.php in the project: create one (vendor/bin/rector) or set the configuration file in Settings › PHP › Quality Tools".into(),
        );
    }
    let command = tool_command(
        QualityTool::Rector,
        config,
        root,
        Purpose::Analyze(&[]),
        lookup,
        trusted,
    )?;
    // A project-wide run takes longer than the per-file annotation.
    let timeout = Duration::from_secs(config.timeout_secs.max(120));
    let output = super::execution::run_tool_cancellable(&command, timeout, cancel)?;
    if cancel.is_cancelled() {
        return Err("Rector preview cancelled".into());
    }
    let mut diffs = rector_diffs(&output.stdout, root).map_err(|error| {
        let detail = output
            .stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("");
        format!("Rector: {error} {detail}")
    })?;
    if !command.mapper.is_empty() {
        for diff in &mut diffs {
            diff.path = command.mapper.map(&diff.path);
        }
    }
    let value: serde_json::Value = serde_json::from_str(
        output
            .stdout
            .get(output.stdout.find('{').unwrap_or(0)..)
            .unwrap_or(""),
    )
    .unwrap_or_default();
    let errors = value["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|error| {
            let message = error["message"].as_str().unwrap_or_default();
            match (error["file"].as_str(), error["line"].as_u64()) {
                (Some(file), Some(line)) => format!("{file}:{line}: {message}"),
                (Some(file), None) => format!("{file}: {message}"),
                _ => message.to_string(),
            }
        })
        .collect();
    Ok(RectorPreview { diffs, errors })
}

/// Applies a unified diff to `text`. Every context and removed line must
/// still match (the file changed since the preview otherwise); line endings
/// of the original are kept.
pub fn apply_unified_diff(text: &str, diff: &str) -> Result<String, String> {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let original: Vec<&str> = text.split_inclusive('\n').collect();
    let strip = |line: &str| line.trim_end_matches(['\n', '\r']).to_string();
    let mut out = String::with_capacity(text.len());
    let mut next = 0usize;
    let mut lines = diff.lines().peekable();
    let mut hunks = 0usize;
    while let Some(line) = lines.next() {
        let Some(rest) = line.strip_prefix("@@ -") else {
            continue;
        };
        hunks += 1;
        let range = rest.split(' ').next().unwrap_or_default();
        let mut parts = range.split(',');
        let start: usize = parts
            .next()
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| format!("unreadable hunk header: {line}"))?;
        let count: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(1);
        let mut index = if count == 0 {
            start
        } else {
            start.saturating_sub(1)
        };
        if index < next || index > original.len() {
            return Err(format!("hunk at line {start} does not fit the file"));
        }
        out.extend(original[next..index].iter().copied());
        let mut last_added = false;
        while let Some(body) = lines.peek().copied() {
            if body.starts_with("@@") {
                break;
            }
            lines.next();
            let (kind, content) = match body.chars().next() {
                Some(kind @ (' ' | '-' | '+' | '\\')) => (kind, &body[1..]),
                // Some writers drop the space of an empty context line.
                None => (' ', ""),
                Some(_) => break,
            };
            match kind {
                '+' => {
                    out.push_str(content);
                    out.push_str(eol);
                    last_added = true;
                }
                '\\' => {
                    // `\ No newline at end of file` after an added line.
                    if last_added && out.ends_with(eol) {
                        out.truncate(out.len() - eol.len());
                    }
                }
                _ => {
                    let actual = original.get(index).ok_or_else(|| {
                        format!("line {} no longer exists; refresh the preview", index + 1)
                    })?;
                    if strip(actual) != content {
                        return Err(format!(
                            "line {} changed since the preview; refresh it",
                            index + 1
                        ));
                    }
                    if kind == ' ' {
                        out.push_str(actual);
                    }
                    index += 1;
                    last_added = false;
                }
            }
        }
        next = index;
    }
    if hunks == 0 {
        return Err("the diff has no hunks".into());
    }
    out.extend(original[next..].iter().copied());
    Ok(out)
}

/// Applies one previewed file diff on disk.
pub fn apply_rector_diff(diff: &RectorDiff) -> Result<(), String> {
    let text = std::fs::read_to_string(&diff.path).map_err(|error| error.to_string())?;
    let changed = apply_unified_diff(&text, &diff.diff)?;
    std::fs::write(&diff.path, changed).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "--- Original\n+++ New\n@@ -2,4 +2,4 @@\n function f()\n {\n-    return array(1);\n+    return [1];\n }\n";

    #[test]
    fn applies_context_checked_hunks() {
        let text = "<?php\nfunction f()\n{\n    return array(1);\n}\n// end\n";
        assert_eq!(
            apply_unified_diff(text, DIFF).unwrap(),
            "<?php\nfunction f()\n{\n    return [1];\n}\n// end\n"
        );
        // CRLF files keep their line endings.
        let crlf = text.replace('\n', "\r\n");
        assert_eq!(
            apply_unified_diff(&crlf, DIFF).unwrap(),
            "<?php\r\nfunction f()\r\n{\r\n    return [1];\r\n}\r\n// end\r\n"
        );
        // A file edited since the preview is refused.
        let edited = text.replace("array(1)", "array(2)");
        assert!(apply_unified_diff(&edited, DIFF)
            .unwrap_err()
            .contains("line 4 changed"));
        assert!(apply_unified_diff(text, "--- a\n+++ b\n").is_err());
    }

    #[test]
    fn several_hunks_and_missing_final_newline() {
        let text = "a\nb\nc\nd\ne\nf\ng";
        let diff = "@@ -1,2 +1,2 @@\n-a\n+A\n b\n@@ -6,2 +6,2 @@\n f\n-g\n\\ No newline at end of file\n+G\n\\ No newline at end of file\n";
        assert_eq!(
            apply_unified_diff(text, diff).unwrap(),
            "A\nb\nc\nd\ne\nf\nG"
        );
        // Pure insertion after line 0.
        assert_eq!(
            apply_unified_diff("x\n", "@@ -0,0 +1 @@\n+<?php\n").unwrap(),
            "<?php\nx\n"
        );
    }
}
