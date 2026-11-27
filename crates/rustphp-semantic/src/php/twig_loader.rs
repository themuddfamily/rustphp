//! Captured Twig loader metadata. No PHP/config execution or host environment
//! reads. Explicit roots may be outside the project; template names must stay
//! within their configured canonical root.
//! Contracts: Twig api.html#loaders; Symfony configuration/twig.html and
//! configuration.html (package/env/when@ ordering).
use super::*;
use rustphp_core::vfs::PlainCanonicalize as _;
use rustphp_syntax::{
    php::{
        ast::{self, PhpAstNode},
        PhpNodeKind as N, PhpSyntaxNode,
    },
    yaml::{self, Document, Kind},
};
use std::collections::BTreeSet;
use yaml_rust2::scanner::TScalarStyle;

#[derive(Clone, Debug)]
pub struct ConfigInput {
    pub path: PathBuf,
    pub text: String,
}
pub struct LoaderProject<'a> {
    pub root: &'a Path,
    pub db: &'a PhpDb,
    pub php_files: &'a [PathBuf],
    /// Captured config and .env files; editor overlays replace disk text.
    pub configs: &'a [ConfigInput],
    /// Explicit target environment, or the captured literal .env default.
    /// Absent metadata keeps differing environment configurations ambiguous.
    pub environment: Option<&'a str>,
    pub cancellation: Option<&'a CancellationToken>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Roots {
    paths: Vec<PathBuf>,
    unknown: bool,
}
/// An ordered search path per namespace. `__main__` is Twig's default namespace.
/// Unknown metadata suppresses resolution rather than selecting a guessed root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TwigLoader {
    namespaces: BTreeMap<String, Roots>,
    unknown: bool,
    pub configured: bool,
}
impl TwigLoader {
    /// A bounded capture could omit a higher-priority file/config. Never
    /// resolve a lower-priority candidate from that partial inventory.
    pub fn mark_incomplete(&mut self) {
        self.unknown = true;
        self.configured = true;
    }

