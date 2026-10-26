//! IDE support for PHP project `.env` files. Runtime expansion and quoting
//! remain owned by `config::parse_env_file`; this module adds byte ranges and
//! project-specific suggestions without changing how files are loaded.

use std::ops::Range;
use std::path::{Path, PathBuf};

use rustphp_syntax::php::{self, PhpToken, PhpTokenKind as K};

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

/// A dotenv declaration or a statically known PHP read of the same key.
/// Ranges cover the key itself, excluding PHP string quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub path: PathBuf,
    pub range: Range<usize>,
    pub name: String,
    pub declaration: bool,
}

fn valid_key(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// The literal key in a PHP string token, without evaluating interpolation or
/// escape sequences. Dynamic expressions cannot be linked to one declaration.
fn literal_key(source: &str, token: &PhpToken) -> Option<(String, Range<usize>)> {
    if token.kind != K::ConstantEncapsedString {
        return None;
    }
    let text = token.text(source);
    let quote = *text.as_bytes().first()?;
    if !matches!(quote, b'\'' | b'"') || text.as_bytes().last() != Some(&quote) {
        return None;
    }
    let name = text.get(1..text.len().checked_sub(1)?)?;
    valid_key(name).then(|| {
        let start = usize::from(token.range.start()) + 1;
        (name.to_string(), start..start + name.len())
    })
}

/// Resolve literal `env('KEY')`, `getenv('KEY')`, and `$_ENV['KEY']` reads.
/// PHP tokens prevent comments, inline HTML, and unrelated string contents
/// from appearing as references. Member calls and namespaced helpers are not
/// assumed to read dotenv values.
pub fn php_references(source: &str, path: &Path) -> Vec<Reference> {
    let (tokens, _) = php::tokenize(source);
    let significant: Vec<_> = tokens
        .iter()
        .filter(|token| !matches!(token.kind, K::Whitespace | K::Comment | K::DocComment))
        .collect();
    let mut references = Vec::new();
    for (index, token) in significant.iter().enumerate() {
        let text = token.text(source);
        let previous = index.checked_sub(1).and_then(|i| significant.get(i));
        let next = significant.get(index + 1);
        let array_access = token.kind == K::Variable
            && text == "$_ENV"
            && next.is_some_and(|next| next.kind == K::LBracket);
        let function_call = matches!(token.kind, K::String | K::NameFullyQualified)
            && matches!(
                text.trim_start_matches('\\').to_ascii_lowercase().as_str(),
                "env" | "getenv"
            )
            && next.is_some_and(|next| next.kind == K::LParen)
            && !previous.is_some_and(|prev| {
                matches!(
                    prev.kind,
                    K::Function
                        | K::ObjectOperator
                        | K::NullsafeObjectOperator
                        | K::DoubleColon
                        | K::New
                        | K::NsSeparator
                )
            });
        if !(array_access || function_call) {
            continue;
        }
        let (Some(literal), Some(close)) = (significant.get(index + 2), significant.get(index + 3))
        else {
            continue;
        };
        if !matches!(close.kind, K::RParen | K::Comma) && !array_access {
            continue;
        }
        if array_access && close.kind != K::RBracket {
            continue;
        }
        if let Some((name, range)) = literal_key(source, literal) {
            references.push(Reference {
                path: path.to_path_buf(),
                range,
                name,
                declaration: false,
            });
        }
    }
    references
}

/// Locate one key in an editor snapshot, including unsaved `.env` assignments.
pub fn document_references(source: &str, path: &Path, key: &str) -> Vec<Reference> {
    if !valid_key(key) {
        return Vec::new();
    }
    if is_dotenv(path) {
        assignment_lines(source)
            .into_iter()
            .filter(|(_, name)| name == key)
            .map(|(range, name)| Reference {
                path: path.to_path_buf(),
                range,
                name,
                declaration: true,
            })
            .collect()
    } else if matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("php" | "phtml" | "inc")
    ) {
        php_references(source, path)
            .into_iter()
            .filter(|reference| reference.name == key)
            .collect()
    } else {
        Vec::new()
    }
}

/// Return the dotenv key under the caret in a declaration or PHP read.
/// Use this with `project_references` from a background task, not on a UI frame.
pub fn key_at(source: &str, path: &Path, offset: usize) -> Option<String> {
    let references = if is_dotenv(path) {
        assignment_lines(source)
            .into_iter()
            .filter(|(_, name)| valid_key(name))
            .map(|(range, name)| Reference {
                path: path.to_path_buf(),
                range,
                name,
                declaration: true,
            })
            .collect()
    } else if matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("php" | "phtml" | "inc")
    ) {
        php_references(source, path)
    } else {
        Vec::new()
    };
    references
        .into_iter()
        .find(|reference| reference.range.contains(&offset))
        .map(|reference| reference.name)
}

