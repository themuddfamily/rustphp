//! PHP language level (Settings › PHP › PHP language level) and its detection
//! from the `require.php` constraint of `composer.json`.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A PHP feature level the editor analyses against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PhpLanguageLevel {
    #[serde(rename = "5.6")]
    Php56,
    #[serde(rename = "7.0")]
    Php70,
    #[serde(rename = "7.1")]
    Php71,
    #[serde(rename = "7.2")]
    Php72,
    #[serde(rename = "7.3")]
    Php73,
    #[serde(rename = "7.4")]
    Php74,
    #[serde(rename = "8.0")]
    Php80,
    #[serde(rename = "8.1")]
    Php81,
    #[serde(rename = "8.2")]
    Php82,
    #[serde(rename = "8.3")]
    Php83,
    #[serde(rename = "8.4")]
    Php84,
    #[serde(rename = "8.5")]
    Php85,
}

impl Default for PhpLanguageLevel {
    fn default() -> Self {
        Self::LATEST
    }
}

impl fmt::Display for PhpLanguageLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (major, minor) = self.version();
        write!(f, "{major}.{minor}")
    }
}

impl PhpLanguageLevel {
    pub const ALL: [PhpLanguageLevel; 12] = [
        Self::Php56,
        Self::Php70,
        Self::Php71,
        Self::Php72,
        Self::Php73,
        Self::Php74,
        Self::Php80,
        Self::Php81,
        Self::Php82,
        Self::Php83,
        Self::Php84,
        Self::Php85,
    ];
    pub const OLDEST: PhpLanguageLevel = Self::Php56;
    pub const LATEST: PhpLanguageLevel = Self::Php85;

    pub fn version(self) -> (u32, u32) {
        match self {
            Self::Php56 => (5, 6),
            Self::Php70 => (7, 0),
            Self::Php71 => (7, 1),
            Self::Php72 => (7, 2),
            Self::Php73 => (7, 3),
            Self::Php74 => (7, 4),
            Self::Php80 => (8, 0),
            Self::Php81 => (8, 1),
            Self::Php82 => (8, 2),
            Self::Php83 => (8, 3),
            Self::Php84 => (8, 4),
            Self::Php85 => (8, 5),
        }
    }

    /// Settings label, e.g. `8.1 (enums, readonly properties, never type)`.
    pub fn label(self) -> String {
        let features = match self {
            Self::Php56 => "variadic functions, argument unpacking",
            Self::Php70 => "return types, scalar type hints",
            Self::Php71 => "nullable types, void return type",
            Self::Php72 => "object type, abstract function override",
            Self::Php73 => "flexible heredoc syntax, trailing commas in calls",
            Self::Php74 => "typed properties, arrow functions",
            Self::Php80 => "union types, named arguments, match",
            Self::Php81 => "enums, readonly properties, never type",
            Self::Php82 => "readonly classes, DNF types",
            Self::Php83 => "typed class constants, json_validate",
            Self::Php84 => "property hooks, asymmetric visibility",
            Self::Php85 => "pipe operator, clone with",
        };
        format!("{self} ({features})")
    }

    /// `"8.1"`, `"8.1.3"` or `"8"`; unknown or out-of-range versions clamp to
    /// the nearest supported level (`5.3` → 5.6, `9.0` → 8.5).
    pub fn parse(text: &str) -> Option<Self> {
        let version = Version::parse_partial(text.trim())?;
        Some(Self::for_version(version.0.major, version.0.minor))
    }

    /// The level a concrete PHP version supports (interpreter `PHP_VERSION`).
    pub fn for_version(major: u32, minor: u32) -> Self {
        let mut level = Self::OLDEST;
        for candidate in Self::ALL {
            if candidate.version() <= (major, minor) {
                level = candidate;
            }
        }
        level
    }

    /// The level of the lowest PHP version allowed by a Composer constraint
    /// (`^7.4 || ^8.0` → 7.4, `>=8.1 <8.3` → 8.1). `None` when the constraint
    /// is unparsable or matches no version.
    pub fn from_composer_constraint(constraint: &str) -> Option<Self> {
        let lowest = lowest_matching(constraint)?;
        Some(Self::for_version(lowest.major, lowest.minor))
    }