    pub fn roots(&self, namespace: &str) -> Option<&[PathBuf]> {
        if self.unknown {
            return None;
        }
        self.namespaces
            .get(namespace)
            .filter(|r| !r.unknown)
            .map(|r| r.paths.as_slice())
    }
    pub fn all_roots(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if self.unknown {
            return out;
        }
        for roots in self.namespaces.values().filter(|r| !r.unknown) {
            for path in &roots.paths {
                if !out.contains(path) {
                    out.push(path.clone())
                }
            }
        }
        out
    }
    pub fn namespaces(&self) -> impl Iterator<Item = &str> {
        self.namespaces
            .keys()
            .filter(|n| self.roots(n).is_some())
            .map(String::as_str)
    }
    pub fn name_parts(name: &str) -> Option<(&str, &str)> {
        let (namespace, relative) = if let Some(name) = name.strip_prefix('@') {
            let (ns, path) = name.split_once('/')?;
            if ns.is_empty() {
                return None;
            }
            (ns, path)
        } else {
            ("__main__", name)
        };
        if relative.is_empty()
            || Path::new(relative).is_absolute()
            || relative.contains('\\')
            || relative
                .split('/')
                .any(|s| s.is_empty() || s == ".." || s == ".")
        {
            return None;
        }
        Some((namespace, relative))
    }
    pub fn resolve<'a>(
        &self,
        name: &str,
        templates: &'a [(PathBuf, String)],
    ) -> Option<&'a (PathBuf, String)> {
        let (ns, name) = Self::name_parts(name)?;
        self.roots(ns)?
            .iter()
            .find_map(|root| templates.iter().find(|(path, _)| path == &root.join(name)))
    }
    pub fn template_names(&self, templates: &[(PathBuf, String)]) -> Vec<String> {
        let mut names = BTreeSet::new();
        for namespace in self.namespaces() {
            if let Some(roots) = self.roots(namespace) {
                for root in roots {
                    for (path, _) in templates {
                        if let Ok(relative) = path.strip_prefix(root) {
                            let relative = relative.to_string_lossy().replace('\\', "/");
                            let name = if namespace == "__main__" {
                                relative
                            } else {
                                format!("@{namespace}/{relative}")
                            };
                            if self.resolve(&name, templates).is_some() {
                                names.insert(name);
                            }
                        }
                    }
                }
            }
        }
        names.into_iter().collect()
    }
    fn add(&mut self, namespace: &str, path: Option<PathBuf>, prepend: bool) {
        self.configured = true;
        let roots = self.namespaces.entry(namespace.into()).or_default();
        if let Some(path) = path {
            if prepend {
                roots.paths.retain(|p| p != &path);
                roots.paths.insert(0, path)
            } else if !roots.paths.contains(&path) {
                roots.paths.push(path)
            }
        } else {
            roots.unknown = true
        }
    }
    fn merge_possible(&mut self, other: Self) {
        self.configured |= other.configured;
        self.unknown |= other.unknown;
        for (name, roots) in other.namespaces {
            match self.namespaces.get_mut(&name) {
                Some(old) if *old != roots => old.unknown = true,
                Some(_) => {}
                None => {
                    self.namespaces.insert(name, roots);
                }
            }
        }
    }
}
impl LoaderProject<'_> {
    fn cancelled(&self) -> bool {
        self.cancellation.is_some_and(|c| c.is_cancelled())
    }
}
/// Resolve explicit roots without executing project code. External roots are
/// valid; canonicalize existing prefixes and retain any non-existing suffix.
fn safe_path(_project: &Path, base: &Path, value: &str) -> Option<PathBuf> {
    if value.contains('\0') || value.contains('%') || value.contains('$') || value.contains("://") {
        return None;
    }
    let combined = if Path::new(value).is_absolute() {
        PathBuf::from(value)
    } else {
        base.join(value)
    };
    let mut normalized = PathBuf::new();
    for part in combined.components() {
        match part {
            std::path::Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            std::path::Component::CurDir => {}
            part => normalized.push(part.as_os_str()),
        }
    }
    let mut ancestor = normalized.clone();
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        suffix.push(ancestor.file_name()?.to_os_string());
        ancestor.pop();
    }
    let mut actual = ancestor.canonicalize_plain().ok()?;
    for part in suffix.into_iter().rev() {
        actual.push(part)
    }
    Some(actual)
}
fn scalar(doc: &Document, id: usize) -> Option<&str> {
    let node = doc.nodes.get(id)?;
    if node.tag.is_some() {
        return None;
    }
    match &node.kind {
        Kind::Scalar { value, .. } => Some(value),
        _ => None,
    }
}
fn mapping(doc: &Document, id: usize) -> Option<&[(usize, usize)]> {
    match &doc.nodes.get(id)?.kind {
        Kind::Mapping(pairs) => Some(pairs),
        _ => None,
    }
}
fn field(doc: &Document, id: usize, key: &str) -> Option<usize> {
    let pairs = mapping(doc, id)?;
    let mut found = None;
    for (k, v) in pairs {
        if scalar(doc, *k) == Some(key) {
            if found.is_some() {
                return None;
            }
            found = Some(*v)
        }
    }
    found
}
fn parameter_path(root: &Path, value: &str) -> Option<PathBuf> {
    let value = value.replace("%kernel.project_dir%", &root.to_string_lossy());
    safe_path(root, root, &value)
}
fn is_null(doc: &Document, id: usize) -> bool {
    matches!(&doc.nodes[id].kind,Kind::Scalar{value,style:TScalarStyle::Plain} if matches!(value.as_str(),""|"~"|"null"|"Null"|"NULL"))
}
fn default_namespace(doc: &Document, id: usize) -> bool {
    is_null(doc, id)
        || scalar(doc, id).is_some_and(|v| v.is_empty() || v == "0")
        || matches!(&doc.nodes[id].kind,Kind::Scalar{value,style:TScalarStyle::Plain}if matches!(value.as_str(),"false"|"False"|"FALSE"))
}

