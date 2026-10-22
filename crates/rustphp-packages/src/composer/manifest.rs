//! `composer.json`: the project model (requirements, scripts, PSR-4
//! autoload roots, …) and a tolerant source scanner that locates members
//! (for gutter icons on `scripts`, navigation from package names) and the
//! completion context at a cursor, also while the file is being typed and
//! is not valid JSON.

use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

/// `require` or `require-dev`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Require,
    RequireDev,
}

impl Section {
    pub fn key(self) -> &'static str {
        match self {
            Section::Require => "require",
            Section::RequireDev => "require-dev",
        }
    }
}

/// A `scripts` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub name: String,
    /// The commands (a string becomes one command).
    pub commands: Vec<String>,
}

/// One `autoload(-dev).psr-4` mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Psr4Root {
    /// The namespace prefix with its trailing `\` (`App\`; empty for the
    /// fallback mapping).
    pub prefix: String,
    /// Directories relative to the project (`src/`).
    pub paths: Vec<String>,
    /// From `autoload-dev`.
    pub dev: bool,
}

/// The parts of a `composer.json` the IDE uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerJson {
    pub name: Option<String>,
    pub description: Option<String>,
    pub package_type: Option<String>,
    /// `(package, constraint)`, sorted by name.
    pub require: Vec<(String, String)>,
    pub require_dev: Vec<(String, String)>,
    pub scripts: Vec<Script>,
    pub psr4: Vec<Psr4Root>,
    pub minimum_stability: Option<String>,
    pub prefer_stable: bool,
    /// `config.vendor-dir` (default `vendor`).
    pub vendor_dir: String,
}

impl ComposerJson {
    /// Parses the document; `Err` for invalid JSON or a non-object root.
    pub fn parse(text: &str) -> Result<ComposerJson> {
        let value: Value = serde_json::from_str(text).context("invalid composer.json")?;
        let obj = value
            .as_object()
            .context("composer.json must contain a JSON object")?;
        let string = |key: &str| obj.get(key).and_then(Value::as_str).map(str::to_string);
        let pairs = |key: &str| -> Vec<(String, String)> {
            obj.get(key)
                .and_then(Value::as_object)
                .map(|m| {
                    // Sorted, so the order does not depend on whether a crate in the build enables
                    // serde_json's `preserve_order`.
                    let mut pairs: Vec<(String, String)> = m
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                        .collect();
                    pairs.sort();
                    pairs
                })
                .unwrap_or_default()
        };
        let mut scripts: Vec<Script> = obj
            .get("scripts")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(name, v)| Script {
                        name: name.clone(),
                        commands: match v {
                            Value::String(s) => vec![s.clone()],
                            Value::Array(items) => items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect(),
                            _ => Vec::new(),
                        },
                    })
                    .collect()
            })
            .unwrap_or_default();
        scripts.sort_by(|a, b| a.name.cmp(&b.name));
        let mut psr4 = Vec::new();
        for (key, dev) in [("autoload", false), ("autoload-dev", true)] {
            let Some(map) = obj
                .get(key)
                .and_then(|a| a.get("psr-4"))
                .and_then(Value::as_object)
            else {
                continue;
            };
            for (prefix, paths) in map {
                let paths = match paths {
                    Value::String(s) => vec![s.clone()],
                    Value::Array(items) => items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect(),
                    _ => Vec::new(),
                };
                psr4.push(Psr4Root {
                    prefix: prefix.clone(),
                    paths,
                    dev,
                });
            }
        }
        psr4.sort_by(|a, b| (a.dev, &a.prefix).cmp(&(b.dev, &b.prefix)));
        Ok(ComposerJson {
            name: string("name"),
            description: string("description"),
            package_type: string("type"),
            require: pairs("require"),
            require_dev: pairs("require-dev"),
            scripts,
            psr4,
            minimum_stability: string("minimum-stability"),
            prefer_stable: obj
                .get("prefer-stable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            vendor_dir: obj
                .get("config")
                .and_then(|c| c.get("vendor-dir"))
                .and_then(Value::as_str)
                .unwrap_or("vendor")
                .to_string(),
        })
    }

    /// Reads `dir/composer.json`.
    pub fn load(dir: &Path) -> Result<ComposerJson> {
        let path = dir.join("composer.json");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        ComposerJson::parse(&text)
    }

    /// The section that requires `package` (case-insensitive), if any.
    pub fn section_of(&self, package: &str) -> Option<Section> {
        let eq = |(name, _): &(String, String)| name.eq_ignore_ascii_case(package);
        if self.require.iter().any(eq) {
            Some(Section::Require)
        } else if self.require_dev.iter().any(eq) {
            Some(Section::RequireDev)
        } else {
            None
        }
    }

    /// The installed location of a package: `<vendor-dir>/<vendor>/<name>`.
    pub fn vendor_path(&self, project: &Path, package: &str) -> PathBuf {
        project
            .join(&self.vendor_dir)
            .join(package.to_ascii_lowercase())
    }
}

