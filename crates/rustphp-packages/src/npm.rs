//! Node package managers (roadmap §9 "Package managers"): npm / Yarn /
//! pnpm / Bun detection per project (`packageManager` field, lock files),
//! their install / run command lines, `package.json` scripts and
//! dependencies located in the source (gutter ▶ icons, the npm tool
//! window), install/update state for the editor banner, and package
//! versions from the npm registry for version completion.
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::composer::manifest::{json_members, json_position, JsonPosition};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PackageManager {
    Npm,
    Yarn,
    Pnpm,
    Bun,
}

impl PackageManager {
    pub const ALL: [PackageManager; 4] = [
        PackageManager::Npm,
        PackageManager::Yarn,
        PackageManager::Pnpm,
        PackageManager::Bun,
    ];

    pub fn id(self) -> &'static str {
        match self {
            PackageManager::Npm => "npm",
            PackageManager::Yarn => "yarn",
            PackageManager::Pnpm => "pnpm",
            PackageManager::Bun => "bun",
        }
    }

    pub fn from_id(id: &str) -> Option<PackageManager> {
        Self::ALL.into_iter().find(|p| p.id() == id.trim())
    }

    /// The lock file the manager writes.
    pub fn lock_file(self) -> &'static str {
        match self {
            PackageManager::Npm => "package-lock.json",
            PackageManager::Yarn => "yarn.lock",
            PackageManager::Pnpm => "pnpm-lock.yaml",
            PackageManager::Bun => "bun.lock",
        }
    }

    /// `install` arguments.
    pub fn install_args(self) -> Vec<String> {
        vec!["install".into()]
    }

    /// The arguments running script `name`.
    pub fn run_args(self, name: &str) -> Vec<String> {
        vec!["run".into(), name.into()]
    }

    /// The arguments updating `package` (all packages when `None`).
    pub fn update_args(self, package: Option<&str>) -> Vec<String> {
        let verb = match self {
            PackageManager::Yarn => "upgrade",
            _ => "update",
        };
        let mut args = vec![verb.to_string()];
        args.extend(package.map(str::to_string));
        args
    }
}

/// The package manager of the project in `dir`: `configured` (an id), the
/// `packageManager` field of `package.json` (Corepack), the lock file, else npm.
pub fn detect(dir: &Path, configured: &str) -> PackageManager {
    if let Some(pm) = PackageManager::from_id(configured) {
        return pm;
    }
    if let Ok(text) = std::fs::read_to_string(dir.join("package.json")) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(field) = json["packageManager"].as_str() {
                let name = field.split('@').next().unwrap_or(field);
                if let Some(pm) = PackageManager::from_id(name) {
                    return pm;
                }
            }
        }
    }
    if dir.join("bun.lockb").is_file() || dir.join("bun.lock").is_file() {
        return PackageManager::Bun;
    }
    if dir.join("pnpm-lock.yaml").is_file() {
        return PackageManager::Pnpm;
    }
    if dir.join("yarn.lock").is_file() {
        return PackageManager::Yarn;
    }
    PackageManager::Npm
}

/// A `package.json` script located in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub name: String,
    pub command: String,
    /// The key's range, quotes included.
    pub range: Range<usize>,
}

/// The scripts of a `package.json`, in source order.
pub fn scripts(text: &str) -> Vec<Script> {
    json_members(text)
        .into_iter()
        .filter(|m| m.path.len() == 2 && m.path[0] == "scripts")
        .map(|m| Script {
            name: m.path[1].clone(),
            command: m.string_value.clone().unwrap_or_default(),
            range: m.key_range,
        })
        .collect()
}

/// The dependency sections of `package.json`.
pub const SECTIONS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// A dependency located in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub section: String,
    pub name: String,
    pub version: String,
    pub name_range: Range<usize>,
}

pub fn dependencies(text: &str) -> Vec<Dependency> {
    json_members(text)
        .into_iter()
        .filter(|m| m.path.len() == 2 && SECTIONS.contains(&m.path[0].as_str()))
        .map(|m| Dependency {
            section: m.path[0].clone(),
            name: m.path[1].clone(),
            version: m.string_value.clone().unwrap_or_default(),
            name_range: m.key_range,
        })
        .collect()
}

