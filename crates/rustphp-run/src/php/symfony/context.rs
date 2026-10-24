//! Symfony references inside code: route names (`path()`, `url()`,
//! `generateUrl()`, `redirectToRoute()`), service ids (`$container->get()`,
//! `'@id'` in YAML), parameters (`getParameter()`, `%name%`), templates
//! (`render()`, `#[Template]`) and console commands — for completion,
//! Go to Declaration and the unknown-route/service inspections.
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::{Location, SymfonyProject};

/// What a string literal (or YAML value) refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Route,
    Service,
    Parameter,
    Template,
}

/// A Symfony reference at a position: its kind and the byte range of the
/// referenced name (inside the quotes, or after `@` / between `%`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub kind: RefKind,
    pub range: Range<usize>,
    pub name: String,
}

const ROUTE_FUNCTIONS: &[&str] = &["path", "url", "generateUrl", "redirectToRoute", "generate"];
const TEMPLATE_FUNCTIONS: &[&str] = &[
    "render",
    "renderView",
    "renderBlock",
    "renderBlockView",
    "include",
    "Template",
    "stream",
];

/// The function called with the string starting at `quote` as its first argument.
fn callee(text: &str, quote: usize) -> Option<&str> {
    let before = text[..quote].trim_end();
    let before = before.strip_suffix('(')?.trim_end();
    let start = before
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map(|i| i + 1)
        .unwrap_or(0);
    Some(&before[start..])
}

/// The receiver expression before `->name(` (for `$container->get()`).
fn receiver(text: &str, quote: usize) -> &str {
    let before = text[..quote].trim_end().trim_end_matches('(').trim_end();
    let before = before
        .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_')
        .trim_end_matches("->");
    let start = before
        .rfind(|c: char| c.is_whitespace() || c == '(' || c == ',' || c == '=')
        .map(|i| i + 1)
        .unwrap_or(0);
    &before[start..]
}

/// String literals of PHP/Twig code: `(content range, quote offset)`.
fn strings(text: &str) -> Vec<(Range<usize>, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\'' || c == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != c && bytes[i] != b'\n' {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            if i < bytes.len() && bytes[i] == c {
                out.push((start + 1..i, start));
            }
        }
        i += 1;
    }
    out
}

/// The reference kind of the string whose opening quote is at `quote`.
fn kind_of_string(text: &str, quote: usize) -> Option<RefKind> {
    let function = callee(text, quote)?;
    if ROUTE_FUNCTIONS.contains(&function) {
        // `->generate()` only on a router / URL generator.
        if function == "generate"
            && !receiver(text, quote).to_lowercase().contains("router")
            && !receiver(text, quote).to_lowercase().contains("generator")
        {
            return None;
        }
        return Some(RefKind::Route);
    }
    if TEMPLATE_FUNCTIONS.contains(&function) {
        return Some(RefKind::Template);
    }
    if function == "getParameter" {
        return Some(RefKind::Parameter);
    }
    if function == "get" || function == "has" {
        let receiver = receiver(text, quote).to_lowercase();
        if receiver.contains("container") || receiver.contains("locator") {
            return Some(RefKind::Service);
        }
    }
    None
}

/// All Symfony references in PHP or Twig `text`.
pub fn code_references(text: &str) -> Vec<Reference> {
    strings(text)
        .into_iter()
        .filter_map(|(range, quote)| {
            let kind = kind_of_string(text, quote)?;
            Some(Reference {
                kind,
                name: text[range.clone()].to_string(),
                range,
            })
        })
        .collect()
}

