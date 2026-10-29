//! Composer versions and version constraints (`^1.2`, `~1.2.3`, `1.0.*`,
//! `>=1.0 <2.0 || ^3.0`, `1.0 - 2.0`, `dev-main`, `@beta` flags), following
//! `composer/semver`'s normalization and constraint semantics closely
//! enough for validation, "update available" checks and completion.

use std::cmp::Ordering;
use std::fmt;

/// Release stability, least stable first (`patch` releases of a version
/// sort after it, as in Composer).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stability {
    Dev,
    Alpha,
    Beta,
    RC,
    Stable,
    Patch,
}

impl Stability {
    /// Parses a stability name as used in `minimum-stability` and `@flags`.
    pub fn parse(name: &str) -> Option<Stability> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "dev" => Stability::Dev,
            "alpha" | "a" => Stability::Alpha,
            "beta" | "b" => Stability::Beta,
            "rc" => Stability::RC,
            "stable" => Stability::Stable,
            "patch" | "pl" | "p" => Stability::Patch,
            _ => return None,
        })
    }

    /// The `minimum-stability` names Composer accepts.
    pub const NAMES: [&'static str; 5] = ["stable", "RC", "beta", "alpha", "dev"];
}

/// A normalized Composer version (`1.2.3.0-beta2`) or a branch (`dev-main`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ComposerVersion {
    /// Four numeric parts (`1.2` is `1.2.0.0`).
    pub parts: [u64; 4],
    pub stability: Stability,
    /// The number after the stability (`beta2` → 2).
    pub stability_number: u64,
    /// `Some(name)` for branch versions (`dev-main`); they do not compare by
    /// number.
    pub branch: Option<String>,
}

impl ComposerVersion {
    /// Parses and normalizes a version the way Composer does: a leading `v`
    /// is dropped, missing parts are zero, `-alpha1`/`.beta`/`RC2`/`-p1`/
    /// `-dev` suffixes set the stability, `1.x-dev` / `1.2.x-dev` are dev
    /// versions of the next numbers' range start, and `dev-<branch>` is a
    /// branch. Build metadata (`+…`) is ignored. `None` when invalid.
    pub fn parse(text: &str) -> Option<ComposerVersion> {
        let text = text.trim();
        let text = text.split('+').next().unwrap_or("").trim();
        if text.is_empty() {
            return None;
        }
        if let Some(branch) = text
            .strip_prefix("dev-")
            .or_else(|| text.strip_prefix("DEV-"))
        {
            if branch.is_empty() || branch.contains(char::is_whitespace) {
                return None;
            }
            return Some(ComposerVersion {
                parts: [0; 4],
                stability: Stability::Dev,
                stability_number: 0,
                branch: Some(branch.to_string()),
            });
        }
        let lower = text.to_ascii_lowercase();
        let rest = lower
            .strip_prefix('v')
            .filter(|r| r.starts_with(|c: char| c.is_ascii_digit()))
            .unwrap_or(&lower);
        // `1.x-dev`, `2.1.x-dev`, `1.*-dev` branch aliases.
        if let Some(head) = rest
            .strip_suffix("-dev")
            .or_else(|| rest.strip_suffix(".dev"))
        {
            let wildcard = head
                .strip_suffix(".x")
                .or_else(|| head.strip_suffix(".*"))
                .or_else(|| head.strip_suffix(".X"));
            if let Some(numbers) = wildcard {
                let parts = parse_numbers(numbers)?;
                return Some(ComposerVersion {
                    parts: pad(&parts, u64::MAX),
                    stability: Stability::Dev,
                    stability_number: 0,
                    branch: None,
                });
            }
        }
        let digits_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let (numbers, suffix) = rest.split_at(digits_end);
        let numbers = numbers.trim_end_matches('.');
        let parts = parse_numbers(numbers)?;
        if parts.len() > 4 {
            return None;
        }
        let (stability, stability_number) = parse_suffix(suffix)?;
        Some(ComposerVersion {
            parts: pad(&parts, 0),
            stability,
            stability_number,
            branch: None,
        })
    }