/// Platform requirements (the PHP version, extensions, libraries, the
/// Composer API): no Packagist package behind them.
pub fn is_platform_package(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    matches!(
        n.as_str(),
        "php"
            | "php-64bit"
            | "php-ipv6"
            | "php-zts"
            | "php-debug"
            | "hhvm"
            | "composer"
            | "composer-plugin-api"
            | "composer-runtime-api"
    ) || n.starts_with("ext-")
        || n.starts_with("lib-")
}

/// Whether `name` is a valid Packagist package name (`vendor/package`,
/// lower case, as Composer's schema requires).
pub fn is_valid_package_name(name: &str) -> bool {
    fn part(s: &str, double_dash: bool) -> bool {
        // [a-z0-9]([_.-]?[a-z0-9]+)* (`--` allowed in the package part).
        let bytes = s.as_bytes();
        if bytes.is_empty() || !is_alnum(bytes[0]) || !is_alnum(bytes[bytes.len() - 1]) {
            return false;
        }
        let mut run = 0;
        for &b in bytes {
            if is_alnum(b) {
                run = 0;
            } else if matches!(b, b'_' | b'.' | b'-') {
                run += 1;
                let max = if double_dash && b == b'-' { 2 } else { 1 };
                if run > max {
                    return false;
                }
            } else {
                return false;
            }
        }
        true
    }
    fn is_alnum(b: u8) -> bool {
        b.is_ascii_lowercase() || b.is_ascii_digit()
    }
    match name.split_once('/') {
        Some((vendor, package)) => part(vendor, false) && part(package, true),
        None => false,
    }
}

/// What a JSON value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
    /// Unterminated or unexpected text.
    Invalid,
}

/// An object member found in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonMember {
    /// Keys from the root to this member (array elements are not keyed;
    /// members inside arrays carry the array's key path).
    pub path: Vec<String>,
    /// The key's byte range, quotes included.
    pub key_range: Range<usize>,
    /// The value's byte range (empty at the colon when the value is
    /// missing).
    pub value_range: Range<usize>,
    pub kind: JsonKind,
    /// The unescaped string value, for string members.
    pub string_value: Option<String>,
}

impl JsonMember {
    pub fn key(&self) -> &str {
        self.path.last().map(String::as_str).unwrap_or("")
    }
}

/// Where the cursor is, for completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonPosition {
    /// At (or inside) an object key; `path` is the enclosing object's.
    Key {
        path: Vec<String>,
        prefix: String,
        /// The range to replace (the key's text without quotes, or empty).
        range: Range<usize>,
        /// Whether the key text has an opening quote already.
        quoted: bool,
    },
    /// At (or inside) a member value; `path` ends with the member's key.
    Value {
        path: Vec<String>,
        prefix: String,
        range: Range<usize>,
        quoted: bool,
    },
    /// An array element; `path` is the array member's.
    Element {
        path: Vec<String>,
        prefix: String,
        range: Range<usize>,
        quoted: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    BeginObject,
    EndObject,
    BeginArray,
    EndArray,
    Colon,
    Comma,
    /// Unescaped content; `terminated`.
    Str(String, bool),
    Literal(JsonKind),
}

