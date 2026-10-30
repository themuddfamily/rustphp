//! Opt-in, evidence-only project-wide Composer usage inspection. No project
//! code is executed. Missing, unstable or bounded-out inventories yield None,
//! never a successful empty usage set that could label dependencies unused.
use super::{is_platform, object_span};
use crate::inspections::{infrastructure::Policy, Problem};
use rustphp_core::{CancellationToken, Diagnostic, Severity, TextRange, TextSize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

pub const ID: &str = "ComposerUnusedDependencyInspection";
fn platform(name: &str) -> bool {
    is_platform(name) || name.starts_with("php-")
}
const MAX_FILES: usize = 12_000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_FILE: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Package {
    name: String,
    prefixes: Vec<String>,
    require: Vec<String>,
    aliases: Vec<String>,
    implicit: bool,
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub root: PathBuf,
    pub manifest: String,
    texts: Vec<String>,
    packages: Vec<Package>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    directory: bool,
    #[cfg(unix)]
    identity: (u64, u64),
}
fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || (!meta.is_file() && !meta.is_dir()) {
        return None;
    }
    Some(Stamp {
        len: meta.len(),
        modified: meta.modified().ok()?,
        directory: meta.is_dir(),
        #[cfg(unix)]
        identity: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        },
    })
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct LinkStamp {
    len: u64,
    modified: SystemTime,
    payload: PathBuf,
    resolved: PathBuf,
    target: Stamp,
    #[cfg(unix)]
    identity: (u64, u64),
}
fn link_stamp(path: &Path, root: &Path) -> Option<LinkStamp> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_symlink() {
        return None;
    }
    let payload = std::fs::read_link(path).ok()?;
    let resolved = path.canonicalize().ok()?;
    if !resolved.starts_with(root) {
        return None;
    }
    let target = stamp(&resolved)?;
    Some(LinkStamp {
        len: meta.len(),
        modified: meta.modified().ok()?,
        payload,
        resolved,
        target,
        #[cfg(unix)]
        identity: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        },
    })
}

fn names(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_object)
        .map(|o| o.keys().map(|s| s.to_ascii_lowercase()).collect())
        .unwrap_or_default()
}
pub fn is_usage_path(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        matches!(
            s.to_ascii_lowercase().as_str(),
            "php"
                | "inc"
                | "phtml"
                | "json"
                | "yaml"
                | "yml"
                | "xml"
                | "neon"
                | "ini"
                | "env"
                | "toml"
                | "dist"
                | "conf"
                | "config"
                | "twig"
                | "latte"
                | "html"
        )
    }) || path
        .file_name()
        .is_some_and(|s| s.to_string_lossy().starts_with(".env"))
}
struct Reader<'a> {
    token: &'a CancellationToken,
    began: Instant,
    bytes: usize,
    stamps: BTreeMap<PathBuf, Option<Stamp>>,
}
impl Reader<'_> {
    fn active(&self) -> Option<()> {
        (!self.token.is_cancelled() && self.began.elapsed() < Duration::from_secs(5)).then_some(())
    }
    fn read(&mut self, path: &Path, overlays: &BTreeMap<PathBuf, String>) -> Option<String> {
        self.active()?;
        let before = stamp(path);
        if before.as_ref().is_some_and(|stamp| stamp.directory) {
            return None;
        }
        let text = match overlays.get(path) {
            Some(text) => {
                if text.len() > MAX_FILE {
                    return None;
                }
                text.clone()
            }
            None => {
                if before.as_ref()?.len > MAX_FILE as u64 {
                    return None;
                }
                let mut text = String::new();
                std::fs::File::open(path)
                    .ok()?
                    .take((MAX_FILE + 1) as u64)
                    .read_to_string(&mut text)
                    .ok()?;
                text
            }
        };
        self.bytes += text.len();
        if text.len() > MAX_FILE || self.bytes > MAX_BYTES || before != stamp(path) {
            return None;
        }
        self.stamps.insert(path.to_path_buf(), before);
        Some(text)
    }
}

