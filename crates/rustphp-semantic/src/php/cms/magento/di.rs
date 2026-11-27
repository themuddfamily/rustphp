//! Read-only Magento DI declaration relationships. Static configuration evidence,
//! never a claim that a plugin executes (final/public/runtime interception rules
//! still apply). Contract: Adobe Commerce plugins and DI configuration docs:
//! https://developer.adobe.com/commerce/php/development/components/plugins
//! https://developer.adobe.com/commerce/php/development/build/dependency-injection-file
use rustphp_core::vfs::PlainCanonicalize as _;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
#[cfg(test)]
mod tests;
mod xml;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub path: PathBuf,
    pub range: Range<usize>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Preference,
    Plugin {
        name: String,
        disabled: bool,
        sort_order: Option<i32>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    pub subject: String,
    pub implementation: String,
    pub kind: Kind,
    /// Empty means global; a nonempty area is a separate effective configuration.
    pub area: String,
    pub module: Option<String>,
    /// False when module activation/order/configuration could not be proven.
    pub certain: bool,
    pub subject_site: Site,
    pub implementation_site: Option<Site>,
    /// Includes overridden XML declarations and disable-only overrides.
    pub declarations: Vec<Site>,
}
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub relations: Vec<Relation>,
    pub sources: BTreeMap<PathBuf, Arc<str>>,
    pub errors: Vec<String>,
    pub incomplete: bool,
}
impl Snapshot {
    /// Exact classes plus explicitly resolved ancestors. Reverse implementation
    /// links are direct only. Disabled registrations remain navigable and labelled.
    pub fn for_class<'a>(&'a self, class: &str, ancestors: &[String]) -> Vec<&'a Relation> {
        let class = class.trim_start_matches('\\');
        self.relations
            .iter()
            .filter(|r| {
                r.subject.eq_ignore_ascii_case(class)
                    || r.implementation.eq_ignore_ascii_case(class)
                    || matches!(r.kind, Kind::Plugin { .. })
                        && ancestors
                            .iter()
                            .any(|p| r.subject.eq_ignore_ascii_case(p.trim_start_matches('\\')))
            })
            .collect()
    }
    /// Check all captured XML/module/deployment baselines, including unsaved
    /// overlays. Callers must additionally guard root/document/index generations.
    pub fn is_current(&self, mut source: impl FnMut(&Path) -> Option<String>) -> bool {
        self.sources
            .iter()
            .all(|(p, t)| source(p).is_some_and(|now| now == t.as_ref()))
    }
}
#[derive(Clone)]
struct Module {
    name: String,
    dir: PathBuf,
    after: Vec<String>,
}
#[derive(Clone)]
struct Declaration {
    subject: String,
    implementation: Option<String>,
    plugin: Option<String>,
    disabled: Option<bool>,
    sort: Option<i32>,
    subject_site: Site,
    implementation_site: Option<Site>,
    site: Site,
    module: Option<String>,
    area: String,
    certain: bool,
}
fn attr<'a>(e: &'a xml::Element, name: &str) -> Option<&'a xml::Attr> {
    e.attrs.get(name)
}
fn class(s: &str) -> Option<String> {
    let s = s.trim_start_matches('\\');
    (!s.is_empty()
        && s.split('\\').all(|p| {
            !p.is_empty()
                && p.chars()
                    .enumerate()
                    .all(|(i, c)| c == '_' || c.is_alphabetic() || i > 0 && c.is_ascii_digit())
        }))
    .then(|| s.into())
}
fn declarations(
    path: &Path,
    text: &str,
    module: Option<String>,
    area: String,
    certain: bool,
) -> Result<Vec<Declaration>, String> {
    let root = xml::parse(text)?;
    if root.name != "config" {
        return Err("Magento di.xml root must be config".into());
    }
    let mut out = Vec::new();
    for e in &root.children {
        match e.name.as_str() {
            "preference" => {
                let from = attr(e, "for").ok_or("Missing preference for")?;
                let to = attr(e, "type").ok_or("Missing preference type")?;
                let subject = class(&from.value).ok_or("Invalid preference class")?;
                let implementation = class(&to.value).ok_or("Invalid preference implementation")?;
                let site = Site {
                    path: path.into(),
                    range: from.range.clone(),
                };
                out.push(Declaration {
                    subject,
                    implementation: Some(implementation),
                    plugin: None,
                    disabled: None,
                    sort: None,
                    subject_site: site.clone(),
                    implementation_site: Some(Site {
                        path: path.into(),
                        range: to.range.clone(),
                    }),
                    site,
                    module: module.clone(),
                    area: area.clone(),
                    certain,
                });
            }
            "type" => {
                let from = attr(e, "name").ok_or("Missing observed type")?;
                let subject = class(&from.value).ok_or("Invalid observed class")?;
                for p in e.children.iter().filter(|p| p.name == "plugin") {
                    let name = attr(p, "name")
                        .filter(|a| !a.value.is_empty())
                        .ok_or("Missing plugin name")?;
                    let implementation = attr(p, "type")
                        .map(|a| class(&a.value).ok_or("Invalid plugin class"))
                        .transpose()?;
                    let disabled = attr(p, "disabled")
                        .map(|a| match a.value.as_str() {
                            "true" | "1" => Ok(true),
                            "false" | "0" => Ok(false),
                            _ => Err("Invalid plugin disabled flag"),
                        })
                        .transpose()?;
                    let sort = attr(p, "sortOrder")
                        .map(|a| {
                            a.value
                                .parse::<i32>()
                                .map_err(|_| "Invalid plugin sortOrder")
                        })
                        .transpose()?;
                    out.push(Declaration {
                        subject: subject.clone(),
                        implementation,
                        plugin: Some(name.value.clone()),
                        disabled,
                        sort,
                        subject_site: Site {
                            path: path.into(),
                            range: from.range.clone(),
                        },
                        implementation_site: attr(p, "type").map(|a| Site {
                            path: path.into(),
                            range: a.range.clone(),
                        }),
                        site: Site {
                            path: path.into(),
                            range: name.range.clone(),
                        },
                        module: module.clone(),
                        area: area.clone(),
                        certain,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(out)
}
/// Capture app/etc, app/code and Composer vendor module metadata without
/// interpreting registration.php/config.php. Canonical traversal is bounded and
/// does not follow external symlinks; unreadable/unsupported inputs are explicit.
/// Overlays are original host text, never generated PHP.
pub fn capture(root: &Path, overlays: &[(PathBuf, String)]) -> Snapshot {
    capture_with_cancel(root, overlays, || false)
}
/// Cooperative cancellation for the root-owned background gutter job.
pub fn capture_with_cancel(
    root: &Path,
    overlays: &[(PathBuf, String)],
    cancelled: impl Fn() -> bool,
) -> Snapshot {
    let mut snapshot = Snapshot::default();
    let Ok(root) = root.canonicalize_plain() else {
        snapshot.incomplete = true;
        snapshot
            .errors
            .push("Magento project root unavailable".into());
        return snapshot;
    };
    let overlays: BTreeMap<_, _> = overlays
        .iter()
        .map(|(p, t)| {
            (
                p.canonicalize_plain().unwrap_or_else(|_| p.clone()),
                t.as_str(),
            )
        })
        .collect();
    let mut paths = BTreeSet::new();
    let mut queue = vec![(root.clone(), 0usize)];
    let mut visited = BTreeSet::new();
    let mut dirs = 0;
    while let Some((dir, depth)) = queue.pop() {
        if cancelled() {
            snapshot.incomplete = true;
            snapshot
                .errors
                .push("Magento configuration capture cancelled".into());
            return snapshot;
        }
        let Ok(canonical) = dir.canonicalize_plain() else {
            continue;
        };
        if !canonical.starts_with(&root) {
            snapshot.incomplete = true;
            snapshot.errors.push(format!(
                "External Magento module directory not captured: {}",
                dir.display()
            ));
            continue;
        }
        if !visited.insert(canonical.clone()) {
            continue;
        }
        dirs += 1;
        if dirs > 20000 {
            snapshot.incomplete = true;
            snapshot
                .errors
                .push("Magento module directory limit exceeded".into());
            break;
        }
        let entries = match std::fs::read_dir(&canonical) {
            Ok(e) => e,
            Err(error) => {
                snapshot.incomplete = true;
                snapshot
                    .errors
                    .push(format!("{}: {error}", canonical.display()));
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    snapshot.incomplete = true;
                    snapshot.errors.push(error.to_string());
                    continue;
                }
            };
            let p = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if p.is_dir() {
                if depth < 10
                    && !matches!(
                        name.as_ref(),
                        ".git"
                            | "node_modules"
                            | "generated"
                            | "var"
                            | "pub"
                            | "media"
                            | ".rustphp"
                            | "target"
                    )
                {
                    queue.push((p, depth + 1));
                } else if depth >= 10 {
                    snapshot.incomplete = true;
                    snapshot
                        .errors
                        .push(format!("Magento module depth limit: {}", p.display()));
                }
            } else if name == "di.xml"
                || name == "module.xml"
                || p == root.join("app/etc/config.php")
            {
                paths.insert(p);
            }
        }
    }
    paths.extend(
        overlays
            .keys()
            .filter(|p| {
                p.starts_with(&root)
                    && (p
                        .file_name()
                        .is_some_and(|n| n == "di.xml" || n == "module.xml")
                        || **p == root.join("app/etc/config.php"))
            })
            .cloned(),
    );
    let mut bytes = 0;
    for path in paths {
        if cancelled() {
            snapshot.incomplete = true;
            snapshot
                .errors
                .push("Magento configuration capture cancelled".into());
            return snapshot;
        }
        if snapshot.sources.len() >= 4096 {
            snapshot.incomplete = true;
            snapshot
                .errors
                .push("Magento configuration file limit exceeded".into());
            break;
        }
        let text = if let Some(t) = overlays.get(&path) {
            Ok(t.to_string())
        } else {
            read(&path)
        };
        match text {
            Ok(text) if text.len() <= 1024 * 1024 && bytes + text.len() <= 16 * 1024 * 1024 => {
                bytes += text.len();
                snapshot.sources.insert(path, Arc::from(text));
            }
            Ok(_) => {
                snapshot.incomplete = true;
                snapshot.errors.push(format!(
                    "Magento configuration size limit: {}",
                    path.display()
                ));
            }
            Err(error) => {
                snapshot.incomplete = true;
                snapshot.errors.push(format!("{}: {error}", path.display()));
            }
        }
    }
    build(&root, snapshot)
}
fn read(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut text = String::new();
    file.take(1024 * 1024 + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    Ok(text)
}
#[derive(Clone, Debug)]
enum Value {
    Scalar(String),
    Map(Vec<(String, Value)>),
}
/// Deliberately static PHP data only. Calls, includes, interpolation, unpacking,
/// duplicate keys and statements before/after return are not evaluated.
fn deployment(text: &str) -> Option<Vec<(String, bool)>> {
    use rustphp_syntax::php::{lexer, token::PhpTokenKind as T};
    let (tokens, errors) = lexer::tokenize(text);
    if !errors.is_empty() {
        return None;
    }
    let tokens: Vec<_> = tokens
        .iter()
        .filter(|t| {
            !matches!(
                t.kind,
                T::Whitespace | T::Comment | T::DocComment | T::OpenTag | T::CloseTag
            )
        })
        .map(|t| t.text(text))
        .collect();
    fn value(t: &[&str], i: &mut usize, depth: usize) -> Option<Value> {
        if depth > 32 {
            return None;
        }
        let start = *t.get(*i)?;
        *i += 1;
        if start == "[" || start.eq_ignore_ascii_case("array") {
            let end = if start == "[" {
                "]"
            } else {
                if *t.get(*i)? != "(" {
                    return None;
                }
                *i += 1;
                ")"
            };
            let mut rows = Vec::new();
            while *t.get(*i)? != end {
                let first = value(t, i, depth + 1)?;
                let (key, v) = if t.get(*i) == Some(&"=>") {
                    let Value::Scalar(key) = first else {
                        return None;
                    };
                    *i += 1;
                    (key, value(t, i, depth + 1)?)
                } else {
                    (rows.len().to_string(), first)
                };
                if rows.iter().any(|(k, _)| k == &key) {
                    return None;
                }
                rows.push((key, v));
                match *t.get(*i)? {
                    "," => *i += 1,
                    e if e == end => {}
                    _ => return None,
                }
            }
            *i += 1;
            Some(Value::Map(rows))
        } else if (start.starts_with('\'') && start.ends_with('\''))
            || (start.starts_with('"') && start.ends_with('"'))
        {
            Some(Value::Scalar(super::super::scan::unquote(start)))
        } else if start.parse::<i64>().is_ok() || matches!(start, "true" | "false" | "null") {
            Some(Value::Scalar(start.into()))
        } else {
            None
        }
    }
    let mut i = 0;
    if !tokens.get(i)?.eq_ignore_ascii_case("return") {
        return None;
    }
    i += 1;
    let Value::Map(rows) = value(&tokens, &mut i, 0)? else {
        return None;
    };
    if tokens.get(i) == Some(&";") {
        i += 1
    }
    if i != tokens.len() {
        return None;
    }
    let Value::Map(modules) = &rows.iter().find(|(k, _)| k == "modules")?.1 else {
        return None;
    };
    modules
        .iter()
        .map(|(name, v)| {
            let Value::Scalar(v) = v else { return None };
            Some((
                name.clone(),
                match v.as_str() {
                    "1" | "true" => true,
                    "0" | "false" => false,
                    _ => return None,
                },
            ))
        })
        .collect()
}
fn build(root: &Path, mut snapshot: Snapshot) -> Snapshot {
    let mut modules = BTreeMap::new();
    for (path, text) in &snapshot.sources {
        if path.file_name().is_some_and(|n| n == "module.xml")
            && path.parent().is_some_and(|p| p.ends_with("etc"))
        {
            let parsed = (|| {
                let element = xml::parse(text)?;
                if element.name != "config" {
                    return Err("Invalid module.xml root".into());
                }
                let elements: Vec<_> = element
                    .children
                    .iter()
                    .filter(|e| e.name == "module")
                    .collect();
                if elements.len() != 1 {
                    return Err("Expected exactly one Magento module".into());
                }
                let m = elements[0];
                let name = attr(m, "name").ok_or("Missing module name")?.value.clone();
                let dir = path
                    .parent()
                    .and_then(Path::parent)
                    .ok_or("Missing module directory")?
                    .to_path_buf();
                let after = m
                    .children
                    .iter()
                    .filter(|e| e.name == "sequence")
                    .flat_map(|e| e.children.iter())
                    .filter(|e| e.name == "module")
                    .filter_map(|e| attr(e, "name").map(|a| a.value.clone()))
                    .collect();
                Ok::<_, String>(Module { name, dir, after })
            })();
            match parsed {
                Ok(module) => {
                    if modules.insert(module.name.clone(), module).is_some() {
                        snapshot.incomplete = true;
                        snapshot.errors.push("Duplicate Magento module name".into())
                    }
                }
                Err(error) => {
                    snapshot.incomplete = true;
                    snapshot.errors.push(format!("{}: {error}", path.display()))
                }
            }
        }
    }
    let configured = snapshot
        .sources
        .get(&root.join("app/etc/config.php"))
        .and_then(|text| deployment(text));
    let proven = configured.is_some();
    if !proven {
        snapshot.errors.push(
            "Magento module activation/order is not statically proven; showing declarations".into(),
        );
    }
    let mut order = if let Some(rows) = &configured {
        rows.iter()
            .filter(|(_, enabled)| *enabled)
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>()
    } else {
        modules.keys().cloned().collect()
    };
    // Without deployment data use sequence only as a presentation order. It is
    // not promoted to evidence of activation or the installed runtime order.
    if !proven {
        let mut sorted = Vec::new();
        let mut remaining: BTreeSet<_> = order.iter().cloned().collect();
        while !remaining.is_empty() {
            let next = remaining
                .iter()
                .find(|name| {
                    modules
                        .get(*name)
                        .is_none_or(|m| m.after.iter().all(|p| !remaining.contains(p)))
                })
                .cloned();
            let Some(next) = next else {
                snapshot.incomplete = true;
                snapshot.errors.push("Magento module sequence cycle".into());
                break;
            };
            remaining.remove(&next);
            sorted.push(next)
        }
        sorted.extend(remaining);
        order = sorted;
    }
    if proven && order.iter().any(|n| !modules.contains_key(n)) {
        snapshot.incomplete = true;
        snapshot
            .errors
            .push("Enabled Magento module metadata is missing from the captured roots".into())
    }
    let mut inputs = Vec::new();
    let initial = root.join("app/etc/di.xml");
    if snapshot.sources.contains_key(&initial) {
        inputs.push((initial, None, String::new()))
    }
    let mut areas = BTreeSet::new();
    for name in &order {
        if let Some(module) = modules.get(name) {
            let etc = module.dir.join("etc");
            let global = etc.join("di.xml");
            if snapshot.sources.contains_key(&global) {
                inputs.push((global, Some(name.clone()), String::new()))
            }
            for path in snapshot.sources.keys() {
                if path.file_name().is_some_and(|n| n == "di.xml")
                    && path.parent().and_then(Path::parent) == Some(etc.as_path())
                {
                    if let Some(area) = path
                        .parent()
                        .and_then(Path::file_name)
                        .and_then(|n| n.to_str())
                    {
                        areas.insert(area.to_string());
                    }
                }
            }
        }
    }
    for area in &areas {
        for name in &order {
            if let Some(module) = modules.get(name) {
                let path = module.dir.join("etc").join(area).join("di.xml");
                if snapshot.sources.contains_key(&path) {
                    inputs.push((path, Some(name.clone()), area.clone()));
                }
            }
        }
    }
    let mut parsed = Vec::new();
    let mut virtuals: BTreeMap<(String, String), (String, Site)> = BTreeMap::new();
    for (path, module, area) in inputs {
        let text = &snapshot.sources[&path];
        match declarations(
            &path,
            text,
            module,
            area.clone(),
            proven && !snapshot.incomplete,
        ) {
            Ok(rows) => parsed.extend(rows),
            Err(error) => {
                snapshot.incomplete = true;
                snapshot.errors.push(format!("{}: {error}", path.display()));
                continue;
            }
        }
        if let Ok(element) = xml::parse(text) {
            for e in element.children.iter().filter(|e| e.name == "virtualType") {
                if let (Some(name), Some(ty)) = (attr(e, "name"), attr(e, "type")) {
                    if let Some(target) = class(&ty.value) {
                        virtuals.insert(
                            (area.clone(), name.value.clone()),
                            (
                                target,
                                Site {
                                    path: path.clone(),
                                    range: ty.range.clone(),
                                },
                            ),
                        );
                    }
                }
            }
        }
    }
    // Apply whole global sequence first, then that area's declarations. Areas
    // never leak into each other; disabled-only declarations retain prior type.
    let mut scopes = vec![String::new()];
    scopes.extend(areas);
    for area in scopes {
        let mut effective: BTreeMap<(String, Option<String>), Relation> = BTreeMap::new();
        let rows = parsed
            .iter()
            .filter(|d| d.area.is_empty())
            .chain(parsed.iter().filter(|d| !area.is_empty() && d.area == area));
        for d in rows {
            let key = (d.subject.clone(), d.plugin.clone());
            let kind = if let Some(name) = &d.plugin {
                Kind::Plugin {
                    name: name.clone(),
                    disabled: d.disabled.unwrap_or(false),
                    sort_order: d.sort,
                }
            } else {
                Kind::Preference
            };
            let entry = effective.entry(key).or_insert_with(|| Relation {
                subject: d.subject.clone(),
                implementation: String::new(),
                kind,
                area: area.clone(),
                module: d.module.clone(),
                certain: d.certain,
                subject_site: d.subject_site.clone(),
                implementation_site: None,
                declarations: Vec::new(),
            });
            if let Some(implementation) = &d.implementation {
                entry.implementation = implementation.clone();
                entry.implementation_site = d.implementation_site.clone()
            }
            if let Kind::Plugin {
                disabled,
                sort_order,
                ..
            } = &mut entry.kind
            {
                if let Some(v) = d.disabled {
                    *disabled = v
                }
                if let Some(v) = d.sort {
                    *sort_order = Some(v)
                }
            }
            entry.module = d.module.clone();
            entry.subject_site = d.subject_site.clone();
            entry.certain &= d.certain;
            entry.declarations.push(d.site.clone());
        }
        for mut relation in effective.into_values() {
            let mut seen = BTreeSet::new();
            loop {
                if !seen.insert(relation.implementation.clone()) {
                    relation.certain = false;
                    snapshot.incomplete = true;
                    break;
                }
                let v = virtuals
                    .get(&(area.clone(), relation.implementation.clone()))
                    .or_else(|| virtuals.get(&(String::new(), relation.implementation.clone())));
                let Some((target, site)) = v else { break };
                relation.implementation = target.clone();
                relation.implementation_site = Some(site.clone());
                if seen.len() > 64 {
                    relation.certain = false;
                    break;
                }
            }
            if relation.implementation.is_empty() {
                relation.certain = false;
                snapshot.incomplete = true
            }
            snapshot.relations.push(relation);
        }
    }
    if snapshot.incomplete {
        for relation in &mut snapshot.relations {
            relation.certain = false
        }
    }
    snapshot
}
