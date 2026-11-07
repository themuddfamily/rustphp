//! Symfony references inside code: route names (`path()`, `url()`,
//! `generateUrl()`, `redirectToRoute()`), service ids (`$container->get()`,
//! `'@id'` in YAML), parameters (`getParameter()`, `%name%`), templates
//! (`render()`, `#[Template]`) and console commands — for completion,
//! Go to Declaration and the unknown-route/service inspections.
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::{Location, SymfonyProject};
#[path = "service_context.rs"]
mod di;
pub use di::insertion;

/// What a string literal (or YAML value) refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Route,
    Service,
    Parameter,
    Template,
    /// `trans('key')`, `'key'|trans`, `t('key')`.
    Translation,
    /// `isGranted('ROLE_ADMIN')`, `#[IsGranted('EDIT')]`, `is_granted()`.
    Role,
    /// Event names in `getSubscribedEvents()`, `addListener()`, `#[AsEventListener]`.
    Event,
    /// `%env(NAME)%`, `$_ENV['NAME']`, `getenv('NAME')`.
    EnvVar,
    /// Keys of form options: `$builder->add('x', T::class, ['label' => …])`.
    FormOption,
    Class,
    Tag,
    InjectionTarget,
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

const TRANSLATION_FUNCTIONS: &[&str] = &["trans", "t", "transChoice"];
const ROLE_FUNCTIONS: &[&str] = &[
    "isGranted",
    "denyAccessUnlessGranted",
    "IsGranted",
    "is_granted",
    "hasRole",
];
const EVENT_FUNCTIONS: &[&str] = &[
    "addListener",
    "removeListener",
    "hasListeners",
    "getListeners",
];

