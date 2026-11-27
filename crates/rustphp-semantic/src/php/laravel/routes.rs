//! Routes of `routes/*.php`: `Route::get()` and the other verbs, `match`,
//! `any`, `view`, `redirect`, `resource`/`apiResource`, registrar chains
//! (`Route::middleware('auth')->prefix('admin')->name('admin.')->group(…)`),
//! `Route::group([...], …)`, controller groups and route files required
//! inside groups, read from the source without running the application.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use rustphp_core::TextRange;
use rustphp_syntax::php::PhpTokenKind as T;

use super::arrays::{parse_array, Value};
use super::{Imports, Toks};

#[path = "route_attributes.rs"]
mod attributes;

/// Source-only collection controls. An unknown level does not assert a runtime version.
#[derive(Clone, Debug, Default)]
pub struct AttributeRouteOptions {
    pub php_level: Option<(u8, u8)>,
}

/// Contracts and physical locations supplied by an attribute-route provider.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteDetails {
    pub domain: Option<String>,
    pub wheres: BTreeMap<String, String>,
    pub defaults: BTreeMap<String, serde_json::Value>,
    pub excluded_middleware: Vec<String>,
    pub scope_bindings: Option<bool>,
    pub with_trashed: bool,
    pub fallback: bool,
    pub controller_location: Option<crate::php::model::Location>,
    pub method_location: Option<crate::php::model::Location>,
    pub attribute_location: Option<crate::php::model::Location>,
    pub provider: Option<String>,
    pub provider_version: Option<String>,
}

/// A registered route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Upper-case methods (`GET`, `HEAD`, …; `ANY`).
    pub methods: Vec<String>,
    /// The URI without a leading `/` (`/` for the root).
    pub uri: String,
    pub name: Option<String>,
    /// `Class@method`, `Closure`, `view: name` or `redirect`.
    pub action: String,
    /// The controller class (FQN) and method.
    pub controller: Option<(String, String)>,
    pub middleware: Vec<String>,
    pub file: PathBuf,
    /// The name string (inside its quotes) when named, else the URI string.
    pub range: TextRange,
    /// 0-based line of `range`.
    pub line: usize,
    pub details: RouteDetails,
}

impl Route {
    /// The URI's parameters: `(name, optional)`.
    pub fn parameters(&self) -> Vec<(String, bool)> {
        parameters(&self.uri)
    }
}

/// `{id}` / `{slug?}` / `{user:slug}` parameters of a URI.
pub fn parameters(uri: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut rest = uri;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        let inner = &rest[start + 1..start + end];
        let optional = inner.ends_with('?');
        let name = inner.trim_end_matches('?');
        let name = name.split(':').next().unwrap_or(name);
        out.push((name.to_string(), optional));
        rest = &rest[start + end + 1..];
    }
    out
}

/// Group attributes in effect.
#[derive(Clone, Debug, Default, PartialEq)]
struct Ctx {
    prefix: String,
    name: String,
    middleware: Vec<String>,
    controller: Option<String>,
    namespace: Option<String>,
}

impl Ctx {
    fn is_empty(&self) -> bool {
        *self == Ctx::default()
    }
}

struct Call {
    name: String,
    open: usize,
    close: usize,
}

struct Scan<'a> {
    t: Toks<'a>,
    imports: Imports,
    file: PathBuf,
    root: PathBuf,
    routes: Vec<Route>,
    /// Route files required inside a group, with the group's attributes.
    includes: Vec<(PathBuf, Ctx)>,
}

fn join_uri(prefix: &str, uri: &str) -> String {
    let joined = [prefix.trim_matches('/'), uri.trim_matches('/')]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    if joined.is_empty() {
        "/".into()
    } else {
        joined
    }
}

fn singular(word: &str) -> String {
    const UNCOUNTABLE: &[&str] = &["news", "data", "series", "species", "media", "equipment"];
    if UNCOUNTABLE.contains(&word) || ["us", "ss", "is"].iter().any(|s| word.ends_with(s)) {
        return word.to_string();
    }
    if let Some(stem) = word.strip_suffix("ies") {
        format!("{stem}y")
    } else if ["ses", "xes", "ches", "shes", "zes"]
        .iter()
        .any(|s| word.ends_with(s))
    {
        word[..word.len() - 2].to_string()
    } else if let Some(stem) = word.strip_suffix('s').filter(|s| !s.ends_with('s')) {
        stem.to_string()
    } else {
        word.to_string()
    }
}