fn tokens(text: &str) -> Vec<(Token, Range<usize>)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        let token = match c {
            b'{' => Token::BeginObject,
            b'}' => Token::EndObject,
            b'[' => Token::BeginArray,
            b']' => Token::EndArray,
            b':' => Token::Colon,
            b',' => Token::Comma,
            b'"' => {
                let mut j = i + 1;
                let mut raw_end = None;
                while j < bytes.len() {
                    match bytes[j] {
                        b'\\' => j += 2,
                        b'"' => {
                            raw_end = Some(j);
                            break;
                        }
                        b'\n' => break,
                        _ => j += 1,
                    }
                }
                let content_end = raw_end.unwrap_or(j.min(bytes.len()));
                let raw = &text[i + 1..content_end.max(i + 1)];
                let value = serde_json::from_str::<String>(&format!("\"{raw}\""))
                    .unwrap_or_else(|_| raw.to_string());
                i = raw_end.map_or(content_end, |e| e + 1);
                out.push((Token::Str(value, raw_end.is_some()), start..i));
                continue;
            }
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            _ => {
                let mut j = i;
                while j < bytes.len()
                    && !matches!(bytes[j], b'{' | b'}' | b'[' | b']' | b':' | b',' | b'"')
                    && !bytes[j].is_ascii_whitespace()
                {
                    j += 1;
                }
                let word = &text[i..j];
                let kind = match word {
                    "true" | "false" => JsonKind::Bool,
                    "null" => JsonKind::Null,
                    w if w.parse::<f64>().is_ok() => JsonKind::Number,
                    _ => JsonKind::Invalid,
                };
                i = j.max(i + 1);
                out.push((Token::Literal(kind), start..i));
                continue;
            }
        };
        i += 1;
        out.push((token, start..i));
    }
    out
}

enum Frame {
    Object {
        /// Path of this object.
        path: Vec<String>,
        /// The pending key (after it was read) and its range.
        key: Option<(String, Range<usize>)>,
        after_colon: bool,
    },
    Array {
        path: Vec<String>,
    },
}

/// Every object member in the source, in order (tolerant of errors: a
/// truncated document yields the members read so far).
pub fn json_members(text: &str) -> Vec<JsonMember> {
    scan(text, None).0
}

/// The completion position at byte `offset` (`None` outside any object,
/// e.g. before the root `{`, or after punctuation where nothing goes).
pub fn json_position(text: &str, offset: usize) -> Option<JsonPosition> {
    scan(text, Some(offset)).1
}

