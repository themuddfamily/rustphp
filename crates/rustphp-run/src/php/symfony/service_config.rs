//! Native source-only Symfony DI metadata. Contracts:
//! https://symfony.com/doc/7.4/service_container.html
//! https://github.com/symfony/dependency-injection/tree/7.4/Loader/Configurator
//! Sources are immutable bounded captures; no PHP, extensions or compiler passes run.
pub(super) mod classes;
mod php;
#[cfg(test)]
mod tests;
use super::{
    route_config::{self, StaticSources},
    Location, Service, SymfonySettings,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigValue {
    Literal(String),
    Reference {
        id: String,
        optional: bool,
    },
    Parameter(String),
    Env(String),
    Tagged {
        tag: String,
        locator: bool,
    },
    Array(Vec<(Option<String>, ConfigValue)>),
    Null,
    #[default]
    Unknown,
}
impl ConfigValue {
    fn string(&self) -> Option<&str> {
        if let Self::Literal(s) = self {
            Some(s)
        } else {
            None
        }
    }
    fn boolean(&self) -> Option<bool> {
        match self.string()? {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }
    }
    fn list(&self) -> Vec<String> {
        match self {
            Self::Array(a) => a
                .iter()
                .filter_map(|(_, v)| v.string().map(str::to_string))
                .collect(),
            Self::Literal(s) => vec![s.clone()],
            _ => Vec::new(),
        }
    }
    fn get(&self, key: &str) -> Option<&Self> {
        if let Self::Array(a) = self {
            a.iter()
                .rev()
                .find(|(k, _)| k.as_deref() == Some(key))
                .map(|(_, v)| v)
        } else {
            None
        }
    }
}
pub type ConfigArguments = Vec<(Option<String>, ConfigValue)>;
pub type ConfigInvocation = (String, ConfigArguments);
pub type ServiceAlias = (Option<String>, bool, Vec<String>, Option<String>);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Definition {
    pub service: Service,
    pub autowire: bool,
    pub autoconfigure: bool,
    pub abstract_: bool,
    pub synthetic: bool,
    pub lazy: bool,
    pub parent: Option<String>,
    pub decorated: Option<String>,
    pub inner: Option<String>,
    pub priority: i64,
    pub arguments: ConfigArguments,
    pub binds: BTreeMap<String, ConfigValue>,
    pub properties: BTreeMap<String, ConfigValue>,
    pub calls: Vec<ConfigInvocation>,
    pub factory: ConfigValue,
    pub discovered: bool,
    pub excluded: bool,
    pub known_class: bool,
    pub provided: BTreeSet<String>,
    pub compiled: bool,
    pub runtime: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub method: String,
    pub name: String,
    pub types: Vec<Vec<String>>,
    pub optional: bool,
    pub variadic: bool,
    pub value: Option<ConfigValue>,
    pub target: Option<String>,
    pub location: Location,
    pub range: (usize, usize),
    pub configured_only: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Class {
    pub name: String,
    pub parent: Option<String>,
    pub interfaces: Vec<String>,
    pub abstract_: bool,
    pub interface: bool,
    pub excluded: bool,
    pub points: Vec<Point>,
    pub methods: Vec<String>,
    pub decoration: Option<(String, i64)>,
    pub when: Vec<String>,
    pub when_not: Vec<String>,
    pub aliases: Vec<ServiceAlias>,
    pub tags: Vec<String>,
    pub location: Location,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wiring {
    pub service: String,
    pub method: String,
    pub argument: String,
    pub value: ConfigValue,
    pub class: Option<String>,
    pub location: Location,
    pub problem: Option<String>,
    pub range: (usize, usize),
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContainerModel {
    pub definitions: BTreeMap<String, Definition>,
    pub parameters: BTreeMap<String, ConfigValue>,
    pub parameter_locations: BTreeMap<String, Location>,
    pub classes: BTreeMap<String, Class>,
    pub wiring: Vec<Wiring>,
    pub incomplete: bool,
    pub errors: Vec<String>,
    pub stamp: u64,
    pub input_stamps: BTreeMap<PathBuf, u64>,
    pub removed: BTreeSet<String>,
}
impl ContainerModel {
    pub fn resolved_id(&self, id: &str) -> Option<&Definition> {
        let mut at = id;
        let mut seen = BTreeSet::new();
        for _ in 0..64 {
            if !seen.insert(at) {
                return None;
            }
            let definition = self.definitions.get(at)?;
            if definition.service.alias.is_empty() {
                return (!definition.abstract_ && !definition.synthetic && !definition.excluded)
                    .then_some(definition);
            }
            at = &definition.service.alias;
        }
        None
    }
    pub fn type_bindings(&self) -> Vec<(String, String)> {
        // A dynamic/unreadable import may replace any prior definition. Never
        // turn partial metadata into a definite native return type.
        if self.incomplete {
            return Vec::new();
        }
        self.definitions
            .keys()
            .filter_map(|id| {
                let definition = self.resolved_id(id)?;
                if definition.known_class && !definition.service.class.is_empty() {
                    Some((id.clone(), definition.service.class.clone()))
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn services(&self) -> Vec<Service> {
        self.definitions
            .values()
            .filter(|d| !d.abstract_ && !d.excluded)
            .map(|d| d.service.clone())
            .collect()
    }
    fn problem(&mut self, message: String) {
        self.incomplete = true;
        if self.errors.len() < 64 {
            self.errors.push(message);
        }
    }
    fn parameter(&self, name: &str) -> ConfigValue {
        let mut at = name;
        let mut seen = BTreeSet::new();
        for _ in 0..32 {
            if !seen.insert(at) {
                return ConfigValue::Unknown;
            }
            match self.parameters.get(at) {
                Some(ConfigValue::Parameter(next)) => at = next,
                Some(value) => return value.clone(),
                None => return ConfigValue::Unknown,
            }
        }
        ConfigValue::Unknown
    }
    fn class_value(&self, value: &ConfigValue) -> Option<String> {
        match value {
            ConfigValue::Literal(s) => Some(s.clone()),
            ConfigValue::Parameter(name) => self.parameter(name).string().map(str::to_string),
            _ => None,
        }
    }
    pub fn merge_compiled(&mut self, services: &[Service]) {
        for service in services {
            if self.removed.contains(&service.id) {
                continue;
            }
            self.definitions
                .entry(service.id.clone())
                .or_insert_with(|| Definition {
                    service: service.clone(),
                    compiled: true,
                    known_class: !service.class.is_empty(),
                    ..Default::default()
                });
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.stamp.hash(&mut hash);
        serde_json::to_string(&self.definitions)
            .unwrap_or_default()
            .hash(&mut hash);
        self.stamp = hash.finish();
    }
    fn finish(&mut self, environment: &str) {
        let ids: Vec<_> = self.definitions.keys().cloned().collect();
        for id in &ids {
            let class = self.definitions[id].service.class.clone();
            if class.starts_with('%') && class.ends_with('%') {
                let resolved =
                    self.class_value(&ConfigValue::Parameter(class.trim_matches('%').into()));
                if let Some(value) = resolved {
                    let d = self.definitions.get_mut(id).unwrap();
                    d.service.class = value;
                    d.known_class = true;
                } else {
                    self.problem(format!("Cannot resolve class parameter for service {id}"));
                }
            }
        }
        for id in &ids {
            let mut seen = BTreeSet::new();
            self.inherit(id, &mut seen);
        }
        for id in &ids {
            let Some(definition) = self.definitions.get(id).cloned() else {
                continue;
            };
            let Some(class) = self.classes.get(&definition.service.class).cloned() else {
                continue;
            };
            if class.excluded && definition.discovered {
                if let Some(d) = self.definitions.get_mut(id) {
                    d.excluded = true;
                }
                continue;
            }
            if definition.autoconfigure && !definition.runtime {
                if let Some((target, priority)) = &class.decoration {
                    if !definition.provided.contains("decorates") {
                        let d = self.definitions.get_mut(id).unwrap();
                        d.decorated = Some(target.clone());
                        d.priority = *priority;
                    }
                }
                let mut inherited_tags = class.tags.clone();
                for ancestor in self.all_interfaces(&class.name) {
                    if let Some(base) = self.classes.get(&ancestor) {
                        inherited_tags.extend(base.tags.clone());
                    }
                }
                if let Some(d) = self.definitions.get_mut(id) {
                    for tag in &inherited_tags {
                        if !d.service.tags.contains(tag) {
                            d.service.tags.push(tag.clone());
                        }
                    }
                }
                for (alias, public, when, target) in &class.aliases {
                    if !when.is_empty() && !when.iter().any(|e| e == environment) {
                        continue;
                    }
                    let alias = alias.clone().or_else(|| {
                        (class.interfaces.len() == 1).then(|| class.interfaces[0].clone())
                    });
                    if let Some(mut alias) = alias {
                        if let Some(target) = target {
                            alias.push_str(&format!(" ${target}"));
                        }
                        self.definitions.insert(
                            alias.clone(),
                            Definition {
                                service: Service {
                                    id: alias,
                                    alias: id.clone(),
                                    public: *public,
                                    location: Some(class.location.clone()),
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        }
        // Symfony's resource prototype discovery can supply a unique interface alias.
        let mut interfaces: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (id, d) in &self.definitions {
            if d.discovered && !d.excluded && !d.abstract_ {
                for interface in self.all_interfaces(&d.service.class) {
                    interfaces.entry(interface).or_default().insert(id.clone());
                }
            }
        }
        for (interface, ids) in interfaces {
            if ids.len() == 1 && !self.definitions.contains_key(&interface) {
                self.definitions.insert(
                    interface.clone(),
                    Definition {
                        service: Service {
                            id: interface,
                            alias: ids.into_iter().next().unwrap(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
            }
        }
        let mut decorators: Vec<_> = self
            .definitions
            .iter()
            .filter_map(|(id, d)| {
                Some((
                    d.priority,
                    id.clone(),
                    d.decorated.clone()?,
                    d.inner.clone(),
                ))
            })
            .collect();
        decorators.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, id, target, inner) in decorators {
            if let Some(original) = self.definitions.get(&target).cloned() {
                let inner = inner.unwrap_or_else(|| format!("{id}.inner"));
                let mut original = original;
                original.service.id = inner.clone();
                self.definitions.insert(inner, original);
                self.definitions.insert(
                    target.clone(),
                    Definition {
                        service: Service {
                            id: target,
                            alias: id,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
            } else {
                self.problem(format!("Unknown decorated service {target}"));
            }
        }
        let definitions: Vec<_> = self
            .definitions
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (id, d) in definitions {
            // Runtime descriptors omit setter-call arguments and older versions
            // omit constructor arguments. Absence is not a missing-DI proof.
            if d.runtime || d.abstract_ || d.excluded || !d.service.alias.is_empty() {
                continue;
            }
            let points = self.points(&d.service.class);
            for (index, point) in points.iter().enumerate() {
                if point.configured_only && !d.properties.contains_key(&point.name) {
                    continue;
                }
                let values = if point.method == "__construct" {
                    Some(&d.arguments)
                } else {
                    d.calls
                        .iter()
                        .rev()
                        .find(|(method, _)| method == &point.method)
                        .map(|(_, args)| args)
                };
                let point_index = points[..index]
                    .iter()
                    .filter(|other| other.method == point.method)
                    .count();
                let explicit = if point.method.starts_with('$') {
                    d.properties.get(&point.name).cloned()
                } else {
                    values.and_then(|values| {
                        values
                            .iter()
                            .find(|(name, _)| {
                                name.as_deref() == Some(format!("${}", point.name).as_str())
                                    || name.as_deref() == Some(point.name.as_str())
                                    || name.as_deref() == Some(point_index.to_string().as_str())
                            })
                            .map(|(_, v)| v.clone())
                            .or_else(|| {
                                values
                                    .iter()
                                    .filter(|(name, _)| name.is_none())
                                    .nth(point_index)
                                    .map(|(_, v)| v.clone())
                            })
                    })
                };
                let bind = self.binding(&d, point);
                let value = explicit
                    .or(bind)
                    .or_else(|| d.autowire.then(|| point.value.clone()).flatten())
                    .or_else(|| d.autowire.then(|| self.autowire(point)))
                    .unwrap_or(ConfigValue::Unknown);
                let value = if let ConfigValue::Parameter(name) = &value {
                    self.parameter(name)
                } else {
                    value
                };
                let (class, problem) = self.check_value(&id, point, &value);
                self.wiring.push(Wiring {
                    service: id.clone(),
                    method: point.method.clone(),
                    argument: point.name.clone(),
                    value,
                    class,
                    location: point.location.clone(),
                    problem,
                    range: point.range,
                });
            }
        }
    }
    fn inherit(&mut self, id: &str, seen: &mut BTreeSet<String>) {
        if !seen.insert(id.into()) || seen.len() > 32 {
            self.problem(format!("Service parent cycle at {id}"));
            return;
        }
        let parent = self.definitions.get(id).and_then(|d| d.parent.clone());
        if let Some(parent) = parent {
            if self.definitions.contains_key(&parent) {
                self.inherit(&parent, seen);
                let base = self.definitions[&parent].clone();
                let child = self.definitions.get_mut(id).unwrap();
                if child.service.class.is_empty() {
                    child.service.class = base.service.class;
                    child.known_class = base.known_class;
                }
                for (key, target, value) in [
                    ("autowire", &mut child.autowire, base.autowire),
                    (
                        "autoconfigure",
                        &mut child.autoconfigure,
                        base.autoconfigure,
                    ),
                    ("public", &mut child.service.public, base.service.public),
                    ("lazy", &mut child.lazy, base.lazy),
                ] {
                    if !child.provided.contains(key) {
                        *target = value;
                    }
                }
                let mut arguments = base.arguments;
                for (index, (key, value)) in child.arguments.clone().into_iter().enumerate() {
                    if let Some(name) = &key {
                        if let Some(at) = arguments
                            .iter()
                            .position(|(key, _)| key.as_ref() == Some(name))
                        {
                            arguments[at] = (key, value);
                        } else {
                            arguments.push((key, value));
                        }
                    } else if index < arguments.len() {
                        arguments[index] = (None, value);
                    } else {
                        arguments.push((None, value));
                    }
                }
                child.arguments = arguments;
                let mut tags = base.service.tags;
                for tag in &child.service.tags {
                    if !tags.contains(tag) {
                        tags.push(tag.clone());
                    }
                }
                child.service.tags = tags;
                for (key, value) in base.binds {
                    child.binds.entry(key).or_insert(value);
                }
                for (key, value) in base.properties {
                    child.properties.entry(key).or_insert(value);
                }
                let mut calls = base.calls;
                calls.extend(child.calls.clone());
                child.calls = calls;
            } else {
                self.problem(format!("Unknown service parent {parent}"));
            }
        }
        seen.remove(id);
    }
    fn all_interfaces(&self, class: &str) -> Vec<String> {
        let mut queue = vec![class.to_string()];
        let mut seen = BTreeSet::new();
        while let Some(name) = queue.pop() {
            if seen.len() > 256 || !seen.insert(name.clone()) {
                continue;
            }
            if let Some(class) = self.classes.get(&name) {
                queue.extend(class.interfaces.clone());
                queue.extend(class.parent.clone());
            }
        }
        seen.remove(class);
        seen.into_iter().collect()
    }
    fn points(&self, class: &str) -> Vec<Point> {
        let mut name = Some(class.to_string());
        let mut seen = BTreeSet::new();
        let mut methods = BTreeSet::new();
        let mut points = Vec::new();
        while let Some(at) = name {
            if !seen.insert(at.clone()) || seen.len() > 32 {
                break;
            }
            let Some(class) = self.classes.get(&at) else {
                break;
            };
            points.extend(
                class
                    .points
                    .iter()
                    .filter(|p| !methods.contains(&p.method))
                    .cloned(),
            );
            methods.extend(class.methods.iter().cloned());
            name = class.parent.clone();
        }
        points
    }
    fn binding(&self, d: &Definition, p: &Point) -> Option<ConfigValue> {
        for branch in &p.types {
            for ty in branch {
                if let Some(v) = d.binds.get(&format!("{ty} ${}", p.name)) {
                    return Some(v.clone());
                }
            }
        }
        d.binds.get(&format!("${}", p.name)).cloned().or_else(|| {
            p.types
                .iter()
                .flat_map(|b| b.iter())
                .find_map(|ty| d.binds.get(ty).cloned())
        })
    }
    fn autowire(&self, p: &Point) -> ConfigValue {
        let mut matches = BTreeSet::new();
        for branch in &p.types {
            for ty in branch {
                let named = format!("{ty} ${}", p.target.as_deref().unwrap_or(&p.name));
                let id = if self.definitions.contains_key(&named) {
                    Some(named)
                } else if p.target.is_none() && self.definitions.contains_key(ty) {
                    Some(ty.clone())
                } else {
                    None
                };
                if let Some(id) = id {
                    if let Some(d) = self.resolved_id(&id) {
                        // A service id named after the type (`Psr\Log\LoggerInterface`
                        // → `monolog.logger`) is what Symfony autowires; when the
                        // target class lies outside the scanned sources its
                        // hierarchy cannot be checked, so the alias is trusted.
                        let by_type_alias = branch.len() == 1
                            && id == *ty
                            && !self.classes.contains_key(&d.service.class);
                        if by_type_alias
                            || branch.iter().all(|required| {
                                required == &d.service.class
                                    || self.all_interfaces(&d.service.class).contains(required)
                            })
                        {
                            matches.insert(d.service.id.clone());
                        }
                    }
                }
            }
        }
        if matches.len() == 1 {
            ConfigValue::Reference {
                id: matches.into_iter().next().unwrap(),
                optional: p.optional,
            }
        } else {
            ConfigValue::Unknown
        }
    }
    fn check_value(
        &self,
        owner: &str,
        p: &Point,
        value: &ConfigValue,
    ) -> (Option<String>, Option<String>) {
        match value {
            ConfigValue::Reference { id, optional } => {
                let id = if id == ".inner" {
                    self.definitions
                        .get(owner)
                        .and_then(|d| d.inner.clone())
                        .unwrap_or_else(|| format!("{owner}.inner"))
                } else {
                    id.clone()
                };
                match self.resolved_id(&id) {
                    Some(d) => (d.known_class.then(|| d.service.class.clone()), None),
                    None if *optional || p.optional => (None, None),
                    None => (None, Some(format!("Unknown service '{id}'"))),
                }
            }
            ConfigValue::Tagged { tag, .. } => {
                if self
                    .definitions
                    .values()
                    .any(|d| d.service.tags.contains(tag))
                {
                    (None, None)
                } else {
                    (None, Some(format!("Unknown service tag '{tag}'")))
                }
            }
            ConfigValue::Unknown if !p.optional => (
                None,
                Some(format!("Cannot resolve injection argument '${}'", p.name)),
            ),
            _ => (None, None),
        }
    }
}
#[derive(Clone, Debug)]
enum Item {
    Remove(String),
    Definition(Definition),
    Parameter(String, ConfigValue, Location),
    Prototype {
        namespace: String,
        resource: String,
        exclude: Vec<String>,
        defaults: Definition,
        location: Location,
    },
    Import {
        resource: String,
        exclude: Vec<String>,
        optional: bool,
        ty: String,
    },
}
struct Loader {
    sources: StaticSources,
    model: ContainerModel,
    active: BTreeSet<PathBuf>,
    loads: usize,
}
/// Ordered imports, static resource prototypes, aliases and wiring, with captured overlays.
pub fn load(
    root: &Path,
    settings: &SymfonySettings,
    overlays: &[(PathBuf, String)],
) -> ContainerModel {
    load_with_compiled(root, settings, overlays, &[], &BTreeMap::new())
}
pub fn load_with_compiled(
    root: &Path,
    settings: &SymfonySettings,
    overlays: &[(PathBuf, String)],
    compiled: &[Service],
    parameters: &BTreeMap<String, String>,
) -> ContainerModel {
    load_with_runtime(root, settings, overlays, compiled, parameters, None)
}
pub fn load_with_runtime(
    root: &Path,
    settings: &SymfonySettings,
    overlays: &[(PathBuf, String)],
    compiled: &[Service],
    parameters: &BTreeMap<String, String>,
    runtime: Option<&super::container_json::Snapshot>,
) -> ContainerModel {
    let aliases = if settings.service_import_roots.is_empty() {
        &settings.route_import_roots
    } else {
        &settings.service_import_roots
    };
    let sources = StaticSources::new(root, settings, overlays, aliases);
    let mut loader = Loader {
        sources,
        model: ContainerModel::default(),
        active: BTreeSet::new(),
        loads: 0,
    };
    loader.model.merge_compiled(compiled);
    loader.model.parameters.extend(
        parameters
            .iter()
            .map(|(name, value)| (name.clone(), ConfigValue::Literal(value.clone()))),
    );
    if let Some(runtime) = runtime.filter(|snapshot| !snapshot.saved_file_precedence()) {
        for (id, d) in &runtime.definitions {
            let mut d = d.clone();
            d.known_class = false;
            loader.model.definitions.insert(id.clone(), d);
        }
        loader.model.parameters.extend(runtime.parameters.clone());
    }
    loader.model.classes = classes::scan(loader.sources.files());
    let root = loader.sources.root().to_path_buf();
    let env = loader.sources.environment().to_string();
    let config = root.join("config");
    let mut entries = Vec::new();
    for ext in ["yaml", "yml", "php", "xml"] {
        let path = config.join(format!("services.{ext}"));
        if loader.sources.text(&path).is_some() {
            entries.push(path);
            break;
        }
    }
    for ext in ["yaml", "yml", "php", "xml"] {
        let path = config.join(format!("services_{env}.{ext}"));
        if loader.sources.text(&path).is_some() {
            entries.push(path);
        }
    }
    for path in &settings.service_entrypoints {
        entries.extend(
            loader
                .sources
                .expand(&config.join("services.yaml"), path, &[], false),
        );
    }
    for path in entries {
        loader.file(&path, 0);
    }
    let more = classes::scan(loader.sources.files());
    loader.model.classes.extend(more);
    if let Some(runtime) = runtime.filter(|snapshot| snapshot.saved_file_precedence()) {
        for (id, d) in &runtime.definitions {
            let mut d = d.clone();
            d.known_class &= runtime.authoritative();
            if let Some(old) = loader.model.definitions.get(id) {
                d.service.location = old.service.location.clone();
            }
            loader.model.removed.remove(id);
            loader.model.definitions.insert(id.clone(), d);
        }
        loader.model.parameters.extend(runtime.parameters.clone());
    }
    loader.model.finish(&env);
    if runtime.is_some_and(|r| {
        r.pending_overlays || !r.inputs_stable || (!r.authoritative() && !r.definitions.is_empty())
    }) {
        loader.model.incomplete = true;
    }
    loader.model.input_stamps = loader
        .sources
        .files()
        .iter()
        .map(|(path, text)| {
            (
                path.clone(),
                super::container_json::fingerprint(text.as_bytes()),
            )
        })
        .collect();
    let (incomplete, errors) = loader.sources.problems();
    loader.model.incomplete |= incomplete;
    loader.model.errors.extend(errors);
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hash);
    env.hash(&mut hash);
    for (path, text) in loader.sources.files() {
        path.hash(&mut hash);
        text.hash(&mut hash);
    }
    serde_json::to_string(&loader.model)
        .unwrap_or_default()
        .hash(&mut hash);
    loader.model.stamp = hash.finish();
    loader.model
}
impl Loader {
    fn file(&mut self, path: &Path, depth: usize) {
        self.loads += 1;
        if depth > 32 || self.loads > 1024 || !self.active.insert(path.into()) {
            self.model
                .problem(format!("Service import cycle/depth at {}", path.display()));
            return;
        }
        let Some(text) = self.sources.text(path) else {
            self.model.problem(format!(
                "Cannot capture service configuration {}",
                path.display()
            ));
            self.active.remove(path);
            return;
        };
        let env = self.sources.environment().to_string();
        let items = match path.extension().and_then(|s| s.to_str()) {
            Some("yaml" | "yml") => yaml(path, &text, &env, &mut self.model),
            Some("xml") => xml(path, &text, &env, &mut self.model),
            Some("php") => php::parse(path, &text, &env, &mut self.model),
            _ => {
                self.model
                    .problem(format!("Unknown DI loader for {}", path.display()));
                Vec::new()
            }
        };
        for item in items {
            match item {
                Item::Remove(id) => {
                    self.model.definitions.remove(&id);
                    self.model.removed.insert(id);
                }
                Item::Definition(mut d) => {
                    if d.service.class.is_empty()
                        && d.service.alias.is_empty()
                        && d.service.id.contains('\\')
                    {
                        d.service.class = d.service.id.clone();
                        d.known_class = true;
                    }
                    if let Some(value) = self
                        .model
                        .class_value(&ConfigValue::Parameter(
                            d.service.class.trim_matches('%').to_string(),
                        ))
                        .filter(|_| {
                            d.service.class.starts_with('%') && d.service.class.ends_with('%')
                        })
                    {
                        d.service.class = value;
                        d.known_class = true;
                    }
                    if self.model.definitions.len() < 10000 {
                        self.model.removed.remove(&d.service.id);
                        self.model.definitions.insert(d.service.id.clone(), d);
                    } else {
                        self.model
                            .problem("Service inventory exceeds 10000 definitions".into());
                    }
                }
                Item::Parameter(name, value, location) => {
                    self.model.parameters.insert(name.clone(), value);
                    self.model.parameter_locations.insert(name, location);
                }
                Item::Import {
                    resource,
                    exclude,
                    optional,
                    ty,
                } => {
                    if !ty.is_empty()
                        && !matches!(
                            ty.as_str(),
                            "xml" | "yaml" | "yml" | "php" | "glob" | "directory"
                        )
                    {
                        self.model.problem(format!("Unknown DI import loader {ty}"));
                        continue;
                    }
                    for path in self.sources.expand(path, &resource, &exclude, optional) {
                        self.file(&path, depth + 1);
                    }
                }
                Item::Prototype {
                    namespace,
                    resource,
                    exclude,
                    defaults,
                    location,
                } => {
                    let paths = self.sources.expand(path, &resource, &exclude, false);
                    let snapshot = classes::scan(self.sources.files());
                    let all = self.sources.expand(path, &resource, &[], false);
                    for class in snapshot.values().filter(|class| {
                        class.name.starts_with(&namespace)
                            && all.contains(&class.location.path)
                            && (!paths.contains(&class.location.path)
                                || class.excluded
                                || class.abstract_
                                || class.interface
                                || (!class.when.is_empty()
                                    && !class
                                        .when
                                        .iter()
                                        .any(|env| env == self.sources.environment()))
                                || class
                                    .when_not
                                    .iter()
                                    .any(|env| env == self.sources.environment()))
                    }) {
                        if self
                            .model
                            .definitions
                            .get(&class.name)
                            .is_some_and(|d| d.compiled)
                        {
                            self.model.definitions.remove(&class.name);
                            self.model.removed.insert(class.name.clone());
                        }
                    }
                    for class in snapshot.values().filter(|class| {
                        class.name.starts_with(&namespace)
                            && paths.contains(&class.location.path)
                            && !class.abstract_
                            && !class.interface
                            && !class.excluded
                            && (class.when.is_empty()
                                || class
                                    .when
                                    .iter()
                                    .any(|when| when == self.sources.environment()))
                            && !class
                                .when_not
                                .iter()
                                .any(|when| when == self.sources.environment())
                    }) {
                        let mut definition = defaults.clone();
                        definition.service.id = class.name.clone();
                        definition.service.class = class.name.clone();
                        definition.service.location = Some(location.clone());
                        definition.discovered = true;
                        definition.known_class = true;
                        self.model
                            .definitions
                            .insert(class.name.clone(), definition);
                    }
                    self.model.classes.extend(snapshot);
                }
            }
        }
        self.active.remove(path);
    }
}
fn literal(value: &str) -> ConfigValue {
    if let Some(value) = value.strip_prefix("@@") {
        ConfigValue::Literal(format!("@{value}"))
    } else if let Some(id) = value.strip_prefix("@?") {
        ConfigValue::Reference {
            id: id.into(),
            optional: true,
        }
    } else if let Some(id) = value.strip_prefix('@') {
        if id.starts_with('=') {
            ConfigValue::Unknown
        } else {
            ConfigValue::Reference {
                id: id.into(),
                optional: false,
            }
        }
    } else if value.starts_with("%env(") && value.ends_with(")%") {
        ConfigValue::Env(value[5..value.len() - 2].into())
    } else if value.starts_with('%') && value.ends_with('%') && value.len() > 2 {
        ConfigValue::Parameter(value[1..value.len() - 1].into())
    } else {
        ConfigValue::Literal(value.into())
    }
}
fn location(path: &Path, line: usize) -> Location {
    Location {
        path: path.into(),
        line,
    }
}
fn configure(
    id: &str,
    value: &ConfigValue,
    defaults: &Definition,
    location: Location,
    model: &mut ContainerModel,
) -> Definition {
    if !matches!(
        value,
        ConfigValue::Array(_) | ConfigValue::Null | ConfigValue::Reference { .. }
    ) && value.string() != Some("")
    {
        model.incomplete = true;
    }
    let mut d = defaults.clone();
    if let ConfigValue::Array(values) = value {
        d.provided
            .extend(values.iter().filter_map(|(key, _)| key.clone()));
    }
    d.service.id = id.into();
    d.service.location = Some(location);
    if let ConfigValue::Reference { id, .. } = value {
        d.service.alias = id.clone();
        return d;
    }
    if let Some(class) = value.get("class") {
        if let Some(class) = model.class_value(class) {
            d.service.class = class;
            d.known_class = true;
        } else if let ConfigValue::Parameter(name) = class {
            d.service.class = format!("%{name}%");
            d.known_class = false;
        } else {
            d.known_class = false;
            model.incomplete = true;
        }
    }
    if let Some(alias) = value.get("alias") {
        d.service.alias = match alias {
            ConfigValue::Reference { id, .. } => id.clone(),
            _ => alias.string().unwrap_or("").into(),
        };
    }
    for (key, target) in [
        ("autowire", &mut d.autowire),
        ("autoconfigure", &mut d.autoconfigure),
        ("public", &mut d.service.public),
        ("abstract", &mut d.abstract_),
        ("synthetic", &mut d.synthetic),
        ("lazy", &mut d.lazy),
    ] {
        if let Some(value) = value.get(key) {
            if let Some(value) = value.boolean() {
                *target = value;
            } else {
                model.incomplete = true;
            }
        }
    }
    d.parent = value
        .get("parent")
        .and_then(ConfigValue::string)
        .map(str::to_string);
    d.decorated = value
        .get("decorates")
        .and_then(ConfigValue::string)
        .map(str::to_string);
    d.inner = value
        .get("decoration_inner_name")
        .and_then(ConfigValue::string)
        .map(str::to_string);
    d.priority = value
        .get("decoration_priority")
        .and_then(ConfigValue::string)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if let Some(ConfigValue::Array(args)) = value.get("arguments") {
        d.arguments = args.clone();
    }
    if let Some(ConfigValue::Array(binds)) = value.get("bind") {
        for (key, value) in binds {
            if let Some(key) = key {
                d.binds.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some(ConfigValue::Array(props)) = value.get("properties") {
        d.properties = props
            .iter()
            .filter_map(|(k, v)| Some((k.clone()?, v.clone())))
            .collect();
    }
    if let Some(ConfigValue::Array(tags)) = value.get("tags") {
        for (_, tag) in tags {
            if let Some(name) = tag
                .string()
                .or_else(|| tag.get("name").and_then(ConfigValue::string))
            {
                if !d.service.tags.iter().any(|old| old == name) {
                    d.service.tags.push(name.into());
                }
            }
        }
    }
    if let Some(factory) = value.get("factory") {
        d.factory = factory.clone();
        if !d.known_class && !id.contains('\\') {
            d.known_class = false;
        }
    }
    if let Some(ConfigValue::Array(calls)) = value.get("calls") {
        for (_, call) in calls {
            if let ConfigValue::Array(parts) = call {
                if let Some(name) = parts.first().and_then(|(_, v)| v.string()) {
                    let args = parts
                        .get(1)
                        .and_then(|(_, v)| {
                            if let ConfigValue::Array(args) = v {
                                Some(args.clone())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default();
                    d.calls.push((name.into(), args));
                }
            }
        }
    }
    d
}
fn configurations(
    path: &Path,
    value: &ConfigValue,
    line: usize,
    env: &str,
    model: &mut ContainerModel,
) -> Vec<Item> {
    let mut out = Vec::new();
    let ConfigValue::Array(top) = value else {
        model.problem(format!(
            "Invalid static DI configuration {}",
            path.display()
        ));
        return out;
    };
    for (key, entry) in top {
        if let Some(key) = key {
            if matches!(key.as_str(), "services" | "parameters" | "imports") {
                // An empty block (`parameters:` with no entries) is null/empty.
                if !matches!(entry, ConfigValue::Array(_) | ConfigValue::Null)
                    && entry.string() != Some("")
                {
                    model.incomplete = true;
                }
            } else if !key.starts_with("when@") {
                model.problem(format!(
                    "DI extension '{key}' requires runtime container metadata"
                ));
            }
        }
    }
    if let Some(ConfigValue::Array(imports)) = value.get("imports") {
        for (_, import) in imports {
            if let Some(resource) = import.get("resource").and_then(ConfigValue::string) {
                out.push(Item::Import {
                    resource: resource.into(),
                    ty: import
                        .get("type")
                        .and_then(ConfigValue::string)
                        .unwrap_or("")
                        .into(),
                    exclude: import
                        .get("exclude")
                        .map(ConfigValue::list)
                        .unwrap_or_default(),
                    optional: import
                        .get("ignore_errors")
                        .and_then(ConfigValue::boolean)
                        .unwrap_or(false),
                });
            } else {
                model.incomplete = true;
            }
        }
    }
    if let Some(ConfigValue::Array(parameters)) = value.get("parameters") {
        for (name, value) in parameters {
            if let Some(name) = name {
                out.push(Item::Parameter(
                    name.clone(),
                    value.clone(),
                    location(path, line),
                ));
            }
        }
    }
    if let Some(ConfigValue::Array(services)) = value.get("services") {
        let defaults = services
            .iter()
            .find(|(k, _)| k.as_deref() == Some("_defaults"))
            .map(|(_, v)| configure("", v, &Definition::default(), location(path, line), model))
            .unwrap_or_default();
        let mut instance = Vec::new();
        if let Some(ConfigValue::Array(rules)) = services
            .iter()
            .find(|(k, _)| k.as_deref() == Some("_instanceof"))
            .map(|(_, v)| v)
        {
            instance = rules.clone();
        }
        for (id, value) in services {
            let Some(id) = id else {
                model.incomplete = true;
                continue;
            };
            if id.starts_with('_') {
                continue;
            }
            let mut defaults = defaults.clone();
            for (interface, rule) in &instance {
                if let Some(interface) = interface {
                    if model.classes.get(id).is_some_and(|c| {
                        c.interfaces.contains(interface)
                            || model.all_interfaces(&c.name).contains(interface)
                    }) {
                        defaults = configure(id, rule, &defaults, location(path, line), model);
                    }
                }
            }
            if let Some(resource) = value.get("resource").and_then(ConfigValue::string) {
                out.push(Item::Prototype {
                    namespace: value
                        .get("namespace")
                        .and_then(ConfigValue::string)
                        .unwrap_or(id)
                        .into(),
                    resource: resource.into(),
                    exclude: value
                        .get("exclude")
                        .map(ConfigValue::list)
                        .unwrap_or_default(),
                    defaults: configure(id, value, &defaults, location(path, line), model),
                    location: location(path, line),
                });
            } else {
                out.push(Item::Definition(configure(
                    id,
                    value,
                    &defaults,
                    location(path, line),
                    model,
                )));
            }
        }
    }
    if let ConfigValue::Array(entries) = value {
        for (name, value) in entries {
            if name.as_deref() == Some(&format!("when@{env}")) {
                out.extend(configurations(path, value, line, env, model));
            }
        }
    }
    out
}
fn yaml(path: &Path, text: &str, env: &str, model: &mut ContainerModel) -> Vec<Item> {
    use rustphp_syntax::yaml::{self, Kind};
    fn value(doc: &yaml::Document, id: usize, depth: usize) -> ConfigValue {
        if depth > 64 {
            return ConfigValue::Unknown;
        }
        let node = &doc.nodes[id];
        if let Some(tag) = &node.tag {
            let tag = format!("{}{}", tag.handle, tag.suffix);
            if tag.ends_with("tagged_iterator") || tag.ends_with("tagged_locator") {
                let value = match &node.kind {
                    Kind::Scalar { value, .. } => value.clone(),
                    Kind::Mapping(items) => items
                        .iter()
                        .find_map(|(key, item)| {
                            if let Kind::Scalar { value: key, .. } = &doc.nodes[*key].kind {
                                if key == "tag" {
                                    if let Kind::Scalar { value, .. } = &doc.nodes[*item].kind {
                                        return Some(value.clone());
                                    }
                                }
                                None
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                return ConfigValue::Tagged {
                    tag: value,
                    locator: tag.ends_with("tagged_locator"),
                };
            }
            if tag.ends_with("service") {
                if let Kind::Scalar { value, .. } = &node.kind {
                    return ConfigValue::Reference {
                        id: value.clone(),
                        optional: false,
                    };
                }
            }
        }
        match &node.kind {
            Kind::Scalar { value, .. } => {
                if matches!(value.as_str(), "~" | "null") {
                    ConfigValue::Null
                } else {
                    literal(value)
                }
            }
            Kind::Sequence(items) => ConfigValue::Array(
                items
                    .iter()
                    .map(|id| (None, value(doc, *id, depth + 1)))
                    .collect(),
            ),
            Kind::Mapping(items) => ConfigValue::Array(
                items
                    .iter()
                    .map(|(key, item)| {
                        (
                            value(doc, *key, depth + 1).string().map(str::to_string),
                            value(doc, *item, depth + 1),
                        )
                    })
                    .collect(),
            ),
            Kind::Alias(_) => ConfigValue::Unknown,
        }
    }
    match yaml::parse(text) {
        Ok(docs) => {
            let mut out = Vec::new();
            for doc in docs {
                let mut items = configurations(path, &value(&doc, doc.root, 0), 1, env, model);
                fn lines(
                    doc: &yaml::Document,
                    id: usize,
                    env: &str,
                    out: &mut BTreeMap<String, usize>,
                ) {
                    if let Kind::Mapping(pairs) = &doc.nodes[id].kind {
                        for (key, item) in pairs {
                            let Kind::Scalar { value: name, .. } = &doc.nodes[*key].kind else {
                                continue;
                            };
                            if name == "services" || name == "parameters" {
                                if let Kind::Mapping(entries) = &doc.nodes[*item].kind {
                                    for (key, _) in entries {
                                        if let Kind::Scalar { value, .. } = &doc.nodes[*key].kind {
                                            out.insert(
                                                format!(
                                                    "{}:{value}",
                                                    if name == "services" { "s" } else { "p" }
                                                ),
                                                doc.nodes[*key].line,
                                            );
                                        }
                                    }
                                }
                            } else if name == &format!("when@{env}") {
                                lines(doc, *item, env, out);
                            }
                        }
                    }
                }
                let mut positions = BTreeMap::new();
                lines(&doc, doc.root, env, &mut positions);
                for item in &mut items {
                    match item {
                        Item::Definition(d) => {
                            if let Some(line) = positions.get(&format!("s:{}", d.service.id)) {
                                d.service.location = Some(location(path, *line));
                            }
                        }
                        Item::Prototype {
                            defaults,
                            location: at,
                            ..
                        } => {
                            if let Some(line) = positions.get(&format!("s:{}", defaults.service.id))
                            {
                                *at = location(path, *line);
                                defaults.service.location = Some(at.clone());
                            }
                        }
                        Item::Parameter(name, _, at) => {
                            if let Some(line) = positions.get(&format!("p:{name}")) {
                                *at = location(path, *line);
                            }
                        }
                        _ => {}
                    }
                }
                out.extend(items);
            }
            out
        }
        Err(error) => {
            model.problem(format!(
                "{}:{} {}",
                path.display(),
                error.line,
                error.message
            ));
            Vec::new()
        }
    }
}
fn xml(path: &Path, text: &str, env: &str, model: &mut ContainerModel) -> Vec<Item> {
    use route_config::xml::{self, Node};
    fn value(node: &Node) -> ConfigValue {
        if node.attrs.get("type").is_some_and(|t| t == "service") {
            return ConfigValue::Reference {
                id: node.attrs.get("id").cloned().unwrap_or_default(),
                optional: node
                    .attrs
                    .get("on-invalid")
                    .is_some_and(|s| s == "null" || s == "ignore"),
            };
        }
        if node
            .attrs
            .get("type")
            .is_some_and(|t| t == "tagged_iterator" || t == "tagged_locator")
        {
            return ConfigValue::Tagged {
                tag: node.attrs.get("tag").cloned().unwrap_or_default(),
                locator: node
                    .attrs
                    .get("type")
                    .is_some_and(|t| t == "tagged_locator"),
            };
        }
        if node.attrs.get("type").is_some_and(|t| t == "collection") {
            return ConfigValue::Array(
                node.children
                    .iter()
                    .map(|n| (n.attrs.get("key").cloned(), value(n)))
                    .collect(),
            );
        }
        literal(node.text.trim())
    }
    fn parse_nodes(
        path: &Path,
        nodes: &[Node],
        env: &str,
        model: &mut ContainerModel,
    ) -> Vec<Item> {
        let mut out = Vec::new();
        for node in nodes {
            match node.name.as_str() {
                "when" => {
                    if node.attrs.get("env").is_some_and(|s| s == env) {
                        out.extend(parse_nodes(path, &node.children, env, model));
                    }
                }
                "imports" => {
                    for import in &node.children {
                        if let Some(resource) = import.attrs.get("resource") {
                            out.push(Item::Import {
                                resource: resource.clone(),
                                ty: import.attrs.get("type").cloned().unwrap_or_default(),
                                exclude: import
                                    .attrs
                                    .get("exclude")
                                    .map(|s| vec![s.clone()])
                                    .unwrap_or_default(),
                                optional: import
                                    .attrs
                                    .get("ignore-errors")
                                    .is_some_and(|s| s == "true"),
                            });
                        }
                    }
                }
                "parameters" => {
                    for parameter in &node.children {
                        if let Some(name) = parameter.attrs.get("key") {
                            out.push(Item::Parameter(
                                name.clone(),
                                value(parameter),
                                location(path, parameter.line),
                            ));
                        }
                    }
                }
                "services" => {
                    let mut defaults = Definition::default();
                    for node in &node.children {
                        if node.name == "defaults" {
                            let mut fields: Vec<_> = node
                                .attrs
                                .iter()
                                .map(|(k, v)| (Some(k.replace('-', "_")), literal(v)))
                                .collect();
                            fields.push((
                                Some("bind".into()),
                                ConfigValue::Array(
                                    node.children
                                        .iter()
                                        .filter(|n| n.name == "bind")
                                        .map(|n| (n.attrs.get("key").cloned(), value(n)))
                                        .collect(),
                                ),
                            ));
                            fields.push((
                                Some("tags".into()),
                                ConfigValue::Array(
                                    node.children
                                        .iter()
                                        .filter(|n| n.name == "tag")
                                        .filter_map(|n| {
                                            Some((
                                                None,
                                                ConfigValue::Literal(n.attrs.get("name")?.clone()),
                                            ))
                                        })
                                        .collect(),
                                ),
                            ));
                            let args = ConfigValue::Array(fields);
                            defaults =
                                configure("", &args, &defaults, location(path, node.line), model);
                            continue;
                        }
                        if !matches!(node.name.as_str(), "service" | "prototype") {
                            model.incomplete = true;
                            continue;
                        }
                        let Some(id) = node.attrs.get("id").or_else(|| node.attrs.get("namespace"))
                        else {
                            model.incomplete = true;
                            continue;
                        };
                        let mut args: Vec<_> = node
                            .attrs
                            .iter()
                            .map(|(k, v)| (Some(k.replace('-', "_")), literal(v)))
                            .collect();
                        let mut arguments = Vec::new();
                        let mut tags = Vec::new();
                        let mut binds = Vec::new();
                        let mut properties = Vec::new();
                        let mut calls = Vec::new();
                        for child in &node.children {
                            match child.name.as_str() {
                                "argument" => arguments.push((
                                    child
                                        .attrs
                                        .get("key")
                                        .cloned()
                                        .or_else(|| child.attrs.get("index").cloned()),
                                    value(child),
                                )),
                                "bind" => {
                                    binds.push((child.attrs.get("key").cloned(), value(child)))
                                }
                                "property" => properties
                                    .push((child.attrs.get("name").cloned(), value(child))),
                                "tag" => {
                                    if let Some(tag) = child.attrs.get("name") {
                                        tags.push((None, ConfigValue::Literal(tag.clone())));
                                    }
                                }
                                "call" => {
                                    if let Some(method) = child.attrs.get("method") {
                                        calls.push((
                                            None,
                                            ConfigValue::Array(vec![
                                                (None, ConfigValue::Literal(method.clone())),
                                                (
                                                    None,
                                                    ConfigValue::Array(
                                                        child
                                                            .children
                                                            .iter()
                                                            .map(|n| {
                                                                (
                                                                    n.attrs.get("key").cloned(),
                                                                    value(n),
                                                                )
                                                            })
                                                            .collect(),
                                                    ),
                                                ),
                                            ]),
                                        ));
                                    }
                                }
                                _ => {}
                            }
                        }
                        args.extend([
                            (Some("arguments".into()), ConfigValue::Array(arguments)),
                            (Some("tags".into()), ConfigValue::Array(tags)),
                            (Some("bind".into()), ConfigValue::Array(binds)),
                            (Some("properties".into()), ConfigValue::Array(properties)),
                            (Some("calls".into()), ConfigValue::Array(calls)),
                        ]);
                        let args = ConfigValue::Array(args);
                        let definition =
                            configure(id, &args, &defaults, location(path, node.line), model);
                        if node.name == "prototype" {
                            if let Some(resource) = node.attrs.get("resource") {
                                out.push(Item::Prototype {
                                    namespace: id.clone(),
                                    resource: resource.clone(),
                                    exclude: node
                                        .attrs
                                        .get("exclude")
                                        .map(|s| vec![s.clone()])
                                        .unwrap_or_default(),
                                    defaults: definition,
                                    location: location(path, node.line),
                                });
                            }
                        } else {
                            out.push(Item::Definition(definition));
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }
    let Some(root) = xml::tree(text) else {
        model.problem(format!("Cannot parse DI XML {}", path.display()));
        return Vec::new();
    };
    if root
        .attrs
        .get("xmlns")
        .is_some_and(|uri| uri != "http://symfony.com/schema/dic/services")
    {
        model.problem(format!(
            "Unsupported DI XML namespace in {}",
            path.display()
        ));
        return Vec::new();
    }
    if root.name != "container" {
        model.problem(format!("Expected DI container XML {}", path.display()));
        return Vec::new();
    }
    parse_nodes(path, &root.children, env, model)
}