fn string_scalar(doc: &Document, id: usize) -> Option<&str> {
    let value = scalar(doc, id)?;
    if let Kind::Scalar {
        style: TScalarStyle::Plain,
        ..
    } = &doc.nodes[id].kind
    {
        if is_null(doc, id)
            || matches!(
                value.to_ascii_lowercase().as_str(),
                "true" | "false" | ".inf" | "-.inf" | ".nan"
            )
            || value.parse::<f64>().is_ok()
            || value.starts_with("0x")
        {
            return None;
        }
    }
    Some(value)
}
fn default_disabled(doc: &Document, id: usize) -> bool {
    is_null(doc, id)
        || scalar(doc, id) == Some("")
        || matches!(&doc.nodes[id].kind,Kind::Scalar{value,style:TScalarStyle::Plain}if value.eq_ignore_ascii_case("false"))
}
fn namespace(value: &str) -> Option<&str> {
    (!value.is_empty()
        && !value.contains(['@', '/', '\\', '%', '$'])
        && !value.chars().any(char::is_whitespace))
    .then_some(value)
}
#[derive(Default)]
struct Symfony {
    paths: Vec<(String, Option<PathBuf>)>,
    default: Option<Option<PathBuf>>,
    default_unknown: bool,
    unknown: bool,
    configured: bool,
}
fn twig_config(p: &LoaderProject<'_>, doc: &Document, id: usize, state: &mut Symfony) {
    let Some(pairs) = mapping(doc, id) else {
        state.unknown = true;
        return;
    };
    state.configured = true;
    for (k, v) in pairs {
        match scalar(doc, *k) {
            Some("default_path") => {
                state.default_unknown = false;
                state.default = Some(if default_disabled(doc, *v) {
                    None
                } else {
                    string_scalar(doc, *v).and_then(|v| parameter_path(p.root, v))
                });
                if !default_disabled(doc, *v) && state.default == Some(None) {
                    state.default_unknown = true
                }
            }
            Some("paths") => {
                let paths: Vec<_> = match &doc.nodes[*v].kind {
                    Kind::Mapping(pairs) => pairs
                        .iter()
                        .map(|(key, value)| {
                            if scalar(doc, *key).is_some_and(|k| k.parse::<usize>().is_ok()) {
                                (string_scalar(doc, *value), Some("__main__"))
                            } else {
                                (
                                    scalar(doc, *key),
                                    if default_namespace(doc, *value) {
                                        Some("__main__")
                                    } else {
                                        string_scalar(doc, *value).and_then(namespace)
                                    },
                                )
                            }
                        })
                        .collect(),
                    Kind::Sequence(values) => values
                        .iter()
                        .map(|v| (string_scalar(doc, *v), Some("__main__")))
                        .collect(),
                    _ => {
                        state.unknown = true;
                        continue;
                    }
                };
                for (raw, ns) in paths {
                    let Some(ns) = ns else {
                        state.unknown = true;
                        continue;
                    };
                    let value = raw.and_then(|v| parameter_path(p.root, v));
                    if let Some(index) = state
                        .paths
                        .iter()
                        .position(|(_, path)| path.is_some() && *path == value)
                    {
                        state.paths[index] = (ns.into(), value)
                    } else {
                        state.paths.push((ns.into(), value));
                    }
                }
            }
            Some("<<") | None => state.unknown = true,
            _ => {}
        }
    }
}
fn config_file(
    p: &LoaderProject<'_>,
    input: &ConfigInput,
    environment: Option<&str>,
    state: &mut Symfony,
    seen: &mut BTreeSet<PathBuf>,
    depth: usize,
) {
    if depth >= 16 || p.cancelled() {
        state.unknown = true;
        return;
    }
    if !seen.insert(input.path.clone()) {
        state.unknown = true;
        return;
    }
    let Ok(documents) = yaml::parse(&input.text) else {
        state.unknown = true;
        return;
    };
    if documents.len() != 1 {
        state.unknown = true;
        return;
    }
    let doc = &documents[0];
    if doc.nodes.iter().any(|node| {
        if let Kind::Mapping(pairs) = &node.kind {
            let mut keys = BTreeSet::new();
            pairs
                .iter()
                .filter_map(|(key, _)| scalar(doc, *key))
                .any(|key| !keys.insert(key))
        } else {
            false
        }
    }) {
        state.unknown = true;
        return;
    }

    config_section(
        p,
        input,
        ConfigSection {
            doc,
            node: doc.root,
        },
        environment,
        state,
        seen,
        depth,
    );
    seen.remove(&input.path);
}
/// A YAML section and its owning document must always travel together.
struct ConfigSection<'a> {
    doc: &'a Document,
    node: usize,
}