fn scan(text: &str, cursor: Option<usize>) -> (Vec<JsonMember>, Option<JsonPosition>) {
    let tokens = tokens(text);
    let mut members: Vec<JsonMember> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut position: Option<JsonPosition> = None;
    // Index of the member whose container value is still open.
    let mut open_members: Vec<Option<usize>> = Vec::new();
    let cursor_in = |range: &Range<usize>, terminated: bool| {
        cursor
            .is_some_and(|c| c > range.start && (c < range.end || (!terminated && c <= range.end)))
    };
    // Position for a cursor that falls between tokens.
    let gap_position = |stack: &[Frame], at: usize| -> Option<JsonPosition> {
        match stack.last()? {
            Frame::Object {
                path,
                key,
                after_colon,
            } => Some(match (key, after_colon) {
                (Some((k, _)), true) => JsonPosition::Value {
                    path: [path.clone(), vec![k.clone()]].concat(),
                    prefix: String::new(),
                    range: at..at,
                    quoted: false,
                },
                (None, _) => JsonPosition::Key {
                    path: path.clone(),
                    prefix: String::new(),
                    range: at..at,
                    quoted: false,
                },
                _ => return None,
            }),
            Frame::Array { path } => Some(JsonPosition::Element {
                path: path.clone(),
                prefix: String::new(),
                range: at..at,
                quoted: false,
            }),
        }
    };
    let mut prev_end = 0;
    for (token, range) in tokens {
        if position.is_none() {
            if let Some(c) = cursor {
                if c >= prev_end && c <= range.start && c > 0 && prev_end > 0 {
                    position = gap_position(&stack, c);
                }
            }
        }
        prev_end = range.end;
        // A value begins: record it for the pending key of an object frame.
        let value_kind: Option<(JsonKind, Option<String>)> = match &token {
            Token::BeginObject | Token::BeginArray => {
                let (parent_path, member) = match stack.last_mut() {
                    Some(Frame::Object {
                        path,
                        key: Some((k, key_range)),
                        after_colon: true,
                    }) => {
                        let child = [path.clone(), vec![k.clone()]].concat();
                        members.push(JsonMember {
                            path: child.clone(),
                            key_range: key_range.clone(),
                            value_range: range.start..range.end,
                            kind: if token == Token::BeginObject {
                                JsonKind::Object
                            } else {
                                JsonKind::Array
                            },
                            string_value: None,
                        });
                        (child, Some(members.len() - 1))
                    }
                    Some(Frame::Array { path }) => (path.clone(), None),
                    Some(Frame::Object { path, .. }) => (path.clone(), None),
                    None => (Vec::new(), None),
                };
                open_members.push(member);
                stack.push(if token == Token::BeginObject {
                    Frame::Object {
                        path: parent_path,
                        key: None,
                        after_colon: false,
                    }
                } else {
                    Frame::Array { path: parent_path }
                });
                continue;
            }
            Token::EndObject | Token::EndArray => {
                stack.pop();
                if let Some(Some(index)) = open_members.pop() {
                    members[index].value_range.end = range.end;
                }
                if let Some(Frame::Object {
                    key, after_colon, ..
                }) = stack.last_mut()
                {
                    *key = None;
                    *after_colon = false;
                }
                continue;
            }
            Token::Colon => {
                if let Some(Frame::Object { after_colon, .. }) = stack.last_mut() {
                    *after_colon = true;
                }
                continue;
            }
            Token::Comma => {
                if let Some(Frame::Object {
                    key, after_colon, ..
                }) = stack.last_mut()
                {
                    *key = None;
                    *after_colon = false;
                }
                continue;
            }
            Token::Str(s, terminated) => {
                match stack.last_mut() {
                    Some(Frame::Object {
                        path,
                        key,
                        after_colon,
                    }) if key.is_none() && !*after_colon => {
                        if position.is_none() && cursor_in(&range, *terminated) {
                            let c = cursor.unwrap_or(0);
                            position = Some(JsonPosition::Key {
                                path: path.clone(),
                                prefix: text[range.start + 1..c.min(text.len())].to_string(),
                                range: range.start + 1..if *terminated {
                                    range.end - 1
                                } else {
                                    range.end
                                },
                                quoted: true,
                            });
                        }
                        *key = Some((s.clone(), range.clone()));
                        continue;
                    }
                    Some(Frame::Object {
                        path,
                        key: Some((k, _)),
                        after_colon: true,
                    }) => {
                        if position.is_none() && cursor_in(&range, *terminated) {
                            let c = cursor.unwrap_or(0);
                            position = Some(JsonPosition::Value {
                                path: [path.clone(), vec![k.clone()]].concat(),
                                prefix: text[range.start + 1..c.min(text.len())].to_string(),
                                range: range.start + 1..if *terminated {
                                    range.end - 1
                                } else {
                                    range.end
                                },
                                quoted: true,
                            });
                        }
                    }
                    Some(Frame::Array { path })
                        if position.is_none() && cursor_in(&range, *terminated) =>
                    {
                        let c = cursor.unwrap_or(0);
                        position = Some(JsonPosition::Element {
                            path: path.clone(),
                            prefix: text[range.start + 1..c.min(text.len())].to_string(),
                            range: range.start + 1..if *terminated {
                                range.end - 1
                            } else {
                                range.end
                            },
                            quoted: true,
                        });
                    }
                    _ => {}
                }
                Some((JsonKind::String, Some(s.clone())))
            }
            Token::Literal(kind) => Some((*kind, None)),
        };
        if let (
            Some((kind, string_value)),
            Some(Frame::Object {
                path,
                key: key @ Some(_),
                after_colon: true,
            }),
        ) = (value_kind, stack.last_mut())
        {
            let (k, key_range) = key.clone().unwrap_or_default();
            members.push(JsonMember {
                path: [path.clone(), vec![k]].concat(),
                key_range,
                value_range: range.clone(),
                kind,
                string_value,
            });
            // The member is complete; a following `,` resets the frame.
            *key = Some((String::new(), 0..0));
        }
    }
    if position.is_none() {
        if let Some(c) = cursor {
            if c >= prev_end && prev_end > 0 {
                position = gap_position(&stack, c);
            }
        }
    }
    (members, position)
}

