//! Parsers of the tools' machine-readable output: PHPCS `--report=json`,
//! PHP CS Fixer `--format=json --diff`, PHPStan `--error-format=json`, Psalm
//! `--output-format=json`, PHPMD `json` and Pint `--format=json`.
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Finding, FindingSeverity, QualityTool, ToolConfig};

/// The first JSON value in `text` (tools may print banners or timings around it).
fn json_value(text: &str) -> Result<Value, String> {
    let start = text
        .find(['{', '['])
        .ok_or_else(|| "no JSON output".to_string())?;
    let mut stream = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
    match stream.next() {
        Some(Ok(value)) => Ok(value),
        Some(Err(error)) => Err(format!("unreadable JSON output: {error}")),
        None => Err("no JSON output".into()),
    }
}

fn absolute(root: &Path, file: &str) -> PathBuf {
    let path = PathBuf::from(file);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

fn number(value: &Value) -> Option<usize> {
    value.as_u64().map(|n| n as usize)
}

/// Parses `stdout` of an analysis run of `tool`.
pub fn parse_output(
    tool: QualityTool,
    stdout: &str,
    root: &Path,
    config: &ToolConfig,
) -> Result<Vec<Finding>, String> {
    match tool {
        QualityTool::Phpcs => phpcs(stdout, root, config),
        QualityTool::PhpCsFixer => php_cs_fixer(stdout, root),
        QualityTool::Phpstan => phpstan(stdout, root, config),
        QualityTool::Psalm => psalm(stdout, root, config),
        QualityTool::Phpmd => phpmd(stdout, root),
        QualityTool::Pint => pint(stdout, root),
        QualityTool::Rector => rector(stdout, root),
        QualityTool::Deptrac => deptrac(stdout, root),
    }
}

/// One file's proposed Rector change: the unified diff and the rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RectorDiff {
    pub path: PathBuf,
    pub diff: String,
    pub rectors: Vec<String>,
}

/// The `file_diffs` of `rector process --dry-run --output-format=json`.
pub fn rector_diffs(stdout: &str, root: &Path) -> Result<Vec<RectorDiff>, String> {
    let value = json_value(stdout)?;
    Ok(value["file_diffs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| RectorDiff {
            path: absolute(root, d["file"].as_str().unwrap_or_default()),
            diff: d["diff"].as_str().unwrap_or_default().to_string(),
            rectors: d["applied_rectors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str())
                .map(|r| r.rsplit('\\').next().unwrap_or(r).to_string())
                .collect(),
        })
        .collect())
}

/// A finding per changed hunk of each Rector diff (fixable).
fn rector(stdout: &str, root: &Path) -> Result<Vec<Finding>, String> {
    let mut out = Vec::new();
    for d in rector_diffs(stdout, root)? {
        let rules = d.rectors.join(", ");
        let lines: Vec<&str> = d.diff.lines().collect();
        for (i, line) in lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.starts_with("@@"))
        {
            // The hunk's changed lines: the preview shown with the annotation.
            let preview: Vec<&str> = lines[i + 1..]
                .iter()
                .take_while(|l| !l.starts_with("@@"))
                .filter(|l| {
                    (l.starts_with('-') || l.starts_with('+'))
                        && !l.starts_with("---")
                        && !l.starts_with("+++")
                })
                .copied()
                .collect();
            // The changed original lines of the hunk (not its leading context:
            // `@@ -8,7 +8,7 @@` whose `-` line is 11 is reported on line 11).
            let hunk = std::iter::once(*line)
                .chain(
                    lines[i + 1..]
                        .iter()
                        .take_while(|l| !l.starts_with("@@"))
                        .copied(),
                )
                .collect::<Vec<_>>()
                .join("\n");
            let ranges = diff_ranges(&hunk);
            let start = ranges.first().map(|r| r.0).unwrap_or(1);
            let end = ranges.last().map(|r| r.1).unwrap_or(start);
            out.push(Finding {
                tool: QualityTool::Rector,
                path: d.path.clone(),
                line: start,
                column: None,
                end_line: (end > start).then_some(end),
                end_column: None,
                severity: FindingSeverity::WeakWarning,
                message: format!("Rector ({rules}):\n{}", preview.join("\n")),
                rule: d.rectors.first().cloned().unwrap_or_default(),
                fixable: true,
            });
        }
    }
    Ok(out)
}

