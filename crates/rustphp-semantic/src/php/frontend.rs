//! Front-end assets in PHP projects (roadmap §9 "Frontend build tooling",
//! "Vue/React/Alpine in PHP projects"): Vite (`@vite(...)`,
//! `Vite::asset()`), Laravel Mix (`mix()`, `mix-manifest.json`,
//! `webpack.mix.js`) and `asset()` path resolution and completion; Inertia
//! page names (`Inertia::render()`, `inertia()`, `Route::inertia()`);
//! Alpine.js attributes; and Tailwind CSS class names in `class="…"`.
mod assets;
pub use assets::{asset_problems, asset_query_at, candidates_for_query, resolve_query, AssetQuery};

use std::ops::Range;
use std::path::{Path, PathBuf};

use super::cms::scan;

/// What an asset string refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    /// A Vite entry or asset (project-relative: `resources/js/app.js`).
    Vite,
    /// A Laravel Mix output (`js/app.js`, from `mix-manifest.json`).
    Mix,
    /// A file below `public/` (`asset('css/app.css')`).
    Public,
    /// An Inertia page (`Users/Index`).
    InertiaPage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetRef {
    pub kind: AssetKind,
    pub name: String,
    /// The text inside the quotes.
    pub range: Range<usize>,
}

/// The call around a string at `offset`, also when the string is an
/// element of an array argument (`@vite(['a.css', 'b.js'])`): `(callee,
/// receiver, argument index, string range)`.
fn string_call(text: &str, offset: usize) -> Option<(String, Option<String>, usize, Range<usize>)> {
    // The innermost string: the nearest quote before the caret on its line
    // (template attributes nest quotes: `src="{{ asset('x') }}"`).
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let quote = line_start + text[line_start..offset].rfind(['\'', '"'])?;
    let q = text.as_bytes()[quote];
    let start = quote + 1;
    let end = text[start..]
        .find(|c: char| c as u32 == q as u32 || c == '\n')
        .map_or(text.len(), |i| start + i);
    if let Some(call) = scan::call_before(text, quote, Some(start..end)) {
        return Some((call.name, call.receiver, call.arg, start..end));
    }
    // An element of an array argument (`@vite(['a.css', 'b.js'])`).
    let bracket = text[..quote].rfind('[')?;
    if text[bracket..quote].contains(']') {
        return None;
    }
    let call = scan::call_before(text, bracket, None)?;
    Some((call.name, call.receiver, call.arg, start..end))
}

/// The asset reference at `offset` (PHP or Blade).
pub fn asset_at(text: &str, offset: usize) -> Option<AssetRef> {
    if !text.is_char_boundary(offset) {
        return None;
    }
    let (name, receiver, arg, range) = string_call(text, offset)?;
    if offset < range.start || offset > range.end {
        return None;
    }
    let receiver = receiver.as_deref().map(|r| r.trim_start_matches('\\'));
    let kind = match (name.as_str(), receiver, arg) {
        // `@vite(...)` (Blade) / `Vite::asset()` / `Vite::content()`.
        ("vite", None, 0) => AssetKind::Vite,
        ("asset" | "content", Some(r), 0) if r.rsplit('\\').next() == Some("Vite") => {
            AssetKind::Vite
        }
        ("mix", None, 0) => AssetKind::Mix,
        ("asset" | "secure_asset", None, 0) => AssetKind::Public,
        ("render", Some(r), 0) if r.ends_with("Inertia") => AssetKind::InertiaPage,
        ("inertia", None, 0) => AssetKind::InertiaPage,
        ("inertia", Some(r), 1) if r.ends_with("Route") => AssetKind::InertiaPage,
        _ => return None,
    };
    Some(AssetRef {
        kind,
        name: text[range.clone()].to_string(),
        range,
    })
}

/// Page extensions Inertia resolves.
const PAGE_EXTENSIONS: &[&str] = &["vue", "tsx", "jsx", "svelte", "ts", "js"];

fn pages_dir(root: &Path) -> Option<PathBuf> {
    [
        "resources/js/Pages",
        "resources/js/pages",
        "resources/ts/Pages",
        "resources/js/Pages",
    ]
    .iter()
    .map(|d| root.join(d))
    .find(|d| d.is_dir())
}

