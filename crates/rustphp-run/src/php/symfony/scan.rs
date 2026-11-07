//! Symfony definitions from the sources and the compiled container:
//! `#[Route]` / `#[AsCommand]` attributes, `config/routes*.yaml`,
//! `config/services*.yaml` (services and parameters) and the container XML dump.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Command, Location, Route, Service};

/// Definitions found in the project's own files.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub routes: Vec<Route>,
    pub route_incomplete: bool,
    pub commands: Vec<Command>,
    pub services: Vec<Service>,
    pub parameters: BTreeMap<String, String>,
    /// Class FQCN → file.
    pub classes: BTreeMap<String, PathBuf>,
}

fn php_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(dir).hidden(true).build();
    for entry in walker.flatten() {
        if entry.path().extension().is_some_and(|e| e == "php") {
            out.push(entry.path().to_path_buf());
        }
    }
    out.sort();
    out
}

/// The first string literal in `text` (`'…'` or `"…"`), with its value.
fn first_string(text: &str) -> Option<String> {
    let start = text.find(['\'', '"'])?;
    let quote = text[start..].chars().next()?;
    let end = text[start + 1..].find(quote)?;
    Some(text[start + 1..start + 1 + end].to_string())
}

/// `name: 'value'` (or `name="value"` in annotations) inside attribute arguments.
fn named_string(args: &str, name: &str) -> Option<String> {
    for separator in [":", "="] {
        let key = format!("{name}{separator}");
        let mut from = 0;
        while let Some(found) = args[from..].find(&key) {
            let at = from + found;
            let before = args[..at].chars().last();
            if before.is_none_or(|c| !c.is_alphanumeric() && c != '_') {
                let rest = args[at + key.len()..].trim_start();
                if rest.starts_with(['\'', '"']) {
                    return first_string(rest);
                }
            }
            from = at + key.len();
        }
    }
    None
}

/// The positional first argument (`#[Route('/path', …)]`), if it is a string.
fn positional_string(args: &str) -> Option<String> {
    let trimmed = args.trim_start();
    if trimmed.starts_with(['\'', '"']) {
        first_string(trimmed)
    } else {
        named_string(args, "path")
    }
}

/// `methods: ['GET', 'HEAD']` → `GET|HEAD`.
fn methods(args: &str) -> String {
    let Some(at) = args.find("methods") else {
        return "ANY".into();
    };
    let rest = &args[at..];
    let end = rest.find(']').unwrap_or(rest.len());
    let list: Vec<String> = rest[..end]
        .split(['\'', '"'])
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, m)| m.to_uppercase())
        .collect();
    if list.is_empty() {
        "ANY".into()
    } else {
        list.join("|")
    }
}

/// Attributes `#[Name(args)]` with their 1-based line and arguments.
fn attributes<'a>(source: &'a str, names: &[&str]) -> Vec<(usize, &'a str, &'a str, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = source[from..].find("#[") {
        let start = from + found + 2;
        let rest = &source[start..];
        let name_len = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '\\' || c == '_'))
            .unwrap_or(rest.len());
        let name = rest[..name_len].rsplit('\\').next().unwrap_or("");
        from = start;
        if !names.contains(&name) || !rest[name_len..].starts_with('(') {
            continue;
        }
        // Arguments up to the matching parenthesis (strings may hold `)`).
        let args_start = start + name_len + 1;
        let mut depth = 1;
        let mut quote: Option<char> = None;
        let mut end = args_start;
        for (index, c) in source[args_start..].char_indices() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None => match c {
                    '\'' | '"' => quote = Some(c),
                    '(' | '[' => depth += 1,
                    ')' | ']' => {
                        depth -= 1;
                        if depth == 0 {
                            end = args_start + index;
                            break;
                        }
                    }
                    _ => {}
                },
            }
        }
        let line = source[..start].matches('\n').count() + 1;
        out.push((line, name, &source[args_start..end], end));
        from = end.max(start);
    }
    out
}

fn class_of(source: &str) -> Option<(String, usize)> {
    let namespace = source
        .lines()
        .find_map(|l| l.trim().strip_prefix("namespace "))
        .map(|ns| ns.trim_end_matches(';').trim().to_string())
        .unwrap_or_default();
    let (index, line) = source.lines().enumerate().find(|(_, l)| {
        let words: Vec<&str> = l.split_whitespace().collect();
        words.iter().position(|w| *w == "class").is_some_and(|i| {
            i + 1 < words.len()
                && words[..i]
                    .iter()
                    .all(|w| matches!(*w, "final" | "abstract" | "readonly"))
        })
    })?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let position = words.iter().position(|w| *w == "class")?;
    let name = words[position + 1].trim_end_matches('{');
    Some((
        if namespace.is_empty() {
            name.to_string()
        } else {
            format!("{namespace}\\{name}")
        },
        index + 1,
    ))
}