    /// Whether this is a final release (`stable` or a patch release).
    pub fn is_stable(&self) -> bool {
        self.branch.is_none() && self.stability >= Stability::Stable
    }

    fn with_stability(mut self, stability: Stability) -> ComposerVersion {
        self.stability = stability;
        self.stability_number = 0;
        self
    }

    /// The first version of the next release of part `index` (`1.2.3`,
    /// index 1 → `1.3.0.0-dev`).
    fn bump(&self, index: usize) -> ComposerVersion {
        let mut parts = self.parts;
        parts[index] = parts[index].saturating_add(1);
        for p in parts.iter_mut().skip(index + 1) {
            *p = 0;
        }
        ComposerVersion {
            parts,
            stability: Stability::Dev,
            stability_number: 0,
            branch: None,
        }
    }
}

impl fmt::Display for ComposerVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(branch) = &self.branch {
            return write!(f, "dev-{branch}");
        }
        let [a, b, c, d] = self.parts;
        write!(f, "{a}.{b}.{c}.{d}")?;
        let suffix = match self.stability {
            Stability::Stable => return Ok(()),
            Stability::Dev => "dev",
            Stability::Alpha => "alpha",
            Stability::Beta => "beta",
            Stability::RC => "RC",
            Stability::Patch => "patch",
        };
        write!(f, "-{suffix}")?;
        if self.stability_number > 0 {
            write!(f, "{}", self.stability_number)?;
        }
        Ok(())
    }
}

impl PartialOrd for ComposerVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ComposerVersion {
    /// Numeric versions in release order; branches sort before every
    /// numeric version, by name.
    fn cmp(&self, other: &Self) -> Ordering {
        match (&self.branch, &other.branch) {
            (Some(a), Some(b)) => a.cmp(b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => self
                .parts
                .cmp(&other.parts)
                .then(self.stability.cmp(&other.stability))
                .then(self.stability_number.cmp(&other.stability_number)),
        }
    }
}

fn parse_numbers(text: &str) -> Option<Vec<u64>> {
    if text.is_empty() {
        return None;
    }
    text.split('.')
        .map(|p| {
            (!p.is_empty() && p.len() <= 18 && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect()
}

fn pad(parts: &[u64], fill: u64) -> [u64; 4] {
    let mut out = [fill; 4];
    for (o, p) in out.iter_mut().zip(parts) {
        *o = *p;
    }
    if fill == u64::MAX {
        // `1.x-dev` means the dev line of `1.9999999.9999999.9999999`.
        for o in out.iter_mut().skip(parts.len()) {
            *o = 9_999_999;
        }
    }
    out
}

/// `-beta2`, `.RC1`, `alpha`, `-p1`, `-dev`, `` → stability and number.
fn parse_suffix(suffix: &str) -> Option<(Stability, u64)> {
    let s = suffix.trim_start_matches(['-', '.', '_']);
    if s.is_empty() {
        return Some((Stability::Stable, 0));
    }
    let name_end = s
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(s.len());
    let (name, rest) = s.split_at(name_end);
    let stability = match name {
        "stable" => Stability::Stable,
        "rc" => Stability::RC,
        "beta" | "b" => Stability::Beta,
        "alpha" | "a" => Stability::Alpha,
        "patch" | "pl" | "p" => Stability::Patch,
        "dev" => return rest.is_empty().then_some((Stability::Dev, 0)),
        _ => return None,
    };
    let rest = rest.trim_start_matches('.');
    // `1.0.0-beta2-dev`: a dev version of the pre-release.
    let (number, dev) = match rest.strip_suffix("-dev") {
        Some(n) => (n, true),
        None => (rest, false),
    };
    let number = if number.is_empty() {
        0
    } else {
        number.parse().ok()?
    };
    Some((if dev { Stability::Dev } else { stability }, number))
}

/// A comparison against one version.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Op {
    Eq,
    /// Inline `dev-branch as 1.x-dev`: the original branch is matched, while
    /// the alias prevents proving an intersection empty without resolver data.
    Alias,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Simple {
    op: Op,
    version: ComposerVersion,
    /// The numeric branch named by an inline alias; never inferred without
    /// the matching package/version entry in composer.lock.
    alias: Option<ComposerVersion>,
}

impl Simple {
    fn matches(&self, v: &ComposerVersion) -> bool {
        // Branches only match `==`/`!=` against the same branch.
        if self.version.branch.is_some() || v.branch.is_some() {
            return match self.op {
                Op::Eq | Op::Alias => self.version == *v,
                Op::Ne => self.version != *v,
                _ => false,
            };
        }
        let ord = v.cmp(&self.version);
        match self.op {
            Op::Eq | Op::Alias => ord == Ordering::Equal,
            Op::Ne => ord != Ordering::Equal,
            Op::Lt => ord == Ordering::Less,
            Op::Le => ord != Ordering::Greater,
            Op::Gt => ord == Ordering::Greater,
            Op::Ge => ord != Ordering::Less,
        }
    }
}

/// A parsed constraint: alternatives (`||`) of conjunctions (`,` / space).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Constraint {
    alternatives: Vec<Vec<Simple>>,
    /// The original text.
    pub text: String,
}

/// Why a constraint is invalid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstraintError {
    /// The part that could not be parsed.
    pub part: String,
}

impl fmt::Display for ConstraintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid version constraint `{}`", self.part)
    }
}