/// Laravel Mix sources from `webpack.mix.js`: `(output file, source)`.
fn mix_sources(root: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(root.join("webpack.mix.js")) else {
        return Vec::new();
    };
    mix_sources_text(&text)
}
fn mix_sources_text(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for call in [
        ".js(",
        ".ts(",
        ".sass(",
        ".scss(",
        ".less(",
        ".postCss(",
        ".css(",
        ".vue(",
        ".react(",
    ] {
        for (at, _) in text.match_indices(call) {
            let args = &text[at + call.len()..];
            let args = &args[..args.find(')').unwrap_or(args.len())];
            let strings: Vec<String> = args
                .split(',')
                .map(str::trim)
                .map(|argument| {
                    let quote = argument.chars().next()?;
                    (matches!(quote, '\'' | '"' | '`')
                        && argument.len() >= 2
                        && argument.ends_with(quote)
                        && !argument.contains("${"))
                    .then(|| argument[1..argument.len() - 1].to_owned())
                })
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default()
                .into_iter()
                .filter(|a| !a.is_empty())
                .collect();
            let [source, output, ..] = strings.as_slice() else {
                continue;
            };
            let base = Path::new(source)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ext = match call {
                ".sass(" | ".scss(" | ".less(" | ".postCss(" | ".css(" => "css",
                _ => "js",
            };
            let output = output
                .trim_start_matches("public/")
                .trim_start_matches("public");
            let file = if output.ends_with(&format!(".{ext}")) {
                output.trim_start_matches('/').to_string()
            } else {
                format!("{}/{base}.{ext}", output.trim_matches('/'))
            };
            out.push((file.trim_start_matches('/').to_string(), source.clone()));
        }
    }
    out
}

/// The files an asset reference resolves to (sources first).
pub fn resolve(root: &Path, asset: &AssetRef) -> Vec<PathBuf> {
    let name = asset.name.trim_start_matches('/');
    let mut out = Vec::new();
    match asset.kind {
        AssetKind::Vite => out.push(root.join(name)),
        AssetKind::Mix => {
            for (file, source) in mix_sources(root) {
                if file == name {
                    out.push(root.join(source));
                }
            }
            out.push(root.join("public").join(name));
        }
        AssetKind::Public => out.push(root.join("public").join(name)),
        AssetKind::InertiaPage => {
            if let Some(dir) = pages_dir(root) {
                for ext in PAGE_EXTENSIONS {
                    out.push(dir.join(format!("{name}.{ext}")));
                }
            }
        }
    }
    out.retain(|p| p.is_file());
    out
}

/// An `@/…` module specifier in a static, dynamic, or re-export import.
/// Other strings (including template markup and comments) are not paths.
pub fn js_import_alias_at(text: &str, offset: usize) -> Option<&str> {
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
    let specifier = &text[quote + 1..close];
    if !specifier.starts_with("@/")
        || specifier[2..].is_empty()
        || specifier[2..]
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || specifier.contains(['\\', '?', '#'])
    {
        return None;
    }
    let prefix = text[line_start..quote].rsplit([';', '>']).next()?.trim();
    let from = (prefix.starts_with("import ") || prefix.starts_with("export "))
        && prefix.ends_with(" from");
    let dynamic = ["import(", "import (", "require(", "require ("]
        .iter()
        .any(|form| prefix.ends_with(form));
    (from || prefix == "import" || dynamic).then_some(specifier)
}

fn alias_path(root: &Path, value: &str) -> Option<PathBuf> {
    let relative = value.trim_start_matches("./").trim_start_matches('/');
    if relative.is_empty()
        || relative
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || value.contains(['\\', '?', '#'])
    {
        return None;
    }
    Some(root.join(relative))
}

