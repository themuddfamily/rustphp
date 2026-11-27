//! Authoritative, index-independent input for project-unused declarations.
//!
//! `.rustphp/unused-code.json` (all fields optional except the reviewed
//! closed-world contract):
//! ```json
//! {"version":1,"closed_world":true,"entries":["App\\main"],
//!  "externally_exposed":["App\\Controller\\*"],
//!  "external_exposure":{"reviewed":true,
//!    "files":{"templates/**":["App\\ViewModel\\*"]}}}
//! ```
//! Default policy preserves public API. Closed-world mode requires explicitly
//! supplied entry/exposure arrays and a reviewed contract. A dynamic external
//! file additionally needs a matching reviewed exposure entry. Nonempty API
//! patterns must resolve to captured declarations; an explicit `[]` asserts
//! reviewed data/scalar-only use with no additional PHP API exposure.
//! Raw external PHP/eval/unbounded includes are unavailable
//! regardless of `reviewed`. This never executes config or uses an index subset
//! as evidence of absence. Excluded project sources withhold authority; Composer
//! dependency roots remain inventoried with dependency provenance. Configured
//! PHP project/Composer include directories are captured read-only libraries;
//! inside-scope project ownership remains unchanged. Lookup directories retain
//! declared order but are candidate sets, not observed runtime search priority.
//! The project root is appended only as a possible project-CWD candidate.
//! Local php.ini/.user.ini literal absolute paths contribute library candidates;
//! active interpreter configuration and runtime CWD remain unproven. Native,
//! TAR and ZIP Phar libraries are frozen from captured bytes, with Dependency
//! provenance and canonical phar:// entry paths. Arbitrary/nested archives are
//! unavailable. Loader stubs and serialized metadata are never executed.
use rustphp_core::vfs::PlainCanonicalize as _;
#[path = "project_unused_capture_archive.rs"]
mod archive;
#[path = "project_unused_capture_include_paths.rs"]
mod include_paths;
#[path = "project_unused_capture_ini.rs"]
mod ini;
use super::project_unused::{Authority, EntryPolicy, Limits, Origin, Snapshot, SourceFile, ID};
use crate::inspections::infrastructure::Policy;
use rustphp_core::CancellationToken;
use rustphp_project::ProjectScope;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
pub const SETTINGS_FILE: &str = ".rustphp/unused-code.json";
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureErrorKind {
    Configuration,
    Incomplete,
    ExcludedSource,
    Symlink,
    InvalidSource,
    DynamicExternalReferences,
    Budget,
    Cancelled,
    Stale,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureError {
    pub kind: CaptureErrorKind,
    pub path: Option<PathBuf>,
    pub message: String,
}
impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(p) = &self.path {
            write!(f, "{}: {}", p.display(), self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}
impl std::error::Error for CaptureError {}
fn error(
    kind: CaptureErrorKind,
    path: Option<PathBuf>,
    message: impl Into<String>,
) -> CaptureError {
    CaptureError {
        kind,
        path,
        message: message.into(),
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileStamp {
    pub length: u64,
    pub modified: SystemTime,
    pub kind: u8,
    pub permissions: u32,
    pub identity: Option<(u64, u64)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Baseline {
    pub path: PathBuf,
    pub stamp: Option<FileStamp>,
    pub directory_entries: Option<Vec<PathBuf>>,
    pub link_target: Option<PathBuf>,
    pub resolved_link: Option<PathBuf>,
    disk_bytes: Option<Arc<[u8]>>,
}
#[derive(Clone, Debug)]
pub struct Capture {
    pub snapshot: Snapshot,
    pub texts: BTreeMap<PathBuf, Arc<str>>,
    pub baselines: Vec<Baseline>,
    scope: ProjectScope,
    overlays: BTreeMap<PathBuf, Arc<str>>,
}
fn check(token: &CancellationToken) -> Result<(), CaptureError> {
    token.check().map_err(|_| {
        error(
            CaptureErrorKind::Cancelled,
            None,
            "Project-unused capture cancelled",
        )
    })
}
fn stamp(path: &Path) -> Result<Option<FileStamp>, CaptureError> {
    let m = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(error(
                CaptureErrorKind::Incomplete,
                Some(path.into()),
                format!("Cannot inspect source metadata: {e}"),
            ))
        }
    };
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino()))
    };
    #[cfg(not(unix))]
    let identity = None;
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode()
    };
    #[cfg(not(unix))]
    let permissions = u32::from(m.permissions().readonly());
    Ok(Some(FileStamp {
        permissions,
        length: m.len(),
        modified: m.modified().map_err(|e| {
            error(
                CaptureErrorKind::Incomplete,
                Some(path.into()),
                e.to_string(),
            )
        })?,
        kind: if m.file_type().is_symlink() {
            2
        } else if m.is_dir() {
            1
        } else if m.is_file() {
            0
        } else {
            3
        },
        identity,
    }))
}
fn directory(
    path: &Path,
    token: &CancellationToken,
    limit: usize,
) -> Result<Vec<PathBuf>, CaptureError> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|e| {
        error(
            CaptureErrorKind::Incomplete,
            Some(path.into()),
            format!("Cannot enumerate source directory: {e}"),
        )
    })? {
        check(token)?;
        paths.push(
            entry
                .map_err(|e| {
                    error(
                        CaptureErrorKind::Incomplete,
                        Some(path.into()),
                        format!("Directory entry is unreadable: {e}"),
                    )
                })?
                .path(),
        );
        if paths.len() > limit {
            return Err(error(
                CaptureErrorKind::Budget,
                Some(path.into()),
                "Source directory entry budget exceeded",
            ));
        }
    }
    paths.sort();
    Ok(paths)
}
fn absolute(root: &Path, path: &Path) -> Result<PathBuf, CaptureError> {
    let path = root.join(path);
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => {
                if !out.pop() {
                    return Err(error(
                        CaptureErrorKind::Configuration,
                        Some(path.clone()),
                        "Path escapes filesystem root",
                    ));
                }
            }
            std::path::Component::CurDir => {}
            _ => out.push(c.as_os_str()),
        }
    }
    Ok(out)
}
fn names(value: Option<&Value>, path: &Path, field: &str) -> Result<Vec<String>, CaptureError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or_else(|| {
        error(
            CaptureErrorKind::Configuration,
            Some(path.into()),
            format!("{field} must be an array of API names/patterns"),
        )
    })?;
    if array.len() > 4096 {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(path.into()),
            format!("{field} exceeds 4096 patterns"),
        ));
    }
    array
        .iter()
        .map(|v| {
            let s = v.as_str().ok_or_else(|| {
                error(
                    CaptureErrorKind::Configuration,
                    Some(path.into()),
                    format!("{field} requires literal strings"),
                )
            })?;
            if s.is_empty()
                || s.len() > 1024
                || !s
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\' | ':' | '$' | '*'))
                || s.contains('*') && (s.matches('*').count() != 1 || !s.ends_with('*'))
            {
                return Err(error(
                    CaptureErrorKind::Configuration,
                    Some(path.into()),
                    format!("Invalid API pattern in {field}: {s}"),
                ));
            }
            Ok(s.trim_start_matches('\\').into())
        })
        .collect()
}
struct Contract {
    policy: EntryPolicy,
    reviewed: bool,
    files: BTreeMap<String, Vec<String>>,
}
fn contract(text: Option<&str>, path: &Path) -> Result<Contract, CaptureError> {
    let value = match text {
        Some(t) => serde_json::from_str::<Value>(t).map_err(|e| {
            error(
                CaptureErrorKind::Configuration,
                Some(path.into()),
                e.to_string(),
            )
        })?,
        None => Value::Object(Default::default()),
    };
    let object = value.as_object().ok_or_else(|| {
        error(
            CaptureErrorKind::Configuration,
            Some(path.into()),
            "Unused-code settings must be a JSON object",
        )
    })?;
    if let Some(key) = object.keys().find(|k| {
        !matches!(
            k.as_str(),
            "version" | "closed_world" | "entries" | "externally_exposed" | "external_exposure"
        )
    }) {
        return Err(error(
            CaptureErrorKind::Configuration,
            Some(path.into()),
            format!("Unknown unused-code setting: {key}"),
        ));
    }
    if value.get("version").is_some_and(|v| v.as_u64() != Some(1)) {
        return Err(error(
            CaptureErrorKind::Configuration,
            Some(path.into()),
            "Unsupported unused-code settings version (expected 1)",
        ));
    }
    let closed_world = value
        .get("closed_world")
        .map(|v| {
            v.as_bool().ok_or_else(|| {
                error(
                    CaptureErrorKind::Configuration,
                    Some(path.into()),
                    "closed_world must be boolean",
                )
            })
        })
        .transpose()?
        .unwrap_or(false);
    let exposure = value.get("external_exposure");
    if let Some(exposure) = exposure {
        let map = exposure.as_object().ok_or_else(|| {
            error(
                CaptureErrorKind::Configuration,
                Some(path.into()),
                "external_exposure must be an object with reviewed/files",
            )
        })?;
        if let Some(key) = map
            .keys()
            .find(|k| !matches!(k.as_str(), "reviewed" | "files"))
        {
            return Err(error(
                CaptureErrorKind::Configuration,
                Some(path.into()),
                format!("Unknown external_exposure setting: {key}"),
            ));
        }
        if map.get("reviewed").is_some_and(|v| !v.is_boolean()) {
            return Err(error(
                CaptureErrorKind::Configuration,
                Some(path.into()),
                "external_exposure.reviewed must be boolean",
            ));
        }
    }

    let reviewed = exposure
        .and_then(|v| v.get("reviewed"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if closed_world
        && (!reviewed
            || !object.contains_key("entries")
            || !object.contains_key("externally_exposed"))
    {
        return Err(error(CaptureErrorKind::Configuration,Some(path.into()),"closed_world requires explicit entries/externally_exposed arrays and external_exposure.reviewed=true; default preserves public API"));
    }
    let mut files = BTreeMap::new();
    if let Some(map) = exposure.and_then(|v| v.get("files")) {
        let map = map.as_object().ok_or_else(|| {
            error(
                CaptureErrorKind::Configuration,
                Some(path.into()),
                "external_exposure.files must map file globs to exposed API patterns",
            )
        })?;
        if map.len() > 256 {
            return Err(error(
                CaptureErrorKind::Budget,
                Some(path.into()),
                "External exposure contract exceeds 256 file patterns",
            ));
        }
        for (pattern, roots) in map {
            if pattern.is_empty() || pattern.len() > 1024 {
                return Err(error(
                    CaptureErrorKind::Configuration,
                    Some(path.into()),
                    "Invalid external exposure file pattern",
                ));
            }
            let roots = names(Some(roots), path, "external_exposure.files")?;
            files.insert(pattern.clone(), roots);
        }
    }
    Ok(Contract {
        policy: EntryPolicy {
            closed_world,
            explicit_entries: names(value.get("entries"), path, "entries")?,
            externally_exposed: names(value.get("externally_exposed"), path, "externally_exposed")?,
        },
        reviewed,
        files,
    })
}
fn matches_api(pattern: &str, names: &BTreeSet<String>) -> bool {
    if pattern == "*" {
        return !names.is_empty();
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return names
            .range(prefix.to_string()..)
            .next()
            .is_some_and(|name| name.starts_with(prefix));
    }
    names.contains(pattern)
}

fn metadata_dir(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n == ".git" || n == ".hg" || n == ".svn")
}
fn asset(bytes: &[u8]) -> bool {
    [
        b"\x89PNG".as_slice(),
        b"\xff\xd8\xff",
        b"GIF87a",
        b"GIF89a",
        b"wOFF",
        b"wOF2",
        b"OTTO",
        b"\0\x01\0\0",
        b"%PDF",
    ]
    .iter()
    .any(|magic| bytes.starts_with(magic))
        && !bytes.windows(2).any(|b| b == b"<?")
}
fn external_dynamic(path: &Path, text: &str) -> (bool, bool) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = path.extension().and_then(|n| n.to_str()).unwrap_or("");
    let template =
        name.ends_with(".blade.php") || matches!(ext, "twig" | "latte" | "tpl" | "html" | "htm");
    let config = matches!(
        ext,
        "json" | "yaml" | "yml" | "xml" | "neon" | "ini" | "env" | "toml" | "conf" | "config"
    );
    if !template && !config {
        return (false, false);
    }
    let lower = text.to_ascii_lowercase();
    static UNBOUNDED: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let unbounded = UNBOUNDED.get_or_init(||regex::Regex::new(r"(?i)(?:\b(?:include|extends|embed)\b\s*(?:\(\s*)?[$A-Za-z_]|\b(?:constant|source)\s*\(|\$[A-Za-z_]\w*\s*\(|->\s*\$)").unwrap()).is_match(text)
        || lower.contains("<?php")
        || text.contains("<?=")
        || text.contains("@php")
        || text.contains("eval(")
        || text.contains("ReflectionClass")
        || text.contains("<!ENTITY")
        || text.contains("<!DOCTYPE");
    static PLACEHOLDER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let dynamic = unbounded
        || (name.ends_with(".blade.php") && text.contains('@'))
        || text.contains("{$")
        || (ext == "latte" && text.contains('{'))
        || text.contains("{{")
        || text.contains("{%")
        || text.contains("${")
        || text.contains("@include(")
        || text.contains("@each(")
        || text.contains("!php/")
        || PLACEHOLDER
            .get_or_init(|| regex::Regex::new(r"%[A-Za-z_][A-Za-z0-9_.-]*%").unwrap())
            .is_match(text);
    (dynamic, unbounded)
}
fn require_exposure(
    contract: &Contract,
    root: &Path,
    path: &Path,
    text: &str,
    force_template: bool,
) -> Result<Option<Vec<String>>, CaptureError> {
    let (dynamic, unbounded) = external_dynamic(
        if force_template {
            Path::new("fragment.tpl")
        } else {
            path
        },
        text,
    );
    if unbounded {
        return Err(error(CaptureErrorKind::DynamicExternalReferences,Some(path.into()),"External executable/eval/entity input is unbounded; a reviewed checkbox cannot establish safety"));
    }
    if !dynamic {
        return Ok(None);
    }
    let relative = path.strip_prefix(root).unwrap_or(path);
    let matched: Vec<_> = contract
        .files
        .iter()
        .filter(|(pattern, _)| rustphp_settings::editor_pages::matches(pattern, relative))
        .collect();
    if !contract.reviewed || matched.is_empty() {
        return Err(error(CaptureErrorKind::DynamicExternalReferences,Some(path.into()),format!("Dynamic external input needs a matching reviewed external_exposure.files entry in {SETTINGS_FILE}; use explicit [] only for reviewed data-only/no-API exposure")));
    }
    let roots = matched
        .into_iter()
        .flat_map(|(_, roots)| roots.clone())
        .collect();
    Ok(Some(roots))
}
fn decoded_text(path: &Path, text: &str) -> Result<Vec<String>, CaptureError> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut values = vec![text.to_string()];
    if ext == "json" {
        let v: Value = serde_json::from_str(text).map_err(|e| {
            error(
                CaptureErrorKind::InvalidSource,
                Some(path.into()),
                format!("Invalid JSON external-reference input: {e}"),
            )
        })?;
        let mut stack = vec![&v];
        while let Some(v) = stack.pop() {
            match v {
                Value::String(s) => values.push(s.clone()),
                Value::Array(v) => stack.extend(v),
                Value::Object(v) => {
                    values.extend(v.keys().cloned());
                    stack.extend(v.values());
                }
                _ => {}
            }
        }
    }
    if matches!(ext, "yaml" | "yml") {
        let docs = rustphp_syntax::yaml::parse(text).map_err(|e| {
            error(
                CaptureErrorKind::InvalidSource,
                Some(path.into()),
                format!("Invalid YAML external-reference input: {}", e.message),
            )
        })?;
        for doc in docs {
            for node in doc.nodes {
                if let rustphp_syntax::yaml::Kind::Scalar { value, .. } = node.kind {
                    values.push(value);
                }
            }
        }
    }
    // Decode ordinary escaped string separators and XML numeric references;
    // unknown custom entities are rejected above, never expanded or fetched.
    values.push(text.replace("\\\\", "\\"));
    if ext == "xml" || matches!(ext, "html" | "htm") {
        let re = regex::Regex::new(r"&#(x[0-9A-Fa-f]+|[0-9]+);").unwrap();
        let decoded = re.replace_all(text, |c: &regex::Captures<'_>| {
            let n = c[1]
                .strip_prefix('x')
                .and_then(|n| u32::from_str_radix(n, 16).ok())
                .or_else(|| c[1].parse().ok());
            n.and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_default()
        });
        values.push(decoded.into_owned());
    }
    Ok(values)
}
fn retain_names(
    values: Vec<String>,
    out: &mut BTreeSet<String>,
    limit: usize,
) -> Result<(), CaptureError> {
    for value in values {
        let mut token = String::new();
        for ch in value.chars().chain(std::iter::once(' ')) {
            if ch.is_alphanumeric() || matches!(ch, '_' | '\\' | ':' | '$') {
                token.push(ch);
            } else if !token.is_empty() {
                if token.len() <= 1024 {
                    out.insert(std::mem::take(&mut token));
                } else {
                    token.clear();
                }
                if out.len() > limit {
                    return Err(error(
                        CaptureErrorKind::Budget,
                        None,
                        "External-reference name budget exceeded",
                    ));
                }
            }
        }
    }
    Ok(())
}
fn declared_names(path: &Path, parse: &rustphp_syntax::php::PhpParse, out: &mut BTreeSet<String>) {
    let model = rustphp_semantic::php::model::build(path, &parse.syntax_node());
    for c in model.classes {
        out.insert(c.fqn.clone());
        for m in c.methods.iter().filter(|m| !m.magic) {
            out.insert(format!("{}::{}", c.fqn, m.name));
        }
        for p in c.properties.iter().filter(|p| !p.magic) {
            out.insert(format!("{}::${}", c.fqn, p.name));
        }
        for k in &c.constants {
            out.insert(format!("{}::{}", c.fqn, k.name));
        }
    }
    for f in model.functions {
        out.insert(f.fqn.clone());
    }
    for c in model.constants {
        out.insert(c.fqn);
    }
}
/// Opt-in profile rule only; capture/graph policy is checked independently.
pub fn enabled(policy: Option<&Policy>, _root: &Path) -> bool {
    policy.is_some_and(|p| p.rule(ID).is_some_and(|r| r.enabled))
}
fn read_disk(path: &Path, limit: usize) -> Result<Vec<u8>, CaptureError> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| {
        error(
            CaptureErrorKind::Incomplete,
            Some(path.into()),
            e.to_string(),
        )
    })?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| {
            error(
                CaptureErrorKind::Incomplete,
                Some(path.into()),
                e.to_string(),
            )
        })?;
    if bytes.len() > limit {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(path.into()),
            "Input grew beyond capture budget",
        ));
    }
    Ok(bytes)
}
struct Reader<'a> {
    token: &'a CancellationToken,
    limits: Limits,
    texts: BTreeMap<PathBuf, Arc<str>>,
    baselines: BTreeMap<PathBuf, Baseline>,
    overlays: BTreeMap<PathBuf, Arc<str>>,
    bytes: usize,
    allowed: Vec<PathBuf>,
}
impl Reader<'_> {
    fn baseline(&mut self, path: &Path) -> Result<(), CaptureError> {
        if !self.baselines.contains_key(path) {
            self.baselines.insert(
                path.into(),
                Baseline {
                    path: path.into(),
                    stamp: stamp(path)?,
                    directory_entries: None,
                    link_target: None,
                    resolved_link: None,
                    disk_bytes: None,
                },
            );
        }
        Ok(())
    }
    fn bytes(&mut self, path: &Path) -> Result<Vec<u8>, CaptureError> {
        self.bytes_with_limit(path, self.limits.max_file_bytes)
    }
    fn bytes_with_limit(
        &mut self,
        path: &Path,
        byte_limit: usize,
    ) -> Result<Vec<u8>, CaptureError> {
        check(self.token)?;
        self.baseline(path)?;
        let before = stamp(path)?;
        if let Some(meta) = &before {
            if meta.kind == 2 {
                let resolved = path.canonicalize_plain().map_err(|e| {
                    error(CaptureErrorKind::Symlink, Some(path.into()), e.to_string())
                })?;
                if !self.allowed.iter().any(|root| resolved.starts_with(root)) {
                    return Err(error(
                        CaptureErrorKind::Symlink,
                        Some(path.into()),
                        "Input symlink points outside captured roots",
                    ));
                }
                let target = std::fs::read_link(path).map_err(|e| {
                    error(CaptureErrorKind::Symlink, Some(path.into()), e.to_string())
                })?;
                let baseline = self.baselines.get_mut(path).unwrap();
                baseline.link_target = Some(target);
                baseline.resolved_link = Some(resolved);
            }
        }
        #[cfg(unix)]
        if let Some(s) = &before {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::symlink_metadata(path).map_err(|e| {
                error(
                    CaptureErrorKind::Incomplete,
                    Some(path.into()),
                    e.to_string(),
                )
            })?;
            if s.kind != 2 && m.permissions().mode() & 0o444 == 0 {
                return Err(error(
                    CaptureErrorKind::Incomplete,
                    Some(path.into()),
                    "Source has no read permission bits",
                ));
            }
        }
        let physical = if path.exists() {
            path.canonicalize_plain().ok()
        } else {
            None
        };
        let overlay = self
            .overlays
            .get(path)
            .or_else(|| physical.as_ref().and_then(|p| self.overlays.get(p)));
        let bytes = if let Some(text) = overlay {
            text.as_bytes().to_vec()
        } else {
            use std::io::Read;
            let mut file = std::fs::File::open(path).map_err(|e| {
                error(
                    CaptureErrorKind::Incomplete,
                    Some(path.into()),
                    format!("Cannot read complete source: {e}"),
                )
            })?;
            let mut bytes = Vec::new();
            file.by_ref()
                .take(byte_limit as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| {
                    error(
                        CaptureErrorKind::Incomplete,
                        Some(path.into()),
                        e.to_string(),
                    )
                })?;
            bytes
        };
        if bytes.len() > byte_limit {
            return Err(error(
                CaptureErrorKind::Budget,
                Some(path.into()),
                "Source exceeds per-file capture budget",
            ));
        }
        self.bytes = self.bytes.checked_add(bytes.len()).ok_or_else(|| {
            error(
                CaptureErrorKind::Budget,
                None,
                "Source byte budget overflow",
            )
        })?;
        if self.bytes > self.limits.max_total_bytes {
            return Err(error(
                CaptureErrorKind::Budget,
                Some(path.into()),
                "Project source byte budget exceeded",
            ));
        }
        let disk = if overlay.is_some() {
            if before.is_some() {
                Some(read_disk(path, byte_limit)?)
            } else {
                None
            }
        } else {
            Some(bytes.clone())
        };
        self.baselines.get_mut(path).unwrap().disk_bytes = disk.map(Arc::from);
        if before != stamp(path)? {
            return Err(error(
                CaptureErrorKind::Stale,
                Some(path.into()),
                "Source changed while being captured",
            ));
        }
        check(self.token)?;
        Ok(bytes)
    }
    fn text(&mut self, path: &Path) -> Result<Arc<str>, CaptureError> {
        if let Some(text) = self.texts.get(path) {
            return Ok(text.clone());
        }
        let bytes = self.bytes(path)?;
        let text = String::from_utf8(bytes).map_err(|_| {
            error(
                CaptureErrorKind::InvalidSource,
                Some(path.into()),
                "Source is not valid UTF-8; authority withheld",
            )
        })?;
        let text: Arc<str> = text.into();
        self.texts.insert(path.into(), text.clone());
        Ok(text)
    }
}
fn composer_roots(
    value: &Value,
    base: &Path,
    allowed: &[PathBuf],
    path: &Path,
) -> Result<Vec<PathBuf>, CaptureError> {
    let mut own = Vec::new();
    for section_name in ["autoload", "autoload-dev"] {
        let Some(section) = value.get(section_name) else {
            continue;
        };
        if !section.is_object() {
            return Err(error(
                CaptureErrorKind::Configuration,
                Some(path.into()),
                "Composer autoload must be a static object",
            ));
        }
        for key in ["psr-4", "psr-0", "classmap", "files"] {
            let Some(values) = section.get(key) else {
                continue;
            };
            let mut pending = Vec::new();
            match key {
                "psr-4" | "psr-0" => {
                    let map = values.as_object().ok_or_else(|| {
                        error(
                            CaptureErrorKind::Configuration,
                            Some(path.into()),
                            "Composer namespace roots must be a static mapping",
                        )
                    })?;
                    pending.extend(map.values());
                }
                _ => pending.push(values),
            }
            while let Some(v) = pending.pop() {
                match v {
                    Value::Array(values) => pending.extend(values),
                    Value::String(value) => {
                        if value.contains("://") || value.contains('$') || value.contains('*') {
                            return Err(error(CaptureErrorKind::Incomplete,Some(path.into()),format!("Dynamic/archive Composer autoload input is not captured: {value}")));
                        }
                        let root = absolute(base, Path::new(value))?;
                        let root = if root.exists() {
                            root.canonicalize_plain().map_err(|e| {
                                error(CaptureErrorKind::Incomplete, Some(root), e.to_string())
                            })?
                        } else {
                            root
                        };
                        if !allowed.iter().any(|p| root.starts_with(p)) {
                            return Err(error(CaptureErrorKind::Incomplete,Some(root),format!("Composer {section_name}.{key} root is outside ProjectScope; attach that root before project-unused analysis")));
                        }
                        own.push(root);
                    }
                    _ => {
                        return Err(error(
                            CaptureErrorKind::Configuration,
                            Some(path.into()),
                            "Composer autoload paths must be static strings/arrays",
                        ))
                    }
                }
            }
        }
    }
    if let Some(paths) = value.get("include-path") {
        let list = paths.as_array().ok_or_else(|| {
            error(
                CaptureErrorKind::Configuration,
                Some(path.into()),
                "Composer include-path must be static strings",
            )
        })?;
        for v in list {
            let p = v.as_str().ok_or_else(|| {
                error(
                    CaptureErrorKind::Configuration,
                    Some(path.into()),
                    "Composer include-path must be static strings",
                )
            })?;
            let p = absolute(base, Path::new(p))?;
            if !allowed.iter().any(|root| p.starts_with(root)) {
                return Err(error(
                    CaptureErrorKind::Incomplete,
                    Some(p),
                    "Composer include-path is outside captured roots",
                ));
            }
        }
    }
    Ok(own)
}
/// Capture exactly the declared scope and dependencies. No ignore::WalkBuilder,
/// project_files, persisted index, Composer script, or interpreter is consulted.
pub fn capture(
    scope: &ProjectScope,
    overlays: BTreeMap<PathBuf, Arc<str>>,
    cancellation: &CancellationToken,
) -> Result<Capture, CaptureError> {
    check(cancellation)?;
    let root = scope.root.canonicalize_plain().map_err(|e| {
        error(
            CaptureErrorKind::Incomplete,
            Some(scope.root.clone()),
            format!("Cannot resolve project root: {e}"),
        )
    })?;
    let mut project_roots = Vec::new();
    for source_root in scope.walk_roots() {
        let p = if source_root == scope.root {
            root.clone()
        } else {
            absolute(&root, &source_root)?
        };
        project_roots.push(p.canonicalize_plain().map_err(|e| {
            error(
                CaptureErrorKind::Incomplete,
                Some(p),
                format!("Content root is unavailable: {e}"),
            )
        })?);
    }
    project_roots.sort();
    project_roots.dedup();
    let limits = Limits::default();
    let mut reader = Reader {
        token: cancellation,
        limits: limits.clone(),
        texts: BTreeMap::new(),
        baselines: BTreeMap::new(),
        overlays: BTreeMap::new(),
        bytes: 0,
        allowed: project_roots.clone(),
    };
    for (path, text) in &overlays {
        let p = absolute(&root, path)?;
        let p = if p.exists() {
            p.canonicalize_plain()
                .map_err(|e| error(CaptureErrorKind::Incomplete, Some(p), e.to_string()))?
        } else if let Some(parent) = p.parent().filter(|p| p.exists()) {
            parent
                .canonicalize_plain()
                .map_err(|e| {
                    error(
                        CaptureErrorKind::Incomplete,
                        Some(parent.into()),
                        e.to_string(),
                    )
                })?
                .join(p.file_name().unwrap_or_default())
        } else {
            p
        };
        reader.overlays.insert(p, text.clone());
    }
    let settings_path = root.join(SETTINGS_FILE);
    reader.baseline(&settings_path)?;
    let policy_text = if settings_path.is_file() || reader.overlays.contains_key(&settings_path) {
        Some(reader.text(&settings_path)?)
    } else {
        None
    };
    let mut contract = contract(policy_text.as_deref(), &settings_path)?;
    let composer = root.join("composer.json");
    reader.baseline(&composer)?;
    let composer_value = if composer.is_file() || reader.overlays.contains_key(&composer) {
        serde_json::from_str::<Value>(&reader.text(&composer)?).map_err(|e| {
            error(
                CaptureErrorKind::Configuration,
                Some(composer.clone()),
                e.to_string(),
            )
        })?
    } else {
        Value::Null
    };
    let mut include_roots = Vec::new();
    include_paths::project(&mut reader, &root, &mut include_roots)?;
    include_paths::composer(
        &mut reader,
        &composer_value,
        &root,
        &composer,
        &mut include_roots,
    )?;
    let mut ini_seen = BTreeSet::new();
    for name in ["php.ini", ".user.ini"] {
        let path = root.join(name);
        reader.baseline(&path)?;
        if path.is_file() || reader.overlays.contains_key(&path) {
            ini::expand(&mut reader, &mut include_roots, &mut ini_seen, Some(&path))?;
        }
    }
    let vendor = composer_value
        .pointer("/config/vendor-dir")
        .map(|v| {
            v.as_str().ok_or_else(|| {
                error(
                    CaptureErrorKind::Configuration,
                    Some(composer.clone()),
                    "Composer vendor-dir must be a static string",
                )
            })
        })
        .transpose()?
        .unwrap_or("vendor");
    if vendor.contains(['$', '%']) || vendor.contains("://") {
        return Err(error(
            CaptureErrorKind::Configuration,
            Some(composer.clone()),
            "Dynamic/archive Composer vendor-dir cannot establish dependency provenance",
        ));
    }
    let vendor_original = absolute(&root, Path::new(vendor))?;
    reader.baseline(&vendor_original)?;
    let vendor = if vendor_original.exists() {
        vendor_original.canonicalize_plain().map_err(|e| {
            error(
                CaptureErrorKind::Incomplete,
                Some(vendor_original.clone()),
                e.to_string(),
            )
        })?
    } else {
        vendor_original.clone()
    };
    let mut allowed = project_roots.clone();
    if vendor.exists() {
        allowed.push(vendor.canonicalize_plain().map_err(|e| {
            error(
                CaptureErrorKind::Incomplete,
                Some(vendor.clone()),
                e.to_string(),
            )
        })?);
    }
    for library in &include_roots {
        if !allowed.contains(&library.canonical) {
            allowed.push(library.canonical.clone());
        }
    }
    reader.allowed = allowed.clone();
    let project_autoload = composer_roots(&composer_value, &root, &allowed, &composer)?;
    let installed = vendor.join("composer/installed.json");
    reader.baseline(&installed)?;
    if installed.is_file() || reader.overlays.contains_key(&installed) {
        let v: Value = serde_json::from_str(&reader.text(&installed)?).map_err(|e| {
            error(
                CaptureErrorKind::Configuration,
                Some(installed.clone()),
                e.to_string(),
            )
        })?;
        let packages = v.get("packages").unwrap_or(&v).as_array().ok_or_else(|| {
            error(
                CaptureErrorKind::Configuration,
                Some(installed.clone()),
                "Composer installed metadata must contain a packages array",
            )
        })?;
        for package in packages {
            check(cancellation)?;
            let package_root = if let Some(path) = package.get("install_path") {
                let path = path.as_str().ok_or_else(|| {
                    error(
                        CaptureErrorKind::Configuration,
                        Some(installed.clone()),
                        "Composer install_path must be static text",
                    )
                })?;
                absolute(installed.parent().unwrap(), Path::new(path))?
            } else if let Some(name) = package.get("name").and_then(Value::as_str) {
                absolute(&vendor, Path::new(name))?
            } else {
                return Err(error(
                    CaptureErrorKind::Configuration,
                    Some(installed.clone()),
                    "Composer package has no proven installation path",
                ));
            };
            let package_root = if package_root.exists() {
                package_root.canonicalize_plain().map_err(|e| {
                    error(
                        CaptureErrorKind::Incomplete,
                        Some(package_root.clone()),
                        e.to_string(),
                    )
                })?
            } else {
                package_root
            };
            if !package_root.starts_with(&vendor) {
                return Err(error(CaptureErrorKind::Incomplete,Some(package_root),"External/custom Composer installation is not covered by dependency provenance; project-unused authority withheld"));
            }
            include_paths::composer(
                &mut reader,
                package,
                &package_root,
                &installed,
                &mut include_roots,
            )?;
            for library in &include_roots {
                if !allowed.contains(&library.canonical) {
                    allowed.push(library.canonical.clone());
                }
            }
            reader.allowed = allowed.clone();
            composer_roots(package, &package_root, &allowed, &installed)?;
        }
    }

    let mut normalized_scope = scope.clone();
    normalized_scope.root = root.clone();
    normalized_scope.excluded = scope
        .excluded
        .iter()
        .map(|p| absolute(&root, p))
        .collect::<Result<Vec<_>, _>>()?;
    // Pin missing root configuration as well as directory membership. This is
    // static source inventory, not discovery of the SAPI's active INI files.
    for name in ["php.ini", ".user.ini"] {
        reader.baseline(&root.join(name))?;
    }
    ini::expand(&mut reader, &mut include_roots, &mut ini_seen, None)?;
    allowed = reader.allowed.clone();
    let mut stack = Vec::new();
    for path in scope.walk_roots() {
        stack.push(if path == scope.root {
            if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .map_err(|e| error(CaptureErrorKind::Incomplete, None, e.to_string()))?
                    .join(path)
            }
        } else {
            absolute(&root, &path)?
        });
    }
    if vendor_original.exists() && !stack.iter().any(|p| vendor_original.starts_with(p)) {
        stack.push(vendor_original.clone());
    }
    for library in &include_roots {
        stack.push(library.canonical.clone());
    }
    let mut directories = BTreeSet::new();
    let mut files: BTreeMap<PathBuf, Origin> = BTreeMap::new();
    let mut steps = 0;
    while let Some(logical) = stack.pop() {
        check(cancellation)?;
        steps += 1;
        if steps > limits.max_files.saturating_mul(4) {
            return Err(error(
                CaptureErrorKind::Budget,
                Some(logical),
                "Project inventory entry budget exceeded",
            ));
        }
        if metadata_dir(&logical) {
            continue;
        }
        let p = absolute(&root, &logical)?;
        let metadata = stamp(&p)?.ok_or_else(|| {
            error(
                CaptureErrorKind::Incomplete,
                Some(p.clone()),
                "Source disappeared during inventory",
            )
        })?;
        let project_owned = project_roots.iter().any(|root| p.starts_with(root))
            && !normalized_scope.is_excluded(&p);
        let dependency = p.starts_with(&vendor)
            || p.starts_with(&vendor_original)
            || (include_paths::is_library(&p, &include_roots) && !project_owned);
        if normalized_scope.is_excluded(&p) && !dependency {
            return Err(error(CaptureErrorKind::ExcludedSource,Some(p),"Excluded/ignored input may contain callers; remove that exclusion or disable project-wide unused analysis for this scope"));
        }
        reader.baseline(&p)?;
        if metadata.kind == 2 {
            let target = std::fs::read_link(&p)
                .map_err(|e| error(CaptureErrorKind::Symlink, Some(p.clone()), e.to_string()))?;
            let canonical = p.canonicalize_plain().map_err(|e| {
                error(
                    CaptureErrorKind::Symlink,
                    Some(p.clone()),
                    format!("Unresolved source symlink: {e}"),
                )
            })?;
            if !allowed.iter().any(|root| canonical.starts_with(root)) {
                return Err(error(
                    CaptureErrorKind::Symlink,
                    Some(p),
                    format!(
                        "Symlink target is outside captured roots: {}",
                        canonical.display()
                    ),
                ));
            }
            let baseline = reader.baselines.get_mut(&p).unwrap();
            baseline.link_target = Some(target);
            baseline.resolved_link = Some(canonical.clone());
            stack.push(canonical);
            continue;
        }
        if metadata.kind == 1 {
            if !directories.insert(p.clone()) {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let m = std::fs::metadata(&p).map_err(|e| {
                    error(CaptureErrorKind::Incomplete, Some(p.clone()), e.to_string())
                })?;
                if m.permissions().mode() & 0o444 == 0 || m.permissions().mode() & 0o111 == 0 {
                    return Err(error(
                        CaptureErrorKind::Incomplete,
                        Some(p),
                        "Source directory has no read/search permission bits",
                    ));
                }
            }
            let children = directory(&p, cancellation, limits.max_files.saturating_mul(4))?;
            reader.baselines.get_mut(&p).unwrap().directory_entries = Some(children.clone());
            stack.extend(children);
            continue;
        }
        if metadata.kind != 0 {
            return Err(error(
                CaptureErrorKind::InvalidSource,
                Some(p),
                "Nonregular project input cannot be inventoried",
            ));
        }
        if ini::is_ini(&p) && !ini_seen.contains(&p) {
            let before = include_roots.len();
            ini::expand(&mut reader, &mut include_roots, &mut ini_seen, Some(&p))?;
            allowed = reader.allowed.clone();
            for library in &include_roots[before..] {
                stack.push(library.canonical.clone());
            }
        }
        let origin = if dependency
            && !project_autoload
                .iter()
                .any(|own| own.starts_with(&vendor) && p.starts_with(own))
        {
            Origin::Dependency
        } else {
            Origin::Project
        };
        files.insert(p, origin);
        if files.len() > limits.max_files {
            return Err(error(
                CaptureErrorKind::Budget,
                None,
                "Project file inventory exceeds graph limit",
            ));
        }
    }
    for path in reader.overlays.keys() {
        if project_roots.iter().any(|r| path.starts_with(r))
            || path.starts_with(&vendor)
            || include_paths::is_library(path, &include_roots)
        {
            if normalized_scope.is_excluded(path)
                && !path.starts_with(&vendor)
                && !include_paths::is_library(path, &include_roots)
            {
                return Err(error(
                    CaptureErrorKind::ExcludedSource,
                    Some(path.clone()),
                    "Open excluded input prevents complete authority",
                ));
            }
            if !files.contains_key(path) {
                let project_owned = project_roots.iter().any(|root| path.starts_with(root))
                    && !normalized_scope.is_excluded(path);
                let dependency = path.starts_with(&vendor)
                    || (include_paths::is_library(path, &include_roots) && !project_owned);
                files.insert(
                    path.clone(),
                    if dependency
                        && !project_autoload
                            .iter()
                            .any(|own| own.starts_with(&vendor) && path.starts_with(own))
                    {
                        Origin::Dependency
                    } else {
                        Origin::Project
                    },
                );
            }
        }
    }
    if files.len() > limits.max_files {
        return Err(error(
            CaptureErrorKind::Budget,
            None,
            "Overlay inventory exceeds file limit",
        ));
    }
    let mut source_files = Vec::new();
    let mut references = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    let mut dynamic_contracts: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    let mut inventory_count = files.len();
    let mut pending: std::collections::VecDeque<_> = files.into_iter().collect();
    let mut archive_aliases = BTreeMap::new();
    let mut captured_archives = BTreeSet::new();
    while let Some((path, origin)) = pending.pop_front() {
        check(cancellation)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = if let Some(text) = reader.texts.get(&path) {
            text.as_bytes().to_vec()
        } else if archive::candidate_path(&path) {
            let remaining = limits.max_total_bytes.saturating_sub(reader.bytes);
            reader.bytes_with_limit(&path, remaining)?
        } else {
            reader.bytes(&path)?
        };
        if !archive::virtual_path(&path)
            && !captured_archives.contains(&path)
            && archive::candidate(&path, &bytes)
        {
            let entries = archive::capture(
                &mut reader,
                &path,
                bytes,
                &mut archive_aliases,
                &mut references,
            )?;
            inventory_count = inventory_count
                .checked_add(entries.len().saturating_sub(1))
                .ok_or_else(|| {
                    error(
                        CaptureErrorKind::Budget,
                        None,
                        "Archive inventory count overflow",
                    )
                })?;
            if inventory_count > limits.max_files {
                return Err(error(
                    CaptureErrorKind::Budget,
                    Some(path),
                    "Archive entries exceed snapshot file budget",
                ));
            }
            // Stub and members share the ordinary PHP/external-reference
            // pipeline, but virtual bytes never touch the filesystem reader.
            captured_archives.insert(path);
            for (entry_path, text) in entries {
                reader.texts.insert(entry_path.clone(), text);
                pending.push_back((entry_path, Origin::Dependency));
            }
            continue;
        }
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => Arc::<str>::from(text),
            Err(_) => {
                if asset(&bytes) {
                    continue;
                }
                return Err(error(
                    CaptureErrorKind::InvalidSource,
                    Some(path),
                    "Unknown binary/invalid-UTF8 input prevents external-reference authority",
                ));
            }
        };
        reader.texts.insert(path.clone(), text.clone());
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let template =
            name.ends_with(".blade.php") || matches!(ext.as_str(), "twig" | "latte" | "tpl");
        let documentation = matches!(ext.as_str(), "md" | "markdown" | "rst" | "phpt");
        let php = !template
            && !documentation
            && (rustphp_syntax::php::is_php_file(name)
                || captured_archives.contains(&path)
                || (archive::virtual_path(&path) && archive::has_php_tag(&text))
                || text
                    .trim_start()
                    .get(..5)
                    .is_some_and(|tag| tag.eq_ignore_ascii_case("<?php")));

        if php {
            let parse = rustphp_syntax::php::parse(&text);
            if !parse.errors().is_empty() {
                return Err(error(
                    CaptureErrorKind::InvalidSource,
                    Some(path),
                    "PHP parse errors prevent complete graph authority",
                ));
            }
            declared_names(&path, &parse, &mut symbols);
            if symbols.len() > limits.max_declarations {
                return Err(error(
                    CaptureErrorKind::Budget,
                    Some(path),
                    "Declaration inventory exceeds graph limit",
                ));
            }
            let (tokens, _) = rustphp_syntax::php::tokenize(&text);
            for token in tokens {
                if token.kind == rustphp_syntax::php::PhpTokenKind::InlineHtml {
                    if let Some(roots) =
                        require_exposure(&contract, &root, &path, &text[token.range], true)?
                    {
                        dynamic_contracts
                            .entry(path.clone())
                            .or_default()
                            .extend(roots);
                    }
                    retain_names(
                        vec![text[token.range].to_string()],
                        &mut references,
                        limits.max_external_references,
                    )?;
                }
            }
            source_files.push(SourceFile { path, text, origin });
            continue;
        }
        // Packaged Composer manifests are inert archive data. Runtime PHP
        // loaders are captured as source; do not resolve their JSON paths on
        // the host filesystem or interpret them as project install settings.
        if !archive::virtual_path(&path) && path.file_name().is_some_and(|n| n == "composer.json") {
            let v: Value = serde_json::from_str(&text).map_err(|e| {
                error(
                    CaptureErrorKind::InvalidSource,
                    Some(path.clone()),
                    e.to_string(),
                )
            })?;
            composer_roots(&v, path.parent().unwrap_or(&root), &allowed, &path)?;
        }
        let ini_reference_context;
        let exposure_text = if ini::is_ini(&path) && !archive::virtual_path(&path) {
            ini_reference_context = ini::reference_context(&text);
            ini_reference_context.as_str()
        } else {
            &text
        };
        if let Some(roots) = require_exposure(&contract, &root, &path, exposure_text, false)? {
            dynamic_contracts
                .entry(path.clone())
                .or_default()
                .extend(roots);
        }
        retain_names(
            decoded_text(&path, &text)?,
            &mut references,
            limits.max_external_references,
        )?;
    }
    for (path, patterns) in dynamic_contracts {
        for pattern in patterns {
            if !matches_api(&pattern, &symbols) {
                return Err(error(CaptureErrorKind::Configuration,Some(path),format!("External exposure pattern {pattern} matches no captured API; fix {SETTINGS_FILE}")));
            }
            contract.policy.externally_exposed.push(pattern);
        }
    }
    for pattern in contract
        .policy
        .explicit_entries
        .iter()
        .chain(&contract.policy.externally_exposed)
    {
        if !matches_api(pattern, &symbols) {
            return Err(error(
                CaptureErrorKind::Configuration,
                Some(settings_path.clone()),
                format!("Entry/exposure pattern {pattern} matches no captured declaration"),
            ));
        }
    }
    contract.policy.externally_exposed.sort();
    contract.policy.externally_exposed.dedup();
    source_files.sort_by(|a, b| a.path.cmp(&b.path));
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    scope.root.hash(&mut hash);
    scope.content_roots.hash(&mut hash);
    scope.excluded.hash(&mut hash);
    scope.ignored_patterns.hash(&mut hash);
    for (path, text) in &reader.texts {
        path.hash(&mut hash);
        text.hash(&mut hash);
    }
    for baseline in reader.baselines.values() {
        baseline.path.hash(&mut hash);
        baseline.stamp.hash(&mut hash);
        baseline.directory_entries.hash(&mut hash);
        baseline.link_target.hash(&mut hash);
        baseline.resolved_link.hash(&mut hash);
        baseline.disk_bytes.hash(&mut hash);
    }
    let revision = hash.finish();
    let include_paths = include_paths::lookup_paths(&include_roots, &root);
    let mut path_aliases: BTreeSet<(PathBuf, PathBuf)> = reader
        .baselines
        .values()
        .filter_map(|b| {
            b.resolved_link
                .as_ref()
                .filter(|resolved| *resolved != &b.path)
                .map(|resolved| (b.path.clone(), resolved.clone()))
        })
        .collect();
    for library in &include_roots {
        if library.original != library.canonical {
            path_aliases.insert((library.original.clone(), library.canonical.clone()));
        }
    }
    if path_aliases.len() > 1024 {
        return Err(error(
            CaptureErrorKind::Budget,
            None,
            "Frozen include/source path aliases exceed 1024",
        ));
    }
    let capture = Capture {
        snapshot: Snapshot {
            archive_aliases: archive_aliases.into_iter().collect(),
            include_paths,
            path_aliases: path_aliases.into_iter().collect(),
            revision,
            files: source_files,
            external_references: references.into_iter().collect(),
            authority: Authority {
                complete_project_php: true,
                complete_external_references: true,
            },
            policy: contract.policy,
            limits,
        },
        texts: reader.texts,
        baselines: reader.baselines.into_values().collect(),
        scope: scope.clone(),
        overlays,
    };
    capture.validate(scope, &capture.overlays, cancellation)?;
    Ok(capture)
}
impl Capture {
    /// Recheck in a worker before publication. Directory enumeration is required
    /// here to catch newly created/deleted inputs; never call once per frame.
    pub fn validate(
        &self,
        scope: &ProjectScope,
        overlays: &BTreeMap<PathBuf, Arc<str>>,
        cancellation: &CancellationToken,
    ) -> Result<(), CaptureError> {
        check(cancellation)?;
        if scope != &self.scope || overlays != &self.overlays {
            return Err(error(
                CaptureErrorKind::Stale,
                None,
                "Project scope or open-document texts changed since capture",
            ));
        }
        for baseline in &self.baselines {
            check(cancellation)?;
            if stamp(&baseline.path)? != baseline.stamp {
                return Err(error(
                    CaptureErrorKind::Stale,
                    Some(baseline.path.clone()),
                    "Source/directory identity changed since capture",
                ));
            }
            if let Some(expected) = &baseline.disk_bytes {
                if read_disk(
                    &baseline.path,
                    self.snapshot.limits.max_file_bytes.max(expected.len()),
                )?
                .as_slice()
                    != expected.as_ref()
                {
                    return Err(error(
                        CaptureErrorKind::Stale,
                        Some(baseline.path.clone()),
                        "Source bytes changed since capture",
                    ));
                }
            }
            if let Some(entries) = &baseline.directory_entries {
                if &directory(
                    &baseline.path,
                    cancellation,
                    self.snapshot.limits.max_files.saturating_mul(4),
                )? != entries
                {
                    return Err(error(
                        CaptureErrorKind::Stale,
                        Some(baseline.path.clone()),
                        "Source inventory membership changed since capture",
                    ));
                }
            }
            if let Some(target) = &baseline.link_target {
                if std::fs::read_link(&baseline.path).ok().as_ref() != Some(target)
                    || baseline.path.canonicalize_plain().ok() != baseline.resolved_link
                {
                    return Err(error(
                        CaptureErrorKind::Stale,
                        Some(baseline.path.clone()),
                        "Source symlink identity changed since capture",
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "project_unused_capture_tests.rs"]
mod tests;
