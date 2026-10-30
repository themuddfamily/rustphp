//! Blade and Twig in the editor: completion of Blade directives and view
//! names, Twig tags / filters / functions / tests and template names, and
//! Go to Declaration (Ctrl+Click) from `@extends('…')`, `@include('…')`,
//! `<x-component>`, `{% extends '…' %}`, `{% include '…' %}`, … to the
//! referenced file. Highlighting, folding and diagnostics come from the
//! native lexers in `rustphp_syntax::{blade, twig}`.

use std::path::{Path, PathBuf};

use rustphp_syntax::blade::{self, BladeKind};
use rustphp_syntax::twig::{self, TwigKind};

use super::*;

#[path = "template_blade_ui.rs"]
mod blade_symbols;

#[path = "template_twig_ui.rs"]
mod twig_semantic;

/// A completion proposal: `(label, insert, detail)` and where it starts.
pub(super) struct Proposals {
    pub start: usize,
    pub items: Vec<(String, String, String)>,
}

/// The Blade views directory for `file`: its nearest `views` ancestor,
/// else `<root>/resources/views`.
pub(super) fn views_dir(file: &Path, root: &Path) -> PathBuf {
    file.ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "views"))
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.join("resources").join("views"))
}

/// Twig template directories for `file`: its `templates` ancestors and
/// `<root>/templates`.
pub(super) fn template_dirs(file: &Path, root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = file
        .ancestors()
        .filter(|a| a.file_name().is_some_and(|n| n == "templates"))
        .map(Path::to_path_buf)
        .collect();
    let default = root.join("templates");
    if !dirs.contains(&default) {
        dirs.push(default);
    }
    dirs
}

/// Files under `dir` (bounded) with one of `suffixes`, as paths relative
/// to `dir` with `/`.
fn files_under(dir: &Path, suffixes: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if out.len() > 5000 {
                return out;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(path);
            } else if let Some(rel) = path.strip_prefix(dir).ok().and_then(|r| r.to_str()) {
                if suffixes.iter().any(|s| rel.ends_with(s)) {
                    out.push(rel.replace('\\', "/"));
                }
            }
        }
    }
    out.sort();
    out
}

/// Blade view names (`layouts.app`) under `views`.
pub(super) fn view_names(views: &Path) -> Vec<String> {
    files_under(views, &[".blade.php"])
        .into_iter()
        .map(|rel| rel.trim_end_matches(".blade.php").replace('/', "."))
        .collect()
}

fn word_start(text: &str, offset: usize) -> usize {
    text[..offset]
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .map_or(0, |i| i + 1)
}

/// The string literal containing `offset` (inner range) in `range`.
fn string_at(
    text: &str,
    range: std::ops::Range<usize>,
    offset: usize,
) -> Option<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut i = range.start;
    while i < range.end.min(text.len()) {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let start = i + 1;
            let mut j = start;
            while j < range.end.min(text.len()) && bytes[j] != b {
                j += 1;
            }
            if start <= offset && offset <= j {
                return Some(start..j);
            }
            i = j + 1;
            continue;
        }
        i += 1;
    }
    None
}

