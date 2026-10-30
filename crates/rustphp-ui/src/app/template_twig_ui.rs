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
}
impl Snapshot {
    fn query(&self) -> TwigProject<'_> {
        TwigProject {
            db: &self.db,
            php_files: &self.php_files,
            templates: &self.templates,
            roots: &self.roots,
            cancellation: None,
        }
    }
}
fn read_templates(roots: &[PathBuf]) -> BTreeMap<PathBuf, String> {
    let mut files = BTreeMap::new();
    let mut queue: Vec<_> = roots.iter().cloned().map(|p| (p, 0)).collect();
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    while let Some((dir, depth)) = queue.pop() {
        if depth > 24 || seen.len() >= 1024 || files.len() >= 512 || bytes >= 8 * 1024 * 1024 {
            break;
        }
        if !seen.insert(dir.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.take(2048).flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    queue.push((path, depth + 1));
                }
            } else if path.extension().is_some_and(|e| e == "twig") && files.len() < 512 {
                let Ok(meta) = entry.metadata() else { continue };
                if meta.len() > 2 * 1024 * 1024 || bytes + meta.len() as usize > 8 * 1024 * 1024 {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&path) {
                    bytes += text.len();
                    files.insert(path, text);
                }
            }
        }
    }
    files
}
impl IdeApp {
    fn twig_snapshot(&mut self, i: usize) -> Option<Snapshot> {
        let tab = self.tabs.get(i)?;
        if tab.state.language != Language::Twig {
            return None;
        }
        let path = tab.state.path.as_ref()?;
        let roots = template_dirs(path, &self.project_root());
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
        for extension in self.php_framework_extensions() {
            db.add_extension(extension)
        }
        let mut templates = read_templates(&roots);
        for tab in &self.tabs {
            let Some(path) = &tab.state.path else {
                continue;
            };
            if usize::from(tab.state.doc.len()) > 2 * 1024 * 1024 {
                continue;
            }
            match tab.state.language {
                Language::Php => {
                    db.set_overlay(path.clone(), &tab.state.doc.text());
                    if !php_files.contains(path) {
                        php_files.insert(0, path.clone());
                    }
                }
                Language::Twig => {
                    templates.insert(path.clone(), tab.state.doc.text().to_string());
                }
                _ => {}
            }
        }
        php_files.truncate(2048);
        Some(Snapshot {
            db,
            php_files,
            templates: templates.into_iter().collect(),
            roots,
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
        let semantic = twig::complete(&snapshot.query(), &path, text, offset)?;
        Some(Proposals {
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
        })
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
        let Some(symbol) = self.twig_symbol_at(i, offset) else {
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
