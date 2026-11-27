//! Installed Spatie route-attributes registrations, without executing PHP.
//!
//! Contract: spatie/laravel-route-attributes RouteAttributesServiceProvider,
//! ClassRouteAttributes and RouteRegistrar (including php-attribute-reader's
//! ReflectionClass/ReflectionMethod distinction). Unknown configuration or
//! expressions are not substituted with plausible application defaults.
//! https://github.com/spatie/laravel-route-attributes
use super::super::Toks;
use super::{AttributeRouteOptions, Route, RouteDetails};
use crate::php::{
    db::MemorySource,
    model::{ClassInfo, ClassKind, Location, Visibility},
    names::{NameContext, NameRole},
    PhpDb,
};
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::{
    ast::{self, PhpAstNode},
    PhpSyntaxNode, PhpTokenKind as T,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

const PACKAGE: &str = "spatie/laravel-route-attributes";
const PROVIDER: &str = "Spatie\\RouteAttributes\\RouteAttributesServiceProvider";
const ATTR: &str = "Spatie\\RouteAttributes\\Attributes\\";
const VERBS: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Unknown,
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<(Option<String>, Val)>),
}
impl Val {
    fn string(&self) -> Option<String> {
        if let Self::Str(s) = self {
            Some(s.clone())
        } else {
            None
        }
    }
    fn bool(&self) -> Option<bool> {
        if let Self::Bool(v) = self {
            Some(*v)
        } else {
            None
        }
    }
    fn get(&self, key: &str) -> Option<&Self> {
        if let Self::Arr(a) = self {
            a.iter()
                .rev()
                .find(|(k, _)| k.as_deref() == Some(key))
                .map(|(_, v)| v)
        } else {
            None
        }
    }
    fn strings(&self) -> Option<Vec<String>> {
        match self {
            Self::Str(s) => Some(vec![s.clone()]),
            Self::Arr(a) => a.iter().map(|(_, v)| v.string()).collect(),
            Self::Null => Some(vec![]),
            _ => None,
        }
    }
    fn truthy(&self) -> Option<bool> {
        match self {
            Self::Unknown => None,
            Self::Null => Some(false),
            Self::Bool(v) => Some(*v),
            Self::Int(v) => Some(*v != 0),
            Self::Str(v) => Some(!v.is_empty() && v != "0"),
            Self::Arr(v) => Some(!v.is_empty()),
        }
    }
    fn map(&self) -> Option<BTreeMap<String, String>> {
        let Self::Arr(a) = self else { return None };
        a.iter()
            .map(|(k, v)| Some((k.clone()?, v.string()?)))
            .collect()
    }
}