impl std::error::Error for ConstraintError {}

impl Constraint {
    /// Parses a Composer constraint.
    pub fn parse(text: &str) -> Result<Constraint, ConstraintError> {
        let mut alternatives = Vec::new();
        let source = text.trim();
        if source.is_empty() {
            return Err(ConstraintError {
                part: String::new(),
            });
        }
        for alternative in split_or(source) {
            let alternative = alternative.trim();
            if alternative.is_empty() {
                return Err(ConstraintError {
                    part: source.to_string(),
                });
            }
            let mut all = Vec::new();
            let parts = split_and(alternative);
            let mut index = 0;
            while let Some(part) = parts.get(index) {
                if parts.get(index + 1).map(String::as_str) == Some("as") {
                    let target = parts.get(index + 2).ok_or_else(|| ConstraintError {
                        part: format!("{part} as"),
                    })?;
                    let alias =
                        parse_inline_alias(part, target).ok_or_else(|| ConstraintError {
                            part: format!("{part} as {target}"),
                        })?;
                    all.push(alias);
                    index += 3;
                } else {
                    all.extend(
                        parse_single(part).ok_or_else(|| ConstraintError { part: part.clone() })?,
                    );
                    index += 1;
                }
            }
            alternatives.push(all);
        }
        Ok(Constraint {
            alternatives,
            text: source.to_string(),
        })
    }

    /// Whether `version` satisfies the constraint (stability flags such as
    /// `@dev` are not applied: they only widen what may be installed).
    pub fn matches(&self, version: &ComposerVersion) -> bool {
        self.alternatives
            .iter()
            .any(|all| all.iter().all(|s| s.matches(version)))
    }

    /// [`Constraint::matches`] for a version string; invalid versions never
    /// match.
    pub fn matches_str(&self, version: &str) -> bool {
        ComposerVersion::parse(version).is_some_and(|v| self.matches(&v))
    }

    /// Evaluate an inline alias against a branch and numeric version proven
    /// for this exact package by composer.lock. `None` means no applicable
    /// inline alias: without resolver metadata this remains unknown, not an
    /// unsatisfiable-constraint diagnostic.
    pub fn matches_locked_alias(
        &self,
        source: &ComposerVersion,
        numeric_alias: &ComposerVersion,
    ) -> Option<bool> {
        let declared = self
            .alternatives
            .iter()
            .flatten()
            .any(|simple| simple.op == Op::Alias && simple.version == *source);
        declared.then(|| {
            self.alternatives.iter().any(|all| {
                all.iter().all(|simple| {
                    if simple.op == Op::Alias {
                        simple.version == *source && simple.alias.as_ref() == Some(numeric_alias)
                    } else {
                        simple.matches(numeric_alias)
                    }
                })
            })
        })
    }