/// `deptrac analyse --formatter=json`: layer violations per file.
fn deptrac(stdout: &str, root: &Path) -> Result<Vec<Finding>, String> {
    let value = json_value(stdout)?;
    let mut out = Vec::new();
    if let Some(files) = value["files"].as_object() {
        for (file, report) in files {
            for message in report["messages"].as_array().into_iter().flatten() {
                let severity = match message["type"].as_str() {
                    Some("error") => FindingSeverity::Error,
                    Some("warning") => FindingSeverity::Warning,
                    _ => FindingSeverity::WeakWarning,
                };
                out.push(Finding {
                    tool: QualityTool::Deptrac,
                    path: absolute(root, file),
                    line: number(&message["line"]).unwrap_or(1),
                    column: None,
                    end_line: None,
                    end_column: None,
                    severity,
                    message: format!(
                        "Deptrac: {}",
                        message["message"].as_str().unwrap_or_default()
                    ),
                    rule: "layer".into(),
                    fixable: false,
                });
            }
        }
    }
    Ok(out)
}

fn phpcs(stdout: &str, root: &Path, config: &ToolConfig) -> Result<Vec<Finding>, String> {
    let value = json_value(stdout)?;
    let mut out = Vec::new();
    let Some(files) = value["files"].as_object() else {
        return Ok(out);
    };
    for (file, report) in files {
        for message in report["messages"].as_array().into_iter().flatten() {
            let rule = message["source"].as_str().unwrap_or_default().to_string();
            let warning = message["type"].as_str() == Some("WARNING");
            let text = message["message"].as_str().unwrap_or_default();
            out.push(Finding {
                tool: QualityTool::Phpcs,
                path: absolute(root, file),
                line: number(&message["line"]).unwrap_or(1),
                column: number(&message["column"]),
                end_line: None,
                end_column: None,
                severity: if warning && config.warnings_as_weak {
                    FindingSeverity::WeakWarning
                } else {
                    FindingSeverity::Warning
                },
                message: if config.show_sniff && !rule.is_empty() {
                    format!("phpcs: {text} ({rule})")
                } else {
                    format!("phpcs: {text}")
                },
                rule,
                fixable: message["fixable"].as_bool().unwrap_or(false),
            });
        }
    }
    Ok(out)
}

/// Changed original lines of a unified diff: `(first line, last line)` per hunk part.
pub fn diff_ranges(diff: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut old_line = 0usize;
    let mut current: Option<(usize, usize)> = None;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("@@ -") {
            if let Some(range) = current.take() {
                ranges.push(range);
            }
            old_line = rest
                .split([',', ' '])
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(1);
            continue;
        }
        if line.starts_with("---") || line.starts_with("+++") {
            continue;
        }
        let mut mark = |n: usize| {
            current = Some(match current {
                Some((start, end)) => (start.min(n), end.max(n)),
                None => (n, n),
            });
        };
        if line.starts_with('-') {
            mark(old_line);
            old_line += 1;
        } else if line.starts_with('+') {
            // An insertion: the line before it.
            mark(old_line.saturating_sub(1).max(1));
        } else {
            if let Some(range) = current.take() {
                ranges.push(range);
            }
            old_line += 1;
        }
    }
    if let Some(range) = current {
        ranges.push(range);
    }
    ranges
}