impl Scan<'_> {
    fn line_of(&self, range: TextRange) -> usize {
        self.t.src[..usize::from(range.start())]
            .matches('\n')
            .count()
    }

    /// Strings of a string or array-of-strings argument.
    fn strings(&self, start: usize, end: usize) -> Vec<String> {
        if let Some((s, _)) = self.t.string(start).filter(|_| end == start + 1) {
            return vec![s];
        }
        parse_array(&self.t, start)
            .map(|(node, _)| {
                node.entries
                    .iter()
                    .filter_map(|e| e.value.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn string_arg(&self, start: usize, end: usize) -> Option<(String, TextRange)> {
        (end == start + 1).then(|| self.t.string(start)).flatten()
    }

    /// The controller action of an argument.
    fn action(&self, start: usize, end: usize, ctx: &Ctx) -> (String, Option<(String, String)>) {
        let t = &self.t;
        if let Some(class) = t.class_constant(start, end) {
            let class = self.imports.resolve(class);
            return (
                format!("{class}@__invoke"),
                Some((class, "__invoke".into())),
            );
        }
        if let Some((text, _)) = self.string_arg(start, end) {
            if let Some((class, method)) = text.split_once('@') {
                let class = match &ctx.namespace {
                    Some(ns) if !class.starts_with('\\') => format!("{ns}\\{class}"),
                    _ => class.trim_start_matches('\\').to_string(),
                };
                return (format!("{class}@{method}"), Some((class, method.into())));
            }
            if let Some(class) = &ctx.controller {
                return (format!("{class}@{text}"), Some((class.clone(), text)));
            }
            return (text, None);
        }
        if t.is(start, T::LBracket) {
            let args = t.args(start);
            if let [(cs, ce), (ms, me)] = args[..] {
                if let (Some(class), Some((method, _))) =
                    (t.class_constant(cs, ce), self.string_arg(ms, me))
                {
                    let class = self.imports.resolve(class);
                    return (format!("{class}@{method}"), Some((class, method)));
                }
            }
        }
        if (start..end).any(|i| matches!(t.kind(i), Some(T::Function | T::Fn))) {
            return ("Closure".into(), None);
        }
        (super::arrays::source_text(t, start, end), None)
    }

    /// The path of a route file argument: `__DIR__.'/x.php'` or
    /// `base_path('routes/x.php')`.
    fn file_arg(&self, start: usize, end: usize) -> Option<PathBuf> {
        let t = &self.t;
        if t.is(start, T::Dir) && t.is(start + 1, T::Dot) && end == start + 3 {
            let (rel, _) = t.string(start + 2)?;
            return Some(self.file.parent()?.join(rel.trim_start_matches('/')));
        }
        if t.is_name(start, "base_path") && t.is(start + 1, T::LParen) && end == start + 4 {
            let (rel, _) = t.string(start + 2)?;
            return Some(self.root.join(rel));
        }
        None
    }

    fn scan(&mut self, start: usize, end: usize, ctx: &Ctx) {
        let mut i = start;
        while i < end {
            let t = &self.t;
            // `require __DIR__.'/auth.php';` inside a group.
            if matches!(
                t.kind(i),
                Some(T::Require | T::RequireOnce | T::Include | T::IncludeOnce)
            ) && !ctx.is_empty()
            {
                let stop = (i..end).find(|&j| t.is(j, T::Semicolon)).unwrap_or(end);
                let (s, e) = if t.is(i + 1, T::LParen) {
                    (i + 2, stop.saturating_sub(1))
                } else {
                    (i + 1, stop)
                };
                if let Some(path) = self.file_arg(s, e) {
                    self.includes.push((path, ctx.clone()));
                }
                i = stop + 1;
                continue;
            }
            let is_route = t.kind(i).is_some_and(|k| k.is_name())
                && t.text(i).rsplit('\\').next() == Some("Route")
                && t.is(i + 1, T::DoubleColon)
                && t.kind(i + 2).is_some_and(|k| k.is_name() || k.is_keyword())
                && t.is(i + 3, T::LParen);
            if !is_route {
                i += 1;
                continue;
            }
            let mut calls = Vec::new();
            let mut j = i + 2;
            loop {
                let open = j + 1;
                let Some(close) = self.t.close_of(open) else {
                    break;
                };
                calls.push(Call {
                    name: self.t.text(j).to_ascii_lowercase(),
                    open,
                    close,
                });
                if self.t.is(close + 1, T::ObjectOperator)
                    && self
                        .t
                        .kind(close + 2)
                        .is_some_and(|k| k.is_name() || k.is_keyword())
                    && self.t.is(close + 3, T::LParen)
                {
                    j = close + 2;
                } else {
                    break;
                }
            }
            let next = calls.last().map_or(i + 1, |c| c.close + 1);
            self.chain(&calls, ctx);
            i = next.max(i + 1);
        }
    }

    fn apply_attribute(&self, call: &Call, ctx: &mut Ctx) {
        let args = self.t.args(call.open);
        let Some(&(s, e)) = args.first() else {
            return;
        };
        match call.name.as_str() {
            "prefix" => {
                if let Some((p, _)) = self.string_arg(s, e) {
                    ctx.prefix = join_uri(&ctx.prefix, &p);
                    if ctx.prefix == "/" {
                        ctx.prefix.clear();
                    }
                }
            }
            "name" | "as" => {
                if let Some((n, _)) = self.string_arg(s, e) {
                    ctx.name.push_str(&n);
                }
            }
            "middleware" => ctx.middleware.extend(self.strings(s, e)),
            "controller" => {
                if let Some(class) = self.t.class_constant(s, e) {
                    ctx.controller = Some(self.imports.resolve(class));
                } else if let Some((class, _)) = self.string_arg(s, e) {
                    ctx.controller = Some(class.trim_start_matches('\\').to_string());
                }
            }
            "namespace" => {
                if let Some((ns, _)) = self.string_arg(s, e) {
                    let ns = ns.trim_matches('\\').to_string();
                    ctx.namespace = Some(match &ctx.namespace {
                        Some(outer) if !ns.is_empty() => format!("{outer}\\{ns}"),
                        _ => ns,
                    });
                }
            }
            _ => {}
        }
    }

    /// `Route::group([...], …)` attributes.
    fn array_attributes(&self, s: usize, ctx: &mut Ctx) {
        let Some((node, _)) = parse_array(&self.t, s) else {
            return;
        };
        for entry in &node.entries {
            let Some((key, _)) = &entry.key else { continue };
            let strings: Vec<String> = match &entry.value {
                Value::Array(a) => a.entries.iter().filter_map(|e| e.value.as_str()).collect(),
                v => v.as_str().into_iter().collect(),
            };
            match key.as_str() {
                "prefix" => {
                    if let Some(p) = strings.first() {
                        ctx.prefix = join_uri(&ctx.prefix, p);
                        if ctx.prefix == "/" {
                            ctx.prefix.clear();
                        }
                    }
                }
                "as" => ctx
                    .name
                    .push_str(strings.first().map_or("", |s| s.as_str())),
                "middleware" => ctx.middleware.extend(strings),
                "namespace" => {
                    if let Some(ns) = strings.first() {
                        ctx.namespace = Some(ns.trim_matches('\\').to_string());
                    }
                }
                _ => {}
            }
        }
    }

    fn chain(&mut self, calls: &[Call], outer: &Ctx) {
        let mut ctx = outer.clone();
        let verbs = [
            "get",
            "post",
            "put",
            "patch",
            "delete",
            "options",
            "any",
            "match",
            "view",
            "redirect",
            "permanentredirect",
            "fallback",
            "resource",
            "apiresource",
            "singleton",
            "apisingleton",
        ];
        let Some(verb_at) = calls
            .iter()
            .position(|c| verbs.contains(&c.name.as_str()) || c.name == "group")
        else {
            return;
        };
        for call in &calls[..verb_at] {
            self.apply_attribute(call, &mut ctx);
        }
        let call = &calls[verb_at];
        let modifiers = &calls[verb_at + 1..];
        let args = self.t.args(call.open);
        if call.name == "group" {
            let mut callback = args.last().copied();
            if args.len() == 2 {
                self.array_attributes(args[0].0, &mut ctx);
            } else if args.len() == 1 && self.t.is(args[0].0, T::LBracket) {
                callback = None;
            }
            let Some((s, e)) = callback else { return };
            if let Some(path) = self.file_arg(s, e) {
                self.includes.push((path, ctx));
                return;
            }
            // The closure body (or an arrow function's expression).
            match (s..e).find(|&k| self.t.is(k, T::LBrace)) {
                Some(open) => {
                    let close = self.t.close_of(open).unwrap_or(e);
                    self.scan(open + 1, close, &ctx);
                }
                None => self.scan(s, e, &ctx),
            }
            return;
        }
        if matches!(
            call.name.as_str(),
            "resource" | "apiresource" | "singleton" | "apisingleton"
        ) {
            self.resource(call, &args, modifiers, &ctx);
            return;
        }
        let (methods, uri_arg, action_arg): (Vec<String>, usize, Option<usize>) =
            match call.name.as_str() {
                "match" => {
                    let methods = args
                        .first()
                        .map(|&(s, e)| self.strings(s, e))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|m| m.to_ascii_uppercase())
                        .collect();
                    (methods, 1, Some(2))
                }
                "any" => (vec!["ANY".into()], 0, Some(1)),
                "get" | "view" => (vec!["GET".into(), "HEAD".into()], 0, Some(1)),
                "redirect" | "permanentredirect" => (vec!["ANY".into()], 0, None),
                "fallback" => (vec!["GET".into(), "HEAD".into()], usize::MAX, Some(0)),
                verb => (vec![verb.to_ascii_uppercase()], 0, Some(1)),
            };
        let (uri, uri_range) = if uri_arg == usize::MAX {
            ("{fallbackPlaceholder}".to_string(), self.t.range(call.open))
        } else {
            match args.get(uri_arg).and_then(|&(s, e)| self.string_arg(s, e)) {
                Some(found) => found,
                None => return,
            }
        };
        let (action, controller) = match call.name.as_str() {
            "view" => (
                format!(
                    "view: {}",
                    args.get(1)
                        .and_then(|&(s, e)| self.string_arg(s, e))
                        .map(|(v, _)| v)
                        .unwrap_or_default()
                ),
                None,
            ),
            "redirect" | "permanentredirect" => ("redirect".into(), None),
            _ => match action_arg.and_then(|a| args.get(a)) {
                Some(&(s, e)) => self.action(s, e, &ctx),
                None => match &ctx.controller {
                    Some(class) => (format!("{class}@__invoke"), None),
                    None => ("Closure".into(), None),
                },
            },
        };
        let mut route = Route {
            methods,
            uri: join_uri(&ctx.prefix, &uri),
            name: None,
            action,
            controller,
            middleware: ctx.middleware.clone(),
            file: self.file.clone(),
            range: uri_range,
            line: 0,
            details: RouteDetails::default(),
        };
        for m in modifiers {
            let margs = self.t.args(m.open);
            let Some(&(s, e)) = margs.first() else {
                continue;
            };
            match m.name.as_str() {
                "name" => {
                    if let Some((name, range)) = self.string_arg(s, e) {
                        route.name = Some(format!("{}{name}", ctx.name));
                        route.range = range;
                    }
                }
                "middleware" => route.middleware.extend(self.strings(s, e)),
                _ => {}
            }
        }
        route.line = self.line_of(route.range);
        self.routes.push(route);
    }

    fn resource(&mut self, call: &Call, args: &[(usize, usize)], modifiers: &[Call], ctx: &Ctx) {
        let Some((name, range)) = args.first().and_then(|&(s, e)| self.string_arg(s, e)) else {
            return;
        };
        let controller = args
            .get(1)
            .and_then(|&(s, e)| self.t.class_constant(s, e))
            .map(|c| self.imports.resolve(c));
        let api = call.name.starts_with("api");
        let singleton = call.name.ends_with("singleton");
        let mut actions: Vec<&str> = if singleton {
            vec!["show", "edit", "update"]
        } else {
            vec![
                "index", "create", "store", "show", "edit", "update", "destroy",
            ]
        };
        if api {
            actions.retain(|a| *a != "create" && *a != "edit");
        }
        let mut names_prefix = format!("{}{name}", ctx.name);
        let mut middleware = ctx.middleware.clone();
        for m in modifiers {
            let margs = self.t.args(m.open);
            let Some(&(s, e)) = margs.first() else {
                continue;
            };
            match m.name.as_str() {
                "only" => {
                    let only = self.strings(s, e);
                    actions.retain(|a| only.iter().any(|o| o == a));
                }
                "except" => {
                    let except = self.strings(s, e);
                    actions.retain(|a| !except.iter().any(|o| o == a));
                }
                "middleware" => middleware.extend(self.strings(s, e)),
                "names" => {
                    if let Some((n, _)) = self.string_arg(s, e) {
                        names_prefix = format!("{}{n}", ctx.name);
                    }
                }
                _ => {}
            }
        }
        // `photos.comments` → `photos/{photo}/comments`.
        let segments: Vec<&str> = name.split('.').collect();
        let mut base = String::new();
        for (n, segment) in segments.iter().enumerate() {
            base = join_uri(&base, segment);
            if n + 1 < segments.len() {
                base = join_uri(&base, &format!("{{{}}}", singular(segment)));
            }
        }
        let last = segments.last().copied().unwrap_or(&name);
        let item = if singleton {
            base.clone()
        } else {
            join_uri(&base, &format!("{{{}}}", singular(last)))
        };
        let line = self.line_of(range);
        for action in actions {
            let (methods, uri): (&[&str], String) = match action {
                "index" => (&["GET", "HEAD"], base.clone()),
                "create" => (&["GET", "HEAD"], join_uri(&base, "create")),
                "store" => (&["POST"], base.clone()),
                "show" => (&["GET", "HEAD"], item.clone()),
                "edit" => (&["GET", "HEAD"], join_uri(&item, "edit")),
                "update" => (&["PUT", "PATCH"], item.clone()),
                _ => (&["DELETE"], item.clone()),
            };
            self.routes.push(Route {
                methods: methods.iter().map(|m| m.to_string()).collect(),
                uri: join_uri(&ctx.prefix, &uri),
                name: Some(format!("{names_prefix}.{action}")),
                action: match &controller {
                    Some(c) => format!("{c}@{action}"),
                    None => action.to_string(),
                },
                controller: controller.clone().map(|c| (c, action.to_string())),
                middleware: middleware.clone(),
                file: self.file.clone(),
                range,
                line,
                details: RouteDetails::default(),
            });
        }
    }
}

fn scan_file(root: &Path, file: &Path, src: &str, ctx: &Ctx) -> (Vec<Route>, Vec<(PathBuf, Ctx)>) {
    let t = Toks::new(src);
    let imports = Imports::of(&t);
    let len = t.len();
    let mut scan = Scan {
        t,
        imports,
        file: file.to_path_buf(),
        root: root.to_path_buf(),
        routes: Vec::new(),
        includes: Vec::new(),
    };
    scan.scan(0, len, ctx);
    (scan.routes, scan.includes)
}

/// Routes declared in one file (route files it requires inside groups are
/// not followed).
pub fn parse_routes(file: &Path, src: &str) -> Vec<Route> {
    let root = file
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new(""));
    scan_file(root, file, src, &Ctx::default()).0
}

/// Every route of the application: `routes/**/*.php`, files required
/// inside a group taking the group's attributes (and not counted again on
/// their own). `routes/console.php` and `routes/channels.php` declare no
/// HTTP routes.
pub fn project_routes(root: &Path) -> Vec<Route> {
    project_routes_with_sources(root, &std::collections::BTreeMap::new())
}

/// Existing route/group/include semantics with request-captured source overrides.
/// New unsaved routes files participate without being written. Every path is
/// read at most once; positive evidence is bounded to 4096 captures/64 MiB.
pub fn project_routes_with_sources(
    root: &Path,
    overlays: &std::collections::BTreeMap<PathBuf, std::sync::Arc<str>>,
) -> Vec<Route> {
    project_routes_with_options(root, overlays, &AttributeRouteOptions::default())
}

/// Captures plain and installed attribute-provider routes from the same bounded reader.
pub fn project_routes_with_options(
    root: &Path,
    overlays: &BTreeMap<PathBuf, std::sync::Arc<str>>,
    options: &AttributeRouteOptions,
) -> Vec<Route> {
    let overlays: std::collections::BTreeMap<_, _> = overlays
        .iter()
        .map(|(p, t)| (normalize(p), t.clone()))
        .collect();
    let mut captured = std::collections::BTreeMap::new();
    let mut bytes = 0usize;
    let mut read = |file: &Path| -> Option<std::sync::Arc<str>> {
        let file = normalize(file);
        if let Some(text) = captured.get(&file) {
            return Some(std::sync::Arc::clone(text));
        }
        if captured.len() >= 4096 {
            return None;
        }
        let text = if let Some(text) = overlays.get(&file) {
            text.clone()
        } else {
            let length = std::fs::metadata(&file).ok()?.len();
            if length > 2 * 1024 * 1024 {
                return None;
            }
            use std::io::Read;
            let remaining = (64 * 1024 * 1024usize).checked_sub(bytes)?;
            let limit = remaining.min(2 * 1024 * 1024);
            let mut raw = Vec::new();
            std::fs::File::open(&file)
                .ok()?
                .take(limit as u64 + 1)
                .read_to_end(&mut raw)
                .ok()?;
            if raw.len() > limit {
                return None;
            }
            std::sync::Arc::<str>::from(String::from_utf8(raw).ok()?)
        };
        if text.len() > 2 * 1024 * 1024 || bytes.checked_add(text.len())? > 64 * 1024 * 1024 {
            return None;
        }
        bytes += text.len();
        captured.insert(file, text.clone());
        Some(text)
    };
    let mut files: Vec<PathBuf> = captured_route_files(&root.join("routes"))
        .into_iter()
        .chain(
            overlays
                .keys()
                .filter(|p| {
                    p.starts_with(normalize(&root.join("routes")))
                        && p.extension().is_some_and(|e| e == "php")
                })
                .cloned(),
        )
        .filter(|f| {
            !matches!(
                f.file_name().and_then(|n| n.to_str()),
                Some("console.php" | "channels.php")
            )
        })
        .collect();
    files.sort();
    files.dedup();
    files.truncate(4096);
    let mut parsed = Vec::new();
    let mut included: HashSet<PathBuf> = HashSet::new();
    for file in &files {
        let Some(src) = read(file) else {
            continue;
        };
        let (routes, includes) = scan_file(root, file, &src, &Ctx::default());
        included.extend(includes.iter().map(|(p, _)| normalize(p)));
        parsed.push((file.clone(), routes, includes));
    }
    let mut out = Vec::new();
    let mut pending: Vec<(PathBuf, Ctx)> = Vec::new();
    for (file, routes, includes) in parsed {
        if included.contains(&normalize(&file)) {
            continue;
        }
        out.extend(routes);
        pending.extend(includes);
    }
    // Included files, with their group's attributes (bounded nesting).
    let mut depth = 0;
    let mut visits = 0usize;
    while !pending.is_empty() && depth < 8 {
        let mut next = Vec::new();
        for (file, ctx) in pending {
            visits += 1;
            if visits > 4096 {
                break;
            }
            let file = normalize(&file);
            let Some(src) = read(&file) else {
                continue;
            };
            let (routes, includes) = scan_file(root, &file, &src, &ctx);
            out.extend(routes);
            next.extend(includes);
        }
        pending = next;
        depth += 1;
    }
    out.extend(attributes::collect(root, &overlays, options, &mut read));
    out
}

// Retain explicit directory symlinks, but visit canonical directories once.
// The inventory itself is bounded before scanning/parsing source contents.
fn captured_route_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_owned()];
    let mut seen = HashSet::new();
    let mut entries_left = 20_000usize;
    while let Some(dir) = stack.pop() {
        let Ok(canonical) = rustphp_core::vfs::canonicalize_plain(&dir) else {
            continue;
        };
        if !seen.insert(canonical) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .take(entries_left)
            .map(|e| e.path())
            .collect();
        entries_left = entries_left.saturating_sub(paths.len());
        paths.sort();
        for path in paths {
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "php") {
                out.push(path);
            }
        }
        if entries_left == 0 {
            break;
        }
    }
    out.sort();
    out
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(routes: &[Route]) -> Vec<String> {
        routes
            .iter()
            .map(|r| {
                format!(
                    "{} {} {} {}{}",
                    r.methods.join("|"),
                    r.uri,
                    r.name.as_deref().unwrap_or("-"),
                    r.action,
                    if r.middleware.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", r.middleware.join(","))
                    }
                )
            })
            .collect()
    }

    const WEB: &str = r#"<?php