/// A project-declared `@/*` path wins over Vite/Mix convention. Conflicting
/// declarations and unsupported dynamic aliases are not guessed at.
fn js_alias_root(root: &Path) -> Option<PathBuf> {
    let mut declared = Vec::new();
    let mut conventional = false;
    for file in ["jsconfig.json", "tsconfig.json"] {
        let path = root.join(file);
        if !path.is_file() {
            continue;
        }
        if !path
            .metadata()
            .is_ok_and(|metadata| metadata.len() <= 1 << 20)
        {
            return None;
        }
        let text = std::fs::read_to_string(path).ok()?;
        let config: serde_json::Value = serde_json::from_str(&text).ok()?;
        let Some(paths) = config.pointer("/compilerOptions/paths/@~1*") else {
            continue;
        };
        let values = paths.as_array()?;
        let [value] = values.as_slice() else {
            return None;
        };
        let target = value.as_str()?.strip_suffix("/*")?;
        let base = config
            .pointer("/compilerOptions/baseUrl")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(".");
        let base = if matches!(base, "." | "./") {
            root.to_path_buf()
        } else {
            alias_path(root, base)?
        };
        declared.push(alias_path(&base, target)?);
    }
    for file in [
        "vite.config.js",
        "vite.config.ts",
        "vite.config.mjs",
        "webpack.mix.js",
    ] {
        let path = root.join(file);
        if !path.is_file() || !path.metadata().is_ok_and(|m| m.len() <= 1 << 20) {
            continue;
        }
        let text = std::fs::read_to_string(path).ok()?;
        conventional |= text.contains("resources/js");
        for marker in ["'@'", "\"@\""] {
            let Some(at) = text.find(marker) else {
                continue;
            };
            let after = text[at + marker.len()..].trim_start();
            let Some(after) = after.strip_prefix(':') else {
                continue;
            };
            let after = after.trim_start();
            let quote = after.chars().next()?;
            if !matches!(quote, '\'' | '"') {
                return None;
            }
            let end = after[1..].find(quote)?;
            let value = &after[1..1 + end];
            // Vite's leading `/` denotes a project-relative alias, not a
            // filesystem root. `alias_path` rejects traversal and URL paths.
            declared.push(alias_path(root, value)?);
        }
    }
    if declared.is_empty() && conventional {
        declared.push(root.join("resources/js"));
    }
    declared.sort();
    declared.dedup();
    let [directory] = declared.as_slice() else {
        return None;
    };
    directory.is_dir().then(|| directory.clone())
}

/// Resolve a JS/TS/Vue `@/` import to exactly one source file inside the
/// project. No file or conflicting extension/configuration means no navigation.
pub fn js_alias_target(root: &Path, path: &Path, text: &str, offset: usize) -> Option<PathBuf> {
    let ext = path.extension()?.to_str()?;
    if !matches!(
        ext,
        "js" | "mjs" | "cjs" | "ts" | "jsx" | "tsx" | "vue" | "svelte"
    ) {
        return None;
    }
    let canonical_root = root.canonicalize().ok()?;
    // Editors can navigate imports from a new, unsaved source file. Resolve
    // its parent when the file itself is not yet present, while still checking
    // that the real path (including any symlinks) stays inside the project.
    let importer = match path.canonicalize() {
        Ok(importer) => importer,
        Err(_) => path.parent()?.canonicalize().ok()?.join(path.file_name()?),
    };
    if !importer.starts_with(&canonical_root) {
        return None;
    }
    let specifier = js_import_alias_at(text, offset)?.strip_prefix("@/")?;
    let alias = js_alias_root(root)?;
    let base = alias.join(specifier);
    let mut candidates = Vec::new();
    if base.extension().is_some() {
        candidates.push(base);
    } else {
        for ext in [
            "js", "mjs", "cjs", "ts", "jsx", "tsx", "vue", "svelte", "json",
        ] {
            candidates.push(base.with_extension(ext));
            candidates.push(base.join(format!("index.{ext}")));
        }
    }
    let mut found = candidates
        .into_iter()
        .filter_map(|candidate| candidate.canonicalize().ok())
        .filter(|candidate| candidate.is_file() && candidate.starts_with(&canonical_root));
    let one = found.next()?;
    found.all(|candidate| candidate == one).then_some(one)
}