fn php_cs_fixer(stdout: &str, root: &Path) -> Result<Vec<Finding>, String> {
    let value = json_value(stdout)?;
    let mut out = Vec::new();
    for file in value["files"].as_array().into_iter().flatten() {
        let path = absolute(root, file["name"].as_str().unwrap_or_default());
        let diff = file["diff"].as_str().unwrap_or_default();
        let rules: Vec<&str> = file["appliedFixers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let rule = rules.join(", ");
        let ranges = diff_ranges(diff);
        if ranges.is_empty() {
            out.push(Finding {
                tool: QualityTool::PhpCsFixer,
                path: path.clone(),
                line: 1,
                column: None,
                end_line: None,
                end_column: None,
                severity: FindingSeverity::WeakWarning,
                message: "PHP CS Fixer: the file is not formatted".into(),
                rule: rule.clone(),
                fixable: true,
            });
        }
        for (start, end) in ranges {
            out.push(Finding {
                tool: QualityTool::PhpCsFixer,
                path: path.clone(),
                line: start,
                column: None,
                end_line: Some(end),
                end_column: None,
                severity: FindingSeverity::WeakWarning,
                message: if rule.is_empty() {
                    "PHP CS Fixer: coding standard violation".into()
                } else {
                    format!("PHP CS Fixer: {rule}")
                },
                rule: rule.clone(),
                fixable: true,
            });
        }
    }
    Ok(out)
}

fn phpstan(stdout: &str, root: &Path, config: &ToolConfig) -> Result<Vec<Finding>, String> {
    let value = json_value(stdout)?;
    let mut out = Vec::new();
    if let Some(files) = value["files"].as_object() {
        for (file, report) in files {
            // PHPStan prints `/path/File.php (in context of class X)` for traits.
            let file = file.split(" (in context").next().unwrap_or(file);
            for message in report["messages"].as_array().into_iter().flatten() {
                let mut text = message["message"].as_str().unwrap_or_default().to_string();
                if let Some(tip) = message["tip"].as_str() {
                    text.push_str(&format!(" 💡 {tip}"));
                }
                out.push(Finding {
                    tool: QualityTool::Phpstan,
                    path: absolute(root, file),
                    line: number(&message["line"]).unwrap_or(1),
                    column: None,
                    end_line: None,
                    end_column: None,
                    severity: if config.warnings_as_weak {
                        FindingSeverity::Warning
                    } else {
                        FindingSeverity::Error
                    },
                    message: format!("PHPStan: {text}"),
                    rule: message["identifier"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    fixable: false,
                });
            }
        }
    }
    // Errors not tied to a file (configuration problems) are reported as failures.
    if out.is_empty() {
        if let Some(error) = value["errors"]
            .as_array()
            .and_then(|e| e.first())
            .and_then(Value::as_str)
        {
            return Err(error.lines().next().unwrap_or(error).to_string());
        }
    }
    Ok(out)
}

fn psalm(stdout: &str, root: &Path, config: &ToolConfig) -> Result<Vec<Finding>, String> {
    let value = json_value(stdout)?;
    let mut out = Vec::new();
    for issue in value.as_array().into_iter().flatten() {
        let info = issue["severity"].as_str() == Some("info");
        if info && !config.show_info {
            continue;
        }
        let file = issue["file_path"]
            .as_str()
            .or_else(|| issue["file_name"].as_str())
            .unwrap_or_default();
        let mut message = issue["message"].as_str().unwrap_or_default().to_string();
        if issue["taint_trace"].is_array() {
            message.push_str(" (taint)");
        }
        out.push(Finding {
            tool: QualityTool::Psalm,
            path: absolute(root, file),
            line: number(&issue["line_from"]).unwrap_or(1),
            column: number(&issue["column_from"]),
            end_line: number(&issue["line_to"]),
            end_column: number(&issue["column_to"]),
            severity: if info {
                FindingSeverity::WeakWarning
            } else if config.warnings_as_weak {
                FindingSeverity::Warning
            } else {
                FindingSeverity::Error
            },
            message: format!("Psalm: {message}"),
            rule: issue["type"].as_str().unwrap_or_default().to_string(),
            fixable: false,
        });
    }
    Ok(out)
}

fn phpmd(stdout: &str, root: &Path) -> Result<Vec<Finding>, String> {
    let value = json_value(stdout)?;
    let mut out = Vec::new();
    for file in value["files"].as_array().into_iter().flatten() {
        let path = absolute(root, file["file"].as_str().unwrap_or_default());
        for violation in file["violations"].as_array().into_iter().flatten() {
            let priority = number(&violation["priority"]).unwrap_or(3);
            out.push(Finding {
                tool: QualityTool::Phpmd,
                path: path.clone(),
                line: number(&violation["beginLine"]).unwrap_or(1),
                column: None,
                end_line: number(&violation["endLine"]),
                end_column: None,
                severity: if priority <= 2 {
                    FindingSeverity::Warning
                } else {
                    FindingSeverity::WeakWarning
                },
                message: format!(
                    "phpmd: {} ({})",
                    violation["description"].as_str().unwrap_or_default(),
                    violation["rule"].as_str().unwrap_or_default()
                ),
                rule: violation["rule"].as_str().unwrap_or_default().to_string(),
                fixable: false,
            });
        }
    }
    for error in value["errors"].as_array().into_iter().flatten() {
        if let Some(message) = error["message"].as_str() {
            return Err(message.to_string());
        }
    }
    Ok(out)
}

fn pint(stdout: &str, root: &Path) -> Result<Vec<Finding>, String> {
    let value = json_value(stdout)?;
    let mut out = Vec::new();
    for file in value["files"].as_array().into_iter().flatten() {
        let fixers: Vec<&str> = file["fixers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        out.push(Finding {
            tool: QualityTool::Pint,
            path: absolute(root, file["path"].as_str().unwrap_or_default()),
            line: 1,
            column: None,
            end_line: None,
            end_column: None,
            severity: FindingSeverity::WeakWarning,
            message: format!("Laravel Pint: {}", fixers.join(", ")),
            rule: fixers.join(","),
            fixable: true,
        });
    }
    Ok(out)
}