/// References in a `services*.yaml` value: `'@service_id'` and `%parameter%`.
pub fn yaml_references(text: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let code = line.split(" #").next().unwrap_or(line);
        if !code.trim_start().starts_with('#') {
            // `@id` (quoted or bare), not `@@` escapes.
            let mut from = 0;
            while let Some(found) = code[from..].find('@') {
                let at = from + found;
                if code[at + 1..].starts_with('@') || code[..at].ends_with('@') {
                    from = at + 2;
                    continue;
                }
                let name: String = code[at + 1..]
                    .chars()
                    .take_while(|c| {
                        !c.is_whitespace() && !matches!(c, '\'' | '"' | ',' | ']' | '}')
                    })
                    .collect();
                let before = code[..at].trim_end();
                if before.ends_with(':') || before.ends_with(['\'', '"', '[', ',', '-']) {
                    out.push(Reference {
                        kind: RefKind::Service,
                        range: offset + at + 1..offset + at + 1 + name.len(),
                        name,
                    });
                }
                from = at + 1;
            }
            // `%name%` parameters.
            let mut from = 0;
            while let Some(found) = code[from..].find('%') {
                let start = from + found + 1;
                let Some(len) = code[start..].find('%') else {
                    break;
                };
                let name = &code[start..start + len];
                if !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
                {
                    out.push(Reference {
                        kind: RefKind::Parameter,
                        range: offset + start..offset + start + len,
                        name: name.to_string(),
                    });
                }
                from = start + len + 1;
            }
        }
        offset += line.len();
    }
    out
}

fn is_yaml(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "yaml" || e == "yml")
}

/// The reference whose name contains `offset` (caret), in a PHP, Twig or YAML file.
pub fn reference_at(path: &Path, text: &str, offset: usize) -> Option<Reference> {
    let references = if is_yaml(path) {
        yaml_references(text)
    } else {
        code_references(text)
    };
    references
        .into_iter()
        .find(|r| r.range.start <= offset && offset <= r.range.end)
}

/// Completion candidates `(label, detail)` for a reference kind.
pub fn candidates(project: &SymfonyProject, kind: RefKind) -> Vec<(String, String)> {
    match kind {
        RefKind::Route => project
            .routes
            .iter()
            .map(|r| (r.name.clone(), format!("{} {}", r.methods, r.path)))
            .collect(),
        RefKind::Service => project
            .services
            .iter()
            .filter(|s| !s.id.starts_with('.'))
            .map(|s| {
                (
                    s.id.clone(),
                    if s.alias.is_empty() {
                        s.class.clone()
                    } else {
                        format!("alias for {}", s.alias)
                    },
                )
            })
            .collect(),
        RefKind::Parameter => project
            .parameters
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        RefKind::Template => project
            .templates
            .iter()
            .map(|t| (t.clone(), "template".to_string()))
            .collect(),
    }
}

/// Where a reference is declared (route attribute/YAML or controller,
/// service definition or class, template file).
pub fn declaration(
    project: &SymfonyProject,
    templates_dir: &Path,
    reference: &Reference,
) -> Option<Location> {
    match reference.kind {
        RefKind::Route => project.route(&reference.name)?.location.clone(),
        RefKind::Service => {
            let service = project.service(&reference.name)?;
            if !service.alias.is_empty() && service.location.is_none() {
                return project.service(&service.alias)?.location.clone();
            }
            service.location.clone()
        }
        RefKind::Template => {
            let path: PathBuf = templates_dir.join(&reference.name);
            path.is_file().then_some(Location { path, line: 1 })
        }
        RefKind::Parameter => None,
    }
}

/// Unknown routes, services and templates referenced in `text`:
/// `(range, message)` for the inspections.
pub fn unknown_references(
    path: &Path,
    text: &str,
    project: &SymfonyProject,
    templates_dir: &Path,
) -> Vec<(Range<usize>, String)> {
    let references = if is_yaml(path) {
        yaml_references(text)
    } else {
        code_references(text)
    };
    references
        .into_iter()
        .filter(|r| !r.name.is_empty() && !r.name.contains(['$', '{', '~']))
        .filter_map(|r| {
            let known = match r.kind {
                RefKind::Route => project.route(&r.name).is_some() || project.routes.is_empty(),
                RefKind::Service => {
                    project.service(&r.name).is_some() || project.services.is_empty()
                }
                RefKind::Template => {
                    templates_dir.join(&r.name).is_file() || !r.name.ends_with(".twig")
                }
                RefKind::Parameter => {
                    project.parameters.contains_key(&r.name)
                        || project.parameters.is_empty()
                        || r.name.starts_with("env(")
                }
            };
            (!known).then(|| {
                let what = match r.kind {
                    RefKind::Route => "route",
                    RefKind::Service => "service",
                    RefKind::Template => "template",
                    RefKind::Parameter => "parameter",
                };
                (
                    r.range.clone(),
                    format!("Symfony: unknown {what} '{}'", r.name),
                )
            })
        })
        .collect()
}
