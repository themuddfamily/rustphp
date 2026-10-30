//! Static Behat 3 configuration discovery; never includes/executes PHP.
//! Ordering follows Behat v3.27.0 ConfigurationLoader::loadConfigs and
//! ConfigurationLocator. Dynamic configuration is deliberately not evaluated.
//! Primary contracts pinned to https://github.com/Behat/Behat/blob/v3.27.0/src/Behat/Testwork/ServiceContainer/Configuration/ConfigurationLoader.php
//! and https://github.com/Behat/Behat/blob/v3.27.0/src/Behat/Testwork/Suite/ServiceContainer/SuiteExtension.php .
//! Config filenames, profile inheritance and paths.base: https://behat.org/en/v3.x/user_guide/configuration.html .
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};
use yaml_rust2::{Yaml, YamlLoader};

pub type Overlays = BTreeMap<PathBuf, String>;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_FILES: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub suites: BTreeSet<String>,
    /// Static suite configuration after import/profile precedence.
    pub configuration: serde_json::Value,
}
#[derive(Clone, Debug, Default)]
pub struct Discovery {
    pub root: PathBuf,
    pub requested: String,
    pub configuration: Option<PathBuf>,
    pub profiles: BTreeMap<String, Profile>,
    pub preferred_profile: String,
    pub unknown: Vec<String>,
    /// Exact decoded inputs, including absent default candidates; worker result
    /// publication must revalidate these against its captured overlay snapshot.
    pub inputs: BTreeMap<PathBuf, Option<String>>,
    pub disk_stamps: BTreeMap<PathBuf, Option<(u64, Option<std::time::SystemTime>)>>,
}

pub fn candidates() -> Vec<PathBuf> {
    let names = [
        "behat.yaml",
        "behat.yml",
        "behat.yaml.dist",
        "behat.yml.dist",
        "behat.dist.yaml",
        "behat.dist.yml",
        "behat.php",
        "behat.dist.php",
    ];
    names
        .iter()
        .map(PathBuf::from)
        .chain(names.iter().map(|n| Path::new("config").join(n)))
        .collect()
}
fn disk_stamp(path: &Path) -> Option<(u64, Option<std::time::SystemTime>)> {
    std::fs::metadata(path)
        .ok()
        .map(|m| (m.len(), m.modified().ok()))
}
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            _ => out.push(part.as_os_str()),
        }
    }
    Some(out)
}
fn source(path: &Path, overlays: &Overlays) -> Result<Option<String>, String> {
    if let Some(text) = overlays.get(path) {
        if text.len() > MAX_BYTES {
            return Err("Behat configuration exceeds the static discovery limit".into());
        }
        return Ok(Some(text.clone()));
    }
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Cannot inspect Behat configuration".into()),
        Ok(meta) if !meta.is_file() || meta.len() > MAX_BYTES as u64 => {
            Err("Behat configuration exceeds the static discovery limit".into())
        }
        Ok(_) => {
            use std::io::Read;
            let file = std::fs::File::open(path)
                .map_err(|_| "Cannot read Behat configuration".to_string())?;
            let mut bytes = Vec::new();
            file.take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "Cannot read Behat configuration".to_string())?;
            if bytes.len() > MAX_BYTES {
                return Err("Behat configuration exceeds the static discovery limit".into());
            }
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| "Cannot decode Behat configuration as UTF-8".into())
        }
    }
}
impl Discovery {
    pub fn is_current(&self, root: &Path, requested: &str, overlays: &Overlays) -> bool {
        self.root == root
            && self.requested == requested
            && self
                .inputs
                .iter()
                .all(|(path, old)| source(path, overlays).ok().as_ref() == Some(old))
    }
    /// Cheap publication guard; the worker has already compared exact source
    /// content twice. Overlays are checked separately by the UI request identity.
    pub fn disk_is_current(&self) -> bool {
        self.disk_stamps
            .iter()
            .all(|(path, stamp)| &disk_stamp(path) == stamp)
    }
    pub fn suites(&self, profile: &str) -> Vec<String> {
        let name = if profile.is_empty() {
            &self.preferred_profile
        } else {
            profile
        };
        self.profiles
            .get(name)
            .map(|p| p.suites.iter().cloned().collect())
            .unwrap_or_default()
    }
}

