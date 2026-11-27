//! Bounded source-only Symfony routing loaders. Never includes PHP or executes a loader.
//! Contracts: symfony/routing 5.4 AnnotationClassLoader and 7.4
//! XmlFileLoader, PhpFileLoader, Loader/Configurator/{Routing,Collection,Import}Configurator.
//! https://github.com/symfony/routing/tree/7.4/Loader
//! Legacy builders: https://github.com/symfony/symfony/blob/3.4/src/Symfony/Component/Routing/RouteCollectionBuilder.php
pub(super) mod php;
#[cfg(test)]
mod tests;
pub(super) mod xml;
use super::{Location, Route, SymfonySettings};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};
const MAX_FILE: usize = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 32 * 1024 * 1024;
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub routes: Vec<Route>,
    pub errors: Vec<String>,
    pub incomplete: bool,
}
#[derive(Clone, Debug)]
struct Modifier {
    prefixes: Vec<(Option<String>, String)>,
    name: String,
    methods: Option<String>,
    controller: Option<String>,
    trailing_slash: bool,
}
impl Default for Modifier {
    fn default() -> Self {
        Self {
            prefixes: Vec::new(),
            name: String::new(),
            methods: None,
            controller: None,
            trailing_slash: true,
        }
    }
}
impl Modifier {
    fn apply(
        &self,
        routes: Vec<Route>,
        override_defaults: bool,
        inventory: &mut Inventory,
    ) -> Vec<Route> {
        if self.name.len() > 512
            || self.prefixes.len() > 32
            || self.prefixes.iter().any(|(_, prefix)| prefix.len() > 4096)
        {
            inventory.incomplete = true;
            return Vec::new();
        }
        let mut out = Vec::new();
        for route in routes {
            let prefixes = if self.prefixes.is_empty() {
                vec![(None, String::new())]
            } else {
                self.prefixes.clone()
            };
            for (locale, prefix) in prefixes {
                if let Some(locale) = &locale {
                    // A localized child can only be used under the corresponding prefix.
                    if let Some(other) =
                        route
                            .name
                            .rsplit_once('.')
                            .map(|(_, s)| s)
                            .filter(|suffix| {
                                self.prefixes
                                    .iter()
                                    .any(|(known, _)| known.as_deref() == Some(*suffix))
                            })
                    {
                        if other != locale {
                            continue;
                        }
                    }
                }
                let mut route = route.clone();
                if let Some(locale) = locale {
                    if !route.name.ends_with(&format!(".{locale}")) {
                        route.name.push('.');
                        route.name.push_str(&locale);
                    }
                }

                if !prefix.is_empty() {
                    let suffix = if route.path == "/" && !self.trailing_slash {
                        ""
                    } else {
                        &route.path
                    };
                    let empty_suffix = suffix.is_empty();
                    route.path = format!(
                        "{}/{}",
                        prefix.trim_end_matches('/'),
                        suffix.trim_start_matches('/')
                    );
                    if empty_suffix {
                        route.path = prefix.trim_end_matches('/').to_string();
                    }
                }
                if let Some(methods) = &self.methods {
                    if override_defaults || route.methods == "ANY" {
                        route.methods = methods.clone();
                    }
                }
                if let Some(controller) = &self.controller {
                    if override_defaults || route.controller.is_empty() {
                        route.controller = controller.clone();
                    }
                }
                if route.name.starts_with("_rustphp_unnamed_") {
                    let raw = format!(
                        "{}_{}",
                        if route.methods == "ANY" {
                            String::new()
                        } else {
                            route.methods.replace('|', "_")
                        },
                        route.path
                    );
                    let mut name = String::new();
                    for c in raw.chars() {
                        let c = if matches!(c, '/' | ':' | '|' | '-') {
                            '_'
                        } else {
                            c
                        };
                        if (c.is_ascii_alphanumeric() || matches!(c, '_' | '.'))
                            && (c != '_' || !name.ends_with('_'))
                        {
                            name.push(c);
                        }
                    }
                    route.name = name;
                }
                route.name = format!("{}{}", self.name, route.name);
                if route.name.len() > 512
                    || route.path.len() > 4096
                    || route.controller.len() > 4096
                {
                    inventory.incomplete = true;
                    continue;
                }
                out.push(route);
                if out.len() >= 10000 {
                    inventory.incomplete = true;
                    return out;
                }
            }
        }
        out
    }
}
#[derive(Clone, Debug)]
struct Import {
    resource: String,
    ty: String,
    modifier: Modifier,
    exclude: Vec<String>,
    optional: bool,
}
#[derive(Clone, Debug)]
enum Entry {
    Route(Route),
    Import(Import),
    Group(Vec<Entry>, Modifier, bool),
}
fn line(text: &str, at: usize) -> usize {
    text[..at.min(text.len())]
        .bytes()
        .filter(|b| *b == b'\n')
        .count()
        + 1
}
fn methods(values: Vec<String>) -> String {
    let values: Vec<_> = values
        .into_iter()
        .flat_map(|s| {
            s.split(['|', ',', ' '])
                .filter(|s| !s.is_empty())
                .map(str::to_uppercase)
                .collect::<Vec<_>>()
        })
        .collect();
    if values.is_empty() {
        "ANY".into()
    } else {
        values.join("|")
    }
}
fn dedup(routes: Vec<Route>) -> Vec<Route> {
    let mut out: Vec<Route> = Vec::new();
    for route in routes {
        if let Some(at) = out.iter().position(|old| old.name == route.name) {
            out.remove(at);
        }
        out.push(route);
    }
    out
}
/// Static loader metadata: environment and additional explicit routing entrypoints.
/// Additional paths may be relative or absolute. Bundle aliases map `@Alias/...`
/// to a configured import root; arbitrary service/expression resources stay unknown.
fn capture_graph(root: &Path, settings: &SymfonySettings, overlays: &[(PathBuf, String)]) -> Graph {
    let root = canonical(root).unwrap_or_else(|_| root.to_path_buf());
    let mut graph = Graph {
        root: root.clone(),
        env: settings.effective_route_environment().into(),
        files: BTreeMap::new(),
        overlays: BTreeMap::new(),
        blocked: BTreeSet::new(),
        active: BTreeSet::new(),
        covered: BTreeSet::new(),
        budget: MAX_TOTAL,
        loads: 0,
        attribute_imports: false,
        inventory: Inventory::default(),
        aliases: BTreeMap::new(),
    };
    for (alias, path) in settings.route_import_roots.iter().take(32) {
        let path = root.join(path);
        if let Ok(path) = canonical(&path) {
            graph
                .aliases
                .insert(alias.trim_start_matches('@').to_string(), path);
        }
    }
    // Registered bundles (`config/bundles.php`) located through the Composer
    // PSR-4 map, as `Kernel::locateResource` does; explicit roots win.
    for (alias, path) in super::scan::bundle_roots(&root) {
        if let Ok(path) = canonical(&path) {
            graph.aliases.entry(alias).or_insert(path);
        }
    }
    let mut captured = BTreeMap::new();
    let mut overlay_budget = MAX_TOTAL;
    for (path, text) in overlays {
        let path = normalize(&root, path);
        if text.len() > MAX_FILE || text.len() > overlay_budget {
            graph.blocked.insert(path);
            graph.problem("Routing overlay exceeds capture limits".into());
        } else {
            overlay_budget -= text.len();
            captured.insert(path, text.clone());
        }
    }
    let overlays = captured;
    graph.overlays = overlays.clone();
    let mut roots = vec![root.join("config"), root.join("src")];
    roots.extend(graph.aliases.values().cloned());
    for dir in roots {
        for entry in ignore::WalkBuilder::new(&dir)
            .hidden(true)
            .follow_links(false)
            .max_depth(Some(32))
            .build()
            .flatten()
            .take(5001)
            .enumerate()
        {
            let (index, entry) = entry;
            if index == 5000 {
                graph.problem("Routing traversal exceeds 5000 entries".into());
                break;
            }
            if entry.file_type().is_some_and(|kind| kind.is_symlink()) {
                graph.problem(format!(
                    "Routing directory traversal skips symbolic link {}",
                    entry.path().display()
                ));
                continue;
            }
            if graph.files.len() >= 5000 {
                graph.problem("Routing capture exceeds 5000 files".into());
                break;
            }
            let path = entry.path();
            if !entry.file_type().is_some_and(|t| t.is_file()) || !supported(path) {
                continue;
            }
            let path = normalize(&root, path);
            if graph.files.contains_key(&path) || graph.blocked.contains(&path) {
                continue;
            }
            if let Some(text) = overlays.get(&path) {
                if text.len() <= graph.budget {
                    graph.budget -= text.len();
                    graph.files.insert(path, text.clone());
                } else {
                    graph.problem("Routing overlays exceed capture limit".into());
                }
                continue;
            }
            if let Ok(file) = std::fs::File::open(&path) {
                let mut bytes = Vec::new();
                let limit = MAX_FILE.min(graph.budget);
                if file.take(limit as u64 + 1).read_to_end(&mut bytes).is_ok()
                    && bytes.len() <= limit
                {
                    graph.budget -= bytes.len();
                    if let Ok(text) = String::from_utf8(bytes) {
                        graph.files.insert(path, text);
                    }
                } else {
                    graph.problem(format!(
                        "Routing source {} exceeds capture limit",
                        path.display()
                    ));
                }
            }
        }
    }
    for (path, text) in overlays {
        if path.starts_with(&root) || graph.aliases.values().any(|p| path.starts_with(p)) {
            if graph.files.contains_key(&path) {
                graph.files.insert(path, text);
            } else if text.len() <= graph.budget {
                graph.budget -= text.len();
                graph.files.insert(path, text);
            } else {
                graph.problem("Routing overlays exceed capture limit".into());
            }
        }
    }
    graph
}
pub fn load(root: &Path, settings: &SymfonySettings, overlays: &[(PathBuf, String)]) -> Inventory {
    let mut graph = capture_graph(root, settings, overlays);
    let root = graph.root.clone();
    let config = root.join("config");
    let mut entries: Vec<_> = graph
        .files
        .keys()
        .filter(|p| p.parent() == Some(config.join("routes").join(&graph.env).as_path()))
        .cloned()
        .collect();
    entries.extend(
        graph
            .files
            .keys()
            .filter(|p| p.parent() == Some(config.join("routes").as_path()))
            .cloned(),
    );
    for ext in ["yaml", "yml", "php", "xml"] {
        let path = config.join(format!("routes.{ext}"));
        if graph.files.contains_key(&path) {
            entries.push(path);
            break;
        }
    }
    for configured in settings.route_entrypoints.iter().take(128) {
        let path = normalize(&root, &root.join(configured));
        entries.push(graph.capture_target(&path, false));
    }
    let mut routes = Vec::new();
    for path in entries {
        if path.is_dir() || path.to_string_lossy().contains(['*', '?', '{']) {
            routes.extend(graph.entries(
                &path,
                vec![Entry::Import(Import {
                    resource: path.to_string_lossy().into(),
                    ty: String::new(),
                    modifier: Modifier::default(),
                    exclude: Vec::new(),
                    optional: false,
                })],
                0,
            ));
        } else {
            routes.extend(graph.file(&path, "", 0));
        }
    }
    // Preserve existing attribute source evidence when no explicit loader covers it.
    let controllers: Vec<_> = graph
        .files
        .keys()
        .filter(|p| {
            !graph.attribute_imports
                && p.starts_with(root.join("src"))
                && p.extension().is_some_and(|e| e == "php")
                && !graph.covered.contains(*p)
        })
        .cloned()
        .collect();
    for path in controllers {
        let text = graph.files[&path].clone();
        let mut sources = super::scan::Sources::default();
        super::scan::scan_php(&path, &text, &mut sources);
        graph.inventory.incomplete |= sources.route_incomplete;
        routes.extend(sources.routes);
        routes.extend(php::annotations(
            &path,
            &text,
            &graph.env,
            &mut graph.inventory,
        ));
        if routes.len() > 10000 {
            graph.problem("Routing inventory exceeds 10000 routes".into());
            break;
        }
    }
    if routes.len() > 10000 {
        routes.truncate(10000);
        graph.problem("Routing inventory exceeds 10000 routes".into());
    }
    graph.inventory.routes = dedup(routes);
    graph.inventory
}
fn supported(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| matches!(e.to_str(), Some("php" | "yaml" | "yml" | "xml")))
}
fn normalize(root: &Path, path: &Path) -> PathBuf {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    // Existing ancestors are canonicalized (so overlays of unsaved files and glob
    // patterns compare with captured files), in the ordinary spelling on Windows:
    // the verbatim `\\?\C:\` prefix contains a `?` that would read as a wildcard.
    rustphp_core::vfs::normalize_path(&path)
}
fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(rustphp_core::vfs::without_verbatim_prefix)
}
struct Graph {
    root: PathBuf,
    env: String,
    files: BTreeMap<PathBuf, String>,
    overlays: BTreeMap<PathBuf, String>,
    blocked: BTreeSet<PathBuf>,
    active: BTreeSet<PathBuf>,
    covered: BTreeSet<PathBuf>,
    aliases: BTreeMap<String, PathBuf>,
    budget: usize,
    loads: usize,
    attribute_imports: bool,
    inventory: Inventory,
}
impl Graph {
    /// Each statically named target declares its own bounded read root. A file
    /// reads only that file; glob/directory walks never follow links outside the
    /// canonical declared root. Nested static imports declare their own targets.
    fn capture_target(&mut self, target: &Path, optional: bool) -> PathBuf {
        let text = target.to_string_lossy();
        let wildcard = text.find(['*', '?', '{']);
        let (scan, boundary, target) = if let Some(at) = wildcard {
            let prefix = &text[..at];
            let lexical = if prefix.ends_with(std::path::is_separator) {
                PathBuf::from(prefix)
            } else {
                Path::new(prefix)
                    .parent()
                    .unwrap_or(Path::new("/"))
                    .to_path_buf()
            };
            let boundary = normalize(&self.root, &lexical);
            let suffix = target.strip_prefix(&lexical).unwrap_or(target);
            let target = boundary.join(suffix);
            (boundary.clone(), boundary, target)
        } else if target.is_dir() {
            let canonical = normalize(&self.root, target);
            (canonical.clone(), canonical.clone(), canonical)
        } else {
            let target = normalize(&self.root, target);
            let boundary = target.parent().unwrap_or(&target).to_path_buf();
            (target.clone(), boundary, target)
        };
        let pattern = target.to_string_lossy().to_string();
        let directory = wildcard.is_none() && scan.is_dir();
        let matches = |path: &Path| {
            path.starts_with(&boundary)
                && (if wildcard.is_some() {
                    glob(&pattern, &path.to_string_lossy())
                } else if directory {
                    path.starts_with(&target)
                } else {
                    path == target.as_path()
                })
        };
        let scan_exists = scan.exists();
        let overlay_target = self.overlays.keys().any(|path| matches(path));
        if !scan_exists && !overlay_target && optional {
            return target;
        }
        let mut candidates = Vec::new();
        let mut incomplete = false;
        for (index, entry) in ignore::WalkBuilder::new(&scan)
            .hidden(true)
            .follow_links(false)
            .max_depth(Some(32))
            .build()
            .enumerate()
            .take(5001)
        {
            if !scan_exists && overlay_target {
                break;
            }
            if index == 5000 {
                incomplete = true;
                break;
            }
            let Ok(entry) = entry else {
                incomplete = true;
                continue;
            };
            if entry.file_type().is_some_and(|kind| kind.is_symlink()) {
                incomplete = true;
                continue;
            }
            if entry.depth() >= 32 && entry.file_type().is_some_and(|kind| kind.is_dir()) {
                incomplete = true;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let path = normalize(&self.root, entry.path());
            if supported(&path) && matches(&path) {
                candidates.push(path);
            }
        }
        if incomplete {
            self.problem(format!(
                "Routing traversal incomplete at {}",
                scan.display()
            ));
        }
        for path in candidates {
            if self.files.contains_key(&path) || self.blocked.contains(&path) {
                continue;
            }
            if self.files.len() >= 5000 {
                self.problem("Routing capture exceeds 5000 files".into());
                break;
            }
            let text = if let Some(text) = self.overlays.get(&path) {
                Some(text.clone())
            } else if let Ok(file) = std::fs::File::open(&path) {
                let mut bytes = Vec::new();
                let limit = MAX_FILE.min(self.budget);
                if file.take(limit as u64 + 1).read_to_end(&mut bytes).is_ok()
                    && bytes.len() <= limit
                {
                    String::from_utf8(bytes).ok()
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(text) = text.filter(|text| text.len() <= self.budget) {
                self.budget -= text.len();
                self.files.insert(path, text);
            } else {
                self.problem(format!(
                    "Cannot capture routing source {} within limits",
                    path.display()
                ));
            }
        }
        let overlays: Vec<_> = self
            .overlays
            .iter()
            .filter(|(path, _)| matches(path))
            .map(|(path, text)| (path.clone(), text.clone()))
            .collect();
        for (path, text) in overlays {
            if self.files.contains_key(&path) {
                self.files.insert(path, text);
            } else if self.files.len() < 5000 && text.len() <= self.budget {
                self.budget -= text.len();
                self.files.insert(path, text);
            } else {
                self.problem("Routing overlay capture exceeds limit".into());
            }
        }
        target
    }
    fn problem(&mut self, message: String) {
        self.inventory.incomplete = true;
        if self.inventory.errors.len() < 64 {
            self.inventory.errors.push(message);
        }
    }
    fn file(&mut self, path: &Path, ty: &str, depth: usize) -> Vec<Route> {
        self.loads += 1;
        if self.loads > 1024 {
            self.problem("Routing import expansion exceeds 1024 files".into());
            return Vec::new();
        }
        if depth > 32 || self.active.contains(path) {
            self.problem(format!("Routing import cycle/depth at {}", path.display()));
            return Vec::new();
        }
        if !ty.is_empty()
            && !matches!(
                ty,
                "attribute" | "annotation" | "php" | "xml" | "yaml" | "yml" | "glob" | "directory"
            )
        {
            self.problem(format!("Unresolved custom routing loader {ty}"));
            return Vec::new();
        }
        let Some(text) = self.files.get(path).cloned() else {
            self.problem(format!("Routing import is unavailable: {}", path.display()));
            return Vec::new();
        };
        self.active.insert(path.into());
        let entries = if matches!(ty, "attribute" | "annotation") {
            self.covered.insert(path.into());
            let mut sources = super::scan::Sources::default();
            super::scan::scan_php(path, &text, &mut sources);
            self.inventory.incomplete |= sources.route_incomplete;
            sources.routes.extend(php::annotations(
                path,
                &text,
                &self.env,
                &mut self.inventory,
            ));
            sources.routes.into_iter().map(Entry::Route).collect()
        } else {
            match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
                "php" => php::parse(path, &text, &self.env, &mut self.inventory),
                "xml" => xml::parse(path, &text, &self.env, &mut self.inventory),
                "yaml" | "yml" => yaml(path, &text, &self.env, &mut self.inventory),
                _ => {
                    self.problem(format!("Unknown routing loader {ty}"));
                    Vec::new()
                }
            }
        };
        let routes = self.entries(path, entries, depth);
        self.active.remove(path);
        routes
    }
    fn entries(&mut self, path: &Path, entries: Vec<Entry>, depth: usize) -> Vec<Route> {
        let mut routes = Vec::new();
        for entry in entries {
            match entry {
                Entry::Route(route) => routes.push(route),
                Entry::Group(entries, modifier, overrides) => {
                    let nested = self.entries(path, entries, depth);
                    routes.extend(modifier.apply(nested, overrides, &mut self.inventory));
                }
                Entry::Import(import) => {
                    let mut import = import;
                    if import.resource.len() > 4096
                        || import.exclude.len() > 32
                        || import.exclude.iter().any(|p| p.len() > 4096)
                    {
                        self.problem("Routing import pattern exceeds limit".into());
                        continue;
                    }
                    if import.resource == "routing.controllers" {
                        import.resource = self.root.join("src").to_string_lossy().into();
                        import.ty = "attribute".into();
                    }
                    if import.ty == "service" {
                        // A route loader service (e.g. `security.route_loader.logout`)
                        // runs project code: its routes stay unknown, nothing on disk
                        // is scanned for it.
                        self.problem(format!(
                            "Routes of the loader service {} are unknown",
                            import.resource
                        ));
                        continue;
                    }
                    if matches!(import.ty.as_str(), "attribute" | "annotation") {
                        self.attribute_imports = true;
                    }
                    let resource = import
                        .resource
                        .replace("%kernel.project_dir%", &self.root.to_string_lossy());
                    let target = if let Some(alias) = resource.strip_prefix('@') {
                        let (alias, rest) = alias.split_once('/').unwrap_or((alias, ""));
                        self.aliases.get(alias).map(|root| root.join(rest))
                    } else if resource.contains('%') || resource.contains("://") {
                        None
                    } else {
                        Some(path.parent().unwrap_or(&self.root).join(resource))
                    };
                    let Some(target) = target.map(|p| normalize(&self.root, &p)) else {
                        self.problem(format!("Unresolved routing resource {}", import.resource));
                        continue;
                    };
                    let target = self.capture_target(&target, import.optional);
                    let pattern = target.to_string_lossy();
                    let targets: Vec<_> = self
                        .files
                        .keys()
                        .filter(|p| {
                            let candidate = p.to_string_lossy();
                            (if pattern.contains(['*', '?', '{']) {
                                glob(&pattern, &candidate)
                            } else {
                                *p == &target || p.starts_with(&target)
                            }) && !import.exclude.iter().any(|excluded| {
                                let exclusion = normalize(
                                    &self.root,
                                    &path.parent().unwrap_or(&self.root).join(excluded),
                                );
                                let exclusion = exclusion.to_string_lossy();
                                glob(&exclusion, &candidate) || p.starts_with(exclusion.as_ref())
                            })
                        })
                        .cloned()
                        .collect();
                    if targets.is_empty() && !import.optional {
                        self.problem(format!("No routing import matches {}", import.resource));
                    }
                    let mut imported = Vec::new();
                    for target in targets {
                        imported.extend(self.file(&target, &import.ty, depth + 1));
                    }
                    routes.extend(import.modifier.apply(imported, true, &mut self.inventory));
                }
            }
            if routes.len() > 10000 {
                routes.truncate(10000);
                self.problem("Routing import expansion exceeds 10000 routes".into());
                break;
            }
        }
        dedup(routes)
    }
}
/// Matches a path against a glob pattern. Windows paths are compared in their
/// `/`-separated form, so `*` stays within one path segment and `**/` spans segments
/// there as well.
fn glob(pattern: &str, text: &str) -> bool {
    if cfg!(windows) {
        glob_slashed(&pattern.replace('\\', "/"), &text.replace('\\', "/"))
    } else {
        glob_slashed(pattern, text)
    }
}
fn glob_slashed(pattern: &str, text: &str) -> bool {
    if pattern.len() > 4096 || text.len() > 4096 || pattern.matches("**/").count() > 16 {
        return false;
    }
    if let Some(at) = pattern.find("**/") {
        if glob_slashed(&format!("{}{}", &pattern[..at], &pattern[at + 3..]), text) {
            return true;
        }
    }
    // Finite glob expansion; no filesystem traversal and no regex injection.
    if let Some(open) = pattern.find('{') {
        if let Some(close) = pattern[open..].find('}').map(|i| open + i) {
            return pattern[open + 1..close].split(',').take(32).any(|part| {
                glob_slashed(
                    &format!("{}{}{}", &pattern[..open], part, &pattern[close + 1..]),
                    text,
                )
            });
        }
    }
    let (mut p, mut t, mut star, mut retry) = (0, 0, None, 0);
    let pbytes = pattern.as_bytes();
    let tbytes = text.as_bytes();
    while t < tbytes.len() {
        if p < pbytes.len() && (pbytes[p] == tbytes[t] || pbytes[p] == b'?' && tbytes[t] != b'/') {
            p += 1;
            t += 1;
        } else if p < pbytes.len() && pbytes[p] == b'*' {
            star = Some((p, pbytes.get(p + 1) == Some(&b'*')));
            retry = t;
            p += if pbytes.get(p + 1) == Some(&b'*') {
                2
            } else {
                1
            };
        } else if let Some((at, recursive)) = star {
            if !recursive && tbytes.get(retry) == Some(&b'/') {
                return false;
            }
            retry += 1;
            t = retry;
            p = at + if recursive { 2 } else { 1 };
        } else {
            return false;
        }
    }
    while p < pbytes.len() && pbytes[p] == b'*' {
        p += 1;
    }
    p == pbytes.len()
}
#[derive(Clone, Debug)]
pub(super) enum Value {
    String(String),
    Array(Vec<(Option<String>, Value)>),
    Bool(bool),
    Unknown,
    Located(Box<Value>, usize),
}
impl Value {
    fn unwrapped(&self) -> &Self {
        if let Self::Located(value, _) = self {
            value.unwrapped()
        } else {
            self
        }
    }
    fn source_line(&self) -> Option<usize> {
        if let Self::Located(_, line) = self {
            Some(*line)
        } else {
            None
        }
    }
    fn controller(&self) -> Option<String> {
        match self.unwrapped() {
            Self::Array(values) if values.len() == 2 => Some(format!(
                "{}::{}",
                values[0].1.string()?,
                values[1].1.string()?
            )),
            _ => self.string(),
        }
    }
    fn string(&self) -> Option<String> {
        if let Self::String(s) = self.unwrapped() {
            Some(s.clone())
        } else {
            None
        }
    }
    fn get(&self, key: &str) -> Option<&Self> {
        if let Self::Array(pairs) = self.unwrapped() {
            pairs
                .iter()
                .rev()
                .find(|(k, _)| k.as_deref() == Some(key))
                .map(|(_, v)| v.unwrapped())
        } else {
            None
        }
    }
    fn strings(&self) -> Vec<String> {
        match self.unwrapped() {
            Self::String(s) => vec![s.clone()],
            Self::Array(a) => a.iter().filter_map(|(_, v)| v.string()).collect(),
            _ => Vec::new(),
        }
    }
    fn paths(&self) -> Vec<(Option<String>, String)> {
        match self.unwrapped() {
            Self::String(s) => vec![(None, s.clone())],
            Self::Array(a) => a
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.string()?)))
                .collect(),
            _ => Vec::new(),
        }
    }
}
fn definitions(
    path: &Path,
    value: &Value,
    line: usize,
    env: &str,
    inventory: &mut Inventory,
) -> Vec<Entry> {
    let Value::Array(pairs) = value.unwrapped() else {
        inventory.incomplete = true;
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, config) in pairs {
        let line = config.source_line().unwrap_or(line);
        let config = config.unwrapped();
        let Some(name) = name else {
            inventory.incomplete = true;
            continue;
        };
        if let Some(environment) = name.strip_prefix("when@") {
            if environment == env {
                out.extend(definitions(path, config, line, env, inventory));
            }
            continue;
        }
        if let Some(resource) = config.get("resource").and_then(|value| {
            value
                .string()
                .or_else(|| value.get("path").and_then(Value::string))
        }) {
            out.push(Entry::Import(Import {
                resource,
                ty: config
                    .get("type")
                    .and_then(Value::string)
                    .unwrap_or_default(),
                modifier: Modifier {
                    prefixes: config.get("prefix").map(Value::paths).unwrap_or_default(),
                    name: config
                        .get("name_prefix")
                        .and_then(Value::string)
                        .unwrap_or_default(),
                    methods: config.get("methods").map(|v| methods(v.strings())),
                    controller: config
                        .get("controller")
                        .or_else(|| config.get("defaults").and_then(|v| v.get("_controller")))
                        .and_then(Value::controller),
                    trailing_slash: !matches!(
                        config.get("trailing_slash_on_root"),
                        Some(Value::Bool(false))
                    ),
                },
                exclude: config
                    .get("exclude")
                    .map(Value::strings)
                    .unwrap_or_default(),
                optional: matches!(config.get("ignore_errors"), Some(Value::Bool(true))),
            }));
            continue;
        }
        if let Some(paths) = config.get("path") {
            let paths = paths.paths();
            if paths.is_empty() {
                inventory.incomplete = true;
            }
            for (locale, route_path) in paths {
                out.push(Entry::Route(Route {
                    name: if let Some(locale) = locale {
                        format!("{name}.{locale}")
                    } else {
                        name.clone()
                    },
                    path: route_path,
                    methods: config
                        .get("methods")
                        .map(|v| methods(v.strings()))
                        .unwrap_or_else(|| "ANY".into()),
                    controller: config
                        .get("controller")
                        .or_else(|| config.get("defaults").and_then(|v| v.get("_controller")))
                        .and_then(Value::controller)
                        .unwrap_or_default(),
                    location: Some(Location {
                        path: path.into(),
                        line,
                    }),
                }));
            }
        } else {
            inventory.incomplete = true;
        }
    }
    out
}
fn yaml(path: &Path, text: &str, env: &str, inventory: &mut Inventory) -> Vec<Entry> {
    use rustphp_syntax::yaml::{self, Document, Kind};
    fn value(doc: &Document, id: usize, depth: usize) -> Value {
        if depth > 64 {
            return Value::Unknown;
        }
        match &doc.nodes[id].kind {
            Kind::Scalar { value, .. } => match value.as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => Value::String(value.clone()),
            },
            Kind::Sequence(items) => Value::Array(
                items
                    .iter()
                    .map(|i| (None, value(doc, *i, depth + 1)))
                    .collect(),
            ),
            Kind::Mapping(items) => Value::Array(
                items
                    .iter()
                    .map(|(k, v)| {
                        (
                            value(doc, *k, depth + 1).string(),
                            Value::Located(Box::new(value(doc, *v, depth + 1)), doc.nodes[*k].line),
                        )
                    })
                    .collect(),
            ),
            Kind::Alias(_) => Value::Unknown,
        }
    }
    match yaml::parse(text) {
        Ok(docs) => {
            let mut out = Vec::new();
            for doc in docs {
                if let Kind::Mapping(pairs) = &doc.nodes[doc.root].kind {
                    for (key, item) in pairs {
                        let line = doc.nodes[*key].line;
                        out.extend(definitions(
                            path,
                            &Value::Array(vec![(
                                value(&doc, *key, 0).string(),
                                value(&doc, *item, 0),
                            )]),
                            line,
                            env,
                            inventory,
                        ));
                    }
                }
            }
            out
        }
        Err(error) => {
            inventory.incomplete = true;
            inventory.errors.push(format!(
                "{}:{}: {}",
                path.display(),
                error.line,
                error.message
            ));
            Vec::new()
        }
    }
}

