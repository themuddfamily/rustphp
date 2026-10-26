//! IDE support for PHP project `.env` files. Runtime expansion and quoting
//! remain owned by `config::parse_env_file`; this module adds byte ranges and
//! project-specific suggestions without changing how files are loaded.

use std::ops::Range;
use std::path::Path;

use crate::config::parse_env_file;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub range: Range<usize>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub insert: String,
    pub detail: String,
    pub start: usize,
}

// Names are deliberately limited to widely used directives; application-defined
// names come from the current document rather than an exhaustive framework list.
const KNOWN: &[(&str, &str, &str)] = &[
    (
        "APP_NAME",
        "Laravel",
        "Application name used by the framework.",
    ),
    (
        "APP_ENV",
        "Laravel",
        "Application environment, typically local or production.",
    ),
    (
        "APP_KEY",
        "Laravel",
        "Encryption key; generate with `php artisan key:generate`. Keep secret.",
    ),
    (
        "APP_DEBUG",
        "Laravel",
        "Enable detailed error pages locally; disable in production.",
    ),
    ("APP_URL", "Laravel", "Public application URL."),
    (
        "DB_CONNECTION",
        "Laravel",
        "Database driver selected by Laravel's database configuration.",
    ),
    ("DB_HOST", "Laravel", "Database server hostname."),
    ("DB_PORT", "Laravel", "Database server port."),
    ("DB_DATABASE", "Laravel", "Database name."),
    ("DB_USERNAME", "Laravel", "Database username."),
    ("DB_PASSWORD", "Laravel", "Database password. Keep secret."),
    ("CACHE_STORE", "Laravel", "Default cache store."),
    ("QUEUE_CONNECTION", "Laravel", "Default queue backend."),
    ("MAIL_MAILER", "Laravel", "Mail transport."),
    (
        "COMPOSER_AUTH",
        "Composer",
        "JSON credentials for Composer repositories. Keep secret.",
    ),
    (
        "COMPOSER_HOME",
        "Composer",
        "Composer configuration and cache home directory.",
    ),
    (
        "COMPOSER_CACHE_DIR",
        "Composer",
        "Composer cache directory.",
    ),
    (
        "COMPOSER_MEMORY_LIMIT",
        "Composer",
        "Memory limit for Composer's PHP process.",
    ),
    (
        "PHP_INI_SCAN_DIR",
        "PHP",
        "Directory searched for additional PHP ini files.",
    ),
    (
        "PHP_MEMORY_LIMIT",
        "PHP project",
        "Project-defined PHP memory limit; effective only if the application reads it.",
    ),
];

/// Recognize `.env`, `.env.example`, `.env.local`, `.env.testing`, and other
/// conventional dotenv variants, but not unrelated files ending in `.env`.
pub fn is_dotenv(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == ".env" || name.starts_with(".env."))
}

fn assignment_lines(text: &str) -> Vec<(Range<usize>, String)> {
    let mut entries = Vec::new();
    let mut offset = 0;
    let mut quote: Option<char> = None;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        if quote.is_some() {
            // A quoted value may span lines. Only inspect its opening line as
            // an assignment; an '=' in the body is not another key.
            quote = closing_quote(line, quote.unwrap());
            offset += raw.len();
            continue;
        }
        let lead = line.len() - line.trim_start().len();
        let trimmed = &line[lead..];
        if trimmed.is_empty() || trimmed.starts_with('#') {
            offset += raw.len();
            continue;
        }
        if let Some(eq) = trimmed.find('=') {
            let prefix = &trimmed[..eq];
            let key = prefix
                .strip_prefix("export ")
                .or_else(|| prefix.strip_prefix("export\t"))
                .unwrap_or(prefix);
            let start =
                offset + lead + (prefix.len() - key.len()) + (key.len() - key.trim_start().len());
            let key = key.trim();
            entries.push((start..start + key.len(), key.to_string()));
            let value = trimmed[eq + 1..].trim_start();
            if let Some(q @ ('\'' | '"')) = value.chars().next() {
                quote = closing_quote(&value[q.len_utf8()..], q);
            }
        }
        offset += raw.len();
    }
    entries
}

// Returns Some(quote) when the quoted value remains open. Escaped delimiters
// are ignored; this only controls scanning, not parsing or expansion.
fn closing_quote(text: &str, quote: char) -> Option<char> {
    let mut escape = false;
    for ch in text.chars() {
        if escape {
            escape = false;
        } else if ch == '\\' {
            escape = true;
        } else if ch == quote {
            return None;
        }
    }
    Some(quote)
}