fn walk(dir: &Path, base: &Path, exts: &[&str], out: &mut Vec<String>) {
    fn visit(
        dir: &Path,
        base: &Path,
        exts: &[&str],
        out: &mut Vec<String>,
        budget: &mut usize,
        depth: usize,
    ) {
        if depth > 32 || *budget == 0 || out.len() >= 5000 {
            return;
        }
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if *budget == 0 || out.len() >= 5000 {
                return;
            }
            *budget -= 1;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                if !name.starts_with('.') && name != "node_modules" && name != "vendor" {
                    visit(&path, base, exts, out, budget, depth + 1);
                }
            } else if exts.is_empty()
                || path
                    .extension()
                    .is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
            {
                if let Ok(rel) = path.strip_prefix(base) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    visit(dir, base, exts, out, &mut 20_000, 0);
}

/// Completion candidates for an asset kind.
pub fn candidates(root: &Path, kind: AssetKind) -> Vec<String> {
    let mut out = Vec::new();
    match kind {
        AssetKind::Vite => walk(
            &root.join("resources"),
            root,
            &[
                "js", "ts", "jsx", "tsx", "vue", "svelte", "css", "scss", "sass", "less", "png",
                "jpg", "jpeg", "svg", "gif", "webp", "woff", "woff2",
            ],
            &mut out,
        ),
        AssetKind::Mix => {
            if let Ok(text) = std::fs::read_to_string(root.join("public/mix-manifest.json")) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    out.extend(
                        json.as_object()
                            .into_iter()
                            .flat_map(|o| o.keys())
                            .map(|k| k.trim_start_matches('/').to_string()),
                    );
                }
            }
            out.extend(mix_sources(root).into_iter().map(|(file, _)| file));
        }
        AssetKind::Public => {
            let public = root.join("public");
            walk(&public, &public, &[], &mut out);
            out.retain(|f| !f.ends_with(".php") && !f.starts_with(".ht") && f != "robots.txt");
        }
        AssetKind::InertiaPage => {
            if let Some(dir) = pages_dir(root) {
                let mut files = Vec::new();
                walk(&dir, &dir, PAGE_EXTENSIONS, &mut files);
                out.extend(files.into_iter().map(|f| match f.rsplit_once('.') {
                    Some((stem, _)) => stem.to_string(),
                    None => f,
                }));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Alpine.js directives and shorthands (`x-on:` / `@`, `x-bind:` / `:`).
pub const ALPINE_DIRECTIVES: &[(&str, &str)] = &[
    ("x-data", "declares a component scope"),
    ("x-init", "runs when the component initializes"),
    ("x-show", "toggles visibility"),
    ("x-bind:", "binds an attribute (shorthand :)"),
    ("x-on:", "listens to an event (shorthand @)"),
    ("x-on:click", "click listener"),
    (
        "x-on:submit.prevent",
        "submit listener without the default action",
    ),
    ("x-text", "sets the text content"),
    ("x-html", "sets the inner HTML"),
    ("x-model", "two-way binds an input"),
    ("x-modelable", "exposes a property for x-model"),
    ("x-for", "repeats a <template>"),
    ("x-transition", "transitions on show/hide"),
    ("x-effect", "re-runs when its dependencies change"),
    ("x-ignore", "skips Alpine in the subtree"),
    ("x-ref", "names an element for $refs"),
    ("x-cloak", "hidden until Alpine initializes"),
    ("x-teleport", "moves a <template> elsewhere"),
    ("x-if", "conditionally renders a <template>"),
    ("x-id", "scopes $id() values"),
    ("@click", "click listener"),
    ("@click.outside", "click outside listener"),
    ("@keydown.enter", "Enter key listener"),
    ("@submit.prevent", "submit listener"),
    (":class", "binds classes"),
    (":style", "binds styles"),
    (":disabled", "binds disabled"),
];

/// An attribute name being typed in a tag at `offset`: the typed range,
/// when it looks like an Alpine attribute (`x-…`, `@…`, `:…`).
pub fn alpine_attribute_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let before = &text[..offset];
    let tag_open = before.rfind('<')?;
    if before[tag_open..].contains('>') {
        return None;
    }
    // Ignore both quote styles inside attribute values, including JavaScript
    // quotes nested within the other delimiter.
    let mut quote = None;
    for ch in before[tag_open..].chars() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(delimiter), current) if delimiter == current => quote = None,
            _ => {}
        }
    }
    if quote.is_some() {
        return None;
    }
    let start = before
        .rfind(|c: char| c.is_whitespace())
        .map_or(0, |i| i + 1)
        .max(tag_open + 1);
    let typed = &before[start..];
    (start > tag_open + 1
        && (typed.starts_with('x') || typed.starts_with('@') || typed.starts_with(':')))
    .then_some(start..offset)
}

/// Whether the project uses Tailwind CSS (a config file, or the package).
pub fn uses_tailwind(root: &Path) -> bool {
    ["js", "cjs", "mjs", "ts"]
        .iter()
        .any(|e| root.join(format!("tailwind.config.{e}")).is_file())
        || std::fs::read_to_string(root.join("package.json"))
            .is_ok_and(|t| t.contains("\"tailwindcss\"") || t.contains("\"@tailwindcss/"))
}

/// The class name being typed at `offset` inside `class="…"` (or
/// `:class`/`className`): its range (after any variant prefix like `md:hover:`).
pub fn class_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[line_start..offset];
    let attr = before
        .rfind("class=\"")
        .or_else(|| before.rfind("class='"))?;
    let value_start = attr + "class=\"".len();
    if before[value_start..].contains(['"', '\'']) {
        return None;
    }
    let word = before[value_start..]
        .rfind(|c: char| c.is_whitespace())
        .map_or(value_start, |i| value_start + i + 1);
    let variant = before[word..].rfind(':').map_or(word, |i| word + i + 1);
    Some(line_start + variant..offset)
}

