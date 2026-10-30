//! The keys string arguments refer to: `config('app.name')`,
//! `env('APP_KEY')`, `view('users.index')`, `__('messages.welcome')`,
//! `route('home')`, `app('cache')`, collected from the application's
//! files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rustphp_core::{TextRange, TextSize};

use super::arrays::{flatten, returned_array, Value};
use super::context::KeyKind;
use super::facades::Container;
use super::php_files;
use super::routes::{self, Route};

/// A key with where it is declared.
#[derive(Clone, Debug, PartialEq)]
pub struct LaravelKey {
    pub kind: KeyKind,
    pub key: String,
    pub file: PathBuf,
    /// The declaration (the key inside its quotes, the `.env` line's name,
    /// a view file's start).
    pub range: TextRange,
    /// Shown next to the key in completion (a value, a URI, a locale).
    pub detail: String,
}

/// Everything the Laravel key completion, navigation and inspections use.
#[derive(Clone, Debug, Default)]
pub struct LaravelIndex {
    pub root: PathBuf,
    pub keys: Vec<LaravelKey>,
    pub routes: Vec<Route>,
    pub container: Container,
}

impl LaravelIndex {
    /// Reads the application at `root`.
    pub fn build(root: &Path) -> LaravelIndex {
        Self::build_with_route_options(
            root,
            &BTreeMap::new(),
            &routes::AttributeRouteOptions::default(),
        )
    }
    pub fn build_with_route_options(
        root: &Path,
        overlays: &BTreeMap<PathBuf, std::sync::Arc<str>>,
        options: &routes::AttributeRouteOptions,
    ) -> LaravelIndex {
        let mut keys = Vec::new();
        keys.extend(config_keys(root));
        keys.extend(env_keys(root));
        keys.extend(view_keys(root));
        keys.extend(translation_keys(root));
        keys.extend(inertia_keys(root));
        keys.extend(livewire_keys(root));
        let routes = routes::project_routes_with_options(root, overlays, options);
        for route in &routes {
            if let Some(name) = &route.name {
                keys.push(LaravelKey {
                    kind: KeyKind::Route,
                    key: name.clone(),
                    file: route.file.clone(),
                    range: route.range,
                    detail: format!("{} /{}", route.methods.join("|"), route.uri),
                });
            }
        }
        let container = Container::load(root);
        for (name, classes) in &container.aliases {
            keys.push(LaravelKey {
                kind: KeyKind::Container,
                key: name.clone(),
                file: PathBuf::new(),
                range: TextRange::default(),
                detail: classes.first().cloned().unwrap_or_default(),
            });
        }
        for binding in &container.bindings {
            if container.aliases.contains_key(&binding.abstract_) {
                continue;
            }
            keys.push(LaravelKey {
                kind: KeyKind::Container,
                key: binding.abstract_.clone(),
                file: binding.file.clone(),
                range: binding.range,
                detail: binding.concrete.clone().unwrap_or_default(),
            });
        }
        LaravelIndex {
            root: root.to_path_buf(),
            keys,
            routes,
            container,
        }
    }

    pub fn refresh_route_sources(
        &mut self,
        overlays: &BTreeMap<PathBuf, std::sync::Arc<str>>,
        options: &routes::AttributeRouteOptions,
    ) {
        self.routes = routes::project_routes_with_options(&self.root, overlays, options);
        self.keys.retain(|key| key.kind != KeyKind::Route);
        for route in &self.routes {
            if let Some(name) = &route.name {
                self.keys.push(LaravelKey {
                    kind: KeyKind::Route,
                    key: name.clone(),
                    file: route.file.clone(),
                    range: route.range,
                    detail: format!("{} /{}", route.methods.join("|"), route.uri),
                });
            }
        }
    }

    /// Keys of `kind` (translations: one entry per key, the first locale).
    pub fn of_kind(&self, kind: KeyKind) -> impl Iterator<Item = &LaravelKey> {
        let mut seen = std::collections::HashSet::new();
        self.keys
            .iter()
            .filter(move |k| k.kind == kind && seen.insert(k.key.as_str()))
    }

    /// Every declaration of `key` (all locales of a translation).
    pub fn find(&self, kind: KeyKind, key: &str) -> Vec<&LaravelKey> {
        self.keys
            .iter()
            .filter(|k| k.kind == kind && k.key == key)
            .collect()
    }