pub fn validate(text: &str) -> Vec<Problem> {
    let (_, errors) = parse_env_file(text, |_| None);
    let mut problems = Vec::new();
    for error in errors {
        let Some((line, message)) = error.strip_prefix("line ").and_then(|s| s.split_once(": "))
        else {
            continue;
        };
        let Ok(line) = line.parse::<usize>() else {
            continue;
        };
        let start = text
            .split_inclusive('\n')
            .take(line.saturating_sub(1))
            .map(str::len)
            .sum::<usize>();
        let end = text[start..].find('\n').map_or(text.len(), |n| start + n);
        problems.push(Problem {
            range: start..end,
            message: message.to_string(),
        });
    }
    for (range, name) in assignment_lines(text) {
        let quoted = name.starts_with('\'') && name.ends_with('\'') && name.len() > 2;
        if !quoted && (name.is_empty() || name.chars().any(char::is_whitespace)) {
            problems.push(Problem {
                range: if range.is_empty() {
                    range.start..(range.start + 1).min(text.len())
                } else {
                    range
                },
                message: "Environment variable name must not be empty or contain whitespace".into(),
            });
        }
    }
    problems.sort_by_key(|p| p.range.start);
    problems
}

/// Complete assignment names from the current file and PHP project defaults.
/// The runtime parser decides which previously declared names are valid.
pub fn complete(text: &str, offset: usize) -> Vec<Completion> {
    let Some(before) = text.get(..offset) else {
        return Vec::new();
    };
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = &before[line_start..];
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.contains('=') {
        return Vec::new();
    }
    let prefix = trimmed.strip_prefix("export ").unwrap_or(trimmed);
    if !prefix
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Vec::new();
    }
    let start = offset - prefix.len();
    let (parsed, _) = parse_env_file(text, |_| None);
    let mut names: Vec<(String, String)> = KNOWN
        .iter()
        .map(|(name, source, doc)| (name.to_string(), format!("{source}: {doc}")))
        .collect();
    for (name, _) in parsed {
        if !names.iter().any(|(existing, _)| existing == &name) {
            names.push((name, "Defined in this file".into()));
        }
    }
    names
        .into_iter()
        .filter(|(name, _)| name.starts_with(prefix) && name != prefix)
        .map(|(label, detail)| Completion {
            insert: format!("{label}="),
            label,
            detail,
            start,
        })
        .collect()
}

pub fn documentation_at(text: &str, offset: usize) -> Option<String> {
    let (_, name) = assignment_lines(text)
        .into_iter()
        .find(|(range, _)| range.start <= offset && offset < range.end)?;
    KNOWN
        .iter()
        .find(|(key, _, _)| *key == name)
        .map(|(key, source, doc)| format!("**{key}** ({source})\n\n{doc}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn php_composer_laravel_fixture_uses_inherited_parser() {
        let fixture = include_str!("dotenv_fixture.env.example");
        assert!(validate(fixture).is_empty());
        let (values, errors) = parse_env_file(fixture, |_| None);
        assert!(errors.is_empty());
        assert!(values
            .iter()
            .any(|(key, value)| key == "APP_DEBUG" && value == "false"));
        assert!(values.iter().any(
            |(key, value)| key == "DESCRIPTION" && value.contains("DB_HOST=not_an_assignment")
        ));
        assert!(!values
            .iter()
            .any(|(key, _)| key == "DB_HOST=not_an_assignment"));
    }
    #[test]
    fn php_composer_laravel_examples_and_multiline_values() {
        let source = "APP_ENV=local\nCOMPOSER_HOME=/tmp/composer\nPHP_INI_SCAN_DIR=/etc/php\nDESCRIPTION=\"line one\nDB_PASSWORD=not a key\"\nAPP DEBUG=true\nBROKEN='missing\n";
        let issues = validate(source);
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert_eq!(&source[issues[0].range.clone()], "APP DEBUG");
        assert!(issues[1].message.contains("not closed"));
        let result = complete("APP_ENV=local\nDB_H", "APP_ENV=local\nDB_H".len());
        assert_eq!(result[0].label, "DB_HOST");
        assert_eq!(result[0].start, "APP_ENV=local\n".len());
        assert!(complete("# DB_H", 6).is_empty());
        assert!(complete("DB_HOST=local", 13).is_empty());
        assert!(documentation_at(source, 2).unwrap().contains("Laravel"));
        assert!(
            documentation_at(source, source.find("COMPOSER_HOME").unwrap())
                .unwrap()
                .contains("Composer")
        );
        assert!(
            documentation_at(source, source.find("PHP_INI_SCAN_DIR").unwrap())
                .unwrap()
                .contains("PHP")
        );
    }
    #[test]
    fn dotenv_paths_and_unicode_ranges() {
        assert!(is_dotenv(Path::new("/p/.env.production")));
        assert!(!is_dotenv(Path::new("/p/service.env")));
        let source = "# π🙂\nBAD NAME=1\nOK=\"x\" trailing\n";
        let issues = validate(source);
        assert_eq!(&source[issues[0].range.clone()], "BAD NAME");
        assert_eq!(&source[issues[1].range.clone()], "OK=\"x\" trailing");
    }
}