use App\Http\Controllers\PhotoController;
use App\Http\Controllers\UserController;
use Illuminate\Support\Facades\Route;

Route::get('/', function () {
    return view('welcome');
})->name('home');

Route::post('/users', [UserController::class, 'store'])->name('users.store');
Route::match(['get', 'post'], '/search', 'SearchController@run');
Route::view('/about', 'pages.about')->name('about');
Route::redirect('/here', '/there');

Route::middleware(['auth', 'verified'])->prefix('admin')->name('admin.')->group(function () {
    Route::get('/dashboard', fn () => 'ok')->name('dashboard');
    Route::controller(UserController::class)->prefix('users')->group(function () {
        Route::get('/{user}', 'show')->name('users.show')->middleware('can:view,user');
    });
    Route::resource('photos', PhotoController::class)->only(['index', 'show']);
});

Route::group(['prefix' => 'api', 'as' => 'api.', 'middleware' => 'api'], function () {
    Route::apiResource('posts.comments', \App\Http\Controllers\CommentController::class);
});
"#;

    #[test]
    fn reads_routes_groups_and_resources() {
        let routes = parse_routes(Path::new("/app/routes/web.php"), WEB);
        assert_eq!(
            summary(&routes),
            [
                "GET|HEAD / home Closure",
                "POST users users.store App\\Http\\Controllers\\UserController@store",
                "GET|POST search - SearchController@run",
                "GET|HEAD about about view: pages.about",
                "ANY here - redirect",
                "GET|HEAD admin/dashboard admin.dashboard Closure [auth,verified]",
                "GET|HEAD admin/users/{user} admin.users.show App\\Http\\Controllers\\UserController@show [auth,verified,can:view,user]",
                "GET|HEAD admin/photos admin.photos.index App\\Http\\Controllers\\PhotoController@index [auth,verified]",
                "GET|HEAD admin/photos/{photo} admin.photos.show App\\Http\\Controllers\\PhotoController@show [auth,verified]",
                "GET|HEAD api/posts/{post}/comments api.posts.comments.index App\\Http\\Controllers\\CommentController@index [api]",
                "POST api/posts/{post}/comments api.posts.comments.store App\\Http\\Controllers\\CommentController@store [api]",
                "GET|HEAD api/posts/{post}/comments/{comment} api.posts.comments.show App\\Http\\Controllers\\CommentController@show [api]",
                "PUT|PATCH api/posts/{post}/comments/{comment} api.posts.comments.update App\\Http\\Controllers\\CommentController@update [api]",
                "DELETE api/posts/{post}/comments/{comment} api.posts.comments.destroy App\\Http\\Controllers\\CommentController@destroy [api]",
            ]
        );
        let home = &routes[0];
        assert_eq!(&WEB[home.range], "home");
        assert_eq!(home.line, 8);
        assert_eq!(routes[6].parameters(), [("user".to_string(), false)]);
        assert_eq!(
            parameters("p/{slug?}/{user:id}"),
            [("slug".into(), true), ("user".into(), false)]
        );
    }

    #[test]
    fn follows_route_files_required_in_groups() {
        let dir = tempfile::tempdir().unwrap();
        let routes_dir = dir.path().join("routes");
        std::fs::create_dir_all(&routes_dir).unwrap();
        std::fs::write(
            routes_dir.join("web.php"),
            "<?php\nRoute::get('/', fn () => 1)->name('home');\nRoute::prefix('account')->name('account.')->group(function () {\n    require __DIR__.'/account.php';\n});\nRoute::middleware('api')->prefix('api')->group(base_path('routes/api.php'));\n",
        )
        .unwrap();
        std::fs::write(
            routes_dir.join("account.php"),
            "<?php\nRoute::get('/profile', fn () => 1)->name('profile');\n",
        )
        .unwrap();
        std::fs::write(
            routes_dir.join("api.php"),
            "<?php\nRoute::get('/user', fn () => 1)->name('user');\n",
        )
        .unwrap();
        std::fs::write(
            routes_dir.join("console.php"),
            "<?php\nArtisan::command('inspire', fn () => 1);\n",
        )
        .unwrap();
        let routes = project_routes(dir.path());
        assert_eq!(
            summary(&routes),
            [
                "GET|HEAD / home Closure",
                "GET|HEAD account/profile account.profile Closure",
                "GET|HEAD api/user user Closure [api]",
            ]
        );
    }

    #[test]
    fn singular_resource_parameters() {
        assert_eq!(singular("photos"), "photo");
        assert_eq!(singular("categories"), "category");
        assert_eq!(singular("boxes"), "box");
        assert_eq!(singular("news"), "news");
        assert_eq!(singular("status"), "status");
    }
}