    /// Match a provenance-backed provider branch and its comparable alias.
    /// Named-branch tests/exclusions keep the original identity; numeric tests
    /// use the alias. A root inline alias can explicitly choose another numeric
    /// version, independently of the package's published branch-alias default.
    /// This does not implement stability selection or dependency solving.
    pub fn matches_provider_alias(
        &self,
        source: &ComposerVersion,
        numeric: &ComposerVersion,
    ) -> bool {
        self.alternatives.iter().any(|all| {
            let comparable = all
                .iter()
                .find(|simple| simple.op == Op::Alias && simple.version == *source)
                .and_then(|simple| simple.alias.as_ref())
                .unwrap_or(numeric);
            all.iter().all(|simple| {
                if simple.op == Op::Alias {
                    simple.version == *source && simple.alias.as_ref() == Some(comparable)
                } else if simple.version.branch.is_some() {
                    simple.matches(source)
                } else {
                    simple.matches(comparable)
                }
            })
        })
    }

    /// Whether every alternative has contradictory numeric bounds. This is
    /// deliberately conservative: branch aliases and general inequality
    /// exclusions are not enough on their own to prove impossibility. A
    /// singleton range excluded by `!=` is provably empty, however.
    pub fn is_unsatisfiable(&self) -> bool {
        self.alternatives.iter().all(|all| {
            if all
                .iter()
                .any(|s| s.op == Op::Alias || s.version.branch.is_some())
            {
                return false;
            }
            let mut lower: Option<(&ComposerVersion, bool)> = None;
            let mut upper: Option<(&ComposerVersion, bool)> = None;
            for simple in all {
                if matches!(simple.op, Op::Ge | Op::Gt | Op::Eq) {
                    let inclusive = simple.op != Op::Gt;
                    if lower.is_none_or(|(v, included)| {
                        simple.version > *v || (simple.version == *v && !inclusive && included)
                    }) {
                        lower = Some((&simple.version, inclusive));
                    }
                }
                if matches!(simple.op, Op::Le | Op::Lt | Op::Eq) {
                    let inclusive = simple.op != Op::Lt;
                    if upper.is_none_or(|(v, included)| {
                        simple.version < *v || (simple.version == *v && !inclusive && included)
                    }) {
                        upper = Some((&simple.version, inclusive));
                    }
                }
            }
            lower.zip(upper).is_some_and(|((lo, lo_in), (hi, hi_in))| {
                lo > hi
                    || (lo == hi
                        && (!lo_in
                            || !hi_in
                            || all
                                .iter()
                                .any(|simple| simple.op == Op::Ne && simple.version == *lo)))
            })
        })
    }
}

/// Splits on `||` (and the deprecated single `|`).
fn split_or(text: &str) -> Vec<String> {
    text.replace("||", "|")
        .split('|')
        .map(str::to_string)
        .collect()
}

/// Splits a conjunction on `,` and whitespace, keeping `>= 1.0` (an
/// operator followed by a space) and hyphen ranges `1.0 - 2.0` together.
fn split_and(text: &str) -> Vec<String> {
    let tokens: Vec<&str> = text
        .split([',', ' ', '\t'])
        .filter(|t| !t.is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        if matches!(
            t,
            ">=" | "<=" | ">" | "<" | "=" | "==" | "!=" | "<>" | "^" | "~"
        ) && i + 1 < tokens.len()
        {
            out.push(format!("{t}{}", tokens[i + 1]));
            i += 2;
            continue;
        }
        if i + 2 < tokens.len() && tokens[i + 1] == "-" {
            out.push(format!("{t} - {}", tokens[i + 2]));
            i += 3;
            continue;
        }
        out.push(t.to_string());
        i += 1;
    }
    out
}

fn alias_part(part: &str) -> Option<&str> {
    match part.rsplit_once('@') {
        Some((version, flag)) if !version.is_empty() && Stability::parse(flag).is_some() => {
            Some(version)
        }
        Some(_) => None,
        None => Some(part),
    }
}

/// A comparable numeric development branch such as `1.2.x-dev`.
pub(crate) fn numeric_branch_alias(target: &str) -> Option<ComposerVersion> {
    let target = alias_part(target)?.to_ascii_lowercase();
    let head = target
        .strip_suffix(".x-dev")
        .or_else(|| target.strip_suffix(".*-dev"))?;
    let parts = parse_numbers(head)?;
    if !(1..=3).contains(&parts.len()) {
        return None;
    }
    ComposerVersion::parse(&target)
}