pub fn discover(root: &Path, requested: &str, overlays: &Overlays) -> Discovery {
    discover_at(root, root, requested, overlays)
}
pub fn discover_at(root: &Path, cwd: &Path, requested: &str, overlays: &Overlays) -> Discovery {
    let mut result = Discovery {
        root: root.into(),
        requested: requested.into(),
        preferred_profile: "default".into(),
        ..Default::default()
    };
    let paths = if requested.trim().is_empty() {
        candidates().into_iter().map(|p| cwd.join(p)).collect()
    } else {
        vec![cwd.join(requested.trim())]
    };
    for path in paths {
        let Some(path) = normalize(&path) else {
            result
                .unknown
                .push("Invalid Behat configuration path".into());
            break;
        };
        match source(&path, overlays) {
            Ok(text) => {
                result.inputs.insert(path.clone(), text.clone());
                if text.is_some() {
                    result.configuration = Some(path);
                    break;
                }
            }
            Err(error) => {
                result.unknown.push(error);
                break;
            }
        }
    }
    let Some(path) = result.configuration.clone() else {
        result.disk_stamps = result
            .inputs
            .keys()
            .filter(|p| !overlays.contains_key(*p))
            .map(|p| (p.clone(), disk_stamp(p)))
            .collect();
        return result;
    };
    let mut loader = Loader {
        overlays,
        inputs: &mut result.inputs,
        unknown: &mut result.unknown,
        cwd,
        resolved_imports: BTreeMap::new(),
        files: BTreeMap::new(),
        visiting: BTreeSet::new(),
        bytes: 0,
    };
    loader.load(&path);
    let files = loader.files;
    let resolved_imports = loader.resolved_imports;
    result.disk_stamps = result
        .inputs
        .keys()
        .filter(|p| !overlays.contains_key(*p))
        .map(|p| (p.clone(), disk_stamp(p)))
        .collect();
    if !files.contains_key(&path) {
        return result;
    }
    let mut names = BTreeSet::from(["default".to_string()]);
    for config in files.values() {
        if let Some(map) = config.as_object() {
            names.extend(
                map.keys()
                    .filter(|k| !matches!(k.as_str(), "imports" | "preferredProfileName"))
                    .cloned(),
            );
        }
    }
    if let Some(name) = files
        .get(&path)
        .and_then(|v| v.get("preferredProfileName"))
        .and_then(|v| v.as_str())
    {
        result.preferred_profile = name.into();
    }
    if names.len() > 256 {
        result
            .unknown
            .push("Behat profiles exceed the static discovery limit".into());
    }
    let mut expanded_bytes = 0usize;
    for name in names.into_iter().take(256) {
        let mut merged = serde_json::json!({});
        sequence(
            &path,
            &name,
            &files,
            &resolved_imports,
            &mut BTreeSet::new(),
            &mut merged,
        );
        resolve_paths(&mut merged, path.parent().unwrap_or(root));
        expanded_bytes = expanded_bytes.saturating_add(merged.to_string().len());
        if expanded_bytes > 8 * MAX_BYTES {
            result
                .unknown
                .push("Behat profiles exceed the static discovery limit".into());
            break;
        }
        if merged
            .get("suites")
            .and_then(|v| v.as_object())
            .is_some_and(|m| m.len() > 256)
        {
            result
                .unknown
                .push("Behat suites exceed the static discovery limit".into());
        }
        let suites = merged
            .get("suites")
            .and_then(|v| v.as_object())
            .map(|map| {
                map.iter()
                    .filter(|(_, v)| {
                        v.as_bool() != Some(false)
                            && v.get("enabled").and_then(|v| v.as_bool()) != Some(false)
                    })
                    .map(|(k, _)| k.clone())
                    .take(256)
                    .collect()
            })
            .unwrap_or_else(|| {
                if merged.get("suites").is_none() {
                    BTreeSet::from(["default".into()])
                } else {
                    BTreeSet::new()
                }
            });
        result.profiles.insert(
            name,
            Profile {
                suites,
                configuration: merged,
            },
        );
    }
    // Behat also accepts BEHAT_PARAMS and extension/container placeholders.
    // These are not read from the IDE's environment and cannot prove absence.
    result.unknown.push("Runtime BEHAT_PARAMS, extensions and unresolved placeholders may change Behat configuration".into());
    result
}
struct Loader<'a> {
    overlays: &'a Overlays,
    inputs: &'a mut BTreeMap<PathBuf, Option<String>>,
    unknown: &'a mut Vec<String>,
    cwd: &'a Path,
    resolved_imports: BTreeMap<PathBuf, Vec<PathBuf>>,
    files: BTreeMap<PathBuf, serde_json::Value>,
    visiting: BTreeSet<PathBuf>,
    bytes: usize,
}
impl Loader<'_> {
    fn load(&mut self, path: &Path) {
        if self.visiting.contains(path) {
            self.unknown
                .push("Cyclic Behat configuration import".into());
            return;
        }
        if self.files.contains_key(path) {
            return;
        }
        if self.bytes >= MAX_BYTES {
            self.unknown
                .push("Behat configuration exceeds the static discovery limit".into());
            return;
        }
        if self.inputs.len() >= MAX_FILES
            || self.visiting.len() >= 16
            || !self.visiting.insert(path.into())
        {
            self.unknown
                .push("Behat imports are cyclic or exceed discovery limits".into());
            return;
        }
        let text = match source(path, self.overlays) {
            Ok(text) => {
                self.inputs.insert(path.into(), text.clone());
                text
            }
            Err(e) => {
                self.unknown.push(e);
                None
            }
        };
        if let Some(text) = text {
            self.bytes = self.bytes.saturating_add(text.len());
            if path.extension().is_some_and(|v| v == "php") {
                self.unknown.push("PHP Behat configuration requires runtime evaluation; static discovery does not execute it".into());
            } else if self.bytes > MAX_BYTES {
                self.unknown
                    .push("Behat configuration exceeds the static discovery limit".into());
            }
            // Reject YAML indirection before parsing to prevent alias
            // amplification. Quoted strings and comments remain ordinary data.
            else if has_indirection(&text)
                || text
                    .lines()
                    .any(|line| line.bytes().take_while(|b| *b == b' ').count() > 128)
            {
                self.unknown.push(
                    "Behat YAML anchors, aliases, tags or excessive nesting are not statically supported".into(),
                );
            } else {
                match YamlLoader::load_from_str(&text) {
                    Ok(docs) if docs.len() == 1 => {
                        if let Some(value) = json(&docs[0], 0) {
                            if value.get("imports").is_some_and(|v| {
                                v.as_array().is_none_or(|a| {
                                    a.iter().any(|v| {
                                        v.as_str()
                                            .is_none_or(|s| s.contains('%') || s.contains("://"))
                                    })
                                })
                            }) {
                                self.unknown.push(
                                    "Dynamic Behat imports cannot be discovered statically".into(),
                                );
                            }
                            if value
                                .get("imports")
                                .and_then(|v| v.as_array())
                                .is_some_and(|a| a.len() > MAX_FILES)
                            {
                                self.unknown
                                    .push("Behat imports exceed the static discovery limit".into());
                            }
                            let mut resolved = Vec::new();
                            for name in import_names(&value) {
                                if self.inputs.len() >= MAX_FILES {
                                    self.unknown.push(
                                        "Behat imports exceed the static discovery limit".into(),
                                    );
                                    break;
                                }
                                let Some(primary) = normalize(&self.cwd.join(name)) else {
                                    continue;
                                };
                                let exists = self.overlays.contains_key(&primary)
                                    || std::fs::metadata(&primary).is_ok();
                                if !exists {
                                    self.inputs.insert(primary.clone(), None);
                                }
                                let target = if exists {
                                    Some(primary)
                                } else {
                                    normalize(&path.parent().unwrap_or(self.cwd).join(name))
                                };
                                if let Some(target) = target {
                                    resolved.push(target);
                                }
                            }
                            self.resolved_imports.insert(path.into(), resolved.clone());
                            let imports = resolved;
                            self.files.insert(path.into(), value);
                            for import in imports {
                                self.load(&import);
                            }
                        } else {
                            self.unknown
                                .push("Unsupported Behat YAML value or nesting".into());
                        }
                    }
                    _ => self
                        .unknown
                        .push("Cannot parse Behat YAML configuration".into()),
                }
            }
        } else {
            self.unknown
                .push("Imported Behat configuration was not found".into());
        }
        self.visiting.remove(path);
    }
}
fn has_indirection(text: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    let mut comment = false;
    let mut nesting = 0usize;
    let mut previous = b' ';
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if comment {
            if byte == b'\n' {
                comment = false;
            }
        } else if let Some(q) = quote {
            if q == b'"' && escaped {
                escaped = false;
            } else if q == b'"' && byte == b'\\' {
                escaped = true;
            } else if byte == q {
                if q == b'\'' && bytes.get(i + 1) == Some(&q) {
                    i += 1;
                } else {
                    quote = None;
                }
            }
        } else {
            let boundary = previous.is_ascii_whitespace() || b":,[{-?".contains(&previous);
            if byte == b'#' && boundary {
                comment = true;
            } else if (byte == b'\'' || byte == b'"') && boundary {
                quote = Some(byte);
            } else if b"&*!".contains(&byte) {
                return true;
            } else if b"[{".contains(&byte) {
                nesting += 1;
                if nesting > 32 {
                    return true;
                }
            } else if b"]}".contains(&byte) {
                nesting = nesting.saturating_sub(1);
            }
        }
        previous = byte;
        i += 1;
    }
    false
}
fn json(value: &Yaml, depth: usize) -> Option<serde_json::Value> {
    if depth > 32 {
        return None;
    }
    Some(match value {
        Yaml::Null => serde_json::Value::Null,
        Yaml::Boolean(v) => (*v).into(),
        Yaml::Integer(v) => (*v).into(),
        Yaml::Real(v) => serde_json::from_str(v).ok()?,
        Yaml::String(v) => v.clone().into(),
        Yaml::Array(values) => serde_json::Value::Array(
            values
                .iter()
                .map(|v| json(v, depth + 1))
                .collect::<Option<_>>()?,
        ),
        Yaml::Hash(map) => serde_json::Value::Object(
            map.iter()
                .map(|(k, v)| Some((k.as_str()?.into(), json(v, depth + 1)?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}
fn import_names(value: &serde_json::Value) -> Vec<&str> {
    value
        .get("imports")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let name = v.as_str()?;
            (!name.contains('%') && !name.contains("://")).then_some(name)
        })
        .take(MAX_FILES)
        .collect()
}
fn resolve_paths(value: &mut serde_json::Value, base: &Path) {
    match value {
        serde_json::Value::String(text) => {
            *text = text.replace("%paths.base%", &base.to_string_lossy())
        }
        serde_json::Value::Array(values) => {
            for value in values {
                resolve_paths(value, base);
            }
        }
        serde_json::Value::Object(map) => {
            for value in map.values_mut() {
                resolve_paths(value, base);
            }
        }
        _ => {}
    }
}
fn merge(target: &mut serde_json::Value, incoming: &serde_json::Value) {
    if let (Some(a), Some(b)) = (target.as_object_mut(), incoming.as_object()) {
        for (key, value) in b {
            merge(
                a.entry(key.clone()).or_insert(serde_json::Value::Null),
                value,
            );
        }
    } else {
        *target = incoming.clone();
    }
}
fn sequence(
    path: &Path,
    requested: &str,
    files: &BTreeMap<PathBuf, serde_json::Value>,
    imports: &BTreeMap<PathBuf, Vec<PathBuf>>,
    seen: &mut BTreeSet<PathBuf>,
    out: &mut serde_json::Value,
) {
    if !seen.insert(path.into()) {
        return;
    }
    let Some(config) = files.get(path) else {
        seen.remove(path);
        return;
    };
    let profile = if requested == "default" {
        config
            .get("preferredProfileName")
            .and_then(|v| v.as_str())
            .unwrap_or(requested)
    } else {
        requested
    };
    if profile != "default" {
        if let Some(default) = config.get("default") {
            merge(out, default);
        }
    }
    for import in imports.get(path).into_iter().flatten() {
        sequence(import, profile, files, imports, seen, out);
    }
    if let Some(value) = config.get(profile) {
        merge(out, value);
    }
    seen.remove(path);
}

/// Only explicit structured selections add switches. Defaults preserve the old
/// pipeline and runtime discovery. argv values never pass through a shell.
pub fn selection_arguments(options: &super::PhpTestOptions) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(path) = &options.configuration {
        args.extend(["--config".into(), path.to_string_lossy().into_owned()]);
    }
    if !options.behat_profile.trim().is_empty() {
        args.extend(["--profile".into(), options.behat_profile.trim().into()]);
    }
    if !options.test_suite.trim().is_empty() {
        args.extend(["--suite".into(), options.test_suite.trim().into()]);
    }
    args
}
#[cfg(test)]
#[path = "behat_tests.rs"]
mod tests;
