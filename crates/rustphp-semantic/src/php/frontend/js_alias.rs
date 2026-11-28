//! JavaScript / TypeScript / Vue import aliases of PHP projects (roadmap §9
//! "Frontend build tooling": `resources/js` aliases): `resolve.alias` of
//! `vite.config.*`, `mix.alias()` / webpack `resolve.alias` of
//! `webpack.mix.js`, `compilerOptions.paths` of `jsconfig.json` /
//! `tsconfig.json` (comments, trailing commas and relative `extends`
//! allowed), and the implicit `@` → `resources/js` of `laravel-vite-plugin`.
//!
//! Declarations of the same alias that disagree, or values that cannot be
//! evaluated statically, drop that alias: nothing is guessed. Targets stay
//! inside the project root (no `..`, no symlink escapes).
use rustphp_core::vfs::PlainCanonicalize as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::php::laravel::Problem;
use rustphp_core::{TextRange, TextSize};

/// One project import alias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsAlias {
    /// `@`, `~`, `@components`, `#lib`.
    pub find: String,
    /// `find/…` specifiers also match (`@/*` paths, every Vite string alias).
    pub prefix: bool,
    /// Candidate directories / files tried in order (TypeScript `paths`
    /// arrays may list several).
    pub targets: Vec<PathBuf>,
    /// The file that declared it (`vite.config.js`, `jsconfig.json`, …).
    pub origin: String,
}

const CONFIG_LIMIT: u64 = 1 << 20;
const SOURCE_EXTENSIONS: [&str; 8] = ["js", "mjs", "cjs", "ts", "jsx", "tsx", "vue", "svelte"];
const RESOLVE_EXTENSIONS: [&str; 11] = [
    "js", "mjs", "cjs", "ts", "mts", "cts", "jsx", "tsx", "vue", "svelte", "json",
];

fn read_config(path: &Path) -> Option<String> {
    if !path.is_file() || !path.metadata().is_ok_and(|m| m.len() <= CONFIG_LIMIT) {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// A project-relative path without traversal, URL or query syntax.
fn alias_path(root: &Path, value: &str) -> Option<PathBuf> {
    let relative = value.trim_start_matches("./").trim_start_matches('/');
    let relative = relative.trim_end_matches('/');
    if relative.is_empty() {
        return Some(root.to_path_buf());
    }
    if relative
        .split('/')
        .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || value.contains(['\\', '?', '#', ':'])
    {
        return None;
    }
    Some(root.join(relative))
}

/// JSON with comments and trailing commas (tsconfig / jsconfig dialect) as
/// strict JSON.
pub(crate) fn strip_jsonc(text: &str) -> String {
    strip_json_trailing_commas(&strip_json_comments(text))
}

fn strip_json_trailing_commas(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut string = false;
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        if string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                string = false;
            }
            out.push(ch);
            continue;
        }
        if ch == '"' {
            string = true;
        }
        if ch == ',' && matches!(text[i + 1..].trim_start().chars().next(), Some('}' | ']')) {
            continue;
        }
        out.push(ch);
    }
    out
}

