//! Drupal (roadmap §8.3): the installation and version, hook definitions
//! (`*.api.php`), hook implementations (`<module>_<hook>()` in `.module` /
//! `.install` / `.theme` / `.inc` files and `#[Hook('…')]` methods),
//! `.routing.yml` / `.services.yml` / `.info.yml` references, and generated
//! hook implementations.
use std::ops::Range;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use super::scan;

/// File extensions Drupal uses for PHP code besides `.php`.
pub const PHP_EXTENSIONS: &[&str] = &["module", "install", "theme", "profile", "engine", "inc"];

/// A hook declared in an `*.api.php` file (`function hook_form_alter(…)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookDef {
    /// The name without `hook_` (`form_alter`, `form_FORM_ID_alter`).
    pub name: String,
    /// The parameter list as written.
    pub params: String,
    /// The first line of its documentation.
    pub summary: String,
    pub path: PathBuf,
    /// 0-based line of the function name.
    pub line: usize,
}

impl HookDef {
    /// Upper-case segments are placeholders (`form_FORM_ID_alter` matches
    /// `form_user_login_form_alter`).
    pub fn matches(&self, name: &str) -> bool {
        if self.name == name {
            return true;
        }
        let mut parts: Vec<&str> = Vec::new();
        for part in self.name.split('_') {
            if is_placeholder(part) {
                if parts.last() != Some(&"*") {
                    parts.push("*");
                }
            } else {
                parts.push(part);
            }
        }
        if !parts.contains(&"*") {
            return false;
        }
        let pattern = parts.join("_");
        name.len() >= pattern.len() && super::wordpress::matches(&pattern, name)
    }

    /// The implementation stub of this hook for `module`: the function
    /// (name, parameters, empty body) after an `Implements hook_…()` comment.
    pub fn implementation(&self, function: &str) -> String {
        format!(
            "/**\n * Implements hook_{}().\n */\nfunction {function}({}) {{\n  \n}}\n",
            self.name, self.params
        )
    }
}

fn is_placeholder(part: &str) -> bool {
    !part.is_empty()
        && part
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// A hook implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookImpl {
    /// The hook name without `hook_`.
    pub hook: String,
    pub module: String,
    /// The implementing function, or `Class::method` for `#[Hook]` methods.
    pub function: String,
    pub path: PathBuf,
    pub line: usize,
    pub range: Range<usize>,
}

/// A service of a `*.services.yml` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    pub id: String,
    pub class: String,
    pub path: PathBuf,
    pub line: usize,
}

/// A route of a `*.routing.yml` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub name: String,
    pub path: String,
    /// `_controller` / `_form` / `_entity_form` / `_entity_list` value.
    pub handler: String,
    pub file: PathBuf,
    pub line: usize,
}

/// A module (or theme / profile): its `*.info.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    pub name: String,
    pub kind: String,
    pub dir: PathBuf,
}

/// The Drupal model of a project.
#[derive(Clone, Debug, Default)]
pub struct DrupalProject {
    /// The Drupal root (the directory holding `core/`).
    pub root: PathBuf,
    pub version: String,
    pub hooks: Vec<HookDef>,
    pub implementations: Vec<HookImpl>,
    pub services: Vec<Service>,
    pub routes: Vec<Route>,
    pub extensions: Vec<Extension>,
}

impl DrupalProject {
    pub fn hook(&self, name: &str) -> Option<&HookDef> {
        let name = name.strip_prefix("hook_").unwrap_or(name);
        self.hooks
            .iter()
            .find(|h| h.name == name)
            .or_else(|| self.hooks.iter().find(|h| h.matches(name)))
    }

    pub fn implementations_of(&self, hook: &str) -> Vec<&HookImpl> {
        let hook = hook.strip_prefix("hook_").unwrap_or(hook);
        let def = self.hooks.iter().find(|h| h.name == hook);
        self.implementations
            .iter()
            .filter(|i| i.hook == hook || def.is_some_and(|d| d.matches(&i.hook)))
            .collect()
    }

    pub fn service(&self, id: &str) -> Option<&Service> {
        self.services.iter().find(|s| s.id == id)
    }