/// What the `package.json` editor banner proposes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallState {
    /// Dependencies are declared and `node_modules` is missing.
    NotInstalled,
    /// `package.json` is newer than the install (`node_modules/.package-lock.json`,
    /// the lock file or `node_modules` itself).
    Outdated,
    UpToDate,
}

/// The install state of the project in `dir`.
pub fn install_state(dir: &Path, text: &str) -> InstallState {
    if dependencies(text).is_empty() {
        return InstallState::UpToDate;
    }
    let modules = dir.join("node_modules");
    if !modules.is_dir() {
        return InstallState::NotInstalled;
    }
    let modified = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    let Some(manifest) = modified(&dir.join("package.json")) else {
        return InstallState::UpToDate;
    };
    let installed = [
        modules.join(".package-lock.json"),
        modules.join(".yarn-state.yml"),
        modules.join(".modules.yaml"),
        modules.clone(),
    ]
    .iter()
    .filter_map(|p| modified(p))
    .max();
    match installed {
        Some(at) if at + Duration::from_secs(1) < manifest => InstallState::Outdated,
        _ => InstallState::UpToDate,
    }
}

/// The dependency whose version string is at `offset`: `(package, the
/// version text range without quotes, the typed prefix)`.
pub fn version_at(text: &str, offset: usize) -> Option<(String, Range<usize>, String)> {
    match json_position(text, offset)? {
        JsonPosition::Value {
            path,
            prefix,
            range,
            ..
        } if path.len() == 2 && SECTIONS.contains(&path[0].as_str()) => {
            Some((path[1].clone(), range, prefix))
        }
        _ => None,
    }
}

/// Version proposals for a dependency: `^latest`, `~latest`, `latest` and
/// recent releases (`versions` newest first).
pub fn version_proposals(versions: &[String], prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(latest) = versions.iter().find(|v| !v.contains('-')) {
        out.push(format!("^{latest}"));
        out.push(format!("~{latest}"));
    }
    out.extend(versions.iter().take(40).cloned());
    out.push("latest".into());
    out.push("*".into());
    let bare = prefix.trim_start_matches(['^', '~', '>', '=', '<']);
    out.retain(|v| {
        v.starts_with(prefix)
            || (!bare.is_empty() && v.trim_start_matches(['^', '~']).starts_with(bare))
    });
    out.dedup();
    out
}

/// Semver precedence: dotted numeric versions (`1.10.0` > `1.9.3`), a
/// pre-release before its release, pre-release identifiers compared
/// numerically when numeric (`rc.10` > `rc.2`), build metadata ignored.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn split(v: &str) -> (Vec<u64>, Option<&str>) {
        let v = v.split_once('+').map_or(v, |(v, _)| v);
        let (base, pre) = v.split_once('-').map_or((v, None), |(b, p)| (b, Some(p)));
        let base = base
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect();
        (base, pre)
    }
    let (base_a, pre_a) = split(a);
    let (base_b, pre_b) = split(b);
    base_a.cmp(&base_b).then_with(|| match (pre_a, pre_b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            let mut xs = x.split('.');
            let mut ys = y.split('.');
            loop {
                match (xs.next(), ys.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(p), Some(q)) => {
                        let order = match (p.parse::<u64>(), q.parse::<u64>()) {
                            (Ok(m), Ok(n)) => m.cmp(&n),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => p.cmp(q),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                }
            }
        }
    })
}

/// A package document from an npm registry: its versions and dist-tags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Packument {
    /// Newest first.
    pub versions: Vec<String>,
    /// `latest`, `next`, … to versions.
    pub dist_tags: std::collections::BTreeMap<String, String>,
}

/// An npm registry document (abbreviated or full); `None` when it is not JSON.
pub fn parse_packument(json: &str) -> Option<Packument> {
    let value = serde_json::from_str::<serde_json::Value>(json).ok()?;
    let mut versions: Vec<String> = value["versions"]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    versions.sort_by(|a, b| compare_versions(b, a));
    let dist_tags = value["dist-tags"]
        .as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Some(Packument {
        versions,
        dist_tags,
    })
}

