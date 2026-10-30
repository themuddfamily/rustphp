//! Development-provider metadata: preserve the branch and exact source identity
//! that declares an alias, rather than treating an alias as an unrelated tag.
use super::*;
use crate::composer::constraint::{numeric_branch_alias, Constraint, Stability};

pub const MAX_DEVELOPMENT_VERSIONS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagistBranchAlias {
    pub package: String,
    pub branch: String,
    pub alias: String,
    pub source_url: String,
    pub source_reference: String,
}
impl PackagistBranchAlias {
    /// Metadata availability, not an installed-version or dependency-solver
    /// result. Stability preferences and repository priorities remain Composer's.
    pub fn matches(&self, constraint: &Constraint) -> bool {
        if !is_valid_package_name(&self.package)
            || !valid_identity(&self.source_url, &self.source_reference)
        {
            return false;
        }
        let Some(source) = ComposerVersion::parse(&self.branch)
            .filter(|source| source.stability == Stability::Dev)
        else {
            return false;
        };
        let Some(alias) = numeric_branch_alias(&self.alias) else {
            return false;
        };
        valid_alias(&source, &self.branch, &self.alias)
            && constraint.matches_provider_alias(&source, &alias)
    }
}

fn valid_identity(url: &str, reference: &str) -> bool {
    !url.trim().is_empty()
        && url.len() <= 4096
        && !url.contains(['\0', '\n', '\r'])
        && (40..=64).contains(&reference.len())
        && reference.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Compare written numeric prefixes, not normalized wildcard sentinels:
/// ComposerVersion replaces wildcard components with 9999999 for ordering,
/// which is also a legitimate explicitly written numeric component.
fn valid_alias(source: &ComposerVersion, branch: &str, alias: &str) -> bool {
    if source.branch.is_some() {
        return true;
    }
    fn prefix(version: &str) -> Option<Vec<u64>> {
        let lower = version.trim().to_ascii_lowercase();
        let lower = lower.split('+').next()?;
        let head = lower
            .strip_suffix("-dev")
            .or_else(|| lower.strip_suffix(".dev"))?;
        let head = head
            .strip_suffix(".x")
            .or_else(|| head.strip_suffix(".*"))?;
        let head = head.strip_prefix('v').unwrap_or(head);
        head.split('.')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()
    }
    let (Some(prefix), Some(target)) = (prefix(branch), prefix(alias)) else {
        return false;
    };
    prefix.len() < 4 && target.len() > prefix.len() && target.starts_with(&prefix)
}

pub(super) fn branch_alias(
    entry: &serde_json::Map<String, Value>,
    package: &str,
    version: &str,
) -> Option<PackagistBranchAlias> {
    if !entry.get("name")?.as_str()?.eq_ignore_ascii_case(package) {
        return None;
    }
    let source =
        ComposerVersion::parse(version).filter(|version| version.stability == Stability::Dev)?;
    let alias = entry
        .get("extra")?
        .get("branch-alias")?
        .get(version)?
        .as_str()?;
    numeric_branch_alias(alias)?;
    if !valid_alias(&source, version, alias) {
        return None;
    }
    let repository = entry.get("source")?;
    let url = repository.get("url")?.as_str()?;
    let reference = repository.get("reference")?.as_str()?;
    if !valid_identity(url, reference) {
        return None;
    }
    Some(PackagistBranchAlias {
        package: package.into(),
        branch: version.into(),
        alias: alias.into(),
        source_url: url.into(),
        source_reference: reference.into(),
    })
}

impl PackagistPackage {
    pub fn development_proposals(&self) -> Vec<(String, String)> {
        let mut proposals = Vec::new();
        let wildcard = Constraint::parse("*").expect("wildcard constraint");
        for version in &self.dev_versions {
            let aliases: Vec<_> = self
                .branch_aliases
                .iter()
                .filter(|alias| {
                    alias.branch == *version
                        && alias.package.eq_ignore_ascii_case(&self.name)
                        && alias.matches(&wildcard)
                })
                .collect();
            let detail = aliases
                .first()
                .map(|alias| format!("development branch; alias {}", alias.alias))
                .unwrap_or_else(|| "development branch".into());
            proposals.push((version.clone(), detail));
            for alias in aliases {
                if !proposals.iter().any(|(version, _)| *version == alias.alias) {
                    proposals.push((
                        alias.alias.clone(),
                        format!(
                            "alias of {} at {}",
                            alias.branch,
                            alias
                                .source_reference
                                .get(..12)
                                .unwrap_or(&alias.source_reference)
                        ),
                    ));
                }
            }
        }
        proposals
    }

    /// All provenance-backed development branches whose real or alias version
    /// satisfies a constraint. A remote match never proves what is installed.
    pub fn matching_branch_aliases(&self, constraint: &Constraint) -> Vec<&PackagistBranchAlias> {
        self.branch_aliases
            .iter()
            .filter(|alias| {
                alias.package.eq_ignore_ascii_case(&self.name) && alias.matches(constraint)
            })
            .collect()
    }

    pub(super) fn merge_development(&mut self, development: PackagistPackage) {
        for version in development.dev_versions {
            // An authoritative row without an alias revokes older inherited
            // alias metadata for that branch just as an updated alias does.
            self.branch_aliases.retain(|old| old.branch != version);
            if !self.dev_versions.contains(&version) {
                if self.dev_versions.len() >= MAX_DEVELOPMENT_VERSIONS {
                    self.development_truncated = true;
                } else {
                    self.dev_versions.push(version);
                }
            }
        }
        for alias in development.branch_aliases {
            if !self.dev_versions.contains(&alias.branch) {
                continue;
            }
            // Two identities for the same branch are ambiguous; never combine
            // stale release metadata with a different dev-provider commit.
            self.branch_aliases.retain(|old| old.branch != alias.branch);
            self.branch_aliases.push(alias);
        }
        self.development_truncated |= development.development_truncated;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::editing::{version_proposals, CachedPackages};

    fn entry(version: &str, alias: &str) -> Value {
        serde_json::json!({"name":"vendor/library", "version":version,
            "source":{"type":"git", "url":"https://example.invalid/vendor/library.git", "reference":"a".repeat(40)},
            "extra":{"branch-alias":{version:alias}}})
    }
    fn document(entries: Vec<Value>, minified: bool) -> Value {
        let mut doc = serde_json::json!({"packages":{"vendor/library":entries}});
        if minified {
            doc["minified"] = "composer/2.0".into();
        }
        doc
    }

    #[test]
    fn provider_alias_requires_exact_package_branch_source_and_comparable_target() {
        let accepted = parse_p2(
            &document(vec![entry("dev-main", "2.1.x-dev")], false),
            "vendor/library",
        )
        .unwrap();
        assert_eq!(accepted.dev_versions, ["dev-main"]);
        assert!(accepted.versions.is_empty());
        assert_eq!(accepted.branch_aliases[0].source_reference, "a".repeat(40));
        assert!(
            accepted
                .matching_branch_aliases(&Constraint::parse("^2.1@dev").unwrap())
                .len()
                == 1
        );
        for malformed in [
            {
                let mut value = entry("dev-main", "2.1.x-dev");
                value["name"] = "other/library".into();
                value
            },
            {
                let mut value = entry("dev-main", "2.1.x-dev");
                value["source"]["reference"] = "HEAD".into();
                value
            },
            {
                let mut value = entry("dev-main", "2.1.x-dev");
                value["source"]["url"] = "".into();
                value
            },
            {
                let mut value = entry("dev-main", "2.1.x-dev");
                value["extra"]["branch-alias"] = serde_json::json!({"dev-other":"2.1.x-dev"});
                value
            },
            entry("dev-main", "dev-other"),
            entry("dev-main", "2.1.0"),
            entry("2.x-dev", "1.2.x-dev"),
            entry("2.1.x-dev", "2.x-dev"),
        ] {
            assert!(
                parse_p2(&document(vec![malformed], false), "vendor/library")
                    .unwrap()
                    .branch_aliases
                    .is_empty()
            );
        }
        assert_eq!(
            parse_p2(
                &document(vec![entry("2.x-dev", "2.1.x-dev")], false),
                "vendor/library"
            )
            .unwrap()
            .branch_aliases
            .len(),
            1
        );
    }

    #[test]
    fn comparable_alias_prefixes_do_not_confuse_literal_numbers_with_wildcards() {
        for (branch, alias, expected) in [
            ("2.x-dev", "2.1.x-dev", true),
            ("2.1.x-dev", "2.1.3.x-dev", true),
            ("2.*-dev", "2.1.x-dev", true),
            ("v2.X-dev", "2.1.x-dev", true),
            ("2.9999999.x-dev", "2.9999999.1.x-dev", true),
            ("2.9999999.x-dev", "2.1.x-dev", false),
            ("2.1.x-dev", "2.1.x-dev", false),
            ("2.1.x-dev", "2.x-dev", false),
            ("2.x-dev", "3.1.x-dev", false),
            ("2.1.0-dev", "2.1.1.x-dev", false),
        ] {
            let parsed = parse_p2(
                &document(vec![entry(branch, alias)], false),
                "vendor/library",
            )
            .unwrap();
            assert_eq!(
                !parsed.branch_aliases.is_empty(),
                expected,
                "{branch} => {alias}"
            );
        }
    }

    #[test]
    fn minified_inheritance_and_unsets_never_transfer_alias_identity_between_branches() {
        let first = entry("dev-main", "2.x-dev");
        let minified = document(
            vec![
                first.clone(),
                serde_json::json!({"version":"dev-other", "source":{"url":"https://example.invalid/other.git","reference":"b".repeat(40)}}),
                serde_json::json!({"version":"dev-main", "extra":"__unset"}),
            ],
            true,
        );
        let parsed = parse_p2(&minified, "vendor/library").unwrap();
        assert_eq!(parsed.branch_aliases.len(), 1);
        assert_eq!(parsed.branch_aliases[0].branch, "dev-main");
        assert_eq!(parsed.branch_aliases[0].source_reference, "a".repeat(40));
        let unminified = document(
            vec![
                first,
                serde_json::json!({"name":"vendor/library","version":"dev-other"}),
            ],
            false,
        );
        assert_eq!(
            parse_p2(&unminified, "vendor/library")
                .unwrap()
                .branch_aliases
                .len(),
            1
        );
        let versions: Vec<_> = (0..600)
            .map(|i| serde_json::json!({"version":format!("dev-branch-{i}")}))
            .collect();
        let bounded = parse_p2(&document(versions, false), "vendor/library").unwrap();
        assert_eq!(bounded.dev_versions.len(), MAX_DEVELOPMENT_VERSIONS);
        assert!(bounded.development_truncated);
    }

    #[test]
    fn provider_constraints_preserve_named_exclusions_and_root_inline_aliases() {
        let package = parse_p2(
            &document(vec![entry("dev-main", "1.x-dev")], false),
            "vendor/library",
        )
        .unwrap();
        let alias = &package.branch_aliases[0];
        for constraint in [
            "^1@dev",
            "dev-main",
            "dev-other || ^1",
            "dev-main as 2.x-dev >=2",
        ] {
            assert!(
                alias.matches(&Constraint::parse(constraint).unwrap()),
                "{constraint}"
            );
        }
        for constraint in ["^2", "!=dev-main", "dev-other", "dev-main as 2.x-dev <2"] {
            assert!(
                !alias.matches(&Constraint::parse(constraint).unwrap()),
                "{constraint}"
            );
        }
    }

    #[test]
    fn cache_only_completion_merges_dev_provider_and_revokes_stale_aliases() {
        let directory = tempfile::tempdir().unwrap();
        let client = Packagist::with(
            "https://example.invalid",
            "https://example.invalid",
            Some(directory.path().into()),
        );
        write_cached_json(
            &client.cache_file("p2", "vendor/library").unwrap(),
            &document(
                vec![serde_json::json!({"name":"vendor/library","version":"2.0.0"})],
                false,
            ),
        );
        assert!(client.needs_metadata_refresh("vendor/library"));
        let dev = document(vec![entry("dev-main", "2.x-dev")], false);
        write_cached_json(
            &client.cache_file("p2-dev", "vendor/library").unwrap(),
            &dev,
        );
        assert!(!client.needs_metadata_refresh("vendor/library"));
        let dev_path = client.cache_file("p2-dev", "vendor/library").unwrap();
        std::fs::write(&dev_path, "corrupt cache fixture").unwrap();
        assert!(client.needs_metadata_refresh("vendor/library"));
        write_cached_json(&dev_path, &dev);
        let proposals = version_proposals("vendor/library", &CachedPackages(&client));
        assert!(proposals.iter().any(|(version, _)| version == "^2.0"));
        assert!(proposals.iter().any(|(version, _)| version == "dev-main"));
        assert!(proposals
            .iter()
            .any(|(version, detail)| version == "2.x-dev" && detail.contains("dev-main")));
        let mut old_release = parse_p2(&dev, "vendor/library").unwrap();
        let mut replacement = entry("dev-main", "2.x-dev");
        replacement.as_object_mut().unwrap().remove("extra");
        old_release.merge_development(
            parse_p2(&document(vec![replacement], false), "vendor/library").unwrap(),
        );
        assert!(old_release.branch_aliases.is_empty());
        let other = Packagist::with(
            "https://different.invalid",
            "https://different.invalid",
            Some(directory.path().into()),
        );
        assert!(
            other.cached_package("vendor/library").is_none(),
            "repository identities cannot share provider evidence"
        );
        client.record_attempt("vendor/missing");
        assert!(!client.needs_metadata_refresh("vendor/missing"));
    }

    #[test]
    fn local_http_fixture_fetches_separate_dev_metadata_and_preserves_offline_cache() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let development = document(vec![entry("dev-main", "3.x-dev")], false);
        let stable = document(
            vec![serde_json::json!({"name":"vendor/library","version":"3.0.0"})],
            false,
        );
        let server = std::thread::spawn(move || {
            for (path, body) in [
                ("/p2/vendor/library.json", stable),
                ("/p2/vendor/library~dev.json", development),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                    assert!(request.len() <= 16384);
                }
                assert!(String::from_utf8(request)
                    .unwrap()
                    .starts_with(&format!("GET {path} HTTP/1.1")));
                let body = body.to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let url = format!("http://{address}");
        let client = Packagist::with(&url, &url, Some(directory.path().into()));
        let package = client.package("vendor/library").unwrap().0;
        server.join().unwrap();
        assert_eq!(package.versions, ["3.0.0"]);
        assert_eq!(package.branch_aliases[0].alias, "3.x-dev");
        let path = client.cache_file("p2-dev", "vendor/library").unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(7200))
            .unwrap();
        let (package, freshness) = client.package("vendor/library").unwrap();
        assert_eq!(freshness, Freshness::Offline);
        assert_eq!(package.branch_aliases[0].source_reference, "a".repeat(40));
        assert!(
            !client.needs_metadata_refresh("vendor/library"),
            "failed background requests must back off"
        );
    }
}
