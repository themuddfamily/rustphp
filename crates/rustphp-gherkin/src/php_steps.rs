//! Behat step definitions in PHP Context classes: attributes
//! (`#[Given('I have :count apples')]`, `#[Behat\Step\When('/^I add (\d+)$/')]`)
//! and the legacy annotations (`@Given I have :count apples`). Turnip
//! patterns (`:name` placeholders, `(s)` optional text, `word/other`
//! alternatives) and regular expressions both become regex matchers, so the
//! shared matching, navigation and undefined-step inspection work for Behat.
use std::path::Path;

use crate::model::StepKind;
use crate::stepdefs::{Matcher, StepDef};

fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A Turnip pattern as a regular expression (without anchors).
pub fn turnip_to_regex(pattern: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ':'
            && chars
                .get(i + 1)
                .is_some_and(|n| n.is_alphabetic() || *n == '_')
        {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let _name: String = chars[start..end].iter().collect();
            out.push_str(r#"(?:"[^"]*"|'[^']*'|[^\s"']+)"#);
            i = end;
            continue;
        }
        if c == '(' {
            if let Some(close) = chars[i..].iter().position(|c| *c == ')') {
                let inner: String = chars[i + 1..i + close].iter().collect();
                out.push_str(&format!("(?:{})?", regex_escape(&inner)));
                i += close + 1;
                continue;
            }
        }
        if !c.is_whitespace() {
            // `word/other` alternatives (whole words joined by `/`).
            let start = i;
            let mut end = i;
            while end < chars.len()
                && !chars[end].is_whitespace()
                && chars[end] != '('
                && chars[end] != ':'
            {
                end += 1;
            }
            let word: String = chars[start..end].iter().collect();
            if word.contains('/') && !word.starts_with('/') && !word.ends_with('/') {
                let alternatives: Vec<String> = word.split('/').map(regex_escape).collect();
                out.push_str(&format!("(?:{})", alternatives.join("|")));
            } else {
                out.push_str(&regex_escape(&word));
            }
            i = end;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// A regex step pattern (`/^I add (\d+)$/i`) without its delimiters and flags.
fn strip_regex(pattern: &str) -> Option<String> {
    let delimiter = pattern.chars().next()?;
    if !matches!(delimiter, '/' | '#' | '~' | '@') {
        return None;
    }
    let end = pattern.rfind(delimiter).filter(|&e| e > 0)?;
    let body = &pattern[1..end];
    let flags = &pattern[end + 1..];
    let mut regex = body
        .trim_start_matches('^')
        .trim_end_matches('$')
        .to_string();
    if flags.contains('i') {
        regex = format!("(?i){regex}");
    }
    Some(regex)
}

/// A step pattern as a regex matcher pattern.
pub fn behat_pattern_to_regex(pattern: &str) -> String {
    strip_regex(pattern).unwrap_or_else(|| turnip_to_regex(pattern))
}

fn kind_of(word: &str) -> Option<StepKind> {
    match word.rsplit('\\').next()? {
        "Given" => Some(StepKind::Given),
        "When" => Some(StepKind::When),
        "Then" => Some(StepKind::Then),
        _ => None,
    }
}

/// The string literal at the start of `text` (single or double quoted).
fn string_literal(text: &str) -> Option<(String, usize)> {
    let quote = text.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let mut value = String::new();
    let mut chars = text[1..].char_indices();
    while let Some((index, c)) = chars.next() {
        if c == '\\' {
            if let Some((_, next)) = chars.next() {
                if next == quote || next == '\\' {
                    value.push(next);
                } else {
                    value.push('\\');
                    value.push(next);
                }
            }
            continue;
        }
        if c == quote {
            return Some((value, index + 2));
        }
        value.push(c);
    }
    None
}

/// Is `source` a Behat context (it declares steps)?
pub fn looks_like_behat_context(source: &str) -> bool {
    source.contains("Behat\\")
        || ["@Given ", "@When ", "@Then ", "#[Given", "#[When", "#[Then"]
            .iter()
            .any(|marker| source.contains(marker))
}

/// Step definitions of a PHP Context class.
pub fn scan_php_step_definitions(source: &str, path: &Path) -> Vec<StepDef> {
    let mut out = Vec::new();
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_of = |offset: usize| line_starts.partition_point(|&s| s <= offset);
    let function_after = |offset: usize| -> String {
        source[offset..]
            .find("function ")
            .map(|at| {
                source[offset + at + 9..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect()
            })
            .unwrap_or_default()
    };
    // Attributes: `#[Given('…')]`, `#[\Behat\Step\When("…")]`.
    let mut from = 0;
    while let Some(found) = source[from..].find("#[") {
        let start = from + found + 2;
        // The attribute ends at `)]` (patterns may contain `]`), else at `]`.
        let close = source[start..]
            .find(")]")
            .map(|n| start + n + 1)
            .filter(|&end| !source[start..end].contains('\n'))
            .or_else(|| source[start..].find(']').map(|n| start + n))
            .unwrap_or(source.len());
        let rest = &source[start..close];
        let name_len = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '\\' || c == '_'))
            .unwrap_or(rest.len());
        let word = rest[..name_len].trim();
        let after = rest[name_len..].trim_start();
        if let (Some(kind), Some(args)) = (kind_of(word), after.strip_prefix('(')) {
            if let Some((pattern, _)) = string_literal(args.trim_start()) {
                let mut def = StepDef::new(
                    kind,
                    behat_pattern_to_regex(&pattern),
                    Matcher::Re,
                    path,
                    line_of(start),
                );
                def.function = function_after(close);
                out.push(def);
            }
        }
        from = close.max(start);
    }
    // Annotations: ` * @Given pattern` in docblocks.
    for (index, line) in source.lines().enumerate() {
        let text = line.trim().trim_start_matches(['/', '*']).trim();
        let Some(rest) = text.strip_prefix('@') else {
            continue;
        };
        let (word, pattern) = rest.split_once(' ').unwrap_or((rest, ""));
        let Some(kind) = kind_of(word) else { continue };
        let pattern = pattern.trim();
        if pattern.is_empty() {
            continue;
        }
        let mut def = StepDef::new(
            kind,
            behat_pattern_to_regex(pattern),
            Matcher::Re,
            path,
            index + 1,
        );
        def.function = function_after(line_starts.get(index).copied().unwrap_or(0));
        out.push(def);
    }
    out.sort_by_key(|def| def.line);
    out
}

/// A Behat step definition method for an undefined step: quoted strings and
/// numbers become Turnip placeholders (`:arg1`) and method parameters.
pub fn php_step_definition_stub(kind: StepKind, text: &str) -> String {
    let mut pattern = String::new();
    let mut params: Vec<String> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
            if let Some(end) = rest[1..].find(quote) {
                params.push(format!("$arg{}", params.len() + 1));
                pattern.push_str(&format!(":arg{}", params.len()));
                rest = &rest[end + 2..];
                continue;
            }
        }
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let previous = pattern.chars().last();
        if !digits.is_empty() && previous.is_none_or(|c| !c.is_alphanumeric()) {
            params.push(format!("$arg{}", params.len() + 1));
            pattern.push_str(&format!(":arg{}", params.len()));
            rest = &rest[digits.len()..];
            continue;
        }
        let c = rest.chars().next().unwrap();
        pattern.push(c);
        rest = &rest[c.len_utf8()..];
    }
    let attribute = match kind {
        StepKind::When => "When",
        StepKind::Then => "Then",
        _ => "Given",
    };
    let mut method = String::new();
    let mut upper = false;
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit()))
    {
        if method.is_empty() {
            method.push_str(&word.to_lowercase());
        } else {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                method.extend(first.to_uppercase());
                method.push_str(&chars.as_str().to_lowercase());
            }
        }
        upper = true;
    }
    if !upper {
        method.push_str("step");
    }
    let escaped = pattern.replace('\'', "\\'");
    format!(
        "    #[{attribute}('{escaped}')]\n    public function {method}({}): void\n    {{\n        throw new \\Behat\\Behat\\Tester\\Exception\\PendingException();\n    }}\n",
        params.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{find_step_definitions, parse};

    const CONTEXT: &str = r#"<?php
use Behat\Step\Given;
use Behat\Step\Then;

final class FeatureContext implements Context
{
    #[Given('I have the number :number')]
    public function iHaveTheNumber(int $number): void {}

    #[\Behat\Step\When('/^I add (\d+)$/')]
    public function iAdd(int $amount): void {}

    /**
     * @Then the result should be :expected
     */
    public function theResultShouldBe(int $expected): void {}

    #[Then('there is/are :count apple(s)')]
    public function apples(int $count): void {}
}
"#;

    #[test]
    fn behat_attributes_and_annotations_match_feature_steps() {
        let defs = scan_php_step_definitions(CONTEXT, Path::new("/p/FeatureContext.php"));
        let found: Vec<(usize, &str)> =
            defs.iter().map(|d| (d.line, d.function.as_str())).collect();
        assert_eq!(
            found,
            [
                (7, "iHaveTheNumber"),
                (10, "iAdd"),
                (14, "theResultShouldBe"),
                (18, "apples")
            ]
        );
        let feature = parse(
            "Feature: F\n  Scenario: S\n    Given I have the number 2\n    When I add 3\n    Then the result should be \"5\"\n    Then there is 1 apple\n    Then there are 3 apples\n    When I multiply by 3\n",
        );
        let steps = &feature.scenarios[0].steps;
        let lines: Vec<Option<usize>> = steps
            .iter()
            .map(|step| find_step_definitions(step, &defs).first().map(|d| d.line))
            .collect();
        assert_eq!(
            lines,
            [Some(7), Some(10), Some(14), Some(18), Some(18), None]
        );
        assert!(looks_like_behat_context(CONTEXT));
        assert!(!looks_like_behat_context("<?php echo 1;"));
    }

    #[test]
    fn stubs_for_undefined_steps() {
        assert_eq!(
            php_step_definition_stub(StepKind::When, "I multiply by 3"),
            "    #[When('I multiply by :arg1')]\n    public function iMultiplyBy($arg1): void\n    {\n        throw new \\Behat\\Behat\\Tester\\Exception\\PendingException();\n    }\n"
        );
        let stub = php_step_definition_stub(StepKind::Given, "a user \"bob\" with 2 roles");
        assert!(
            stub.contains("#[Given('a user :arg1 with :arg2 roles')]"),
            "{stub}"
        );
        assert!(stub.contains("aUserBobWithRoles($arg1, $arg2)"), "{stub}");
        let defs = scan_php_step_definitions(
            &format!("<?php\nclass C {{\n{stub}}}\n"),
            Path::new("/c.php"),
        );
        let feature = parse("Feature: F\n  Scenario: S\n    Given a user \"bob\" with 2 roles\n");
        assert_eq!(
            find_step_definitions(&feature.scenarios[0].steps[0], &defs).len(),
            1
        );
    }
}