/// Blade completion at `offset`.
pub(super) fn blade_completions(text: &str, offset: usize, views: &Path) -> Option<Proposals> {
    blade_completions_with(text, offset, views, &[])
}
fn blade_completions_with(
    text: &str,
    offset: usize,
    views: &Path,
    custom: &[blade::CustomDirective],
) -> Option<Proposals> {
    let tokens = blade::tokenize_with(text, custom);
    // A view name inside the arguments of @extends / @include / …
    for (index, t) in tokens.iter().enumerate() {
        if t.kind != BladeKind::DirectiveArgs || !(t.range.start < offset && offset < t.range.end) {
            continue;
        }
        let directive = tokens[..index]
            .iter()
            .rev()
            .find(|d| d.kind == BladeKind::Directive)
            .map(|d| &text[d.range.start + 1..d.range.end])?;
        if !matches!(
            directive,
            "extends"
                | "include"
                | "includeIf"
                | "includeWhen"
                | "includeUnless"
                | "includeFirst"
                | "each"
                | "component"
        ) {
            return None;
        }
        let inner = string_at(text, t.range.clone(), offset)?;
        let prefix = &text[inner.start..offset];
        let items = view_names(views)
            .into_iter()
            .filter(|n| n.starts_with(prefix))
            .map(|n| (n.clone(), n, "view".to_string()))
            .collect();
        return Some(Proposals {
            start: inner.start,
            items,
        });
    }
    // A directive after `@`.
    let start = word_start(text, offset);
    if start == 0 || text.as_bytes()[start - 1] != b'@' {
        return None;
    }
    let at = start - 1;
    if at > 0
        && (text.as_bytes()[at - 1].is_ascii_alphanumeric() || text.as_bytes()[at - 1] == b'.')
    {
        return None;
    }
    // Not inside an echo or PHP code.
    if tokens.iter().any(|t| {
        matches!(
            t.kind,
            BladeKind::Php | BladeKind::Comment | BladeKind::DirectiveArgs
        ) && t.range.start < at
            && at < t.range.end
    }) {
        return None;
    }
    let prefix = &text[start..offset];
    let mut items: Vec<(String, String, String)> = blade::DIRECTIVES
        .iter()
        .filter(|d| d.starts_with(prefix))
        .map(|d| {
            (
                format!("@{d}"),
                d.to_string(),
                "Blade directive".to_string(),
            )
        })
        .collect();
    for directive in custom {
        for name in std::iter::once(&directive.name)
            .chain(directive.end.iter())
            .chain(directive.branch.iter())
        {
            if name.starts_with(prefix) {
                items.push((format!("@{name}"), name.clone(), "Blade directive".into()));
            }
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items.dedup_by(|a, b| a.0 == b.0);
    Some(Proposals { start, items })
}

/// Twig completion at `offset`.
pub(super) fn twig_completions(text: &str, offset: usize, dirs: &[PathBuf]) -> Option<Proposals> {
    let tokens = twig::tokenize(text);
    // Inside a construct?
    let mut open: Option<(usize, TwigKind)> = None;
    for (i, t) in tokens.iter().enumerate() {
        if t.range.start >= offset {
            break;
        }
        match t.kind {
            TwigKind::TagOpen | TwigKind::VarOpen => open = Some((i, t.kind)),
            TwigKind::TagClose | TwigKind::VarClose if t.range.end <= offset => open = None,
            _ => {}
        }
    }
    let (open_index, open_kind) = open?;
    let inside = &tokens[open_index + 1..];
    // A template name in a string of extends/include/… or include().
    if let Some(s) = inside
        .iter()
        .find(|t| t.kind == TwigKind::String && t.range.start < offset && offset < t.range.end)
    {
        let refs_tag = inside
            .iter()
            .find(|t| t.kind == TwigKind::TagName)
            .map(|t| &text[t.range.clone()]);
        let in_function = tokens[..tokens.iter().position(|t| t == s).unwrap_or(0)]
            .iter()
            .rev()
            .find(|t| !matches!(t.kind, TwigKind::Whitespace | TwigKind::Punctuation))
            .is_some_and(|t| {
                t.kind == TwigKind::Function
                    && matches!(&text[t.range.clone()], "include" | "source")
            });
        let takes = refs_tag.is_some_and(|tag| {
            matches!(
                tag,
                "extends" | "include" | "embed" | "import" | "from" | "use" | "form_theme"
            )
        });
        if !(takes || in_function) {
            return None;
        }
        let start = s.range.start + 1;
        let prefix = &text[start..offset];
        let mut items: Vec<(String, String, String)> = dirs
            .iter()
            .flat_map(|d| files_under(d, &[".twig"]))
            .filter(|n| n.starts_with(prefix))
            .map(|n| (n.clone(), n, "template".to_string()))
            .collect();
        items.sort();
        items.dedup();
        return Some(Proposals { start, items });
    }
    let start = word_start(text, offset);
    let prefix = &text[start..offset];
    // The significant tokens before the word.
    let before: Vec<&twig::TwigToken> = inside
        .iter()
        .filter(|t| t.range.end <= start && t.kind != TwigKind::Whitespace)
        .collect();
    let last = before.last().map(|t| &text[t.range.clone()]);
    let (pool, detail): (Vec<&str>, &str) = if open_kind == TwigKind::TagOpen && before.is_empty() {
        (twig::TAGS.to_vec(), "tag")
    } else if last == Some("|") {
        (twig::FILTERS.to_vec(), "filter")
    } else if last == Some("is")
        || (last == Some("not")
            && before.len() >= 2
            && &text[before[before.len() - 2].range.clone()] == "is")
    {
        (twig::TESTS.to_vec(), "test")
    } else if last == Some(".") {
        return None;
    } else {
        (twig::FUNCTIONS.to_vec(), "function")
    };
    let items = pool
        .into_iter()
        .filter(|w| w.starts_with(prefix))
        .map(|w| {
            let insert = if detail == "function" {
                format!("{w}()")
            } else {
                w.to_string()
            };
            (w.to_string(), insert, detail.to_string())
        })
        .collect();
    Some(Proposals { start, items })
}

/// The file a Blade view / Twig template reference at `offset` names.
pub(super) fn reference_target(
    language: Language,
    text: &str,
    offset: usize,
    file: &Path,
    root: &Path,
) -> Option<Result<PathBuf, String>> {
    match language {
        Language::Blade => {
            let tokens = blade::tokenize(text);
            let r = blade::view_references(text, &tokens)
                .into_iter()
                .find(|r| r.range.start <= offset && offset <= r.range.end)?;
            let views = views_dir(file, root);
            Some(
                blade::view_path(&views, &r.name)
                    .ok_or_else(|| format!("View '{}' not found in {}", r.name, views.display())),
            )
        }
        Language::Twig => {
            let tokens = twig::tokenize(text);
            let r = twig::template_references(text, &tokens)
                .into_iter()
                .find(|r| r.range.start <= offset && offset <= r.range.end)?;
            let dirs = template_dirs(file, root);
            Some(
                twig::template_path(&dirs, &r.name)
                    .ok_or_else(|| format!("Template '{}' not found", r.name)),
            )
        }
        _ => None,
    }
}

impl IdeApp {
    /// Blade / Twig completion popups.
    pub(super) fn open_template_php_completion(&mut self, explicit: bool) -> bool {
        let Some(index) = self.active else {
            return false;
        };
        let tab = &self.tabs[index];
        if !matches!(tab.state.language, Language::Blade | Language::Twig)
            || usize::from(tab.state.doc.len()) > 2 * 1024 * 1024
        {
            return false;
        }
        let Some(path) = tab.state.path.clone() else {
            return false;
        };
        let root = self.project_root();
        let text = tab.state.doc.text();
        let caret = usize::from(tab.state.primary().head());
        let language = tab.state.language;
        let semantic = if language == Language::Twig {
            self.twig_semantic_completion(index, &text, caret)
        } else {
            None
        };
        let proposals = match language {
            Language::Blade => self
                .blade_slot_completion(&path, &root, &text, caret)
                .or_else(|| {
                    let custom =
                        rustphp_project::php::blade::BladeSettings::load(&root).custom_directives;
                    blade_completions_with(&text, caret, &views_dir(&path, &root), &custom)
                }),
            _ => {
                let builtin = twig_completions(&text, caret, &template_dirs(&path, &root));
                match (semantic, builtin) {
                    (Some(mut semantic), Some(builtin)) if semantic.start == builtin.start => {
                        let additional = builtin
                            .items
                            .into_iter()
                            .filter(|(name, _, _)| {
                                !semantic
                                    .items
                                    .iter()
                                    .any(|(existing, _, _)| existing == name)
                            })
                            .collect::<Vec<_>>();
                        semantic.items.extend(additional);
                        Some(semantic)
                    }
                    (Some(semantic), _) if !semantic.items.is_empty() => Some(semantic),
                    (_, builtin) => builtin,
                }
            }
        };
        let Some(proposals) = proposals else {
            return false;
        };
        if proposals.items.is_empty() || (!explicit && proposals.start == caret) {
            return false;
        }
        let found: Vec<CompletionItem> = proposals
            .items
            .into_iter()
            .take(500)
            .map(|(label, insert, detail)| CompletionItem {
                label: label.into(),
                insert,
                detail,
                kind: CompletionKind::Keyword,
                caret_offset: None,
                priority: 0,
            })
            .collect();
        let tab = &self.tabs[index];
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; found.len()],
            items: found,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: TextSize::new(proposals.start as u32),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.completion_ui.paths = true;
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    /// Ctrl+Click on a view / template reference.
    pub(super) fn template_php_navigation(&mut self, offset: TextSize) -> bool {
        let Some(i) = self.active else { return false };
        if self.tabs[i].state.language == Language::Twig && self.twig_semantic_navigation(i, offset)
        {
            return true;
        }
        if self.blade_slot_navigation(i, offset) {
            return true;
        }
        let tab = &self.tabs[i];
        let Some(path) = tab.state.path.clone() else {
            return false;
        };
        let root = self.project_root();
        match reference_target(
            tab.state.language,
            &tab.state.doc.text(),
            usize::from(offset),
            &path,
            &root,
        ) {
            Some(Ok(target)) => {
                self.open_file(&target);
                true
            }
            Some(Err(message)) => {
                self.set_status(message);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(p: Option<Proposals>) -> Vec<String> {
        p.map(|p| p.items.into_iter().map(|i| i.0).collect())
            .unwrap_or_default()
    }

    #[test]
    fn blade_completion_directives_and_views() {
        let dir = tempfile::tempdir().unwrap();
        let views = dir.path().join("resources/views");
        std::fs::create_dir_all(views.join("layouts")).unwrap();
        std::fs::write(views.join("layouts/app.blade.php"), "").unwrap();
        std::fs::write(views.join("welcome.blade.php"), "").unwrap();
        let text = "<p>@fore";
        assert_eq!(
            labels(blade_completions(text, text.len(), &views)),
            ["@foreach", "@forelse"]
        );
        let text = "<p>mail@fore";
        assert!(blade_completions(text, text.len(), &views).is_none());
        let text = "@extends('lay')";
        let p = blade_completions(text, 13, &views).unwrap();
        assert_eq!(p.start, 10);
        assert_eq!(p.items[0].0, "layouts.app");
        let text = "{{ $user@ }}";
        assert!(blade_completions(text, 9, &views).is_none());
        assert_eq!(
            views_dir(&views.join("layouts/app.blade.php"), dir.path()),
            views
        );
        let page = views.join("welcome.blade.php");
        let text = "@extends('layouts.app')";
        assert_eq!(
            reference_target(Language::Blade, text, 12, &page, dir.path()),
            Some(Ok(views.join("layouts/app.blade.php")))
        );
        assert!(matches!(
            reference_target(Language::Blade, "@include('nope')", 11, &page, dir.path()),
            Some(Err(_))
        ));
        assert_eq!(
            reference_target(Language::Blade, "@if($x)", 3, &page, dir.path()),
            None
        );
    }

    #[test]
    fn twig_completion_tags_filters_tests_functions_and_templates() {
        let dir = tempfile::tempdir().unwrap();
        let templates = dir.path().join("templates");
        std::fs::create_dir_all(templates.join("blog")).unwrap();
        std::fs::write(templates.join("base.html.twig"), "").unwrap();
        std::fs::write(templates.join("blog/post.html.twig"), "").unwrap();
        let dirs = vec![templates.clone()];
        let at = |t: &str| labels(twig_completions(t, t.len(), &dirs));
        assert!(at("{% bl").contains(&"block".to_string()));
        assert!(at("{{ name|up").contains(&"upper".to_string()));
        assert!(at("{% if x is def").contains(&"defined".to_string()));
        assert!(at("{% if x is not ev").contains(&"even".to_string()));
        assert!(at("{{ pa").contains(&"path".to_string()));
        assert!(at("text pa").is_empty());
        let text = "{% extends 'bl' %}";
        let p = twig_completions(text, 14, &dirs).unwrap();
        assert_eq!(p.items[0].0, "blog/post.html.twig");
        let page = templates.join("blog/post.html.twig");
        let text = "{% extends 'base.html.twig' %}";
        assert_eq!(
            reference_target(Language::Twig, text, 15, &page, dir.path()),
            Some(Ok(templates.join("base.html.twig")))
        );
    }
}

#[cfg(test)]
mod configured_blade_tests {
    use super::*;
    #[test]
    fn saved_directive_open_close_and_branch_complete_without_php_payload_guessing() {
        let custom = vec![blade::CustomDirective {
            name: "approved".into(),
            end: Some("done".into()),
            branch: Some("otherwise".into()),
            conditional: true,
            ..Default::default()
        }];
        for (text, label) in [
            ("@app", "@approved"),
            ("@do", "@done"),
            ("@oth", "@otherwise"),
        ] {
            let proposals =
                blade_completions_with(text, text.len(), Path::new("/views"), &custom).unwrap();
            assert_eq!(proposals.start, 1);
            assert!(proposals.items.iter().any(|item| item.0 == label));
        }
        assert!(
            blade_completions_with("{{-- @app --}}", 9, Path::new("/views"), &custom).is_none()
        );
    }
}
