//! Laravel quick fixes for the unresolved-key inspections (roadmap
//! "Framework/quality-tool fixes", §8): Create view, Create route, Create
//! config key, Create translation key and Add environment variable. Each
//! fix is a [`FileFix`] the IDE applies to project files.

use std::path::{Path, PathBuf};

use rustphp_core::file_fix::{FileChange, FileFix};
use rustphp_syntax::php::PhpTokenKind as T;

use super::{KeyContext, KeyKind, LaravelIndex, Toks};

/// The quick fixes for `ctx` when the Laravel inspections report it as
/// unresolved. `read` returns the current text of a project-relative file
/// (an open document's buffer, else the file on disk) or `None`.
pub fn fixes(
    index: &LaravelIndex,
    ctx: &KeyContext,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Vec<FileFix> {
    if ctx.value.is_empty() || index.has(ctx.kind, &ctx.value) {
        return Vec::new();
    }
    let fix = match ctx.kind {
        KeyKind::View => create_view(&ctx.value, read),
        KeyKind::Route => create_route(&ctx.value, read),
        KeyKind::Config => create_config_key(&ctx.value, read),
        KeyKind::Translation => create_translation(&index.root, &ctx.value, read),
        KeyKind::Env => add_env(&ctx.value, read),
        KeyKind::Container | KeyKind::InertiaPage | KeyKind::Livewire => None,
    };
    fix.into_iter().collect()
}

fn plain_name(name: &str, extra: &[char]) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || extra.contains(&c))
}

/// `view('users.archive')` → `resources/views/users/archive.blade.php`.
fn create_view(name: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    if !plain_name(name, &['.']) || name.split('.').any(str::is_empty) {
        return None;
    }
    let base = format!("resources/views/{}", name.replace('.', "/"));
    let path = PathBuf::from(format!("{base}.blade.php"));
    if read(&path).is_some() || read(Path::new(&format!("{base}.php"))).is_some() {
        return None;
    }
    let (contents, caret) = if read(Path::new(
        "resources/views/components/layouts/app.blade.php",
    ))
    .is_some()
    {
        ("<x-layouts.app>\n    \n</x-layouts.app>\n".to_string(), 20)
    } else if read(Path::new("resources/views/layouts/app.blade.php")).is_some() {
        let text = "@extends('layouts.app')\n\n@section('content')\n    \n@endsection\n";
        (text.to_string(), text.find("    \n").unwrap_or(0) + 4)
    } else {
        ("<div>\n    \n</div>\n".to_string(), 10)
    };
    Some(FileFix {
        title: format!("Create view '{name}'"),
        changes: vec![FileChange::Create {
            path: path.clone(),
            contents,
        }],
        open: Some((path, caret)),
    })
}