const COLORS: &[&str] = &[
    "slate", "gray", "zinc", "neutral", "stone", "red", "orange", "amber", "yellow", "lime",
    "green", "emerald", "teal", "cyan", "sky", "blue", "indigo", "violet", "purple", "fuchsia",
    "pink", "rose",
];
const SHADES: &[&str] = &[
    "50", "100", "200", "300", "400", "500", "600", "700", "800", "900", "950",
];
const COLOR_UTILITIES: &[&str] = &[
    "text",
    "bg",
    "border",
    "ring",
    "outline",
    "decoration",
    "divide",
    "from",
    "via",
    "to",
    "fill",
    "stroke",
    "placeholder",
    "accent",
    "caret",
    "shadow",
];
const SPACING: &[&str] = &[
    "0", "px", "0.5", "1", "1.5", "2", "2.5", "3", "3.5", "4", "5", "6", "7", "8", "9", "10", "11",
    "12", "14", "16", "20", "24", "28", "32", "36", "40", "44", "48", "52", "56", "60", "64", "72",
    "80", "96",
];
const SPACING_UTILITIES: &[&str] = &[
    "p",
    "px",
    "py",
    "pt",
    "pr",
    "pb",
    "pl",
    "ps",
    "pe",
    "m",
    "mx",
    "my",
    "mt",
    "mr",
    "mb",
    "ml",
    "ms",
    "me",
    "gap",
    "gap-x",
    "gap-y",
    "space-x",
    "space-y",
    "w",
    "h",
    "min-w",
    "min-h",
    "max-h",
    "size",
    "inset",
    "top",
    "right",
    "bottom",
    "left",
    "translate-x",
    "translate-y",
];
const STATIC: &[&str] = &[
    "block",
    "inline-block",
    "inline",
    "flex",
    "inline-flex",
    "grid",
    "inline-grid",
    "hidden",
    "contents",
    "table",
    "flow-root",
    "static",
    "fixed",
    "absolute",
    "relative",
    "sticky",
    "flex-row",
    "flex-col",
    "flex-wrap",
    "flex-nowrap",
    "flex-1",
    "flex-auto",
    "flex-none",
    "grow",
    "shrink",
    "items-start",
    "items-center",
    "items-end",
    "items-baseline",
    "items-stretch",
    "justify-start",
    "justify-center",
    "justify-end",
    "justify-between",
    "justify-around",
    "justify-evenly",
    "content-center",
    "self-center",
    "grid-cols-1",
    "grid-cols-2",
    "grid-cols-3",
    "grid-cols-4",
    "grid-cols-6",
    "grid-cols-12",
    "col-span-2",
    "col-span-full",
    "w-full",
    "w-screen",
    "w-auto",
    "h-full",
    "h-screen",
    "min-h-screen",
    "max-w-sm",
    "max-w-md",
    "max-w-lg",
    "max-w-xl",
    "max-w-2xl",
    "max-w-4xl",
    "max-w-7xl",
    "max-w-full",
    "mx-auto",
    "text-xs",
    "text-sm",
    "text-base",
    "text-lg",
    "text-xl",
    "text-2xl",
    "text-3xl",
    "text-4xl",
    "text-5xl",
    "text-left",
    "text-center",
    "text-right",
    "font-thin",
    "font-light",
    "font-normal",
    "font-medium",
    "font-semibold",
    "font-bold",
    "font-extrabold",
    "font-sans",
    "font-serif",
    "font-mono",
    "italic",
    "underline",
    "line-through",
    "no-underline",
    "uppercase",
    "lowercase",
    "capitalize",
    "truncate",
    "leading-none",
    "leading-tight",
    "leading-normal",
    "leading-relaxed",
    "tracking-tight",
    "tracking-wide",
    "whitespace-nowrap",
    "break-words",
    "rounded",
    "rounded-none",
    "rounded-sm",
    "rounded-md",
    "rounded-lg",
    "rounded-xl",
    "rounded-2xl",
    "rounded-full",
    "border",
    "border-0",
    "border-2",
    "border-4",
    "border-t",
    "border-b",
    "border-l",
    "border-r",
    "shadow",
    "shadow-sm",
    "shadow-md",
    "shadow-lg",
    "shadow-xl",
    "shadow-none",
    "opacity-0",
    "opacity-50",
    "opacity-75",
    "opacity-100",
    "overflow-hidden",
    "overflow-auto",
    "overflow-x-auto",
    "overflow-y-auto",
    "z-0",
    "z-10",
    "z-20",
    "z-50",
    "cursor-pointer",
    "cursor-not-allowed",
    "select-none",
    "pointer-events-none",
    "transition",
    "transition-all",
    "transition-colors",
    "duration-150",
    "duration-300",
    "ease-in-out",
    "transform",
    "scale-95",
    "scale-100",
    "rotate-45",
    "sr-only",
    "not-sr-only",
    "container",
    "prose",
    "antialiased",
    "bg-white",
    "bg-black",
    "bg-transparent",
    "text-white",
    "text-black",
    "bg-gradient-to-r",
    "bg-gradient-to-b",
    "object-cover",
    "object-contain",
    "aspect-square",
    "aspect-video",
    "list-disc",
    "list-none",
    "outline-none",
    "ring",
    "ring-2",
    "ring-offset-2",
    "divide-y",
    "divide-x",
    "animate-spin",
    "animate-pulse",
    "animate-bounce",
];

