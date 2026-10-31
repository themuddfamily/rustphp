//! "Run with PHP debugger" / "Run with the Xdebug profiler" for `.http`
//! requests: the Xdebug trigger cookies merged into the request's `Cookie`
//! header. The IDE's DBGp listener and the Profiler tool window consume the
//! results; this module only shapes the request.
//!
//! Xdebug 3 starts a debug session for a request carrying the `XDEBUG_SESSION`
//! cookie (or `XDEBUG_TRIGGER` for any mode) when `xdebug.start_with_request`
//! is `trigger`; `XDEBUG_PROFILE` triggers the profiler the same way. When
//! `xdebug.trigger_value` restricts the accepted value, the project's trigger
//! value is sent as `XDEBUG_TRIGGER` as well.

use crate::HttpRequest;

/// Which Xdebug feature the request should trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XdebugMode {
    /// `XDEBUG_SESSION=<ide key>`: a DBGp connection to the IDE listener.
    Debug,
    /// `XDEBUG_PROFILE=<ide key>`: a `cachegrind.out.*` snapshot.
    Profile,
}

impl XdebugMode {
    /// The trigger cookie of this mode.
    pub fn cookie_name(self) -> &'static str {
        match self {
            XdebugMode::Debug => "XDEBUG_SESSION",
            XdebugMode::Profile => "XDEBUG_PROFILE",
        }
    }
}

/// The cookies the IDE adds for `mode`: the mode's trigger with the IDE key,
/// plus `XDEBUG_TRIGGER=<trigger>` when the project configures
/// `xdebug.trigger_value` (Xdebug 3 checks that value for every mode).
pub fn xdebug_cookies(
    mode: XdebugMode,
    idekey: &str,
    trigger: Option<&str>,
) -> Vec<(String, String)> {
    let idekey = sanitize_cookie_value(idekey);
    let mut cookies = vec![(mode.cookie_name().to_string(), idekey)];
    if let Some(trigger) = trigger.map(sanitize_cookie_value).filter(|t| !t.is_empty()) {
        cookies.push(("XDEBUG_TRIGGER".to_string(), trigger));
    }
    cookies
}

/// Cookie values are sent verbatim: control characters, separators and
/// whitespace cannot be part of one (RFC 6265 `cookie-octet`).
fn sanitize_cookie_value(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ' ' | ';' | ',' | '"' | '\\' | '='))
        .collect()
}

/// `header` (the value of a `Cookie` header) with `name=value` set: an
/// existing cookie of that name is replaced in place, the others are kept
/// in order and nothing is duplicated.
pub fn merge_cookie(header: &str, name: &str, value: &str) -> String {
    let mut parts: Vec<String> = header
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    let cookie = format!("{name}={value}");
    let mut replaced = false;
    for part in &mut parts {
        if part.split('=').next().map(str::trim) == Some(name) {
            if replaced {
                part.clear();
            } else {
                *part = cookie.clone();
                replaced = true;
            }
        }
    }
    parts.retain(|part| !part.is_empty());
    if !replaced {
        parts.push(cookie);
    }
    parts.join("; ")
}

/// `request` with the Xdebug trigger cookies of `mode` merged into its
/// `Cookie` header (added when the request has none; merged into the first
/// one when it has several, the rest stay as written).
pub fn with_xdebug_cookies(
    mut request: HttpRequest,
    mode: XdebugMode,
    idekey: &str,
    trigger: Option<&str>,
) -> HttpRequest {
    for (name, value) in xdebug_cookies(mode, idekey, trigger) {
        match request
            .headers
            .iter_mut()
            .find(|(header, _)| header.eq_ignore_ascii_case("cookie"))
        {
            Some((_, existing)) => *existing = merge_cookie(existing, &name, &value),
            None => request
                .headers
                .push(("Cookie".into(), format!("{name}={value}"))),
        }
    }
    request
}