// A deliberately finite expression reader: literals, arrays, concatenation,
// ::class and Laravel's path constructors. No arbitrary function/config/env
// execution. Unknown leaves remain unknown even inside otherwise static arrays.
fn value(t: &Toks<'_>, a: usize, b: usize, names: &NameContext, root: &Path, depth: usize) -> Val {
    if depth > 32 || a >= b || b > t.len() {
        return Val::Unknown;
    }
    if t.is(a, T::LParen) && t.close_of(a) == Some(b - 1) {
        return value(t, a + 1, b - 1, names, root, depth + 1);
    }
    let mut i = a;
    while i < b {
        if t.is(i, T::Dot) {
            return match (
                value(t, a, i, names, root, depth + 1),
                value(t, i + 1, b, names, root, depth + 1),
            ) {
                (Val::Str(x), Val::Str(y)) => Val::Str(x + &y),
                _ => Val::Unknown,
            };
        }
        if matches!(t.kind(i), Some(T::LParen | T::LBracket | T::LBrace)) {
            let Some(c) = t.close_of(i) else {
                return Val::Unknown;
            };
            i = c + 1
        } else {
            i += 1
        }
    }
    if a + 1 == b {
        let raw = t.text(a);
        if let Some(s) = crate::php::types::decode_string(raw) {
            return Val::Str(s);
        }
        return match raw.to_ascii_lowercase().as_str() {
            "true" => Val::Bool(true),
            "false" => Val::Bool(false),
            "null" => Val::Null,
            _ => crate::php::types::parse_integer(raw)
                .map(Val::Int)
                .unwrap_or(Val::Unknown),
        };
    }
    if let Some(class) = t.class_constant(a, b) {
        return Val::Str(
            names
                .resolve_class_name(class)
                .trim_start_matches('\\')
                .to_owned(),
        );
    }
    let open = if t.is(a, T::LBracket) {
        a
    } else if t.is(a, T::Array) && t.is(a + 1, T::LParen) {
        a + 1
    } else {
        usize::MAX
    };
    if open != usize::MAX && t.close_of(open) == Some(b - 1) {
        let args = t.args(open);
        if args.len() > 1024 {
            return Val::Unknown;
        }
        let mut out: Vec<(Option<String>, Val)> = vec![];
        let mut keys = BTreeMap::<String, usize>::new();
        let mut next_index = 0i64;
        for (s, e) in args {
            let mut arrow = None;
            let mut j = s;
            while j < e {
                if t.is(j, T::DoubleArrow) {
                    arrow = Some(j);
                    break;
                }
                if matches!(t.kind(j), Some(T::LParen | T::LBracket | T::LBrace)) {
                    let Some(c) = t.close_of(j) else {
                        return Val::Unknown;
                    };
                    j = c + 1
                } else {
                    j += 1
                }
            }
            let (key, identity, start) = if let Some(k) = arrow {
                match value(t, s, k, names, root, depth + 1) {
                    Val::Str(k) => {
                        if let Ok(n) = k.parse::<i64>() {
                            if n.to_string() == k {
                                if n < 0 {
                                    return Val::Unknown;
                                }
                                next_index = next_index.max(n.saturating_add(1));
                                (None, format!("i:{n}"), 0)
                            } else {
                                (Some(k.clone()), format!("s:{k}"), 0)
                            }
                        } else {
                            (Some(k.clone()), format!("s:{k}"), 0)
                        }
                    }
                    Val::Int(n) if n >= 0 => {
                        next_index = next_index.max(n.saturating_add(1));
                        (None, format!("i:{n}"), 0)
                    }
                    _ => return Val::Unknown,
                }
            } else {
                let identity = format!("i:{next_index}");
                let Some(next) = next_index.checked_add(1) else {
                    return Val::Unknown;
                };
                next_index = next;
                (None, identity, s)
            };
            let start = arrow.map_or(start, |k| k + 1);
            if t.is(start, T::Ellipsis) {
                return Val::Unknown;
            }
            let entry = (key, value(t, start, e, names, root, depth + 1));
            if let Some(index) = keys.get(&identity) {
                out[*index] = entry;
            } else {
                keys.insert(identity, out.len());
                out.push(entry);
            }
        }
        return Val::Arr(out);
    }
    if t.is(a + 1, T::LParen) && t.close_of(a + 1) == Some(b - 1) {
        let name = t.text(a).trim_start_matches('\\');
        let base = match name {
            "app_path" => root.join("app"),
            "base_path" => root.to_owned(),
            "config_path" => root.join("config"),
            _ => return Val::Unknown,
        };
        // Imported or namespaced user helpers are not Laravel's helpers.
        if names.resolve_function_or_constant(name, NameRole::Function) != vec![name.to_string()] {
            return Val::Unknown;
        }
        let args = t.args(a + 1);
        if args.is_empty() {
            return Val::Str(base.to_string_lossy().into_owned());
        }
        if args.len() != 1 {
            return Val::Unknown;
        }
        if let Val::Str(s) = value(t, args[0].0, args[0].1, names, root, depth + 1) {
            return Val::Str(
                base.join(s.trim_start_matches('/'))
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    Val::Unknown
}
fn returned(src: &str, root: &Path) -> Val {
    let syntax = rustphp_syntax::php::parse(src).syntax_node();
    let t = Toks::new(src);
    let returns: Vec<_> = (0..t.len()).filter(|i| t.is(*i, T::Return)).collect();
    if returns.len() != 1 {
        return Val::Unknown;
    }
    let a = returns[0] + 1;
    if a >= t.len() {
        return Val::Unknown;
    }
    let mut end = a;
    let mut depth = 0;
    while end < t.len() {
        match t.kind(end) {
            Some(T::LParen | T::LBracket | T::LBrace) => depth += 1,
            Some(T::RParen | T::RBracket | T::RBrace) => depth -= 1,
            Some(T::Semicolon) if depth == 0 => break,
            _ => {}
        }
        end += 1
    }
    // The expression must be the file's unconditional top-level return. A
    // branch/earlier mutation makes the result dependent on executing PHP.
    let Some(ret) = syntax.descendants().find_map(|n| {
        ast::ReturnStmt::cast(n).filter(|r| r.syntax().text_range().contains(t.range(a).start()))
    }) else {
        return Val::Unknown;
    };
    if ret.syntax().parent().and_then(|n| n.kind().node())
        != Some(rustphp_syntax::php::PhpNodeKind::SourceFile)
    {
        return Val::Unknown;
    }
    value(
        &t,
        a,
        end,
        &NameContext::at(&syntax, t.range(a).start()),
        root,
        0,
    )
}
fn json(read: &mut impl FnMut(&Path) -> Option<Arc<str>>, p: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&read(p)?).ok()
}
fn path(root: &Path, s: &str) -> PathBuf {
    super::normalize(&root.join(s))
}

struct Provider {
    dir: PathBuf,
    version: Option<String>,
    app_namespace: String,
    psr: Vec<(String, PathBuf)>,
    classmap: BTreeMap<String, PathBuf>,
    config: Val,
    composer: serde_json::Value,
}
// Composer's generated classmap has two fixed path assignments. Read that
// literal metadata as data, without evaluating dirname or running the loader.
fn composer_classmap(src: &str, root: &Path, vendor: &Path) -> Option<BTreeMap<String, PathBuf>> {
    let t = Toks::new(src);
    let start = (0..t.len()).find(|i| t.is(*i, T::Return))?;
    let prefix = (0..start)
        .map(|i| t.text(i))
        .filter(|s| !s.starts_with("<?"))
        .collect::<String>();
    if !prefix.is_empty() && prefix != "$vendorDir=dirname(__DIR__);$baseDir=dirname($vendorDir);" {
        return None;
    }
    if prefix.is_empty() && (start..t.len()).any(|i| t.kind(i) == Some(T::Variable)) {
        return None;
    }
    // A direct scan of `'Class' => <base> . 'path',` entries: an optimized
    // classmap has thousands of entries, beyond the general evaluator's limits.
    let open = start + 1;
    let close = if t.is(open, T::Array) && t.is(open + 1, T::LParen) {
        t.close_of(open + 1)?
    } else if t.is(open, T::LBracket) {
        t.close_of(open)?
    } else {
        return None;
    };
    let first = if t.is(open, T::Array) {
        open + 2
    } else {
        open + 1
    };
    if !t.is(close + 1, T::Semicolon) {
        return None;
    }
    let base = vendor.parent().unwrap_or(root).to_path_buf();
    let mut out = BTreeMap::new();
    let mut i = first;
    while i < close {
        let (name, _) = t.string(i)?;
        if !t.is(i + 1, T::DoubleArrow) {
            return None;
        }
        i += 2;
        let mut file = String::new();
        loop {
            match t.text(i) {
                "$vendorDir" => file.push_str(&vendor.to_string_lossy()),
                "$baseDir" => file.push_str(&base.to_string_lossy()),
                "__DIR__" => file.push_str(&vendor.join("composer").to_string_lossy()),
                _ => file.push_str(&t.string(i)?.0),
            }
            i += 1;
            if t.is(i, T::Dot) {
                i += 1;
                continue;
            }
            break;
        }
        if t.is(i, T::Comma) {
            i += 1;
        } else if i != close {
            return None;
        }
        if out.len() >= 500_000 {
            return None;
        }
        if out
            .insert(name.to_ascii_lowercase(), path(root, &file))
            .is_some()
        {
            return None;
        }
    }
    Some(out)
}
fn provider(root: &Path, read: &mut impl FnMut(&Path) -> Option<Arc<str>>) -> Option<Provider> {
    let composer = json(read, &root.join("composer.json"))?;
    let vendor = path(
        root,
        composer
            .pointer("/config/vendor-dir")
            .and_then(|v| v.as_str())
            .unwrap_or("vendor"),
    );
    let map_path = vendor.join("composer/autoload_classmap.php");
    let classmap = match read(&map_path) {
        Some(text) => composer_classmap(&text, root, &vendor)?,
        None if map_path.exists()
            || composer
                .pointer("/config/classmap-authoritative")
                .and_then(|v| v.as_bool())
                == Some(true) =>
        {
            return None;
        }
        None => BTreeMap::new(),
    };
    let installed = json(read, &vendor.join("composer/installed.json"))?;
    let packages = installed.get("packages").unwrap_or(&installed).as_array()?;
    let candidates: Vec<_> = packages
        .iter()
        .filter(|p| p.get("name").and_then(|v| v.as_str()) == Some(PACKAGE))
        .collect();
    if candidates.len() != 1 {
        return None;
    }
    let package = candidates[0];
    let dir = package
        .get("install-path")
        .or_else(|| package.get("install_path"))
        .and_then(|v| v.as_str())
        .map(|s| path(&vendor.join("composer"), s))
        .unwrap_or_else(|| vendor.join(PACKAGE));
    let pkg = json(read, &dir.join("composer.json"))?;
    if pkg.get("name")?.as_str() != Some(PACKAGE) {
        return None;
    }
    let declared = pkg
        .pointer("/extra/laravel/providers")?
        .as_array()?
        .iter()
        .any(|p| p.as_str() == Some(PROVIDER));
    let excluded = composer
        .pointer("/extra/laravel/dont-discover")
        .and_then(|v| v.as_array())
        .is_some_and(|a| {
            a.iter()
                .any(|p| matches!(p.as_str(), Some("*") | Some(PACKAGE)))
        });
    let explicit = [
        root.join("bootstrap/providers.php"),
        root.join("config/app.php"),
    ]
    .iter()
    .filter_map(|p| read(p))
    .any(|s| {
        let v = returned(&s, root);
        let providers = v.get("providers").unwrap_or(&v);
        providers
            .strings()
            .is_some_and(|a| a.iter().any(|s| s == PROVIDER))
    });
    if !(declared && !excluded || explicit) {
        return None;
    }
    let psrc = read(&dir.join("src/RouteAttributesServiceProvider.php"))?;
    let pmodel = crate::php::model::build(
        &dir.join("src/RouteAttributesServiceProvider.php"),
        &rustphp_syntax::php::parse(&psrc).syntax_node(),
    );
    if !pmodel
        .classes
        .iter()
        .any(|c| c.fqn.trim_start_matches('\\') == PROVIDER)
    {
        return None;
    }
    let mut psr = vec![];
    fn mappings(value: &serde_json::Value, base: &Path, out: &mut Vec<(String, PathBuf)>) {
        if let Some(m) = value.as_object() {
            for (n, v) in m {
                let dirs: Vec<_> = v
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                    .unwrap_or_else(|| v.as_str().into_iter().collect());
                for d in dirs {
                    out.push((n.clone(), path(base, d)))
                }
            }
        }
    }
    for key in ["/autoload/psr-4", "/autoload-dev/psr-4"] {
        if let Some(m) = composer.pointer(key) {
            mappings(m, root, &mut psr)
        }
    }
    for p in packages {
        let Some(name) = p.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let d = p
            .get("install-path")
            .or_else(|| p.get("install_path"))
            .and_then(|v| v.as_str())
            .map(|s| path(&vendor.join("composer"), s))
            .unwrap_or_else(|| vendor.join(name));
        if let Some(m) = p.pointer("/autoload/psr-4") {
            mappings(m, &d, &mut psr)
        }
    }
    if let Some(m) = pkg.pointer("/autoload/psr-4") {
        mappings(m, &dir, &mut psr)
    }
    psr.sort();
    psr.dedup();
    let app = super::normalize(&root.join("app"));
    let namespaces: Vec<_> = psr
        .iter()
        .filter(|(_, p)| *p == app)
        .map(|(n, _)| n.clone())
        .collect();
    if namespaces.len() != 1 {
        return None;
    }
    let config_path = root.join("config/route-attributes.php");
    let config_text = read(&config_path);
    if config_text.is_none() && config_path.exists() {
        return None;
    }
    let config = config_text.map(|s| returned(&s, root));
    let defaults = returned(&read(&dir.join("config/route-attributes.php"))?, root);
    let Val::Arr(mut defaults) = defaults else {
        return None;
    };
    if let Some(config) = config {
        let Val::Arr(overrides) = config else {
            return None;
        };
        for (k, v) in overrides {
            defaults.retain(|(key, _)| *key != k);
            defaults.push((k, v));
        }
    }
    Some(Provider {
        dir,
        version: package
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        app_namespace: namespaces[0].clone(),
        psr,
        classmap,
        config: Val::Arr(defaults),
        composer,
    })
}

#[derive(Clone, Default)]
struct Group {
    prefix: String,
    as_: String,
    domain: Option<String>,
    middleware: Vec<String>,
    wheres: BTreeMap<String, String>,
    scope: Option<bool>,
}
impl Group {
    fn from(v: &Val) -> Option<Self> {
        let Val::Arr(a) = v else { return None };
        let mut g = Self::default();
        for (k, v) in a {
            // ServiceProvider uses array_filter on directory group options.
            if v.truthy() == Some(false) {
                continue;
            }
            match k.as_deref()? {
                "prefix" => g.prefix = v.string()?,
                "as" => g.as_ = v.string()?,
                "domain" => {
                    g.domain = match v {
                        Val::Null => None,
                        _ => Some(v.string()?),
                    }
                }
                "middleware" => g.middleware = v.strings()?,
                "where" => g.wheres = v.map()?,
                "scope_bindings" => g.scope = Some(v.bool()?),
                "namespace" | "base_path" | "patterns" | "not_patterns" => {}
                _ => return None,
            }
        }
        Some(g)
    }
    fn nest(&self, b: &Self) -> Self {
        let mut out = self.clone();
        out.prefix = super::join_uri(&self.prefix, &b.prefix);
        out.as_.push_str(&b.as_);
        if b.domain.is_some() {
            out.domain = b.domain.clone()
        }
        out.middleware.extend(b.middleware.clone());
        out.wheres.extend(b.wheres.clone());
        if b.scope.is_some() {
            out.scope = b.scope
        }
        out
    }
}
struct Directory {
    dir: PathBuf,
    base: PathBuf,
    namespace: String,
    patterns: Vec<String>,
    not_patterns: Vec<String>,
    group: Group,
}
fn directories(root: &Path, p: &Provider) -> Option<Vec<Directory>> {
    let Val::Arr(a) = p.config.get("directories")? else {
        return None;
    };
    let mut out = vec![];
    for (k, v) in a {
        let (dir, base, namespace, patterns, not_patterns, group) = match v {
            Val::Str(s) => {
                let dir = path(root, s);
                let (base, ns) = if let Some(ns) = k {
                    (dir.clone(), ns.clone())
                } else {
                    (root.join("app"), p.app_namespace.clone())
                };
                (
                    dir,
                    base,
                    ns,
                    vec!["*.php".into()],
                    vec![],
                    Group::default(),
                )
            }
            Val::Arr(_) => {
                let dir = path(root, k.as_ref()?);
                let ns = v
                    .get("namespace")
                    .map(Val::string)
                    .transpose_option()?
                    .unwrap_or_else(|| p.app_namespace.clone());
                let base = v
                    .get("base_path")
                    .map(Val::string)
                    .transpose_option()?
                    .map(|s| path(root, &s))
                    .unwrap_or_else(|| {
                        if v.get("namespace").is_some() {
                            dir.clone()
                        } else {
                            root.join("app")
                        }
                    });
                let patterns = v
                    .get("patterns")
                    .map(Val::strings)
                    .transpose_option()?
                    .filter(|a| !a.is_empty())
                    .unwrap_or_else(|| vec!["*.php".into()]);
                let not = v
                    .get("not_patterns")
                    .map(Val::strings)
                    .transpose_option()?
                    .unwrap_or_default();
                (dir, base, ns, patterns, not, Group::from(v)?)
            }
            _ => return None,
        };
        if patterns
            .iter()
            .chain(&not_patterns)
            .any(|p| !simple_pattern(p))
        {
            return None;
        }
        out.push(Directory {
            dir,
            base,
            namespace,
            patterns,
            not_patterns,
            group,
        });
    }
    Some(out)
}
trait TransposeOption<T> {
    fn transpose_option(self) -> Option<Option<T>>;
}
impl<T> TransposeOption<T> for Option<Option<T>> {
    fn transpose_option(self) -> Option<Option<T>> {
        match self {
            Some(Some(v)) => Some(Some(v)),
            Some(None) => None,
            None => Some(None),
        }
    }
}
fn simple_pattern(p: &str) -> bool {
    !p.contains(['[', ']', '{', '}', '\\', '/']) && p.len() < 512
}
fn glob(p: &str, s: &str) -> bool {
    let (p, s) = (p.as_bytes(), s.as_bytes());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < s.len() {
        if i < p.len() && (p[i] == b'?' || p[i] == s[j]) {
            i += 1;
            j += 1
        } else if i < p.len() && p[i] == b'*' {
            star = Some(i);
            i += 1;
            mark = j
        } else if let Some(k) = star {
            mark += 1;
            j = mark;
            i = k + 1
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == b'*' {
        i += 1
    }
    i == p.len()
}

#[derive(Clone)]
struct Attribute {
    kind: String,
    args: BTreeMap<String, Val>,
    ranges: BTreeMap<String, TextRange>,
    location: Location,
}
struct Capture<'a, R: FnMut(&Path) -> Option<Arc<str>>> {
    root: &'a Path,
    provider: &'a Provider,
    read: &'a mut R,
    db: PhpDb,
    memory: Arc<MemorySource>,
    loaded: BTreeSet<PathBuf>,
    constructors: BTreeMap<String, Option<Vec<(String, Val)>>>,
}
impl<R: FnMut(&Path) -> Option<Arc<str>>> Capture<'_, R> {
    fn load(&mut self, p: &Path) -> Option<Arc<str>> {
        let p = super::normalize(p);
        let text = (self.read)(&p)?;
        if self.loaded.insert(p.clone()) {
            self.memory.insert(p.clone(), &text);
            self.db.set_overlay(p, &text);
        }
        Some(text)
    }
    fn class(&mut self, name: &str, depth: usize) -> Option<Arc<ClassInfo>> {
        if depth > 32 {
            return None;
        }
        let mut paths: Vec<_> = self
            .provider
            .classmap
            .get(&name.trim_start_matches('\\').to_ascii_lowercase())
            .cloned()
            .into_iter()
            .collect();
        for (ns, dir) in &self.provider.psr {
            if let Some(rest) = name.trim_start_matches('\\').strip_prefix(ns) {
                paths.push(dir.join(format!("{}.php", rest.replace('\\', "/"))))
            }
        }
        for p in paths {
            self.load(&p);
        }
        let files = self.db.class_declaration_files(name);
        if files.len() != 1 {
            return None;
        }
        if self
            .db
            .file_model(&files[0])?
            .classes
            .iter()
            .filter(|c| {
                c.fqn
                    .trim_start_matches('\\')
                    .eq_ignore_ascii_case(name.trim_start_matches('\\'))
            })
            .count()
            != 1
        {
            return None;
        }
        let c = self.db.class(name)?;
        let deps = c
            .traits
            .iter()
            .chain(c.parent.iter())
            .chain(c.interfaces.iter())
            .cloned()
            .collect::<Vec<_>>();
        for dep in deps {
            self.class(&dep, depth + 1)?;
        }
        Some(c)
    }
    fn constructor(&mut self, kind: &str) -> Option<Vec<(String, Val)>> {
        if let Some(v) = self.constructors.get(kind) {
            return v.clone();
        }
        let file = self.provider.dir.join(format!("src/Attributes/{kind}.php"));
        let src = self.load(&file)?;
        let root = rustphp_syntax::php::parse(&src).syntax_node();
        let model = self.db.file_model(&file)?;
        if model
            .classes
            .iter()
            .filter(|c| c.fqn.trim_start_matches('\\') == format!("{ATTR}{kind}"))
            .count()
            != 1
        {
            return None;
        }
        let method = root
            .descendants()
            .filter_map(ast::MethodDecl::cast)
            .find(|m| {
                m.name()
                    .is_some_and(|n| n.name().eq_ignore_ascii_case("__construct"))
            });
        let result = if let Some(m) = method {
            let mut out = vec![];
            for p in ast::FunctionLike::MethodDecl(m).params() {
                let default = p
                    .default()
                    .map(|e| eval_node(e.syntax(), self.root))
                    .unwrap_or(Val::Unknown);
                out.push((p.name()?, default));
            }
            Some(out)
        } else if kind == "Fallback" {
            Some(vec![])
        } else {
            None
        };
        self.constructors.insert(kind.into(), result.clone());
        result
    }
    fn attributes(&mut self, path: &Path, node: &PhpSyntaxNode) -> Option<Vec<Attribute>> {
        let groups: Vec<_> = node
            .children()
            .filter_map(ast::AttributeGroup::cast)
            .collect();
        let mut out = vec![];
        for attr in groups
            .into_iter()
            .flat_map(|g| g.attributes().collect::<Vec<_>>())
        {
            let names = NameContext::at(
                &node.ancestors().last()?,
                attr.syntax().text_range().start(),
            );
            let name = names.resolve_class_name(&attr.name()?.text_name());
            let Some(kind) = name.trim_start_matches('\\').strip_prefix(ATTR) else {
                continue;
            };
            if !matches!(
                kind,
                "Route"
                    | "Get"
                    | "Post"
                    | "Put"
                    | "Patch"
                    | "Delete"
                    | "Head"
                    | "Options"
                    | "Any"
                    | "Prefix"
                    | "Domain"
                    | "DomainFromConfig"
                    | "Group"
                    | "Middleware"
                    | "Where"
                    | "WhereAlpha"
                    | "WhereAlphaNumeric"
                    | "WhereNumber"
                    | "WhereUuid"
                    | "WhereUlid"
                    | "WhereIn"
                    | "Defaults"
                    | "ScopeBindings"
                    | "WithTrashed"
                    | "Fallback"
                    | "Resource"
                    | "ApiResource"
            ) {
                return None;
            }
            // A builtin name must resolve to its installed provider declaration.
            if self.db.class_declaration_files(&name).len() > 1 {
                return None;
            }
            let params = self.constructor(kind)?;
            let definitions = self.db.class_declaration_files(&name);
            if definitions.len() != 1
                || definitions[0] != self.provider.dir.join(format!("src/Attributes/{kind}.php"))
            {
                return None;
            }
            let is_class = ast::ClassLike::cast(node.clone()).is_some();
            let class_only = matches!(
                kind,
                "Prefix"
                    | "Domain"
                    | "DomainFromConfig"
                    | "Group"
                    | "Middleware"
                    | "Resource"
                    | "ApiResource"
            );
            let method_only = matches!(
                kind,
                "Route"
                    | "Get"
                    | "Post"
                    | "Put"
                    | "Patch"
                    | "Delete"
                    | "Head"
                    | "Options"
                    | "Any"
                    | "Fallback"
            );
            if is_class && method_only || !is_class && class_only {
                return None;
            }
            let repeatable = matches!(
                kind,
                "Route"
                    | "Get"
                    | "Post"
                    | "Put"
                    | "Patch"
                    | "Delete"
                    | "Head"
                    | "Options"
                    | "Any"
                    | "Group"
                    | "Where"
                    | "WhereAlpha"
                    | "WhereAlphaNumeric"
                    | "WhereNumber"
                    | "WhereUuid"
                    | "WhereUlid"
                    | "WhereIn"
                    | "Defaults"
            );
            if !repeatable && out.iter().any(|a: &Attribute| a.kind == kind) {
                return None;
            }
            let mut values: BTreeMap<_, _> = params.iter().cloned().collect();
            let mut ranges = BTreeMap::new();
            let mut used = BTreeSet::new();
            let mut positional = 0;
            let mut named = false;
            if let Some(args) = attr.args() {
                if args.is_first_class_callable() || args.is_partial_application() {
                    return None;
                }
                for arg in args.args() {
                    if arg.is_spread() {
                        return None;
                    }
                    let key = if let Some(n) = arg.name() {
                        named = true;
                        n.name()
                    } else {
                        if named {
                            return None;
                        }
                        let k = params.get(positional)?.0.clone();
                        positional += 1;
                        k
                    };
                    if !values.contains_key(&key) || !used.insert(key.clone()) {
                        return None;
                    }
                    let expr = arg.value()?;
                    let val = eval_node(expr.syntax(), self.root);
                    if val == Val::Unknown {
                        return None;
                    }
                    let range = expr.syntax().text_range();
                    let expression_text = expr.syntax().text().to_string();
                    let expression_php = format!("<?php {expression_text}");
                    let t = Toks::new(&expression_php);
                    let range = if t.len() == 2 && t.string(1).is_some() {
                        TextRange::new(
                            range.start() + TextSize::new(1),
                            range.end() - TextSize::new(1),
                        )
                    } else {
                        range
                    };
                    ranges.insert(key.clone(), range);
                    values.insert(key, val);
                }
            }
            if values.values().any(|v| *v == Val::Unknown) {
                return None;
            }
            if out.len() >= 128 {
                return None;
            }
            out.push(Attribute {
                kind: kind.into(),
                args: values,
                ranges,
                location: Location {
                    path: path.to_owned(),
                    range: attr.syntax().text_range(),
                },
            });
        }
        Some(out)
    }
}
fn eval_node(n: &PhpSyntaxNode, root: &Path) -> Val {
    // Standalone expression text has no opening tag: the normal lexer would
    // otherwise return InlineHtml rather than PHP expression tokens.
    let text = format!("<?php {}", n.text());
    let t = Toks::new(&text);
    let syntax = n.ancestors().last().unwrap_or_else(|| n.clone());
    value(
        &t,
        1,
        t.len(),
        &NameContext::at(&syntax, n.text_range().start()),
        root,
        0,
    )
}

fn arg<'a>(a: &'a Attribute, key: &str) -> Option<&'a Val> {
    a.args.get(key)
}
fn string(a: &Attribute, key: &str) -> Option<String> {
    arg(a, key)?.string()
}
fn strings(a: &Attribute, key: &str) -> Option<Vec<String>> {
    arg(a, key)?.strings()
}
fn bool_arg(a: &Attribute, key: &str) -> Option<bool> {
    arg(a, key)?.bool()
}
fn first<'a>(a: &'a [Attribute], kind: &str) -> Option<&'a Attribute> {
    a.iter().find(|a| a.kind == kind)
}
fn config_key<R: FnMut(&Path) -> Option<Arc<str>>>(root: &Path, key: &str, read: &mut R) -> Val {
    let mut parts = key.split('.');
    let Some(file) = parts.next().filter(|s| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    }) else {
        return Val::Unknown;
    };
    let config_path = root.join(format!("config/{file}.php"));
    let Some(src) = read(&config_path) else {
        return if config_path.exists() {
            Val::Unknown
        } else {
            Val::Null
        };
    };
    let mut v = returned(&src, root);
    for part in parts {
        v = match v {
            Val::Arr(_) => v.get(part).cloned().unwrap_or(Val::Null),
            _ => return Val::Unknown,
        }
    }
    v
}
fn class_groups<R: FnMut(&Path) -> Option<Arc<str>>>(
    root: &Path,
    a: &[Attribute],
    read: &mut R,
) -> Option<Vec<Group>> {
    let groups: Vec<_> = a.iter().filter(|a| a.kind == "Group").collect();
    if !groups.is_empty() {
        return groups
            .into_iter()
            .map(|a| {
                let g = Group {
                    prefix: arg(a, "prefix")
                        .filter(|v| v.truthy() != Some(false))
                        .map(Val::string)
                        .transpose_option()?
                        .unwrap_or_default(),
                    as_: arg(a, "as")
                        .filter(|v| v.truthy() != Some(false))
                        .map(Val::string)
                        .transpose_option()?
                        .unwrap_or_default(),
                    domain: arg(a, "domain")
                        .filter(|v| v.truthy() != Some(false))
                        .map(Val::string)
                        .transpose_option()?,
                    wheres: arg(a, "where")
                        .filter(|v| **v != Val::Null)
                        .map(Val::map)
                        .transpose_option()?
                        .unwrap_or_default(),
                    ..Default::default()
                };
                Some(g)
            })
            .collect();
    }
    let mut g = Group {
        prefix: first(a, "Prefix")
            .map(|a| string(a, "prefix"))
            .transpose_option()?
            .unwrap_or_default(),
        ..Default::default()
    };
    let from_config = if let Some(a) = first(a, "DomainFromConfig") {
        config_key(root, &string(a, "domain")?, read)
    } else {
        Val::Null
    };
    g.domain = match from_config {
        Val::Null => first(a, "Domain")
            .map(|a| string(a, "domain"))
            .transpose_option()?,
        Val::Str(s) => Some(s),
        _ => return None,
    };
    if g.prefix == "0" {
        g.prefix.clear();
    }
    if g.domain.as_deref() == Some("0") {
        g.domain = None;
    }
    Some(vec![g])
}
fn contracts(a: &[Attribute], details: &mut RouteDetails) -> Option<()> {
    for a in a {
        match a.kind.as_str() {
            "Where" => {
                details
                    .wheres
                    .insert(string(a, "param")?, string(a, "constraint")?);
            }
            "WhereIn" => {
                details
                    .wheres
                    .insert(string(a, "param")?, strings(a, "constraint")?.join("|"));
            }
            "WhereAlpha" | "WhereAlphaNumeric" | "WhereNumber" | "WhereUuid" | "WhereUlid" => {
                let regex = match a.kind.as_str() {
                    "WhereAlpha" => "[a-zA-Z]+",
                    "WhereAlphaNumeric" => "[a-zA-Z0-9]+",
                    "WhereNumber" => "[0-9]+",
                    "WhereUlid" => "[0-7][0-9A-HJKMNP-TV-Z]{25}",
                    _ => r"[\da-fA-F]{8}-[\da-fA-F]{4}-[\da-fA-F]{4}-[\da-fA-F]{4}-[\da-fA-F]{12}",
                };
                details.wheres.insert(string(a, "param")?, regex.into());
            }
            "Defaults" => {
                details.defaults.insert(
                    string(a, "key")?,
                    serde_json::Value::String(string(a, "value")?),
                );
            }
            "ScopeBindings" => details.scope_bindings = Some(bool_arg(a, "scopeBindings")?),
            "WithTrashed" => details.with_trashed = bool_arg(a, "withTrashed")?,
            "Fallback" => details.fallback = true,
            _ => {}
        }
    }
    Some(())
}
fn method_node(db: &PhpDb, loc: &Location) -> Option<ast::MethodDecl> {
    let root = db.parse(&loc.path)?.syntax_node();
    root.descendants()
        .filter_map(ast::MethodDecl::cast)
        .find(|m| {
            m.name()
                .is_some_and(|n| n.syntax().text_range() == loc.range)
        })
}

