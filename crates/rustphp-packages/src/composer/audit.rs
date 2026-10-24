//! Composer vulnerability check: the packages of `composer.lock` against
//! OSV's Packagist ecosystem and `composer audit --format=json` (Packagist's
//! security advisories database plus FriendsOfPHP), merged per package
//! (one entry per problem: advisories sharing a GHSA/CVE id are combined),
//! with the upgrade each vulnerable package needs.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::constraint::{ComposerVersion, Constraint};
use super::executable::{ComposerAction, ComposerExecutable};
use super::lock::{parse_lock, LockedPackage};
use super::manifest::{ComposerJson, Section};
use crate::vuln::{check_vulnerabilities_in, severity_rank, Ecosystem, Vulnerability};

/// Which database reported an advisory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdvisorySource {
    Osv,
    ComposerAudit,
    Both,
}

/// One advisory for a package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerAdvisory {
    /// The preferred id: `GHSA-*`, else a CVE, else Packagist's `PKSA-*`.
    pub id: String,
    /// Every known id (GHSA, CVE, PKSA, OSV ids).
    pub aliases: Vec<String>,
    pub title: String,
    /// Upper-case level (`CRITICAL` … `LOW`), when known.
    pub severity: Option<String>,
    /// Affected versions as a Composer constraint (`>=2,<2.4.5 || <1.9.1`).
    pub affected: String,
    /// Versions that fix it, oldest first (OSV's `fixed` events, or the
    /// exclusive upper bounds of the affected ranges).
    pub fixed_versions: Vec<String>,
    pub link: Option<String>,
    pub source: AdvisorySource,
}

impl ComposerAdvisory {
    /// Whether `version` is affected (unknown ranges affect everything).
    pub fn affects(&self, version: &str) -> bool {
        if self.affected.trim().is_empty() {
            return true;
        }
        match Constraint::parse(&self.affected) {
            Ok(c) => c.matches_str(version),
            Err(_) => true,
        }
    }
}

/// The vulnerable packages of a project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReport {
    pub packages: Vec<VulnerablePackage>,
    /// Abandoned packages and their suggested replacement.
    pub abandoned: Vec<(String, Option<String>)>,
    /// Problems with one of the sources (the other one may still have
    /// answered), e.g. `OSV: cannot reach OSV …`.
    pub errors: Vec<String>,
}

/// A locked package with known vulnerabilities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VulnerablePackage {
    pub name: String,
    pub version: String,
    pub dev: bool,
    /// Most severe first.
    pub advisories: Vec<ComposerAdvisory>,
    /// The oldest fixed version that clears every advisory, if any.
    pub upgrade_to: Option<String>,
}

impl VulnerablePackage {
    /// The fix: `composer require [--dev] pkg:^fixed` (`None` without a
    /// known fixed version).
    pub fn upgrade_action(&self, manifest: Option<&ComposerJson>) -> Option<ComposerAction> {
        let dev = match manifest.and_then(|m| m.section_of(&self.name)) {
            Some(Section::RequireDev) => true,
            Some(Section::Require) => false,
            None => self.dev,
        };
        Some(super::executable::upgrade_action(
            &self.name,
            self.upgrade_to.as_deref()?,
            dev,
        ))
    }
}

/// Advisories per package and abandoned packages (with their replacement).
pub type AuditFindings = (
    Vec<(String, Vec<ComposerAdvisory>)>,
    Vec<(String, Option<String>)>,
);

/// Parses `composer audit --format=json` output: advisories per package
/// and abandoned packages. Text before the JSON (warnings) is skipped.
pub fn parse_composer_audit(output: &str) -> Result<AuditFindings> {
    let start = output
        .find('{')
        .context("no JSON in composer audit output")?;
    let doc: Value =
        serde_json::from_str(output[start..].trim()).context("cannot parse composer audit JSON")?;
    let mut packages = Vec::new();
    if let Some(map) = doc.get("advisories").and_then(Value::as_object) {
        for (name, list) in map {
            // Composer writes a list, or an object keyed by index.
            let items: Vec<&Value> = match list {
                Value::Array(items) => items.iter().collect(),
                Value::Object(m) => m.values().collect(),
                _ => Vec::new(),
            };
            let advisories: Vec<ComposerAdvisory> =
                items.into_iter().filter_map(audit_advisory).collect();
            if !advisories.is_empty() {
                packages.push((name.to_ascii_lowercase(), advisories));
            }
        }
    }
    let abandoned = doc
        .get("abandoned")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string)))
                .collect()
        })
        .unwrap_or_default();
    Ok((packages, abandoned))
}