/// `scripts` entries with their key ranges (for gutter run icons).
pub fn script_keys(text: &str) -> Vec<(String, Range<usize>)> {
    json_members(text)
        .into_iter()
        .filter(|m| m.path.len() == 2 && m.path[0] == "scripts")
        .map(|m| (m.path[1].clone(), m.key_range))
        .collect()
}

/// A package requirement located in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageEntry {
    pub section: Section,
    pub name: String,
    /// The key's range, quotes included.
    pub name_range: Range<usize>,
    pub constraint: String,
    /// The value's range, quotes included.
    pub constraint_range: Range<usize>,
}

/// The `require` / `require-dev` entries in source order.
pub fn package_entries(text: &str) -> Vec<PackageEntry> {
    json_members(text)
        .into_iter()
        .filter(|m| m.path.len() == 2)
        .filter_map(|m| {
            let section = match m.path[0].as_str() {
                "require" => Section::Require,
                "require-dev" => Section::RequireDev,
                _ => return None,
            };
            Some(PackageEntry {
                section,
                name: m.path[1].clone(),
                name_range: m.key_range,
                constraint: m.string_value.unwrap_or_default(),
                constraint_range: m.value_range,
            })
        })
        .collect()
}

/// The package whose name (key) is at `offset`, for Ctrl+Click to
/// `vendor/<pkg>` and "Show package on Packagist".
pub fn package_at(text: &str, offset: usize) -> Option<PackageEntry> {
    package_entries(text)
        .into_iter()
        .find(|e| e.name_range.start <= offset && offset < e.name_range.end)
}