pub(super) fn collect(
    root: &Path,
    overlays: &BTreeMap<PathBuf, Arc<str>>,
    options: &AttributeRouteOptions,
    read: &mut impl FnMut(&Path) -> Option<Arc<str>>,
) -> Vec<Route> {
    collect_checked(root, overlays, options, read).unwrap_or_default()
}
fn collect_checked(
    root: &Path,
    overlays: &BTreeMap<PathBuf, Arc<str>>,
    options: &AttributeRouteOptions,
    read: &mut impl FnMut(&Path) -> Option<Arc<str>>,
) -> Option<Vec<Route>> {
    let p = provider(root, read)?;
    let level = options.php_level.or_else(|| {
        let s = p.composer.pointer("/config/platform/php")?.as_str()?;
        let mut a = s.split('.');
        Some((a.next()?.parse().ok()?, a.next()?.parse().ok()?))
    });
    if level.is_some_and(|v| v < (8, 0)) {
        return Some(vec![]);
    }
    if p.config.get("enabled")?.bool() != Some(true) {
        return Some(vec![]);
    }
    let middleware = p.config.get("middleware").unwrap_or(&Val::Null).strings()?;
    let scope = match p.config.get("scope-bindings").unwrap_or(&Val::Null) {
        Val::Null => None,
        Val::Bool(v) => Some(*v),
        _ => return None,
    };
    let dirs = directories(root, &p)?;
    let memory = Arc::new(MemorySource::default());
    let db = PhpDb::new(memory.clone());
    let mut c = Capture {
        root,
        provider: &p,
        read,
        db,
        memory,
        loaded: BTreeSet::new(),
        constructors: BTreeMap::new(),
    };
    // Capture overlays too, so a duplicate/unsaved declaration cannot silently
    // lose to whichever PSR path was read first.
    for (file, _) in overlays
        .iter()
        .filter(|(p, _)| p.extension().is_some_and(|e| e == "php"))
        .take(4096)
    {
        c.load(file);
    }
    let mut out = vec![];
    let mut output_bytes = 0usize;
    for dir in dirs {
        let mut files: Vec<_> = super::captured_route_files(&dir.dir)
            .into_iter()
            .chain(
                overlays
                    .keys()
                    .filter(|p| {
                        p.starts_with(super::normalize(&dir.dir))
                            && p.extension().is_some_and(|e| e == "php")
                    })
                    .cloned(),
            )
            .collect();
        files.sort();
        files.dedup();
        files.truncate(4096);
        let base = rustphp_core::vfs::canonicalize_plain(&dir.base)
            .unwrap_or_else(|_| super::normalize(&dir.base));
        let mut classes = vec![];
        for file in files {
            let name = file.file_name()?.to_str()?;
            if !dir.patterns.iter().any(|p| glob(p, name))
                || dir.not_patterns.iter().any(|p| glob(p, name))
            {
                continue;
            }
            let real = rustphp_core::vfs::canonicalize_plain(&file)
                .unwrap_or_else(|_| super::normalize(&file));
            let Ok(relative) = real.strip_prefix(&base) else {
                continue;
            };
            let relative = relative
                .with_extension("")
                .to_string_lossy()
                .replace('/', "\\");
            let expected = format!("{}\\{}", dir.namespace.trim_end_matches('\\'), relative);
            if c.load(&file).is_none() {
                continue;
            }
            let Some(class) = c.class(&expected, 0) else {
                continue;
            };
            if class.kind != ClassKind::Class || class.location.path != file {
                continue;
            }
            // The provider calls class_exists, not require(file). A configured
            // namespace does not install an autoloader. Require a captured
            // Composer path mapping (or an eagerly loaded autoload.files file).
            let autoloaded = p.psr.iter().any(|(ns, base)| {
                class
                    .fqn
                    .trim_start_matches('\\')
                    .strip_prefix(ns)
                    .is_some_and(|rest| {
                        let candidate = base.join(format!("{}.php", rest.replace('\\', "/")));
                        rustphp_core::vfs::canonicalize_plain(&candidate)
                            .unwrap_or_else(|_| super::normalize(&candidate))
                            == real
                    })
            }) || ["/autoload/files", "/autoload-dev/files"]
                .iter()
                .any(|key| {
                    p.composer
                        .pointer(key)
                        .and_then(|v| v.as_array())
                        .is_some_and(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str())
                                .any(|v| path(root, v) == file)
                        })
                });
            let autoloaded = p
                .classmap
                .get(&class.fqn.trim_start_matches('\\').to_ascii_lowercase())
                .map(|mapped| {
                    rustphp_core::vfs::canonicalize_plain(mapped)
                        .unwrap_or_else(|_| super::normalize(mapped))
                        == real
                })
                .unwrap_or(autoloaded);
            if !autoloaded {
                continue;
            }
            classes.push(class);
        }
        let mut grouped = vec![];
        for class in classes {
            let Some(root_node) = c.db.parse(&class.location.path).map(|p| p.syntax_node()) else {
                continue;
            };
            let Some(node) = root_node
                .descendants()
                .filter_map(ast::ClassLike::cast)
                .find(|n| {
                    n.name()
                        .is_some_and(|n| n.syntax().text_range() == class.location.range)
                })
            else {
                continue;
            };
            let Some(attrs) = c.attributes(&class.location.path, node.syntax()) else {
                continue;
            };
            let Some(groups) = class_groups(root, &attrs, c.read) else {
                continue;
            };
            for group in groups {
                grouped.push((group, class.clone(), attrs.clone()))
            }
        }
        grouped.sort_by_key(|(g, _, _)| g.domain.is_none());
        for (group, class, class_attrs) in grouped {
            let combined = dir.group.nest(&group);
            let mut class_details = RouteDetails {
                scope_bindings: scope,
                controller_location: Some(class.location.clone()),
                provider: Some(PACKAGE.into()),
                provider_version: p.version.clone(),
                ..RouteDetails::default()
            };
            if contracts(&class_attrs, &mut class_details).is_none() {
                continue;
            }
            let Some(class_middleware) = first(&class_attrs, "Middleware")
                .map(|a| strings(a, "middleware"))
                .transpose_option()
            else {
                continue;
            };
            let mut names = BTreeSet::new();
            collect_method_names(&mut c, &class, 0, false, &mut names);
            if names.iter().any(|method| {
                super::super::actions::physical_method(
                    &c.db,
                    &class,
                    method,
                    &mut BTreeSet::new(),
                    0,
                )
                .is_none()
            }) {
                continue;
            }
            for method in names {
                let Some(location) = super::super::actions::physical_method(
                    &c.db,
                    &class,
                    &method,
                    &mut BTreeSet::new(),
                    0,
                ) else {
                    continue;
                };
                let Some(node) = method_node(&c.db, &location) else {
                    continue;
                };
                let Some(attrs) = c.attributes(&location.path, node.syntax()) else {
                    continue;
                };
                let mut details = class_details.clone();
                if contracts(&attrs, &mut details).is_none() {
                    continue;
                }
                if details.wheres.is_empty() {
                    details.wheres = combined.wheres.clone()
                }
                details.domain = combined.domain.clone();
                if details.scope_bindings.is_none() {
                    details.scope_bindings = combined.scope
                }
                details.method_location = Some(location.clone());
                for attr in attrs.iter().filter(|a| {
                    matches!(
                        a.kind.as_str(),
                        "Route"
                            | "Get"
                            | "Post"
                            | "Put"
                            | "Patch"
                            | "Delete"
                            | "Head"
                            | "Options"
                            | "Any"
                    )
                }) {
                    let Some(uri) = string(attr, "uri") else {
                        continue;
                    };
                    let Some(mut methods) = http_methods(attr) else {
                        continue;
                    };
                    if methods.contains(&"GET".into()) && !methods.contains(&"HEAD".into()) {
                        methods.push("HEAD".into())
                    }
                    let Some(route_middleware) = strings(attr, "middleware") else {
                        continue;
                    };
                    let Some(excluded) = strings(attr, "withoutMiddleware") else {
                        continue;
                    };
                    let name = match arg(attr, "name") {
                        Some(Val::Null) => {
                            if combined.as_.is_empty() {
                                None
                            } else {
                                Some(combined.as_.clone())
                            }
                        }
                        Some(Val::Str(s)) => Some(format!("{}{s}", combined.as_)),
                        _ => continue,
                    };
                    let mut mw = combined.middleware.clone();
                    mw.extend(middleware.clone());
                    mw.extend(class_middleware.clone().unwrap_or_default());
                    mw.extend(route_middleware);
                    let mut detail = details.clone();
                    detail.excluded_middleware = excluded;
                    detail.attribute_location = Some(attr.location.clone());
                    let range = attr
                        .ranges
                        .get("name")
                        .or_else(|| attr.ranges.get("uri"))
                        .copied()
                        .unwrap_or(attr.location.range);
                    let source = c.db.text(&location.path)?;
                    let route = Route {
                        methods,
                        uri: super::join_uri(&combined.prefix, &uri),
                        name,
                        action: format!("{}@{method}", class.fqn.trim_start_matches('\\')),
                        controller: Some((
                            class.fqn.trim_start_matches('\\').into(),
                            method.clone(),
                        )),
                        middleware: mw,
                        file: location.path.clone(),
                        range,
                        line: source[..usize::from(range.start())].matches('\n').count(),
                        details: detail,
                    };
                    output_bytes = output_bytes.checked_add(route_bytes(&route))?;
                    if output_bytes > 64 * 1024 * 1024 || out.len() >= 20_000 {
                        return None;
                    }
                    out.push(route);
                }
            }
            if let Some(resource) = class_attrs
                .iter()
                .find(|a| matches!(a.kind.as_str(), "Resource" | "ApiResource"))
            {
                // Spatie's resource branch has its own Prefix/Domain group;
                // class Group/Where/Defaults/ScopeBindings do not apply there.
                let standalone: Vec<_> = class_attrs
                    .iter()
                    .filter(|a| a.kind != "Group" && a.kind != "DomainFromConfig")
                    .cloned()
                    .collect();
                if let Some(mut groups) = class_groups(root, &standalone, c.read) {
                    if let Some(group) = groups.pop() {
                        let group = dir.group.nest(&group);
                        let mut mw = group.middleware.clone();
                        mw.extend(middleware.clone());
                        mw.extend(class_middleware.clone().unwrap_or_default());
                        let resource_routes = resources(&mut c, &class, resource, &group, &mw);
                        for route in resource_routes {
                            output_bytes = output_bytes.checked_add(route_bytes(&route))?;
                            if output_bytes > 64 * 1024 * 1024 || out.len() >= 20_000 {
                                return None;
                            }
                            out.push(route);
                        }
                    }
                }
            }
        }
    }
    // Keep registration precedence; a later registration replaces only the
    // same method/domain/URI, rather than sorting routes by an invented key.
    let mut seen = BTreeSet::new();
    for route in out.iter_mut().rev() {
        route.methods.retain(|method| {
            seen.insert((
                method.clone(),
                route.details.domain.clone(),
                route.uri.clone(),
            ))
        });
    }
    out.retain(|r| !r.methods.is_empty());
    Some(out)
}
fn route_bytes(r: &Route) -> usize {
    r.uri.len()
        + r.name.as_ref().map_or(0, String::len)
        + r.action.len()
        + r.methods.iter().map(String::len).sum::<usize>()
        + r.middleware.iter().map(String::len).sum::<usize>()
        + r.details
            .excluded_middleware
            .iter()
            .map(String::len)
            .sum::<usize>()
        + r.details.domain.as_ref().map_or(0, String::len)
        + r.details
            .wheres
            .iter()
            .map(|(k, v)| k.len() + v.len())
            .sum::<usize>()
        + r.details
            .defaults
            .iter()
            .map(|(k, v)| k.len() + v.as_str().map_or(0, str::len))
            .sum::<usize>()
        + 1024 // owned DTOs, path/location copies and collection overhead
}
fn collect_method_names<R: FnMut(&Path) -> Option<Arc<str>>>(
    c: &mut Capture<'_, R>,
    class: &ClassInfo,
    depth: usize,
    inherited: bool,
    out: &mut BTreeSet<String>,
) {
    if depth > 32 || out.len() > 4096 {
        return;
    }
    for m in &class.methods {
        if !m.magic && (!inherited || m.visibility != Visibility::Private) {
            out.insert(m.name.clone());
        }
    }
    for alias in &class.trait_aliases {
        if let Some(alias) = &alias.alias {
            out.insert(alias.clone());
        }
    }
    for parent in &class.traits {
        if let Some(class) = c.class(parent, depth + 1) {
            collect_method_names(c, &class, depth + 1, inherited, out);
        }
    }
    if let Some(parent) = &class.parent {
        if let Some(class) = c.class(parent, depth + 1) {
            collect_method_names(c, &class, depth + 1, true, out);
        }
    }
}
fn http_methods(a: &Attribute) -> Option<Vec<String>> {
    let raw = if a.kind == "Route" {
        strings(a, "methods")?
    } else if a.kind == "Any" {
        VERBS.iter().map(|v| v.to_string()).collect()
    } else {
        vec![a.kind.to_uppercase()]
    };
    if raw.is_empty() || raw.len() > 64 {
        return None;
    }
    Some(
        raw.into_iter()
            .map(|m| {
                let upper = m.to_ascii_uppercase();
                if VERBS.contains(&upper.as_str()) {
                    upper
                } else {
                    m
                }
            })
            .collect(),
    )
}