/// Versions from an npm registry document (abbreviated or full), newest first.
pub fn parse_registry(json: &str) -> Vec<String> {
    parse_packument(json)
        .map(|p| p.versions)
        .unwrap_or_default()
}

/// The registry URL of `package` (`registry` blank: registry.npmjs.org);
/// a scoped name's `/` is escaped as the registry expects.
pub fn registry_url(registry: &str, package: &str) -> Result<String> {
    let base = if registry.trim().is_empty() {
        "https://registry.npmjs.org"
    } else {
        registry.trim().trim_end_matches('/')
    };
    // npm names: `name` or `@scope/name`, neither part starting with `.`
    // (so `..` cannot walk up a configured registry path).
    let (scope, name) = match package.strip_prefix('@') {
        Some(scoped) => match scoped.split_once('/') {
            Some((scope, name)) => (Some(scope), name),
            None => bail!("invalid package name {package:?}"),
        },
        None => (None, package),
    };
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
    };
    if !scope.is_none_or(valid) || !valid(name) {
        bail!("invalid package name {package:?}");
    }
    Ok(format!("{base}/{}", package.replace('/', "%2f")))
}

/// Package versions from the npm registry (`registry` blank: registry.npmjs.org);
/// empty when the registry does not know the package.
pub fn registry_versions(registry: &str, package: &str) -> Result<Vec<String>> {
    Ok(registry_packument(registry, package)?
        .map(|p| p.versions)
        .unwrap_or_default())
}

/// The package document from the npm registry; `None` when the registry
/// answers 404 (no such package).
pub fn registry_packument(registry: &str, package: &str) -> Result<Option<Packument>> {
    let url = registry_url(registry, package)?;
    let agent = rustphp_net::agent_builder(&url)
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build();
    let response = match agent
        .get(&url)
        .set("Accept", "application/vnd.npm.install-v1+json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(ureq::Error::Status(code, _)) => bail!("the npm registry returned HTTP {code}"),
        Err(ureq::Error::Transport(t)) => bail!(
            "cannot reach the npm registry: {}",
            rustphp_net::describe_transport_error(&t)
        ),
    };
    let mut text = String::new();
    response
        .into_reader()
        .take(64 * 1024 * 1024)
        .read_to_string(&mut text)
        .context("cannot read the npm registry response")?;
    match parse_packument(&text) {
        Some(packument) => Ok(Some(packument)),
        None => bail!("the npm registry returned a document that is not JSON"),
    }
}