    pub fn route(&self, name: &str) -> Option<&Route> {
        self.routes.iter().find(|r| r.name == name)
    }

    /// The directory of extension `name`.
    pub fn extension_dir(&self, name: &str) -> Option<&Path> {
        self.extensions
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.dir.as_path())
    }

    /// The file a class lives in by Drupal's PSR-4 layout:
    /// `Drupal\<ext>\X` → `<ext>/src/X.php`, `Drupal\Core\X` /
    /// `Drupal\Component\X` → `core/lib/Drupal/…`.
    pub fn class_file(&self, fqn: &str) -> Option<PathBuf> {
        let fqn = fqn.trim_start_matches('\\');
        let rest = fqn.strip_prefix("Drupal\\")?;
        let (first, tail) = rest.split_once('\\')?;
        let file = if matches!(first, "Core" | "Component") {
            self.root
                .join("core/lib/Drupal")
                .join(first)
                .join(tail.replace('\\', "/") + ".php")
        } else if first == "Tests" {
            self.root
                .join("core/tests/Drupal/Tests")
                .join(tail.replace('\\', "/") + ".php")
        } else {
            self.extension_dir(first)?
                .join("src")
                .join(tail.replace('\\', "/") + ".php")
        };
        file.is_file().then_some(file)
    }
}

/// The module a PHP file belongs to by name (`demo.module`, `demo.views.inc`
/// → `demo`), for files with a Drupal extension.
pub fn module_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let ext = path.extension()?.to_str()?;
    if !PHP_EXTENSIONS.contains(&ext) && !name.ends_with(".api.php") {
        return None;
    }
    Some(name.split('.').next()?.to_string())
}

/// Whether `root` is a Drupal site, or a module / theme / profile project.
pub fn detect(root: &Path) -> bool {
    drupal_root(root).is_some()
        || super::composer_requires(
            root,
            &[
                "drupal/core",
                "drupal/core-recommended",
                "drupal/recommended-project",
            ],
        )
        || is_extension_project(root)
}

fn is_extension_project(root: &Path) -> bool {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".info.yml"))
}

/// The Drupal root of `root` (the directory holding `core/lib/Drupal.php`):
/// `root`, `web/`, `docroot/`, `html/`, `public/`, or an ancestor (a module
/// inside a site).
pub fn drupal_root(root: &Path) -> Option<PathBuf> {
    let is_root = |dir: &Path| dir.join("core/lib/Drupal.php").is_file();
    ["", "web", "docroot", "html", "public"]
        .iter()
        .map(|d| root.join(d))
        .find(|d| is_root(d))
        .or_else(|| {
            root.ancestors()
                .skip(1)
                .find(|d| is_root(d))
                .map(Path::to_path_buf)
        })
}

/// `Drupal::VERSION` (`core/lib/Drupal.php`).
pub fn version(drupal_root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(drupal_root.join("core/lib/Drupal.php")).ok()?;
    let line = text.lines().find(|l| l.contains("const VERSION"))?;
    Some(line.split(['\'', '"']).nth(1)?.to_string())
}

/// The first line of the doc comment before byte `offset`.
fn doc_summary(src: &str, offset: usize) -> String {
    let before = &src[..offset];
    let Some(function) = before.rfind("function") else {
        return String::new();
    };
    let head = before[..function].trim_end();
    let Some(head) = head.strip_suffix("*/") else {
        return String::new();
    };
    let Some(start) = head.rfind("/**") else {
        return String::new();
    };
    head[start + 3..]
        .lines()
        .map(|l| l.trim().trim_start_matches('*').trim())
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string()
}

/// Hook definitions of an `*.api.php` file.
pub fn scan_api(path: &Path, src: &str) -> Vec<HookDef> {
    scan::scan(src)
        .functions
        .into_iter()
        .filter(|f| !f.method)
        .filter_map(|f| {
            let name = f.name.strip_prefix("hook_")?.to_string();
            Some(HookDef {
                summary: doc_summary(src, f.name_range.start),
                line: scan::line_of(src, f.name_range.start),
                name,
                params: f.params,
                path: path.to_path_buf(),
            })
        })
        .collect()
}

