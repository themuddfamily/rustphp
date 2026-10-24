//! Codeception, Behat, PHPSpec (JUnit XML) and Infection (Code Climate JSON)
//! reports turned into Test Runner events when the run ends.
//!
//! Ids:
//! * Codeception: `tests/Unit/CalcCest.php::Tests\Unit\CalcCest::addsNumbers`
//! * PHPSpec: `spec/App/CalcSpec.php::spec\App\CalcSpec::it_adds_numbers`
//! * Behat: `features/calc.feature::Calculator::Adding two numbers`
//!   (outline rows `…::Many sums #2`)
//! * Infection: `src/Calc.php::Escaped mutants::PublicVisibility (line 6)`
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{Framework, Outcome, Summary, TestEvent, TestResult};

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#039;", "'")
        .replace("&amp;", "&")
}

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

/// One `<testcase>` of a JUnit report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JunitCase {
    /// Enclosing `<testsuite name>`.
    pub suite: String,
    pub suite_file: Option<String>,
    pub attrs: BTreeMap<String, String>,
    pub outcome: Option<Outcome>,
    pub message: String,
    pub details: String,
}

/// Parses the `<testcase>` elements of a JUnit XML report.
pub fn parse_junit(text: &str) -> Vec<JunitCase> {
    let mut out = Vec::new();
    let mut suite = String::new();
    let mut suite_file = None;
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = &rest[open + 1..open + close];
        let after = &rest[open + close + 1..];
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if tag.starts_with("testsuite ") || tag == "testsuite" {
            let attrs = attributes(tag);
            suite = attrs.get("name").cloned().unwrap_or_default();
            suite_file = attrs.get("file").cloned();
            rest = after;
            continue;
        }
        if name == "testcase" && !tag.starts_with('/') {
            let attrs = attributes(tag);
            let mut case = JunitCase {
                suite: suite.clone(),
                suite_file: suite_file.clone(),
                attrs,
                ..Default::default()
            };
            if tag.ends_with('/') {
                rest = after;
            } else {
                let end = after.find("</testcase>").unwrap_or(after.len());
                let body = &after[..end];
                for (marker, outcome) in [
                    ("<failure", Outcome::Failed),
                    ("<error", Outcome::Error),
                    ("<skipped", Outcome::Skipped),
                ] {
                    if let Some(at) = body.find(marker) {
                        case.outcome = Some(outcome);
                        let inner_close =
                            body[at..].find('>').map(|n| at + n).unwrap_or(body.len());
                        let inner_tag = &body[at + 1..inner_close];
                        let attrs = attributes(inner_tag);
                        case.message = attrs.get("message").cloned().unwrap_or_default();
                        if !inner_tag.ends_with('/') {
                            let text_end = body[inner_close..]
                                .find("</")
                                .map(|n| inner_close + n)
                                .unwrap_or(body.len());
                            case.details = unescape(body[inner_close + 1..text_end].trim());
                        }
                        break;
                    }
                }
                if let Some(at) = body.find("<![CDATA[") {
                    let end = body[at..].find("]]>").map(|n| at + n).unwrap_or(body.len());
                    let trace = body[at + 9..end].trim();
                    if !trace.is_empty() {
                        case.details = if case.details.is_empty() {
                            trace.to_string()
                        } else {
                            format!("{}\n{trace}", case.details)
                        };
                    }
                }
                rest = &after[(end + "</testcase>".len()).min(after.len())..];
            }
            out.push(case);
            continue;
        }
        rest = after;
    }
    out
}

fn relative(root: &Path, file: &str) -> String {
    let path = Path::new(file);
    path.strip_prefix(root)
        .map(|rel| rel.to_string_lossy().into_owned())
        .unwrap_or_else(|_| file.to_string())
        .replace('\\', "/")
}

