//! Native Blade PHP providers. Projection databases are request-local; all
//! editor coordinates, diagnostics and edits are translated back to host bytes.
use super::*;
use rustphp_analysis::inspections::Problem;
use rustphp_semantic::php::{blade::Session, Resolved};

pub(in crate::app) fn mapped_problems(session: &Session, problems: Vec<Problem>) -> Vec<Problem> {
    problems
        .into_iter()
        .filter_map(|mut problem| {
            let range = problem.diagnostic.range;
            // Blade inherits renderer data. A name with no local binding has
            // unknown provenance, rather than a proven undefined PHP local.
            if problem.diagnostic.code == rustphp_analysis::php::registry::UNDEFINED_VARIABLE {
                let local = session
                    .db
                    .parse(&session.path)
                    .and_then(|parse| {
                        rustphp_syntax::php::query::significant_token_at(
                            &parse.syntax_node(),
                            range.start(),
                        )
                    })
                    .and_then(|token| {
                        let name = token.text().trim_start_matches('$').to_string();
                        token.parent().and_then(|node| {
                            crate::app::php_navigation_ui::variable_definition(&node, &name)
                        })
                    });
                if local.is_none() {
                    return None;
                }
            }
            if range.is_empty()
                && !session
                    .projection
                    .segments
                    .iter()
                    .any(|s| s.php.start() < range.start() && range.start() < s.php.end())
            {
                return None;
            }
            problem.diagnostic.range = session.projection.host_range(range)?;
            problem.fixes = problem
                .fixes
                .into_iter()
                .filter_map(|mut fix| {
                    if fix.edits.is_empty() {
                        return None;
                    }
                    fix.edits = session.edits(&fix.edits)?;
                    Some(fix)
                })
                .collect();
            Some(problem)
        })
        .collect()
}
impl IdeApp {
    pub(in crate::app) fn blade_session(
        &mut self,
        i: usize,
        cancellation: Option<&rustphp_core::CancellationToken>,
    ) -> Option<Session> {
        let tab = self.tabs.get(i)?;
        if tab.state.language != Language::Blade || tab.state.is_large_file() {
            return None;
        }
        let path = tab.state.path.clone().unwrap_or_else(|| {
            self.project_root()
                .join(format!("untitled-{}.blade.php", tab.view.id.value()))
        });
        let text = tab.state.doc.text();
        let overlays: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| tab.state.language == Language::Php && !tab.state.is_large_file())
            .filter_map(|tab| Some((tab.state.path.clone()?, tab.state.doc.text())))
            .collect();
        let db = self.php_db();
        let extensions = self.php_framework_extensions();
        let custom = rustphp_project::php::blade::BladeSettings::load(&self.project_root())
            .custom_directives;
        self.tabs[i].state.set_blade_directives(custom.clone());
        let mut session = Session::with_directives(
            db.source().clone(),
            &path,
            &text,
            &overlays,
            extensions,
            &custom,
            cancellation,
        )?;
        session.db.set_model_helper_policy(db.model_helper_policy());
        self.livewire_seed_session(i, &mut session, cancellation);
        Some(session)
    }
    fn active_blade(&self) -> Option<usize> {
        self.active
            .filter(|i| self.tabs[*i].state.language == Language::Blade)
    }
    pub(in crate::app) fn blade_php_completion(&mut self, explicit: bool, smart: bool) -> bool {
        let Some(i) = self.active_blade() else {
            return false;
        };
        let caret = self.tabs[i].state.primary().head();
        if self.livewire_completion(i, explicit) {
            return true;
        }
        let Some(session) = self.blade_session(i, None) else {
            return false;
        };
        if session.offset(caret).is_none() {
            return false;
        }
        let options = self.php_completion_options(explicit, false, smart);
        let Some(result) = session.completion(caret, &options) else {
            return true;
        };
        self.web_forget_completion();
        self.import_completion = None;
        self.completion_ui.due = None;
        self.completion_ui.paths = false;
        self.completion = CompletionPopup {
            visible: !result.items.is_empty(),
            items: result.items,
            imports: result.imports,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: result.prefix_start,
            doc_version: self.tabs[i].state.doc.version(),
            caret,
            explicit,
            rect: None,
        };
        self.refresh_completion_order();
        true
    }
    pub(in crate::app) fn blade_php_documentation(&mut self, i: usize, caret: TextSize) -> bool {
        if self.livewire_documentation(i, caret) {
            return true;
        }
        let Some(session) = self.blade_session(i, None) else {
            return false;
        };
        if session.offset(caret).is_none() {
            return false;
        }
        if let Some(doc) = session.documentation(caret) {
            let origin = if doc.origin.is_empty() {
                "PHP".to_string()
            } else {
                doc.origin
            };
            self.show_language_server_documentation(i, caret, &doc.contents, origin);
        } else {
            self.set_status("No documentation found");
        }
        true // A projected PHP miss must never send Blade offsets to PHP LSP.
    }
    pub(in crate::app) fn blade_php_parameter_info(&mut self, explicit: bool) -> bool {
        let Some(i) = self.active_blade() else {
            return false;
        };
        let caret = self.tabs[i].state.primary().head();
        let Some(session) = self.blade_session(i, None) else {
            return false;
        };
        if session.offset(caret).is_none() {
            self.close_parameter_info();
            return false;
        }
        match session.signature(caret) {
            Some((start, mut help)) => {
                let tab = &self.tabs[i];
                self.parameter_info_ui.update_php(
                    tab.state.doc.identity(),
                    start,
                    &mut help,
                    explicit,
                );
                self.param_info = Some(help);
                self.param_info_at = Some((tab.view.id, tab.state.doc.version(), caret));
            }
            None => self.close_parameter_info(),
        }
        true
    }
    pub(in crate::app) fn blade_php_declaration(
        &mut self,
        offset: TextSize,
        type_only: bool,
    ) -> bool {
        let Some(i) = self.active_blade() else {
            return false;
        };
        if self.livewire_navigation(i, offset, type_only) {
            return true;
        }
        let Some(session) = self.blade_session(i, None) else {
            return false;
        };
        let Some(php) = session.offset(offset) else {
            return false;
        };
        let location = if type_only {
            session.type_at(offset).and_then(|ty| {
                ty.without_null()
                    .class_names()
                    .iter()
                    .find_map(|name| session.db.class(name).map(|class| class.location.clone()))
            })
        } else {
            match session.resolve(offset) {
                Some(Resolved::Variable { name, .. }) => session
                    .db
                    .parse(&session.path)
                    .and_then(|parse| {
                        rustphp_syntax::php::query::significant_token_at(&parse.syntax_node(), php)
                    })
                    .and_then(|token| token.parent())
                    .and_then(|node| {
                        crate::app::php_navigation_ui::variable_definition(&node, &name)
                    })
                    .filter(|range| {
                        range.start() <= php && session.projection.host_range(*range).is_some()
                    })
                    .map(|range| rustphp_semantic::php::model::Location {
                        path: session.path.clone(),
                        range,
                    }),
                Some(resolved) => resolved.location(),
                None => session.db.parse(&session.path).and_then(|parse| {
                    let root = parse.syntax_node();
                    let token = rustphp_syntax::php::query::significant_token_at(&root, php)?;
                    (token.kind().token()
                        == Some(rustphp_syntax::php::PhpTokenKind::ConstantEncapsedString))
                    .then(|| {
                        crate::app::php_navigation_ui::string_target(
                            &session.db,
                            &session.path,
                            &root,
                            &token,
                        )
                    })
                    .flatten()
                }),
            }
        }
        .and_then(|location| session.location(location))
        .or_else(|| {
            if type_only {
                return None;
            }
            match session.resolve(offset) {
                Some(Resolved::Variable { name, .. }) => self.livewire_variable_location(i, &name),
                _ => None,
            }
        });
        if let Some(location) = location {
            self.navigate_to(&location.path, location.range);
        } else {
            self.set_status("Cannot find declaration to go to");
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_analysis::inspections::QuickFix;
    use rustphp_semantic::php::MemorySource;
    fn app(host: &str) -> (IdeApp, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("User.php");
        let view = dir.path().join("view.blade.php");
        std::fs::write(&model,"<?php namespace App;class User{/** Display name. */public string $name;/** Greet. */public function greet(int $count):string{return '';}}").unwrap();
        std::fs::write(&view, host).unwrap();
        let mut settings = Settings::default();
        settings.trust_project(dir.path());
        settings.php_language_server.automatic = false;
        settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
        let mut app = IdeApp::new(settings, Some(dir.path().into()));
        app.open_file(&model);
        app.open_file(&view);
        (app, dir)
    }
    fn caret(app: &mut IdeApp, offset: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }
    #[test]
    fn blade_native_completion_and_documentation_use_host_offsets_and_current_php_buffers() {
        let host = "<h1>Title</h1>\n@php $user=new \\App\\User; @endphp\n{{ $user->na }}";
        let (mut app, _dir) = app(host);
        let offset = host.find("na }}").unwrap() + 2;
        caret(&mut app, offset);
        assert!(app.open_php_completion(true, false));
        let selected = app
            .completion
            .items
            .iter()
            .position(|item| item.label == "name")
            .unwrap();
        assert_eq!(usize::from(app.completion.prefix_start), offset - 2);
        assert!(app.completion.imports.iter().all(Option::is_none));
        app.completion.selected = selected;
        app.accept_completion(false);
        let i = app.active.unwrap();
        let text = app.tabs[i].state.doc.text();
        assert_eq!(text, host.replace("->na ", "->name "));
        let at = text.find("->name").unwrap() + 2;
        caret(&mut app, at);
        assert!(app.php_native_documentation());
        assert!(app.quick_doc.is_some());
        let shared = app.php_db();
        assert!(shared
            .text(&app.tabs[i].state.path.clone().unwrap())
            .is_none_or(|text| !text.starts_with("<?php\n")));
    }
    #[test]
    fn mapped_fixes_are_atomic_and_generated_findings_never_reach_the_host() {
        let host = "<p>{{ $value }}</p> {{ $other }}";
        let source = MemorySource::new();
        let view = Session::new(
            Arc::new(source),
            Path::new("/p/view.blade.php"),
            host,
            &[],
            Vec::new(),
            None,
        )
        .unwrap();
        let start = view
            .offset(TextSize::new(host.find("$value").unwrap() as u32))
            .unwrap();
        let valid = TextRange::new(start, start + TextSize::new(6));
        let mut problem = Problem {
            diagnostic: rustphp_core::Diagnostic::warning(valid, "test", "real finding"),
            fixes: vec![
                QuickFix {
                    title: "safe".into(),
                    edits: vec![(valid, "$changed".into())],
                },
                QuickFix {
                    title: "unsafe".into(),
                    edits: vec![
                        (valid, "$changed".into()),
                        (TextRange::empty(TextSize::new(0)), "use Wrong;".into()),
                    ],
                },
            ],
        };
        let mut generated = problem.clone();
        generated.diagnostic.range = TextRange::new(TextSize::new(0), TextSize::new(5));
        let mapped = mapped_problems(&view, vec![problem.clone(), generated]);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].fixes.len(), 1);
        assert_eq!(&host[mapped[0].diagnostic.range], "$value");
        problem.diagnostic.code = rustphp_analysis::php::registry::UNDEFINED_VARIABLE.into();
        assert!(
            mapped_problems(&view, vec![problem]).is_empty(),
            "Renderer inputs have unknown provenance"
        );
    }
    #[test]
    fn native_diagnostics_are_mapped_inside_php_and_keep_project_types() {
        let host = "@php $user=new \\App\\User; @endphp <b>{{ $user->missing() }}</b>";
        let (mut app, _dir) = app(host);
        let i = app.active.unwrap();
        let session = app.blade_session(i, None).unwrap();
        let problems = rustphp_analysis::php::inspect_with(
            &session.db,
            &session.path,
            &rustphp_analysis::php::Options::default(),
        );
        let mapped = mapped_problems(&session, problems);
        assert!(
            mapped
                .iter()
                .any(|problem| host[problem.diagnostic.range].contains("missing")),
            "{mapped:?}"
        );
        assert!(mapped
            .iter()
            .all(|problem| !host[problem.diagnostic.range].contains("<b>")));
    }
    #[test]
    fn navigation_and_parameter_info_use_project_symbols_and_source_ranges() {
        let host = "@php $user=new \\App\\User; @endphp {{ $user->greet(3) }}";
        let (mut app, dir) = app(host);
        let at = host.find("greet(3)").unwrap();
        caret(&mut app, at + 6);
        assert!(app.php_parameter_info(true));
        assert!(app.param_info.as_ref().unwrap().label.contains("count"));
        caret(&mut app, at);
        assert!(app.php_native_declaration(TextSize::new(at as u32)));
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(dir.path().join("User.php").as_path())
        );
    }
}
