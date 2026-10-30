use super::*;
use rustphp_syntax::yaml::{self, Document, Kind};
pub(super) struct Loaded {
    pub paths: BTreeMap<String, PathBuf>,
    pub configuration: Option<PathBuf>,
    pub symfony: bool,
    pub warnings: Vec<String>,
    pub classes: Vec<String>,
    pub bin_dir: PathBuf,
    pub configured_namespaces: BTreeSet<String>,
}
fn scalar(doc: &Document, id: usize) -> Result<&str, String> {
    match &doc.nodes[id].kind {
        Kind::Scalar { value, .. } => Ok(value),
        _ => Err("Dynamic/aliased migration configuration is unsupported".into()),
    }
}
fn member(doc: &Document, id: usize, name: &str) -> Option<usize> {
    let Kind::Mapping(entries) = &doc.nodes[id].kind else {
        return None;
    };
    entries
        .iter()
        .find_map(|(k, v)| (scalar(doc, *k).ok() == Some(name)).then_some(*v))
}
/// Statically declared namespace/path pairs and discovery warnings.
type ConfiguredMigrationPaths = (Vec<(String, String)>, Vec<String>);

fn yaml_config(text: &str) -> Result<ConfiguredMigrationPaths, String> {
    let docs = yaml::parse(text).map_err(|e| e.message)?;
    if docs.len() != 1 {
        return Err("Migration configuration must contain one YAML document".into());
    }
    let d = &docs[0];
    let root = member(d, d.root, "doctrine_migrations").unwrap_or(d.root);
    let mut paths = Vec::new();
    let mut classes = Vec::new();
    if let Some(id) = member(d, root, "migrations_paths") {
        let Kind::Mapping(entries) = &d.nodes[id].kind else {
            return Err("migrations_paths must be a static mapping".into());
        };
        for (k, v) in entries {
            paths.push((scalar(d, *k)?.into(), scalar(d, *v)?.into()));
        }
    }
    if let Some(id) = member(d, root, "migrations") {
        let Kind::Sequence(entries) = &d.nodes[id].kind else {
            return Err("migrations must be a static sequence".into());
        };
        for v in entries {
            classes.push(scalar(d, *v)?.into());
        }
    }
    Ok((paths, classes))
}
fn xml_config(text: &str) -> Result<ConfiguredMigrationPaths, String> {
    if text.contains("<!ENTITY") || text.contains("<!DOCTYPE") {
        return Err("Migration XML entities/DTDs are unsupported".into());
    }
    let paths =
        regex::Regex::new(r#"<path\s+namespace\s*=\s*["']([^"']+)["']\s*>([^<]+)</path>"#).unwrap();
    let classes = regex::Regex::new(r#"<migration\s+class\s*=\s*["']([^"']+)["']\s*/>"#).unwrap();
    let mut out = Vec::new();
    let comments = regex::Regex::new(r"(?s)<!--.*?-->").unwrap();
    let cleaned = comments.replace_all(text, "");
    let block = |name: &str| -> Result<&str, String> {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let Some(start) = cleaned.find(&open) else {
            return Ok("");
        };
        let start = start + open.len();
        let end = cleaned[start..]
            .find(&close)
            .ok_or("Unclosed migration XML collection")?
            + start;
        Ok(&cleaned[start..end])
    };
    for c in paths.captures_iter(block("migrations-paths")?) {
        if c[1].contains('&') || c[2].contains('&') {
            return Err("Escaped migration XML values are unsupported".into());
        }
        out.push((c[1].to_string(), c[2].trim().to_string()));
    }
    Ok((
        out,
        classes
            .captures_iter(block("migrations")?)
            .map(|c| c[1].to_string())
            .collect(),
    ))
}
fn php_string(text: &str) -> Option<String> {
    let php = format!("<?php {text}");
    let (tokens, _) = rustphp_syntax::php::tokenize(&php);
    let tokens: Vec<_> = tokens
        .into_iter()
        .filter(|t| !t.kind.is_trivia() && !t.kind.is_comment() && t.kind != T::OpenTag)
        .collect();
    if tokens.len() != 1 || tokens[0].kind != T::ConstantEncapsedString {
        return None;
    }
    let text = &php[tokens[0].range];
    let quote = text.chars().next()?;
    if text.len() < 2 || !matches!(quote, '\'' | '"') || !text.ends_with(quote) {
        return None;
    }
    let body = &text[1..text.len() - 1];
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '$' && quote == '"' {
            return None;
        }
        if ch == '\\' {
            let next = chars.next()?;
            if next == '\\' || next == quote {
                out.push(next);
            } else if quote == '\'' {
                out.push('\\');
                out.push(next);
            } else {
                return None;
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

fn php_class(expression: &str, source: &str) -> Option<String> {
    let (raw, constant) = expression.trim().rsplit_once("::")?;
    if !constant.trim().eq_ignore_ascii_case("class") {
        return None;
    }
    let raw = raw.trim();
    if raw.is_empty()
        || !raw
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\'))
    {
        return None;
    }
    if raw.starts_with('\\') {
        return Some(raw.trim_start_matches('\\').into());
    }
    let (tokens, _) = rustphp_syntax::php::tokenize(source);
    let tokens: Vec<_> = tokens
        .into_iter()
        .filter(|t| !t.kind.is_trivia() && !t.kind.is_comment())
        .collect();
    let text = |i: usize| tokens.get(i).map_or("", |t| &source[t.range]);
    let mut namespace = "";
    let mut imports = BTreeMap::new();
    for i in 0..tokens.len() {
        if tokens[i].kind == T::Namespace {
            namespace = text(i + 1).trim_matches('\\');
        }
        if tokens[i].kind == T::Use
            && text(i + 1).contains('\\')
            && tokens
                .get(i + 2)
                .is_some_and(|t| matches!(t.kind, T::As | T::Semicolon))
        {
            let name = text(i + 1).trim_start_matches('\\');
            let alias = if tokens.get(i + 2).is_some_and(|t| t.kind == T::As) {
                text(i + 3)
            } else {
                name.rsplit('\\').next()?
            };
            imports.insert(alias.to_ascii_lowercase(), name.to_string());
        }
    }
    let (first, tail) = raw.split_once('\\').unwrap_or((raw, ""));
    if let Some(import) = imports.get(&first.to_ascii_lowercase()) {
        Some(if tail.is_empty() {
            import.clone()
        } else {
            format!("{import}\\{tail}")
        })
    } else {
        Some(if namespace.is_empty() {
            raw.into()
        } else {
            format!("{namespace}\\{raw}")
        })
    }
}
fn php_config(text: &str, dir: &Path) -> Result<ConfiguredMigrationPaths, String> {
    use rustphp_syntax::php::ast::{self, PhpAstNode};
    use rustphp_syntax::php::{parse, PhpNodeKind as N};
    let parsed = parse(text);
    if !parsed.errors().is_empty() {
        return Err("Migration PHP configuration has syntax errors".into());
    }
    let root = parsed.syntax_node();
    let mut paths = Vec::new();
    let mut classes = Vec::new();
    let returned: Vec<_> = root
        .descendants()
        .filter(|n| {
            n.kind().node() == Some(N::ReturnStmt)
                && !n.ancestors().skip(1).any(|a| {
                    matches!(
                        a.kind().node(),
                        Some(N::Closure | N::ArrowFunction | N::FunctionDecl | N::MethodDecl)
                    )
                })
        })
        .collect();
    if returned.len() != 1 {
        return Err("Migration PHP configuration requires one unconditional static return".into());
    }
    if returned[0].ancestors().any(|n| {
        matches!(
            n.kind().node(),
            Some(N::IfStmt | N::SwitchStmt | N::TryStmt)
        )
    }) {
        return Err("Conditional migration configuration is unsupported".into());
    }
    let returned = returned
        .into_iter()
        .next()
        .and_then(|n| n.children().next())
        .and_then(ast::ArrayExpr::cast)
        .ok_or("Migration PHP configuration must return a static array")?;
    for item in returned.items() {
        let Some(key) = item.key().and_then(|n| php_string(&n.text())) else {
            continue;
        };
        if !matches!(key.as_str(), "migrations_paths" | "migrations") {
            continue;
        }
        let value = item.value().ok_or("Migration config value is missing")?;
        let array = ast::ArrayExpr::cast(value.syntax().clone())
            .ok_or("Dynamic migration PHP configuration is unsupported")?;
        for entry in array.items() {
            if key == "migrations_paths" {
                let ns = entry
                    .key()
                    .and_then(|n| php_string(&n.text()))
                    .ok_or("Migration namespace must be literal")?;
                let value = entry.value().ok_or("Migration path is missing")?.text();
                let path = if let Some(tail) = value.trim().strip_prefix("__DIR__") {
                    let tail = tail
                        .trim()
                        .strip_prefix('.')
                        .and_then(php_string)
                        .ok_or("Dynamic migration path is unsupported")?;
                    format!("{}{tail}", dir.to_string_lossy())
                } else {
                    php_string(&value).ok_or("Dynamic migration path is unsupported")?
                };
                paths.push((ns, path));
            } else {
                let value = entry.value().ok_or("Migration class is missing")?.text();
                if let Some(class) = php_string(&value).or_else(|| php_class(&value, text)) {
                    classes.push(class);
                } else {
                    return Err(
                        "Only literal or ::class configured migration names are supported".into(),
                    );
                }
            }
        }
    }
    // A source array is configuration data; closure-based fluent config needs
    // a separate typed loader, never execute it to discover the paths.
    if paths.is_empty()
        && classes.is_empty()
        && root
            .descendants()
            .any(|n| n.kind().node() == Some(N::Closure))
    {
        return Err(
            "Fluent/dynamic migration PHP configuration requires explicit static paths".into(),
        );
    }
    Ok((paths, classes))
}
pub(super) fn load(root: &Path, overlays: &Overlays) -> Result<Loaded, String> {
    let composer = root.join("composer.json");
    let json = if composer.is_file() {
        serde_json::from_str::<serde_json::Value>(&read(&composer, overlays)?)
            .map_err(|e| e.to_string())?
    } else {
        serde_json::Value::Null
    };
    let bundle = ["require", "require-dev"].iter().any(|section| {
        json.get(section)
            .and_then(|v| v.get("doctrine/doctrine-migrations-bundle"))
            .is_some()
    });
    let vendor_dir = json
        .get("config")
        .and_then(|v| v.get("vendor-dir"))
        .map(|v| v.as_str().ok_or("Composer vendor-dir must be static text"))
        .transpose()?
        .unwrap_or("vendor");
    let default_bin = format!("{vendor_dir}/bin");
    let bin_dir = json
        .get("config")
        .and_then(|v| v.get("bin-dir"))
        .map(|v| v.as_str().ok_or("Composer bin-dir must be static text"))
        .transpose()?
        .unwrap_or(&default_bin);
    if bin_dir.contains(['%', '$']) {
        return Err("Dynamic Composer bin-dir is unsupported".into());
    }
    let bin_dir = root.join(bin_dir);
    if !bin_dir.starts_with(root)
        || bin_dir
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("Composer bin-dir must remain inside the project".into());
    }
    let symfony_configs: Vec<_> = ["yaml", "yml", "xml", "php"]
        .iter()
        .map(|ext| root.join(format!("config/packages/doctrine_migrations.{ext}")))
        .filter(|p| p.is_file() || overlays.contains_key(p))
        .collect();
    let symfony = bundle || !symfony_configs.is_empty();
    let configs = if symfony {
        symfony_configs
    } else {
        ["php", "yaml", "yml", "xml", "json"]
            .iter()
            .map(|ext| root.join(format!("migrations.{ext}")))
            .filter(|p| p.is_file() || overlays.contains_key(p))
            .collect()
    };
    if configs.len() > 1 {
        return Err("Multiple migration configuration files found; choose one project configuration before running migrations".into());
    }
    let configuration = configs.first().cloned();
    let mut paths = BTreeMap::new();
    let mut classes = Vec::new();
    let mut warnings = Vec::new();
    for config in configs {
        let text = read(&config, overlays)?;
        let (entries, names) = match config.extension().and_then(|e| e.to_str()) {
            Some("yaml" | "yml") => yaml_config(&text)?,
            Some("xml") => xml_config(&text)?,
            Some("php") => php_config(&text, config.parent().unwrap_or(root))?,
            Some("json") => {
                let v: serde_json::Value =
                    serde_json::from_str(&text).map_err(|e| e.to_string())?;
                let entries = v
                    .get("migrations_paths")
                    .and_then(|v| v.as_object())
                    .map(|m| {
                        m.iter()
                            .map(|(k, v)| {
                                v.as_str()
                                    .map(|v| (k.clone(), v.into()))
                                    .ok_or("Migration path must be a string".to_string())
                            })
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                let names = v
                    .get("migrations")
                    .and_then(|v| v.as_array())
                    .map(|v| {
                        v.iter()
                            .map(|v| {
                                v.as_str()
                                    .map(str::to_string)
                                    .ok_or("Migration class must be a string".to_string())
                            })
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                (entries, names)
            }
            _ => unreachable!(),
        };
        for (ns, path) in entries {
            if ns.is_empty()
                || !ns
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\'))
            {
                return Err("Invalid migration namespace".into());
            }
            let path = path.replace("%kernel.project_dir%", &root.to_string_lossy());
            if path.contains(['%', '$']) {
                return Err("Unresolved migration path parameter".into());
            }
            let path = root.join(path);
            if path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            {
                return Err("Migration paths containing .. are unsupported".into());
            }
            let ns = ns.trim_matches('\\');
            if ns.is_empty() {
                return Err("Invalid empty migration namespace".into());
            }
            if paths.get(ns).is_some_and(|old| old != &path) {
                return Err("Conflicting migration namespace paths are ambiguous".into());
            }
            paths.insert(ns.into(), path);
        }
        classes.extend(names);
    }
    let configured_namespaces = paths.keys().cloned().collect();
    // Explicit class lists are located only through proven Composer PSR-4 roots.
    for class in &classes {
        let mut located = false;
        for section in ["autoload", "autoload-dev"] {
            if let Some(map) = json
                .get(section)
                .and_then(|v| v.get("psr-4"))
                .and_then(|v| v.as_object())
            {
                for (ns, value) in map {
                    if class.starts_with(ns) {
                        let dirs: Vec<_> = if let Some(s) = value.as_str() {
                            vec![s]
                        } else {
                            value
                                .as_array()
                                .map(|v| v.iter().filter_map(|v| v.as_str()).collect())
                                .unwrap_or_default()
                        };
                        for dir in dirs {
                            let path = root.join(dir);
                            if !path
                                .components()
                                .any(|c| c == std::path::Component::ParentDir)
                            {
                                paths.entry(ns.trim_matches('\\').into()).or_insert(path);
                                located = true;
                            }
                        }
                    }
                }
            }
        }
        if !located {
            warnings.push(format!(
                "Cannot statically locate configured migration class {class}"
            ));
        }
    }
    if paths.is_empty() {
        warnings.push(
            "No static migrations_paths were found; console configuration remains authoritative"
                .into(),
        );
    }
    Ok(Loaded {
        paths,
        configuration,
        symfony,
        warnings,
        classes,
        bin_dir,
        configured_namespaces,
    })
}