/// The method declared right after offset `at`.
fn method_after(source: &str, at: usize) -> Option<String> {
    let rest = &source[at..];
    let found = rest.find("function ")?;
    Some(
        rest[found + 9..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect(),
    )
}

/// Routes and commands declared by attributes in one PHP file.
pub fn scan_php(path: &Path, source: &str, out: &mut Sources) {
    scan_php_mode(path, source, out, true)
}
fn scan_php_mode(path: &Path, source: &str, out: &mut Sources, include_routes: bool) {
    let Some((class, class_line)) = class_of(source) else {
        return;
    };
    out.classes.insert(class.clone(), path.to_path_buf());
    let class_offset = source
        .lines()
        .take(class_line - 1)
        .map(|l| l.len() + 1)
        .sum::<usize>();
    let mut prefix_path = String::new();
    let mut prefix_name = String::new();
    for (line, name, args, end) in attributes(
        source,
        if include_routes {
            &["Route", "AsCommand"]
        } else {
            &["AsCommand"]
        },
    ) {
        if name == "AsCommand" {
            if let Some(command) = named_string(args, "name").or_else(|| positional_string(args)) {
                out.commands.push(Command {
                    name: command,
                    description: named_string(args, "description").unwrap_or_default(),
                    usage: String::new(),
                    location: Some(Location {
                        path: path.to_path_buf(),
                        line,
                    }),
                });
            }
            continue;
        }
        if end < class_offset {
            // Class-level `#[Route]`: a prefix for the methods' routes.
            prefix_path = positional_string(args).unwrap_or_default();
            prefix_name = named_string(args, "name").unwrap_or_default();
            continue;
        }
        let Some(method) = method_after(source, end) else {
            continue;
        };
        let route_path = positional_string(args).unwrap_or_default();
        let name = named_string(args, "name").unwrap_or_else(|| {
            // Symfony's default name: `app_<class>_<method>` (lower case).
            let short = class.rsplit('\\').next().unwrap_or(&class);
            format!(
                "app_{}_{}",
                short.trim_end_matches("Controller").to_lowercase(),
                method.to_lowercase()
            )
        });
        if prefix_path.len() > 4096
            || prefix_name.len() > 512
            || route_path.len() > 4096
            || name.len() > 512
        {
            out.route_incomplete = true;
            continue;
        }
        out.routes.push(Route {
            name: format!("{prefix_name}{name}"),
            path: format!("{prefix_path}{route_path}"),
            methods: methods(args),
            controller: format!("{class}::{method}"),
            location: Some(Location {
                path: path.to_path_buf(),
                line,
            }),
        });
    }
}

/// `key: value` of a YAML line (unquoted).
fn yaml_pair(line: &str) -> Option<(usize, String, String)> {
    let indent = line.len() - line.trim_start().len();
    let trimmed = line.trim();
    if trimmed.starts_with('#') || trimmed.starts_with('-') {
        return None;
    }
    let (key, value) = trimmed.split_once(':')?;
    let key = key.trim().trim_matches(['\'', '"']).to_string();
    let value = value
        .split(" #")
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(['\'', '"'])
        .to_string();
    Some((indent, key, value))
}

/// Routes of a `config/routes*.yaml` file (entries with a `path`).
pub fn scan_routes_yaml(path: &Path, text: &str, out: &mut Sources) {
    let lines: Vec<&str> = text.lines().collect();
    let mut index = 0;
    while index < lines.len() {
        let Some((0, name, value)) = yaml_pair(lines[index]) else {
            index += 1;
            continue;
        };
        let start = index;
        let mut route = Route {
            name: name.clone(),
            methods: "ANY".into(),
            location: Some(Location {
                path: path.to_path_buf(),
                line: start + 1,
            }),
            ..Default::default()
        };
        index += 1;
        while index < lines.len()
            && (lines[index].trim().is_empty() || lines[index].starts_with(' '))
        {
            if let Some((_, key, value)) = yaml_pair(lines[index]) {
                match key.as_str() {
                    "path" => route.path = value,
                    "controller" => route.controller = value,
                    "methods" => {
                        route.methods = value
                            .trim_matches(['[', ']'])
                            .split(',')
                            .map(|m| m.trim().trim_matches(['\'', '"']).to_uppercase())
                            .filter(|m| !m.is_empty())
                            .collect::<Vec<_>>()
                            .join("|")
                    }
                    _ => {}
                }
            }
            index += 1;
        }
        if value.is_empty() && !route.path.is_empty() {
            out.routes.push(route);
        }
    }
}

/// Services and parameters of a `config/services*.yaml` file.
pub fn scan_services_yaml(path: &Path, text: &str, out: &mut Sources) {
    let lines: Vec<&str> = text.lines().collect();
    let mut section = String::new();
    let mut current: Option<Service> = None;
    let mut service_indent = usize::MAX;
    let flush = |current: &mut Option<Service>, out: &mut Sources| {
        if let Some(mut service) = current.take() {
            if service.class.is_empty() && service.alias.is_empty() && service.id.contains('\\') {
                service.class = service.id.clone();
            }
            out.services.push(service);
        }
    };
    for (index, line) in lines.iter().enumerate() {
        let Some((indent, key, value)) = yaml_pair(line) else {
            continue;
        };
        if indent == 0 {
            flush(&mut current, out);
            section = key;
            service_indent = usize::MAX;
            continue;
        }
        match section.as_str() {
            "parameters" => {
                out.parameters.insert(key, value);
            }
            "services" => {
                if service_indent == usize::MAX {
                    service_indent = indent;
                }
                if indent == service_indent {
                    flush(&mut current, out);
                    if key == "_defaults" || key == "_instanceof" || key.ends_with('\\') {
                        continue;
                    }
                    current = Some(Service {
                        id: key.clone(),
                        // `id: '@other'` is an alias.
                        alias: value.strip_prefix('@').unwrap_or("").to_string(),
                        class: if value.contains('\\') && !value.starts_with('@') {
                            value.clone()
                        } else {
                            String::new()
                        },
                        public: false,
                        tags: Vec::new(),
                        location: Some(Location {
                            path: path.to_path_buf(),
                            line: index + 1,
                        }),
                    });
                } else if let Some(service) = current.as_mut() {
                    match key.as_str() {
                        "class" => service.class = value,
                        "alias" => service.alias = value.trim_start_matches('@').to_string(),
                        "public" => service.public = value == "true",
                        "tags" => {
                            service.tags = value
                                .trim_matches(['[', ']'])
                                .split(',')
                                .map(|t| t.trim().trim_matches(['\'', '"']).to_string())
                                .filter(|t| !t.is_empty())
                                .collect()
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    flush(&mut current, out);
}

fn xml_attributes(tag: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut rest = tag;
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq]
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or("")
            .to_string();
        let after = &rest[eq + 2..];
        let Some(end) = after.find('"') else { break };
        out.insert(
            key,
            after[..end]
                .replace("&quot;", "\"")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&"),
        );
        rest = &after[end + 1..];
    }
    out
}

/// Services (with aliases and tags) and parameters of a compiled container XML dump.
pub fn container_xml(text: &str) -> (Vec<Service>, BTreeMap<String, String>) {
    let mut services = Vec::new();
    let mut parameters = BTreeMap::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        if let Some(body) = tag.strip_prefix("service ") {
            let attrs = xml_attributes(body);
            let Some(id) = attrs.get("id").cloned() else {
                continue;
            };
            services.push(Service {
                class: attrs.get("class").cloned().unwrap_or_default(),
                alias: attrs.get("alias").cloned().unwrap_or_default(),
                public: attrs.get("public").is_some_and(|p| p == "true"),
                id,
                tags: Vec::new(),
                location: None,
            });
        } else if let Some(body) = tag.strip_prefix("tag ") {
            if let (Some(service), Some(name)) =
                (services.last_mut(), xml_attributes(body).get("name"))
            {
                if !service.tags.contains(name) {
                    service.tags.push(name.clone());
                }
            }
        } else if let Some(body) = tag.strip_prefix("parameter ") {
            let attrs = xml_attributes(body);
            if let Some(key) = attrs.get("key") {
                let value = if body.ends_with('/') {
                    String::new()
                } else {
                    rest[..rest.find('<').unwrap_or(0)].to_string()
                };
                parameters.insert(key.clone(), value);
            }
        }
    }
    (services, parameters)
}

/// The project's definitions from `src/` and `config/`.
pub fn scan_sources(root: &Path) -> Sources {
    scan_sources_mode(root, true)
}
/// Avoid re-running the legacy route inventory before the bounded routing graph.
pub(super) fn scan_auxiliary_sources(root: &Path) -> Sources {
    scan_sources_mode(root, false)
}
fn scan_sources_mode(root: &Path, include_routes: bool) -> Sources {
    let mut out = Sources::default();
    for path in php_files(&root.join("src")) {
        if let Ok(source) = std::fs::read_to_string(&path) {
            scan_php_mode(&path, &source, &mut out, include_routes);
        }
    }
    let config = root.join("config");
    let mut yaml: Vec<PathBuf> = std::fs::read_dir(&config)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .chain(
            std::fs::read_dir(config.join("routes"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path()),
        )
        .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
        .collect();
    yaml.sort();
    for path in yaml {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let in_routes = path.parent().is_some_and(|p| p.ends_with("routes"));
        if name.starts_with("routes") || in_routes {
            if include_routes {
                scan_routes_yaml(&path, &text, &mut out);
            }
        } else if name.starts_with("services") {
            scan_services_yaml(&path, &text, &mut out);
        }
    }
    out
}

/// The location of `Class::method` (a controller), when the class is in the project.
pub fn method_location(
    root: &Path,
    classes: &BTreeMap<String, PathBuf>,
    controller: &str,
) -> Option<Location> {
    let (class, method) = controller
        .split_once("::")
        .unwrap_or((controller, "__invoke"));
    let path = classes.get(class.trim_start_matches('\\'))?;
    let source = std::fs::read_to_string(root.join(path)).ok()?;
    let line = source
        .lines()
        .position(|l| l.contains(&format!("function {method}(")))
        .map(|i| i + 1)
        .unwrap_or(1);
    Some(Location {
        path: path.clone(),
        line,
    })
}

/// Twig templates under `dir`, relative and sorted.
pub fn templates(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = ignore::WalkBuilder::new(dir)
        .hidden(true)
        .build()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "twig"))
        .filter_map(|e| {
            e.path()
                .strip_prefix(dir)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    out.sort();
    out
}

/// `@BundleAlias` roots of the bundles registered in `config/bundles.php`,
/// located through Composer's `vendor/composer/autoload_psr4.php` (the
/// directory of the bundle class file, as `Kernel::locateResource` resolves
/// it). Bounded, static and never executes PHP.
pub fn bundle_roots(root: &Path) -> BTreeMap<String, PathBuf> {
    let mut out = BTreeMap::new();
    let Ok(bundles) = std::fs::read_to_string(root.join("config/bundles.php")) else {
        return out;
    };
    let Ok(psr4) = std::fs::read_to_string(root.join("vendor/composer/autoload_psr4.php")) else {
        return out;
    };
    if bundles.len() > 256 * 1024 || psr4.len() > 4 * 1024 * 1024 {
        return out;
    }
    let vendor = root.join("vendor");
    let mut prefixes: Vec<(String, Vec<PathBuf>)> = Vec::new();
    for line in psr4.lines().take(20_000) {
        let line = line.trim();
        let Some((key, value)) = line.split_once("=>") else {
            continue;
        };
        let key = key.trim().trim_matches('\'').replace("\\\\", "\\");
        let mut dirs = Vec::new();
        for part in value.split(',') {
            let part = part.trim().trim_end_matches("),").trim_end_matches(')');
            let (base, rest) = if let Some(rest) = part.strip_prefix("$vendorDir . '") {
                (vendor.clone(), rest)
            } else if let Some(rest) = part.strip_prefix("$baseDir . '") {
                (root.to_path_buf(), rest)
            } else if let Some(rest) = part.strip_prefix("array($vendorDir . '") {
                (vendor.clone(), rest)
            } else if let Some(rest) = part.strip_prefix("array($baseDir . '") {
                (root.to_path_buf(), rest)
            } else {
                continue;
            };
            let rest = rest.trim_end_matches('\'').trim_end_matches("')");
            let rest = rest.trim_end_matches('\'');
            dirs.push(base.join(rest.trim_start_matches('/')));
        }
        if !key.is_empty() && !dirs.is_empty() {
            prefixes.push((key, dirs));
        }
    }
    let mut seen = 0;
    for piece in bundles.split("::class") {
        if seen >= 128 {
            break;
        }
        let fqn: String = piece
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '\\'))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let fqn = fqn.trim_start_matches('\\');
        let Some(short) = fqn.rsplit('\\').next().filter(|s| !s.is_empty()) else {
            continue;
        };
        seen += 1;
        let Some((prefix, dirs)) = prefixes
            .iter()
            .filter(|(prefix, _)| fqn.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
        else {
            continue;
        };
        let relative = format!("{}.php", fqn[prefix.len()..].replace('\\', "/"));
        for dir in dirs {
            let file = dir.join(&relative);
            if file.is_file() {
                if let Some(parent) = file.parent() {
                    out.entry(short.to_string())
                        .or_insert_with(|| parent.to_path_buf());
                }
                break;
            }
        }
    }
    out
}