/// The callee of the call whose argument list contains `at` (any argument).
fn enclosing_call(text: &str, at: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut i = at;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b')' | b']' => depth += 1,
            b'[' => {
                if depth == 0 {
                    // An array literal argument: keep going outwards.
                } else {
                    depth -= 1;
                }
            }
            b'(' => {
                if depth == 0 {
                    let before = text[..i].trim_end();
                    let start = before
                        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .map_or(0, |p| p + 1);
                    return Some(&before[start..]);
                }
                depth -= 1;
            }
            b';' | b'{' | b'}' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Whether the string at `quote` is a key (`'key' =>`) of an array literal
/// directly inside the call's arguments.
fn is_array_key(text: &str, end: usize) -> bool {
    text[(end + 1).min(text.len())..]
        .trim_start()
        .starts_with("=>")
}

/// The function whose body contains `at` (`function name(`).
fn enclosing_function_name(text: &str, at: usize) -> Option<&str> {
    let start = text[..at].rfind("function ")?;
    let rest = &text[start + "function ".len()..];
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    Some(&rest[..end])
}

/// The reference kind of the string with opening quote `quote` and closing
/// quote `end` (a twig filter after it counts too).
fn kind_with_context(text: &str, quote: usize, end: usize) -> Option<RefKind> {
    let after = text[(end + 1).min(text.len())..].trim_start();
    if after.starts_with("|trans") {
        return Some(RefKind::Translation);
    }
    if let Some(kind) = kind_of_string(text, quote) {
        return Some(kind);
    }
    let before = text[..quote].trim_end();
    if before.ends_with("$_ENV[") || before.ends_with("$_SERVER[") {
        return Some(RefKind::EnvVar);
    }
    if is_array_key(text, end) {
        if enclosing_function_name(text, quote) == Some("getSubscribedEvents") {
            return Some(RefKind::Event);
        }
        if matches!(
            enclosing_call(text, quote),
            Some("add" | "setDefaults" | "createForm" | "createNamed" | "create")
        ) {
            return Some(RefKind::FormOption);
        }
    }
    // Named attribute arguments: `#[AsEventListener(event: 'x')]`.
    if before.ends_with(':') {
        let named = before.trim_end_matches(':').trim_end();
        if named.ends_with("event") && enclosing_call(text, quote) == Some("AsEventListener") {
            return Some(RefKind::Event);
        }
    }
    None
}

/// The reference kind of the string whose opening quote is at `quote`.
fn kind_of_string(text: &str, quote: usize) -> Option<RefKind> {
    let function = callee(text, quote)?;
    if TRANSLATION_FUNCTIONS.contains(&function) {
        return Some(RefKind::Translation);
    }
    if ROLE_FUNCTIONS.contains(&function) {
        return Some(RefKind::Role);
    }
    if EVENT_FUNCTIONS.contains(&function) || function == "AsEventListener" {
        return Some(RefKind::Event);
    }
    if function == "getenv" {
        return Some(RefKind::EnvVar);
    }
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
            let kind = kind_with_context(text, quote, range.end)?;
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
            // `%env(NAME)%` / `%env(int:NAME)%` environment variables.
            let mut from = 0;
            while let Some(found) = code[from..].find("%env(") {
                let start = from + found + "%env(".len();
                let Some(len) = code[start..].find(')') else {
                    break;
                };
                let inner = &code[start..start + len];
                let name_start = inner.rfind(':').map_or(0, |i| i + 1);
                out.push(Reference {
                    kind: RefKind::EnvVar,
                    range: offset + start + name_start..offset + start + len,
                    name: inner[name_start..].to_string(),
                });
                from = start + len;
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
    let references = references(path, text);
    references
        .into_iter()
        .find(|r| r.range.start <= offset && offset <= r.range.end)
}

pub(crate) fn references(path: &Path, text: &str) -> Vec<Reference> {
    let mut references = if is_yaml(path) {
        yaml_references(text)
    } else {
        code_references(text)
    };
    for reference in di::references(path, text) {
        references.retain(|old| old.range != reference.range || old.kind != reference.kind);
        references.push(reference);
    }
    references.sort_by_key(|r| (r.range.start, r.range.end));
    references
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
        RefKind::Translation => project
            .translations
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        RefKind::Role => project
            .roles
            .iter()
            .map(|r| (r.clone(), "role / voter attribute".to_string()))
            .collect(),
        RefKind::Event => project.events.clone(),
        RefKind::EnvVar => project
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        RefKind::Class => {
            let mut names: std::collections::BTreeSet<_> =
                project.container.classes.keys().cloned().collect();
            names.extend(
                project
                    .services
                    .iter()
                    .filter(|s| !s.class.is_empty())
                    .map(|s| s.class.clone()),
            );
            names
                .into_iter()
                .map(|name| (name, "service class".into()))
                .collect()
        }
        RefKind::Tag => project
            .services
            .iter()
            .flat_map(|s| s.tags.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|tag| (tag, "service tag".into()))
            .collect(),
        RefKind::InjectionTarget => project
            .container
            .definitions
            .keys()
            .filter_map(|id| {
                id.split_once(" $")
                    .map(|(_, name)| (name.into(), "autowiring target".into()))
            })
            .collect(),
        RefKind::FormOption => super::extras::FORM_OPTIONS
            .iter()
            .map(|(o, d)| (o.to_string(), d.to_string()))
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
            service.location.clone().or_else(|| {
                project
                    .container
                    .resolved_id(&reference.name)
                    .and_then(|d| project.container.classes.get(&d.service.class))
                    .map(|c| c.location.clone())
            })
        }
        RefKind::Template => {
            let path: PathBuf = templates_dir.join(&reference.name);
            path.is_file().then_some(Location { path, line: 1 })
        }
        RefKind::Translation => project
            .translation_files
            .iter()
            .find(|(k, _)| *k == reference.name)
            .map(|(_, l)| l.clone()),
        RefKind::Class => project
            .container
            .classes
            .get(&reference.name)
            .map(|c| c.location.clone()),
        RefKind::Tag => project
            .services
            .iter()
            .find(|s| s.tags.contains(&reference.name))
            .and_then(|s| s.location.clone()),
        RefKind::InjectionTarget => project
            .container
            .definitions
            .iter()
            .find(|(id, _)| id.ends_with(&format!(" ${}", reference.name)))
            .and_then(|(_, d)| d.service.location.clone()),
        RefKind::Parameter => project
            .container
            .parameter_locations
            .get(&reference.name)
            .cloned(),
        RefKind::Role | RefKind::Event | RefKind::EnvVar | RefKind::FormOption => None,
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
    let references = references(path, text);
    let mut diagnostics: Vec<_> = references
        .into_iter()
        .filter(|r| !r.name.is_empty() && !r.name.contains(['$', '{', '~']))
        .filter_map(|r| {
            let known = match r.kind {
                RefKind::Route => {
                    project.route_incomplete
                        || project.route(&r.name).is_some()
                        || project.routes.is_empty()
                }
                RefKind::Service => {
                    project.container.incomplete
                        || project.service(&r.name).is_some()
                        || project.services.is_empty()
                }
                RefKind::Template => {
                    templates_dir.join(&r.name).is_file() || !r.name.ends_with(".twig")
                }
                RefKind::Parameter => {
                    project.container.incomplete
                        || project.parameters.contains_key(&r.name)
                        || project.parameters.is_empty()
                        || r.name.starts_with("env(")
                }
                RefKind::Translation => {
                    project.translations.is_empty()
                        || project.translations.contains_key(&r.name)
                        || r.name.contains(' ')
                }
                RefKind::Class => true,
                RefKind::Tag => {
                    project.container.incomplete
                        || project.services.iter().any(|s| s.tags.contains(&r.name))
                }
                RefKind::InjectionTarget => {
                    project.container.incomplete
                        || project
                            .container
                            .definitions
                            .keys()
                            .any(|id| id.ends_with(&format!(" ${}", r.name)))
                }
                RefKind::Role | RefKind::Event | RefKind::EnvVar | RefKind::FormOption => true,
            };
            (!known).then(|| {
                let what = match r.kind {
                    RefKind::Route => "route",
                    RefKind::Service => "service",
                    RefKind::Template => "template",
                    RefKind::Parameter => "parameter",
                    RefKind::Class => "service class",
                    RefKind::Tag => "service tag",
                    RefKind::InjectionTarget => "autowiring target",
                    _ => "translation key",
                };
                (
                    r.range.clone(),
                    format!("Symfony: unknown {what} '{}'", r.name),
                )
            })
        })
        .collect();
    if !project.container.incomplete {
        for wiring in &project.container.wiring {
            if wiring.location.path == path {
                if let Some(problem) = &wiring.problem {
                    let (start, end) = wiring.range;
                    if start <= end
                        && end <= text.len()
                        && text.get(start..end) == Some(format!("${}", wiring.argument).as_str())
                    {
                        diagnostics.push((start..end, format!("Symfony: {problem}")));
                    }
                }
            }
        }
    }
    diagnostics
}