/// The nearest directory with a `package.json` from `path` up to `root`.
pub fn package_dir(path: &Path, root: &Path) -> Option<PathBuf> {
    path.ancestors()
        .filter(|d| d.starts_with(root) || *d == root)
        .find(|d| d.join("package.json").is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: &str = r#"{
  "name": "demo",
  "private": true,
  "scripts": {
    "dev": "vite",
    "build": "vite build"
  },
  "devDependencies": {
    "vite": "^6.0.0",
    "tailwindcss": ""
  }
}
"#;

    #[test]
    fn detection_scripts_and_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("package.json"), PACKAGE).unwrap();
        assert_eq!(detect(root, ""), PackageManager::Npm);
        std::fs::write(root.join("yarn.lock"), "").unwrap();
        assert_eq!(detect(root, ""), PackageManager::Yarn);
        std::fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(detect(root, ""), PackageManager::Pnpm);
        assert_eq!(detect(root, "bun"), PackageManager::Bun);
        std::fs::write(
            root.join("package.json"),
            PACKAGE.replace("\"private\": true", "\"packageManager\": \"yarn@4.5.0\""),
        )
        .unwrap();
        assert_eq!(detect(root, ""), PackageManager::Yarn);
        let s = scripts(PACKAGE);
        assert_eq!(
            s.iter()
                .map(|s| (s.name.as_str(), s.command.as_str()))
                .collect::<Vec<_>>(),
            [("dev", "vite"), ("build", "vite build")]
        );
        assert_eq!(&PACKAGE[s[0].range.clone()], "\"dev\"");
        let deps = dependencies(PACKAGE);
        assert_eq!(deps[0].name, "vite");
        assert_eq!(deps[0].version, "^6.0.0");
        // Install state.
        std::fs::write(root.join("package.json"), PACKAGE).unwrap();
        assert_eq!(install_state(root, PACKAGE), InstallState::NotInstalled);
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        assert_eq!(install_state(root, PACKAGE), InstallState::UpToDate);
        assert_eq!(
            PackageManager::Yarn.update_args(Some("vite")),
            ["upgrade", "vite"]
        );
        assert_eq!(PackageManager::Pnpm.run_args("dev"), ["run", "dev"]);
        let nested = root.join("resources/js/app.js");
        assert_eq!(package_dir(&nested, root).as_deref(), Some(root));
    }

    #[test]
    fn versions() {
        let json = r#"{"name":"vite","dist-tags":{"latest":"6.1.0"},"versions":{"5.4.2":{},"6.0.0":{},"6.1.0":{},"6.10.0-beta.1":{},"6.9.0":{}}}"#;
        let versions = parse_registry(json);
        assert_eq!(
            versions,
            ["6.10.0-beta.1", "6.9.0", "6.1.0", "6.0.0", "5.4.2"]
        );
        let proposals = version_proposals(&versions, "");
        assert_eq!(&proposals[..2], ["^6.9.0", "~6.9.0"]);
        assert_eq!(version_proposals(&versions, "^5"), ["5.4.2"]);
        let at = PACKAGE.find("\"\"\n").unwrap() + 1;
        let (package, range, prefix) = version_at(PACKAGE, at).unwrap();
        assert_eq!((package.as_str(), prefix.as_str()), ("tailwindcss", ""));
        assert_eq!(range, at..at);
        assert!(version_at(PACKAGE, PACKAGE.find("vite build").unwrap()).is_none());
    }

    /// Regression: pre-releases of one base were left in the registry's key
    /// order (`rc.1`, `rc.10`, `rc.2`), so `vue`'s list began with
    /// `3.6.0-alpha.1` instead of its newest release candidate.
    #[test]
    fn prereleases_sort_by_semver_precedence() {
        let json = r#"{"dist-tags":{"latest":"3.5.45","rc":"3.6.0-rc.10"},"versions":{
            "3.5.45":{},"3.6.0-alpha.1":{},"3.6.0-alpha.7":{},"3.6.0-beta.10":{},
            "3.6.0-beta.2":{},"3.6.0-rc.1":{},"3.6.0-rc.10":{},"3.6.0-rc.2":{},
            "3.6.0-rc":{},"3.6.0-rc.2.1":{},"1.0.0+build.5":{},"1.0.0-1":{},"1.0.0-x":{}}}"#;
        let packument = parse_packument(json).unwrap();
        assert_eq!(
            packument.versions,
            [
                "3.6.0-rc.10",
                "3.6.0-rc.2.1",
                "3.6.0-rc.2",
                "3.6.0-rc.1",
                "3.6.0-rc",
                "3.6.0-beta.10",
                "3.6.0-beta.2",
                "3.6.0-alpha.7",
                "3.6.0-alpha.1",
                "3.5.45",
                "1.0.0+build.5",
                "1.0.0-x",
                "1.0.0-1",
            ]
        );
        assert_eq!(packument.dist_tags["latest"], "3.5.45");
        assert_eq!(
            &version_proposals(&packument.versions, "")[..2],
            ["^3.5.45", "~3.5.45"]
        );
        assert!(parse_packument("<html>not found</html>").is_none());
        assert_eq!(
            registry_url("https://npm.example/repo/", "@vue/reactivity").unwrap(),
            "https://npm.example/repo/@vue%2freactivity"
        );
        for bad in ["", "..", "../etc", "@vue", "@/x", "@vue/..", "a/b", "a b"] {
            assert!(registry_url("", bad).is_err(), "{bad:?}");
        }
        assert!(registry_url("", "lodash.merge").is_ok());
    }
}