/// The Packagist page of a package.
pub fn packagist_url(package: &str) -> String {
    format!(
        "https://packagist.org/packages/{}",
        package.trim().to_ascii_lowercase()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
    "name": "acme/demo",
    "type": "project",
    "require": {
        "php": ">=8.1",
        "monolog/monolog": "^3.0"
    },
    "require-dev": { "phpunit/phpunit": "^10.5" },
    "autoload": { "psr-4": { "App\\": "src/" } },
    "autoload-dev": { "psr-4": { "App\\Tests\\": ["tests/", "tests2/"] } },
    "scripts": {
        "test": "phpunit",
        "check": ["@test", "phpstan analyse"]
    },
    "config": { "vendor-dir": "lib" }
}"#;

    #[test]
    fn parses_the_model() {
        let c = ComposerJson::parse(SAMPLE).unwrap();
        assert_eq!(c.name.as_deref(), Some("acme/demo"));
        assert_eq!(c.require.len(), 2);
        assert_eq!(c.require[0], ("monolog/monolog".into(), "^3.0".into()));
        assert_eq!(c.section_of("PHPUnit/phpunit"), Some(Section::RequireDev));
        assert_eq!(c.section_of("x/y"), None);
        assert_eq!(c.scripts[0].name, "check");
        assert_eq!(c.scripts[0].commands, ["@test", "phpstan analyse"]);
        assert_eq!(
            c.psr4,
            [
                Psr4Root {
                    prefix: "App\\".into(),
                    paths: vec!["src/".into()],
                    dev: false
                },
                Psr4Root {
                    prefix: "App\\Tests\\".into(),
                    paths: vec!["tests/".into(), "tests2/".into()],
                    dev: true
                }
            ]
        );
        assert_eq!(c.vendor_dir, "lib");
        assert_eq!(
            c.vendor_path(Path::new("/p"), "Monolog/Monolog"),
            Path::new("/p/lib/monolog/monolog")
        );
        assert!(ComposerJson::parse("[]").is_err());
        assert!(ComposerJson::parse("{").is_err());
    }

    #[test]
    fn package_names_and_platform_packages() {
        for ok in [
            "monolog/monolog",
            "symfony/http-kernel",
            "a/b",
            "my_v.x/p--k",
            "0/1",
        ] {
            assert!(is_valid_package_name(ok), "{ok}");
        }
        for bad in [
            "Monolog/monolog",
            "monolog",
            "a/b/c",
            "-a/b",
            "a/b-",
            "a__b/c",
            "a/b c",
            "/b",
        ] {
            assert!(!is_valid_package_name(bad), "{bad}");
        }
        assert!(is_platform_package("php"));
        assert!(is_platform_package("ext-mbstring"));
        assert!(is_platform_package("lib-icu"));
        assert!(is_platform_package("composer-runtime-api"));
        assert!(!is_platform_package("monolog/monolog"));
    }

    #[test]
    fn locates_members_scripts_and_packages() {
        let scripts = script_keys(SAMPLE);
        assert_eq!(
            scripts.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["test", "check"]
        );
        let (_, range) = &scripts[0];
        assert_eq!(&SAMPLE[range.clone()], "\"test\"");
        let packages = package_entries(SAMPLE);
        assert_eq!(packages.len(), 3);
        assert_eq!(packages[1].name, "monolog/monolog");
        assert_eq!(&SAMPLE[packages[1].constraint_range.clone()], "\"^3.0\"");
        assert_eq!(packages[2].section, Section::RequireDev);
        let at = SAMPLE.find("monolog/monolog").unwrap() + 3;
        assert_eq!(package_at(SAMPLE, at).unwrap().name, "monolog/monolog");
        assert!(package_at(SAMPLE, SAMPLE.find("\"^3.0\"").unwrap() + 1).is_none());
        let members = json_members(SAMPLE);
        let require = members.iter().find(|m| m.path == ["require"]).unwrap();
        assert_eq!(require.kind, JsonKind::Object);
        assert!(SAMPLE[require.value_range.clone()].ends_with('}'));
        let psr = members
            .iter()
            .find(|m| m.path == ["autoload-dev", "psr-4", "App\\Tests\\"])
            .unwrap();
        assert_eq!(psr.kind, JsonKind::Array);
        assert_eq!(
            packagist_url("Monolog/Monolog"),
            "https://packagist.org/packages/monolog/monolog"
        );
    }

    fn position(text_with_cursor: &str) -> Option<JsonPosition> {
        let offset = text_with_cursor.find('|').unwrap();
        let text = text_with_cursor.replacen('|', "", 1);
        json_position(&text, offset)
    }

    #[test]
    fn completion_positions() {
        assert_eq!(
            position(r#"{ "require": { "mono|" } }"#),
            Some(JsonPosition::Key {
                path: vec!["require".into()],
                prefix: "mono".into(),
                range: 16..20,
                quoted: true
            })
        );
        // Unterminated while typing.
        match position("{ \"require\": { \"mono|\n").unwrap() {
            JsonPosition::Key { path, prefix, .. } => {
                assert_eq!(path, ["require"]);
                assert_eq!(prefix, "mono");
            }
            other => panic!("{other:?}"),
        }
        match position(r#"{ "require": { "monolog/monolog": "^|" } }"#).unwrap() {
            JsonPosition::Value {
                path,
                prefix,
                quoted,
                ..
            } => {
                assert_eq!(path, ["require", "monolog/monolog"]);
                assert_eq!(prefix, "^");
                assert!(quoted);
            }
            other => panic!("{other:?}"),
        }
        match position("{\n  |\n}").unwrap() {
            JsonPosition::Key {
                path,
                prefix,
                quoted,
                ..
            } => {
                assert!(path.is_empty());
                assert_eq!(prefix, "");
                assert!(!quoted);
            }
            other => panic!("{other:?}"),
        }
        match position(r#"{ "a": 1, "type": |"#).unwrap() {
            JsonPosition::Value { path, .. } => assert_eq!(path, ["type"]),
            other => panic!("{other:?}"),
        }
        match position(r#"{ "autoload": { "psr-4": { "App\\": ["sr|"] } } }"#).unwrap() {
            JsonPosition::Element { path, prefix, .. } => {
                assert_eq!(path, ["autoload", "psr-4", "App\\"]);
                assert_eq!(prefix, "sr");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(position("| {}"), None);
    }
}