/// Captures root manifest, installed package metadata and project PHP/config
/// bytes, including new/modified open editors. Only call this on a worker.
pub fn snapshot(
    root: &Path,
    overlays: &BTreeMap<PathBuf, String>,
    token: &CancellationToken,
) -> Option<Snapshot> {
    let mut reader = Reader {
        token,
        began: Instant::now(),
        bytes: 0,
        stamps: BTreeMap::new(),
    };
    let manifest_path = root.join("composer.json");
    let manifest = reader.read(&manifest_path, overlays)?;
    let json: Value = serde_json::from_str(&manifest).ok()?;
    if !json.is_object() {
        return None;
    }
    for key in ["require", "require-dev"] {
        if json.get(key).is_some_and(|v| {
            !v.is_object()
                || v.as_object()
                    .is_some_and(|o| o.values().any(|value| !value.is_string()))
        }) {
            return None;
        }
    }
    let vendor = json
        .pointer("/config/vendor-dir")
        .and_then(Value::as_str)
        .map(|p| root.join(p))
        .unwrap_or_else(|| root.join("vendor"));
    let installed_text = reader.read(&vendor.join("composer/installed.json"), overlays)?;
    let installed: Value = serde_json::from_str(&installed_text).ok()?;
    let installed = installed
        .as_array()
        .or_else(|| installed.get("packages").and_then(Value::as_array))?;
    if installed.len() > 4096 {
        return None;
    }
    let mut install_paths = Vec::new();
    let mut installed_versions = BTreeMap::new();
    let mut packages = Vec::new();
    for entry in installed {
        reader.active()?;
        let name = entry.get("name")?.as_str()?.to_ascii_lowercase();
        if name.split('/').count() != 2
            || name.split('/').any(|part| {
                part.is_empty()
                    || matches!(part, "." | "..")
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
            })
        {
            return None;
        }
        if entry.get("type").and_then(Value::as_str) != Some("metapackage") {
            let install = entry
                .get("install-path")
                .and_then(Value::as_str)
                .map(|p| vendor.join("composer").join(p))
                .unwrap_or_else(|| vendor.join(&name));
            if !install.is_dir() {
                return None;
            }
            install_paths.push(install);
        }

        installed_versions.insert(name.clone(), entry.get("version")?.as_str()?.to_string());
        for key in ["require", "provide", "replace"] {
            if entry.get(key).is_some_and(|v| {
                !v.is_object()
                    || v.as_object()
                        .is_some_and(|o| o.values().any(|value| !value.is_string()))
            }) {
                return None;
            }
        }
        let mut prefixes = Vec::new();
        for kind in ["psr-4", "psr-0"] {
            if let Some(map) = entry.get("autoload").and_then(|a| a.get(kind)) {
                for prefix in map.as_object()?.keys() {
                    prefixes.push(prefix.to_ascii_lowercase());
                }
            }
        }
        let extra = entry
            .get("extra")
            .and_then(Value::as_object)
            .is_some_and(|o| !o.is_empty());
        let files = entry
            .pointer("/autoload/files")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let classmap = entry
            .pointer("/autoload/classmap")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let binary = entry.get("bin").is_some_and(|v| {
            v.as_str().is_some_and(|s| !s.is_empty()) || v.as_array().is_some_and(|a| !a.is_empty())
        });
        let implicit = extra
            || files
            || classmap
            || binary
            || prefixes.is_empty()
            || prefixes.iter().any(String::is_empty)
            || entry
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| matches!(t, "composer-plugin" | "metapackage"));
        let mut aliases = names(entry.get("provide"));
        aliases.extend(names(entry.get("replace")));
        packages.push(Package {
            name,
            prefixes,
            require: names(entry.get("require")),
            aliases,
            implicit,
        });
    }
    let covers = |name: &str| {
        platform(name)
            || packages
                .iter()
                .any(|p| p.name == name || p.aliases.iter().any(|a| a == name))
    };
    // Production-only installs and partially installed dependency graphs cannot
    // establish project-wide negative evidence, including for require-dev.
    for name in names(json.get("require"))
        .into_iter()
        .chain(names(json.get("require-dev")))
        .chain(packages.iter().flat_map(|p| p.require.clone()))
    {
        if !covers(&name) {
            return None;
        }
    }
    let lock = reader.read(&root.join("composer.lock"), overlays)?;
    let lock: Value = serde_json::from_str(&lock).ok()?;
    let mut locked = BTreeSet::new();
    for key in ["packages", "packages-dev"] {
        for package in lock.get(key)?.as_array()? {
            let name = package.get("name")?.as_str()?.to_ascii_lowercase();
            if installed_versions.get(&name).map(String::as_str)
                != package.get("version").and_then(Value::as_str)
            {
                return None;
            }
            locked.insert(name);
        }
    }
    if packages.iter().any(|p| !locked.contains(&p.name))
        || locked
            .iter()
            .any(|name| !packages.iter().any(|p| &p.name == name))
    {
        return None;
    }
    let canonical_root = root.canonicalize().ok()?;
    let canonical_vendor = vendor.canonicalize().ok()?;
    let logical_vendor = vendor
        .strip_prefix(root)
        .ok()
        .map(|relative| canonical_root.join(relative));
    let canonical_manifest = manifest_path.canonicalize().ok()?;
    let mut links = BTreeMap::new();
    let mut paths = BTreeSet::new();
    let mut php_paths = BTreeSet::new();
    let mut directories = vec![canonical_root.clone()];
    let mut seen_directories = BTreeSet::new();
    let mut visited = 0;
    while let Some(directory) = directories.pop() {
        reader.active()?;
        if !seen_directories.insert(directory.clone()) {
            continue;
        }
        reader
            .stamps
            .insert(directory.clone(), Some(stamp(&directory)?));
        for entry in std::fs::read_dir(&directory).ok()? {
            reader.active()?;
            visited += 1;
            if visited > MAX_FILES {
                return None;
            }
            let path = entry.ok()?.path();
            if path == canonical_vendor
                || logical_vendor.as_deref() == Some(path.as_path())
                || path.file_name().is_some_and(|n| {
                    matches!(n.to_str(), Some(".git" | ".rustphp" | "node_modules"))
                })
            {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).ok()?;
            let target = if meta.file_type().is_symlink() {
                let captured = link_stamp(&path, &canonical_root)?;
                let resolved = captured.resolved.clone();
                // Do not turn excluded library/metadata trees into project use
                // evidence through another spelling of their paths.
                if resolved
                    .strip_prefix(&canonical_root)
                    .ok()?
                    .components()
                    .any(|c| {
                        matches!(
                            c.as_os_str().to_str(),
                            Some(".git" | ".rustphp" | "node_modules")
                        )
                    })
                {
                    return None;
                }
                if link_stamp(&path, &canonical_root).as_ref() != Some(&captured) {
                    return None;
                }
                links.insert(path.clone(), captured);
                if let Ok(relative) = resolved.strip_prefix(&canonical_vendor) {
                    // A published asset/bootstrap link is positive evidence of
                    // its installed package, not a reason to scan library code
                    // as project source or suppress unrelated package findings.
                    let parts: Vec<_> = relative
                        .components()
                        .take(2)
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    let owner = (parts.len() == 2).then(|| parts.join("/").to_ascii_lowercase());
                    if let Some(package) = packages
                        .iter_mut()
                        .find(|p| Some(&p.name) == owner.as_ref())
                    {
                        package.implicit = true;
                    } else {
                        for package in &mut packages {
                            package.implicit = true;
                        }
                    }
                    continue;
                }
                resolved
            } else {
                path.clone()
            };
            let metadata = std::fs::metadata(&target).ok()?;
            if metadata.is_dir() {
                directories.push(target);
            } else if !metadata.is_file() {
                return None;
            } else if (is_usage_path(&path) || is_usage_path(&target))
                && target != canonical_manifest
            {
                if rustphp_syntax::php::is_php_file(&path.to_string_lossy())
                    || rustphp_syntax::php::is_php_file(&target.to_string_lossy())
                {
                    php_paths.insert(target.clone());
                }
                paths.insert(target);
            }
        }
    }
    // Canonicalize overlays too: editing a source through an internal directory
    // alias must replace its disk text. Conflicting alias editors are incomplete
    // evidence, never an arbitrary last-writer choice.
    let mut source_overlays = BTreeMap::new();
    let mut overlay_bytes = 0;
    for (path, text) in overlays.iter().filter(|(path, _)| {
        path.starts_with(root) && !path.starts_with(&vendor) && **path != manifest_path
    }) {
        reader.active()?;
        overlay_bytes += text.len();
        if text.len() > MAX_FILE || overlay_bytes > MAX_BYTES || source_overlays.len() >= MAX_FILES
        {
            return None;
        }
        let target = match path.canonicalize() {
            Ok(target) => target,
            Err(_) => {
                if path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return None;
                }
                // New files below an existing linked directory remain supported.
                let mut ancestor = path.parent()?;
                while !ancestor.exists() {
                    ancestor = ancestor.parent()?;
                }
                ancestor
                    .canonicalize()
                    .ok()?
                    .join(path.strip_prefix(ancestor).ok()?)
            }
        };
        if !target.starts_with(&canonical_root) || target.starts_with(&canonical_vendor) {
            return None;
        }
        if !is_usage_path(path) && !paths.contains(&target) {
            continue;
        }
        if target == canonical_manifest && text != &manifest {
            return None;
        }

        if let Some(previous) = source_overlays.insert(target.clone(), text.clone()) {
            if previous != *text {
                return None;
            }
        }
        if rustphp_syntax::php::is_php_file(&path.to_string_lossy()) {
            php_paths.insert(target.clone());
        }
        if target != canonical_manifest {
            paths.insert(target);
        }
    }
    if paths.len() > MAX_FILES {
        return None;
    }
    let mut texts = Vec::new();
    for path in paths {
        let text = reader.read(&path, &source_overlays)?;
        if php_paths.contains(&path) && !rustphp_syntax::php::parse(&text).ok() {
            return None;
        }
        texts.push(text);
    }
    // Manifest strings outside dependency declarations (scripts, framework
    // registration, config) are usage evidence too; require keys themselves are not.
    for key in ["scripts", "extra", "config", "autoload", "autoload-dev"] {
        if let Some(value) = json.get(key) {
            texts.push(value.to_string());
        }
    }
    reader.active()?;
    if root.canonicalize().ok().as_ref() != Some(&canonical_root)
        || vendor.canonicalize().ok().as_ref() != Some(&canonical_vendor)
    {
        return None;
    }
    if links
        .iter()
        .any(|(path, before)| link_stamp(path, &canonical_root).as_ref() != Some(before))
    {
        return None;
    }
    if install_paths.iter().any(|path| !path.is_dir()) {
        return None;
    }
    if reader
        .stamps
        .iter()
        .any(|(path, before)| *before != stamp(path))
    {
        return None;
    }
    Some(Snapshot {
        root: root.to_path_buf(),
        manifest,
        texts,
        packages,
    })
}

