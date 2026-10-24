//! Packagist lookups: package search (`/search.json`) and package metadata
//! (versions, description, links) from the Composer v2 repository
//! (`repo.packagist.org/p2/<vendor>/<name>.json`), cached on disk with an
//! offline fallback: when Packagist cannot be reached, cached answers are
//! used however old they are, and search falls back to ranking the package
//! names seen so far.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::constraint::ComposerVersion;
use super::manifest::is_valid_package_name;

/// Cached package metadata is fresh for an hour, searches for a day.
const PACKAGE_TTL: Duration = Duration::from_secs(3600);
const SEARCH_TTL: Duration = Duration::from_secs(86_400);

/// A search hit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagistHit {
    pub name: String,
    pub description: String,
    pub url: String,
    pub repository: String,
    pub downloads: u64,
    pub favers: u64,
}

/// Package metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagistPackage {
    pub name: String,
    /// From the newest release.
    pub description: String,
    pub homepage: Option<String>,
    /// Source repository URL (`.git` dropped).
    pub source: Option<String>,
    pub license: Vec<String>,
    /// Tagged releases, newest first (as written: `v5.4.1`, `3.5.0`).
    pub versions: Vec<String>,
    pub abandoned: Option<String>,
}

impl PackagistPackage {
    /// The Packagist page.
    pub fn url(&self) -> String {
        super::manifest::packagist_url(&self.name)
    }

    /// The newest stable release.
    pub fn latest_stable(&self) -> Option<&str> {
        super::constraint::latest_stable(self.versions.iter().map(String::as_str))
    }
}

/// Where answers come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Freshness {
    /// Fetched now, or cached within the TTL.
    Live,
    /// Packagist was unreachable: a stale cache entry (or offline ranking).
    Offline,
}

/// Packagist client with an on-disk cache.
#[derive(Clone, Debug)]
pub struct Packagist {
    /// `https://packagist.org` (search).
    pub site: String,
    /// `https://repo.packagist.org` (metadata).
    pub repo: String,
    /// `None`: no caching.
    pub cache_dir: Option<PathBuf>,
}

impl Default for Packagist {
    fn default() -> Self {
        Packagist {
            site: "https://packagist.org".into(),
            repo: "https://repo.packagist.org".into(),
            cache_dir: default_cache_dir(),
        }
    }
}

/// `<cache>/rustphp/packagist`, or `$RUSTPHP_PACKAGIST_CACHE`.
pub fn default_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RUSTPHP_PACKAGIST_CACHE") {
        return Some(PathBuf::from(dir));
    }
    Some(dirs::cache_dir()?.join("rustphp/packagist"))
}

fn agent(url: &str) -> ureq::Agent {
    rustphp_net::agent_builder(url)
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .user_agent("rustphp-ide/0.1 (+https://github.com/rustphp/rustphp)")
        .build()
}

/// `Ok(None)` for 404.
fn get_json(url: &str) -> Result<Option<Value>> {
    match agent(url).get(url).set("Accept", "application/json").call() {
        Ok(resp) => {
            let mut text = String::new();
            resp.into_reader()
                .take(32 * 1024 * 1024)
                .read_to_string(&mut text)
                .context("cannot read the Packagist response")?;
            Ok(Some(
                serde_json::from_str(&text).context("cannot parse the Packagist response")?,
            ))
        }
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(code, _)) => bail!("Packagist returned HTTP {code} for {url}"),
        Err(ureq::Error::Transport(t)) => bail!(
            "cannot reach Packagist: {}",
            rustphp_net::describe_transport_error(&t)
        ),
    }
}

fn file_age(path: &Path) -> Option<Duration> {
    path.metadata().ok()?.modified().ok()?.elapsed().ok()
}

fn safe_file_name(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '~'
            }
        })
        .collect()
}

impl Packagist {
    /// A client without network access to `site`/`repo` URLs given, e.g.
    /// for tests; caching under `cache_dir`.
    pub fn with(site: &str, repo: &str, cache_dir: Option<PathBuf>) -> Packagist {
        Packagist {
            site: site.trim_end_matches('/').to_string(),
            repo: repo.trim_end_matches('/').to_string(),
            cache_dir,
        }
    }

