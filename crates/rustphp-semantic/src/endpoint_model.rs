//! Shared, language-neutral endpoint data and safe HTTP Client templates.
//! Declared domains/defaults are source facts, not an active server discovery.
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub framework: &'static str,
    pub methods: Vec<String>,
    /// The declared route template, never an absolute URL.
    pub path: String,
    pub handler: String,
    pub file: PathBuf,
    pub line: usize,
    pub params: Vec<EndpointParam>,
    pub body: Option<String>,
    pub target: Option<EndpointTarget>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EndpointTarget {
    pub domain: Option<String>,
    /// Static route defaults. Only scalar values fill URL components; unknown
    /// objects/arrays remain explicit HTTP Client variables rather than run PHP.
    pub defaults: BTreeMap<String, serde_json::Value>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamLocation {
    Path,
    Query,
    Body,
}
impl ParamLocation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Query => "query",
            Self::Body => "body",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointParam {
    pub name: String,
    pub location: ParamLocation,
    pub annotation: String,
}
impl From<crate::php::laravel::Route> for Endpoint {
    fn from(route: crate::php::laravel::Route) -> Self {
        let params = route
            .parameters()
            .into_iter()
            .map(|(name, _)| EndpointParam {
                name,
                location: ParamLocation::Path,
                annotation: String::new(),
            })
            .collect();
        let target = if route.details.domain.is_some() || !route.details.defaults.is_empty() {
            Some(EndpointTarget {
                domain: route.details.domain,
                defaults: route.details.defaults,
            })
        } else {
            None
        };
        Self {
            framework: "Laravel",
            methods: route.methods,
            path: if route.uri.starts_with('/') {
                route.uri
            } else {
                format!("/{}", route.uri)
            },
            handler: route.action,
            file: route.file,
            line: route.line,
            params,
            body: None,
            target,
        }
    }
}
const MAX_PART: usize = 16 * 1024;
const MAX_BODY: usize = 1024 * 1024;
fn error(message: &str) -> String {
    message.to_owned()
}
fn control(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}
fn variable(name: &str) -> bool {
    name.len() <= 128
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
fn scalar(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Bool(b) => Some(if *b { "1" } else { "" }.into()),
        serde_json::Value::Number(n) => Some(if n.is_f64() {
            n.as_f64()?.to_string()
        } else {
            n.to_string()
        }),
        _ => None,
    }
}
fn encoded(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
fn literal_path(value: &str) -> String {
    let mut out = String::new();
    let mut bytes = value.as_bytes().iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'/'
                    | b':'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            )
        {
            out.push(byte as char);
        } else if byte == b'%' {
            let mut look = bytes.clone();
            if look.next().is_some_and(|b| b.is_ascii_hexdigit())
                && look.next().is_some_and(|b| b.is_ascii_hexdigit())
            {
                out.push('%');
                out.push(bytes.next().unwrap() as char);
                out.push(bytes.next().unwrap() as char);
            } else {
                out.push_str("%25");
            }
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
fn parameter(inner: &str, angle: bool) -> Result<(&str, bool), String> {
    let optional = inner.ends_with('?');
    let inner = inner.strip_suffix('?').unwrap_or(inner);
    let name = if angle {
        inner.rsplit(':').next().unwrap_or("")
    } else {
        inner.split(':').next().unwrap_or("")
    };
    if !variable(name) {
        return Err(error("Endpoint template has an invalid parameter name"));
    }
    Ok((name, optional))
}
fn render_part(raw: &str, target: Option<&EndpointTarget>, host: bool) -> Result<String, String> {
    if raw.len() > MAX_PART || control(raw) {
        return Err(error(
            "Endpoint URL component is too large or contains controls",
        ));
    }
    let mut out = String::new();
    let mut at = 0;
    while at < raw.len() {
        let rest = &raw[at..];
        let next = rest.find(if host { &['{'][..] } else { &['{', '<'][..] });
        let Some(start) = next else {
            if rest.contains(['}', '>']) {
                return Err(error("Endpoint template has an unmatched delimiter"));
            }
            out.push_str(&if host {
                rest.to_owned()
            } else {
                literal_path(rest)
            });
            break;
        };
        let prefix = &rest[..start];
        if prefix.contains(['}', '>']) {
            return Err(error("Endpoint template has an unmatched delimiter"));
        }
        out.push_str(&if host {
            prefix.to_owned()
        } else {
            literal_path(prefix)
        });
        let angle = rest.as_bytes()[start] == b'<';
        let end_char = if angle { '>' } else { '}' };
        let end = rest[start + 1..]
            .find(end_char)
            .ok_or_else(|| error("Endpoint template is incomplete"))?
            + start
            + 1;
        let (name, optional) = parameter(&rest[start + 1..end], angle)?;
        let default = target.and_then(|target| target.defaults.get(name));
        if let Some(value) = default.and_then(scalar) {
            if value.len() > MAX_PART {
                return Err(error("Endpoint parameter default is too large"));
            }
            if host
                && (control(&value)
                    || value.contains(['{', '}', '@', '/', '?', '#', '\\'])
                    || value.chars().any(char::is_whitespace))
            {
                return Err(error(
                    "Endpoint domain default is not a literal host component",
                ));
            }
            out.push_str(&if host { value } else { encoded(&value) });
        } else if optional
            && !host
            && default == Some(&serde_json::Value::Null)
            && raw[..at + start].ends_with('/')
            && raw[at + end + 1..].chars().next().is_none_or(|c| c == '/')
        {
            // A statically null optional whole segment does not introduce an
            // arbitrary empty component. Other unfilled parameters stay visible.
            if out.ends_with('/') {
                out.pop();
            }
        } else {
            out.push_str(&format!("{{{{{name}}}}}"));
        }
        at += end + 1;
        if out.len() > MAX_PART {
            return Err(error("Rendered endpoint URL component is too large"));
        }
    }
    Ok(out)
}
fn scrub_variables(value: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find("{{") {
        if rest[..at].contains(['{', '}']) {
            return Err(error("Endpoint domain has an invalid variable"));
        }
        out.push_str(&rest[..at]);
        let end = rest[at + 2..]
            .find("}}")
            .ok_or_else(|| error("Endpoint domain variable is incomplete"))?
            + at
            + 2;
        if !variable(&rest[at + 2..end]) {
            return Err(error("Endpoint domain has an invalid variable"));
        }
        out.push('x');
        rest = &rest[end + 2..];
    }
    if rest.contains(['{', '}']) {
        return Err(error("Endpoint domain has an invalid variable"));
    }
    out.push_str(rest);
    Ok(out)
}
fn authority(value: &str, variables: bool) -> Result<(String, Option<String>), String> {
    if value.is_empty()
        || value.len() > MAX_PART
        || control(value)
        || value.contains(['@', '/', '?', '#', '\\'])
        || value.chars().any(char::is_whitespace)
    {
        return Err(error("Endpoint domain is not a valid host authority"));
    }
    let (host, port) = if value.starts_with('[') {
        let end = value
            .find(']')
            .ok_or_else(|| error("Endpoint IPv6 domain is incomplete"))?;
        let tail = &value[end + 1..];
        let port = if tail.is_empty() {
            None
        } else {
            Some(
                tail.strip_prefix(':')
                    .ok_or_else(|| error("Endpoint domain has an invalid port"))?,
            )
        };
        if value[1..end].parse::<std::net::Ipv6Addr>().is_err() {
            return Err(error("Endpoint domain has an invalid IPv6 address"));
        }
        (&value[..=end], port)
    } else {
        match value.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (value, None),
        }
    };
    let checked = if variables {
        scrub_variables(host)?
    } else {
        if host.contains(['{', '}']) {
            return Err(error("Base endpoint URL must have a concrete host"));
        }
        host.to_owned()
    };
    if !host.starts_with('[') {
        let checked = checked.strip_suffix('.').unwrap_or(&checked);
        if checked.len() > 253
            || checked.is_empty()
            || !checked.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
        {
            return Err(error(
                "Endpoint domain must use valid ASCII hostname labels",
            ));
        }
    }
    if let Some(port) = port {
        let placeholder = variables
            && port.starts_with("{{")
            && port.ends_with("}}")
            && variable(&port[2..port.len() - 2]);
        if !placeholder
            && (port.is_empty()
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.parse::<u16>().ok().is_none_or(|port| port == 0))
        {
            return Err(error("Endpoint domain has an invalid port"));
        }
    }
    Ok((host.into(), port.map(str::to_owned)))
}
/// The base determines development scheme/port/base path. A declared domain
/// changes only authority; no discovered framework configuration is executed.
pub fn request_url(endpoint: &Endpoint, base: &str) -> Result<String, String> {
    if base.len() > MAX_PART || control(base) {
        return Err(error("Invalid base endpoint URL"));
    }
    let (scheme, rest) = base
        .split_once("://")
        .ok_or_else(|| error("Base endpoint URL needs an HTTP(S) scheme"))?;
    if !matches!(scheme, "http" | "https") {
        return Err(error("Base endpoint URL needs an HTTP(S) scheme"));
    }
    let (base_authority, base_path) = rest
        .split_once('/')
        .map_or((rest, ""), |(host, path)| (host, path));
    let (mut host, mut port) = authority(base_authority, false)?;
    if let Some(domain) = endpoint
        .target
        .as_ref()
        .and_then(|target| target.domain.as_deref())
    {
        let domain = render_part(domain, endpoint.target.as_ref(), true)?;
        let (declared_host, declared_port) = authority(&domain, true)?;
        host = declared_host;
        if declared_port.is_some() {
            port = declared_port;
        }
    }
    if base_path.contains(['?', '#', '{', '}', '<', '>']) {
        return Err(error(
            "Base endpoint URL must not contain queries, fragments or variables",
        ));
    }
    let prefix = literal_path(base_path.trim_matches('/'));
    let path = render_part(&endpoint.path, endpoint.target.as_ref(), false)?;
    let path = if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    };
    let mut url = format!(
        "{scheme}://{host}{}{prefix}{path}",
        port.map_or(String::new(), |port| format!(":{port}")),
        prefix = if prefix.is_empty() {
            String::new()
        } else {
            format!("/{prefix}")
        }
    );
    if endpoint.params.len() > 256 {
        return Err(error("Endpoint has too many parameters"));
    }
    let query = endpoint
        .params
        .iter()
        .filter(|p| p.location == ParamLocation::Query)
        .enumerate()
        .map(|(index, param)| {
            if control(&param.name) || param.name.len() > MAX_PART {
                return Err(error("Endpoint has an invalid query parameter"));
            }
            let name = if variable(&param.name) {
                param.name.clone()
            } else {
                format!("query_{index}")
            };
            Ok(format!("{}={{{{{name}}}}}", encoded(&param.name)))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join("&");
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query);
    }
    if url.len() > MAX_PART * 4 {
        return Err(error("Generated endpoint URL is too large"));
    }
    Ok(url)
}
/// Only concrete validated HTTP(S) targets may leave the IDE for a browser.
pub fn browser_url(endpoint: &Endpoint, base: &str) -> Result<String, String> {
    let url = request_url(endpoint, base)?;
    if url.contains("{{") {
        return Err(error(
            "Fill endpoint parameters in the HTTP Client before opening a browser",
        ));
    }
    Ok(url)
}
fn comment(value: &str) -> String {
    value
        .chars()
        .take(4096)
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}
/// Safe request template shared by both PHP-only and Python-enabled consumers.
pub fn checked_http_request(endpoint: &Endpoint, base: &str) -> Result<String, String> {
    let method = match endpoint.methods.first().map(String::as_str) {
        Some("ANY" | "WS") | None => "GET".into(),
        Some(method) => method.to_ascii_uppercase(),
    };
    if method.is_empty()
        || method.len() > 32
        || !method.as_bytes()[0].is_ascii_alphabetic()
        || !method.bytes().all(|c| {
            c.is_ascii_uppercase() || c.is_ascii_digit() || b"!#$%&'*+-.^_`|~".contains(&c)
        })
    {
        return Err(error("Endpoint has an invalid HTTP method"));
    }
    let url = request_url(endpoint, base)?;
    let mut request = format!(
        "### {} {}\n{method} {url}\n",
        comment(&endpoint.handler),
        comment(&endpoint.path)
    );
    if matches!(method.as_str(), "POST" | "PUT" | "PATCH") || endpoint.body.is_some() {
        let body = endpoint.body.as_deref().unwrap_or("{}");
        if body.len() > MAX_BODY || serde_json::from_str::<serde_json::Value>(body).is_err() {
            return Err(error(
                "Endpoint request body is not a bounded JSON skeleton",
            ));
        }
        request.push_str(&format!("Content-Type: application/json\n\n{body}\n"));
    }
    Ok(request)
}
/// Compatibility API for existing Python integrations. Invalid inputs generate
/// an inactive single-line comment, never an executable malformed request.
pub fn http_request(endpoint: &Endpoint, base: &str) -> String {
    checked_http_request(endpoint, base).unwrap_or_else(|error| {
        format!(
            "### Cannot generate endpoint request: {}\n",
            comment(&error)
        )
    })
}

#[cfg(test)]
#[path = "endpoint_model_tests.rs"]
mod tests;