/// `route('users.archive')` → a closure route named `users.archive` at
/// `/users/archive` appended to `routes/web.php`.
fn create_route(name: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    if !plain_name(name, &['.', ':']) {
        return None;
    }
    let path = PathBuf::from("routes/web.php");
    let text = read(&path)?;
    let facade = if text.contains("use Illuminate\\Support\\Facades\\Route;") {
        "Route"
    } else {
        "\\Illuminate\\Support\\Facades\\Route"
    };
    let uri = name
        .split(['.', ':'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    let lead = if text.is_empty() || text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let insert = format!(
        "{lead}{facade}::get('/{uri}', function () {{\n    //\n}})->name({});\n",
        php_string(name)
    );
    let caret = text.len() + insert.find("//").unwrap_or(0) + 2;
    Some(FileFix {
        title: format!("Create route '{name}'"),
        changes: vec![FileChange::Insert {
            path: path.clone(),
            offset: text.len(),
            text: insert,
        }],
        open: Some((path, caret)),
    })
}

/// `config('app.feature.enabled')` → `'feature' => ['enabled' => null]`
/// in `config/app.php` (the longest existing config file prefix).
fn create_config_key(key: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    let segments: Vec<&str> = key.split('.').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return None;
    }
    for split in (1..segments.len()).rev() {
        let path = PathBuf::from(format!("config/{}.php", segments[..split].join("/")));
        let Some(text) = read(&path) else {
            continue;
        };
        let (offset, insert, caret) = insert_array_key(&text, &segments[split..], "null")?;
        return Some(FileFix {
            title: format!("Create config key '{key}'"),
            changes: vec![FileChange::Insert {
                path: path.clone(),
                offset,
                text: insert,
            }],
            open: Some((path, offset + caret)),
        });
    }
    None
}

/// `__('messages.welcome')` → `'welcome' => 'welcome'` in
/// `lang/<locale>/messages.php` of every locale (the file is created when
/// a locale does not have it yet).
fn create_translation(
    root: &Path,
    key: &str,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Option<FileFix> {
    let segments: Vec<&str> = key.split('.').collect();
    if segments.len() < 2 || segments.iter().any(|s| s.is_empty()) || !plain_name(segments[0], &[])
    {
        return None;
    }
    let lang = ["lang", "resources/lang"]
        .into_iter()
        .find(|dir| root.join(dir).is_dir())
        .unwrap_or("lang");
    let mut locales: Vec<String> = std::fs::read_dir(root.join(lang))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|name| name != "vendor")
        .collect();
    locales.sort();
    let default = app_locale(read);
    if locales.is_empty() {
        locales.push(default.clone());
    }
    // The application locale first: its file is opened.
    if let Some(at) = locales.iter().position(|l| *l == default) {
        let first = locales.remove(at);
        locales.insert(0, first);
    }
    let value = php_string(segments.last().copied().unwrap_or(key));
    let mut changes = Vec::new();
    let mut open = None;
    for locale in &locales {
        let path = PathBuf::from(format!("{lang}/{locale}/{}.php", segments[0]));
        let caret;
        match read(&path) {
            Some(text) => {
                let Some((offset, insert, at)) = insert_array_key(&text, &segments[1..], &value)
                else {
                    continue;
                };
                caret = offset + at;
                changes.push(FileChange::Insert {
                    path: path.clone(),
                    offset,
                    text: insert,
                });
            }
            None => {
                let head = "<?php\n\nreturn [\n";
                let (body, at) = render_entry(&segments[1..], &value, "    ");
                caret = head.len() + 4 + at;
                changes.push(FileChange::Create {
                    path: path.clone(),
                    contents: format!("{head}    {body},\n];\n"),
                });
            }
        }
        open.get_or_insert((path, caret));
    }
    (!changes.is_empty()).then(|| FileFix {
        title: format!("Create translation key '{key}'"),
        changes,
        open,
    })
}

/// `APP_LOCALE` from `.env` (Laravel 11), else `en`.
fn app_locale(read: &dyn Fn(&Path) -> Option<String>) -> String {
    read(Path::new(".env"))
        .and_then(|text| {
            text.lines().find_map(|line| {
                let value = line.trim().strip_prefix("APP_LOCALE=")?;
                let value = value.trim().trim_matches(['"', '\'']);
                plain_name(value, &[]).then(|| value.to_string())
            })
        })
        .unwrap_or_else(|| "en".into())
}

/// `env('MAIL_FROM')` → `MAIL_FROM=` appended to `.env` and `.env.example`
/// (whichever exist; `.env` is created when neither does).
fn add_env(name: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    if !plain_name(name, &['.']) || name.contains('-') {
        return None;
    }
    let mut changes = Vec::new();
    let mut open = None;
    for file in [".env", ".env.example"] {
        let path = PathBuf::from(file);
        let Some(text) = read(&path) else { continue };
        let lead = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let insert = format!("{lead}{name}=\n");
        open.get_or_insert((path.clone(), text.len() + insert.len() - 1));
        changes.push(FileChange::Insert {
            path,
            offset: text.len(),
            text: insert,
        });
    }
    if changes.is_empty() {
        let path = PathBuf::from(".env");
        open = Some((path.clone(), name.len() + 1));
        changes.push(FileChange::Create {
            path,
            contents: format!("{name}=\n"),
        });
    }
    Some(FileFix {
        title: format!("Add '{name}' to .env"),
        changes,
        open,
    })
}

/// A PHP single-quoted string literal.
pub fn php_string(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// `'a' => ['b' => value]` for `segments` (indented below `indent`) and the
/// offset of the end of `value` in it.
fn render_entry(segments: &[&str], value: &str, indent: &str) -> (String, usize) {
    let key = php_string(segments[0]);
    if segments.len() == 1 {
        let text = format!("{key} => {value}");
        return (text.clone(), text.len());
    }
    let inner = format!("{indent}    ");
    let (body, at) = render_entry(&segments[1..], value, &inner);
    let head = format!("{key} => [\n{inner}");
    (format!("{head}{body},\n{indent}]"), head.len() + at)
}

/// Where and what to insert into the array returned by the PHP file `src`
/// so that the dotted path `segments` exists, with `value` at its end:
/// `(offset, text, caret offset within text)`. Existing nested arrays are
/// reused; `None` when a segment already holds a non-array value.
pub fn insert_array_key(
    src: &str,
    segments: &[&str],
    value: &str,
) -> Option<(usize, String, usize)> {
    if segments.is_empty() {
        return None;
    }
    let t = Toks::new(src);
    let mut open = (0..t.len()).filter(|&i| t.is(i, T::Return)).find_map(|i| {
        let at = i + 1;
        if t.is(at, T::LBracket) {
            Some(at)
        } else if t.is(at, T::Array) && t.is(at + 1, T::LParen) {
            Some(at + 1)
        } else {
            None
        }
    })?;
    let mut rest = segments;
    'descend: while !rest.is_empty() {
        for (start, end) in t.args(open) {
            if start >= end || !t.is(start + 1, T::DoubleArrow) {
                continue;
            }
            let Some((key, _)) = t.string(start) else {
                continue;
            };
            if key != rest[0] {
                continue;
            }
            let value_at = start + 2;
            let inner = if t.is(value_at, T::LBracket) {
                value_at
            } else if t.is(value_at, T::Array) && t.is(value_at + 1, T::LParen) {
                value_at + 1
            } else {
                return None;
            };
            if t.close_of(inner).map(|c| c + 1) != Some(end) || rest.len() == 1 {
                return None;
            }
            open = inner;
            rest = &rest[1..];
            continue 'descend;
        }
        break;
    }
    let close = t.close_of(open)?;
    let line_indent = |offset: usize| -> String {
        let line_start = src[..offset].rfind('\n').map_or(0, |n| n + 1);
        src[line_start..]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect()
    };
    let close_at = usize::from(t.range(close).start());
    let close_indent = line_indent(close_at);
    let first_entry = (open + 1 < close).then(|| usize::from(t.range(open + 1).start()));
    let open_end = usize::from(t.range(open).end());
    let entry_indent = match first_entry {
        Some(at) if src[open_end..at].contains('\n') => line_indent(at),
        _ => format!("{close_indent}    "),
    };
    let previous = close - 1;
    let (offset, comma) = if previous == open {
        (open_end, "")
    } else {
        let end = usize::from(t.range(previous).end());
        (end, if t.is(previous, T::Comma) { "" } else { "," })
    };
    let (body, at) = render_entry(rest, value, &entry_indent);
    let head = format!("{comma}\n{entry_indent}");
    let mut text = format!("{head}{body},");
    if !src[offset..close_at].contains('\n') {
        text.push('\n');
        text.push_str(&close_indent);
    }
    Some((offset, text, head.len() + at))
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::app;
    use super::*;
    use rustphp_core::file_fix::apply_insert;
    use rustphp_core::TextRange;

    fn ctx(kind: KeyKind, value: &str) -> KeyContext {
        KeyContext {
            kind,
            value: value.into(),
            range: TextRange::default(),
            extra_args: 0,
            second_arg: None,
        }
    }

    fn disk(root: &Path) -> impl Fn(&Path) -> Option<String> + '_ {
        move |rel| std::fs::read_to_string(root.join(rel)).ok()
    }

    /// Applies `fix` to a copy of the files and returns the changed texts.
    fn apply(root: &Path, fix: &FileFix) -> Vec<(PathBuf, String)> {
        fix.changes
            .iter()
            .map(|change| match change {
                FileChange::Create { path, contents } => {
                    assert!(!root.join(path).exists(), "{path:?} exists");
                    (path.clone(), contents.clone())
                }
                FileChange::Insert { path, offset, text } => {
                    let base = std::fs::read_to_string(root.join(path)).unwrap();
                    (path.clone(), apply_insert(&base, *offset, text).unwrap())
                }
            })
            .collect()
    }

    #[test]
    fn inserts_nested_keys_into_returned_arrays() {
        let src = "<?php\n\nreturn [\n    'name' => 'App',\n    'feature' => [\n        'on' => true\n    ],\n];\n";
        let (at, text, _) = insert_array_key(src, &["timezone"], "null").unwrap();
        assert_eq!(
            apply_insert(src, at, &text).unwrap(),
            "<?php\n\nreturn [\n    'name' => 'App',\n    'feature' => [\n        'on' => true\n    ],\n    'timezone' => null,\n];\n"
        );
        let (at, text, caret) = insert_array_key(src, &["feature", "beta", "x"], "1").unwrap();
        let out = apply_insert(src, at, &text).unwrap();
        assert!(out.contains(
            "        'on' => true,\n        'beta' => [\n            'x' => 1,\n        ],\n    ],"
        ));
        assert_eq!(&out[at + caret - 1..at + caret], "1");
        // A scalar cannot hold nested keys.
        assert_eq!(insert_array_key(src, &["name", "x"], "1"), None);
        // Empty and inline arrays, array() syntax.
        let (at, text, _) = insert_array_key("<?php return [];", &["a"], "1").unwrap();
        assert_eq!(
            apply_insert("<?php return [];", at, &text).unwrap(),
            "<?php return [\n    'a' => 1,\n];"
        );
        let old = "<?php\nreturn array(\n    'a' => 1\n);\n";
        let (at, text, _) = insert_array_key(old, &["b"], "2").unwrap();
        assert_eq!(
            apply_insert(old, at, &text).unwrap(),
            "<?php\nreturn array(\n    'a' => 1,\n    'b' => 2,\n);\n"
        );
    }

    #[test]
    fn creates_views_routes_config_and_translation_keys_that_resolve() {
        let dir = app();
        let root = dir.path();
        let read = disk(root);
        let index = LaravelIndex::build(root);
        let cases = [
            (
                KeyKind::View,
                "users.archive",
                "Create view 'users.archive'",
            ),
            (
                KeyKind::Route,
                "users.archive",
                "Create route 'users.archive'",
            ),
            (
                KeyKind::Config,
                "app.beta.enabled",
                "Create config key 'app.beta.enabled'",
            ),
            (
                KeyKind::Translation,
                "messages.farewell",
                "Create translation key 'messages.farewell'",
            ),
            (KeyKind::Env, "MAIL_FROM", "Add 'MAIL_FROM' to .env"),
        ];
        let mut all = Vec::new();
        for (kind, value, title) in cases {
            let fixes = fixes(&index, &ctx(kind, value), &read);
            assert_eq!(fixes.len(), 1, "{value}");
            assert_eq!(fixes[0].title, title);
            assert!(fixes[0].is_safe());
            all.push((kind, value, fixes[0].clone()));
        }
        for (_, _, fix) in &all {
            for (path, text) in apply(root, fix) {
                std::fs::create_dir_all(root.join(&path).parent().unwrap()).unwrap();
                std::fs::write(root.join(&path), text).unwrap();
            }
        }
        let index = LaravelIndex::build(root);
        for (kind, value, _) in &all {
            if *kind != KeyKind::Env || index.keys.iter().any(|k| k.kind == KeyKind::Env) {
                assert!(index.has(*kind, value), "{value} resolves after the fix");
            }
            assert!(fixes(&index, &ctx(*kind, value), &read).is_empty());
        }
        // Every locale gets the key; the application locale's file opens.
        let fr = std::fs::read_to_string(root.join("lang/fr/messages.php")).unwrap();
        assert!(fr.contains("'farewell' => 'farewell'"), "{fr}");
        let routes = std::fs::read_to_string(root.join("routes/web.php")).unwrap();
        assert!(routes.ends_with(
            "Route::get('/users/archive', function () {\n    //\n})->name('users.archive');\n"
        ));
        // Namespaced views are package views: no fix.
        assert!(fixes(&index, &ctx(KeyKind::View, "mail::x"), &read).is_empty());
        assert!(fixes(&index, &ctx(KeyKind::View, "../x"), &read).is_empty());
    }
}