fn audit_advisory(a: &Value) -> Option<ComposerAdvisory> {
    let s = |k: &str| {
        a.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let pksa = s("advisoryId");
    let cve = s("cve");
    let ghsa: Vec<String> = a
        .get("sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|src| src.get("remoteId").and_then(Value::as_str))
        .filter(|id| id.starts_with("GHSA-"))
        .map(str::to_string)
        .collect();
    let mut aliases: Vec<String> = ghsa;
    if !cve.is_empty() {
        aliases.push(cve.clone());
    }
    if !pksa.is_empty() {
        aliases.push(pksa.clone());
    }
    let id = aliases.first()?.clone();
    let affected = s("affectedVersions");
    let severity = Some(s("severity").to_ascii_uppercase()).filter(|v| !v.is_empty());
    Some(ComposerAdvisory {
        id,
        aliases,
        title: s("title"),
        severity,
        fixed_versions: upper_bounds(&affected),
        affected,
        link: Some(s("link")).filter(|l| !l.is_empty()),
        source: AdvisorySource::ComposerAudit,
    })
}

/// The exclusive upper bounds (`<x`) of a constraint's alternatives: the
/// versions that leave each affected range.
fn upper_bounds(constraint: &str) -> Vec<String> {
    let mut out: Vec<String> = constraint
        .replace("||", "|")
        .split('|')
        .flat_map(|alt| alt.split([',', ' ']).map(str::trim).collect::<Vec<_>>())
        .filter_map(|part| part.strip_prefix('<').filter(|r| !r.starts_with('=')))
        .map(|v| v.trim().to_string())
        .filter(|v| ComposerVersion::parse(v).is_some())
        .collect();
    out.sort_by_key(|v| ComposerVersion::parse(v));
    out.dedup();
    out
}

/// An OSV advisory in Composer terms (its PEP 440 ranges are valid
/// Composer constraints once joined with `||`).
pub fn from_osv(v: &Vulnerability) -> ComposerAdvisory {
    let affected = v
        .affected_versions
        .iter()
        .map(|spec| spec.replace("==", "="))
        .collect::<Vec<_>>()
        .join(" || ");
    let mut aliases = vec![v.id.clone()];
    if let Some(r) = &v.reference {
        if let Some(ghsa) = r.rsplit('/').next().filter(|x| x.starts_with("GHSA-")) {
            if !aliases.iter().any(|a| a == ghsa) {
                aliases.push(ghsa.to_string());
            }
        }
    }
    ComposerAdvisory {
        id: v.id.clone(),
        aliases,
        title: v.summary.clone(),
        severity: v.severity.clone(),
        affected,
        fixed_versions: v.fixed_versions.clone(),
        link: v.reference.clone().or_else(|| Some(v.osv_url())),
        source: AdvisorySource::Osv,
    }
}

/// Merges the advisories of both sources for one package: entries sharing
/// an id or alias become one (`Both`), keeping the more informative
/// fields. Most severe first, then by id.
pub fn merge_advisories(
    osv: Vec<ComposerAdvisory>,
    audit: Vec<ComposerAdvisory>,
) -> Vec<ComposerAdvisory> {
    let mut out = osv;
    for a in audit {
        let twin = out.iter_mut().find(|o| {
            o.aliases
                .iter()
                .any(|x| a.aliases.iter().any(|y| x.eq_ignore_ascii_case(y)))
        });
        match twin {
            Some(o) => {
                o.source = AdvisorySource::Both;
                for alias in a.aliases {
                    if !o.aliases.iter().any(|x| x.eq_ignore_ascii_case(&alias)) {
                        o.aliases.push(alias);
                    }
                }
                if o.title.is_empty() {
                    o.title = a.title;
                }
                if o.severity.is_none() {
                    o.severity = a.severity;
                }
                if o.affected.is_empty() {
                    o.affected = a.affected;
                }
                if o.fixed_versions.is_empty() {
                    o.fixed_versions = a.fixed_versions;
                }
                if o.link.is_none() {
                    o.link = a.link;
                }
            }
            None => out.push(a),
        }
    }
    for a in &mut out {
        if let Some(ghsa) = a.aliases.iter().find(|x| x.starts_with("GHSA-")) {
            a.id = ghsa.clone();
        }
    }
    let rank = |a: &ComposerAdvisory| severity_rank(a.severity.as_deref().unwrap_or(""));
    out.sort_by(|a, b| rank(b).cmp(&rank(a)).then_with(|| a.id.cmp(&b.id)));
    out
}

/// The oldest fixed version newer than `current` that no advisory affects
/// (stable releases preferred).
pub fn suggested_upgrade(current: &str, advisories: &[ComposerAdvisory]) -> Option<String> {
    let now = ComposerVersion::parse(current)?;
    let mut candidates: Vec<(ComposerVersion, &str)> = advisories
        .iter()
        .flat_map(|a| &a.fixed_versions)
        .filter_map(|f| ComposerVersion::parse(f).map(|v| (v, f.as_str())))
        .filter(|(v, _)| *v > now)
        .collect();
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let clears = |f: &str| advisories.iter().all(|a| !a.affects(f));
    candidates
        .iter()
        .find(|(v, f)| v.is_stable() && clears(f))
        .or_else(|| candidates.iter().find(|(_, f)| clears(f)))
        .map(|(_, f)| f.to_string())
}

/// Builds the report from both sources' findings (`osv` keyed by package
/// name, as [`check_vulnerabilities_in`] returns them).
pub fn build_report(
    locked: &[LockedPackage],
    osv: Vec<(String, Vec<Vulnerability>)>,
    audit: Vec<(String, Vec<ComposerAdvisory>)>,
    abandoned: Vec<(String, Option<String>)>,
    errors: Vec<String>,
) -> AuditReport {
    let mut packages = Vec::new();
    for p in locked {
        let key = p.name.to_ascii_lowercase();
        let from_osv: Vec<ComposerAdvisory> = osv
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(&key))
            .flat_map(|(_, list)| list.iter().map(from_osv))
            .collect();
        let from_audit: Vec<ComposerAdvisory> = audit
            .iter()
            .filter(|(n, _)| *n == key)
            .flat_map(|(_, list)| list.iter().cloned())
            .collect();
        let advisories: Vec<ComposerAdvisory> = merge_advisories(from_osv, from_audit)
            .into_iter()
            .filter(|a| a.affects(&p.version))
            .collect();
        if advisories.is_empty() {
            continue;
        }
        packages.push(VulnerablePackage {
            upgrade_to: suggested_upgrade(&p.version, &advisories),
            name: p.name.clone(),
            version: p.version.clone(),
            dev: p.dev,
            advisories,
        });
    }
    AuditReport {
        packages,
        abandoned,
        errors,
    }
}

/// Checks the project's `composer.lock` against OSV (when `use_osv`) and
/// `composer audit` (when an executable is given). Fails only when the
/// lock cannot be read or every source failed. Blocks on the network;
/// run on a worker thread.
pub fn check_project(
    project: &Path,
    composer: Option<&ComposerExecutable>,
    use_osv: bool,
) -> Result<AuditReport> {
    let lock_path = project.join("composer.lock");
    let text = std::fs::read_to_string(&lock_path)
        .with_context(|| format!("cannot read {}", lock_path.display()))?;
    let locked = parse_lock(&text)?;
    let mut errors = Vec::new();
    let mut answered = false;
    let osv = if use_osv {
        let pairs: Vec<(String, String)> = locked
            .iter()
            .map(|p| (p.name.clone(), p.version.clone()))
            .collect();
        match check_vulnerabilities_in(Ecosystem::Packagist, &pairs) {
            Ok(found) => {
                answered = true;
                found
            }
            Err(e) => {
                errors.push(format!("OSV: {e:#}"));
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    let (audit, abandoned) = match composer {
        Some(exe) => {
            match exe
                .run(project, &ComposerAction::Audit.args())
                .and_then(|(_, out, err)| {
                    parse_composer_audit(&out).with_context(|| err.trim().to_string())
                }) {
                Ok(found) => {
                    answered = true;
                    found
                }
                Err(e) => {
                    errors.push(format!("composer audit: {e:#}"));
                    (Vec::new(), Vec::new())
                }
            }
        }
        None => (Vec::new(), Vec::new()),
    };
    if !answered {
        anyhow::bail!(
            "{}",
            if errors.is_empty() {
                "no vulnerability source is enabled".to_string()
            } else {
                errors.join("; ")
            }
        );
    }
    Ok(build_report(&locked, osv, audit, abandoned, errors))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUDIT: &str = include_str!("../../tests/fixtures/composer/audit-psr7.json");

    fn locked(name: &str, version: &str) -> LockedPackage {
        parse_lock(&format!(
            r#"{{"packages": [{{"name": "{name}", "version": "{version}"}}]}}"#
        ))
        .unwrap()
        .remove(0)
    }

    #[test]
    fn parses_composer_audit_json() {
        let (packages, abandoned) =
            parse_composer_audit(&format!("Some warning\n{AUDIT}")).unwrap();
        assert!(abandoned.is_empty());
        assert_eq!(packages.len(), 1);
        let (name, advisories) = &packages[0];
        assert_eq!(name, "guzzlehttp/psr7");
        assert_eq!(advisories.len(), 5);
        let old = advisories
            .iter()
            .find(|a| a.aliases.iter().any(|x| x == "PKSA-hn62-zkx4-1y5q"))
            .unwrap();
        assert_eq!(old.id, "GHSA-wxmh-65f7-jcvw");
        assert!(old.aliases.iter().any(|x| x == "CVE-2023-29197"));
        assert_eq!(old.affected, ">=2,<2.4.5|<1.9.1");
        assert_eq!(old.fixed_versions, ["1.9.1", "2.4.5"]);
        assert_eq!(old.severity.as_deref(), Some("MEDIUM"));
        assert!(old.affects("2.4.1"));
        assert!(!old.affects("2.4.5"));
        assert!(old.affects("1.9.0"));
        let none =
            parse_composer_audit(r#"{"advisories": [], "abandoned": {"a/b": "c/d", "x/y": null}}"#)
                .unwrap();
        assert!(none.0.is_empty());
        assert_eq!(
            none.1,
            [("a/b".into(), Some("c/d".into())), ("x/y".into(), None)]
        );
        assert!(parse_composer_audit("nothing").is_err());
    }

    #[test]
    fn merges_sources_and_suggests_the_upgrade() {
        let (audit, _) = parse_composer_audit(AUDIT).unwrap();
        let osv = vec![(
            "guzzlehttp/psr7".to_string(),
            vec![Vulnerability {
                id: "GHSA-wxmh-65f7-jcvw".into(),
                summary: "Improper header validation".into(),
                severity: Some("HIGH".into()),
                affected_versions: vec!["<1.9.1".into(), ">=2.0.0,<2.4.5".into()],
                fixed_versions: vec!["1.9.1".into(), "2.4.5".into()],
                reference: Some("https://github.com/advisories/GHSA-wxmh-65f7-jcvw".into()),
            }],
        )];
        let lock = [
            locked("guzzlehttp/psr7", "2.4.1"),
            locked("psr/log", "3.0.0"),
        ];
        let report = build_report(&lock, osv, audit, Vec::new(), Vec::new());
        assert_eq!(report.packages.len(), 1);
        let p = &report.packages[0];
        assert_eq!(p.advisories.len(), 5, "twins merged: {:?}", p.advisories);
        // OSV's HIGH rating sorts the merged entry first.
        assert_eq!(p.advisories[0].id, "GHSA-wxmh-65f7-jcvw");
        assert_eq!(p.advisories[0].source, AdvisorySource::Both);
        assert_eq!(p.advisories[0].affected, "<1.9.1 || >=2.0.0,<2.4.5");
        // Every advisory is cleared from 2.12.3 on.
        assert_eq!(p.upgrade_to.as_deref(), Some("2.12.3"));
        assert_eq!(
            p.upgrade_action(None).unwrap().args(),
            ["require", "guzzlehttp/psr7:^2.12"]
        );
        let manifest =
            ComposerJson::parse(r#"{"require-dev": {"guzzlehttp/psr7": "2.4.1"}}"#).unwrap();
        assert_eq!(
            p.upgrade_action(Some(&manifest)).unwrap().args(),
            ["require", "--dev", "guzzlehttp/psr7:^2.12"]
        );
        // A version past every range has nothing to report.
        let fixed = build_report(
            &[locked("guzzlehttp/psr7", "2.12.3")],
            Vec::new(),
            parse_composer_audit(AUDIT).unwrap().0,
            Vec::new(),
            Vec::new(),
        );
        assert!(fixed.packages.is_empty());
    }

    #[test]
    fn upgrade_suggestions() {
        let adv = |affected: &str, fixed: &[&str]| ComposerAdvisory {
            id: "X".into(),
            aliases: vec!["X".into()],
            title: String::new(),
            severity: None,
            affected: affected.into(),
            fixed_versions: fixed.iter().map(|s| s.to_string()).collect(),
            link: None,
            source: AdvisorySource::ComposerAudit,
        };
        let list = [adv("<1.5", &["1.5"]), adv(">=1.5,<1.6.2", &["1.6.2"])];
        assert_eq!(suggested_upgrade("1.4", &list).as_deref(), Some("1.6.2"));
        assert_eq!(suggested_upgrade("1.4", &[adv("*", &[])]), None);
        assert_eq!(
            upper_bounds(">=2,<2.4.5|<1.9.1 || <=3.0"),
            ["1.9.1", "2.4.5"]
        );
    }
}