/// Whether `request` already carries the trigger cookie of `mode`.
pub fn has_xdebug_cookie(request: &HttpRequest, mode: XdebugMode) -> bool {
    request
        .headers
        .iter()
        .filter(|(header, _)| header.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, value)| value.split(';'))
        .any(|part| part.trim().split('=').next().map(str::trim) == Some(mode.cookie_name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(text: &str) -> HttpRequest {
        crate::parse(text).into_iter().next().expect("one request")
    }

    fn cookie_header(request: &HttpRequest) -> Vec<&str> {
        request
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
            .map(|(_, value)| value.as_str())
            .collect()
    }

    #[test]
    fn debug_cookie_is_added_to_a_request_without_cookies() {
        let debug = with_xdebug_cookies(
            request("GET http://localhost:8000/\n"),
            XdebugMode::Debug,
            "RUSTPHP",
            None,
        );
        assert_eq!(cookie_header(&debug), vec!["XDEBUG_SESSION=RUSTPHP"]);
        assert!(has_xdebug_cookie(&debug, XdebugMode::Debug));
        assert!(!has_xdebug_cookie(&debug, XdebugMode::Profile));
    }

    #[test]
    fn existing_cookies_and_other_headers_are_preserved() {
        let original = request(
            "POST http://localhost:8000/api\nAccept: application/json\ncookie: laravel_session=abc; theme=dark\nContent-Type: application/json\n\n{}\n",
        );
        let debug = with_xdebug_cookies(original.clone(), XdebugMode::Debug, "RUSTPHP", None);
        assert_eq!(
            cookie_header(&debug),
            vec!["laravel_session=abc; theme=dark; XDEBUG_SESSION=RUSTPHP"]
        );
        assert_eq!(
            debug.headers.len(),
            original.headers.len(),
            "no header added"
        );
        assert_eq!(debug.headers[0], original.headers[0]);
        assert_eq!(debug.headers[2], original.headers[2]);
        assert_eq!(debug.body, original.body);
        assert_eq!(debug.method, "POST");
    }

    #[test]
    fn repeated_runs_do_not_duplicate_the_trigger_cookie() {
        let once = with_xdebug_cookies(
            request("GET http://localhost:8000/\nCookie: a=1\n"),
            XdebugMode::Debug,
            "RUSTPHP",
            None,
        );
        let twice = with_xdebug_cookies(once.clone(), XdebugMode::Debug, "RUSTPHP", None);
        assert_eq!(cookie_header(&twice), cookie_header(&once));
        assert_eq!(cookie_header(&twice), vec!["a=1; XDEBUG_SESSION=RUSTPHP"]);
        let rekeyed = with_xdebug_cookies(twice, XdebugMode::Debug, "TEAM", None);
        assert_eq!(cookie_header(&rekeyed), vec!["a=1; XDEBUG_SESSION=TEAM"]);
    }

    #[test]
    fn profile_mode_uses_the_profile_cookie_and_keeps_a_debug_cookie() {
        let profiled = with_xdebug_cookies(
            request("GET http://localhost:8000/\nCookie: XDEBUG_SESSION=old; x=y\n"),
            XdebugMode::Profile,
            "K",
            None,
        );
        assert_eq!(
            cookie_header(&profiled),
            vec!["XDEBUG_SESSION=old; x=y; XDEBUG_PROFILE=K"]
        );
    }

    #[test]
    fn trigger_value_adds_xdebug_trigger_once() {
        let debug = with_xdebug_cookies(
            request("GET http://localhost:8000/\nCookie: XDEBUG_TRIGGER=stale\n"),
            XdebugMode::Debug,
            "RUSTPHP",
            Some("secret"),
        );
        assert_eq!(
            cookie_header(&debug),
            vec!["XDEBUG_TRIGGER=secret; XDEBUG_SESSION=RUSTPHP"]
        );
        let blank = xdebug_cookies(XdebugMode::Profile, "RUSTPHP", Some("  "));
        assert_eq!(
            blank,
            vec![("XDEBUG_PROFILE".to_string(), "RUSTPHP".to_string())]
        );
    }

    #[test]
    fn duplicate_cookie_names_in_the_header_collapse_to_one() {
        assert_eq!(
            merge_cookie(
                "XDEBUG_SESSION=a; b=2; XDEBUG_SESSION=c;",
                "XDEBUG_SESSION",
                "K"
            ),
            "XDEBUG_SESSION=K; b=2"
        );
        assert_eq!(merge_cookie("", "XDEBUG_SESSION", "K"), "XDEBUG_SESSION=K");
    }

    #[test]
    fn cookie_values_cannot_smuggle_separators_or_newlines() {
        let cookies = xdebug_cookies(XdebugMode::Debug, "RUST PHP;\r\nX=1", Some("t,\"v\""));
        assert_eq!(cookies[0].1, "RUSTPHPX1");
        assert_eq!(cookies[1].1, "tv");
    }

    #[test]
    fn only_the_first_cookie_header_receives_the_trigger() {
        let mut two = request("GET http://localhost:8000/\n");
        two.headers.push(("Cookie".into(), "a=1".into()));
        two.headers.push(("Cookie".into(), "b=2".into()));
        let debug = with_xdebug_cookies(two, XdebugMode::Debug, "RUSTPHP", None);
        assert_eq!(
            cookie_header(&debug),
            vec!["a=1; XDEBUG_SESSION=RUSTPHP", "b=2"]
        );
    }
}