    /// Whether `key` is declared. Config keys also resolve below a scalar
    /// array (`config('app.providers.0')`), translations below a group
    /// file (`__('validation.custom.x.y')` with nested arrays).
    pub fn has(&self, kind: KeyKind, key: &str) -> bool {
        if !self.find(kind, key).is_empty() {
            return true;
        }
        match kind {
            // Package configuration and vendor views/translations are not
            // indexed: namespaced keys are not reported.
            KeyKind::View | KeyKind::Translation if key.contains("::") => true,
            // JSON translations use the text itself as the key.
            KeyKind::Translation => !key.contains('.') || key.contains(' '),
            KeyKind::Config => {
                let file = key.split('.').next().unwrap_or(key);
                // Only files the application has (packages merge theirs).
                !self
                    .keys
                    .iter()
                    .any(|k| k.kind == KeyKind::Config && k.key == file)
            }
            KeyKind::Env => false,
            // Without Livewire components (not installed) nothing is reported.
            KeyKind::Livewire => !self.keys.iter().any(|k| k.kind == KeyKind::Livewire),
            _ => false,
        }
    }
}

fn key_path(root: &Path, file: &Path, suffix: &str) -> Option<String> {
    let rel = file
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some(rel.strip_suffix(suffix)?.replace('/', "."))
}

/// `config/*.php` (sub-directories become dotted prefixes).
pub fn config_keys(root: &Path) -> Vec<LaravelKey> {
    let dir = root.join("config");
    let mut out = Vec::new();
    for file in php_files(&dir) {
        let Some(prefix) = key_path(&dir, &file, ".php") else {
            continue;
        };
        out.push(LaravelKey {
            kind: KeyKind::Config,
            key: prefix.clone(),
            file: file.clone(),
            range: TextRange::default(),
            detail: "config file".into(),
        });
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Some(node) = returned_array(&text) else {
            continue;
        };
        for key in flatten(&prefix, &node) {
            out.push(LaravelKey {
                kind: KeyKind::Config,
                detail: value_detail(&key.value),
                key: key.key,
                file: file.clone(),
                range: key.range,
            });
        }
    }
    out
}

fn value_detail(value: &Value) -> String {
    match value {
        Value::Array(node) => format!("array ({})", node.entries.len()),
        Value::Scalar(text) => {
            let mut text = text.clone();
            if text.chars().count() > 60 {
                text = text.chars().take(57).collect::<String>() + "…";
            }
            text
        }
    }
}

/// `.env` names (values only from `.env.example`: `.env` holds secrets).
pub fn env_keys(root: &Path) -> Vec<LaravelKey> {
    let mut out: Vec<LaravelKey> = Vec::new();
    for name in [".env", ".env.example"] {
        let file = root.join(name);
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let mut offset = 0usize;
        for line in text.split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                continue;
            }
            let body = trimmed.strip_prefix("export ").unwrap_or(trimmed);
            let Some((key, value)) = body.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty()
                || !key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            {
                continue;
            }
            if out.iter().any(|k| k.key == key) {
                continue;
            }
            let key_start =
                start + (line.len() - line.trim_start().len()) + (trimmed.len() - body.len());
            out.push(LaravelKey {
                kind: KeyKind::Env,
                key: key.to_string(),
                file: file.clone(),
                range: TextRange::new(
                    TextSize::new(key_start as u32),
                    TextSize::new((key_start + key.len()) as u32),
                ),
                detail: if name == ".env" {
                    ".env".into()
                } else {
                    value.trim().to_string()
                },
            });
        }
    }
    out
}

