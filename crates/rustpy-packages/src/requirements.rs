//! `requirements.txt` parsing and "is this requirement satisfied" checks.

use serde::{Deserialize, Serialize};

use crate::version::{parse_version, specifier_matches};
use crate::InstalledPackage;

/// One requirement line of a `requirements.txt`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirement {
    pub name: String,
    /// Version specifier set without spaces, e.g. `>=1.2,<2`.
    pub specifier: Option<String>,
    pub extras: Vec<String>,
    /// Environment marker after `;`, e.g. `python_version < "3.8"`.
    pub marker: Option<String>,
    /// 1-based line number of the (first) physical line.
    pub line: usize,
    /// The logical line as written (continuations joined, comments stripped).
    pub raw: String,
}

/// PEP 503 name normalization: lowercase, runs of `-`, `_` and `.` become `-`.
pub fn normalize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut in_sep = false;
    for c in name.trim().chars() {
        if matches!(c, '-' | '_' | '.') {
            in_sep = true;
        } else {
            if in_sep {
                out.push('-');
                in_sep = false;
            }
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// Strips a `#` comment (at line start or after whitespace), like pip.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &line[..i];
        }
    }
    line
}

/// Parses requirement lines; option lines (`-r`, `-e`, `--index-url`, …),
/// URLs and paths are skipped.
pub fn parse_requirements(text: &str) -> Vec<Requirement> {
    // Join backslash continuations first (pip does this before stripping comments).
    let mut logical: Vec<(usize, String)> = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let continued =
            line.trim_end().ends_with('\\') && strip_comment(line).trim_end().ends_with('\\');
        let content = if continued {
            line.trim_end().trim_end_matches('\\').to_string()
        } else {
            line.to_string()
        };
        match pending.take() {
            Some((start, mut acc)) => {
                acc.push_str(&content);
                if continued {
                    pending = Some((start, acc));
                } else {
                    logical.push((start, acc));
                }
            }
            None => {
                if continued {
                    pending = Some((line_no, content));
                } else {
                    logical.push((line_no, content));
                }
            }
        }
    }
    if let Some(p) = pending {
        logical.push(p);
    }
    let mut out = Vec::new();
    for (line_no, raw_line) in logical {
        let raw = strip_comment(&raw_line).trim().to_string();
        if raw.is_empty() || raw.starts_with('-') {
            continue;
        }
        if let Some(req) = parse_requirement(&raw, line_no) {
            out.push(req);
        }
    }
    out
}

/// Parses one logical requirement (`name[extras] specifier ; marker`).
pub fn parse_requirement(raw: &str, line: usize) -> Option<Requirement> {
    let raw = raw.trim();
    let bytes = raw.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphanumeric() {
        return None; // paths, URLs, options
    }
    let mut i = 0;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_' | b'-'))
    {
        i += 1;
    }
    let name = raw[..i].to_string();
    let mut rest = raw[i..].trim_start();
    if rest.contains("://") && !rest.starts_with('@') && !rest.starts_with(';') {
        return None; // `git+https://…#egg=name` style lines
    }
    let mut extras = Vec::new();
    if let Some(after) = rest.strip_prefix('[') {
        let end = after.find(']')?;
        extras = after[..end]
            .split(',')
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty())
            .collect();
        rest = after[end + 1..].trim_start();
    }
    let (spec_part, marker) = match rest.split_once(';') {
        Some((s, m)) => (
            s.trim(),
            Some(m.trim().to_string()).filter(|m| !m.is_empty()),
        ),
        None => (rest.trim(), None),
    };
    let specifier = if spec_part.starts_with('@') {
        None // direct reference: `name @ https://…`
    } else {
        let s: String = spec_part
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '(' && *c != ')')
            .collect();
        Some(s).filter(|s| !s.is_empty())
    };
    Some(Requirement {
        name,
        specifier,
        extras,
        marker,
        line,
        raw: raw.to_string(),
    })
}