/// Variant prefixes offered after `md:`-style typing.
pub const TAILWIND_VARIANTS: &[&str] = &[
    "sm:",
    "md:",
    "lg:",
    "xl:",
    "2xl:",
    "hover:",
    "focus:",
    "active:",
    "disabled:",
    "dark:",
    "group-hover:",
    "focus-visible:",
    "first:",
    "last:",
    "odd:",
    "even:",
    "placeholder:",
];

/// Custom color names of a `tailwind.config.*` (`colors: { brand: … }`).
fn config_colors(root: &Path) -> Vec<String> {
    let text = ["js", "cjs", "mjs", "ts"]
        .iter()
        .find_map(|e| std::fs::read_to_string(root.join(format!("tailwind.config.{e}"))).ok())
        .unwrap_or_default();
    let mut out = Vec::new();
    for (at, _) in text.match_indices("colors") {
        let rest = &text[at..];
        let Some(open) = rest.find('{') else { continue };
        let mut depth = 0;
        let mut body_end = rest.len();
        for (i, c) in rest[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        body_end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &rest[open + 1..body_end];
        // Top-level keys only.
        let mut depth = 0;
        let mut key = String::new();
        for c in body.chars() {
            match c {
                '{' | '[' | '(' => depth += 1,
                '}' | ']' | ')' => depth -= 1,
                ':' if depth == 0 => {
                    let k = key.trim().trim_matches(['\'', '"']).to_string();
                    if !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || c == '-') {
                        out.push(k);
                    }
                    key.clear();
                    continue;
                }
                ',' if depth == 0 => key.clear(),
                _ => {}
            }
            if depth == 0 && c != ',' {
                key.push(c);
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Tailwind class names for completion (core utilities and the project's colors).
pub fn tailwind_classes(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = STATIC.iter().map(|s| s.to_string()).collect();
    for u in SPACING_UTILITIES {
        for s in SPACING {
            out.push(format!("{u}-{s}"));
        }
    }
    let custom = config_colors(root);
    for u in COLOR_UTILITIES {
        for c in COLORS {
            for s in SHADES {
                out.push(format!("{u}-{c}-{s}"));
            }
        }
        for c in &custom {
            out.push(format!("{u}-{c}"));
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_references() {
        let blade = "@vite(['resources/css/app.css', 'resources/js/app.js'])\n<img src=\"{{ Vite::asset('resources/images/logo.png') }}\">\n<script src=\"{{ mix('js/app.js') }}\"></script>\n<link href=\"{{ asset('css/site.css') }}\">\n";
        let at = |s: &str| blade.find(s).unwrap() + 2;
        let r = asset_at(blade, at("resources/js")).unwrap();
        assert_eq!(
            (r.kind, r.name.as_str()),
            (AssetKind::Vite, "resources/js/app.js")
        );
        assert_eq!(
            asset_at(blade, at("resources/css")).unwrap().name,
            "resources/css/app.css"
        );
        assert_eq!(
            asset_at(blade, at("resources/images")).unwrap().kind,
            AssetKind::Vite
        );
        assert_eq!(
            asset_at(blade, at("js/app.js')")).unwrap().kind,
            AssetKind::Mix
        );
        let public = asset_at(blade, at("css/site")).unwrap();
        assert_eq!(
            (public.kind, &blade[public.range.clone()]),
            (AssetKind::Public, "css/site.css")
        );
        let php = "<?php\nreturn Inertia::render('Users/Index', ['users' => $u]);\nRoute::inertia('/about', 'About');\nreturn inertia('Dashboard');\n";
        let at = |s: &str| php.find(s).unwrap() + 2;
        assert_eq!(
            asset_at(php, at("Users/Index")).unwrap().kind,
            AssetKind::InertiaPage
        );
        assert_eq!(asset_at(php, at("About'")).unwrap().name, "About");
        assert!(asset_at(php, at("/about")).is_none());
        assert_eq!(asset_at(php, at("Dashboard")).unwrap().name, "Dashboard");
    }

    #[test]
    fn resolution_and_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("resources/js/app.js", "");
        write("resources/js/Pages/Users/Index.vue", "");
        write("resources/sass/app.scss", "");
        write("public/js/app.js", "");
        write("public/index.php", "");
        write(
            "public/mix-manifest.json",
            "{\"/js/app.js\": \"/js/app.js?id=1\", \"/css/app.css\": \"/css/app.css?id=2\"}",
        );
        write("webpack.mix.js", "mix.js('resources/js/app.js', 'public/js')\n   .sass('resources/sass/app.scss', 'public/css');\n");
        let mix = AssetRef {
            kind: AssetKind::Mix,
            name: "js/app.js".into(),
            range: 0..0,
        };
        assert_eq!(
            resolve(root, &mix),
            [
                root.join("resources/js/app.js"),
                root.join("public/js/app.js")
            ]
        );
        let css = AssetRef {
            kind: AssetKind::Mix,
            name: "css/app.css".into(),
            range: 0..0,
        };
        assert_eq!(resolve(root, &css), [root.join("resources/sass/app.scss")]);
        let page = AssetRef {
            kind: AssetKind::InertiaPage,
            name: "Users/Index".into(),
            range: 0..0,
        };
        assert_eq!(
            resolve(root, &page),
            [root.join("resources/js/Pages/Users/Index.vue")]
        );
        assert_eq!(candidates(root, AssetKind::InertiaPage), ["Users/Index"]);
        assert!(candidates(root, AssetKind::Vite).contains(&"resources/js/app.js".to_string()));
        assert_eq!(
            candidates(root, AssetKind::Mix),
            ["css/app.css", "js/app.js"]
        );
        assert_eq!(
            candidates(root, AssetKind::Public),
            ["js/app.js", "mix-manifest.json"]
        );
        write("tailwind.config.js", "export default {\n  theme: { extend: { colors: { brand: { 500: '#f00' }, 'accent-x': '#0f0' } } },\n};\n");
        assert!(uses_tailwind(root));
        let classes = tailwind_classes(root);
        assert!(classes.contains(&"bg-brand".to_string()));
        assert!(classes.contains(&"text-accent-x".to_string()));
        assert!(classes.contains(&"px-4".to_string()));
        assert!(classes.contains(&"bg-sky-500".to_string()));
    }

    #[test]
    fn vite_and_mix_import_aliases_navigate_only_unique_project_sources() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("resources/js/app.ts", "");
        write("resources/js/Pages/Home.vue", "<template/>");
        let importer = root.join("resources/js/app.ts");
        let source = "import Page from '@/Pages/Home.vue';\nconst s = '@/Pages/Home.vue';\n";
        let at = source.find("Home.vue").unwrap() + 2;
        assert_eq!(js_import_alias_at(source, at), Some("@/Pages/Home.vue"));
        assert!(js_import_alias_at(source, source.rfind("Home.vue").unwrap() + 2).is_none());
        assert!(js_alias_target(root, &importer, source, at).is_none());

        write(
            "vite.config.js",
            "export default { resolve: { alias: { '@': '/resources/js' } } };\n",
        );
        assert_eq!(
            js_alias_target(root, &importer, source, at),
            Some(
                root.join("resources/js/Pages/Home.vue")
                    .canonicalize()
                    .unwrap()
            )
        );
        let vue = "<script setup lang='ts'>import Page from '@/Pages/Home.vue';</script>";
        assert_eq!(
            js_alias_target(
                root,
                &root.join("resources/js/App.vue"),
                vue,
                vue.find("Home.vue").unwrap() + 2
            ),
            Some(
                root.join("resources/js/Pages/Home.vue")
                    .canonicalize()
                    .unwrap()
            )
        );
        let dynamic = "const Page = import('@/Pages/Home.vue');";
        assert!(
            js_alias_target(root, &importer, dynamic, dynamic.find("Home.vue").unwrap()).is_some()
        );
        assert!(js_alias_target(root, &importer, "import P from '@/../secret';", 19).is_none());
        assert!(js_alias_target(root, &importer, "const x = '@/Pages/Home.vue';", 24).is_none());

        write("resources/js/Pages/Home.tsx", "export default 1;");
        let extensionless = "import Page from '@/Pages/Home';";
        assert!(js_alias_target(
            root,
            &importer,
            extensionless,
            extensionless.find("Home").unwrap()
        )
        .is_none());
        assert!(js_alias_target(root, &importer, "import X from '@/unknown';", 18).is_none());

        let mix = tempfile::tempdir().unwrap();
        let mix_root = mix.path();
        std::fs::create_dir_all(mix_root.join("resources/js/lib")).unwrap();
        std::fs::write(mix_root.join("resources/js/app.js"), "").unwrap();
        std::fs::write(
            mix_root.join("webpack.mix.js"),
            "mix.js('resources/js/app.js', 'public/js');",
        )
        .unwrap();
        std::fs::write(
            mix_root.join("resources/js/lib/helper.js"),
            "export default 1",
        )
        .unwrap();
        let imported = "export { default } from '@/lib/helper';";
        assert_eq!(
            js_alias_target(
                mix_root,
                &mix_root.join("resources/js/app.js"),
                imported,
                imported.find("helper").unwrap()
            ),
            Some(
                mix_root
                    .join("resources/js/lib/helper.js")
                    .canonicalize()
                    .unwrap()
            )
        );
    }

    #[test]
    fn explicit_jsconfig_paths_override_convention_and_reject_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for rel in ["resources/js/lib/item.ts", "assets/js/lib/item.ts"] {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "export default 1;").unwrap();
        }
        std::fs::write(
            root.join("webpack.mix.js"),
            "mix.js('resources/js/app.js', 'public/js');",
        )
        .unwrap();
        std::fs::write(
            root.join("jsconfig.json"),
            r#"{"compilerOptions":{"baseUrl":"./","paths":{"@/*":["assets/js/*"]}}}"#,
        )
        .unwrap();
        let source = "import item from '@/lib/item';";
        let path = root.join("resources/js/app.js");
        std::fs::write(&path, "").unwrap();
        let at = source.find("item';").unwrap() + 2;
        assert_eq!(
            js_alias_target(root, &path, source, at),
            Some(root.join("assets/js/lib/item.ts").canonicalize().unwrap())
        );
        std::fs::write(
            root.join("vite.config.js"),
            "resolve: { alias: { '@': '/resources/js' } }",
        )
        .unwrap();
        assert!(js_alias_target(root, &path, source, at).is_none());
        std::fs::write(
            root.join("vite.config.js"),
            "resolve: { alias: { '@': '/assets/js' } }",
        )
        .unwrap();
        assert_eq!(
            js_alias_target(root, &path, source, at),
            Some(root.join("assets/js/lib/item.ts").canonicalize().unwrap())
        );
        std::fs::write(
            root.join("vite.config.js"),
            "resolve: { alias: { '@': path.resolve(__dirname, 'assets/js') } }",
        )
        .unwrap();
        assert!(js_alias_target(root, &path, source, at).is_none());
        std::fs::write(
            root.join("vite.config.js"),
            "resolve: { alias: { '@': '/assets/js' } }",
        )
        .unwrap();
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("secrets.ts"), "export default 1;").unwrap();
            std::os::unix::fs::symlink(outside.path(), root.join("assets/js/outside")).unwrap();
            let escaped = "import data from '@/outside/secrets.ts';";
            assert!(
                js_alias_target(root, &path, escaped, escaped.find("secrets").unwrap()).is_none()
            );
        }
    }

    #[test]
    fn markup_contexts() {
        let html = "<div x-data=\"{ open: false }\" x-sh";
        let r = alpine_attribute_at(html, html.len()).unwrap();
        assert_eq!(&html[r], "x-sh");
        let inside = "<div x-data=\"{ x";
        assert!(alpine_attribute_at(inside, inside.len()).is_none());
        let single_quoted = "<div x-data='{ hint: x-sh";
        assert!(alpine_attribute_at(single_quoted, single_quoted.len()).is_none());
        let mixed = "<?php $open = true; ?><div x-data='{ open: true }' x-sh @cli :cla";
        for (prefix, expected) in [("x-sh", "x-sh"), ("@cli", "@cli"), (":cla", ":cla")] {
            let offset = mixed.rfind(prefix).unwrap() + prefix.len();
            let range = alpine_attribute_at(mixed, offset).unwrap();
            assert_eq!(&mixed[range], expected);
        }
        let html = "<p class=\"text-sm md:hover:bg-sk";
        let r = class_at(html, html.len()).unwrap();
        assert_eq!(&html[r], "bg-sk");
        assert!(class_at("<p id=\"x", 7).is_none());
    }
}