    fn cache_file(&self, kind: &str, key: &str) -> Option<PathBuf> {
        Some(
            self.cache_dir
                .as_ref()?
                .join(kind)
                .join(format!("{}.json", safe_file_name(key))),
        )
    }

    /// The cached document, fetched again when older than `ttl`; a stale
    /// copy is returned when the network fails.
    fn cached(
        &self,
        kind: &str,
        key: &str,
        url: &str,
        ttl: Duration,
    ) -> Result<(Option<Value>, Freshness)> {
        let file = self.cache_file(kind, key);
        let read = || -> Option<Value> {
            let bytes = std::fs::read(file.as_ref()?).ok()?;
            serde_json::from_slice(&bytes).ok()
        };
        if file
            .as_deref()
            .and_then(file_age)
            .is_some_and(|age| age < ttl)
        {
            if let Some(v) = read() {
                return Ok((Some(v), Freshness::Live));
            }
        }
        match get_json(url) {
            Ok(value) => {
                if let (Some(v), Some(path)) = (&value, &file) {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Ok(bytes) = serde_json::to_vec(v) {
                        let _ = std::fs::write(path, bytes);
                    }
                }
                Ok((value, Freshness::Live))
            }
            Err(e) => match read() {
                Some(v) => {
                    log::info!("using cached Packagist data for {key}: {e:#}");
                    Ok((Some(v), Freshness::Offline))
                }
                None => Err(e),
            },
        }
    }

    /// Package metadata; `Err` when it does not exist or Packagist is
    /// unreachable without a cached copy.
    pub fn package(&self, name: &str) -> Result<(PackagistPackage, Freshness)> {
        let name = name.trim().to_ascii_lowercase();
        if !is_valid_package_name(&name) {
            bail!("`{name}` is not a valid package name");
        }
        let url = format!("{}/p2/{name}.json", self.repo);
        let (doc, freshness) = self.cached("p2", &name, &url, PACKAGE_TTL)?;
        let doc = doc.ok_or_else(|| anyhow!("package `{name}` not found on Packagist"))?;
        let package = parse_p2(&doc, &name)
            .ok_or_else(|| anyhow!("package `{name}` not found on Packagist"))?;
        Ok((package, freshness))
    }

