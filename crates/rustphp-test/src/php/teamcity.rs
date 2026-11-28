//! TeamCity service messages (`##teamcity[testStarted name='…' …]`) as
//! printed by `phpunit --teamcity` and `pest --teamcity`, turned into
//! [`TestEvent`]s with PHP test ids (see [`super`]).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{Outcome, Summary, TestEvent, TestResult};

/// One service message: its name and attributes (unescaped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub name: String,
    pub attrs: BTreeMap<String, String>,
}

impl Message {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).map(String::as_str)
    }
}

/// TeamCity value escaping: `|'`, `|n`, `|r`, `||`, `|[`, `|]`, `|0x0085`, `|uXXXX`.
pub fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '|' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('x') => out.push('\u{0085}'),
            Some('l') => out.push('\u{2028}'),
            Some('p') => out.push('\u{2029}'),
            Some('0') if chars.peek() == Some(&'x') => {
                let hex: String = chars.by_ref().skip(1).take(4).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => out.push(other),
            None => out.push('|'),
        }
    }
    out
}

/// Parses `##teamcity[name key='value' …]` (anywhere in the line).
pub fn parse_message(line: &str) -> Option<Message> {
    let start = line.find("##teamcity[")? + "##teamcity[".len();
    let body = line[start..].trim_end();
    let body = body.strip_suffix(']')?;
    let (name, mut rest) = match body.find(char::is_whitespace) {
        Some(index) => (&body[..index], &body[index..]),
        None => (body, ""),
    };
    let mut attrs = BTreeMap::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let eq = rest.find('=')?;
        let key = rest[..eq].trim().to_string();
        let after = rest[eq + 1..].strip_prefix('\'')?;
        // The value ends at the first `'` not escaped with `|`.
        let mut end = None;
        let mut escaped = false;
        for (index, c) in after.char_indices() {
            if escaped {
                escaped = false;
            } else if c == '|' {
                escaped = true;
            } else if c == '\'' {
                end = Some(index);
                break;
            }
        }
        let end = end?;
        attrs.insert(key, unescape(&after[..end]));
        rest = &after[end + 1..];
    }
    Some(Message {
        name: name.to_string(),
        attrs,
    })
}

/// A test id from a `locationHint`: `php_qn:///abs/T.php::\NS\T::m with data set "x"`
/// → `rel/T.php::NS\T::m["x"]`; `pest_qn://tests/X.php::`a` → it b` →
/// `tests/X.php::a::it b`. `None` for locations without a test part.
pub fn id_from_location(hint: &str, root: &Path) -> Option<String> {
    let (rest, pest) = if let Some(rest) = hint.strip_prefix("php_qn://") {
        (rest, false)
    } else if let Some(rest) = hint.strip_prefix("pest_qn://") {
        (rest, true)
    } else {
        (hint.strip_prefix("file://")?, false)
    };
    let (file, member) = match rest.split_once("::") {
        Some((file, member)) => (file, Some(member)),
        None => (rest, None),
    };
    let file = relative(root, file);
    let Some(member) = member else {
        return Some(file);
    };
    let (member, data_set) = split_data_set(member);
    let mut parts: Vec<String> = Vec::new();
    if pest {
        // `` `outer` → `inner` → it does x `` (Pest 2–4 describe chains).
        let segments: Vec<&str> = member.split(" → ").collect();
        for (index, segment) in segments.iter().enumerate() {
            let segment = segment.trim();
            if index + 1 < segments.len() {
                parts.push(segment.trim_matches('`').to_string());
            } else {
                parts.push(segment.to_string());
            }
        }
    } else {
        for part in member.split("::") {
            parts.push(part.trim_start_matches('\\').to_string());
        }
    }
    let mut id = file;
    for part in parts {
        id.push_str("::");
        id.push_str(&part);
    }
    if let Some(data_set) = data_set {
        id.push('[');
        id.push_str(&data_set);
        id.push(']');
    }
    Some(id)
}