/// Shared bounded source-capture seam for Symfony's static DI loader.
pub(super) struct StaticSources {
    graph: Graph,
}
impl StaticSources {
    pub(super) fn new(
        root: &Path,
        settings: &SymfonySettings,
        overlays: &[(PathBuf, String)],
        aliases: &BTreeMap<String, String>,
    ) -> Self {
        let mut settings = settings.clone();
        settings.route_import_roots = aliases.clone();
        Self {
            graph: capture_graph(root, &settings, overlays),
        }
    }
    pub(super) fn root(&self) -> &Path {
        &self.graph.root
    }
    pub(super) fn environment(&self) -> &str {
        &self.graph.env
    }
    pub(super) fn files(&self) -> &BTreeMap<PathBuf, String> {
        &self.graph.files
    }
    pub(super) fn text(&self, path: &Path) -> Option<String> {
        self.graph.files.get(path).cloned()
    }
    pub(super) fn expand(
        &mut self,
        from: &Path,
        resource: &str,
        exclude: &[String],
        optional: bool,
    ) -> Vec<PathBuf> {
        if resource.len() > 4096 || exclude.len() > 32 || exclude.iter().any(|s| s.len() > 4096) {
            self.graph
                .problem("Service import exceeds static capture limits".into());
            return Vec::new();
        }
        let resource = resource.replace("%kernel.project_dir%", &self.graph.root.to_string_lossy());
        let path = if let Some(alias) = resource.strip_prefix('@') {
            let (alias, rest) = alias.split_once('/').unwrap_or((alias, ""));
            self.graph.aliases.get(alias).map(|root| root.join(rest))
        } else if resource.contains('%') || resource.contains("://") {
            None
        } else {
            Some(from.parent().unwrap_or(&self.graph.root).join(&resource))
        };
        let Some(path) = path else {
            self.graph
                .problem(format!("Unresolved service resource {resource}"));
            return Vec::new();
        };
        let path = normalize(&self.graph.root, &path);
        let path = self.graph.capture_target(&path, optional);
        let pattern = path.to_string_lossy();
        let targets: Vec<_> = self
            .graph
            .files
            .keys()
            .filter(|candidate| {
                (if pattern.contains(['*', '?', '{']) {
                    glob(&pattern, &candidate.to_string_lossy())
                } else {
                    *candidate == &path || candidate.starts_with(&path)
                }) && !exclude.iter().any(|excluded| {
                    let excluded = normalize(
                        &self.graph.root,
                        &from.parent().unwrap_or(&self.graph.root).join(excluded),
                    );
                    glob(&excluded.to_string_lossy(), &candidate.to_string_lossy())
                        || candidate.starts_with(&excluded)
                })
            })
            .cloned()
            .collect();
        if targets.is_empty() && !optional {
            self.graph
                .problem(format!("No service resource matches {resource}"));
        }
        targets
    }
    pub(super) fn problems(&self) -> (bool, Vec<String>) {
        (
            self.graph.inventory.incomplete,
            self.graph.inventory.errors.clone(),
        )
    }
}