/// Hook implementations of a module file, or `#[Hook]` methods of a class.
/// `known` decides which `<module>_<rest>` functions implement a hook (so
/// that helper functions are not taken for hooks); `None` accepts all.
pub fn scan_implementations(
    path: &Path,
    src: &str,
    known: Option<&dyn Fn(&str) -> bool>,
) -> Vec<HookImpl> {
    let module = module_of(path);
    let scan = scan::scan(src);
    let mut out = Vec::new();
    for f in &scan.functions {
        let attributed = f
            .attributes
            .iter()
            .filter(|a| a.name.rsplit('\\').next() == Some("Hook"))
            .filter_map(|a| a.string.as_ref());
        for hook in attributed {
            out.push(HookImpl {
                hook: hook.value.clone(),
                module: drupal_module_of_class_path(path).unwrap_or_default(),
                function: match &f.class {
                    Some(class) => format!("{class}::{}", f.name),
                    None => f.name.clone(),
                },
                path: path.to_path_buf(),
                line: scan::line_of(src, f.name_range.start),
                range: f.name_range.clone(),
            });
        }
        let Some(module) = module.as_deref().filter(|_| !f.method) else {
            continue;
        };
        let Some(hook) = f
            .name
            .strip_prefix(module)
            .and_then(|r| r.strip_prefix('_'))
        else {
            continue;
        };
        if hook.is_empty() || known.is_some_and(|k| !k(hook)) {
            continue;
        }
        out.push(HookImpl {
            hook: hook.to_string(),
            module: module.to_string(),
            function: f.name.clone(),
            path: path.to_path_buf(),
            line: scan::line_of(src, f.name_range.start),
            range: f.name_range.clone(),
        });
    }
    out
}

/// `modules/custom/demo/src/Hook/DemoHooks.php` → `demo`.
fn drupal_module_of_class_path(path: &Path) -> Option<String> {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d.file_name().is_some_and(|n| n == "src") {
            return d.parent()?.file_name()?.to_str().map(str::to_string);
        }
        dir = d.parent();
    }
    None
}

/// A YAML key line: `(indent, key, value)`.
fn yaml_line(line: &str) -> Option<(usize, &str, &str)> {
    let indent = line.len() - line.trim_start().len();
    let trimmed = line.trim();
    if trimmed.starts_with('#') || trimmed.starts_with('-') {
        return None;
    }
    let (key, value) = trimmed.split_once(':')?;
    let value = value.split(" #").next().unwrap_or(value).trim();
    Some((
        indent,
        key.trim().trim_matches(['\'', '"']),
        value.trim_matches(['\'', '"']),
    ))
}

/// Services of a `*.services.yml` file.
pub fn scan_services_yml(path: &Path, src: &str) -> Vec<Service> {
    let mut out: Vec<Service> = Vec::new();
    let mut in_services = false;
    let mut service_indent = None;
    for (n, line) in src.lines().enumerate() {
        let Some((indent, key, value)) = yaml_line(line) else {
            continue;
        };
        if indent == 0 {
            in_services = key == "services";
            service_indent = None;
            continue;
        }
        if !in_services {
            continue;
        }
        let level = *service_indent.get_or_insert(indent);
        if indent == level {
            if key == "_defaults" {
                continue;
            }
            out.push(Service {
                id: key.to_string(),
                // `id: '@other'` aliases.
                class: value
                    .strip_prefix('@')
                    .map(str::to_string)
                    .unwrap_or_default(),
                path: path.to_path_buf(),
                line: n,
            });
        } else if indent > level && key == "class" {
            if let Some(last) = out.last_mut() {
                last.class = value.trim_start_matches('\\').to_string();
            }
        }
    }
    out
}

