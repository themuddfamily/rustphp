//! Symfony FrameworkBundle JsonDescriptor payloads (5.4 and 7.4).
//! https://github.com/symfony/framework-bundle/blob/7.4/Console/Descriptor/JsonDescriptor.php
//! https://github.com/symfony/framework-bundle/blob/5.4/Console/Descriptor/JsonDescriptor.php
//! `--show-hidden` selects hidden-only rows in both versions; capture both views.
use super::{
    service_config::{ConfigValue, Definition},
    Service, SymfonySettings,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    hash::{Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
};
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ROWS: usize = 10000;
pub const SERVICES: &[&str] = &["debug:container", "--format=json"];
pub const HIDDEN: &[&str] = &["debug:container", "--show-hidden", "--format=json"];
pub const PARAMETERS: &[&str] = &["debug:container", "--parameters", "--format=json"];
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub definitions: BTreeMap<String, Definition>,
    pub parameters: BTreeMap<String, ConfigValue>,
    /// Preserve descriptor-only fields (shared/deprecation/file/calls/usages/etc.).
    pub raw_definitions: BTreeMap<String, Value>,
    pub raw_services: BTreeMap<String, Value>,
    pub raw_parameters: BTreeMap<String, Value>,
    pub normal_valid: bool,
    pub hidden_valid: bool,
    pub parameters_valid: bool,
    pub pending_overlays: bool,
    pub inputs_stable: bool,
    pub previous_inputs_match: bool,
    /// Inputs of the last complete, internally stable runtime capture.
    pub disk_inputs: BTreeMap<PathBuf, Option<u64>>,
}
impl Snapshot {
    pub fn authoritative(&self) -> bool {
        self.normal_valid
            && self.hidden_valid
            && self.parameters_valid
            && self.inputs_stable
            && !self.pending_overlays
    }
    pub fn saved_file_precedence(&self) -> bool {
        self.inputs_stable
            && !self.pending_overlays
            && ((self.normal_valid && self.hidden_valid && self.parameters_valid)
                || self.previous_inputs_match)
    }
    /// Replace only a successfully validated provider view. Failed payloads do not
    /// delete older rows or other providers' static/compiled definitions.
    pub fn merge_services(&mut self, json: &str, hidden: bool) -> Result<(), String> {
        let parsed = parse_services(json, hidden)?;
        self.definitions
            .retain(|id, _| id.starts_with('.') != hidden);
        self.raw_definitions
            .retain(|id, _| id.starts_with('.') != hidden);
        self.raw_services
            .retain(|id, _| id.starts_with('.') != hidden);
        self.definitions.extend(parsed.definitions);
        self.raw_definitions.extend(parsed.raw_definitions);
        self.raw_services.extend(parsed.raw_services);
        if hidden {
            self.hidden_valid = true;
        } else {
            self.normal_valid = true;
        }
        Ok(())
    }
    pub fn merge_parameters(&mut self, json: &str) -> Result<(), String> {
        let (value, raw) = parse_parameters(json)?;
        self.parameters = value;
        self.raw_parameters = raw;
        self.parameters_valid = true;
        Ok(())
    }
    pub fn services(&self) -> Vec<Service> {
        self.definitions
            .values()
            .map(|d| d.service.clone())
            .collect()
    }
}
// serde_json::Value alone silently accepts duplicate object keys. A Symfony
// descriptor cannot emit them, so reject them before any provider view changes.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Unique;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON with unique object keys")
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Unique, E> {
                Ok(Unique(Value::Bool(value)))
            }
            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Unique, E> {
                Ok(Unique(Value::from(value)))
            }
            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Unique, E> {
                Ok(Unique(Value::from(value)))
            }
            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Unique, E> {
                serde_json::Number::from_f64(value)
                    .map(|n| Unique(Value::Number(n)))
                    .ok_or_else(|| E::custom("Non-finite JSON number"))
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Unique, E> {
                Ok(Unique(Value::String(value.into())))
            }
            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Unique, E> {
                Ok(Unique(Value::String(value)))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Unique, A::Error> {
                let mut values = Vec::new();
                while let Some(Unique(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(Unique(Value::Array(values)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Unique, A::Error> {
                let mut values = Map::new();
                while let Some((key, Unique(value))) = map.next_entry::<String, Unique>()? {
                    if values.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("Duplicate JSON object key"));
                    }
                }
                Ok(Unique(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}
fn document(json: &str) -> Result<Value, String> {
    if json.len() > MAX_BYTES {
        return Err("Symfony container JSON exceeds 4 MiB".into());
    }
    let Unique(value) = serde_json::from_str::<Unique>(json)
        .map_err(|e| format!("Invalid Symfony container JSON: {e}"))?;
    fn bounded(value: &Value, depth: usize, nodes: &mut usize) -> bool {
        *nodes += 1;
        if depth > 64 || *nodes > 100000 {
            return false;
        }
        match value {
            Value::Array(values) => values.iter().all(|v| bounded(v, depth + 1, nodes)),
            Value::Object(values) => {
                values.len() <= MAX_ROWS
                    && values
                        .iter()
                        .all(|(k, v)| k.len() <= 4096 && bounded(v, depth + 1, nodes))
            }
            Value::String(s) => s.len() <= 256 * 1024,
            _ => true,
        }
    }
    if !bounded(&value, 0, &mut 0) {
        return Err("Symfony container JSON exceeds structural limits".into());
    }
    Ok(value)
}
fn object_or_empty(value: &Value) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(map) => Ok(map.clone()),
        Value::Array(values) if values.is_empty() => Ok(Map::new()),
        _ => Err("Symfony descriptor section must be an object or empty array".into()),
    }
}
fn string<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| s.len() <= 4096)
        .ok_or_else(|| format!("Symfony descriptor requires string {key}"))
}
fn boolean(object: &Map<String, Value>, key: &str, required: bool) -> Result<bool, String> {
    match object.get(key) {
        Some(Value::Bool(value)) => Ok(*value),
        None if !required => Ok(false),
        _ => Err(format!("Symfony descriptor requires boolean {key}")),
    }
}
fn config(value: &Value) -> ConfigValue {
    match value {
        Value::Null => ConfigValue::Null,
        Value::Bool(b) => ConfigValue::Literal(b.to_string()),
        Value::Number(n) => ConfigValue::Literal(n.to_string()),
        Value::String(s) => ConfigValue::Literal(s.clone()),
        Value::Array(a) => ConfigValue::Array(a.iter().map(|v| (None, config(v))).collect()),
        Value::Object(map) => match map.get("type").and_then(Value::as_str) {
            Some("service") => map
                .get("id")
                .and_then(Value::as_str)
                .map(|id| ConfigValue::Reference {
                    id: id.into(),
                    optional: false,
                })
                .unwrap_or(ConfigValue::Unknown),
            Some("abstract") => ConfigValue::Unknown,
            _ => ConfigValue::Array(
                map.iter()
                    .map(|(k, v)| (Some(k.clone()), config(v)))
                    .collect(),
            ),
        },
    }
}
fn fqn(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    !name.is_empty()
        && name.split('\\').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .enumerate()
                    .all(|(i, c)| c == '_' || c.is_alphabetic() || i > 0 && c.is_ascii_digit())
        })
}
pub fn parse_services(json: &str, hidden: bool) -> Result<Snapshot, String> {
    let value = document(json)?;
    let object = value
        .as_object()
        .ok_or("Symfony services JSON must be an object")?;
    let mut snapshot = Snapshot::default();
    let mut count = 0;
    for section in ["definitions", "aliases", "services"] {
        let rows = object_or_empty(
            object
                .get(section)
                .ok_or_else(|| format!("Symfony services JSON missing {section}"))?,
        )?;
        for (id, value) in rows {
            count += 1;
            if count > MAX_ROWS || id.is_empty() || id.len() > 4096 || id.contains('\0') {
                return Err("Invalid/oversized Symfony service inventory".into());
            }
            if id.starts_with('.') != hidden {
                return Err(
                    "Symfony descriptor service scope does not match requested normal/hidden view"
                        .into(),
                );
            }
            if snapshot.definitions.contains_key(&id) {
                return Err("Duplicate Symfony service id across descriptor sections".into());
            }
            let mut d = Definition {
                service: Service {
                    id: id.clone(),
                    ..Default::default()
                },
                compiled: true,
                runtime: true,
                ..Default::default()
            };
            match section {
                "definitions" => {
                    let row = value
                        .as_object()
                        .ok_or("Symfony definition must be an object")?;
                    d.service.class = string(row, "class")?.into();
                    d.known_class = fqn(&d.service.class);
                    d.service.public = boolean(row, "public", true)?;
                    d.synthetic = boolean(row, "synthetic", true)?;
                    d.abstract_ = boolean(row, "abstract", true)?;
                    d.lazy = boolean(row, "lazy", true)?;
                    d.autowire = boolean(row, "autowire", true)?;
                    d.autoconfigure = boolean(row, "autoconfigure", true)?;
                    boolean(row, "shared", true)?;
                    if let Some(arguments) = row.get("arguments") {
                        d.arguments = match config(arguments) {
                            ConfigValue::Array(args) => args,
                            _ => {
                                return Err(
                                    "Symfony definition arguments must be an array/object".into()
                                )
                            }
                        };
                    }
                    if let Some(tags) = row.get("tags") {
                        let tags = tags
                            .as_array()
                            .ok_or("Symfony definition tags must be an array")?;
                        for tag in tags {
                            let tag = tag.as_object().ok_or("Symfony tag must be an object")?;
                            let name = string(tag, "name")?;
                            if let Some(parameters) = tag.get("parameters") {
                                if !parameters.is_object() && !parameters.is_array() {
                                    return Err(
                                        "Symfony tag parameters must be an array/object".into()
                                    );
                                }
                            }
                            if !d.service.tags.iter().any(|tag| tag == name) {
                                d.service.tags.push(name.into());
                            }
                        }
                    }
                    if let Some(file) = row.get("file") {
                        if !file.is_null() && !file.is_string() {
                            return Err("Symfony definition file must be string/null".into());
                        }
                    }
                    if let Some(calls) = row.get("calls") {
                        if !calls
                            .as_array()
                            .is_some_and(|calls| calls.iter().all(Value::is_string))
                        {
                            return Err("Symfony definition calls must contain method names".into());
                        }
                    }
                    for key in [
                        "factory_class",
                        "factory_service",
                        "factory_method",
                        "factory_function",
                        "deprecation_message",
                        "description",
                    ] {
                        if let Some(value) = row.get(key) {
                            if !value.is_string() {
                                return Err(format!("Invalid Symfony definition {key}"));
                            }
                        }
                    }
                    if let Some(function) = row.get("factory_function") {
                        d.factory = config(function);
                    } else if let Some(method) = row.get("factory_method") {
                        if let Some(service) = row.get("factory_service").and_then(Value::as_str) {
                            d.factory = ConfigValue::Array(vec![
                                (
                                    None,
                                    ConfigValue::Reference {
                                        id: service.into(),
                                        optional: false,
                                    },
                                ),
                                (None, config(method)),
                            ]);
                        } else if let Some(class) = row.get("factory_class") {
                            d.factory = ConfigValue::Array(vec![
                                (None, config(class)),
                                (None, config(method)),
                            ]);
                        }
                    }
                    snapshot.raw_definitions.insert(id.clone(), value);
                }
                "aliases" => {
                    let row = value.as_object().ok_or("Symfony alias must be an object")?;
                    d.service.alias = string(row, "service")?.into();
                    if d.service.alias.is_empty() {
                        return Err("Empty Symfony alias target".into());
                    }
                    d.service.public = boolean(row, "public", true)?;
                }
                _ => {
                    let class = value
                        .as_str()
                        .ok_or("Symfony initialized service must be a class string")?;
                    if class.is_empty() || class.len() > 4096 {
                        return Err("Invalid Symfony initialized service class".into());
                    }
                    d.service.class = class.into();
                    d.known_class = fqn(class);
                    snapshot.raw_services.insert(id.clone(), value);
                }
            }
            snapshot.definitions.insert(id, d);
        }
    }
    Ok(snapshot)
}
/// Validated parameters paired with their original descriptor payloads.
pub type ParameterSnapshot = (BTreeMap<String, ConfigValue>, BTreeMap<String, Value>);

pub fn parse_parameters(json: &str) -> Result<ParameterSnapshot, String> {
    let root = document(json)?;
    let rows = object_or_empty(&root)?;
    let mut parameters = BTreeMap::new();
    let mut raw = BTreeMap::new();
    for (name, value) in rows {
        if name == "_deprecations" {
            continue;
        }
        fn plain(value: &Value) -> ConfigValue {
            match value {
                Value::Array(values) => {
                    ConfigValue::Array(values.iter().map(|value| (None, plain(value))).collect())
                }
                Value::Object(values) => ConfigValue::Array(
                    values
                        .iter()
                        .map(|(key, value)| (Some(key.clone()), plain(value)))
                        .collect(),
                ),
                _ => config(value),
            }
        }
        parameters.insert(name.clone(), plain(&value));
        raw.insert(name, value);
    }
    Ok((parameters, raw))
}
pub(crate) fn parameter_text(value: &ConfigValue) -> String {
    fn plain(value: &ConfigValue) -> Value {
        match value {
            ConfigValue::Literal(value) => Value::String(value.clone()),
            ConfigValue::Null => Value::Null,
            ConfigValue::Reference { id, .. } => Value::String(format!("@{id}")),
            ConfigValue::Parameter(name) => Value::String(format!("%{name}%")),
            ConfigValue::Env(name) => Value::String(format!("%env({name})%")),
            ConfigValue::Tagged { tag, .. } => Value::String(tag.clone()),
            ConfigValue::Array(values) => {
                if values.iter().all(|(key, _)| key.is_none()) {
                    Value::Array(values.iter().map(|(_, v)| plain(v)).collect())
                } else {
                    Value::Object(
                        values
                            .iter()
                            .enumerate()
                            .map(|(index, (key, v))| {
                                (key.clone().unwrap_or_else(|| index.to_string()), plain(v))
                            })
                            .collect(),
                    )
                }
            }
            ConfigValue::Unknown => Value::String("<unknown>".into()),
        }
    }
    match value {
        ConfigValue::Literal(s) => s.clone(),
        _ => plain(value).to_string(),
    }
}
/// Encoded editor bytes retain BOM/CRLF/encoding policy; an unchanged editor
/// must not be mistaken for an unsaved source merely because doc.text() is LF.
#[derive(Clone, Debug, Default)]
pub struct EditorInputs {
    pub dirty: bool,
    pub stamps: BTreeMap<PathBuf, u64>,
}
impl EditorInputs {
    pub fn record(&mut self, path: &Path, bytes: &[u8], modified: bool) {
        self.dirty |= modified;
        if bytes.len() > 2 * 1024 * 1024 {
            self.dirty = true;
            return;
        }
        let path = rustphp_core::vfs::canonicalize_plain(path).unwrap_or_else(|_| path.into());
        self.stamps.insert(path, fingerprint(bytes));
    }
}
/// Bounded local input fingerprints, not project execution. Kept apart from
/// runtime output/cache files: a console warmup may legitimately rewrite those.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiskInputs {
    pub stamps: BTreeMap<PathBuf, Option<u64>>,
    pub complete: bool,
}
impl DiskInputs {
    pub(crate) fn capture(
        root: &Path,
        settings: &SymfonySettings,
        inputs: &BTreeMap<PathBuf, u64>,
    ) -> Self {
        let mut paths: Vec<_> = inputs.keys().cloned().collect();
        paths.extend([
            root.join("composer.json"),
            root.join("composer.lock"),
            root.join(".env"),
            root.join(".env.local"),
            root.join(format!(".env.{}", settings.effective_route_environment())),
            root.join(format!(
                ".env.{}.local",
                settings.effective_route_environment()
            )),
            settings.console_path(root),
        ]);
        paths.sort();
        paths.dedup();
        let mut out = Self {
            stamps: BTreeMap::new(),
            complete: true,
        };
        let mut budget = 32 * 1024 * 1024usize;
        for path in paths {
            let stamp = match std::fs::File::open(&path) {
                Ok(file) => {
                    let mut bytes = Vec::new();
                    let limit = budget.min(2 * 1024 * 1024);
                    if file.take(limit as u64 + 1).read_to_end(&mut bytes).is_ok()
                        && bytes.len() <= limit
                    {
                        budget -= bytes.len();
                        Some(fingerprint(&bytes))
                    } else {
                        out.complete = false;
                        None
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => {
                    out.complete = false;
                    None
                }
            };
            out.stamps.insert(path, stamp);
        }
        out
    }
    pub(crate) fn pending(&self, inputs: &BTreeMap<PathBuf, u64>) -> bool {
        !self.complete
            || inputs
                .iter()
                .any(|(path, hash)| self.stamps.get(path) != Some(&Some(*hash)))
    }
}
pub(crate) fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hash);
    hash.finish()
}
#[cfg(test)]
mod tests;