fn strip_json_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut string = false;
    while i < bytes.len() {
        let c = bytes[i];
        if string {
            if c == b'\\' && i + 1 < bytes.len() {
                out.push_str(&text[i..i + 2]);
                i += 2;
                continue;
            }
            if c == b'"' {
                string = false;
            }
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        match c {
            b'"' => {
                string = true;
                out.push('"');
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            _ => {
                let ch = text[i..].chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// `compilerOptions.paths` of a ts/jsconfig, following relative `extends`.
fn tsconfig_aliases(root: &Path, file: &Path, depth: usize) -> Option<Result<Vec<JsAlias>, ()>> {
    let text = read_config(file)?;
    let Ok(config) = serde_json::from_str::<serde_json::Value>(&strip_jsonc(&text)) else {
        return Some(Err(()));
    };
    let dir = file.parent().unwrap_or(root);
    let options = config.get("compilerOptions");
    let Some(paths) = options.and_then(|o| o.get("paths")) else {
        if depth >= 3 {
            return None;
        }
        let parent = config.get("extends")?.as_str()?;
        if !parent.starts_with("./") && !parent.starts_with("../") {
            return None;
        }
        let parent = dir.join(parent);
        let parent = if parent.extension().is_some_and(|e| e == "json") {
            parent
        } else {
            let mut name = parent.into_os_string();
            name.push(".json");
            PathBuf::from(name)
        };
        let canonical = parent.canonicalize_plain().ok()?;
        if !canonical.starts_with(root.canonicalize_plain().ok()?) {
            return None;
        }
        return tsconfig_aliases(root, &canonical, depth + 1);
    };
    let base = match options
        .and_then(|o| o.get("baseUrl"))
        .and_then(serde_json::Value::as_str)
    {
        None | Some("." | "./") => dir.to_path_buf(),
        Some(base) => match alias_path(dir, base) {
            Some(base) => base,
            None => return Some(Err(())),
        },
    };
    let origin = file
        .strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .into_owned();
    let mut out = Vec::new();
    for (key, values) in paths.as_object()? {
        let (find, prefix) = match key.strip_suffix("/*") {
            Some(find) => (find, true),
            None if !key.contains('*') => (key.as_str(), false),
            None => continue,
        };
        let Some(values) = values.as_array() else {
            continue;
        };
        let mut targets = Vec::new();
        for value in values {
            let Some(value) = value.as_str() else {
                continue;
            };
            let value = if prefix {
                match value.strip_suffix("/*").or_else(|| value.strip_suffix('*')) {
                    Some(value) => value,
                    None => continue,
                }
            } else {
                value
            };
            if let Some(target) = alias_path(&base, value) {
                targets.push(target);
            }
        }
        if find.is_empty() || targets.is_empty() {
            continue;
        }
        out.push(JsAlias {
            find: find.into(),
            prefix,
            targets,
            origin: origin.clone(),
        });
    }
    Some(Ok(out))
}

/// The end of the JS expression starting at `from` (a top-level `,` or the
/// closing bracket of the enclosing literal).
fn expression_end(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
            }
            b',' if depth == 0 => return i,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// A plain string literal (no interpolation).
fn literal(expr: &str) -> Option<&str> {
    let expr = expr.trim();
    let quote = expr.chars().next()?;
    if !matches!(quote, '\'' | '"' | '`') || expr.len() < 2 || !expr.ends_with(quote) {
        return None;
    }
    let inner = &expr[1..expr.len() - 1];
    (!inner.contains(quote) && !inner.contains("${") && !inner.contains('\\')).then_some(inner)
}

/// Split call arguments at top-level commas.
fn arguments(args: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < args.len() {
        let end = expression_end(args, from);
        out.push(args[from..end].trim());
        from = end + 1;
    }
    out.retain(|a| !a.is_empty());
    out
}

#[derive(Debug, PartialEq, Eq)]
enum Value {
    /// A project path.
    Path(PathBuf),
    /// A package / bare-module replacement: not a project alias.
    Package,
    /// Not statically known.
    Unknown,
}

/// Evaluate an alias value of a JS build config relative to `root` (the
/// directory of the config file).
fn evaluate(root: &Path, expr: &str, bare_is_path: bool) -> Value {
    let expr = expr.trim();
    if let Some(text) = literal(expr) {
        if text.starts_with('/') || text.starts_with("./") || text == "." || bare_is_path {
            return alias_path(root, text).map_or(Value::Unknown, Value::Path);
        }
        return if text.starts_with("../") || text.contains(':') {
            Value::Unknown
        } else {
            Value::Package
        };
    }
    // `fileURLToPath(new URL('./x', import.meta.url))`, `new URL(…).pathname`.
    let unwrapped = expr
        .strip_prefix("fileURLToPath(")
        .or_else(|| expr.strip_prefix("url.fileURLToPath("))
        .and_then(|rest| rest.strip_suffix(')'))
        .map(str::trim)
        .unwrap_or(expr);
    let unwrapped = unwrapped.strip_suffix(".pathname").unwrap_or(unwrapped);
    if let Some(args) = unwrapped
        .strip_prefix("new URL(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let args = arguments(args);
        return match args.as_slice() {
            [path, base] if base.replace(' ', "") == "import.meta.url" => match literal(path) {
                Some(text) if text.starts_with("./") || text == "." => {
                    alias_path(root, text).map_or(Value::Unknown, Value::Path)
                }
                _ => Value::Unknown,
            },
            _ => Value::Unknown,
        };
    }
    for call in [
        "path.resolve(",
        "path.join(",
        "resolve(",
        "join(",
        "path.posix.resolve(",
        "path.posix.join(",
    ] {
        let Some(args) = expr
            .strip_prefix(call)
            .and_then(|rest| rest.strip_suffix(')'))
        else {
            continue;
        };
        let args = arguments(args);
        let mut parts = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let compact = arg.replace(' ', "");
            if index == 0
                && matches!(
                    compact.as_str(),
                    "__dirname" | "process.cwd()" | "import.meta.dirname"
                )
            {
                continue;
            }
            match literal(arg) {
                Some(text) if !text.starts_with('/') => parts.push(text),
                _ => return Value::Unknown,
            }
        }
        let joined = parts.join("/");
        return alias_path(root, &joined).map_or(Value::Unknown, Value::Path);
    }
    Value::Unknown
}

/// A JS object key: quoted string or identifier.
fn object_key(entry: &str) -> Option<(&str, &str)> {
    let entry = entry.trim_start();
    let (key, rest) = if let Some(quote @ ('\'' | '"')) = entry.chars().next() {
        let end = entry[1..].find(quote)? + 1;
        (&entry[1..end], &entry[end + 1..])
    } else {
        let end = entry
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
            .unwrap_or(entry.len());
        (&entry[..end], &entry[end..])
    };
    let value = rest.trim_start().strip_prefix(':')?;
    (!key.is_empty()).then_some((key, value))
}

/// `alias: { … }`, `alias: [ … ]` and `mix.alias({ … })` blocks of a JS
/// build config. `Err` marks a declared alias whose value is not static.
fn build_config_aliases(root: &Path, text: &str) -> Vec<(String, Result<Value, ()>)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("alias").map(|at| from + at) {
        from = at + 5;
        if text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            continue;
        }
        let rest = text[from..].trim_start();
        // `mix.alias({ '@': 'resources/js' })` takes project-relative paths.
        let call = rest.starts_with('(');
        let rest = match rest.strip_prefix(':').or_else(|| rest.strip_prefix('(')) {
            Some(rest) => rest.trim_start(),
            None => continue,
        };
        let open = text.len() - rest.len();
        let Some(kind @ ('{' | '[')) = rest.chars().next() else {
            continue;
        };
        // The matching bracket: skip entries separated by top-level commas.
        let mut close = open + 1;
        while close < text.len() && !matches!(text.as_bytes()[close], b'}' | b']' | b')') {
            close = expression_end(text, close);
            if close < text.len() && text.as_bytes()[close] == b',' {
                close += 1;
            }
        }
        let body = &text[open + 1..close.min(text.len())];
        let mut entry_from = 0;
        while entry_from < body.len() {
            let end = expression_end(body, entry_from);
            let entry = body[entry_from..end].trim();
            entry_from = end + 1;
            if entry.is_empty() {
                continue;
            }
            if kind == '{' {
                let Some((key, value)) = object_key(entry) else {
                    continue;
                };
                out.push((key.to_string(), Ok(evaluate(root, value, call))));
            } else {
                // `{ find: '@', replacement: … }`; regular-expression finds
                // are not static string aliases.
                let Some(object) = entry.strip_prefix('{').and_then(|e| e.strip_suffix('}')) else {
                    continue;
                };
                let mut find = None;
                let mut replacement = None;
                let mut field_from = 0;
                while field_from < object.len() {
                    let end = expression_end(object, field_from);
                    if let Some((key, value)) = object_key(&object[field_from..end]) {
                        match key {
                            "find" => find = literal(value).map(str::to_string),
                            "replacement" => replacement = Some(evaluate(root, value, call)),
                            _ => {}
                        }
                    }
                    field_from = end + 1;
                }
                if let (Some(find), Some(value)) = (find, replacement) {
                    out.push((find, Ok(value)));
                }
            }
        }
        from = close.max(from);
    }
    out
}

/// Every import alias the project declares (see the module documentation).
pub fn js_aliases(root: &Path) -> Vec<JsAlias> {
    // (find, prefix) → declarations; `None` marks an unusable declaration.
    let mut declared: Vec<(String, bool, Option<Vec<PathBuf>>, String)> = Vec::new();
    for file in ["jsconfig.json", "tsconfig.json"] {
        match tsconfig_aliases(root, &root.join(file), 0) {
            None => {}
            Some(Ok(aliases)) => {
                for alias in aliases {
                    declared.push((alias.find, alias.prefix, Some(alias.targets), alias.origin));
                }
            }
            // An unreadable config may hide any alias: declare none.
            Some(Err(())) => return Vec::new(),
        }
    }
    let mut laravel_plugin = false;
    let mut conventional = false;
    for file in [
        "vite.config.js",
        "vite.config.ts",
        "vite.config.mjs",
        "vite.config.mts",
        "vite.config.cjs",
        "webpack.mix.js",
        "webpack.config.js",
    ] {
        let Some(text) = read_config(&root.join(file)) else {
            continue;
        };
        conventional |= text.contains("resources/js");
        laravel_plugin |= file.starts_with("vite.") && text.contains("laravel-vite-plugin");
        for (find, value) in build_config_aliases(root, &text) {
            // Vite / webpack string aliases match `find` and `find/…`.
            let find = find.trim_end_matches('$').to_string();
            match value {
                Ok(Value::Path(target)) => {
                    declared.push((find, true, Some(vec![target]), file.into()))
                }
                Ok(Value::Package) => {}
                Ok(Value::Unknown) | Err(()) => declared.push((find, true, None, file.into())),
            }
        }
    }
    if (laravel_plugin || conventional)
        && !declared
            .iter()
            .any(|(find, prefix, ..)| find == "@" && *prefix)
    {
        declared.push((
            "@".into(),
            true,
            Some(vec![root.join("resources/js")]),
            if laravel_plugin {
                "laravel-vite-plugin".into()
            } else {
                "resources/js convention".into()
            },
        ));
    }
    let mut out: Vec<JsAlias> = Vec::new();
    let mut rejected: Vec<(String, bool)> = Vec::new();
    for (find, prefix, targets, origin) in declared {
        if rejected.contains(&(find.clone(), prefix)) {
            continue;
        }
        let Some(targets) = targets else {
            out.retain(|a| !(a.find == find && a.prefix == prefix));
            rejected.push((find, prefix));
            continue;
        };
        match out
            .iter()
            .position(|a| a.find == find && a.prefix == prefix)
        {
            Some(existing) if out[existing].targets[0] != targets[0] => {
                out.remove(existing);
                rejected.push((find, prefix));
            }
            Some(_) => {}
            None => out.push(JsAlias {
                find,
                prefix,
                targets,
                origin,
            }),
        }
    }
    out
}

/// A module specifier at `offset` in a static, dynamic or re-export import,
/// or a `require()`: `(specifier, range inside the quotes)`. Other strings
/// (template markup, comments, plain constants) are not paths.
pub fn js_import_specifier_at(text: &str, offset: usize) -> Option<(&str, Range<usize>)> {
    if !text.is_char_boundary(offset) {
        return None;
    }
    let line_start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[offset..]
        .find('\n')
        .map_or(text.len(), |at| offset + at);
    let quote = line_start + text[line_start..offset].rfind(['\'', '"'])?;
    if quote > line_start && text.as_bytes()[quote - 1] == b'\\' {
        return None;
    }
    let delimiter = text.as_bytes()[quote] as char;
    let close = quote + 1 + text[quote + 1..line_end].find(delimiter)?;
    if offset < quote + 1 || offset > close {
        return None;
    }
    // The opening quote of a string: an even count of quotes before it.
    if !text[line_start..quote]
        .matches(delimiter)
        .count()
        .is_multiple_of(2)
    {
        return None;
    }
    let specifier = &text[quote + 1..close];
    if specifier.is_empty() || specifier.contains(['\\', '\n']) {
        return None;
    }
    let prefix = text[line_start..quote].rsplit([';', '>']).next()?.trim();
    let from =
        (prefix.starts_with("import ") || prefix.starts_with("export ") || prefix.starts_with('}'))
            && (prefix.ends_with(" from") || prefix.ends_with("}from"));
    let dynamic = ["import(", "import (", "require(", "require ("]
        .iter()
        .any(|form| prefix.ends_with(form));
    (from || prefix == "import" || dynamic).then_some((specifier, quote + 1..close))
}

/// An `@/…` module specifier in an import (kept for the `@` convention).
pub fn js_import_alias_at(text: &str, offset: usize) -> Option<&str> {
    let (specifier, _) = js_import_specifier_at(text, offset)?;
    let rest = specifier.strip_prefix("@/")?;
    (!rest.is_empty()
        && !rest
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        && !specifier.contains(['?', '#']))
    .then_some(specifier)
}

/// The alias a specifier uses and the remainder after it (longest match).
fn matching_alias<'a>(
    aliases: &'a [JsAlias],
    specifier: &'a str,
) -> Option<(&'a JsAlias, &'a str)> {
    aliases
        .iter()
        .filter_map(|alias| {
            if specifier == alias.find {
                Some((alias, ""))
            } else if alias.prefix {
                specifier
                    .strip_prefix(alias.find.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .map(|rest| (alias, rest))
            } else {
                None
            }
        })
        .max_by_key(|(alias, _)| alias.find.len())
}

#[derive(Debug, PartialEq, Eq)]
enum Resolution {
    /// Not an alias import of this project.
    NotAlias,
    /// Traversal or an alias target outside the project.
    Rejected,
    Files(Vec<PathBuf>),
}

fn resolve_specifier(root: &Path, aliases: &[JsAlias], specifier: &str) -> Resolution {
    let specifier = specifier.split('?').next().unwrap_or(specifier);
    let Some((alias, rest)) = matching_alias(aliases, specifier) else {
        return Resolution::NotAlias;
    };
    if !rest.is_empty()
        && rest
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Resolution::Rejected;
    }
    let Ok(canonical_root) = root.canonicalize_plain() else {
        return Resolution::Rejected;
    };
    for target in &alias.targets {
        let base = if rest.is_empty() {
            target.clone()
        } else {
            target.join(rest)
        };
        let mut candidates = Vec::new();
        let ext = base
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some(ext) if !base.is_dir() => {
                candidates.push(base.clone());
                // TypeScript ESM: `./x.js` names the `x.ts` source.
                let swaps: &[&str] = match ext {
                    "js" => &["ts", "tsx"],
                    "jsx" => &["tsx"],
                    "mjs" => &["mts"],
                    "cjs" => &["cts"],
                    _ => &[],
                };
                if !base.is_file() {
                    for swap in swaps {
                        candidates.push(base.with_extension(swap));
                    }
                }
            }
            _ => {
                for ext in RESOLVE_EXTENSIONS {
                    let mut name = base.as_os_str().to_owned();
                    name.push(format!(".{ext}"));
                    candidates.push(PathBuf::from(name));
                    candidates.push(base.join(format!("index.{ext}")));
                }
            }
        }
        let mut found: Vec<PathBuf> = Vec::new();
        for candidate in candidates {
            let Ok(real) = candidate.canonicalize_plain() else {
                continue;
            };
            if !real.is_file() {
                continue;
            }
            if !real.starts_with(&canonical_root) {
                return Resolution::Rejected;
            }
            if !found.contains(&real) {
                found.push(real);
            }
        }
        if !found.is_empty() {
            return Resolution::Files(found);
        }
    }
    Resolution::Files(Vec::new())
}

