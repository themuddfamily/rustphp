//! Laravel support (roadmap §8.1): project detection and settings, the
//! keys that string arguments of Laravel helpers refer to (routes, config,
//! `.env`, views, translations, container bindings), Artisan's command
//! list and facade → service resolution. Everything works on source text
//! (the PHP lexer) so the IDE can use it without running the application.

pub mod actions;
pub mod arrays;
pub mod artisan;
pub mod context;
pub mod eloquent;
pub mod facades;
pub mod fixes;
pub mod keys;
pub mod livewire;
pub mod meta;
pub mod model_helpers;
pub mod routes;
pub mod settings;
pub mod validation;

use std::path::{Path, PathBuf};

use rustphp_core::TextRange;
use rustphp_syntax::php::{tokenize, PhpToken, PhpTokenKind as T};

pub use context::{key_context, KeyContext, KeyKind};
pub use keys::{LaravelIndex, LaravelKey};
pub use routes::Route;
pub use settings::LaravelSettings;

/// A detected Laravel application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaravelProject {
    pub root: PathBuf,
    /// `laravel/framework` version from `composer.lock` (`v11.4.0` → `11.4.0`).
    pub version: Option<String>,
}

/// Detects a Laravel application: `laravel/framework` required in
/// `composer.json` (or installed), unless Settings › PHP › Frameworks ›
/// Laravel turns the support off (or on for an unusual layout).
pub fn detect(root: &Path) -> Option<LaravelProject> {
    let settings = LaravelSettings::load(root);
    let required = std::fs::read_to_string(root.join("composer.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|json| {
            ["require", "require-dev"].iter().any(|section| {
                json.get(section)
                    .and_then(|s| s.get("laravel/framework"))
                    .is_some()
            })
        });
    let installed = root.join("vendor/laravel/framework").is_dir();
    let detected = required || installed;
    if !settings.enabled.unwrap_or(detected) {
        return None;
    }
    Some(LaravelProject {
        root: root.to_path_buf(),
        version: locked_version(root, "laravel/framework"),
    })
}

/// The locked version of `package` (`composer.lock`).
pub fn locked_version(root: &Path, package: &str) -> Option<String> {
    let text = std::fs::read_to_string(root.join("composer.lock")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    ["packages", "packages-dev"]
        .iter()
        .filter_map(|section| json.get(section)?.as_array())
        .flatten()
        .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(package))
        .and_then(|p| p.get("version")?.as_str())
        .map(|v| v.trim_start_matches('v').to_string())
}

/// An unresolved key or a route call missing parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub range: TextRange,
    pub message: String,
}

/// Inspections of the key strings of a file: unresolved routes, config
/// keys, environment variables, views and translation keys, and route
/// calls missing required URI parameters.
pub fn problems(index: &LaravelIndex, keys: &[KeyContext]) -> Vec<Problem> {
    let has_env = index.keys.iter().any(|k| k.kind == KeyKind::Env);
    let mut out = Vec::new();
    for ctx in keys {
        if ctx.value.is_empty() {
            continue;
        }
        let missing = match ctx.kind {
            KeyKind::Container | KeyKind::InertiaPage => false,
            KeyKind::Env => has_env && !index.has(KeyKind::Env, &ctx.value),
            kind => !index.has(kind, &ctx.value),
        };
        if missing {
            let message = match ctx.kind {
                KeyKind::Route => format!("Route '{}' is not defined", ctx.value),
                KeyKind::Config => format!("Config key '{}' is not defined", ctx.value),
                KeyKind::Env => format!(
                    "Environment variable '{}' is not defined in .env or .env.example",
                    ctx.value
                ),
                KeyKind::View => format!("View '{}' not found", ctx.value),
                KeyKind::Translation => format!("Translation key '{}' not found", ctx.value),
                KeyKind::Livewire => format!("Livewire component '{}' not found", ctx.value),
                KeyKind::Container | KeyKind::InertiaPage => continue,
            };
            out.push(Problem {
                range: ctx.range,
                message,
            });
            continue;
        }
        if ctx.kind == KeyKind::Route {
            out.extend(route_parameter_problem(index, ctx));
        }
    }
    out
}

