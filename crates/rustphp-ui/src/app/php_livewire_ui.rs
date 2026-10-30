//! Fresh source-only Livewire member queries. No retained query cache, shared
//! database mutation, application boot or credential/project execution.
use super::*;
use rustphp_semantic::php::{
    db::{IndexSource, MemorySource, PhpSource},
    laravel::livewire::{self, ComponentContext, LivewireProject, LivewireSymbol},
    PhpDb,
};
struct Snapshot {
    db: PhpDb,
    root: PathBuf,
    files: Vec<PathBuf>,
    context: ComponentContext,
}
impl Snapshot {
    fn project(&self) -> LivewireProject<'_> {
        LivewireProject {
            db: &self.db,
            root: &self.root,
            php_files: &self.files,
            cancellation: None,
        }
    }
}
impl IdeApp {
    fn livewire_snapshot(&mut self, i: usize) -> Option<Snapshot> {
        self.livewire_snapshot_with(i, None)
    }
    fn livewire_snapshot_with(
        &mut self,
        i: usize,
        cancellation: Option<&rustphp_core::CancellationToken>,
    ) -> Option<Snapshot> {
        let tab = self.tabs.get(i)?;
        if tab.state.language != Language::Blade || tab.state.is_large_file() {
            return None;
        }
        let view = tab.state.path.clone()?;
        let root = self.project_root();
        if rustphp_semantic::php::laravel::LaravelSettings::load(&root).enabled == Some(false) {
            return None;
        }
        if !view.starts_with(&root) {
            return None;
        }
        let bundle = self
            .php_index
            .current_for(self.project.as_ref().map(|p| p.root.as_path()));
        let mut files: Vec<_> = bundle
            .as_ref()
            .map(|b| {
                b.index
                    .files()
                    .iter()
                    .filter(|f| {
                        f.path.starts_with(&root)
                            && !matches!(f.origin, rustphp_index::php::PhpOrigin::Stub(_))
                            && !f.path.starts_with(root.join("vendor"))
                    })
                    .map(|f| f.path.clone())
                    .collect()
            })
            .unwrap_or_default();
        let source: Arc<dyn PhpSource> = bundle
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
        let mut overlays = std::collections::BTreeMap::new();
        for tab in &self.tabs {
            if tab.state.language == Language::Php && !tab.state.is_large_file() {
                if let Some(path) = &tab.state.path {
                    if path.starts_with(&root) {
                        overlays.insert(path.clone(), tab.state.doc.text());
                        if !files.contains(path) {
                            files.push(path.clone())
                        }
                    }
                }
            }
        }
        files.sort();
        files.dedup();
        if files.len() > 2048 {
            return None;
        }
        let mut bytes = 0;
        for path in &files {
            if cancellation.is_some_and(|c| c.is_cancelled()) {
                return None;
            }
            let text = overlays
                .remove(path)
                .or_else(|| db.text(path).map(|s| s.to_string()));
            let Some(text) = text else { return None };
            bytes += text.len();
            if text.len() > 2 * 1024 * 1024 || bytes > 16 * 1024 * 1024 {
                return None;
            }
            db.set_overlay(path, &text);
        }
        for name in [
            "config/view.php",
            "config/livewire.php",
            "bootstrap/providers.php",
            "config/app.php",
        ] {
            let path = root.join(name);
            if let Some(text) = db.text(&path) {
                if text.len() > 2 * 1024 * 1024 {
                    return None;
                }
                db.set_overlay(&path, &text);
            }
        }
        db.set_overlay(&view, &self.tabs[i].state.doc.text());
        let context = LivewireProject {
            db: &db,
            root: &root,
            php_files: &files,
            cancellation,
        }
        .component_context(&view)?;
        Some(Snapshot {
            db,
            root,
            files,
            context,
        })
    }
    pub(in crate::app) fn livewire_seed_session(
        &mut self,
        i: usize,
        session: &mut rustphp_semantic::php::blade::Session,
        cancellation: Option<&rustphp_core::CancellationToken>,
    ) {
        if let Some(snapshot) = self.livewire_snapshot_with(i, cancellation) {
            for path in &snapshot.files {
                if path != &session.path {
                    if let Some(text) = snapshot.db.text(path) {
                        session.db.set_overlay(path, &text);
                    }
                }
            }
            session.seed_context(&snapshot.context.bindings());
            session
                .db
                .add_extension(livewire::computed_extension(&snapshot.context));
        }
    }
    pub(in crate::app) fn livewire_completion(&mut self, i: usize, explicit: bool) -> bool {
        let text = self.tabs[i].state.doc.text();
        let caret = self.tabs[i].state.primary().head();
        if livewire::queries_context(&text, usize::from(caret)).is_none() {
            return false;
        }
        let Some(snapshot) = self.livewire_snapshot(i) else {
            return false;
        };
        let Some(result) = livewire::complete(
            &snapshot.project(),
            &snapshot.context,
            &text,
            usize::from(caret),
        ) else {
            return false;
        };
        let items = result
            .items
            .into_iter()
            .map(|s| CompletionItem {
                label: s.name.clone().into(),
                kind: if s.callable {
                    CompletionKind::Method
                } else {
                    CompletionKind::Property
                },
                detail: s.detail,
                insert: s.name,
                caret_offset: None,
                priority: 0,
            })
            .collect::<Vec<_>>();
        self.web_forget_completion();
        self.import_completion = None;
        self.completion_ui.due = None;
        self.completion_ui.paths = false;
        self.completion = CompletionPopup {
            visible: !items.is_empty(),
            imports: vec![None; items.len()],
            items,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: result.start,
            doc_version: self.tabs[i].state.doc.version(),
            caret,
            explicit,
            rect: None,
        };
        self.refresh_completion_order();
        true
    }
    fn livewire_symbol(
        &mut self,
        i: usize,
        offset: TextSize,
    ) -> Option<(LivewireSymbol, Snapshot)> {
        let text = self.tabs.get(i)?.state.doc.text();
        let snapshot = self.livewire_snapshot(i)?;
        let symbol = livewire::resolve_at(
            &snapshot.project(),
            &snapshot.context,
            &text,
            usize::from(offset),
        )
        .or_else(|| livewire::this_symbol_at(&snapshot.context, &text, usize::from(offset)))?;
        Some((symbol, snapshot))
    }
    pub(in crate::app) fn livewire_symbol_at(
        &mut self,
        i: usize,
        offset: TextSize,
    ) -> Option<LivewireSymbol> {
        self.livewire_symbol(i, offset).map(|(symbol, _)| symbol)
    }
    pub(in crate::app) fn livewire_documentation(&mut self, i: usize, offset: TextSize) -> bool {
        let Some((symbol, _)) = self.livewire_symbol(i, offset) else {
            return false;
        };
        let contents = if symbol.documentation.is_empty() {
            symbol.detail
        } else {
            format!("{}\n\n{}", symbol.detail, symbol.documentation)
        };
        self.show_language_server_documentation(i, offset, &contents, "Livewire".into());
        true
    }
    fn livewire_location_current(
        &self,
        snapshot: &Snapshot,
        location: &rustphp_semantic::php::model::Location,
    ) -> bool {
        let Some(captured) = snapshot.db.text(&location.path) else {
            return false;
        };
        let current = self
            .tabs
            .iter()
            .find(|t| t.state.path.as_ref() == Some(&location.path))
            .map(|t| t.state.doc.text())
            .or_else(|| std::fs::read_to_string(&location.path).ok());
        current.as_deref() == Some(captured.as_ref())
    }
    pub(in crate::app) fn livewire_navigation(
        &mut self,
        i: usize,
        offset: TextSize,
        type_only: bool,
    ) -> bool {
        let Some((symbol, snapshot)) = self.livewire_symbol(i, offset) else {
            return false;
        };
        let location = if type_only {
            symbol
                .ty
                .without_null()
                .class_names()
                .iter()
                .find_map(|n| snapshot.db.class(n).map(|c| c.location.clone()))
        } else {
            Some(symbol.location)
        };
        if let Some(location) = location.filter(|l| self.livewire_location_current(&snapshot, l)) {
            self.navigate_to(&location.path, location.range);
        }
        true
    }
    pub(in crate::app) fn livewire_variable_location(
        &mut self,
        i: usize,
        name: &str,
    ) -> Option<rustphp_semantic::php::model::Location> {
        let snapshot = self.livewire_snapshot(i)?;
        let location = snapshot.context.variable(name)?.location.clone();
        self.livewire_location_current(&snapshot, &location)
            .then_some(location)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn application(host: &str) -> (IdeApp, tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let component = dir.path().join("app/Livewire/Counter.php");
        let view = dir
            .path()
            .join("resources/views/livewire/counter.blade.php");
        std::fs::create_dir_all(component.parent().unwrap()).unwrap();
        std::fs::create_dir_all(view.parent().unwrap()).unwrap();
        std::fs::write(&component,"<?php namespace App\\Livewire;class Counter extends \\Livewire\\Component{public string $title;public function save():void{}}").unwrap();
        std::fs::write(&view, host).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&component);
        app.open_file(&view);
        (app, dir, component, view)
    }
    #[test]
    fn captured_navigation_baseline_rejects_changed_source() {
        let (mut app, _dir, component, _view) = application(r#"<button wire:click="save">"#);
        let i = app.active.unwrap();
        let snapshot = app.livewire_snapshot(i).unwrap();
        let location = snapshot.context.actions["save"].location.clone();
        assert!(app.livewire_location_current(&snapshot, &location));
        let php = app
            .tabs
            .iter()
            .position(|t| t.state.path.as_ref() == Some(&component))
            .unwrap();
        let old = app.tabs[php].state.doc.text();
        app.tabs[php].state.doc = rustphp_text::Document::new(&format!("{old}\n// changed"));
        assert!(!app.livewire_location_current(&snapshot, &location));
    }
    #[test]
    fn fresh_context_seeds_only_private_projection() {
        let (mut app, _dir, component, view) = application("{{ $title }}");
        let i = app.active.unwrap();
        let session = app.blade_session(i, None).unwrap();
        assert!(session.projection.text.contains("@var string $title"));
        let snapshot = app.livewire_snapshot(i).unwrap();
        assert!(!snapshot.db.text(&component).unwrap().contains("@var"));
        assert_eq!(snapshot.db.text(&view).unwrap().as_ref(), "{{ $title }}");
        assert!(session
            .projection
            .host_range(TextRange::new(TextSize::new(6), TextSize::new(10)))
            .is_none());
    }
}
