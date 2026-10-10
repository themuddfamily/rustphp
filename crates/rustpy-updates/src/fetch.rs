//! Reading the release list from the GitHub Releases API
//! (`GET /repos/{owner}/{repo}/releases`).
//!
//! Every failure maps to a [`FetchError`] with a calm message: a private repository (404),
//! GitHub's anonymous rate limit (403/429) or no connection are normal situations for an
//! update check, not errors to alarm the user with.

use std::io::Read;
use std::time::Duration;

use crate::release::{parse_releases, Release};

/// The repository RustPy releases are published in.
pub const DEFAULT_REPOSITORY: &str = "themuddfamily/rustpy";

/// Why the release list could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// The "Releases" setting is neither `owner/name` nor a usable URL.
    BadSetting(String),
    /// HTTP 404: no such repository, a private one, or no releases yet.
    NotFound,
    /// HTTP 401, 403 or 429. `rate_limited` when GitHub's request limit is used up;
    /// `reset_at` is the Unix time when it resets.
    Refused { status: u16, rate_limited: bool, reset_at: Option<i64> },
    /// Another HTTP status.
    Status(u16),
    /// No answer: offline, DNS, proxy, TLS or a timeout.
    Offline(String),
    /// The answer is not a release list.
    Invalid(String),
}

impl FetchError {
    /// Whether the server answered, so that the check counts as done for today.
    pub fn reached_server(&self) -> bool {
        !matches!(self, FetchError::Offline(_) | FetchError::BadSetting(_))
    }

    /// A calm, user-facing explanation.
    pub fn message(&self) -> String {
        match self {
            FetchError::BadSetting(s) => format!("\"{s}\" is not a GitHub repository (owner/name) or a releases URL. Change it in Settings › Appearance & Behavior › System Settings › Updates."),
            FetchError::NotFound => "No published releases were found. The release repository may be private, or it has no releases yet.".into(),
            FetchError::Refused { rate_limited: true, .. } => "GitHub's limit for anonymous requests from this network has been reached for now. RustPy will check again later.".into(),
            FetchError::Refused { status, .. } => format!("The release server declined the request (HTTP {status}). The release repository may be private."),
            FetchError::Status(code) => format!("The release server is not available right now (HTTP {code}). Please try again later."),
            FetchError::Offline(_) => "Could not connect to the update server. Check your internet connection and proxy settings, then try again.".into(),
            FetchError::Invalid(_) => "The update server sent an answer that is not a release list.".into(),
        }
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Offline(detail) | FetchError::Invalid(detail) => write!(f, "{} ({detail})", self.message()),
            _ => f.write_str(&self.message()),
        }
    }
}

/// `owner` and `name` from `owner/name[/…]`; `.git` is dropped from the name.
fn owner_and_name(path: &str, exact: bool) -> Option<(&str, &str)> {
    let mut parts = path.trim_matches('/').split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if exact && parts.next().is_some() {
        return None;
    }
    let name = name.strip_suffix(".git").unwrap_or(name);
    let valid = |s: &str| !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (valid(owner) && valid(name)).then_some((owner, name))
}

/// The API URL of the release list for the "Releases" setting:
///
/// * empty: the default repository ([`DEFAULT_REPOSITORY`]);
/// * `owner/name`;
/// * a repository page, `https://github.com/owner/name` (also with `.git` or `/releases…`);
/// * an API URL, used as is: `https://api.github.com/repos/owner/name/releases`, or GitHub
///   Enterprise's `https://ghe.example.com/api/v3/repos/owner/name/releases`;
/// * a GitHub Enterprise repository page, `https://ghe.example.com/owner/name`.
pub fn releases_api_url(setting: &str) -> Result<String, FetchError> {
    let s = setting.trim();
    let bad = || FetchError::BadSetting(s.to_string());
    if s.is_empty() {
        return releases_api_url(DEFAULT_REPOSITORY);
    }
    let Some((scheme, rest)) = s.split_once("://") else {
        let (owner, name) = owner_and_name(s, true).ok_or_else(bad)?;
        return Ok(format!("https://api.github.com/repos/{owner}/{name}/releases"));
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return Err(bad());
    }
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = path.split(['?', '#']).next().unwrap_or("");
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(bad());
    }
    if host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com") {
        let (owner, name) = owner_and_name(path, false).ok_or_else(bad)?;
        return Ok(format!("https://api.github.com/repos/{owner}/{name}/releases"));
    }
    if let Some(idx) = path.find("repos/").filter(|&i| i == 0 || path[..i].ends_with('/')) {
        // An API URL: keep the host and prefix, normalize the tail to `/releases`.
        let (owner, name) = owner_and_name(&path[idx + "repos/".len()..], false).ok_or_else(bad)?;
        return Ok(format!("{scheme}://{host}/{}repos/{owner}/{name}/releases", &path[..idx]));
    }
    let (owner, name) = owner_and_name(path, false).ok_or_else(bad)?;
    Ok(format!("{scheme}://{host}/api/v3/repos/{owner}/{name}/releases"))
}