fn resources<R: FnMut(&Path) -> Option<Arc<str>>>(
    c: &mut Capture<'_, R>,
    class: &ClassInfo,
    a: &Attribute,
    g: &Group,
    middleware: &[String],
) -> Vec<Route> {
    resources_checked(c, class, a, g, middleware).unwrap_or_default()
}
fn resources_checked<R: FnMut(&Path) -> Option<Arc<str>>>(
    c: &mut Capture<'_, R>,
    class: &ClassInfo,
    a: &Attribute,
    g: &Group,
    middleware: &[String],
) -> Option<Vec<Route>> {
    let resource = string(a, "resource")?;
    let parts: Vec<_> = resource.split('.').collect();
    if parts.is_empty()
        || parts.len() > 16
        || parts
            .iter()
            .any(|s| s.is_empty() || s.contains(['{', '}', '/']))
    {
        return None;
    }
    let api = a.kind == "ApiResource" || bool_arg(a, "apiResource").unwrap_or(false);
    let only = arg(a, "only")
        .filter(|v| **v != Val::Null)
        .map(Val::strings)
        .transpose_option()?;
    let except = arg(a, "except")
        .filter(|v| **v != Val::Null)
        .map(Val::strings)
        .transpose_option()?
        .unwrap_or_default();
    let shallow = arg(a, "shallow")
        .filter(|v| **v != Val::Null)
        .map(Val::bool)
        .transpose_option()?
        .unwrap_or(false);
    let parameters = arg(a, "parameters").filter(|v| **v != Val::Null);
    let parameters = match parameters {
        None | Some(Val::Str(_)) => BTreeMap::new(),
        Some(v) => v.map()?,
    };
    let mut base = String::new();
    for (i, p) in parts.iter().enumerate() {
        base = super::join_uri(&base, p);
        if i + 1 < parts.len() {
            let param = parameters
                .get(*p)
                .cloned()
                .unwrap_or_else(|| super::singular(p))
                .replace('-', "_");
            base = super::join_uri(&base, &format!("{{{param}}}"));
        }
    }
    let last = *parts.last()?;
    let param = parameters
        .get(last)
        .cloned()
        .unwrap_or_else(|| super::singular(last))
        .replace('-', "_");
    let mut out = vec![];
    for method in [
        "index", "create", "store", "show", "edit", "update", "destroy",
    ] {
        if api && matches!(method, "create" | "edit")
            || only
                .as_ref()
                .is_some_and(|a| !a.iter().any(|m| m == method))
            || except.iter().any(|m| m == method)
        {
            continue;
        }
        let member = matches!(method, "show" | "edit" | "update" | "destroy");
        let parent = if shallow && member {
            last.to_string()
        } else {
            base.clone()
        };
        let item = super::join_uri(&parent, &format!("{{{param}}}"));
        let (verbs, uri): (&[&str], String) = match method {
            "index" => (&["GET", "HEAD"], parent),
            "create" => (&["GET", "HEAD"], super::join_uri(&parent, "create")),
            "store" => (&["POST"], parent),
            "show" => (&["GET", "HEAD"], item),
            "edit" => (&["GET", "HEAD"], super::join_uri(&item, "edit")),
            "update" => (&["PUT", "PATCH"], item),
            _ => (&["DELETE"], item),
        };
        let name = match arg(a, "names") {
            None | Some(Val::Null) => format!(
                "{}.{}",
                if shallow && member {
                    last
                } else {
                    resource.as_str()
                },
                method
            ),
            Some(Val::Str(prefix)) => format!("{prefix}.{method}"),
            Some(v @ Val::Arr(_)) => v
                .get(method)
                .map(Val::string)
                .transpose_option()?
                .unwrap_or_else(|| {
                    format!(
                        "{}.{method}",
                        if shallow && member {
                            last
                        } else {
                            resource.as_str()
                        }
                    )
                }),
            _ => return None,
        };
        let location =
            super::super::actions::physical_method(&c.db, class, method, &mut BTreeSet::new(), 0);
        let range = a
            .ranges
            .get("resource")
            .copied()
            .unwrap_or(a.location.range);
        let src = c.db.text(&a.location.path)?;
        out.push(Route {
            methods: verbs.iter().map(|s| s.to_string()).collect(),
            uri: super::join_uri(&g.prefix, &uri),
            name: Some(format!("{}{name}", g.as_)),
            action: format!("{}@{method}", class.fqn.trim_start_matches('\\')),
            controller: Some((class.fqn.trim_start_matches('\\').into(), method.into())),
            middleware: middleware.to_vec(),
            file: a.location.path.clone(),
            range,
            line: src[..usize::from(range.start())].matches('\n').count(),
            details: RouteDetails {
                domain: g.domain.clone(),
                wheres: g.wheres.clone(),
                scope_bindings: g.scope,
                controller_location: Some(class.location.clone()),
                method_location: location,
                attribute_location: Some(a.location.clone()),
                provider: Some(PACKAGE.into()),
                provider_version: c.provider.version.clone(),
                ..RouteDetails::default()
            },
        });
    }
    Some(out)
}

#[cfg(test)]
#[path = "route_attributes_tests.rs"]
mod tests;