/// Routes of a `*.routing.yml` file.
pub fn scan_routing_yml(path: &Path, src: &str) -> Vec<Route> {
    let mut out: Vec<Route> = Vec::new();
    for (n, line) in src.lines().enumerate() {
        let Some((indent, key, value)) = yaml_line(line) else {
            continue;
        };
        if indent == 0 {
            if key == "route_callbacks" {
                continue;
            }
            out.push(Route {
                name: key.to_string(),
                path: String::new(),
                handler: String::new(),
                file: path.to_path_buf(),
                line: n,
            });
        } else if let Some(route) = out.last_mut() {
            match key {
                "path" => route.path = value.to_string(),
                "_controller" | "_form" | "_entity_form" | "_entity_list" | "_entity_view"
                    if route.handler.is_empty() =>
                {
                    route.handler = value.trim_start_matches('\\').to_string()
                }
                _ => {}
            }
        }
    }
    out
}

/// What a YAML value or PHP string refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A class (and method) by name (`\Drupal\demo\Controller\Demo::hello`).
    Class {
        fqn: String,
        member: Option<String>,
    },
    Service(String),
    Route(String),
    Hook(String),
}

/// A reference at a caret in a Drupal YAML file: the target and the text range.
pub fn yaml_reference_at(path: &Path, src: &str, offset: usize) -> Option<(Target, Range<usize>)> {
    let name = path.file_name()?.to_str()?;
    if !(name.ends_with(".services.yml")
        || name.ends_with(".routing.yml")
        || name.ends_with(".links.menu.yml")
        || name.ends_with(".links.task.yml")
        || name.ends_with(".links.action.yml"))
    {
        return None;
    }
    let line_start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
    let line_end = src[offset..].find('\n').map_or(src.len(), |i| offset + i);
    let line = &src[line_start..line_end];
    let trimmed = line.trim_start();
    let (key, value_start) = if let Some(item) = trimmed.strip_prefix('-') {
        ("", line.len() - item.len())
    } else {
        let colon = line.find(':')?;
        (line[..colon].trim().trim_matches(['\'', '"']), colon + 1)
    };
    // The token under the caret: a quoted or bare scalar, or a list item.
    let col = offset - line_start;
    if col < value_start {
        return None;
    }
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '\\' | ':' | '.' | '@' | '?');
    let start = line[..col]
        .rfind(|c: char| !is_part(c))
        .map_or(0, |i| i + 1)
        .max(value_start);
    let end = line[col..]
        .find(|c: char| !is_part(c))
        .map_or(line.len(), |i| col + i);
    let token = &line[start..end];
    if token.is_empty() {
        return None;
    }
    let range = line_start + start..line_start + end;
    if let Some(service) = token.strip_prefix('@') {
        let skip = 1 + usize::from(service.starts_with('?'));
        let service = service.trim_start_matches('?');
        return Some((
            Target::Service(service.to_string()),
            range.start + skip..range.end,
        ));
    }
    match key {
        "class" | "_form" | "_entity_form" | "_controller" | "_title_callback" | "factory"
        | "parent" | "_entity_list" => {
            if key == "parent" {
                return Some((Target::Service(token.to_string()), range));
            }
            let (fqn, member) = match token.split_once("::") {
                Some((class, method)) => (class, Some(method.to_string())),
                None => (token, None),
            };
            if !fqn.contains('\\') {
                // `_entity_form: node.edit`, a service-style controller `demo.x:method`.
                return None;
            }
            Some((
                Target::Class {
                    fqn: fqn.trim_start_matches('\\').to_string(),
                    member,
                },
                range,
            ))
        }
        "route_name" | "base_route" | "parent_id" => {
            Some((Target::Route(token.to_string()), range))
        }
        _ => None,
    }
}

/// PHP functions taking a service id / route name as an argument: `(name, arg)`.
const SERVICE_CALLS: &[(&str, usize)] = &[("service", 0), ("get", 0), ("has", 0)];
const ROUTE_CALLS: &[(&str, usize)] = &[
    ("fromRoute", 0),
    ("createFromRoute", 1),
    ("redirect", 0),
    ("setRedirect", 0),
    ("getRouteByName", 0),
];