/// `route('users.show')` without the `{user}` its URI requires.
fn route_parameter_problem(index: &LaravelIndex, ctx: &KeyContext) -> Option<Problem> {
    let route = index
        .routes
        .iter()
        .find(|r| r.name.as_deref() == Some(ctx.value.as_str()))?;
    let required: Vec<String> = route
        .parameters()
        .into_iter()
        .filter(|(_, optional)| !optional)
        .map(|(name, _)| name)
        .collect();
    if required.is_empty() {
        return None;
    }
    let given: Option<(usize, Vec<String>)> = match &ctx.second_arg {
        None => Some((0, Vec::new())),
        Some(arg) => {
            let wrapped = format!("<?php {arg};");
            let t = Toks::new(&wrapped);
            // Only array literals can be checked (a model or variable may
            // carry any parameters).
            arrays::parse_array(&t, 1).map(|(node, _)| {
                let positional = node.entries.iter().filter(|e| e.key.is_none()).count();
                let named = node
                    .entries
                    .iter()
                    .filter_map(|e| e.key.as_ref().map(|(k, _)| k.clone()))
                    .collect();
                (positional, named)
            })
        }
    };
    let (positional, named) = given?;
    let missing: Vec<&String> = required
        .iter()
        .filter(|p| !named.contains(p))
        .skip(positional)
        .collect();
    (!missing.is_empty()).then(|| Problem {
        range: ctx.range,
        message: format!(
            "Missing required parameter{} for route '{}': {}",
            if missing.len() == 1 { "" } else { "s" },
            ctx.value,
            missing
                .iter()
                .map(|m| m.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    })
}

/// The significant tokens (no whitespace or comments) of a PHP source.
pub(crate) struct Toks<'a> {
    pub src: &'a str,
    pub toks: Vec<PhpToken>,
}

impl<'a> Toks<'a> {
    pub fn new(src: &'a str) -> Self {
        let (all, _) = tokenize(src);
        Toks {
            src,
            toks: all
                .into_iter()
                .filter(|t| !t.kind.is_trivia() && !t.kind.is_comment())
                .collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.toks.len()
    }

    pub fn kind(&self, i: usize) -> Option<T> {
        self.toks.get(i).map(|t| t.kind)
    }

    pub fn text(&self, i: usize) -> &'a str {
        self.toks.get(i).map_or("", |t| &self.src[t.range])
    }

    pub fn range(&self, i: usize) -> TextRange {
        self.toks[i].range
    }

    /// Whether token `i` is `kind`.
    pub fn is(&self, i: usize, kind: T) -> bool {
        self.kind(i) == Some(kind)
    }

    /// Whether token `i` is the identifier `name` (case-insensitive).
    pub fn is_name(&self, i: usize, name: &str) -> bool {
        self.kind(i).is_some_and(|k| k.is_name()) && self.text(i).eq_ignore_ascii_case(name)
    }

    /// The index of the bracket closing the one at `open` (`(`, `[`, `{`).
    pub fn close_of(&self, open: usize) -> Option<usize> {
        let mut depth = 0i32;
        for i in open..self.toks.len() {
            match self.toks[i].kind {
                T::LParen
                | T::LBracket
                | T::LBrace
                | T::CurlyOpen
                | T::DollarOpenCurlyBraces
                | T::Attribute => depth += 1,
                T::RParen | T::RBracket | T::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The value of a single-quoted or plain double-quoted string literal
    /// at `i` with the range of its contents.
    pub fn string(&self, i: usize) -> Option<(String, TextRange)> {
        let range = self.range(i);
        let raw = &self.src[range];
        // An unterminated single-quoted string runs to the end of the file:
        // its first line is the string being typed.
        let raw = match self.kind(i) {
            Some(T::ConstantEncapsedString) => raw,
            Some(T::EncapsedAndWhitespace) if raw.starts_with('\'') => {
                raw.split('\n').next().unwrap_or(raw).trim_end_matches('\r')
            }
            _ => return None,
        };
        let quote = raw.chars().next()?;
        if !matches!(quote, '\'' | '"') {
            return None;
        }
        // An unterminated string (being typed) runs to its token's end.
        let closed = is_closed_string(raw);
        let body_end = if closed { raw.len() - 1 } else { raw.len() };
        let one = rustphp_core::TextSize::new(1);
        let inner = TextRange::new(
            range.start() + one,
            range.start() + rustphp_core::TextSize::new(body_end as u32),
        );
        Some((unquote(&raw[1..body_end], quote), inner))
    }

    /// Top-level argument token ranges `[start, end)` of the call whose `(`
    /// is at `open`.
    pub fn args(&self, open: usize) -> Vec<(usize, usize)> {
        let Some(close) = self.close_of(open) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut start = open + 1;
        let mut depth = 0i32;
        for i in open + 1..close {
            match self.toks[i].kind {
                T::LParen
                | T::LBracket
                | T::LBrace
                | T::CurlyOpen
                | T::DollarOpenCurlyBraces
                | T::Attribute => depth += 1,
                T::RParen | T::RBracket | T::RBrace => depth -= 1,
                T::Comma if depth == 0 => {
                    out.push((start, i));
                    start = i + 1;
                }
                _ => {}
            }
        }
        if start < close {
            out.push((start, close));
        }
        out
    }

    /// `Name::class` at `i..end` → the written name.
    pub fn class_constant(&self, i: usize, end: usize) -> Option<&'a str> {
        (end == i + 3
            && self.kind(i).is_some_and(|k| k.is_name())
            && self.is(i + 1, T::DoubleColon)
            && self.is(i + 2, T::Class))
        .then(|| self.text(i))
    }
}

/// Whether a string literal token has its closing quote (an even number of
/// backslashes before the final quote).
pub(crate) fn is_closed_string(raw: &str) -> bool {
    let Some(quote) = raw.chars().next() else {
        return false;
    };
    if raw.len() < 2 || !raw.ends_with(quote) {
        return false;
    }
    let body = &raw[1..raw.len() - 1];
    body.chars().rev().take_while(|c| *c == '\\').count() % 2 == 0
}

/// The value of a PHP string literal body (only `\\` and the quote are
/// escapes in single quotes; common escapes in double quotes).
pub(crate) fn unquote(body: &str, quote: char) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(n) if n == quote || n == '\\' => out.push(n),
            Some('n') if quote == '"' => out.push('\n'),
            Some('t') if quote == '"' => out.push('\t'),
            Some('$') if quote == '"' => out.push('$'),
            Some(n) => {
                out.push('\\');
                out.push(n);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The `use` imports and namespace of a file: resolves class names written
/// in it to fully qualified names.
#[derive(Clone, Debug, Default)]
pub struct Imports {
    pub namespace: String,
    /// Lower-case alias → FQN.
    pub uses: Vec<(String, String)>,
}

impl Imports {
    pub(crate) fn of(t: &Toks) -> Imports {
        let mut out = Imports::default();
        let mut depth = 0;
        let mut i = 0;
        while i < t.len() {
            match t.kind(i) {
                Some(T::LBrace | T::CurlyOpen) => depth += 1,
                Some(T::RBrace) => depth -= 1,
                Some(T::Namespace) if depth == 0 && t.kind(i + 1).is_some_and(|k| k.is_name()) => {
                    out.namespace = t.text(i + 1).trim_start_matches('\\').to_string();
                }
                Some(T::Use) if depth == 0 => {
                    let mut j = i + 1;
                    if t.is_name(j, "function") || t.is(j, T::Function) || t.is(j, T::Const) {
                        i = j;
                        continue;
                    }
                    while j < t.len() && !t.is(j, T::Semicolon) {
                        if t.kind(j).is_some_and(|k| k.is_name()) {
                            let fqn = t.text(j).trim_start_matches('\\').to_string();
                            let alias = if t.is(j + 1, T::As) {
                                j += 2;
                                t.text(j).to_string()
                            } else {
                                fqn.rsplit('\\').next().unwrap_or(&fqn).to_string()
                            };
                            out.uses.push((alias.to_ascii_lowercase(), fqn));
                        }
                        j += 1;
                    }
                    i = j;
                }
                _ => {}
            }
            i += 1;
        }
        out
    }

    /// Imports of a PHP source text.
    pub fn parse(src: &str) -> Imports {
        Imports::of(&Toks::new(src))
    }

    /// The FQN a class name written in the file refers to.
    pub fn resolve(&self, name: &str) -> String {
        if let Some(fqn) = name.strip_prefix('\\') {
            return fqn.to_string();
        }
        let (first, rest) = match name.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (name, None),
        };
        if let Some((_, fqn)) = self
            .uses
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(first))
        {
            return match rest {
                Some(rest) => format!("{fqn}\\{rest}"),
                None => fqn.clone(),
            };
        }
        if self.namespace.is_empty() {
            name.to_string()
        } else {
            format!("{}\\{name}", self.namespace)
        }
    }
}

/// PHP files under `dir` (recursive, sorted), skipping hidden directories.
pub(crate) fn php_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "php") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
#[path = "skeleton_tests.rs"]
mod skeleton_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_laravel_from_composer_json() {
        let dir = tempfile::tempdir().unwrap();
        assert!(detect(dir.path()).is_none());
        std::fs::write(
            dir.path().join("composer.json"),
            r#"{"require": {"php": "^8.2", "laravel/framework": "^11.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("composer.lock"),
            r#"{"packages": [{"name": "laravel/framework", "version": "v11.4.0"}]}"#,
        )
        .unwrap();
        let project = detect(dir.path()).unwrap();
        assert_eq!(project.version.as_deref(), Some("11.4.0"));
        // Settings › PHP › Frameworks › Laravel can turn it off.
        LaravelSettings {
            enabled: Some(false),
            ..Default::default()
        }
        .save(dir.path())
        .unwrap();
        assert!(detect(dir.path()).is_none());
    }

    #[test]
    fn imports_resolve_class_names() {
        let imports = Imports::parse(
            "<?php\nnamespace App\\Http;\nuse App\\Models\\User;\nuse Illuminate\\Support\\Facades\\Route as R;\n",
        );
        assert_eq!(imports.resolve("User"), "App\\Models\\User");
        assert_eq!(imports.resolve("R"), "Illuminate\\Support\\Facades\\Route");
        assert_eq!(
            imports.resolve("Controllers\\Home"),
            "App\\Http\\Controllers\\Home"
        );
        assert_eq!(imports.resolve("\\Foo"), "Foo");
    }

    #[test]
    fn reports_unresolved_keys_and_missing_route_parameters() {
        let dir = keys::tests::app();
        std::fs::write(
            dir.path().join("routes/web.php"),
            "<?php\nRoute::get('/', fn () => 1)->name('home');\nRoute::get('/users/{user}/{tab?}', fn () => 1)->name('users.show');\n",
        )
        .unwrap();
        let index = LaravelIndex::build(dir.path());
        let src = "<?php\nroute('home'); route('nope'); route('users.show'); route('users.show', ['user' => 1]); route('users.show', [1]); route('users.show', $user);\nconfig('app.name'); config('app.nope'); config('sanctum.x');\nenv('APP_KEY'); env('NOPE');\nview('welcome'); view('missing.view'); view('mail::x');\n__('messages.welcome'); __('messages.nope'); __('Hello world');\napp('cache'); app('whatever');\n";
        let problems: Vec<String> = problems(&index, &context::key_strings(src))
            .into_iter()
            .map(|p| format!("{}: {}", &src[p.range], p.message))
            .collect();
        assert_eq!(
            problems,
            [
                "nope: Route 'nope' is not defined",
                "users.show: Missing required parameter for route 'users.show': user",
                "app.nope: Config key 'app.nope' is not defined",
                "NOPE: Environment variable 'NOPE' is not defined in .env or .env.example",
                "missing.view: View 'missing.view' not found",
                "messages.nope: Translation key 'messages.nope' not found",
            ]
        );
    }

    #[test]
    fn unquotes_php_strings() {
        assert_eq!(unquote(r"it\'s \\ \n", '\''), "it's \\ \\n");
        assert_eq!(unquote(r#"a\"b\n"#, '"'), "a\"b\n");
    }
}
