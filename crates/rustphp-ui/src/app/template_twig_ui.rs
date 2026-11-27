//! Fresh, bounded Twig query snapshots. Index generation, trust/project changes,
//! disk template changes and unsaved PHP/Twig documents are captured per query;
//! no semantic cache can outlive one of these dependencies.
use super::*;
use rustphp_semantic::php::{
    db::{IndexSource, MemorySource, PhpSource},
    twig::{self, TwigProject, TwigSymbol},
    PhpDb,
};
use std::collections::{BTreeMap, BTreeSet};
struct Snapshot {
    db: PhpDb,
    php_files: Vec<PathBuf>,
    templates: Vec<(PathBuf, String)>,
    roots: Vec<PathBuf>,
    loader: twig::loader::TwigLoader,
}
impl Snapshot {
    fn query(&self) -> TwigProject<'_> {
        TwigProject {
            db: &self.db,
            php_files: &self.php_files,
            templates: &self.templates,
            roots: &self.roots,
            loader: Some(&self.loader),
            cancellation: None,
        }
    }
}
fn read_templates(roots: &[PathBuf]) -> (BTreeMap<PathBuf, String>, bool) {
    let mut files = BTreeMap::new();
    let mut queue: Vec<_> = roots.iter().rev().cloned().map(|p| (p, 0)).collect();
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    let mut complete = true;
    while let Some((dir, depth)) = queue.pop() {
        if depth > 24 || seen.len() >= 1024 || files.len() >= 512 || bytes >= 8 * 1024 * 1024 {
            complete = false;
            break;
        }
        if !seen.insert(dir.clone()) {
            continue;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => {
                if dir.exists() {
                    complete = false
                }
                continue;
            }
        };
        for (index, entry) in entries.take(2049).enumerate() {
            if index == 2048 {
                complete = false;
                break;
            }
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                complete = false;
                continue;
            };
            if kind.is_symlink() {
                complete = false;
                continue;
            }
            if kind.is_dir() {
                queue.push((path, depth + 1));
            } else if path.extension().is_some_and(|e| e == "twig") {
                if files.len() >= 512 {
                    complete = false;
                    break;
                }
                let Ok(meta) = entry.metadata() else {
                    complete = false;
                    continue;
                };
                if meta.len() > 2 * 1024 * 1024 {
                    files.insert(path, String::new());
                    continue;
                }
                if bytes + meta.len() as usize > 8 * 1024 * 1024 {
                    complete = false;
                    break;
                }
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        bytes += text.len();
                        files.insert(path, text);
                    }
                    Err(_) => {
                        complete = false;
                    }
                }
            }
        }
    }
    (files, complete)
}
/// Capture bounded config inputs, then overlay open editors in twig_snapshot.
fn read_configs(root: &Path) -> (BTreeMap<PathBuf, String>, bool) {
    let mut out = BTreeMap::new();
    let config = root.join("config");
    let mut queue = vec![(config, 0)];
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    let mut complete = true;
    while let Some((dir, depth)) = queue.pop() {
        if depth > 8 || out.len() >= 256 || bytes >= 4 * 1024 * 1024 {
            complete = false;
            break;
        }
        if let Ok(canonical) = dir.canonicalize_plain() {
            if !seen.insert(canonical) {
                continue;
            }
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            if dir.exists() {
                complete = false;
            }
            continue;
        };
        let mut entries: Vec<_> = entries.take(513).collect();
        if entries.len() > 512 {
            complete = false;
        }
        if entries.iter().any(Result::is_err) {
            complete = false;
        }
        let mut entries: Vec<_> = entries.drain(..).filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            let Ok(kind) = entry.metadata().map(|m| m.file_type()) else {
                complete = false;
                continue;
            };
            if kind.is_dir() {
                queue.push((path, depth + 1));
            } else if path.extension().is_some_and(|e| e == "yaml" || e == "yml") {
                if let Ok(meta) = entry.metadata() {
                    if meta.len() <= 512 * 1024 && bytes + meta.len() as usize <= 4 * 1024 * 1024 {
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            bytes += text.len();
                            out.insert(path, text);
                        } else {
                            complete = false;
                        }
                    } else {
                        complete = false;
                    }
                } else {
                    complete = false;
                }
            }
        }
    }
    for name in [".env", ".env.local"] {
        let path = root.join(name);
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.is_file() && meta.len() <= 64 * 1024 {
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        out.insert(path, text);
                    }
                    Err(_) => complete = false,
                }
            } else {
                complete = false
            }
        }
    }
    (out, complete)
}
impl IdeApp {
    fn twig_snapshot(&mut self, i: usize) -> Option<Snapshot> {
        let tab = self.tabs.get(i)?;
        if tab.state.language != Language::Twig {
            return None;
        }
        let path = tab.state.path.as_ref()?;
        let root = self.project_root();
        let mut roots = template_dirs(path, &root);
        let current = self
            .php_index
            .current_for(self.project.as_ref().map(|p| p.root.as_path()));
        let mut php_files: Vec<_> = current
            .as_ref()
            .map(|b| {
                let mut files: Vec<_> = b
                    .index
                    .files()
                    .iter()
                    .filter(|f| !matches!(f.origin, rustphp_index::php::PhpOrigin::Stub(_)))
                    .collect();
                files.sort_by_key(|f| f.origin.clone());
                files
                    .into_iter()
                    .take(2048)
                    .map(|f| f.path.clone())
                    .collect()
            })
            .unwrap_or_default();
        let source: Arc<dyn PhpSource> = current
            .map(|index| {
                let filter = index.plan.filter.clone();
                Arc::new(IndexSource { index, filter }) as Arc<dyn PhpSource>
            })
            .unwrap_or_else(|| Arc::new(MemorySource::new()));
        let source: Arc<dyn PhpSource> = if self.project_safe_mode() {
            Arc::new(rustphp_semantic::php::WithoutMeta(source))
        } else {
            source
        };
        let db = PhpDb::new(source);
        db.set_model_helper_policy(self.php_model_helper_policy());
        for extension in self.php_framework_extensions() {
            db.add_extension(extension)
        }
        let mut template_overlays = BTreeMap::new();
        let (mut configs, config_complete) = read_configs(&root);
        let settings_path = rustphp_project::php::twig::TwigSettings::path(&root);
        let mut twig_settings = rustphp_project::php::twig::TwigSettings::read(&root);
        for tab in &self.tabs {
            let Some(path) = &tab.state.path else {
                continue;
            };
            if path == &settings_path {
                twig_settings = if usize::from(tab.state.doc.len())
                    > rustphp_project::php::twig::MAX_SETTINGS_BYTES
                {
                    Err("Twig settings exceed 64 KiB".into())
                } else {
                    rustphp_project::php::twig::TwigSettings::parse(&tab.state.doc.text())
                };
            }
            if usize::from(tab.state.doc.len()) > 2 * 1024 * 1024 {
                continue;
            }
            if path.starts_with(&root)
                && (path.extension().is_some_and(|e| e == "yaml" || e == "yml")
                    || path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(".env")))
            {
                configs.insert(path.clone(), tab.state.doc.text().to_string());
            }
            match tab.state.language {
                Language::Php => {
                    db.set_overlay(path.clone(), &tab.state.doc.text());
                    if !php_files.contains(path) {
                        php_files.insert(0, path.clone());
                    }
                }
                Language::Twig => {
                    template_overlays.insert(path.clone(), tab.state.doc.text().to_string());
                }
                _ => {}
            }
        }
        php_files.truncate(2048);
        let configs: Vec<_> = configs
            .into_iter()
            .map(|(path, text)| twig::loader::ConfigInput { path, text })
            .collect();
        let mut loader = twig::loader::discover(&twig::loader::LoaderProject {
            root: &root,
            db: &db,
            php_files: &php_files,
            configs: &configs,
            environment: twig_settings
                .as_ref()
                .ok()
                .and_then(|s| s.environment.as_deref()),
            cancellation: None,
        });
        if !config_complete || twig_settings.is_err() {
            loader.mark_incomplete();
        }
        if loader.configured {
            roots = loader.all_roots();
        }
        let (mut templates, template_complete) = read_templates(&roots);
        if !template_complete {
            loader.mark_incomplete();
        }
        templates.extend(template_overlays);
        Some(Snapshot {
            db,
            php_files,
            templates: templates.into_iter().collect(),
            roots,
            loader,
        })
    }
    pub(in crate::app) fn twig_semantic_completion(
        &mut self,
        i: usize,
        text: &str,
        offset: usize,
    ) -> Option<Proposals> {
        let path = self.tabs.get(i)?.state.path.clone()?;
        let snapshot = self.twig_snapshot(i)?;
        let semantic = twig::complete(&snapshot.query(), &path, text, offset);
        let tokens = rustphp_syntax::twig::tokenize(text);
        let template_string = snapshot.loader.configured
            && tokens.iter().any(|t| {
                t.kind == TwigKind::String && t.range.start < offset && offset < t.range.end
            });
        let mut proposals = semantic.map(|semantic| Proposals {
            start: semantic.start,
            items: semantic
                .items
                .into_iter()
                .map(|s| {
                    let insert = if s.callable {
                        format!("{}()", s.name)
                    } else {
                        s.name.clone()
                    };
                    (s.name, insert, s.detail)
                })
                .collect(),
        });
        if !template_string {
            if let Some(builtin) = twig_completions(text, offset, &snapshot.roots) {
                match &mut proposals {
                    Some(p) if p.start == builtin.start => {
                        for item in builtin.items {
                            if !p.items.iter().any(|s| s.0 == item.0) {
                                p.items.push(item)
                            }
                        }
                    }
                    None => proposals = Some(builtin),
                    _ => {}
                }
            }
        }
        proposals
    }
    pub(in crate::app) fn twig_symbol_at(
        &mut self,
        i: usize,
        offset: TextSize,
    ) -> Option<TwigSymbol> {
        let tab = self.tabs.get(i)?;
        if tab.state.language != Language::Twig {
            return None;
        }
        let path = tab.state.path.clone()?;
        let text = tab.state.doc.text().to_string();
        let snapshot = self.twig_snapshot(i)?;
        twig::resolve_at(&snapshot.query(), &path, &text, usize::from(offset))
    }
    pub(in crate::app) fn twig_semantic_navigation(&mut self, i: usize, offset: TextSize) -> bool {
        let symbol = self.twig_symbol_at(i, offset);
        let Some(symbol) = symbol else {
            let Some(snapshot) = self.twig_snapshot(i) else {
                return false;
            };
            if snapshot.loader.configured {
                let text = self.tabs[i].state.doc.text();
                let tokens = rustphp_syntax::twig::tokenize(&text);
                if rustphp_syntax::twig::template_references(&text, &tokens)
                    .iter()
                    .any(|r| {
                        r.range.start <= usize::from(offset) && usize::from(offset) <= r.range.end
                    })
                {
                    return true;
                }
            }
            return false;
        };
        let mut locations = symbol.locations;
        locations.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then(a.range.start().cmp(&b.range.start()))
        });
        locations.dedup();
        match locations.len() {
            0 => false,
            1 => {
                self.navigate_to(&locations[0].path, locations[0].range);
                true
            }
            _ => {
                let rows = locations
                    .iter()
                    .map(|l| {
                        (
                            symbol.name.clone(),
                            format!(
                                "{}:{}",
                                self.display_path(&l.path),
                                self.location_line(&l.path, l.range.start())
                            ),
                        )
                    })
                    .collect();
                self.nav.choices = locations
                    .iter()
                    .map(|l| {
                        let text = self
                            .tabs
                            .iter()
                            .find(|t| t.state.path.as_ref() == Some(&l.path))
                            .map(|t| t.state.doc.text().to_string())
                            .or_else(|| std::fs::read_to_string(&l.path).ok())
                            .unwrap_or_default();
                        let end = usize::from(l.range.start()).min(text.len());
                        let prefix = &text.as_bytes()[..end];
                        let line = prefix.iter().filter(|b| **b == b'\n').count();
                        let col = prefix
                            .iter()
                            .rposition(|b| *b == b'\n')
                            .map_or(end, |n| end - n - 1);
                        navigation::NavChoice::GoLine(l.path.clone(), line, col)
                    })
                    .collect();
                self.choice = Some(ChoicePopup::new(ChoiceKind::Nav, symbol.name, rows));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_php_and_template_dependencies_are_captured_without_shared_db_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let templates = dir.path().join("templates");
        std::fs::create_dir(&templates).unwrap();
        let php = dir.path().join("user.php");
        std::fs::write(
            &php,
            "<?php namespace App; class User {public string $name;}",
        )
        .unwrap();
        let path = templates.join("page.twig");
        let text = "{# @var user \\App\\User #}{{ user. }}";
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&php);
        app.open_file(&path);
        let i = app.active.unwrap();
        let proposals = app
            .twig_semantic_completion(i, text, text.find("user.").unwrap() + 5)
            .unwrap();
        assert!(proposals.items.iter().any(|(n, _, _)| n == "name"));
        assert!(app
            .twig_symbol_at(i, TextSize::new((text.find("user.").unwrap() + 2) as u32))
            .is_some());
        // The query creates a private database even before the project index
        // exists; it must not initialize/mutate the host semantic cache.
        assert!(app.php_index.current().is_none());
        std::fs::write(
            templates.join("macros.twig"),
            "{% macro badge() %}ok{% endmacro %}",
        )
        .unwrap();
        let snapshot = app.twig_snapshot(i).unwrap();
        assert!(snapshot
            .templates
            .iter()
            .any(|(p, _)| p.ends_with("macros.twig")));
    }
}