    /// Searches Packagist (up to `limit` hits). Offline, the names of
    /// cached packages and earlier search hits are ranked instead.
    pub fn search(&self, query: &str, limit: usize) -> Result<(Vec<PackagistHit>, Freshness)> {
        let q = query.trim();
        if q.is_empty() {
            return Ok((Vec::new(), Freshness::Live));
        }
        let encoded: String = q
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/') {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        let url = format!(
            "{}/search.json?q={encoded}&per_page={}",
            self.site,
            limit.clamp(1, 100)
        );
        match self.cached("search", &q.to_ascii_lowercase(), &url, SEARCH_TTL) {
            Ok((Some(doc), freshness)) => {
                let mut hits = parse_search(&doc);
                hits.truncate(limit);
                Ok((hits, freshness))
            }
            Ok((None, freshness)) => Ok((Vec::new(), freshness)),
            Err(e) => {
                let names = self.cached_names();
                if names.is_empty() {
                    return Err(e);
                }
                let hits = rank_names(q, &names, limit)
                    .into_iter()
                    .map(|name| {
                        let description = self
                            .cached_package(&name)
                            .map(|p| p.description)
                            .unwrap_or_default();
                        PackagistHit {
                            url: super::manifest::packagist_url(&name),
                            name,
                            description,
                            repository: String::new(),
                            downloads: 0,
                            favers: 0,
                        }
                    })
                    .collect();
                Ok((hits, Freshness::Offline))
            }
        }
    }

    /// Versions of a package, newest first ([`Packagist::package`]).
    pub fn versions(&self, name: &str) -> Result<Vec<String>> {
        Ok(self.package(name)?.0.versions)
    }

    /// Metadata from the cache only (no network).
    pub fn cached_package(&self, name: &str) -> Option<PackagistPackage> {
        let file = self.cache_file("p2", &name.to_ascii_lowercase())?;
        let doc: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        parse_p2(&doc, &name.to_ascii_lowercase())
    }

    /// Package names known from the cache: cached metadata and search hits.
    pub fn cached_names(&self) -> Vec<String> {
        let Some(dir) = &self.cache_dir else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in std::fs::read_dir(dir.join("p2"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Some(doc) = std::fs::read(entry.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                if let Some(map) = doc.get("packages").and_then(Value::as_object) {
                    names.extend(map.keys().cloned());
                }
            }
        }
        for entry in std::fs::read_dir(dir.join("search"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Some(doc) = std::fs::read(entry.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                names.extend(parse_search(&doc).into_iter().map(|h| h.name));
            }
        }
        names.sort();
        names.dedup();
        names
    }
}

/// Parses a `/search.json` answer.
pub fn parse_search(doc: &Value) -> Vec<PackagistHit> {
    doc.get("results")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|r| {
                    let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    let name = s("name");
                    (!name.is_empty()).then(|| PackagistHit {
                        description: s("description"),
                        url: s("url"),
                        repository: s("repository"),
                        downloads: r.get("downloads").and_then(Value::as_u64).unwrap_or(0),
                        favers: r.get("favers").and_then(Value::as_u64).unwrap_or(0),
                        name,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parses a Composer v2 metadata document (`p2/<name>.json`): its entries
/// are "minified" (each repeats only what changed since the previous one,
/// `"__unset"` removes a key), newest first.
pub fn parse_p2(doc: &Value, name: &str) -> Option<PackagistPackage> {
    let entries = doc.get("packages")?.get(name)?.as_array()?;
    let mut current = serde_json::Map::new();
    let mut versions = Vec::new();
    let mut newest: Option<serde_json::Map<String, Value>> = None;
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        for (k, v) in obj {
            if v.as_str() == Some("__unset") {
                current.remove(k);
            } else {
                current.insert(k.clone(), v.clone());
            }
        }
        let Some(version) = current.get("version").and_then(Value::as_str) else {
            continue;
        };
        if ComposerVersion::parse(version).is_some_and(|v| v.branch.is_none()) {
            versions.push(version.to_string());
            if newest.is_none() {
                newest = Some(current.clone());
            }
        }
    }
    let newest = newest.unwrap_or(current);
    let s = |k: &str| newest.get(k).and_then(Value::as_str).map(str::to_string);
    let mut sorted: Vec<(ComposerVersion, String)> = versions
        .into_iter()
        .filter_map(|v| ComposerVersion::parse(&v).map(|p| (p, v)))
        .collect();
    sorted.sort_by(|a, b| b.0.cmp(&a.0));
    sorted.dedup_by(|a, b| a.0 == b.0);
    Some(PackagistPackage {
        name: name.to_string(),
        description: s("description").unwrap_or_default(),
        homepage: s("homepage").filter(|h| !h.is_empty()),
        source: newest
            .get("source")
            .and_then(|src| src.get("url"))
            .and_then(Value::as_str)
            .map(|u| u.trim_end_matches(".git").to_string()),
        license: newest
            .get("license")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        versions: sorted.into_iter().map(|(_, v)| v).collect(),
        abandoned: match newest.get("abandoned") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Bool(true)) => Some(String::new()),
            _ => None,
        },
    })
}

/// Ranks package names for a query: exact, then `vendor/` or name prefix,
/// then substring matches; shorter names first.
pub fn rank_names(query: &str, names: &[String], limit: usize) -> Vec<String> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u8, usize, &String)> = names
        .iter()
        .filter_map(|name| {
            let n = name.to_ascii_lowercase();
            let package = n.split('/').nth(1).unwrap_or("");
            let score = if n == q {
                0
            } else if n.starts_with(&q) {
                1
            } else if package.starts_with(&q) {
                2
            } else if n.contains(&q) {
                3
            } else {
                return None;
            };
            Some((score, n.len(), name))
        })
        .collect();
    scored.sort();
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, n)| n.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const P2: &str = r#"{"packages": {"monolog/monolog": [
        {"name": "monolog/monolog", "version": "3.5.0", "description": "Sends your logs",
         "homepage": "https://github.com/Seldaek/monolog", "license": ["MIT"],
         "source": {"url": "https://github.com/Seldaek/monolog.git", "type": "git"}},
        {"version": "3.4.0"},
        {"version": "3.0.0-RC1", "homepage": "__unset"},
        {"version": "2.9.2", "description": "Old description"},
        {"version": "dev-main"}
    ]}, "minified": "composer/2.0"}"#;

    #[test]
    fn parses_minified_metadata() {
        let doc: Value = serde_json::from_str(P2).unwrap();
        let p = parse_p2(&doc, "monolog/monolog").unwrap();
        assert_eq!(p.versions, ["3.5.0", "3.4.0", "3.0.0-RC1", "2.9.2"]);
        assert_eq!(p.description, "Sends your logs");
        assert_eq!(
            p.homepage.as_deref(),
            Some("https://github.com/Seldaek/monolog")
        );
        assert_eq!(
            p.source.as_deref(),
            Some("https://github.com/Seldaek/monolog")
        );
        assert_eq!(p.latest_stable(), Some("3.5.0"));
        assert_eq!(p.url(), "https://packagist.org/packages/monolog/monolog");
        assert!(parse_p2(&doc, "other/pkg").is_none());
    }

    #[test]
    fn parses_search_and_ranks_names() {
        let doc: Value = serde_json::from_str(
            r#"{"results": [{"name": "monolog/monolog", "description": "Logs", "url": "u", "repository": "r", "downloads": 10, "favers": 2}, {"description": "no name"}], "total": 1}"#,
        )
        .unwrap();
        let hits = parse_search(&doc);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].downloads, 10);
        let names: Vec<String> = ["psr/log", "monolog/monolog", "acme/log-viewer", "x/catalog"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            rank_names("log", &names, 10),
            ["psr/log", "acme/log-viewer", "x/catalog", "monolog/monolog"]
        );
        assert_eq!(rank_names("psr/log", &names, 10), ["psr/log"]);
        assert!(rank_names(" ", &names, 10).is_empty());
    }

    /// Unreachable endpoints: answers come from the cache, however old.
    #[test]
    fn falls_back_to_the_cache_offline() {
        let dir = tempfile::tempdir().unwrap();
        let offline = Packagist::with(
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            Some(dir.path().to_path_buf()),
        );
        assert!(offline.package("monolog/monolog").is_err());
        assert!(offline.search("mono", 5).is_err());
        std::fs::create_dir_all(dir.path().join("p2")).unwrap();
        std::fs::write(dir.path().join("p2/monolog~monolog.json"), P2).unwrap();
        let (p, freshness) = offline.package("Monolog/Monolog").unwrap();
        // Fresh by age: served from the cache without a request.
        assert_eq!(freshness, Freshness::Live);
        assert_eq!(p.versions[0], "3.5.0");
        let (hits, freshness) = offline.search("mono", 5).unwrap();
        assert_eq!(freshness, Freshness::Offline);
        assert_eq!(hits[0].name, "monolog/monolog");
        assert_eq!(hits[0].description, "Sends your logs");
        assert_eq!(offline.cached_names(), ["monolog/monolog"]);
        assert!(offline.package("not a name").is_err());
        // Stale entries are still used when the network fails.
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 86_400);
        let f = std::fs::File::options()
            .write(true)
            .open(dir.path().join("p2/monolog~monolog.json"))
            .unwrap();
        f.set_modified(old).unwrap();
        assert_eq!(
            offline.package("monolog/monolog").unwrap().1,
            Freshness::Offline
        );
    }

    /// Real Packagist: `RUSTPHP_NETWORK_TESTS=1 cargo test -p rustphp-packages packagist`.
    #[test]
    fn talks_to_packagist() {
        if std::env::var_os("RUSTPHP_NETWORK_TESTS").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let client = Packagist {
            cache_dir: Some(dir.path().to_path_buf()),
            ..Packagist::default()
        };
        let (hits, freshness) = client.search("monolog", 5).unwrap();
        assert_eq!(freshness, Freshness::Live);
        assert!(hits.iter().any(|h| h.name == "monolog/monolog"), "{hits:?}");
        let (p, _) = client.package("monolog/monolog").unwrap();
        assert!(p.versions.iter().any(|v| v == "3.5.0"));
        assert!(p.latest_stable().is_some());
        assert!(client
            .package("rustphp/definitely-not-a-package-xyz")
            .is_err());
    }
}