/// The web page listing the releases ("Release Notes" links, and the download fallback).
pub fn releases_page_url(setting: &str) -> String {
    let api = releases_api_url(setting).or_else(|_| releases_api_url("")).unwrap_or_default();
    if let Some(rest) = api.strip_prefix("https://api.github.com/repos/") {
        return format!("https://github.com/{rest}");
    }
    match api.split_once("/api/v3/repos/") {
        Some((base, rest)) => format!("{base}/{rest}"),
        None => api,
    }
}

/// Maps an HTTP error status and GitHub's `x-ratelimit-remaining` / `x-ratelimit-reset`
/// headers to a [`FetchError`].
pub fn classify_status(status: u16, ratelimit_remaining: Option<&str>, ratelimit_reset: Option<&str>) -> FetchError {
    match status {
        404 | 410 => FetchError::NotFound,
        401 | 403 | 429 => FetchError::Refused { status, rate_limited: status == 429 || ratelimit_remaining.map(str::trim) == Some("0"), reset_at: ratelimit_reset.and_then(|r| r.trim().parse().ok()) },
        _ => FetchError::Status(status),
    }
}

// The HTTP agent of the update check. (A shared, proxy- and certificate-aware agent for
// the whole IDE can replace this one.)
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .try_proxy_from_env(true)
        .user_agent(concat!("RustPy/", env!("CARGO_PKG_VERSION"), " (update check; +https://github.com/themuddfamily/rustpy)"))
        .build()
}

/// Reads the release list from `api_url` (see [`releases_api_url`]). Blocks for up to
/// about 20 seconds: call it from a background thread.
pub fn fetch_releases(api_url: &str) -> Result<Vec<Release>, FetchError> {
    let url = if api_url.contains('?') { api_url.to_string() } else { format!("{api_url}?per_page=50") };
    match agent().get(&url).set("Accept", "application/vnd.github+json").set("X-GitHub-Api-Version", "2022-11-28").call() {
        Ok(resp) => {
            let mut text = String::new();
            resp.into_reader().take(16 * 1024 * 1024).read_to_string(&mut text).map_err(|e| FetchError::Offline(e.to_string()))?;
            parse_releases(&text).map_err(FetchError::Invalid)
        }
        Err(ureq::Error::Status(code, resp)) => Err(classify_status(code, resp.header("x-ratelimit-remaining"), resp.header("x-ratelimit-reset"))),
        Err(ureq::Error::Transport(t)) => Err(FetchError::Offline(t.to_string())),
    }
}