fn importer_inside(root: &Path, path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if !SOURCE_EXTENSIONS.contains(&ext) && !matches!(ext, "mts" | "cts") {
        return false;
    }
    let Ok(canonical_root) = root.canonicalize_plain() else {
        return false;
    };
    // Editors can navigate imports from a new, unsaved source file. Resolve
    // its parent when the file itself is not yet present, while still checking
    // that the real path (including any symlinks) stays inside the project.
    let importer = match path.canonicalize_plain() {
        Ok(importer) => importer,
        Err(_) => match (
            path.parent().map(Path::canonicalize_plain),
            path.file_name(),
        ) {
            (Some(Ok(parent)), Some(name)) => parent.join(name),
            _ => return false,
        },
    };
    importer.starts_with(&canonical_root)
}

/// Resolve an aliased JS/TS/Vue import at `offset` to exactly one source file
/// inside the project. No file or conflicting extension/configuration means
/// no navigation.
pub fn js_alias_target(root: &Path, path: &Path, text: &str, offset: usize) -> Option<PathBuf> {
    if !importer_inside(root, path) {
        return None;
    }
    let (specifier, _) = js_import_specifier_at(text, offset)?;
    let aliases = js_aliases(root);
    match resolve_specifier(root, &aliases, specifier) {
        Resolution::Files(files) => match files.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Unresolved aliased imports of a JS/TS/Vue source: the alias is declared and
/// its target directory exists, but no file matches the specifier.
pub fn js_import_problems(root: &Path, path: &Path, text: &str) -> Vec<Problem> {
    if !importer_inside(root, path) {
        return Vec::new();
    }
    let aliases: Vec<JsAlias> = js_aliases(root)
        .into_iter()
        .filter(|alias| alias.targets.iter().any(|t| t.is_dir()))
        .collect();
    if aliases.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (at, ch) in text
        .char_indices()
        .filter(|(_, ch)| matches!(ch, '\'' | '"'))
    {
        if out.len() >= 200 {
            break;
        }
        let Some((specifier, range)) = js_import_specifier_at(text, at + ch.len_utf8()) else {
            continue;
        };
        if range.start != at + 1 || !seen.insert(range.start) {
            continue;
        }
        if let Resolution::Files(files) = resolve_specifier(root, &aliases, specifier) {
            if files.is_empty() {
                let (alias, _) =
                    matching_alias(&aliases, specifier.split('?').next().unwrap_or(specifier))
                        .expect("resolved specifiers match an alias");
                let target = alias.targets[0]
                    .strip_prefix(root)
                    .unwrap_or(&alias.targets[0])
                    .to_string_lossy()
                    .into_owned();
                out.push(Problem {
                    range: TextRange::new(
                        TextSize::from(range.start as u32),
                        TextSize::from(range.end as u32),
                    ),
                    message: format!(
                        "Cannot resolve '{specifier}': alias '{}' maps to '{target}' ({}), which has no such file",
                        alias.find, alias.origin
                    ),
                });
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "js_alias_tests.rs"]
mod tests;