/// Runs only for an explicit enabled profile entry (never default-on).
pub fn enabled(policy: Option<&Policy>, root: &Path) -> bool {
    policy.is_some_and(|p| {
        p.rule(ID).is_some_and(|r| r.enabled)
            && p.enabled(&root.join("composer.json"), ID)
            && p.level(&root.join("composer.json"))
                == rustphp_settings::inspection_profiles::HighlightingLevel::All
    })
}

pub fn inspect(snapshot: &Snapshot, token: &CancellationToken) -> Option<Vec<Problem>> {
    let began = Instant::now();
    let active =
        || (!token.is_cancelled() && began.elapsed() < Duration::from_secs(5)).then_some(());
    let mut words = BTreeSet::new();
    for text in &snapshot.texts {
        active()?;
        let normalized = text
            .split('\\')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\\")
            .to_ascii_lowercase();
        for word in normalized
            .split(|c: char| !(c.is_alphanumeric() || matches!(c, '\\' | '_' | '/' | '-')))
        {
            let word = word.trim_matches(['\\', '/']);
            if !word.is_empty() {
                words.insert(word.to_string());
            }
            if words.len() > 250_000 {
                return None;
            }
        }
    }
    let mut used: HashSet<usize> = snapshot
        .packages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.implicit)
        .map(|(i, _)| i)
        .collect();
    let mut providers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut prefix_count = 0;
    for (i, package) in snapshot.packages.iter().enumerate() {
        active()?;
        providers.entry(&package.name).or_default().push(i);
        for alias in &package.aliases {
            providers.entry(alias).or_default().push(i);
        }
        if words.contains(&package.name)
            || package.aliases.iter().any(|alias| words.contains(alias))
        {
            used.insert(i);
        }
        for prefix in &package.prefixes {
            prefix_count += 1;
            if prefix_count > 16_384 {
                return None;
            }
            let prefix = prefix.trim_matches('\\');
            let found = words
                .range(prefix.to_string()..)
                .next()
                .is_some_and(|word| {
                    word == prefix
                        || word.strip_prefix(prefix).is_some_and(|rest| {
                            prefix.ends_with('_') || rest.starts_with(['\\', '_'])
                        })
                });
            // `use Acme as A` and group imports conservatively keep all
            // namespaces below Acme even when only aliases occur at call sites.
            let parent = prefix
                .match_indices('\\')
                .any(|(at, _)| words.contains(&prefix[..at]));
            if found || parent {
                used.insert(i);
            }
        }
    }
    let mut queue: std::collections::VecDeque<_> = used.iter().copied().collect();
    let mut edges = 0;
    while let Some(i) = queue.pop_front() {
        active()?;
        for dependency in &snapshot.packages[i].require {
            edges += 1;
            if edges > 65_536 {
                return None;
            }
            for &j in providers.get(dependency.as_str()).into_iter().flatten() {
                if used.insert(j) {
                    queue.push_back(j);
                }
            }
        }
    }
    let json: Value = serde_json::from_str(&snapshot.manifest).ok()?;
    let mut out = Vec::new();
    for section in ["require", "require-dev"] {
        let Some((start, end)) = object_span(&snapshot.manifest, section) else {
            continue;
        };
        for name in names(json.get(section)) {
            if platform(&name) {
                continue;
            }
            let owners: Vec<_> = snapshot
                .packages
                .iter()
                .enumerate()
                .filter(|(_, p)| p.name == name || p.aliases.contains(&name))
                .map(|(i, _)| i)
                .collect();
            if owners.is_empty() || owners.iter().any(|i| used.contains(i)) {
                continue;
            }
            let offset = snapshot.manifest[start..end]
                .to_ascii_lowercase()
                .find(&format!("\"{name}\""))?
                + start;
            out.push(Problem { diagnostic: Diagnostic::new(TextRange::at(TextSize::from(offset as u32), TextSize::from((name.len() + 2) as u32)), Severity::WeakWarning, ID, format!("No statically found usages of '{name}' in the complete project snapshot; dynamic or framework usage may still require this dependency")), fixes: Vec::new() });
        }
    }
    token.check().ok()?;
    Some(out)
}

/// Native batch/CLI adapter; inventory failure suppresses this inspection only.
pub fn project_problems(
    root: &Path,
    overlays: &BTreeMap<PathBuf, String>,
    policy: Option<&Policy>,
    token: &CancellationToken,
) -> Option<(String, Vec<Problem>)> {
    if !enabled(policy, root) {
        return None;
    }
    let snapshot = snapshot(root, overlays, token)?;
    let mut problems = inspect(&snapshot, token)?;
    if let Some(policy) = policy {
        policy.apply(&root.join("composer.json"), &mut problems);
    }
    Some((snapshot.manifest, problems))
}

#[cfg(test)]
#[path = "composer_unused_tests.rs"]
mod tests;