fn config_section(
    p: &LoaderProject<'_>,
    input: &ConfigInput,
    section: ConfigSection<'_>,
    environment: Option<&str>,
    state: &mut Symfony,
    seen: &mut BTreeSet<PathBuf>,
    depth: usize,
) {
    let ConfigSection { doc, node: section } = section;
    // Imports precede local config. Only captured YAML imports are
    // inspected; executable PHP/XML/import expressions remain unknown.
    if let Some(imports) = field(doc, section, "imports") {
        if let Kind::Sequence(imports) = &doc.nodes[imports].kind {
            for item in imports {
                let resource = field(doc, *item, "resource").and_then(|v| scalar(doc, v));
                let Some(resource) = resource else {
                    state.unknown = true;
                    continue;
                };
                let Some(path) = safe_path(p.root, input.path.parent().unwrap_or(p.root), resource)
                else {
                    state.unknown = true;
                    continue;
                };
                let mut matches: Vec<_> = if let Some(pattern) = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| s.matches('*').count() == 1)
                {
                    let (prefix, suffix) = pattern.split_once('*').unwrap();
                    p.configs
                        .iter()
                        .filter(|i| {
                            i.path.parent() == path.parent()
                                && i.path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .is_some_and(|s| s.starts_with(prefix) && s.ends_with(suffix))
                        })
                        .collect()
                } else {
                    p.configs.iter().filter(|i| i.path == path).collect()
                };
                matches.sort_by(|a, b| a.path.cmp(&b.path));
                if matches.is_empty() {
                    state.unknown = true;
                }
                for file in matches {
                    config_file(p, file, environment, state, seen, depth + 1);
                }
            }
        } else {
            state.unknown = true;
        }
    }
    if let Some(twig) = field(doc, section, "twig") {
        twig_config(p, doc, twig, state)
    }
    if let Some(environment) = environment {
        if let Some(branch) = field(doc, section, &format!("when@{environment}")) {
            if depth >= 16 {
                state.unknown = true
            } else {
                config_section(
                    p,
                    input,
                    ConfigSection { doc, node: branch },
                    Some(environment),
                    state,
                    seen,
                    depth + 1,
                )
            }
        }
    }
}
fn environment(p: &LoaderProject<'_>) -> Option<String> {
    if let Some(env) = p.environment {
        return namespace(env).map(str::to_string);
    }
    let mut result = None;
    for name in [".env", ".env.local"] {
        if name == ".env.local" && result.as_deref() == Some("test") {
            continue;
        }
        if let Some(input) = p.configs.iter().find(|i| i.path == p.root.join(name)) {
            for line in input.text.lines() {
                let line = line.trim().strip_prefix("export ").unwrap_or(line.trim());
                if let Some(value) = line.strip_prefix("APP_ENV=") {
                    let value = value.trim().trim_matches(['\'', '"']);
                    result = namespace(value)
                        .filter(|v| !v.contains('#'))
                        .map(str::to_string);
                }
            }
        }
    }
    result
}
fn symfony_for(p: &LoaderProject<'_>, env: Option<&str>) -> TwigLoader {
    let mut state = Symfony::default();
    let packages = p.root.join("config/packages");
    let mut files: Vec<_> = p
        .configs
        .iter()
        .filter(|i| {
            i.path.parent() == Some(packages.as_path())
                && matches!(
                    i.path.extension().and_then(|s| s.to_str()),
                    Some("yaml" | "yml")
                )
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(env) = env {
        let envdir = packages.join(env);
        let mut extra: Vec<_> = p
            .configs
            .iter()
            .filter(|i| {
                i.path.parent() == Some(envdir.as_path())
                    && matches!(
                        i.path.extension().and_then(|s| s.to_str()),
                        Some("yaml" | "yml")
                    )
            })
            .collect();
        extra.sort_by(|a, b| a.path.cmp(&b.path));
        files.extend(extra);
    }
    for input in files {
        config_file(p, input, env, &mut state, &mut BTreeSet::new(), 0)
    }
    let mut result = TwigLoader {
        configured: state.configured || state.unknown,
        unknown: state.unknown,
        ..TwigLoader::default()
    };
    for (ns, path) in state.paths {
        result.add(&ns, path, false)
    }
    if state.configured {
        if let Some(path) = state
            .default
            .unwrap_or_else(|| parameter_path(p.root, "templates"))
        {
            result.add("__main__", Some(path), false)
        }
    }
    if state.default_unknown {
        result
            .namespaces
            .entry("__main__".into())
            .or_default()
            .unknown = true;
    }
    result
}
pub fn discover(p: &LoaderProject<'_>) -> TwigLoader {
    if p.cancelled()
        || p.configs.len() >= 256
        || p.configs.iter().map(|i| i.text.len()).sum::<usize>() > 4 * 1024 * 1024
    {
        return TwigLoader {
            configured: true,
            unknown: true,
            ..TwigLoader::default()
        };
    }
    let env = environment(p);
    let mut result = symfony_for(p, env.as_deref());
    if env.is_none() {
        let mut envs = BTreeSet::new();
        for input in p.configs.iter().take(256) {
            if let Ok(relative) = input.path.strip_prefix(p.root.join("config/packages")) {
                let parts: Vec<_> = relative.components().collect();
                if parts.len() == 2 {
                    if let Some(env) = parts[0].as_os_str().to_str() {
                        envs.insert(env.to_string());
                    }
                }
            }
            if let Ok(docs) = yaml::parse(&input.text) {
                for doc in docs {
                    if let Some(pairs) = mapping(&doc, doc.root) {
                        for (k, _) in pairs {
                            if let Some(env) =
                                scalar(&doc, *k).and_then(|v| v.strip_prefix("when@"))
                            {
                                envs.insert(env.into());
                            }
                        }
                    }
                }
            }
        }
        for env in envs {
            let other = symfony_for(p, Some(&env));
            let absent: Vec<_> = result
                .namespaces
                .keys()
                .filter(|n| !other.namespaces.contains_key(*n))
                .cloned()
                .chain(
                    other
                        .namespaces
                        .keys()
                        .filter(|n| !result.namespaces.contains_key(*n))
                        .cloned(),
                )
                .collect();
            result.merge_possible(other);
            for namespace in absent {
                result.namespaces.entry(namespace).or_default().unknown = true;
            }
        }
    }
    for loader in php_loaders(p) {
        result.merge_possible(loader)
    }
    if p.cancelled() {
        result.unknown = true;
        result.configured = true;
    }
    result
}

#[path = "twig_loader_php.rs"]
mod php_paths;
use php_paths::php_loaders;
#[cfg(test)]
#[path = "twig_loader_tests.rs"]
mod tests;
