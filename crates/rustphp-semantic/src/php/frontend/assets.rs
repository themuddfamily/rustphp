//! Static Laravel asset queries, using the existing frontend reference engine.
use super::*;
use crate::php::laravel::{Problem, Toks};
use rustphp_core::{TextRange, TextSize};

#[derive(Clone, Debug)]
pub struct AssetQuery {
    pub reference: AssetRef,
    /// None means the directory argument is dynamic: do not guess its manifest.
    pub directory: Option<String>,
}
pub fn asset_query_at(text: &str, offset: usize) -> Option<AssetQuery> {
    asset_query(text, offset, true)
}
fn asset_query(text: &str, offset: usize, validate_host: bool) -> Option<AssetQuery> {
    if !text.is_char_boundary(offset) {
        return None;
    }
    let reference = asset_at(text, offset)?;
    let range = &reference.range;
    let quote = *text.as_bytes().get(range.start.checked_sub(1)?)?;
    let before = text[..range.start - 1].trim_end();
    if !before.ends_with(['(', '[', ',']) {
        return None;
    }
    if validate_host && text.trim_start().starts_with("<?php") {
        let (tokens, _) = rustphp_syntax::php::tokenize(text);
        if !tokens.iter().any(|token| {
            usize::from(token.range.start()) == range.start - 1
                && matches!(
                    token.kind,
                    rustphp_syntax::php::PhpTokenKind::ConstantEncapsedString
                        | rustphp_syntax::php::PhpTokenKind::EncapsedAndWhitespace
                )
        }) {
            return None;
        }
    }
    if text.contains("{{--")
        && rustphp_syntax::blade::tokenize(text).iter().any(|token| {
            token.kind == rustphp_syntax::blade::BladeKind::Comment
                && token.range.contains(&(range.start - 1))
        })
    {
        return None;
    }

    if quote == b'"' && reference.name.contains('$') || reference.name.contains('\\') {
        return None;
    }
    let after = text
        .get(range.end + usize::from(text.as_bytes().get(range.end) == Some(&quote))..)?
        .trim_start();
    if after.starts_with(['.', '+']) {
        return None;
    }
    let line = text[..range.start - 1].rsplit('\n').next()?.trim_start();
    if ["//", "#", "<!--", "{#"]
        .iter()
        .any(|prefix| line.starts_with(*prefix))
    {
        return None;
    }
    let default = match reference.kind {
        AssetKind::Vite => "build",
        _ => "",
    };
    let mut directory = Some(default.to_owned());
    if matches!(reference.kind, AssetKind::Mix | AssetKind::Vite) {
        let open = text[..range.start - 1].rfind('(')?;
        let wrapped = format!("<?php f{}", &text[open..]);
        let tokens = Toks::new(&wrapped);
        let args = tokens.args(2);
        if let Some(&(start, end)) = args.get(1) {
            directory = if end == start + 1 {
                tokens
                    .string(start)
                    .map(|(value, _)| value.trim_matches('/').to_owned())
            } else {
                None
            };
        }
    }
    Some(AssetQuery {
        reference,
        directory,
    })
}
fn safe_path(base: &Path, value: &str) -> Option<PathBuf> {
    let value = value.trim_start_matches('/');
    if value.contains(['\\', '\0']) || value.split('/').any(|part| part == ".." || part == ".") {
        return None;
    }
    Some(base.join(value))
}
fn read(path: &Path, overlays: &[(PathBuf, String)]) -> Option<String> {
    if let Some((_, text)) = overlays.iter().rev().find(|(p, _)| p == path) {
        return (text.len() <= 2 * 1024 * 1024).then(|| text.clone());
    }
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > 2 * 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}
fn exists(path: &Path, overlays: &[(PathBuf, String)]) -> bool {
    overlays.iter().any(|(p, _)| p == path) || path.is_file()
}
fn manifest(
    root: &Path,
    query: &AssetQuery,
    overlays: &[(PathBuf, String)],
) -> Option<(PathBuf, serde_json::Map<String, serde_json::Value>)> {
    let directory = query.directory.as_deref()?;
    let base = safe_path(&root.join("public"), directory)?;
    let file = base.join(match query.reference.kind {
        AssetKind::Mix => "mix-manifest.json",
        AssetKind::Vite => "manifest.json",
        _ => return None,
    });
    let json: serde_json::Value = serde_json::from_str(&read(&file, overlays)?).ok()?;
    Some((base, json.as_object()?.clone()))
}
fn remote(name: &str) -> bool {
    name.contains("://") || name.starts_with("//") || name.starts_with("data:")
}
fn path_name(query: &AssetQuery) -> &str {
    if query.reference.kind == AssetKind::Public {
        query.reference.name.split(['?', '#']).next().unwrap_or("")
    } else {
        &query.reference.name
    }
}
pub fn resolve_query(
    root: &Path,
    query: &AssetQuery,
    overlays: &[(PathBuf, String)],
) -> Vec<PathBuf> {
    if query.directory.is_none() || remote(&query.reference.name) {
        return Vec::new();
    }
    let mut found = Vec::new();
    let name = path_name(query);
    if safe_path(root, name).is_none()
        || safe_path(root, query.directory.as_deref().unwrap()).is_none()
    {
        return Vec::new();
    }
    let mut reference = query.reference.clone();
    reference.name = name.to_owned();
    // Keep Mix's source mapping and Inertia's existing source-first behavior.
    if reference.kind == AssetKind::Mix {
        if query.directory.as_deref() == Some("") {
            if let Some(text) = read(&root.join("webpack.mix.js"), overlays) {
                for (output, source) in mix_sources_text(&text) {
                    if output == name.trim_start_matches('/') {
                        if let Some(path) = safe_path(root, &source) {
                            found.push(path);
                        }
                    }
                }
            }
        }
    } else {
        found.extend(resolve(root, &reference));
    }
    if let Some((base, entries)) = manifest(root, query, overlays) {
        let key = if reference.kind == AssetKind::Mix {
            format!("/{}", name.trim_start_matches('/'))
        } else {
            name.to_owned()
        };
        if let Some(entry) = entries.get(&key).or_else(|| entries.get(name)) {
            let output = if reference.kind == AssetKind::Mix {
                entry.as_str()
            } else {
                entry.get("file").and_then(|file| file.as_str())
            };
            if let Some(output) = output {
                if let Some(path) = safe_path(&base, output.split('?').next().unwrap_or(output)) {
                    found.push(path);
                }
            }
        }
    }
    let base = match reference.kind {
        AssetKind::Public => root.join("public"),
        AssetKind::Mix => root
            .join("public")
            .join(query.directory.as_deref().unwrap()),
        _ => root.to_path_buf(),
    };
    if let Some(path) = safe_path(&base, name) {
        found.push(path);
    }
    // Custom directory Mix paths must not accidentally resolve the default output.
    if reference.kind == AssetKind::Mix && query.directory.as_deref() != Some("") {
        found.retain(|p| p.starts_with(&base));
    }
    found.retain(|path| exists(path, overlays));
    let mut seen = std::collections::BTreeSet::new();
    found.retain(|path| seen.insert(path.clone()));
    found
}
pub fn candidates_for_query(
    root: &Path,
    query: &AssetQuery,
    overlays: &[(PathBuf, String)],
) -> Vec<String> {
    if query.directory.is_none() || remote(&query.reference.name) {
        return Vec::new();
    }
    let mut out = if query.reference.kind == AssetKind::Mix {
        if query.directory.as_deref() == Some("") {
            read(&root.join("webpack.mix.js"), overlays)
                .map(|text| {
                    mix_sources_text(&text)
                        .into_iter()
                        .map(|(output, _)| output)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        }
    } else {
        candidates(root, query.reference.kind)
    };
    if let Some((_, manifest)) = manifest(root, query, overlays) {
        out.extend(
            manifest
                .keys()
                .map(|name| name.trim_start_matches('/').to_owned()),
        );
    }
    let base = match query.reference.kind {
        AssetKind::Public => root.join("public"),
        AssetKind::Mix => root
            .join("public")
            .join(query.directory.as_deref().unwrap()),
        _ => root.to_path_buf(),
    };
    for (path, _) in overlays {
        if let Ok(relative) = path.strip_prefix(&base) {
            let name = relative.to_string_lossy().replace('\\', "/");
            if name.ends_with(".php") || name.starts_with(".ht") {
                continue;
            }
            if query.reference.kind == AssetKind::Public
                || query.reference.kind == AssetKind::Vite && name.starts_with("resources/")
            {
                out.push(name);
            }
        }
    }
    if query.reference.name.starts_with('/') {
        out = out.into_iter().map(|name| format!("/{name}")).collect();
    }
    out.sort();
    out.dedup();
    out
}
pub fn asset_problems(root: &Path, text: &str, overlays: &[(PathBuf, String)]) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let php_quotes = if text.trim_start().starts_with("<?php") {
        let (tokens, _) = rustphp_syntax::php::tokenize(text);
        Some(
            tokens
                .into_iter()
                .filter(|token| {
                    token.kind == rustphp_syntax::php::PhpTokenKind::ConstantEncapsedString
                })
                .map(|token| usize::from(token.range.start()))
                .collect::<std::collections::BTreeSet<_>>(),
        )
    } else {
        None
    };
    for (at, ch) in text
        .char_indices()
        .filter(|(_, ch)| matches!(ch, '\'' | '"'))
    {
        if out.len() >= 1000 {
            break;
        }
        if php_quotes
            .as_ref()
            .is_some_and(|quotes| !quotes.contains(&at))
        {
            continue;
        }
        let Some(query) = asset_query(text, at + ch.len_utf8(), false) else {
            continue;
        };
        let reference = &query.reference;
        if reference.name.is_empty()
            || query.directory.is_none()
            || remote(&reference.name)
            || !seen.insert(reference.range.start)
            || reference.kind == AssetKind::InertiaPage
        {
            continue;
        }
        // Only complete literals participate in diagnostics.
        if text.as_bytes().get(reference.range.end)
            != text.as_bytes().get(reference.range.start - 1)
        {
            continue;
        }
        let missing = if let Some((_, entries)) = manifest(root, &query, overlays) {
            let key = if reference.kind == AssetKind::Mix {
                format!("/{}", reference.name.trim_start_matches('/'))
            } else {
                reference.name.clone()
            };
            !root.join("public/hot").is_file()
                && !entries.contains_key(&key)
                && !entries.contains_key(&reference.name)
        } else {
            reference.kind == AssetKind::Public && resolve_query(root, &query, overlays).is_empty()
        };
        if missing {
            out.push(Problem {
                range: TextRange::new(
                    TextSize::from(reference.range.start as u32),
                    TextSize::from(reference.range.end as u32),
                ),
                message: format!(
                    "Laravel asset '{}' not found in its static public directory or manifest",
                    reference.name
                ),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn query(source: &str, value: &str) -> AssetQuery {
        asset_query_at(source, source.find(value).unwrap() + 1).unwrap()
    }
    #[test]
    fn manifests_and_unsaved_outputs_respect_explicit_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mix = query("<?php mix('/js/app.js', 'vendor');", "/js/app.js");
        assert_eq!(mix.directory.as_deref(), Some("vendor"));
        let output = root.join("public/vendor/js/app.hash.js");
        let overlays = vec![
            (
                root.join("public/vendor/mix-manifest.json"),
                r#"{"/js/app.js":"/js/app.hash.js?id=123"}"#.into(),
            ),
            (output.clone(), String::new()),
        ];
        assert_eq!(resolve_query(root, &mix, &overlays), [output]);
        assert_eq!(candidates_for_query(root, &mix, &overlays), ["/js/app.js"]);
        let vite = query(
            "@vite(['resources/js/app.js'], 'bundle')",
            "resources/js/app.js",
        );
        let built = root.join("public/bundle/assets/app-123.js");
        let overlays = vec![
            (
                root.join("public/bundle/manifest.json"),
                r#"{"resources/js/app.js":{"file":"assets/app-123.js"}}"#.into(),
            ),
            (built.clone(), String::new()),
        ];
        assert_eq!(resolve_query(root, &vite, &overlays), [built]);
        assert!(
            candidates_for_query(root, &vite, &overlays).contains(&"resources/js/app.js".into())
        );
    }
    #[test]
    fn dynamic_paths_comments_and_directory_arguments_do_not_guess() {
        for source in [
            "<?php asset('img/' . $file);",
            "<?php asset(\"img/$file\");",
            "<?php // asset('missing.png')",
            "{{-- asset('missing.png') --}}",
        ] {
            assert!(asset_query_at(
                source,
                source
                    .find("img/")
                    .or_else(|| source.find("missing"))
                    .unwrap()
                    + 1
            )
            .is_none());
        }
        let dynamic = query("<?php mix('js/app.js', $directory);", "js/app.js");
        assert!(dynamic.directory.is_none());
        assert!(candidates_for_query(Path::new("/project"), &dynamic, &[]).is_empty());
        let source = "@vite(['resources/app.js'], 'bundle')";
        assert!(asset_query_at(source, source.find("bundle").unwrap() + 1).is_none());
    }
    #[test]
    fn missing_asset_diagnostics_follow_unsaved_manifest_and_public_url_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let source = "<?php asset('images/logo.svg?v=1#icon'); mix('js/missing.js');";
        let overlays = vec![
            (root.join("public/images/logo.svg"), "<svg/>".into()),
            (root.join("public/mix-manifest.json"), "{}".into()),
        ];
        let errors = asset_problems(root, source, &overlays);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("js/missing.js"));
        assert_eq!(&source[errors[0].range], "js/missing.js");
        let source = "<?php asset('https://cdn.example/missing.svg');";
        assert!(asset_problems(root, source, &[]).is_empty());
    }
}