/// Composer inline aliases use `dev-branch as 1.0.x-dev`: the right side is
/// a comparable numeric development branch, not an arbitrary release. We
/// retain the source branch for matching and never infer availability of the
/// alias without the package resolver's branch metadata.
fn parse_inline_alias(source: &str, target: &str) -> Option<Simple> {
    let source = ComposerVersion::parse(alias_part(source)?)?;
    if source.stability != Stability::Dev {
        return None;
    }
    let alias = numeric_branch_alias(target)?;
    Some(Simple {
        op: Op::Alias,
        version: source,
        alias: Some(alias),
    })
}

fn ge(v: ComposerVersion) -> Simple {
    Simple {
        op: Op::Ge,
        version: v,
        alias: None,
    }
}

fn lt(v: ComposerVersion) -> Simple {
    Simple {
        op: Op::Lt,
        version: v,
        alias: None,
    }
}

/// Number of numeric parts written (`1.2` → 2), for range ends.
fn written_parts(text: &str) -> usize {
    let t = text.trim().trim_start_matches(['v', 'V']);
    let end = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    t[..end]
        .trim_end_matches('.')
        .split('.')
        .filter(|p| !p.is_empty())
        .count()
}

fn parse_single(part: &str) -> Option<Vec<Simple>> {
    // Stability flags: `^1.0@beta`, `@dev`.
    let (part, flag) = match part.rsplit_once('@') {
        Some((p, f)) => (p.trim(), Some(f)),
        None => (part.trim(), None),
    };
    if let Some(flag) = flag {
        Stability::parse(flag)?;
    }
    if part.is_empty() {
        // A bare `@dev` flag allows anything.
        return flag.map(|_| Vec::new());
    }
    if matches!(part, "*" | "x" | "X" | "*.*" | "x.x") {
        return Some(Vec::new());
    }
    if let Some((low, high)) = part.split_once(" - ") {
        let lower = ComposerVersion::parse(low)?.with_stability_floor();
        let upper_written = written_parts(high);
        let upper = ComposerVersion::parse(high)?;
        // Composer widens a partial upper endpoint (`2` or `2.0`) to
        // the next major/minor, but a fully written `2.0.0` is inclusive.
        // A pre-release endpoint is explicit even with fewer components.
        let upper = if upper_written < 3
            && upper.stability == Stability::Stable
            && upper.branch.is_none()
        {
            lt(upper.bump(upper_written.max(1) - 1))
        } else {
            Simple {
                op: Op::Le,
                version: upper,
                alias: None,
            }
        };
        return Some(vec![ge(lower), upper]);
    }
    if let Some(rest) = part.strip_prefix('^') {
        let v = ComposerVersion::parse(rest)?;
        let written = written_parts(rest);
        // The first non-zero part of those written may not change.
        let index = v.parts[..written.clamp(1, 4)]
            .iter()
            .position(|p| *p != 0)
            .unwrap_or(written.clamp(1, 4) - 1);
        return Some(vec![
            ge(v.clone().with_stability_floor()),
            lt(v.bump(index)),
        ]);
    }
    if let Some(rest) = part.strip_prefix('~') {
        let v = ComposerVersion::parse(rest)?;
        let written = written_parts(rest).clamp(1, 4);
        let index = if written == 1 { 0 } else { written - 2 };
        return Some(vec![
            ge(v.clone().with_stability_floor()),
            lt(v.bump(index)),
        ]);
    }
    // Wildcards `1.2.*`, `1.x`.
    let wildcard = part
        .strip_suffix(".*")
        .or_else(|| part.strip_suffix(".x"))
        .or_else(|| part.strip_suffix(".X"));
    if let Some(head) = wildcard {
        let v = ComposerVersion::parse(head)?;
        let written = written_parts(head).clamp(1, 3);
        return Some(vec![
            ge(v.clone().with_stability(Stability::Dev)),
            lt(v.bump(written - 1)),
        ]);
    }
    let (op, rest) = [
        (">=", Op::Ge),
        ("<=", Op::Le),
        ("<>", Op::Ne),
        ("!=", Op::Ne),
        ("==", Op::Eq),
        (">", Op::Gt),
        ("<", Op::Lt),
        ("=", Op::Eq),
    ]
    .into_iter()
    .find_map(|(prefix, op)| part.strip_prefix(prefix).map(|r| (op, r)))
    .unwrap_or((Op::Eq, part));
    let version = ComposerVersion::parse(rest.trim())?;
    Some(vec![Simple {
        op,
        version,
        alias: None,
    }])
}

