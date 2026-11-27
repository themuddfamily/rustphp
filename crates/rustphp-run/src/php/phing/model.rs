use super::*;
use rustphp_core::CancellationToken;
use std::{collections::BTreeSet, ops::Range, time::SystemTime};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub range: Range<usize>,
}
#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    pub description: String,
    pub depends: Vec<String>,
    pub hidden: bool,
    pub location: Location,
}
#[derive(Clone, Debug)]
pub struct Property {
    pub name: String,
    pub value: Option<String>,
    pub location: Option<Location>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReferenceKind {
    Target,
    Property,
    File,
}
#[derive(Clone, Debug)]
pub struct Reference {
    pub kind: ReferenceKind,
    pub range: Range<usize>,
    pub prefix: String,
    pub value: String,
}
#[derive(Clone, Debug)]
pub struct Candidate {
    pub label: String,
    pub insert: String,
    pub detail: String,
}
#[derive(Clone, Debug)]
pub struct BuildModel {
    pub root: PathBuf,
    pub entry: PathBuf,
    pub script: PathBuf,
    pub basedir: PathBuf,
    pub project_name: String,
    pub default_target: Option<String>,
    pub targets: BTreeMap<String, Target>,
    pub properties: BTreeMap<String, Property>,
    pub imports: Vec<Location>,
    pub warnings: Vec<String>,
    pub unsaved: bool,
    pub enabled: bool,
    pub(super) overrides: Properties,
    sources: BTreeMap<PathBuf, String>,
    stamps: BTreeMap<PathBuf, Option<(u64, SystemTime)>>,
    files: BTreeSet<PathBuf>,
}
fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}
fn path_in(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let input = root.join(path);
    let mut normalized = PathBuf::new();
    for c in input.components() {
        match c {
            std::path::Component::ParentDir => {
                if !normalized.pop() {
                    return Err("Phing path escapes project".into());
                }
            }
            std::path::Component::CurDir => {}
            _ => normalized.push(c.as_os_str()),
        }
    }
    // Existing ancestors in their canonical spelling, so unsaved (overlay-only) files
    // under a symlinked or 8.3-short root are still inside the canonical project root.
    let normalized = rustphp_core::vfs::normalize_path(&normalized);
    if !normalized.starts_with(root) {
        return Err(format!(
            "Phing source outside project is not indexed: {}",
            normalized.display()
        ));
    }
    Ok(normalized)
}
/// The canonical path in the ordinary spelling (`C:\x`, not the Windows verbatim `\\?\C:\x`):
/// it is shown to the user and passed to Phing.
fn canonical(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map(rustphp_core::vfs::without_verbatim_prefix)
        .map_err(|e| e.to_string())
}
fn document(text: &str) -> Result<roxmltree::Document<'_>, String> {
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 20000,
        },
    )
    .map_err(|e| e.to_string())
}
fn expand(raw: &str, properties: &BTreeMap<String, Property>) -> Option<String> {
    if raw.contains("$$") {
        return None;
    }
    let mut value = raw.to_string();
    for _ in 0..32 {
        if value.len() > 64 * 1024 {
            return None;
        }
        let Some(at) = value.find("${") else {
            return Some(value);
        };
        let end = value[at + 2..].find('}')? + at + 2;
        let name = &value[at + 2..end];
        let next = properties.get(name)?.value.as_ref()?;
        value.replace_range(at..end + 1, next);
    }
    None
}
struct Loader<'a> {
    model: BuildModel,
    overlays: &'a Overlays,
    cancel: &'a CancellationToken,
    active: BTreeSet<PathBuf>,
    visited: BTreeSet<PathBuf>,
    bytes: usize,
    dynamic: Vec<Property>,
}
impl Loader<'_> {
    fn check(&self) -> Result<(), String> {
        self.cancel.check().map_err(|e| e.to_string())
    }
    fn read(&mut self, path: &Path) -> Result<String, String> {
        self.check()?;
        if self.model.sources.len() >= 128 && !self.model.sources.contains_key(path) {
            return Err("Phing source graph exceeds 128 files".into());
        }
        let before = stamp(path);
        let text = if let Some(text) = self.overlays.get(path) {
            self.model.unsaved = true;
            text.clone()
        } else {
            if std::fs::metadata(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .len()
                > 512 * 1024
            {
                return Err("Phing source exceeds 512 KiB".into());
            }
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?
        };
        if text.len() > 512 * 1024 {
            return Err("Phing source exceeds 512 KiB".into());
        }
        if before != stamp(path) {
            return Err("Phing source changed during discovery".into());
        }
        self.bytes += text.len();
        if self.bytes > 8 * 1024 * 1024 {
            return Err("Phing source graph exceeds 8 MiB".into());
        }
        self.model.stamps.insert(path.into(), before);
        self.model.sources.insert(path.into(), text.clone());
        Ok(text)
    }
    fn property(
        &mut self,
        name: String,
        value: Option<String>,
        location: Option<Location>,
        override_: bool,
    ) {
        if name.is_empty() || name.len() > 256 {
            return;
        }
        if let Some(existing) = self.model.properties.get_mut(&name) {
            if existing.location.is_none() {
                existing.location = location.clone();
            }
            if !override_ || self.model.overrides.contains_key(&name) {
                return;
            }
        }
        self.model.properties.insert(
            name.clone(),
            Property {
                name,
                value,
                location,
            },
        );
    }
    fn siblings(&mut self, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("Phing file has no parent")?;
        if self.model.stamps.contains_key(dir) {
            return Ok(());
        }
        self.model.stamps.insert(dir.into(), stamp(dir));
        for entry in std::fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .take(1025)
        {
            self.check()?;
            let entry = entry.map_err(|e| e.to_string())?;
            if self.model.files.len() > 4096 {
                return Err("Phing file candidates exceed 4096 files".into());
            }
            if entry.file_type().map_err(|e| e.to_string())?.is_file()
                && entry.path().extension().is_some_and(|e| e == "xml")
            {
                self.model.files.insert(entry.path());
            }
        }
        Ok(())
    }
    fn properties_file(
        &mut self,
        path: &Path,
        prefix: &str,
        override_: bool,
    ) -> Result<(), String> {
        let text = self.read(path)?;
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            self.check()?;
            let clean = line.trim();
            if clean.is_empty() || clean.starts_with(['#', '!']) {
                offset += line.len();
                continue;
            }
            let Some((name, value)) = clean.split_once('=') else {
                self.model.warnings.push(format!(
                    "Nonliteral properties file entry is not indexed: {}",
                    path.display()
                ));
                offset += line.len();
                continue;
            };
            if name.contains(['\\', '[', ']', ':']) || value.contains(['\\', '\'', '"', ';', '#']) {
                self.model.warnings.push(format!(
                    "Escaped/structured properties file entry is not evaluated: {}",
                    path.display()
                ));
                offset += line.len();
                continue;
            }
            let name = name.trim();
            let start = offset + line.find(name).unwrap_or(0);
            let name = if prefix.is_empty() {
                name.into()
            } else {
                format!("{}.{}", prefix.trim_end_matches('.'), name)
            };
            let value = expand(value.trim(), &self.model.properties);
            self.property(
                name,
                value,
                Some(Location {
                    path: path.into(),
                    range: start..start + clean.split_once('=').unwrap().0.trim().len(),
                }),
                override_,
            );
            offset += line.len();
        }
        Ok(())
    }
    fn file(&mut self, path: PathBuf, depth: usize, alias: Option<String>) -> Result<(), String> {
        self.check()?;
        if depth > 32 {
            return Err("Phing import depth exceeds 32".into());
        }
        if self.active.contains(&path) {
            self.model
                .warnings
                .push(format!("Phing import cycle skipped: {}", path.display()));
            return Ok(());
        }
        if !self.visited.insert(path.clone()) {
            return Ok(());
        }
        self.active.insert(path.clone());
        let text = self.read(&path)?;
        self.siblings(&path)?;
        let doc = document(&text)?;
        let root = doc.root_element();
        if root.tag_name().name() != "project" {
            return Err(format!("{} is not a Phing <project>", path.display()));
        }
        let name = root
            .attribute("name")
            .map(str::to_string)
            .unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        // ProjectHandler::canonicalName lowercases and replaces non-word bytes.
        let own_alias = alias.or_else(|| {
            Some(
                name.bytes()
                    .map(|b| {
                        if b.is_ascii_alphanumeric() || b == b'_' {
                            b.to_ascii_lowercase() as char
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>(),
            )
        });
        if depth == 0 {
            self.model.project_name = name.clone();
            let base = self
                .model
                .overrides
                .get("project.basedir")
                .cloned()
                .or_else(|| {
                    expand(
                        root.attribute("basedir").unwrap_or("."),
                        &self.model.properties,
                    )
                })
                .ok_or("Dynamic Phing basedir is unresolved")?;
            self.model.basedir = path_in(&self.model.root, &path.parent().unwrap().join(base))?;
            for (key, value) in [
                (
                    "project.basedir",
                    self.model.basedir.to_string_lossy().into_owned(),
                ),
                ("phing.file", path.to_string_lossy().into_owned()),
                (
                    "phing.dir",
                    path.parent().unwrap().to_string_lossy().into_owned(),
                ),
                ("phing.project.name", name.clone()),
            ] {
                self.property(key.into(), Some(value), None, false);
            }
        }
        if let Some(alias) = &own_alias {
            self.property(
                format!("phing.file.{alias}"),
                Some(path.to_string_lossy().into_owned()),
                None,
                false,
            );
            self.property(
                format!("phing.dir.{alias}"),
                Some(path.parent().unwrap().to_string_lossy().into_owned()),
                None,
                false,
            );
        }
        // Phing delays imports until the importing project's own definitions
        // have been processed. Its local targets/properties therefore win.
        for node in root
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "property")
        {
            self.check()?;
            let override_ = node
                .attribute("override")
                .is_some_and(|v| matches!(v, "true" | "yes" | "1"));
            if let Some(file) = node.attribute("file") {
                if let Some(value) = expand(file, &self.model.properties) {
                    match path_in(&self.model.root, &self.model.basedir.join(value)) {
                        Ok(file) => self.properties_file(
                            &file,
                            node.attribute("prefix").unwrap_or(""),
                            override_,
                        )?,
                        Err(e) => self.model.warnings.push(e),
                    }
                } else {
                    self.model
                        .warnings
                        .push("Dynamic Phing properties file is not evaluated".into());
                }
                continue;
            }
            let Some(attr) = node.attribute_node("name") else {
                self.model
                    .warnings
                    .push("Environment/reference property tasks are not evaluated".into());
                continue;
            };
            let Some(name) = expand(attr.value(), &self.model.properties) else {
                self.model
                    .warnings
                    .push("Dynamic Phing property name is not indexed".into());
                continue;
            };
            let value = if let Some(value) = node.attribute("value") {
                expand(value, &self.model.properties)
            } else if let Some(value) = node.attribute("location") {
                expand(value, &self.model.properties)
                    .and_then(|v| path_in(&self.model.root, &self.model.basedir.join(v)).ok())
                    .map(|p| p.to_string_lossy().into_owned())
            } else {
                None
            };
            self.property(
                name,
                value,
                Some(Location {
                    path: path.clone(),
                    range: attribute_range(attr, &text)
                        .ok_or("Invalid Phing attribute source range")?,
                }),
                override_,
            );
        }
        if depth == 0 {
            self.model.default_target = root
                .attribute("default")
                .and_then(|v| expand(v, &self.model.properties));
        }
        let mut local = BTreeSet::new();
        for node in root
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "target")
        {
            self.check()?;
            let Some(attr) = node.attribute_node("name") else {
                return Err("Phing target name is missing".into());
            };
            let Some(name) = expand(attr.value(), &self.model.properties) else {
                self.model
                    .warnings
                    .push("Dynamic Phing target name is not indexed".into());
                continue;
            };
            if !local.insert(name.clone()) {
                return Err(format!(
                    "Duplicate Phing target {name} in {}",
                    path.display()
                ));
            }
            let depends = node
                .attribute("depends")
                .and_then(|v| expand(v, &self.model.properties))
                .map(|v| {
                    v.split(',')
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let target = Target {
                name: name.clone(),
                description: node.attribute("description").unwrap_or("").into(),
                depends,
                hidden: node.attribute("hidden") == Some("true"),
                location: Location {
                    path: path.clone(),
                    range: attribute_range(attr, &text)
                        .ok_or("Invalid Phing attribute source range")?,
                },
            };
            if self.model.targets.len() > 4096 {
                return Err("Phing project exceeds 4096 targets".into());
            }
            self.model
                .targets
                .entry(name.clone())
                .or_insert_with(|| target.clone());
            if depth > 0 {
                if let Some(prefix) = &own_alias {
                    let mut alias = target;
                    alias.name = format!("{prefix}.{name}");
                    self.model
                        .targets
                        .entry(alias.name.clone())
                        .or_insert(alias);
                }
            }
        }
        for node in root.descendants().filter(|n| {
            n.is_element() && n.tag_name().name() == "property" && n.parent() != Some(root)
        }) {
            if let Some(attr) = node.attribute_node("name") {
                if !attr.value().contains("${") {
                    self.dynamic.push(Property {
                        name: attr.value().into(),
                        value: None,
                        location: Some(Location {
                            path: path.clone(),
                            range: attribute_range(attr, &text)
                                .ok_or("Invalid Phing attribute source range")?,
                        }),
                    });
                }
            }
        }
        for node in root
            .children()
            .filter(|n| n.is_element() && matches!(n.tag_name().name(), "import" | "include"))
        {
            self.check()?;
            if node.tag_name().name() == "include" {
                self.model.warnings.push(
                    "Custom/Ant-style top-level include is not expanded; use a proven Phing import"
                        .into(),
                );
                continue;
            }
            if node.attribute("as").is_some() || node.attribute("prefixSeparator").is_some() {
                self.model.warnings.push(
                    "Version-dependent Phing import prefix attributes are not expanded".into(),
                );
                continue;
            }
            let Some(attr) = node.attribute_node("file") else {
                self.model
                    .warnings
                    .push("Phing fileset imports are not expanded".into());
                continue;
            };
            let Some(file) = expand(attr.value(), &self.model.properties) else {
                self.model
                    .warnings
                    .push("Dynamic Phing import path is not evaluated".into());
                continue;
            };
            let path = match path_in(&self.model.root, &self.model.basedir.join(file)) {
                Ok(p) => p,
                Err(e) => {
                    self.model.warnings.push(e);
                    continue;
                }
            };
            self.model.imports.push(Location {
                path: path.clone(),
                range: 0..0,
            });
            self.model
                .stamps
                .entry(path.clone())
                .or_insert_with(|| stamp(&path));
            if !path.is_file() && !self.overlays.contains_key(&path) {
                if node.attribute("optional") == Some("true") {
                    self.model.warnings.push(format!(
                        "Optional Phing import is missing: {}",
                        path.display()
                    ));
                    continue;
                }
                return Err(format!("Phing import is missing: {}", path.display()));
            }
            self.file(path, depth + 1, None)?;
        }
        self.active.remove(&path);
        Ok(())
    }
}
pub fn load(
    root: &Path,
    settings: &Settings,
    overlays: &Overlays,
    cancel: &CancellationToken,
) -> Result<BuildModel, String> {
    load_with_properties(root, settings, overlays, &Properties::new(), cancel)
}
pub fn load_with_properties(
    root: &Path,
    settings: &Settings,
    overlays: &Overlays,
    overrides: &Properties,
    cancel: &CancellationToken,
) -> Result<BuildModel, String> {
    cancel.check().map_err(|e| e.to_string())?;
    super::validate_properties(overrides)?;
    let root = canonical(root)?;
    // Editor overlays are keyed by the paths the editor uses; compare them in the
    // canonical spelling of the loaded files (symlinked or, on Windows, 8.3 short roots).
    let overlays: &Overlays = &overlays
        .iter()
        .map(|(path, text)| (rustphp_core::vfs::normalize_path(path), text.clone()))
        .collect();
    let entry = path_in(&root, Path::new(settings.build_file.trim()))?;
    let mut loader = Loader {
        model: BuildModel {
            root: root.clone(),
            entry: entry.clone(),
            script: PathBuf::new(),
            basedir: root.clone(),
            project_name: String::new(),
            default_target: None,
            targets: BTreeMap::new(),
            properties: BTreeMap::new(),
            imports: Vec::new(),
            warnings: Vec::new(),
            unsaved: false,
            enabled: false,
            overrides: overrides.clone(),
            sources: BTreeMap::new(),
            stamps: BTreeMap::new(),
            files: BTreeSet::new(),
        },
        overlays,
        cancel,
        active: BTreeSet::new(),
        visited: BTreeSet::new(),
        bytes: 0,
        dynamic: Vec::new(),
    };
    for (key, value) in overrides {
        loader.property(
            key.clone(),
            if value.contains("${") || value.contains("$$") {
                None
            } else {
                Some(value.clone())
            },
            None,
            false,
        );
    }
    let config = root.join(SETTINGS_FILE);
    loader.model.stamps.insert(config.clone(), stamp(&config));
    if overlays.contains_key(&config) {
        loader.model.unsaved = true;
    }
    let composer = root.join("composer.json");
    loader
        .model
        .stamps
        .insert(composer.clone(), stamp(&composer));
    let json = if composer.is_file() || overlays.contains_key(&composer) {
        serde_json::from_str::<serde_json::Value>(&loader.read(&composer)?)
            .map_err(|e| e.to_string())?
    } else {
        serde_json::Value::Null
    };
    loader.model.script = if settings.script.trim().is_empty() {
        let vendor = json
            .pointer("/config/vendor-dir")
            .map(|v| v.as_str().ok_or("Composer vendor-dir must be static text"))
            .transpose()?
            .unwrap_or("vendor");
        let default = format!("{vendor}/bin");
        let bin = json
            .pointer("/config/bin-dir")
            .map(|v| v.as_str().ok_or("Composer bin-dir must be static text"))
            .transpose()?
            .unwrap_or(&default);
        if bin.contains(['$', '%']) {
            return Err("Dynamic Composer bin-dir is unsupported".into());
        }
        let candidate = path_in(&root, &Path::new(bin).join("phing"))?;
        [
            candidate,
            root.join("phing.phar"),
            root.join("phing-latest.phar"),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| root.join(bin).join("phing"))
    } else {
        root.join(settings.script.trim())
    };
    loader.model.enabled = loader.model.script.is_file()
        || root.join(SETTINGS_FILE).is_file()
        || settings != &Settings::default()
        || ["require", "require-dev"].iter().any(|section| {
            json.get(section)
                .and_then(|v| v.get("phing/phing"))
                .is_some()
        });
    loader
        .model
        .stamps
        .insert(loader.model.script.clone(), stamp(&loader.model.script));
    if !loader.model.script.is_file() {
        loader.model.warnings.push(
            "Phing PHP script / PHAR was not found; configure PHP › Phing before running".into(),
        );
    }
    loader.file(entry, 0, None)?;
    for property in loader.dynamic {
        loader
            .model
            .properties
            .entry(property.name.clone())
            .or_insert(property);
    }
    if loader.model.properties.len() > 4096 {
        return Err("Phing project exceeds 4096 properties".into());
    }
    if loader.model.properties.values().any(|p| p.value.is_none()) {
        loader
            .model
            .warnings
            .push("Task-generated, environment and unresolved property values stay unknown".into());
    }
    if loader
        .model
        .stamps
        .iter()
        .any(|(p, expected)| stamp(p) != *expected)
    {
        return Err("Phing source graph changed during discovery; refresh".into());
    }
    Ok(loader.model)
}
fn attribute_range(attr: roxmltree::Attribute<'_, '_>, source: &str) -> Option<Range<usize>> {
    let range = attr.range();
    let raw = source.get(range.clone())?;
    let eq = raw.find('=')?;
    let tail = raw[eq + 1..].trim_start();
    let quote = tail.chars().next()?;
    if !matches!(quote, '\'' | '"') || !tail.ends_with(quote) {
        return None;
    }
    let start = range.end - tail.len() + 1;
    Some(start..range.end - 1)
}
fn xml_map(raw: &str, start: usize) -> Option<(String, Vec<usize>)> {
    let mut value = String::new();
    let mut map = vec![start];
    let mut at = 0;
    while at < raw.len() {
        let ch = raw[at..].chars().next()?;
        if ch == '&' {
            let end = raw[at..].find(';')? + at;
            let entity = &raw[at + 1..end];
            let ch = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                v if v.starts_with("#x") => char::from_u32(u32::from_str_radix(&v[2..], 16).ok()?)?,
                v if v.starts_with('#') => char::from_u32(v[1..].parse().ok()?)?,
                _ => return None,
            };
            value.push(ch);
            for _ in 0..ch.len_utf8() {
                map.push(start + end + 1);
            }
            at = end + 1;
        } else {
            value.push(ch);
            for n in 1..=ch.len_utf8() {
                map.push(start + at + n);
            }
            at += ch.len_utf8();
        }
    }
    Some((value, map))
}
fn xml_encode(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn relative(base: &Path, path: &Path) -> PathBuf {
    let base: Vec<_> = base.components().collect();
    let path: Vec<_> = path.components().collect();
    let common = base.iter().zip(&path).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..base.len() {
        out.push("..");
    }
    for component in &path[common..] {
        out.push(component.as_os_str());
    }
    out
}
fn reference_part(
    kind: ReferenceKind,
    value: &str,
    map: &[usize],
    caret: usize,
    start: usize,
    end: usize,
) -> Option<Reference> {
    let decoded = map.iter().rposition(|p| *p == caret)?;
    if decoded < start || decoded > end || !value.is_char_boundary(decoded) {
        return None;
    }
    Some(Reference {
        kind,
        range: map[start]..caret,
        prefix: value.get(start..decoded)?.into(),
        value: value.get(start..end)?.into(),
    })
}
fn property_reference(value: &str, map: &[usize], caret: usize) -> Option<Reference> {
    let mut at = 0;
    while let Some(found) = value[at..].find("${") {
        let start = at + found + 2;
        let end = value[start..].find('}').map_or(value.len(), |i| start + i);
        if let Some(reference) =
            reference_part(ReferenceKind::Property, value, map, caret, start, end)
        {
            return Some(reference);
        }
        if end == value.len() {
            break;
        }
        at = end + 1;
    }
    None
}
impl BuildModel {
    pub fn contains(&self, path: &Path) -> bool {
        path_in(&self.root, path)
            .ok()
            .is_some_and(|p| self.sources.contains_key(&p))
    }
    pub fn is_stale(&self) -> bool {
        self.stamps
            .iter()
            .any(|(p, expected)| stamp(p) != *expected)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.unsaved {
            return Err(
                "Save Phing build/configuration/property inputs and refresh before running".into(),
            );
        }
        if self
            .stamps
            .iter()
            .any(|(p, expected)| stamp(p) != *expected)
        {
            return Err("Phing snapshot is stale; refresh before running".into());
        }
        Ok(())
    }
    /// Contexts are issued only for text identical to the captured graph; the UI
    /// refreshes its background snapshot when any captured overlay changes.
    pub fn reference(&self, path: &Path, text: &str, caret: usize) -> Option<Reference> {
        if caret > text.len() || !text.is_char_boundary(caret) {
            return None;
        }
        let path = path_in(&self.root, path).ok()?;
        if self.sources.get(&path)?.as_str() != text {
            return None;
        }
        let doc = document(text).ok()?;
        for node in doc.descendants() {
            if node.is_element() {
                if node
                    .ancestors()
                    .skip(1)
                    .any(|n| n.is_element() && n.tag_name().name() == "phing")
                {
                    continue;
                }
                for attr in node.attributes() {
                    let range = attribute_range(attr, text)?;
                    if caret < range.start || caret > range.end {
                        continue;
                    }
                    let (value, map) = xml_map(text.get(range.clone())?, range.start)?;
                    if value != attr.value() {
                        return None;
                    }
                    if let Some(reference) = property_reference(&value, &map, caret) {
                        return Some(reference);
                    }
                    let tag = node.tag_name().name();
                    let key = attr.name();
                    if tag == "project" && (node != doc.root_element() || path != self.entry) {
                        continue;
                    }
                    if tag == "target" && node.parent() != Some(doc.root_element()) {
                        continue;
                    }
                    let kind = match (tag, key) {
                        ("project", "default")
                        | ("target", "depends")
                        | ("phingcall", "target") => ReferenceKind::Target,
                        ("target", "if" | "unless") => ReferenceKind::Property,
                        ("import", "file") => ReferenceKind::File,
                        _ => continue,
                    };
                    if tag == "target" && key == "depends" {
                        let mut start = 0;
                        for part in value.split(',') {
                            let lead = part.len() - part.trim_start().len();
                            let end = start + part.trim_end().len();
                            if let Some(reference) =
                                reference_part(kind.clone(), &value, &map, caret, start + lead, end)
                            {
                                return Some(reference);
                            }
                            start += part.len() + 1;
                        }
                    } else {
                        return reference_part(kind, &value, &map, caret, 0, value.len());
                    }
                }
            } else if node.is_text() {
                if !node
                    .parent()
                    .is_some_and(|n| n.is_element() && n.tag_name().name() == "echo")
                {
                    continue;
                }
                let range = node.range();
                if caret < range.start || caret > range.end {
                    continue;
                }
                let raw = text.get(range.clone())?;
                if raw.contains('<') {
                    continue;
                }
                let (value, map) = xml_map(raw, range.start)?;
                if let Some(reference) = property_reference(&value, &map, caret) {
                    return Some(reference);
                }
            }
        }
        None
    }
    pub fn candidates(&self, reference: &Reference) -> Vec<Candidate> {
        let mut out = Vec::new();
        match reference.kind {
            ReferenceKind::Target => {
                for target in self.targets.values() {
                    if target.name.starts_with(&reference.prefix) {
                        out.push(Candidate {
                            label: target.name.clone(),
                            insert: xml_encode(&target.name),
                            detail: target.description.clone(),
                        });
                    }
                }
            }
            ReferenceKind::Property => {
                for property in self.properties.values() {
                    if property.name.starts_with(&reference.prefix) {
                        out.push(Candidate {
                            label: property.name.clone(),
                            insert: xml_encode(&property.name),
                            detail: if property.value.is_some() {
                                "Phing property".into()
                            } else {
                                "Runtime property (value unknown)".into()
                            },
                        });
                    }
                }
            }
            ReferenceKind::File => {
                let prefix = expand(&reference.prefix, &self.properties)
                    .unwrap_or_else(|| reference.prefix.clone());
                for path in &self.files {
                    let path = relative(&self.basedir, path).to_string_lossy().into_owned();
                    if path.starts_with(&prefix) {
                        out.push(Candidate {
                            label: path.clone(),
                            insert: xml_encode(&path),
                            detail: "Phing import file".into(),
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| a.label.cmp(&b.label));
        out.truncate(512);
        out
    }
    pub fn declaration(&self, reference: &Reference) -> Option<Location> {
        match reference.kind {
            ReferenceKind::Target => self
                .targets
                .get(&reference.value)
                .map(|t| t.location.clone()),
            ReferenceKind::Property => self
                .properties
                .get(&reference.value)
                .and_then(|p| p.location.clone()),
            ReferenceKind::File => {
                let value = expand(&reference.value, &self.properties)?;
                let path = path_in(&self.root, &self.basedir.join(value)).ok()?;
                (self.sources.contains_key(&path)).then_some(Location { path, range: 0..0 })
            }
        }
    }
}