/// A Drupal reference in a PHP string at `offset`: `\Drupal::service('…')`,
/// `$container->get('…')`, `Url::fromRoute('…')`, `#[Hook('…')]`.
pub fn php_reference_at(src: &str, offset: usize) -> Option<(Target, Range<usize>)> {
    let call = scan::caret_call(src, offset)?;
    let range = call.string.clone()?;
    let value = src[range.clone()].to_string();
    let receiver = call.receiver.as_deref().unwrap_or("").to_ascii_lowercase();
    if call.name == "Hook" && call.arg == 0 {
        return Some((Target::Hook(value), range));
    }
    if SERVICE_CALLS
        .iter()
        .any(|(n, a)| *n == call.name && *a == call.arg)
        && (receiver.ends_with("drupal") || receiver.contains("container"))
    {
        return Some((Target::Service(value), range));
    }
    if ROUTE_CALLS
        .iter()
        .any(|(n, a)| *n == call.name && *a == call.arg)
    {
        return Some((Target::Route(value), range));
    }
    None
}

/// The hook named in a comment at `offset` (`Implements hook_form_alter().`).
pub fn hook_in_comment_at(src: &str, offset: usize) -> Option<(String, Range<usize>)> {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let start = src[..offset]
        .rfind(|c: char| !is_ident(c))
        .map_or(0, |i| i + 1);
    let end = src[offset..]
        .find(|c: char| !is_ident(c))
        .map_or(src.len(), |i| offset + i);
    let word = &src[start..end];
    let hook = word.strip_prefix("hook_")?;
    let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
    let prefix = src[line_start..start].trim_start();
    (prefix.starts_with('*') || prefix.starts_with("//") || prefix.starts_with("/*"))
        .then(|| (hook.to_string(), start..end))
}

/// The function being declared at `offset` in a module file
/// (`function demo_fo|`): the module and the typed name's range.
pub fn declared_function_at(
    path: &Path,
    src: &str,
    offset: usize,
) -> Option<(String, Range<usize>)> {
    let module = module_of(path)?;
    let line_start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
    let head = &src[line_start..offset];
    let rest = head.trim_start().strip_prefix("function")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let name = rest.trim_start();
    if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some((module, offset - name.len()..offset))
}

/// Extension `*.info.yml` keys (completion).
pub const INFO_KEYS: &[&str] = &[
    "name",
    "type",
    "description",
    "package",
    "core_version_requirement",
    "dependencies",
    "test_dependencies",
    "configure",
    "hidden",
    "lifecycle",
    "lifecycle_link",
    "php",
    "version",
    "base theme",
    "libraries",
    "libraries-override",
    "libraries-extend",
    "regions",
    "stylesheets-remove",
    "logo",
    "install",
    "themes",
];

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() {
            if matches!(
                name.as_ref(),
                ".git" | "node_modules" | "vendor" | "files" | "tests" | "Tests" | "fixtures"
            ) {
                continue;
            }
            walk(&path, out, depth + 1);
        } else if kind.is_file()
            && (name.ends_with(".yml")
                || name.ends_with(".api.php")
                || PHP_EXTENSIONS
                    .iter()
                    .any(|e| name.ends_with(&format!(".{e}")))
                || (name.ends_with(".php")
                    && path.parent().is_some_and(|p| p.ends_with("src/Hook"))))
        {
            out.push(path);
        }
    }
}