/// `#7 /p/spec/App/CalcSpec.php(22): …` frames (outside `vendor/`) as `path:line` lines.
fn frames_as_locations(trace: &str) -> String {
    trace
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix('#')?.split_once(' ')?.1;
            let (path, tail) = rest.split_once('(')?;
            let number: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            (!path.contains("/vendor/") && path.ends_with(".php") && !number.is_empty())
                .then(|| format!("{path}:{number}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The 1-based line of a feature's scenario (or the `k`th example row of an
/// outline, for `Name #k`).
pub fn scenario_line(feature_text: &str, name: &str) -> Option<usize> {
    let feature = rustphp_gherkin::parse(feature_text);
    let (base, row) = match name.rsplit_once(" #") {
        Some((base, row)) if row.chars().all(|c| c.is_ascii_digit()) => {
            (base, row.parse::<usize>().ok())
        }
        _ => (name, None),
    };
    let scenario = feature
        .scenarios
        .iter()
        .find(|s| s.name == base || s.name == name)?;
    match row {
        Some(k) if scenario.name != name => scenario
            .examples
            .iter()
            .flat_map(|examples| examples.rows.iter())
            .nth(k.saturating_sub(1))
            .map(|row| row.line),
        _ => Some(scenario.line),
    }
}

/// Test events of a JUnit report for `framework`.
pub fn junit_events(framework: Framework, root: &Path, text: &str) -> Vec<TestEvent> {
    let mut events = Vec::new();
    for case in parse_junit(text) {
        let name = case.attrs.get("name").cloned().unwrap_or_default();
        let (id, display, path, line) = match framework {
            Framework::Behat => {
                let file = case
                    .attrs
                    .get("file")
                    .cloned()
                    .or_else(|| case.suite_file.clone())
                    .unwrap_or_default();
                let rel = relative(root, &file);
                let absolute = root.join(&rel);
                let line = std::fs::read_to_string(&absolute)
                    .ok()
                    .and_then(|text| scenario_line(&text, &name));
                (
                    format!("{rel}::{}::{name}", case.suite),
                    name.clone(),
                    Some(absolute),
                    line,
                )
            }
            Framework::PhpSpec => {
                let class = case.attrs.get("classname").cloned().unwrap_or_default();
                let file = format!("{}.php", class.replace('\\', "/"));
                let method = name.replace(' ', "_");
                let absolute = root.join(&file);
                let line = std::fs::read_to_string(&absolute).ok().and_then(|text| {
                    text.lines()
                        .position(|l| l.contains(&format!("function {method}(")))
                        .map(|i| i + 1)
                });
                (
                    format!("{file}::{class}::{method}"),
                    name.clone(),
                    Some(absolute),
                    line,
                )
            }
            _ => {
                let class = case
                    .attrs
                    .get("class")
                    .or_else(|| case.attrs.get("classname"))
                    .cloned()
                    .unwrap_or_default();
                let file = case.attrs.get("file").cloned().unwrap_or_default();
                let rel = relative(root, &file);
                (
                    format!("{rel}::{class}::{name}"),
                    name.clone(),
                    (!file.is_empty()).then(|| root.join(&rel)),
                    None,
                )
            }
        };
        let status = case.attrs.get("status").map(String::as_str);
        let outcome = match (case.outcome, status) {
            (_, Some("pending" | "skipped" | "broken")) => Outcome::Skipped,
            (_, Some("undefined")) => Outcome::Error,
            (Some(outcome), _) => outcome,
            (None, _) => Outcome::Passed,
        };
        let mut traceback = case.details.clone();
        if framework == Framework::PhpSpec {
            traceback = frames_as_locations(&case.details);
        }
        if framework == Framework::Behat && outcome.is_problem() {
            if let (Some(path), Some(line)) = (&path, line) {
                traceback = format!("{}:{line}", path.display());
            }
        }
        events.push(TestEvent::Collected {
            id: id.clone(),
            name: display,
            path: path.filter(|p| p.is_file()),
            line,
        });
        events.push(TestEvent::Result(TestResult {
            id,
            outcome,
            duration: case
                .attrs
                .get("time")
                .and_then(|t| t.parse().ok())
                .unwrap_or(0.0),
            message: if case.message.is_empty() {
                case.details.lines().next().unwrap_or_default().to_string()
            } else {
                case.message.clone()
            },
            traceback,
            stdout: String::new(),
            stderr: String::new(),
            xfail: false,
            expected: None,
            actual: None,
        }));
    }
    events
}

/// Escaped mutants of an Infection Code Climate (`--logger-gitlab`) report.
pub fn infection_events(root: &Path, gitlab: &str) -> Vec<TestEvent> {
    let value: serde_json::Value = serde_json::from_str(gitlab).unwrap_or_default();
    let mut events = Vec::new();
    for (index, mutant) in value.as_array().into_iter().flatten().enumerate() {
        let path = mutant["location"]["path"].as_str().unwrap_or_default();
        let rel = relative(root, path);
        let line = mutant["location"]["lines"]["begin"].as_u64().unwrap_or(1) as usize;
        let mutator = mutant["check_name"].as_str().unwrap_or("Mutant");
        let id = format!(
            "{rel}::Escaped mutants::{mutator} (line {line}) #{}",
            index + 1
        );
        let absolute = root.join(&rel);
        events.push(TestEvent::Collected {
            id: id.clone(),
            name: format!("{mutator} (line {line})"),
            path: Some(absolute.clone()),
            line: Some(line),
        });
        events.push(TestEvent::Result(TestResult {
            id,
            outcome: Outcome::Failed,
            duration: 0.0,
            message: format!(
                "Escaped mutant: {}",
                mutant["description"].as_str().unwrap_or_default()
            ),
            traceback: format!("{}:{line}", absolute.display()),
            stdout: String::new(),
            stderr: String::new(),
            xfail: false,
            expected: None,
            actual: None,
        }));
    }
    events
}

/// A Codeception / Behat / PHPSpec / Infection run whose results come from
/// report files (or captured standard output) when the process ends.
pub struct ReportRun {
    pub framework: Framework,
    pub root: PathBuf,
    /// JUnit XML files or directories of them (read at the end).
    pub junit: Vec<PathBuf>,
    /// PHPSpec writes JUnit to standard output.
    pub junit_stdout: bool,
    /// Infection: Code Climate report and summary JSON.
    pub gitlab: Option<PathBuf>,
    pub summary: Option<PathBuf>,
    /// Result ids to rename (`(reported, actual)`), e.g. a single outline row.
    pub rename: Vec<(String, String)>,
    stdout: String,
}

impl ReportRun {
    pub fn new(framework: Framework, root: &Path) -> Self {
        Self {
            framework,
            root: root.to_path_buf(),
            junit: Vec::new(),
            junit_stdout: false,
            gitlab: None,
            summary: None,
            rename: Vec::new(),
            stdout: String::new(),
        }
    }

    pub fn line(&mut self, text: String, is_stderr: bool) -> Vec<TestEvent> {
        if self.junit_stdout && !is_stderr {
            self.stdout.push_str(&text);
            self.stdout.push('\n');
            // The XML itself is not useful console output.
            if text.trim_start().starts_with('<') || text.trim_start().starts_with('#') {
                return Vec::new();
            }
        }
        vec![TestEvent::Output(text, is_stderr)]
    }

    pub fn finish(&mut self, code: i32) -> Vec<TestEvent> {
        let mut events = Vec::new();
        let mut reports: Vec<String> = Vec::new();
        if self.junit_stdout {
            reports.push(std::mem::take(&mut self.stdout));
        }
        for path in &self.junit {
            if path.is_dir() {
                let mut files: Vec<PathBuf> = std::fs::read_dir(path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "xml"))
                    .collect();
                files.sort();
                reports.extend(files.iter().filter_map(|f| std::fs::read_to_string(f).ok()));
            } else if let Ok(text) = std::fs::read_to_string(path) {
                reports.push(text);
            }
        }
        for report in &reports {
            events.extend(junit_events(self.framework, &self.root, report));
        }
        for event in &mut events {
            let id = match event {
                TestEvent::Collected { id, .. } => id,
                TestEvent::Result(result) => &mut result.id,
                _ => continue,
            };
            if let Some((_, actual)) = self.rename.iter().find(|(reported, _)| reported == id) {
                *id = actual.clone();
            }
        }
        let mut summary = Summary::default();
        if let Some(gitlab) = &self.gitlab {
            if let Ok(text) = std::fs::read_to_string(gitlab) {
                events.extend(infection_events(&self.root, &text));
            }
        }
        for event in &events {
            if let TestEvent::Result(result) = event {
                summary.duration += result.duration;
                match result.outcome {
                    Outcome::Passed => summary.passed += 1,
                    Outcome::Failed => summary.failed += 1,
                    Outcome::Skipped => summary.skipped += 1,
                    Outcome::Error => summary.errors += 1,
                }
            }
        }
        if let Some(stats) = self
            .summary
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        {
            let stats = &stats["stats"];
            let count = |key: &str| stats[key].as_u64().unwrap_or(0) as usize;
            summary.passed += count("killedCount") + count("killedByStaticAnalysisCount");
            summary.skipped +=
                count("notCoveredCount") + count("skippedCount") + count("ignoredCount");
            summary.errors += count("errorCount") + count("syntaxErrorCount");
            events.push(TestEvent::Output(
                format!(
                    "Mutation Score Indicator (MSI): {}%  ·  Mutation Code Coverage: {}%  ·  Covered Code MSI: {}%",
                    stats["msi"], stats["mutationCodeCoverage"], stats["coveredCodeMsi"]
                ),
                false,
            ));
        }
        if summary.total() == 0 && code != 0 {
            events.push(TestEvent::Failed(format!(
                "{} exited with code {code} without a report (see the output)",
                self.framework.label()
            )));
        }
        summary.exit_code = Some(code);
        events.push(TestEvent::Done(summary));
        events
    }
}