/// `resources/views/**/*.blade.php` and `*.php` as dotted view names;
/// `resources/views/vendor/<pkg>/…` as `pkg::…`.
pub fn view_keys(root: &Path) -> Vec<LaravelKey> {
    let dir = root.join("resources/views");
    let mut out = Vec::new();
    for file in php_files(&dir) {
        let Some(mut name) =
            key_path(&dir, &file, ".blade.php").or_else(|| key_path(&dir, &file, ".php"))
        else {
            continue;
        };
        if let Some(rest) = name.strip_prefix("vendor.") {
            if let Some((package, view)) = rest.split_once('.') {
                name = format!("{package}::{view}");
            }
        }
        out.push(LaravelKey {
            kind: KeyKind::View,
            key: name,
            file: file.clone(),
            range: TextRange::default(),
            detail: file
                .strip_prefix(root)
                .unwrap_or(&file)
                .display()
                .to_string(),
        });
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// Inertia pages: `resources/js/Pages/**/*.{vue,jsx,tsx,svelte,js,ts}` as
/// `Users/Index` (also lower-case `pages`).
pub fn inertia_keys(root: &Path) -> Vec<LaravelKey> {
    let mut out = Vec::new();
    for dir in [
        root.join("resources/js/Pages"),
        root.join("resources/js/pages"),
    ] {
        let mut stack = vec![dir.clone()];
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                if !["vue", "jsx", "tsx", "svelte", "js", "ts"].contains(&ext) {
                    continue;
                }
                let Ok(rel) = path.strip_prefix(&dir) else {
                    continue;
                };
                let name = rel.with_extension("").to_string_lossy().replace('\\', "/");
                if out.iter().any(|k: &LaravelKey| k.key == name) {
                    continue;
                }
                out.push(LaravelKey {
                    kind: KeyKind::InertiaPage,
                    key: name,
                    file: path.clone(),
                    range: TextRange::default(),
                    detail: path
                        .strip_prefix(root)
                        .unwrap_or(&path)
                        .display()
                        .to_string(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// `kebab-case` of a `StudlyCase` name.
fn kebab(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Livewire components: classes under `app/Livewire` (or `app/Http/Livewire`)
/// as `users.show-user`, and Volt components (`resources/views/livewire/*.blade.php`).
pub fn livewire_keys(root: &Path) -> Vec<LaravelKey> {
    let mut out = Vec::new();
    for dir in [root.join("app/Livewire"), root.join("app/Http/Livewire")] {
        for file in php_files(&dir) {
            let Ok(rel) = file.strip_prefix(&dir) else {
                continue;
            };
            let name = rel
                .with_extension("")
                .components()
                .map(|c| kebab(&c.as_os_str().to_string_lossy()))
                .collect::<Vec<_>>()
                .join(".");
            out.push(LaravelKey {
                kind: KeyKind::Livewire,
                key: name,
                file: file.clone(),
                range: TextRange::default(),
                detail: file
                    .strip_prefix(root)
                    .unwrap_or(&file)
                    .display()
                    .to_string(),
            });
        }
    }
    let views = root.join("resources/views/livewire");
    for file in php_files(&views) {
        let Some(name) = key_path(&views, &file, ".blade.php") else {
            continue;
        };
        if out.iter().any(|k| k.key == name) {
            continue;
        }
        out.push(LaravelKey {
            kind: KeyKind::Livewire,
            key: name,
            file: file.clone(),
            range: TextRange::default(),
            detail: file
                .strip_prefix(root)
                .unwrap_or(&file)
                .display()
                .to_string(),
        });
    }
    out
}

/// `lang/<locale>/*.php` (`file.key`), `lang/<locale>.json` (the text) and
/// `lang/vendor/<pkg>/<locale>/*.php` (`pkg::file.key`); also the older
/// `resources/lang`.
pub fn translation_keys(root: &Path) -> Vec<LaravelKey> {
    let mut out = Vec::new();
    for dir in [root.join("lang"), root.join("resources/lang")] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if path.is_dir() && name == "vendor" {
                for package in sorted_dirs(&path) {
                    let pkg = package
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    for locale in sorted_dirs(&package) {
                        out.extend(locale_php_keys(&locale, &format!("{pkg}::")));
                    }
                }
            } else if path.is_dir() {
                out.extend(locale_php_keys(&path, ""));
            } else if let Some(locale) = name.strip_suffix(".json") {
                out.extend(json_keys(&path, locale));
            }
        }
    }
    out
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

fn locale_php_keys(locale_dir: &Path, namespace: &str) -> Vec<LaravelKey> {
    let locale = locale_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut out = Vec::new();
    for file in php_files(locale_dir) {
        let Some(group) = key_path(locale_dir, &file, ".php") else {
            continue;
        };
        let group = group.replace('.', "/");
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Some(node) = returned_array(&text) else {
            continue;
        };
        for key in flatten(&format!("{namespace}{group}"), &node) {
            out.push(LaravelKey {
                kind: KeyKind::Translation,
                detail: format!(
                    "{locale}: {}",
                    key.value
                        .as_str()
                        .unwrap_or_else(|| value_detail(&key.value))
                ),
                key: key.key,
                file: file.clone(),
                range: key.range,
            });
        }
    }
    out
}

fn json_keys(file: &Path, locale: &str) -> Vec<LaravelKey> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let Ok(map) = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&text) else {
        return Vec::new();
    };
    map.into_iter()
        .map(|(key, value)| {
            // The key's position: its first quoted occurrence.
            let quoted = serde_json::to_string(&key).unwrap_or_default();
            let range = text
                .find(&quoted)
                .map(|at| {
                    TextRange::new(
                        TextSize::new(at as u32 + 1),
                        TextSize::new((at + quoted.len() - 1) as u32),
                    )
                })
                .unwrap_or_default();
            LaravelKey {
                kind: KeyKind::Translation,
                detail: format!("{locale}: {}", value.as_str().unwrap_or_default()),
                key,
                file: file.to_path_buf(),
                range,
            }
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn app() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "config/app.php",
            "<?php\nreturn [\n    'name' => env('APP_NAME', 'Laravel'),\n    'locale' => 'en',\n];\n",
        );
        write(
            "config/services/mail.php",
            "<?php\nreturn ['host' => 'smtp'];\n",
        );
        write(".env", "APP_NAME=Secret\n# comment\nAPP_KEY=base64:xyz\n");
        write(".env.example", "APP_NAME=Laravel\nDB_HOST=127.0.0.1\n");
        write("resources/views/welcome.blade.php", "");
        write("resources/views/users/index.blade.php", "");
        write("resources/views/vendor/mail/html/button.blade.php", "");
        write(
            "lang/en/messages.php",
            "<?php\nreturn ['welcome' => 'Welcome!', 'nested' => ['a' => 'A']];\n",
        );
        write(
            "lang/fr/messages.php",
            "<?php\nreturn ['welcome' => 'Bienvenue'];\n",
        );
        write(
            "lang/fr.json",
            "{\"I love programming.\": \"J'adore programmer.\"}",
        );
        write(
            "lang/vendor/courier/en/notes.php",
            "<?php\nreturn ['sent' => 'Sent'];\n",
        );
        write("resources/js/Pages/Users/Index.vue", "<template/>");
        write(
            "app/Livewire/Users/ShowUser.php",
            "<?php\nclass ShowUser {}\n",
        );
        write(
            "routes/web.php",
            "<?php\nuse Illuminate\\Support\\Facades\\Route;\nRoute::get('/', fn () => view('welcome'))->name('home');\n",
        );
        dir
    }

    #[test]
    fn collects_config_env_view_and_translation_keys() {
        let dir = app();
        let index = LaravelIndex::build(dir.path());
        let keys = |kind| -> Vec<String> { index.of_kind(kind).map(|k| k.key.clone()).collect() };
        assert_eq!(
            keys(KeyKind::Config),
            [
                "app",
                "app.name",
                "app.locale",
                "services.mail",
                "services.mail.host"
            ]
        );
        assert_eq!(keys(KeyKind::Env), ["APP_NAME", "APP_KEY", "DB_HOST"]);
        let env = index.find(KeyKind::Env, "APP_NAME");
        // `.env` values are secrets: never shown.
        assert_eq!(env[0].detail, ".env");
        let text = std::fs::read_to_string(dir.path().join(".env")).unwrap();
        assert_eq!(&text[env[0].range], "APP_NAME");
        assert_eq!(index.find(KeyKind::Env, "DB_HOST")[0].detail, "127.0.0.1");
        assert_eq!(
            keys(KeyKind::View),
            ["mail::html.button", "users.index", "welcome"]
        );
        assert_eq!(
            keys(KeyKind::Translation),
            [
                "messages.welcome",
                "messages.nested",
                "messages.nested.a",
                "I love programming.",
                "courier::notes.sent"
            ]
        );
        assert_eq!(
            index.find(KeyKind::Translation, "messages.welcome").len(),
            2
        );
        assert_eq!(keys(KeyKind::Route), ["home"]);
        assert!(index.has(KeyKind::Config, "app.name"));
        assert!(!index.has(KeyKind::Config, "app.nope"));
        assert!(index.has(KeyKind::Config, "sanctum.guard"));
        assert!(!index.has(KeyKind::Translation, "messages.nope"));
        assert!(index.has(KeyKind::Translation, "Some sentence."));
        assert!(index.has(KeyKind::Container, "cache"));
        assert_eq!(keys(KeyKind::InertiaPage), ["Users/Index"]);
        assert_eq!(keys(KeyKind::Livewire), ["users.show-user"]);
        assert!(!index.has(KeyKind::Livewire, "nope"));
    }
}