/// Loads the Drupal model: `drupal_root` (core and its extensions) and the
/// project `root` (custom modules outside the Drupal root).
pub fn load(root: &Path, drupal_root: Option<&Path>) -> DrupalProject {
    let mut files = Vec::new();
    if let Some(dr) = drupal_root {
        walk(dr, &mut files, 0);
    }
    if drupal_root.is_none_or(|dr| !dr.starts_with(root) && !root.starts_with(dr)) {
        walk(root, &mut files, 0);
    }
    files.sort();
    files.dedup();
    let read = |p: &PathBuf| std::fs::read_to_string(p).ok();
    let hooks: Vec<HookDef> = files
        .par_iter()
        .filter(|p| p.to_string_lossy().ends_with(".api.php"))
        .flat_map_iter(|p| read(p).map(|s| scan_api(p, &s)).unwrap_or_default())
        .collect();
    let known = |name: &str| hooks.iter().any(|h| h.matches(name));
    let implementations: Vec<HookImpl> = files
        .par_iter()
        .filter(|p| {
            let s = p.to_string_lossy();
            !s.ends_with(".api.php") && !s.ends_with(".yml")
        })
        .flat_map_iter(|p| {
            read(p)
                .map(|s| scan_implementations(p, &s, Some(&known)))
                .unwrap_or_default()
        })
        .collect();
    let mut services = Vec::new();
    let mut routes = Vec::new();
    let mut extensions = Vec::new();
    for path in files
        .iter()
        .filter(|p| p.to_string_lossy().ends_with(".yml"))
    {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".services.yml") {
            if let Some(text) = read(path) {
                services.extend(scan_services_yml(path, &text));
            }
        } else if name.ends_with(".routing.yml") {
            if let Some(text) = read(path) {
                routes.extend(scan_routing_yml(path, &text));
            }
        } else if let Some(ext) = name.strip_suffix(".info.yml") {
            let kind = read(path)
                .and_then(|t| {
                    t.lines()
                        .find_map(|l| l.strip_prefix("type:").map(|v| v.trim().to_string()))
                })
                .unwrap_or_default();
            extensions.push(Extension {
                name: ext.to_string(),
                kind,
                dir: path.parent().map(Path::to_path_buf).unwrap_or_default(),
            });
        }
    }
    // `core.services.yml` services are not prefixed; `core` is an extension too.
    if let Some(dr) = drupal_root {
        extensions.push(Extension {
            name: "core".into(),
            kind: "core".into(),
            dir: dr.join("core"),
        });
    }
    DrupalProject {
        root: drupal_root.map(Path::to_path_buf).unwrap_or_default(),
        version: drupal_root.and_then(version).unwrap_or_default(),
        hooks,
        implementations,
        services,
        routes,
        extensions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const API: &str = "<?php\n/**\n * Perform alterations before a form is rendered.\n *\n * More text.\n */\nfunction hook_form_alter(&$form, \\Drupal\\Core\\Form\\FormStateInterface $form_state, $form_id): void {\n}\n\n/**\n * Provide a form-specific alteration.\n */\nfunction hook_form_FORM_ID_alter(&$form, $form_state, $form_id) {}\n";
    const MODULE: &str = "<?php\n/**\n * Implements hook_form_alter().\n */\nfunction demo_form_alter(&$form, $form_state, $form_id) {}\nfunction demo_form_user_login_form_alter(&$form) {}\nfunction demo_helper() {}\nfunction other_form_alter() {}\n";

    #[test]
    fn hooks_and_implementations() {
        let hooks = scan_api(Path::new("/d/core/form.api.php"), API);
        assert_eq!(hooks.len(), 2);
        assert_eq!(hooks[0].name, "form_alter");
        assert_eq!(
            hooks[0].summary,
            "Perform alterations before a form is rendered."
        );
        assert!(hooks[0].params.starts_with("&$form, \\Drupal"));
        assert_eq!(hooks[0].line, 6);
        assert!(hooks[1].matches("form_user_login_form_alter"));
        assert!(!hooks[1].matches("form_alter"));
        let known = |n: &str| hooks.iter().any(|h| h.matches(n));
        let impls = scan_implementations(
            Path::new("/d/modules/demo/demo.module"),
            MODULE,
            Some(&known),
        );
        let names: Vec<&str> = impls.iter().map(|i| i.hook.as_str()).collect();
        assert_eq!(names, ["form_alter", "form_user_login_form_alter"]);
        assert_eq!(impls[0].line, 4);
        let project = DrupalProject {
            hooks,
            implementations: impls,
            ..Default::default()
        };
        assert_eq!(
            project.implementations_of("hook_form_FORM_ID_alter").len(),
            1
        );
        assert_eq!(
            project.hook("form_user_login_form_alter").unwrap().name,
            "form_FORM_ID_alter"
        );
        let stub = project
            .hook("form_alter")
            .unwrap()
            .implementation("demo_form_alter");
        assert!(
            stub.contains("Implements hook_form_alter()")
                && stub.contains("function demo_form_alter(&$form")
        );
        // #[Hook] methods.
        let class = "<?php\nnamespace Drupal\\demo\\Hook;\nclass DemoHooks {\n  #[Hook('help')]\n  public function help($r) {}\n}\n";
        let impls = scan_implementations(
            Path::new("/d/modules/demo/src/Hook/DemoHooks.php"),
            class,
            None,
        );
        assert_eq!(impls.len(), 1);
        assert_eq!(
            (impls[0].hook.as_str(), impls[0].module.as_str()),
            ("help", "demo")
        );
        assert_eq!(impls[0].function, "DemoHooks::help");
        assert_eq!(
            module_of(Path::new("/m/demo.views.inc")).as_deref(),
            Some("demo")
        );
        assert!(module_of(Path::new("/m/Demo.php")).is_none());
    }

    #[test]
    fn yaml_files_and_references() {
        let services = "services:\n  demo.greeter:\n    class: Drupal\\demo\\Greeter\n    arguments: ['@current_user', '@?logger']\n  demo.alias: '@demo.greeter'\n";
        let list = scan_services_yml(Path::new("/m/demo.services.yml"), services);
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[0].id.as_str(), list[0].class.as_str(), list[0].line),
            ("demo.greeter", "Drupal\\demo\\Greeter", 1)
        );
        let path = Path::new("/m/demo.services.yml");
        let at = services.find("current_user").unwrap() + 3;
        assert_eq!(
            yaml_reference_at(path, services, at).unwrap().0,
            Target::Service("current_user".into())
        );
        let at = services.find("logger").unwrap() + 1;
        assert_eq!(
            yaml_reference_at(path, services, at).unwrap().0,
            Target::Service("logger".into())
        );
        let at = services.find("Greeter").unwrap();
        assert_eq!(
            yaml_reference_at(path, services, at).unwrap().0,
            Target::Class {
                fqn: "Drupal\\demo\\Greeter".into(),
                member: None
            }
        );
        let routing = "demo.hello:\n  path: '/hello/{name}'\n  defaults:\n    _controller: '\\Drupal\\demo\\Controller\\DemoController::hello'\n    _title: 'Hello'\n";
        let routes = scan_routing_yml(Path::new("/m/demo.routing.yml"), routing);
        assert_eq!(routes[0].name, "demo.hello");
        assert_eq!(routes[0].path, "/hello/{name}");
        assert_eq!(
            routes[0].handler,
            "Drupal\\demo\\Controller\\DemoController::hello"
        );
        let at = routing.find("DemoController").unwrap();
        assert_eq!(
            yaml_reference_at(Path::new("/m/demo.routing.yml"), routing, at)
                .unwrap()
                .0,
            Target::Class {
                fqn: "Drupal\\demo\\Controller\\DemoController".into(),
                member: Some("hello".into())
            }
        );
        assert!(yaml_reference_at(Path::new("/m/demo.routing.yml"), routing, 2).is_none());
    }

    #[test]
    fn php_references_comments_and_declarations() {
        let src = "<?php\n$s = \\Drupal::service('demo.greeter');\n$u = Url::fromRoute('demo.hello');\n#[Hook('help')]\n/**\n * Implements hook_theme().\n */\nfunction demo_th";
        let at = src.find("demo.greeter").unwrap() + 2;
        assert_eq!(
            php_reference_at(src, at).unwrap().0,
            Target::Service("demo.greeter".into())
        );
        let at = src.find("demo.hello").unwrap() + 2;
        assert_eq!(
            php_reference_at(src, at).unwrap().0,
            Target::Route("demo.hello".into())
        );
        let at = src.find("'help'").unwrap() + 2;
        assert_eq!(
            php_reference_at(src, at).unwrap().0,
            Target::Hook("help".into())
        );
        let at = src.find("hook_theme").unwrap() + 6;
        assert_eq!(hook_in_comment_at(src, at).unwrap().0, "theme");
        let (module, range) =
            declared_function_at(Path::new("/m/demo.module"), src, src.len()).unwrap();
        assert_eq!((module.as_str(), &src[range]), ("demo", "demo_th"));
        assert!(declared_function_at(Path::new("/m/Demo.php"), src, src.len()).is_none());
    }
}