/// `m with data set "x"` → (`m`, `"x"`); `m with data set #2` → (`m`, `#2`).
pub fn split_data_set(name: &str) -> (&str, Option<String>) {
    match name.rfind(" with data set ") {
        Some(index) => (
            &name[..index],
            Some(name[index + " with data set ".len()..].to_string()),
        ),
        None => (name, None),
    }
}

fn relative(root: &Path, file: &str) -> String {
    let path = Path::new(file);
    let text = if path.has_root() {
        path.strip_prefix(root)
            .map(|rel| rel.to_string_lossy().into_owned())
            .unwrap_or_else(|_| file.to_string())
    } else {
        file.to_string()
    };
    text.replace('\\', "/")
}

/// The absolute file of a test id.
pub fn id_file(id: &str, root: &Path) -> PathBuf {
    let file = id.split("::").next().unwrap_or(id);
    let path = Path::new(file);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// Is a failure message an error (an uncaught exception) rather than a failed assertion?
fn is_error(message: &str, comparison: bool) -> bool {
    if comparison || message.starts_with("Failed asserting") {
        return false;
    }
    // PHPUnit 9 writes `DivisionByZeroError : message`.
    let head = message.split(':').next().unwrap_or("").trim();
    !head.is_empty()
        && !head.contains(' ')
        && (head.ends_with("Error") || head.ends_with("Exception"))
}

struct Pending {
    result: TestResult,
}

/// Turns PHPUnit / Pest TeamCity output into [`TestEvent`]s.
pub struct TeamCityParser {
    root: PathBuf,
    /// Running tests by TeamCity name (several flows can interleave under ParaTest).
    running: BTreeMap<String, Pending>,
    /// Suite id stack (for tests whose `locationHint` is missing).
    suites: Vec<Option<String>>,
    summary: Summary,
    seen_messages: bool,
    /// Remote → local paths (tests run on a remote interpreter).
    mapper: Option<rustphp_run::php::PathMapper>,
}

impl TeamCityParser {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            running: BTreeMap::new(),
            suites: Vec::new(),
            summary: Summary::default(),
            seen_messages: false,
            mapper: None,
        }
    }

    /// Maps remote paths in locations and failure details back to local files.
    pub fn set_mapper(&mut self, mapper: rustphp_run::php::PathMapper) {
        self.mapper = Some(mapper);
    }

    fn local_hint(&self, hint: &str) -> String {
        let Some(mapper) = &self.mapper else {
            return hint.to_string();
        };
        let (scheme, rest) = hint.split_once("://").unwrap_or(("", hint));
        let (file, member) = match rest.split_once("::") {
            Some((file, member)) => (file, Some(member)),
            None => (rest, None),
        };
        let file = mapper.map(Path::new(file)).to_string_lossy().into_owned();
        match member {
            Some(member) => format!("{scheme}://{file}::{member}"),
            None => format!("{scheme}://{file}"),
        }
    }

    fn local_details(&self, details: &str) -> String {
        let Some(mapper) = &self.mapper else {
            return details.to_string();
        };
        details
            .lines()
            // PHPUnit 9 pads every frame (` /path/T.php:12 `).
            .map(|line| match line.trim().rsplit_once(':') {
                Some((file, number))
                    if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) =>
                {
                    format!("{}:{number}", mapper.map(Path::new(file)).display())
                }
                _ => line.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn id_of(&self, message: &Message) -> String {
        let name = message.get("name").unwrap_or_default();
        if let Some(id) = message
            .get("locationHint")
            .and_then(|hint| id_from_location(&self.local_hint(hint), &self.root))
        {
            return id;
        }
        match self.suites.iter().rev().flatten().next() {
            Some(parent) => format!("{parent}::{name}"),
            None => name.to_string(),
        }
    }

    fn collected(&self, id: &str, name: &str) -> TestEvent {
        let file = id_file(id, &self.root);
        TestEvent::Collected {
            id: id.to_string(),
            name: name.to_string(),
            path: file.is_file().then_some(file),
            line: None,
        }
    }

    /// One output line → events (non-service lines become output).
    pub fn line(&mut self, text: &str, is_stderr: bool) -> Vec<TestEvent> {
        let Some(message) = parse_message(text) else {
            // Output inside a running test belongs to it.
            if let Some(pending) = self.running.values_mut().last() {
                let target = if is_stderr {
                    &mut pending.result.stderr
                } else {
                    &mut pending.result.stdout
                };
                target.push_str(text);
                target.push('\n');
            }
            return vec![TestEvent::Output(text.to_string(), is_stderr)];
        };
        self.seen_messages = true;
        let name = message.get("name").unwrap_or_default().to_string();
        let mut events = Vec::new();
        match message.name.as_str() {
            "testSuiteStarted" => {
                let id = message
                    .get("locationHint")
                    .and_then(|hint| id_from_location(&self.local_hint(hint), &self.root))
                    .filter(|id| id.contains("::") || id.ends_with(".php"));
                if let Some(id) = &id {
                    events.push(self.collected(id, &name));
                }
                self.suites.push(id);
            }
            "testSuiteFinished" => {
                self.suites.pop();
            }
            "testStarted" => {
                let id = self.id_of(&message);
                let display = id.rsplit("::").next().unwrap_or(&id).to_string();
                events.push(self.collected(&id, &display));
                events.push(TestEvent::Started(id.clone()));
                self.running.insert(
                    name,
                    Pending {
                        result: TestResult {
                            id: id.clone(),
                            outcome: Outcome::Passed,
                            duration: 0.0,
                            message: String::new(),
                            traceback: String::new(),
                            stdout: String::new(),
                            stderr: String::new(),
                            xfail: false,
                            expected: None,
                            actual: None,
                        },
                    },
                );
            }
            "testFailed" => {
                let details = self.local_details(message.get("details").unwrap_or_default());
                if let Some(pending) = self.running.get_mut(&name) {
                    let text = message.get("message").unwrap_or_default().to_string();
                    let comparison = message.get("type") == Some("comparisonFailure")
                        || message.get("expected").is_some();
                    pending.result.outcome = if is_error(&text, comparison) {
                        Outcome::Error
                    } else {
                        Outcome::Failed
                    };
                    pending.result.traceback = details.trim_end().to_string();
                    if comparison {
                        pending.result.expected = message.get("expected").map(str::to_string);
                        pending.result.actual = message.get("actual").map(str::to_string);
                    }
                    pending.result.message = text;
                }
            }
            "testIgnored" => {
                if let Some(pending) = self.running.get_mut(&name) {
                    pending.result.outcome = Outcome::Skipped;
                    pending.result.message = message.get("message").unwrap_or_default().to_string();
                }
            }
            "testStdOut" | "testStdErr" => {
                if let Some(pending) = self.running.get_mut(&name) {
                    let out = message.get("out").unwrap_or_default();
                    if message.name == "testStdOut" {
                        pending.result.stdout.push_str(out);
                    } else {
                        pending.result.stderr.push_str(out);
                    }
                }
            }
            "testFinished" => {
                if let Some(mut pending) = self.running.remove(&name) {
                    pending.result.duration = message
                        .get("duration")
                        .and_then(|ms| ms.parse::<f64>().ok())
                        .unwrap_or(0.0)
                        / 1000.0;
                    self.summary.duration += pending.result.duration;
                    match pending.result.outcome {
                        Outcome::Passed => self.summary.passed += 1,
                        Outcome::Failed => self.summary.failed += 1,
                        Outcome::Skipped => self.summary.skipped += 1,
                        Outcome::Error => self.summary.errors += 1,
                    }
                    events.push(TestEvent::Result(pending.result));
                }
            }
            _ => {}
        }
        events
    }

    /// The process exited: unfinished tests become errors, then the summary.
    pub fn finish(&mut self, code: i32) -> Vec<TestEvent> {
        let mut events = Vec::new();
        for (_, mut pending) in std::mem::take(&mut self.running) {
            pending.result.outcome = Outcome::Error;
            if pending.result.message.is_empty() {
                pending.result.message = format!("The test process exited with code {code}");
            }
            self.summary.errors += 1;
            events.push(TestEvent::Result(pending.result));
        }
        if !self.seen_messages && code != 0 {
            events.push(TestEvent::Failed(format!(
                "The test runner exited with code {code} without TeamCity output (see the output)"
            )));
        }
        let mut summary = self.summary.clone();
        summary.exit_code = Some(code);
        events.push(TestEvent::Done(summary));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_and_escapes() {
        let message = parse_message(
            "##teamcity[testFailed name='t' message='it|'s|n|[x|]' details='a||b' flowId='1']",
        )
        .unwrap();
        assert_eq!(message.name, "testFailed");
        assert_eq!(message.get("message"), Some("it's\n[x]"));
        assert_eq!(message.get("details"), Some("a|b"));
        assert_eq!(parse_message("plain output"), None);
        assert_eq!(unescape("|0x00e9"), "é");
    }

    #[test]
    fn ids_from_locations() {
        let root = Path::new("/project");
        assert_eq!(
            id_from_location(
                "php_qn:///project/tests/Unit/CalcTest.php::\\Tests\\Unit\\CalcTest::testSums with data set \"one plus one\"",
                root
            )
            .as_deref(),
            Some("tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest::testSums[\"one plus one\"]")
        );
        assert_eq!(
            id_from_location("pest_qn://tests/P.php::`a` → `b c` → it works", root).as_deref(),
            Some("tests/P.php::a::b c::it works")
        );
        assert_eq!(
            id_from_location("pest_qn://tests/P.php::it x with data set \"(1, 2)\"", root)
                .as_deref(),
            Some("tests/P.php::it x[\"(1, 2)\"]")
        );
        assert!(is_error("DivisionByZeroError: div by zero", false));
        assert!(!is_error(
            "Failed asserting that 3 is identical to 4.",
            false
        ));
        assert!(!is_error("This test did not perform any assertions", false));
        assert!(is_error("DivisionByZeroError : div by zero", false));
    }

    /// PHPUnit 9 pads frames with spaces and writes `Error : message`; a
    /// remote (Docker) run maps `/opt/project` frames and locations back to
    /// the host project.
    #[test]
    fn phpunit_9_padded_frames_and_remote_paths_map_to_the_host() {
        let root = rustphp_core::test_paths::abs("/home/u/app");
        let mut parser = TeamCityParser::new(&root);
        parser.set_mapper(rustphp_run::php::PathMapper::new([(
            rustphp_core::test_paths::abs_str("/home/u/app").as_str(),
            "/opt/project",
        )]));
        let mut events = Vec::new();
        for line in [
            "##teamcity[testSuiteStarted name='Tests\\CalcTest' locationHint='php_qn:///opt/project/tests/CalcTest.php::\\Tests\\CalcTest' flowId='1']",
            "##teamcity[testStarted name='testError' locationHint='php_qn:///opt/project/tests/CalcTest.php::\\Tests\\CalcTest::testError' flowId='1']",
            "##teamcity[testFailed name='testError' message='DivisionByZeroError : div by zero' details=' /opt/project/src/Calc.php:14|n /opt/project/tests/CalcTest.php:29|n ' duration='0' flowId='1']",
            "##teamcity[testFinished name='testError' duration='0' flowId='1']",
            "##teamcity[testSuiteFinished name='Tests\\CalcTest' flowId='1']",
        ] {
            events.extend(parser.line(line, false));
        }
        let result = events
            .iter()
            .find_map(|event| match event {
                TestEvent::Result(result) => Some(result),
                _ => None,
            })
            .unwrap();
        assert_eq!(result.id, "tests/CalcTest.php::Tests\\CalcTest::testError");
        assert_eq!(result.outcome, Outcome::Error);
        assert_eq!(
            result.traceback,
            format!(
                "{}:14\n{}:29",
                rustphp_core::test_paths::abs_str("/home/u/app/src/Calc.php"),
                rustphp_core::test_paths::abs_str("/home/u/app/tests/CalcTest.php")
            )
        );
        assert!(events.iter().any(|event| matches!(
            event,
            TestEvent::Collected { id, .. } if id == "tests/CalcTest.php::Tests\\CalcTest"
        )));
    }
}