#[cfg(test)]
mod loader_tests {
    use super::*;
    #[test]
    fn captured_yaml_overlays_update_named_template_completion_and_navigation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("config/packages")).unwrap();
        std::fs::create_dir(root.join("admin")).unwrap();
        std::fs::create_dir(root.join("alternate")).unwrap();
        std::fs::create_dir(root.join("templates")).unwrap();
        let config = root.join("config/packages/twig.yaml");
        std::fs::write(&config, "twig:\n  paths: {admin: Admin}\n").unwrap();
        std::fs::write(root.join("admin/home.twig"), "admin").unwrap();
        std::fs::write(root.join("alternate/home.twig"), "alternate").unwrap();
        let path = root.join("templates/page.twig");
        let text = "{% include '@Admin/ho' %}";
        std::fs::write(&path, text).unwrap();
        let mut settings = Settings::default();
        settings.php_language_server.automatic = false;
        let mut app = IdeApp::new(settings, Some(root.into()));
        app.open_file(&config);
        app.open_file(&path);
        let i = app.active.unwrap();
        let offset = text.find("ho").unwrap() + 2;
        assert!(app
            .twig_semantic_completion(i, text, offset)
            .unwrap()
            .items
            .iter()
            .any(|s| s.0 == "@Admin/home.twig"));
        let configs = app
            .tabs
            .iter()
            .position(|t| t.state.path.as_ref() == Some(&config))
            .unwrap();
        let length = app.tabs[configs].state.doc.len();
        app.tabs[configs].state.apply_text_edits(
            vec![(
                TextRange::new(TextSize::new(0), length),
                "twig:\n  paths: {alternate: Admin}\n".into(),
            )],
            "Change captured Twig paths",
        );
        let snapshot = app.twig_snapshot(i).unwrap();
        assert_eq!(
            snapshot.loader.roots("Admin").unwrap(),
            [root.join("alternate")]
        );
        assert_eq!(
            snapshot
                .loader
                .resolve("@Admin/home.twig", &snapshot.templates)
                .unwrap()
                .0,
            root.join("alternate/home.twig")
        );
        assert!(app
            .twig_semantic_completion(i, text, offset)
            .unwrap()
            .items
            .iter()
            .any(|s| s.0 == "@Admin/home.twig"));
        assert_eq!(
            std::fs::read_to_string(root.join("config/packages/twig.yaml")).unwrap(),
            "twig:\n  paths: {admin: Admin}\n"
        );
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use rustphp_project::php::twig::TwigSettings;
    #[test]
    fn saved_and_unsaved_environment_overrides_select_real_loader_roots_and_invalid_overlay_fails_closed(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for path in ["templates", "dev", "prod", "config/packages"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        std::fs::write(root.join("dev/card.twig"), "dev").unwrap();
        std::fs::write(root.join("prod/card.twig"), "prod").unwrap();
        let host = "{% include '@Area/card.twig' %}";
        let view = root.join("templates/page.twig");
        std::fs::write(&view, host).unwrap();
        std::fs::write(root.join("config/packages/twig.yaml"),"when@dev:\n  twig:\n    paths: {dev: Area}\nwhen@prod:\n  twig:\n    paths: {prod: Area}\n").unwrap();
        let baseline = TwigSettings {
            environment: Some("dev".into()),
            ..Default::default()
        }
        .save_checked(root, None)
        .unwrap();
        let mut settings = Settings::default();
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(root.into()));
        app.open_file(&view);
        let i = app.active.unwrap();
        let snapshot = app.twig_snapshot(i).unwrap();
        assert_eq!(
            snapshot
                .loader
                .resolve("@Area/card.twig", &snapshot.templates)
                .unwrap()
                .0,
            root.join("dev/card.twig")
        );
        let path = TwigSettings::path(root);
        app.open_file(&path);
        let json = app.active.unwrap();
        app.tabs[json].state.doc = rustphp_text::Document::new("{\"environment\":\"prod\"}");
        let snapshot = app.twig_snapshot(i).unwrap();
        assert_eq!(
            snapshot
                .loader
                .resolve("@Area/card.twig", &snapshot.templates)
                .unwrap()
                .0,
            root.join("prod/card.twig")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), baseline);
        app.tabs[json].state.doc = rustphp_text::Document::new("{\"environment\":\"../dev\"}");
        let snapshot = app.twig_snapshot(i).unwrap();
        assert!(snapshot.loader.configured);
        assert!(snapshot
            .loader
            .resolve("@Area/card.twig", &snapshot.templates)
            .is_none());
        assert!(snapshot.loader.all_roots().is_empty());
    }
    #[test]
    fn absent_override_preserves_automatic_captured_app_env_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for path in ["templates", "dev", "config/packages"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        std::fs::write(root.join("dev/card.twig"), "dev").unwrap();
        std::fs::write(root.join(".env"), "APP_ENV=dev\n").unwrap();
        std::fs::write(
            root.join("config/packages/twig.yaml"),
            "when@dev:\n  twig:\n    paths: {dev: Area}\n",
        )
        .unwrap();
        let view = root.join("templates/page.twig");
        std::fs::write(&view, "{% include '@Area/card.twig' %}").unwrap();
        let mut settings = Settings::default();
        settings.php_language_server.automatic = false;
        let mut app = IdeApp::new(settings, Some(root.into()));
        app.open_file(&view);
        let i = app.active.unwrap();
        let snapshot = app.twig_snapshot(i).unwrap();
        assert_eq!(
            snapshot
                .loader
                .resolve("@Area/card.twig", &snapshot.templates)
                .unwrap()
                .0,
            root.join("dev/card.twig")
        );
        assert!(!TwigSettings::path(root).exists());
    }
}