impl ComposerVersion {
    /// Range starts include the dev versions of the start (`^1.2` admits
    /// `1.2.0-beta1` when stability allows it).
    fn with_stability_floor(self) -> ComposerVersion {
        if self.stability == Stability::Stable && self.branch.is_none() {
            self.with_stability(Stability::Dev)
        } else {
            self
        }
    }
}

/// The caret constraint Composer writes for `composer require pkg` when it
/// picks `version`: `^1.2` for `1.2.3`, `^0.3.1` for `0.3.1`; pre-releases
/// keep their full version (`^2.0@beta` is not written; `^2.0.0-beta1`).
/// `None` for branches or invalid versions.
pub fn recommended_constraint(version: &str) -> Option<String> {
    let v = ComposerVersion::parse(version)?;
    if v.branch.is_some() {
        return None;
    }
    let [a, b, c, _] = v.parts;
    if !v.is_stable() {
        let text = version.trim().trim_start_matches(['v', 'V']);
        return Some(format!("^{text}"));
    }
    Some(if a == 0 {
        format!("^{a}.{b}.{c}")
    } else {
        format!("^{a}.{b}")
    })
}

/// The newest of `versions` (in any order) matching `constraint`, stable
/// releases only unless `allow_unstable`.
pub fn best_match<'a>(
    constraint: &Constraint,
    versions: impl IntoIterator<Item = &'a str>,
    allow_unstable: bool,
) -> Option<&'a str> {
    versions
        .into_iter()
        .filter_map(|text| ComposerVersion::parse(text).map(|v| (v, text)))
        .filter(|(v, _)| (allow_unstable || v.is_stable()) && constraint.matches(v))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, text)| text)
}

