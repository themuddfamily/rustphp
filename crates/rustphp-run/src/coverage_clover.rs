//! Clover XML coverage (PHPUnit / Pest `--coverage-clover`): line coverage
//! per file plus class and method coverage for the Coverage view.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::coverage::{percent_of, CoverageReport, FileCoverage, SymbolCoverage};

fn attributes(tag: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut rest = tag;
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq]
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("")
            .to_string();
        let after = &rest[eq + 2..];
        let Some(end) = after.find('"') else { break };
        out.insert(key, unescape(&after[..end]));
        rest = &after[end + 1..];
    }
    out
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Is `text` a Clover report (`<coverage generated=…><project …>`)?
pub fn is_clover(text: &str) -> bool {
    text.contains("<coverage") && text.contains("<project")
}

/// Parses Clover XML; relative file names resolve against `root`.
pub fn load_clover_xml(text: &str, root: &Path) -> anyhow::Result<CoverageReport> {
    if !is_clover(text) {
        anyhow::bail!("not a Clover coverage report");
    }
    let mut files: Vec<FileCoverage> = Vec::new();
    let mut symbols: Vec<SymbolCoverage> = Vec::new();
    let mut current: Option<(FileCoverage, Vec<SymbolCoverage>)> = None;
    let mut class: Option<String> = None;
    // The method whose statements follow (line, index in symbols of the file).
    let mut method: Option<usize> = None;
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let closing = tag.starts_with('/');
        match (name, closing) {
            ("file", false) => {
                let attrs = attributes(tag);
                let file = attrs
                    .get("path")
                    .or_else(|| attrs.get("name"))
                    .cloned()
                    .unwrap_or_default();
                let path = PathBuf::from(&file);
                let path = if path.is_absolute() {
                    path
                } else {
                    root.join(path)
                };
                current = Some((
                    FileCoverage {
                        path,
                        ..Default::default()
                    },
                    Vec::new(),
                ));
                class = None;
                method = None;
                if tag.ends_with('/') {
                    if let Some((file, _)) = current.take() {
                        files.push(file);
                    }
                }
            }
            ("file", true) => {
                if let Some((mut file, mut file_symbols)) = current.take() {
                    file.executed.sort_unstable();
                    file.executed.dedup();
                    file.missing.sort_unstable();
                    file.missing.dedup();
                    file.missing
                        .retain(|line| file.executed.binary_search(line).is_err());
                    file.percent = file.line_percent();
                    for symbol in &mut file_symbols {
                        symbol.path = file.path.clone();
                    }
                    symbols.extend(file_symbols);
                    files.push(file);
                }
            }
            ("class", false) => {
                let attrs = attributes(tag);
                let name = attrs.get("name").cloned().unwrap_or_default();
                let namespace = attrs.get("namespace").cloned().unwrap_or_default();
                class = Some(
                    if name.contains('\\') || namespace.is_empty() || namespace == "global" {
                        name
                    } else {
                        format!("{namespace}\\{name}")
                    },
                );
                method = None;
            }
            ("metrics", false) if class.is_some() => {
                // Class metrics follow the class tag.
                let attrs = attributes(tag);
                if let (Some((_, file_symbols)), Some(name)) = (current.as_mut(), class.take()) {
                    let number = |key: &str| {
                        attrs
                            .get(key)
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(0)
                    };
                    file_symbols.push(SymbolCoverage {
                        name,
                        kind: "class".into(),
                        path: PathBuf::new(),
                        line: 0,
                        statements: number("statements"),
                        covered: number("coveredstatements"),
                    });
                }
            }
            ("line", false) => {
                let attrs = attributes(tag);
                let Some((file, file_symbols)) = current.as_mut() else {
                    continue;
                };
                let line = attrs
                    .get("num")
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
                let count = attrs
                    .get("count")
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(0);
                match attrs.get("type").map(String::as_str) {
                    Some("method") => {
                        let class_name = file_symbols
                            .iter()
                            .rev()
                            .find(|s| s.kind == "class")
                            .map(|s| s.name.clone());
                        let name = attrs.get("name").cloned().unwrap_or_default();
                        file_symbols.push(SymbolCoverage {
                            name: match class_name {
                                Some(class) => format!("{class}::{name}"),
                                None => name,
                            },
                            kind: "method".into(),
                            path: PathBuf::new(),
                            line,
                            statements: 0,
                            covered: 0,
                        });
                        method = Some(file_symbols.len() - 1);
                        if line > 0
                            && file_symbols[0..]
                                .iter()
                                .any(|s| s.kind == "class" && s.line == 0)
                        {
                            if let Some(class) =
                                file_symbols.iter_mut().rev().find(|s| s.kind == "class")
                            {
                                if class.line == 0 {
                                    class.line = line;
                                }
                            }
                        }
                    }
                    Some("stmt") | Some("cond") => {
                        if line == 0 {
                            continue;
                        }
                        if count > 0 {
                            file.executed.push(line);
                        } else {
                            file.missing.push(line);
                        }
                        if let Some(index) = method {
                            file_symbols[index].statements += 1;
                            if count > 0 {
                                file_symbols[index].covered += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let (covered, statements) = files.iter().fold((0, 0), |(c, s), f| {
        (c + f.executed.len(), s + f.statements())
    });
    Ok(CoverageReport {
        files,
        total_percent: percent_of(covered, statements),
        symbols,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clover_lines_classes_and_methods() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<coverage generated="1"><project timestamp="1">
<package name="App"><file name="/p/src/Calc.php">
<class name="App\Calc" namespace="App"><metrics statements="4" coveredstatements="1"/></class>
<line num="6" type="method" name="add" count="4"/>
<line num="8" type="stmt" count="4"/>
<line num="11" type="method" name="div" count="0"/>
<line num="13" type="stmt" count="0"/>
<line num="14" type="stmt" count="0"/>
<metrics loc="19"/>
</file></package>
<file name="lib/f.php"><line num="2" type="stmt" count="1"/></file>
</project></coverage>"#;
        let report = load_clover_xml(text, Path::new("/p")).unwrap();
        assert_eq!(report.files.len(), 2);
        let calc = &report.files[0];
        assert_eq!(calc.path, PathBuf::from("/p/src/Calc.php"));
        assert_eq!(
            (calc.executed.clone(), calc.missing.clone()),
            (vec![8], vec![13, 14])
        );
        assert_eq!(report.files[1].path, PathBuf::from("/p/lib/f.php"));
        let symbols: Vec<_> = report
            .symbols
            .iter()
            .map(|s| {
                (
                    s.name.as_str(),
                    s.kind.as_str(),
                    s.line,
                    s.covered,
                    s.statements,
                )
            })
            .collect();
        assert_eq!(
            symbols,
            [
                ("App\\Calc", "class", 6, 1, 4),
                ("App\\Calc::add", "method", 6, 1, 1),
                ("App\\Calc::div", "method", 11, 0, 2),
            ]
        );
        assert!((report.total_percent - 50.0).abs() < 0.01);
    }
}