    /// Detection from the text of a `composer.json` (`require.php`).
    pub fn from_composer_json(text: &str) -> Option<Self> {
        let json: serde_json::Value = serde_json::from_str(text).ok()?;
        let constraint = json.get("require")?.get("php")?.as_str()?;
        Self::from_composer_constraint(constraint)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct V {
    major: u32,
    minor: u32,
    patch: u32,
}

/// A parsed version with the number of components the user wrote.
#[derive(Clone, Copy, Debug)]
struct Version(V, usize);

impl Version {
    /// `v8.1.2`, `8.1`, `8`; stability (`-dev`, `@beta`) and a fourth
    /// component are ignored. Wildcard components end the version.
    fn parse_partial(text: &str) -> Option<Version> {
        let text = text.trim_start_matches(['v', 'V']);
        let text = text.split(['@', '-', '+']).next()?;
        let mut parts = [0u32; 3];
        let mut count = 0;
        for part in text.split('.') {
            if matches!(part, "*" | "x" | "X") || count == 3 {
                break;
            }
            parts[count] = part.parse().ok()?;
            count += 1;
        }
        (count > 0).then_some(Version(
            V {
                major: parts[0],
                minor: parts[1],
                patch: parts[2],
            },
            count,
        ))
    }
    /// The smallest version above every version this partial one covers
    /// (`8.1` → `8.2.0`, `8` → `9.0.0`).
    fn next_after_partial(self) -> V {
        let V {
            major,
            minor,
            patch,
        } = self.0;
        match self.1 {
            1 => V {
                major: major + 1,
                minor: 0,
                patch: 0,
            },
            2 => V {
                major,
                minor: minor + 1,
                patch: 0,
            },
            _ => V {
                major,
                minor,
                patch: patch + 1,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    lower: V,
    lower_inclusive: bool,
    upper: Option<(V, bool)>,
}

impl Bounds {
    fn any() -> Self {
        Bounds {
            lower: V {
                major: 0,
                minor: 0,
                patch: 0,
            },
            lower_inclusive: true,
            upper: None,
        }
    }
    fn raise(&mut self, v: V, inclusive: bool) {
        if v > self.lower || (v == self.lower && !inclusive) {
            self.lower = v;
            self.lower_inclusive = inclusive;
        }
    }
    fn cap(&mut self, v: V, inclusive: bool) {
        match self.upper {
            Some((u, _)) if u < v => {}
            Some((u, false)) if u == v => {}
            _ => self.upper = Some((v, inclusive)),
        }
    }
    fn lowest(&self) -> Option<V> {
        let mut v = self.lower;
        if !self.lower_inclusive {
            v.patch += 1;
        }
        match self.upper {
            Some((u, true)) if v > u => None,
            Some((u, false)) if v >= u => None,
            _ => Some(v),
        }
    }
}

fn lowest_matching(constraint: &str) -> Option<V> {
    constraint
        .split("||")
        .flat_map(|alt| alt.split(" | "))
        .filter_map(|alternative| {
            let mut bounds = Bounds::any();
            let tokens = tokens(alternative);
            if tokens.is_empty() {
                return None;
            }
            let mut i = 0;
            while i < tokens.len() {
                // Hyphen range: `7.4 - 8.2`.
                if tokens.get(i + 1).map(String::as_str) == Some("-") && i + 2 < tokens.len() {
                    let from = Version::parse_partial(&tokens[i])?;
                    let to = Version::parse_partial(&tokens[i + 2])?;
                    bounds.raise(from.0, true);
                    if to.1 < 3 {
                        bounds.cap(to.next_after_partial(), false);
                    } else {
                        bounds.cap(to.0, true);
                    }
                    i += 3;
                    continue;
                }
                apply(&tokens[i], &mut bounds)?;
                i += 1;
            }
            bounds.lowest()
        })
        .min()
}

/// Splits an AND group on spaces and commas, joining a detached operator to
/// its version (`>= 7.4` → `>=7.4`).
fn tokens(alternative: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in alternative
        .split([' ', ',', '\t'])
        .filter(|w| !w.is_empty())
    {
        if let Some(last) = out.last_mut() {
            if matches!(
                last.as_str(),
                ">=" | "<=" | ">" | "<" | "=" | "==" | "!=" | "^" | "~"
            ) {
                last.push_str(word);
                continue;
            }
        }
        out.push(word.to_string());
    }
    out
}

fn apply(token: &str, bounds: &mut Bounds) -> Option<()> {
    let token = token.trim();
    if matches!(token, "*" | "x" | "X") || token.starts_with('@') {
        return Some(());
    }
    let (op, rest) = ["<=", ">=", "==", "!=", "<", ">", "=", "^", "~"]
        .iter()
        .find_map(|op| token.strip_prefix(op).map(|rest| (*op, rest)))
        .unwrap_or(("", token));
    let version = Version::parse_partial(rest)?;
    let wildcard = rest.contains(['*', 'x', 'X']) && op.is_empty();
    match op {
        ">=" => bounds.raise(version.0, true),
        // Composer normalises `7.4` to `7.4.0.0`, so `>7.4` admits 7.4.1.
        ">" => bounds.raise(version.0, false),
        "<=" => bounds.cap(version.0, true),
        "<" => bounds.cap(version.0, false),
        "!=" => {}
        "^" => {
            bounds.raise(version.0, true);
            let V { major, minor, .. } = version.0;
            let upper = if major > 0 || version.1 == 1 {
                V {
                    major: major + 1,
                    minor: 0,
                    patch: 0,
                }
            } else {
                V {
                    major: 0,
                    minor: minor + 1,
                    patch: 0,
                }
            };
            bounds.cap(upper, false);
        }
        "~" => {
            bounds.raise(version.0, true);
            let V { major, minor, .. } = version.0;
            let upper = if version.1 >= 3 {
                V {
                    major,
                    minor: minor + 1,
                    patch: 0,
                }
            } else {
                V {
                    major: major + 1,
                    minor: 0,
                    patch: 0,
                }
            };
            bounds.cap(upper, false);
        }
        _ if wildcard => {
            bounds.raise(version.0, true);
            bounds.cap(version.next_after_partial(), false);
        }
        // `8.1`, `=8.1.0`: an exact version.
        _ => {
            bounds.raise(version.0, true);
            bounds.cap(version.0, true);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::PhpLanguageLevel as L;

    #[test]
    fn composer_constraints_map_to_the_lowest_level() {
        let cases = [
            ("^7.4 || ^8.0", Some(L::Php74)),
            ("^8.0 | ^7.2", Some(L::Php72)),
            (">=8.1", Some(L::Php81)),
            (">= 8.1 <8.3", Some(L::Php81)),
            (">=7.2,<8.0", Some(L::Php72)),
            ("~7.1", Some(L::Php71)),
            ("~7.1.3", Some(L::Php71)),
            ("7.4.*", Some(L::Php74)),
            ("8.*", Some(L::Php80)),
            ("8.2.1", Some(L::Php82)),
            ("v8.3", Some(L::Php83)),
            (">7.4", Some(L::Php74)),
            ("<=7.0", Some(L::Php56)),
            (">7.4.0", Some(L::Php74)),
            ("7.3 - 8.1", Some(L::Php73)),
            ("^5.3", Some(L::Php56)),
            ("^9.0", Some(L::Php85)),
            ("*", Some(L::Php56)),
            ("^8.1@dev", Some(L::Php81)),
            (">=8.2 <8.1", None),
            ("not a version", None),
        ];
        for (constraint, expected) in cases {
            assert_eq!(
                L::from_composer_constraint(constraint),
                expected,
                "{constraint}"
            );
        }
    }

    #[test]
    fn composer_json_require_php_is_read() {
        let json = r#"{"name":"a/b","require":{"php":"^8.2","ext-json":"*"}}"#;
        assert_eq!(L::from_composer_json(json), Some(L::Php82));
        assert_eq!(L::from_composer_json(r#"{"require":{}}"#), None);
        assert_eq!(L::from_composer_json("{"), None);
    }

    #[test]
    fn versions_parse_and_clamp() {
        assert_eq!(L::parse("8.4.26"), Some(L::Php84));
        assert_eq!(L::parse("7"), Some(L::Php70));
        assert_eq!(L::parse("5.3"), Some(L::Php56));
        assert_eq!(L::parse("12.0"), Some(L::Php85));
        assert_eq!(L::parse("x"), None);
        assert_eq!(L::Php81.to_string(), "8.1");
        assert!(L::Php81.label().contains("enums"));
        assert_eq!(serde_json::to_string(&L::Php74).unwrap(), "\"7.4\"");
    }
}