/// The newest stable version among `versions`.
pub fn latest_stable<'a>(versions: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    versions
        .into_iter()
        .filter_map(|text| ComposerVersion::parse(text).map(|v| (v, text)))
        .filter(|(v, _)| v.is_stable())
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, text)| text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> ComposerVersion {
        ComposerVersion::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    fn ok(constraint: &str, version: &str) -> bool {
        Constraint::parse(constraint)
            .unwrap_or_else(|e| panic!("{e}"))
            .matches(&v(version))
    }

    #[test]
    fn normalizes_versions() {
        assert_eq!(v("1.2").to_string(), "1.2.0.0");
        assert_eq!(v("v5.4.1").to_string(), "5.4.1.0");
        assert_eq!(v("1.0.0-beta2").to_string(), "1.0.0.0-beta2");
        assert_eq!(v("1.0.0RC1").to_string(), "1.0.0.0-RC1");
        assert_eq!(v("1.0.0-p1").to_string(), "1.0.0.0-patch1");
        assert_eq!(v("2.1.x-dev").to_string(), "2.1.9999999.9999999-dev");
        assert_eq!(v("dev-main").to_string(), "dev-main");
        assert_eq!(v("1.0+build.5"), v("1.0"));
        for bad in ["", "abc", "1.2.3.4.5", "1.0-foo", "dev-", "1..2"] {
            assert!(ComposerVersion::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn orders_versions() {
        let mut list = vec![
            v("1.0.0"),
            v("1.0.0-beta1"),
            v("1.0.0-alpha3"),
            v("1.0.0-RC1"),
            v("1.0.0-p1"),
            v("0.9"),
            v("1.0.0-dev"),
            v("dev-main"),
            v("1.10"),
            v("1.2"),
        ];
        list.sort();
        let text: Vec<String> = list.iter().map(|v| v.to_string()).collect();
        assert_eq!(
            text,
            [
                "dev-main",
                "0.9.0.0",
                "1.0.0.0-dev",
                "1.0.0.0-alpha3",
                "1.0.0.0-beta1",
                "1.0.0.0-RC1",
                "1.0.0.0",
                "1.0.0.0-patch1",
                "1.2.0.0",
                "1.10.0.0"
            ]
        );
    }

    #[test]
    fn caret_and_tilde() {
        assert!(ok("^1.2.3", "1.2.3"));
        assert!(ok("^1.2.3", "1.9.0"));
        assert!(!ok("^1.2.3", "2.0.0"));
        assert!(!ok("^1.2.3", "1.2.2"));
        assert!(ok("^0.3", "0.3.9"));
        assert!(!ok("^0.3", "0.4.0"));
        assert!(ok("^0.0.3", "0.0.3"));
        assert!(!ok("^0.0.3", "0.0.4"));
        assert!(!ok("^1.0", "2.0.0-beta1"));
        assert!(ok("~1.2", "1.9"));
        assert!(!ok("~1.2", "2.0"));
        assert!(ok("~1.2.3", "1.2.9"));
        assert!(!ok("~1.2.3", "1.3.0"));
        assert!(ok("~1", "1.5"));
        assert!(!ok("~1", "2.0"));
    }

    #[test]
    fn wildcards_ranges_and_operators() {
        assert!(ok("1.2.*", "1.2.0"));
        assert!(ok("1.2.*", "1.2.99"));
        assert!(!ok("1.2.*", "1.3.0"));
        assert!(ok("*", "0.0.1"));
        assert!(ok(">=1.0 <2.0", "1.5"));
        assert!(!ok(">=1.0 <2.0", "2.0"));
        assert!(ok(">= 1.0, < 2.0", "1.5"));
        assert!(ok("^1.0 || ^2.0", "2.3"));
        assert!(ok("^1.0 | ^2.0", "1.3"));
        assert!(!ok("^1.0 || ^2.0", "3.0"));
        assert!(ok("1.0 - 2.0", "2.0.5"));
        assert!(!ok("1.0 - 2.0", "2.1.0"));
        assert!(ok("1.0.0 - 2.1.0", "2.1.0"));
        assert!(!ok("1.0.0 - 2.1.0", "2.1.1"));
        assert!(ok("1.0 - 2.0.0", "2.0.0"));
        assert!(!ok("1.0 - 2.0.0", "2.0.0-p1"));
        assert!(!ok("1.0 - 2.0.0", "2.0.0.1"));
        assert!(!ok("1.0 - 2.0.0", "2.0.1-beta1"));
        assert!(ok("1.0 - 2.0", "2.0.1"));
        assert!(ok("1.0 - 2.0-beta1", "2.0.0-beta1"));
        assert!(!ok("1.0 - 2.0-beta1", "2.0.0"));
        assert!(ok("!=1.5", "1.4"));
        assert!(!ok("!=1.5", "1.5.0"));
        assert!(ok("1.2.3", "v1.2.3"));
        assert!(ok("^2.0@beta", "2.1.0"));
        assert!(ok("dev-main", "dev-main"));
        assert!(!ok("dev-main", "1.0"));
        assert!(ok("dev-main as 1.0.x-dev", "dev-main"));
        assert!(ok("@dev", "3.0"));
    }

    #[test]
    fn inline_branch_aliases_preserve_source_and_validate_target_grammar() {
        for (constraint, source) in [
            ("dev-main as 1.0.x-dev", "dev-main"),
            ("dev-feature@dev as 1.2.x-dev@dev", "dev-feature"),
            ("1.0.x-dev as 1.1.x-dev", "1.0.x-dev"),
            ("dev-main as 1.*-dev", "dev-main"),
        ] {
            let parsed = Constraint::parse(constraint).unwrap();
            assert!(parsed.matches_str(source), "{constraint}");
            assert!(!parsed.is_unsatisfiable(), "{constraint}");
        }
        // A branch alias needs package metadata; a bare numeric version is
        // not proof that Composer would resolve that package's branch.
        assert!(!ok("dev-main as 1.0.x-dev", "1.0.x-dev"));
        assert!(!ok("dev-main as 1.0.x-dev", "dev-next"));
        for invalid in [
            "dev-main as",
            "as 1.0.x-dev",
            "dev-main as foo",
            "dev-main as dev-feature",
            "dev-main as 1.0.0",
            "1.0.0 as 1.0.x-dev",
            "1.0.x-dev as 1.0.0",
            "dev-main as 1.0.x-dev as 2.0.x-dev",
        ] {
            assert!(Constraint::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn matching_numeric_alias_requires_locked_branch_proof() {
        let source = v("dev-main");
        let numeric = v("1.2.x-dev");
        let constraint = Constraint::parse("dev-main as 1.2.x-dev ^1.2").unwrap();
        assert!(!constraint.matches(&source));
        assert_eq!(
            constraint.matches_locked_alias(&source, &numeric),
            Some(true)
        );
        assert_eq!(
            constraint.matches_locked_alias(&source, &v("2.x-dev")),
            Some(false)
        );
        assert_eq!(
            constraint.matches_locked_alias(&v("dev-next"), &numeric),
            None
        );
        assert_eq!(
            Constraint::parse("^1.2")
                .unwrap()
                .matches_locked_alias(&source, &numeric),
            None
        );
        assert_eq!(
            Constraint::parse("dev-main as 1.2.x-dev >=2")
                .unwrap()
                .matches_locked_alias(&source, &numeric),
            Some(false)
        );
        assert_eq!(
            Constraint::parse("dev-main as 1.2.x-dev >=2 || ^1.2")
                .unwrap()
                .matches_locked_alias(&source, &numeric),
            Some(true)
        );
    }

    #[test]
    fn detects_only_proven_impossible_numeric_intersections() {
        for text in [
            ">=2 <1",
            ">=2 <=1",
            ">1 <=1",
            "1.2 2.0",
            "^3 <2",
            "=1.2 !=1.2",
            ">=1.2 <=1.2 !=1.2.0",
            "=1.2 <>1.2 || >=2 <1",
            "1.0.0-p1 - 1.0.0",
            ">=2 <1 || >4 <3",
        ] {
            assert!(
                Constraint::parse(text).unwrap().is_unsatisfiable(),
                "{text}"
            );
        }
        for text in [
            "^2",
            ">=1 <2",
            ">=2 <1 || ^3",
            "^2 <2",
            "dev-main",
            "!=1.0",
            "=1.2 !=1.2-p1",
            ">=1.2 <=1.2 !=1.2-beta1",
            "=1.2 !=1.2 || ^3",
            "1.0.0-beta1 - 1.0.0",
            "1.0 - 2.0",
            "dev-main as 1.0.x-dev",
            "1.0.x-dev as 1.1.x-dev >=2 <1",
            ">=2 <1 || dev-main as 1.0.x-dev",
            "@dev",
        ] {
            assert!(
                !Constraint::parse(text).unwrap().is_unsatisfiable(),
                "{text}"
            );
        }
    }

    #[test]
    fn rejects_invalid_constraints() {
        for bad in [
            "",
            "^",
            "foo",
            ">=1.0 ||",
            "1.0 @nope",
            "~>1.2",
            "^1.0 garbage",
        ] {
            assert!(Constraint::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn recommends_and_picks_versions() {
        assert_eq!(recommended_constraint("v1.2.3").as_deref(), Some("^1.2"));
        assert_eq!(recommended_constraint("0.3.1").as_deref(), Some("^0.3.1"));
        assert_eq!(
            recommended_constraint("2.0.0-beta1").as_deref(),
            Some("^2.0.0-beta1")
        );
        assert_eq!(recommended_constraint("dev-main"), None);
        let versions = [
            "1.0.0",
            "1.4.2",
            "2.0.0-RC1",
            "1.5.0-beta1",
            "dev-main",
            "v1.3",
        ];
        let c = Constraint::parse("^1.0").unwrap();
        assert_eq!(best_match(&c, versions, false), Some("1.4.2"));
        assert_eq!(best_match(&c, versions, true), Some("1.5.0-beta1"));
        assert_eq!(latest_stable(versions), Some("1.4.2"));
    }
}