/// True when an installed version satisfies the requirement's specifier.
pub fn is_satisfied_by(req: &Requirement, installed_version: &str) -> bool {
    match &req.specifier {
        None => true,
        Some(spec) => specifier_matches(&parse_version(installed_version), spec),
    }
}

/// Requirements that are missing (`None`) or installed in a version that does
/// not match the specifier (`Some(installed version)`).
pub fn unsatisfied(
    reqs: &[Requirement],
    installed: &[InstalledPackage],
) -> Vec<(Requirement, Option<String>)> {
    let mut out = Vec::new();
    for req in reqs {
        let key = normalize_name(&req.name);
        match installed.iter().find(|p| normalize_name(&p.name) == key) {
            None => out.push((req.clone(), None)),
            Some(p) => {
                if !is_satisfied_by(req, &p.version) {
                    out.push((req.clone(), Some(p.version.clone())));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn normalizes_names() {
        assert_eq!(normalize_name("Django"), "django");
        assert_eq!(normalize_name("zope.interface"), "zope-interface");
        assert_eq!(normalize_name("Zope_Interface"), "zope-interface");
        assert_eq!(normalize_name("foo__bar--baz..qux"), "foo-bar-baz-qux");
        assert_eq!(normalize_name(" typing-extensions "), "typing-extensions");
    }

    #[test]
    fn parses_requirement_lines() {
        let text = "# deps\nrequests>=2.0,<3 # http\nDjango == 4.2 ; python_version >= \"3.8\"\n-r other.txt\n-e .\n--index-url https://example.invalid/simple\nnumpy[all,extra] ~= 1.26\nflask\n\n  \nblack @ https://example.invalid/black.whl\ngit+https://github.com/x/y.git#egg=y\n./local/path\nurllib3 (>=1.21.1)\ncoverage>=7 \\\n  ,<8\n";
        let reqs = parse_requirements(text);
        let names: Vec<&str> = reqs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["requests", "Django", "numpy", "flask", "black", "urllib3", "coverage"]
        );
        assert_eq!(reqs[0].specifier.as_deref(), Some(">=2.0,<3"));
        assert_eq!(reqs[0].line, 2);
        assert_eq!(reqs[0].raw, "requests>=2.0,<3");
        assert_eq!(reqs[1].specifier.as_deref(), Some("==4.2"));
        assert_eq!(reqs[1].marker.as_deref(), Some("python_version >= \"3.8\""));
        assert_eq!(reqs[2].extras, vec!["all", "extra"]);
        assert_eq!(reqs[2].specifier.as_deref(), Some("~=1.26"));
        assert_eq!(reqs[3].specifier, None);
        assert_eq!(reqs[4].specifier, None);
        assert_eq!(reqs[5].specifier.as_deref(), Some(">=1.21.1"));
        assert_eq!(reqs[6].specifier.as_deref(), Some(">=7,<8"));
        assert_eq!(reqs[6].line, 15);
    }

    #[test]
    fn reports_unsatisfied() {
        let reqs =
            parse_requirements("requests>=2.0\nDjango==4.2\nzope.interface\nmissing-pkg>=1\n");
        let installed = vec![
            InstalledPackage {
                name: "Requests".into(),
                version: "2.31.0".into(),
                location: Some(PathBuf::from("/x")),
                editable: false,
                summary: None,
            },
            InstalledPackage {
                name: "django".into(),
                version: "5.0".into(),
                location: None,
                editable: false,
                summary: None,
            },
            InstalledPackage {
                name: "zope_interface".into(),
                version: "6.0".into(),
                location: None,
                editable: false,
                summary: None,
            },
        ];
        let bad = unsatisfied(&reqs, &installed);
        assert_eq!(bad.len(), 2);
        assert_eq!(bad[0].0.name, "Django");
        assert_eq!(bad[0].1.as_deref(), Some("5.0"));
        assert_eq!(bad[1].0.name, "missing-pkg");
        assert_eq!(bad[1].1, None);
    }
}