/// Find matching `.env*` declarations and literal PHP reads in project files.
/// Walks respect ignore rules and skip vendor/build output, oversized files and
/// symlinks; callers can cancel between files. Open editor buffers may override
/// disk results at the UI boundary before showing Find Usages.
pub fn project_references(root: &Path, key: &str, cancelled: impl Fn() -> bool) -> Vec<Reference> {
    if !valid_key(key) {
        return Vec::new();
    }
    let mut references = Vec::new();
    let mut visited = 0usize;
    for entry in ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(false) // `.env` is normally ignored by Git but still belongs to this project.
        .follow_links(false)
        .filter_entry(|entry| {
            !entry.path().components().any(|part| {
                matches!(
                    part.as_os_str().to_str(),
                    Some("vendor" | "node_modules" | "target" | ".git")
                )
            })
        })
        .build()
        .filter_map(Result::ok)
    {
        if cancelled() || visited >= 20_000 {
            break;
        }
        let path = entry.path();
        if entry.file_type().is_none_or(|kind| !kind.is_file())
            || path.components().any(|part| {
                matches!(
                    part.as_os_str().to_str(),
                    Some("vendor" | "node_modules" | "target" | ".git")
                )
            })
        {
            continue;
        }
        let dotenv = is_dotenv(path);
        if !dotenv
            && !matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("php" | "phtml" | "inc")
            )
        {
            continue;
        }
        visited += 1;
        if !std::fs::metadata(path).is_ok_and(|meta| meta.len() <= 1024 * 1024) {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        if dotenv {
            references.extend(
                assignment_lines(&source)
                    .into_iter()
                    .filter(|(_, name)| name == key)
                    .map(|(range, name)| Reference {
                        path: path.to_path_buf(),
                        range,
                        name,
                        declaration: true,
                    }),
            );
        } else {
            references.extend(
                php_references(&source, path)
                    .into_iter()
                    .filter(|r| r.name == key),
            );
        }
    }
    references.sort_by(|a, b| a.path.cmp(&b.path).then(a.range.start.cmp(&b.range.start)));
    references
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_php_reads_have_precise_ranges_without_dynamic_or_member_false_positives() {
        let source = "<?php\n// env('DB_HOST')\n$x = env('DB_HOST', 'localhost');\n$y = getenv(\"DB_HOST\");\n$z = $_ENV['DB_HOST'];\n$other = $service->env('DB_HOST');\n$dynamic = env($name);\n$string = \"getenv('DB_HOST')\";\n$qualified = \\getenv('DB_HOST');\n";
        let path = Path::new("/project/config/database.php");
        let references = php_references(source, path);
        assert_eq!(references.len(), 4, "{references:?}");
        for reference in &references {
            assert_eq!(&source[reference.range.clone()], "DB_HOST");
            assert_eq!(reference.name, "DB_HOST");
            assert_eq!(
                key_at(source, path, reference.range.start),
                Some("DB_HOST".into())
            );
        }
        assert_eq!(key_at(source, path, source.find("$name").unwrap()), None);
        assert!(php_references("<?php env('DB_' . $suffix);", path).is_empty());
    }

    #[test]
    fn project_references_link_dotenv_declarations_to_php_reads() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::create_dir_all(root.join("vendor/library")).unwrap();
        std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(root.join(".env"), "# DB_HOST=wrong\nDB_HOST=localhost\n").unwrap();
        std::fs::write(root.join(".env.testing"), "DB_HOST=test\n").unwrap();
        std::fs::write(
            root.join("config/database.php"),
            "<?php\nreturn env('DB_HOST');\n",
        )
        .unwrap();
        std::fs::write(
            root.join("vendor/library/config.php"),
            "<?php env('DB_HOST');",
        )
        .unwrap();
        let references = project_references(root, "DB_HOST", || false);
        assert_eq!(references.len(), 3, "{references:?}");
        assert_eq!(references.iter().filter(|r| r.declaration).count(), 2);
        for reference in &references {
            let source = std::fs::read_to_string(&reference.path).unwrap();
            assert_eq!(&source[reference.range.clone()], "DB_HOST");
        }
        assert_eq!(
            key_at("DB_HOST=localhost", &root.join(".env"), 2),
            Some("DB_HOST".into())
        );
        assert!(project_references(root, "DB_HOST", || true).is_empty());
        assert!(project_references(root, "DB_HOST;", || false).is_empty());
    }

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