/// A stand-in for [`fetch_releases`] in headless test runs: `spec` is the path of a
/// Releases API JSON file, or `offline`, `http:<status>` or `ratelimit` to act out a failure.
pub fn fetch_from_test_feed(spec: &str) -> Result<Vec<Release>, FetchError> {
    let spec = spec.trim();
    if spec == "offline" {
        return Err(FetchError::Offline("simulated".into()));
    }
    if spec == "ratelimit" {
        return Err(classify_status(403, Some("0"), None));
    }
    if let Some(code) = spec.strip_prefix("http:").and_then(|c| c.parse::<u16>().ok()) {
        return Err(classify_status(code, None, None));
    }
    let text = std::fs::read_to_string(spec).map_err(|e| FetchError::Offline(format!("{spec}: {e}")))?;
    parse_releases(&text).map_err(FetchError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_urls_from_the_setting() {
        let api = |s: &str| releases_api_url(s).unwrap_or_else(|e| panic!("{s:?}: {e:?}"));
        assert_eq!(api(""), "https://api.github.com/repos/themuddfamily/rustpy/releases");
        assert_eq!(api(" acme/ide "), "https://api.github.com/repos/acme/ide/releases");
        assert_eq!(api("https://github.com/acme/ide"), "https://api.github.com/repos/acme/ide/releases");
        assert_eq!(api("https://github.com/acme/ide.git"), "https://api.github.com/repos/acme/ide/releases");
        assert_eq!(api("https://github.com/acme/ide/releases/tag/v1.0.0"), "https://api.github.com/repos/acme/ide/releases");
        assert_eq!(api("https://api.github.com/repos/acme/ide/releases"), "https://api.github.com/repos/acme/ide/releases");
        assert_eq!(api("https://api.github.com/repos/acme/ide"), "https://api.github.com/repos/acme/ide/releases");
        assert_eq!(api("https://ghe.example.com/api/v3/repos/team/ide/releases?per_page=5"), "https://ghe.example.com/api/v3/repos/team/ide/releases");
        assert_eq!(api("https://ghe.example.com/team/ide"), "https://ghe.example.com/api/v3/repos/team/ide/releases");
        assert_eq!(api("http://localhost:8080/repos/a/b/releases"), "http://localhost:8080/repos/a/b/releases");
        for bad in ["acme", "acme/ide/extra", "ftp://github.com/a/b", "https://github.com/acme", "https:///a/b", "a b/c", "../x"] {
            assert!(matches!(releases_api_url(bad), Err(FetchError::BadSetting(_))), "{bad:?} accepted");
        }
        assert_eq!(releases_page_url(""), "https://github.com/themuddfamily/rustpy/releases");
        assert_eq!(releases_page_url("https://ghe.example.com/team/ide"), "https://ghe.example.com/team/ide/releases");
        assert_eq!(releases_page_url("not a repo"), "https://github.com/themuddfamily/rustpy/releases");
    }

    #[test]
    fn classifies_http_failures_calmly() {
        assert_eq!(classify_status(404, None, None), FetchError::NotFound);
        assert_eq!(classify_status(403, Some("0"), Some("1791623831")), FetchError::Refused { status: 403, rate_limited: true, reset_at: Some(1_791_623_831) });
        assert_eq!(classify_status(403, Some("12"), None), FetchError::Refused { status: 403, rate_limited: false, reset_at: None });
        assert_eq!(classify_status(429, None, None), FetchError::Refused { status: 429, rate_limited: true, reset_at: None });
        assert_eq!(classify_status(502, None, None), FetchError::Status(502));
        assert!(FetchError::NotFound.reached_server());
        assert!(!FetchError::Offline("dns".into()).reached_server());
        for e in [FetchError::NotFound, classify_status(403, Some("0"), None), classify_status(401, None, None), FetchError::Status(500), FetchError::Offline("x".into()), FetchError::Invalid("x".into()), FetchError::BadSetting("x".into())] {
            let m = e.message();
            assert!(!m.is_empty() && !m.to_lowercase().contains("error"), "{m}");
        }
    }

    #[test]
    fn test_feed_acts_out_failures_and_reads_files() {
        assert!(!fetch_from_test_feed("offline").unwrap_err().reached_server());
        assert_eq!(fetch_from_test_feed("http:404"), Err(FetchError::NotFound));
        assert!(matches!(fetch_from_test_feed("ratelimit"), Err(FetchError::Refused { rate_limited: true, .. })));
        let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/github-releases.json");
        assert!(!fetch_from_test_feed(fixture).unwrap().is_empty());
        assert!(matches!(fetch_from_test_feed("/nonexistent/releases.json"), Err(FetchError::Offline(_))));
    }

    /// Needs network access: `cargo test -p rustpy-updates -- --ignored`.
    #[test]
    #[ignore]
    fn reads_a_public_release_list() {
        match fetch_releases(&releases_api_url("BurntSushi/ripgrep").unwrap()) {
            Ok(list) => assert!(list.iter().any(|r| r.version >= crate::Version::parse("14.0.0").unwrap() && !r.assets.is_empty()), "{list:?}"),
            // The anonymous rate limit may be used up on shared networks.
            Err(e) => assert!(matches!(e, FetchError::Refused { .. }), "{e:?}"),
        }
    }
}
