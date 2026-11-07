//! PHP language-server profile and LSP feature wiring: response mapping on
//! shared documents, a scripted stdio peer (run with the `php` CLI), and an
//! opt-in run against a real Intelephense install.
use super::*;
use rustphp_settings::php_language_server::Engine;
use std::time::{Duration, Instant};

const FIXTURE: &str = "<?php\n\nclass Greeter {\n    public function greet(string $name): string { return $name; }\n}\n$g = new Gre\n";

fn php_app(source: &str) -> (tempfile::TempDir, IdeApp, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("index.php");
    std::fs::write(&path, source).unwrap();
    let mut settings = Settings::default();
    settings.trust_project(directory.path());
    // Unit fixtures never start a server on their own.
    settings.php_language_server.automatic = false;
    let mut app = IdeApp::new(settings, Some(directory.path().into()));
    app.open_file(&path);
    (directory, app, path)
}
fn pending(kind: Kind, snapshot: &Snapshot) -> Pending {
    Pending {
        kind,
        snapshot: snapshot.clone(),
        fallback: None,
    }
}
fn range(line: u32, start: u32, end: u32) -> Value {
    json!({"start":{"line":line,"character":start},"end":{"line":line,"character":end}})
}

#[test]
fn php_documents_use_the_php_profile_chosen_in_settings() {
    let (_directory, mut app, path) = php_app(FIXTURE);
    let snapshot = app
        .web_snapshot()
        .expect("PHP document is a language-server document");
    let key = app.web_key(&snapshot).unwrap();
    assert_eq!(key.1, "php");
    assert!(app.web_enabled("php"));
    let spec = app.web_spec("php").unwrap();
    // Any option change restarts the server with the new initialization.
    app.settings.php_language_server.language_level = "8.1".into();
    assert_ne!(app.web_spec("php").unwrap(), spec);
    assert_eq!(
        app.web_configuration("php")["intelephense"]["environment"]["phpVersion"],
        "8.1.0"
    );
    for engine in [Engine::Native, Engine::Off] {
        app.settings.php_language_server.engine = engine;
        assert!(!app.web_enabled("php") && app.web_spec("php").is_none());
        assert!(app.ensure_web_server(&snapshot).is_err());
    }
    app.settings.php_language_server.file_associations = vec!["*.inc".into()];
    assert_eq!(
        app.web_language(Path::new("config.inc")),
        Some(("php", "php"))
    );
    assert_eq!(app.web_language(&path), Some(("php", "php")));
    assert!(app.web_language(Path::new("notes.txt")).is_none());
}

#[test]
fn native_php_alt_enter_does_not_request_an_external_language_server() {
    let (_directory, mut app, _path) = php_app("<?php\nclass Box {}\n");
    // Default Intelephense + native inspections/code insight: Alt+Enter and
    // Rename stay native; the server is never consulted for them.
    app.settings.php_language_server.engine = Engine::Intelephense;
    assert!(!app.web_actions());
    assert!(app.php_native_nav_tab().is_some());
    app.settings.php_language_server.engine = Engine::Native;
    assert!(!app.web_actions());
    app.open_intentions();
    assert!(!app
        .status
        .as_ref()
        .is_some_and(|(message, _)| { message.contains("Choose Intelephense or Phpactor") }));
}

#[test]
fn language_server_results_reach_editor_surfaces() {
    let (directory, mut app, path) = php_app(FIXTURE);
    let key: Key = (directory.path().into(), "php".into());
    let index = app.active.unwrap();
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(TextSize::new(
            (FIXTURE.len() - 1) as u32,
        ))]);
    let snapshot = app.web_snapshot().unwrap();
    let uri = file_uri(&path).unwrap();

    // Completion: the popup shows the item; accepting applies the main edit
    // and the `use` auto-import additionalTextEdits as one undoable change.
    app.web_result(
        &key,
        pending(Kind::Completion, &snapshot),
        &json!({"items":[{"label":"Greeter","kind":7,"detail":"App\\Model\\Greeter","textEdit":{"range":range(5,9,12),"newText":"Greeter"},"additionalTextEdits":[{"range":range(1,0,0),"newText":"use App\\Model\\Greeter;\n"}]}]}),
    );
    assert_eq!(app.completion.items[0].label.as_str(), "Greeter");
    assert_eq!(app.completion.items[0].kind, CompletionKind::Class);
    assert_eq!(
        usize::from(app.completion.prefix_start),
        FIXTURE.len() - 4,
        "prefix starts at the identifier"
    );
    assert!(app.accept_web_completion());
    let text = app.tabs[index].state.doc.text();
    assert!(text.starts_with("<?php\nuse App\\Model\\Greeter;\n\nclass Greeter"));
    assert!(text.ends_with("$g = new Greeter\n"));
    assert!(app.tabs[index].state.undo());
    assert_eq!(app.tabs[index].state.doc.text(), FIXTURE);

    let snapshot = app.web_snapshot().unwrap();
    // Hover → Quick Documentation, signature help → Parameter Info.
    app.web_result(
        &key,
        pending(Kind::Hover, &snapshot),
        &json!({"contents":{"kind":"markdown","value":"```php\n<?php\nclass Greeter { }\n```\nGreets people."}}),
    );
    let doc = app.quick_doc.as_ref().expect("quick documentation");
    assert_eq!(doc.signature, "class Greeter { }");
    assert_eq!(doc.docstring.as_deref(), Some("Greets people."));
    app.web_result(
        &key,
        pending(Kind::SignatureHelp, &snapshot),
        &json!({"signatures":[{"label":"greet(string $name): string","parameters":[{"label":"string $name"}],"documentation":"Says hello."}],"activeParameter":0}),
    );
    let help = app.param_info.as_ref().expect("parameter info");
    assert_eq!(
        &help.label[help.params[0].0..help.params[0].1],
        "string $name"
    );
    assert_eq!(help.active, Some(0));
    assert_eq!(help.docstring.as_deref(), Some("Says hello."));

    // References → Find tool window.
    app.web_result(
        &key,
        pending(Kind::References, &snapshot),
        &json!([{"uri":uri,"range":range(2,6,13)},{"uri":uri,"range":range(5,9,12)},{"uri":"file:///outside/x.php","range":range(0,0,1)}]),
    );
    assert_eq!(app.usages.len(), 2, "out-of-project locations are dropped");
    assert_eq!(app.usages[0].line, 2);
    assert_eq!(app.usages[0].line_text, "class Greeter {");
    assert_eq!(app.bottom, Some(BottomTool::Find));

    // Document symbols → Structure; folding ranges → fold regions;
    // inlay hints → editor hints.
    app.web_result(
        &key,
        pending(Kind::DocumentSymbols, &snapshot),
        &json!([{"name":"Greeter","kind":5,"range":range(2,0,15),"selectionRange":range(2,6,13),"children":[{"name":"greet","kind":6,"range":range(3,4,65),"selectionRange":range(3,20,25)}]}]),
    );
    let structure = app.tabs[index].state.structure();
    assert_eq!(
        structure
            .iter()
            .map(|item| (item.name.as_str(), item.depth, item.line))
            .collect::<Vec<_>>(),
        vec![("Greeter", 0, 2), ("greet", 1, 3)]
    );
    assert_eq!(
        &FIXTURE[structure[1].name_range], "greet",
        "selection range is the name"
    );
    app.web_result(
        &key,
        pending(Kind::FoldingRange, &snapshot),
        &json!([{"startLine":2,"endLine":4},{"startLine":3,"endLine":3}]),
    );
    // PHP folds come from the native folder; a server's ranges never replace them.
    let folds = app.tabs[index].state.fold_regions().to_vec();
    assert_eq!(folds.len(), 1);
    assert_eq!((folds[0].first_line, folds[0].last_line), (2, 3));
    app.web_result(
        &key,
        pending(Kind::InlayHints, &snapshot),
        &json!([{"position":{"line":3,"character":39},"label":[{"value":": string"}],"kind":1}]),
    );
    let hints = &app.tabs[index].state.inlay_hints;
    assert_eq!(hints.len(), 1);
    assert_eq!(
        usize::from(hints[0].offset),
        FIXTURE.find("): string").unwrap() + 1
    );

    // Call hierarchy (second step: the calls of the prepared item).
    app.web_result(
        &key,
        Pending {
            kind: Kind::CallHierarchyCalls(true),
            snapshot: snapshot.clone(),
            fallback: Some(json!({"name":"Greeter","kind":5,"uri":uri,"range":range(2,0,15),"selectionRange":range(2,6,13)})),
        },
        &json!([{"from":{"name":"greet","kind":6,"uri":uri,"range":range(3,4,65),"selectionRange":range(3,20,25)},"fromRanges":[]}]),
    );
    assert_eq!(app.bottom, Some(BottomTool::Hierarchy));
    assert_eq!(app.hierarchy_panel.roots[0].name, "Greeter");
    assert_eq!(app.hierarchy_panel.roots[0].children[0].name, "greet");

    // Code actions → Alt+Enter popup; choosing one applies its edit.
    app.web_result(
        &key,
        pending(Kind::Actions, &snapshot),
        &json!([{"title":"Add PHPDoc","kind":"refactor","edit":{"changes":{uri.clone():[{"range":range(2,0,0),"newText":"/** Greets. */\n"}]}}},{"title":"Disabled","disabled":{"reason":"no"}}]),
    );
    let (fixes, _) = app.intentions.as_ref().expect("intention popup");
    let titles = fixes
        .iter()
        .map(|fix| fix.title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(titles[0], "Add PHPDoc");
    assert!(titles.contains(&"Disable intention: Add PHPDoc"));
    assert!(
        !titles.contains(&"Disabled"),
        "disabled actions are not offered"
    );
    app.apply_intention(0);
    assert!(app.tabs[index]
        .state
        .doc
        .text()
        .contains("/** Greets. */\nclass Greeter"));

    // Answers for an older document version never apply.
    app.web_result(
        &key,
        pending(Kind::InlayHints, &snapshot),
        &json!([{"position":{"line":0,"character":0},"label":"stale","kind":2}]),
    );
    assert!(app.tabs[index]
        .state
        .inlay_hints
        .iter()
        .all(|hint| hint.label != "stale"));
}

#[test]
fn versioned_edits_of_files_the_server_never_opened_are_reviewed_against_disk() {
    let (directory, mut app, _) = php_app(FIXTURE);
    let other = directory.path().join("Other.php");
    std::fs::write(&other, "<?php\nfunction greet() {}\n").unwrap();
    let snapshot = app.web_snapshot().unwrap();
    // Phpactor versions every document of a rename, including unopened ones.
    let edit = json!({"documentChanges":[{"textDocument":{"uri":file_uri(&other).unwrap(),"version":0},"edits":[{"range":range(1,9,14),"newText":"welcome"}]}]});
    let plan = app.web_plan(&snapshot, &edit, "Rename").unwrap();
    app.web_languages.plan = Some(plan);
    app.web_apply_plan();
    let renamed = app
        .tabs
        .iter()
        .find(|tab| tab.state.path.as_ref() == Some(&other))
        .map(|tab| tab.state.doc.text())
        .unwrap_or_else(|| std::fs::read_to_string(&other).unwrap());
    assert_eq!(renamed, "<?php\nfunction welcome() {}\n");
}

#[test]
fn server_capabilities_gate_requests() {
    let capabilities = json!({"hoverProvider":true,"renameProvider":false,"semanticTokensProvider":{"legend":{},"full":false},"callHierarchyProvider":{}});
    assert!(supports(&capabilities, Kind::Hover));
    assert!(!supports(&capabilities, Kind::Rename));
    assert!(!supports(&capabilities, Kind::SemanticTokens));
    assert!(!supports(&capabilities, Kind::InlayHints));
    assert!(supports(&capabilities, Kind::PrepareCallHierarchy(true)));
    assert!(supports(&capabilities, Kind::CallHierarchyCalls(true)));
    assert!(!caret_bound(Kind::DocumentSymbols) && caret_bound(Kind::SignatureHelp));
}

/// Drives the production poll loop until `ready`, with a deadline.
struct Owned {
    app: IdeApp,
    context: egui::Context,
    _directory: tempfile::TempDir,
}
impl Drop for Owned {
    fn drop(&mut self) {
        self.app.stop_web_languages();
        while self.app.web_languages.is_running() {
            self.app.poll_web_languages(&self.context);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Owned {
    fn until(&mut self, seconds: u64, description: &str, ready: impl Fn(&mut IdeApp) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            self.app.poll_web_languages(&self.context);
            if ready(&mut self.app) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "language server did not produce {description}; messages={:?}",
                self.app.web_languages.messages
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn caret(&mut self, offset: usize) {
        let index = self.app.active.unwrap();
        self.app.tabs[index]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }
}

#[cfg(unix)]
#[test]
fn scripted_stdio_server_drives_php_features_end_to_end() {
    use std::os::unix::fs::PermissionsExt;
    if which::which("php").is_err() {
        eprintln!("php CLI not installed; skipping the scripted language-server peer");
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let server = directory.path().join("fake-intelephense");
    std::fs::write(
        &server,
        format!(
            "#!/usr/bin/env php\n{}",
            include_str!("../../../tests/fixtures/php-lsp/fake-language-server.php")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let project = directory.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let path = project.join("index.php");
    std::fs::write(&path, FIXTURE).unwrap();
    let mut settings = Settings::default();
    settings.trust_project(&project);
    let php = &mut settings.php_language_server;
    // These tests exercise the server's diagnostics, not the native ones.
    php.native_inspections = false;
    php.intelephense_path = server.display().to_string();
    let storage = directory.path().join("storage").display().to_string();
    php.initialization = json!({"storagePath": storage, "globalStoragePath": storage});
    let mut app = IdeApp::new(settings, Some(project.clone()));
    app.open_file(&path);
    let index = app.active.unwrap();
    let mut owned = Owned {
        app,
        context: egui::Context::default(),
        _directory: directory,
    };
    owned.until(
        20,
        "automatic start, open document and versioned diagnostics",
        |app| {
            app.tabs[index]
                .state
                .diagnostics()
                .iter()
                .any(|row| row.code == "php:P1009" && row.severity == rustphp_core::Severity::Error)
        },
    );
    owned.until(
        20,
        "outline, folding, semantic tokens and inlay hints",
        |app| {
            let state = &mut app.tabs[index].state;
            state
                .structure()
                .iter()
                .any(|item| item.name == "greet" && item.depth == 1)
                && state.fold_regions().iter().any(|fold| fold.first_line == 2)
                && !state.inlay_hints.is_empty()
                && state.highlight_spans().iter().any(|span| {
                    span.tag == rustphp_highlight::HighlightTag::ClassDefinition
                        && &FIXTURE[span.range] == "Greeter"
                })
        },
    );
    owned.caret(FIXTURE.len() - 1);
    assert!(owned.app.web_completion(true));
    owned.until(10, "class completion", |app| {
        app.completion.visible
            && app
                .completion
                .items
                .iter()
                .any(|item| item.label == "Greeter")
    });
    assert!(owned.app.accept_web_completion());
    let text = owned.app.tabs[index].state.doc.text();
    assert!(text.contains("use App\\Model\\Greeter;\n") && text.ends_with("new Greeter\n"));
    assert!(owned.app.tabs[index].state.undo());
    owned.caret(FIXTURE.find("Greeter").unwrap() + 2);
    assert!(owned.app.web_hover());
    owned.until(10, "Quick Documentation", |app| {
        app.quick_doc
            .as_ref()
            .is_some_and(|doc| doc.signature == "class Greeter { }")
    });
    assert!(owned.app.web_signature_help(true));
    owned.until(10, "Parameter Info", |app| app.param_info.is_some());
    assert!(owned.app.web_references());
    owned.until(10, "Find Usages results", |app| app.usages.len() == 2);
    assert!(owned.app.web_hierarchy(HierarchyKind::Callers));
    owned.until(10, "call hierarchy", |app| {
        app.hierarchy_panel
            .roots
            .first()
            .is_some_and(|root| root.children.len() == 1)
    });
    owned.app.everywhere.open(EverywhereTab::Classes);
    owned.app.everywhere.query = "Gree".into();
    owned.until(10, "Go to Class symbols", |app| {
        app.everywhere.language_server_symbol_names() == ["Greeter"]
    });
    owned.app.everywhere.visible = false;
    assert!(owned.app.web_actions());
    owned.until(10, "Alt+Enter code actions", |app| app.intentions.is_some());
    owned.app.apply_intention(0);
    assert!(owned.app.tabs[index]
        .state
        .doc
        .text()
        .contains("/** Greets. */\nclass Greeter"));

    // A command-style action asks the client to review workspace/applyEdit.
    // The response must not silently change the editor before approval, and
    // the peer must receive an affirmative reply only after it is applied.
    assert!(owned.app.web_actions());
    owned.until(10, "command code action", |app| {
        app.intentions.as_ref().is_some_and(|(fixes, _)| {
            fixes
                .iter()
                .any(|fix| fix.title == "Insert reviewed marker")
        })
    });
    let choice = owned
        .app
        .intentions
        .as_ref()
        .unwrap()
        .0
        .iter()
        .position(|fix| fix.title == "Insert reviewed marker")
        .unwrap();
    owned.app.apply_intention(choice);
    owned.until(10, "reviewed workspace/applyEdit plan", |app| {
        app.web_languages
            .plan
            .as_ref()
            .is_some_and(|plan| plan.changes.len() == 1 && plan.title == "Language-server edit")
    });
    assert!(!owned.app.tabs[index]
        .state
        .doc
        .text()
        .contains("// applied by LSP"));
    owned.app.web_apply_plan();
    owned.until(10, "applyEdit acknowledged by the peer", |app| {
        app.web_languages
            .messages
            .iter()
            .any(|message| message == "applyEdit acknowledged")
    });
    assert!(owned.app.tabs[index]
        .state
        .doc
        .text()
        .contains("// applied by LSP\n"));
    owned.app.stop_web_languages();
    owned.until(10, "server retirement", |app| {
        !app.web_languages.is_running()
    });
}

/// `RUSTPHP_REQUIRE_PHP_LSP=1 RUSTPHP_PHP_LSP_NODE=/usr/bin/node
/// RUSTPHP_PHP_LSP_INTELEPHENSE=<prefix>/node_modules/intelephense/lib/intelephense.js
/// cargo test -p rustphp-ui real_intelephense -- --ignored`
#[test]
#[ignore = "requires an installed Intelephense (RUSTPHP_PHP_LSP_INTELEPHENSE) and Node.js"]
fn real_intelephense_completion_auto_import_diagnostics_definition_and_rename() {
    assert_eq!(std::env::var("RUSTPHP_REQUIRE_PHP_LSP").as_deref(), Ok("1"));
    let absolute = |name: &str| {
        let path = PathBuf::from(std::env::var_os(name).expect(name));
        assert!(
            path.is_absolute() && path.is_file(),
            "{name} must name a file"
        );
        path
    };
    let node = absolute("RUSTPHP_PHP_LSP_NODE");
    let entry = absolute("RUSTPHP_PHP_LSP_INTELEPHENSE");
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("project");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/php-lsp/project");
    for relative in ["src/index.php", "src/Model/User.php"] {
        let target = project.join(relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(relative), &target).unwrap();
    }
    let index_path = project.join("src/index.php");
    let user_path = project.join("src/Model/User.php");
    let mut settings = Settings::default();
    settings.trust_project(&project);
    let php = &mut settings.php_language_server;
    // These tests exercise the server's diagnostics, not the native ones.
    php.native_inspections = false;
    php.intelephense_path = entry.display().to_string();
    php.node = node.display().to_string();
    let storage = directory.path().join("storage").display().to_string();
    php.initialization = json!({"storagePath": storage, "globalStoragePath": storage});
    let mut app = IdeApp::new(settings, Some(project.clone()));
    app.open_file(&index_path);
    let index = app.active.unwrap();
    let mut owned = Owned {
        app,
        context: egui::Context::default(),
        _directory: directory,
    };
    owned.until(
        90,
        "Intelephense diagnostic for the unknown function",
        |app| {
            app.tabs[index].state.diagnostics().iter().any(|row| {
                row.code.starts_with("php:") && row.message.contains("undefined_function_xyz")
            })
        },
    );
    // Go to Declaration on `greet` opens the class file at the method.
    let source = owned.app.tabs[index].state.doc.text();
    owned.caret(source.find("greet(").unwrap() + 2);
    let snapshot = owned.app.web_snapshot().unwrap();
    assert!(owned.app.web_navigation(snapshot.caret));
    owned.until(30, "definition in User.php", |app| {
        app.active
            .and_then(|active| app.tabs[active].state.path.clone())
            .is_some_and(|path| path == user_path)
    });
    // The class file's outline reaches the Structure view.
    let user = owned.app.active.unwrap();
    owned.until(30, "User.php outline", |app| {
        let names = app.tabs[user]
            .state
            .structure()
            .into_iter()
            .map(|item| (item.name, item.depth))
            .collect::<Vec<_>>();
        names.iter().any(|(name, _)| name == "User")
            && names
                .iter()
                .any(|(name, depth)| name == "greet" && *depth > 0)
    });
    let index = owned
        .app
        .tabs
        .iter()
        .position(|tab| tab.state.path.as_ref() == Some(&index_path))
        .unwrap();
    owned.app.active = Some(index);
    // Hover → Quick Documentation, signature help → Parameter Info,
    // references → Find Usages, workspace symbols → Go to Class.
    owned.caret(source.find("greet(").unwrap() + 2);
    assert!(owned.app.web_hover());
    owned.until(30, "Quick Documentation for greet", |app| {
        app.quick_doc
            .as_ref()
            .is_some_and(|doc| doc.signature.contains("function greet"))
    });
    owned.caret(source.find("'Hello'").unwrap() + 1);
    assert!(owned.app.web_signature_help(true));
    owned.until(30, "Parameter Info for greet", |app| {
        app.param_info
            .as_ref()
            .is_some_and(|help| help.label.contains("$greeting"))
    });
    owned.caret(source.find("greet(").unwrap() + 2);
    assert!(owned.app.web_references());
    owned.until(30, "usages of greet in both files", |app| {
        app.usages.iter().any(|usage| usage.path == user_path)
            && app.usages.iter().any(|usage| usage.path == index_path)
    });
    owned.app.everywhere.open(EverywhereTab::Classes);
    owned.app.everywhere.query = "User".into();
    owned.until(30, "Go to Class result", |app| {
        app.everywhere
            .language_server_symbol_names()
            .iter()
            .any(|name| name == "User")
    });
    owned.app.everywhere.visible = false;
    // Rename from the usage: a reviewed plan edits both files.
    let index = owned
        .app
        .tabs
        .iter()
        .position(|tab| tab.state.path.as_ref() == Some(&index_path))
        .unwrap();
    owned.app.active = Some(index);
    owned.caret(source.find("greet(").unwrap() + 2);
    owned.app.web_languages.rename = "welcome".into();
    // Rename is an Intelephense premium feature: without a licence key the
    // server does not advertise it and the request is refused up front.
    let premium = owned.app.web_languages.servers.values().any(|server| {
        server.capabilities["renameProvider"].as_bool() == Some(true)
            || server.capabilities["renameProvider"].is_object()
    });
    assert!(owned.app.web_request(Kind::Rename));
    if premium {
        owned.until(30, "rename plan for both files", |app| {
            app.web_languages
                .plan
                .as_ref()
                .is_some_and(|plan| plan.changes.len() == 2)
        });
        owned.app.web_apply_plan();
        assert!(owned.app.tabs[index]
            .state
            .doc
            .text()
            .contains("$user->welcome('Hello')"));
    } else {
        owned.until(10, "rename refused without the premium capability", |app| {
            app.web_languages
                .messages
                .iter()
                .any(|message| message == "php does not support textDocument/rename")
        });
        eprintln!(
            "Intelephense without a licence key: rename is premium-only (refused, as advertised)"
        );
    }
    // Completion with auto-import: a class from another namespace.
    let end = owned.app.tabs[index].state.doc.len();
    owned.app.tabs[index].state.apply_text_edits(
        vec![(TextRange::empty(end), "$other = new Use".into())],
        "type",
    );
    owned.caret(usize::from(owned.app.tabs[index].state.doc.len()));
    owned.until(30, "completion with use auto-import", |app| {
        if app
            .web_languages
            .completion
            .as_ref()
            .is_some_and(|completion| {
                completion.items.iter().any(|item| {
                    item["label"] == "User"
                        && (item.get("additionalTextEdits").is_some() || item.get("data").is_some())
                })
            })
        {
            return true;
        }
        if app.web_languages.waiting.is_empty()
            && app
                .web_languages
                .servers
                .values()
                .all(|server| server.pending.is_empty())
        {
            app.web_completion(true);
        }
        false
    });
    let position = owned
        .app
        .web_languages
        .completion
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|item| item["label"] == "User")
        .unwrap();
    owned.app.completion.selected = position;
    assert!(owned.app.accept_web_completion());
    owned.until(30, "auto-import edit", |app| {
        let text = app.tabs[index].state.doc.text();
        text.contains("use App\\Model\\User;") && text.contains("new User")
    });
}

/// `RUSTPHP_REQUIRE_PHP_LSP=1 RUSTPHP_PHP_LSP_PHPACTOR=<dir>/phpactor.phar
/// cargo test -p rustphp-ui real_phpactor -- --ignored` (a `.phar` runs on `php`
/// from PATH; an installed `phpactor` executable works too).
#[test]
#[ignore = "requires an installed Phpactor (RUSTPHP_PHP_LSP_PHPACTOR)"]
fn real_phpactor_diagnostics_definition_references_completion_actions_and_rename() {
    assert_eq!(std::env::var("RUSTPHP_REQUIRE_PHP_LSP").as_deref(), Ok("1"));
    let phpactor = PathBuf::from(std::env::var_os("RUSTPHP_PHP_LSP_PHPACTOR").unwrap());
    assert!(phpactor.is_absolute() && phpactor.is_file());
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("project");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/php-lsp/project");
    for relative in ["src/index.php", "src/Model/User.php"] {
        let target = project.join(relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(relative), &target).unwrap();
    }
    let index_path = project.join("src/index.php");
    let user_path = project.join("src/Model/User.php");
    let mut settings = Settings::default();
    settings.trust_project(&project);
    let php = &mut settings.php_language_server;
    // This test exercises the server's diagnostics, not the native ones (the
    // IDE drops the server's PHP diagnostics while native inspections own them).
    php.native_inspections = false;
    php.engine = Engine::Phpactor;
    php.phpactor_path = phpactor.display().to_string();
    // A not-yet-existing index directory: the IDE creates it at start.
    let index_dir = directory.path().join("phpactor-index");
    php.initialization = json!({"indexer.index_path": index_dir.display().to_string()});
    let mut app = IdeApp::new(settings, Some(project.clone()));
    app.open_file(&index_path);
    let index = app.active.unwrap();
    let mut owned = Owned {
        app,
        context: egui::Context::default(),
        _directory: directory,
    };
    owned.until(90, "Phpactor ready with the document open", |app| {
        app.web_languages
            .servers
            .values()
            .any(|server| server.client.ready && server.open.contains_key(&index_path))
    });
    assert!(index_dir.is_dir(), "Phpactor's index directory was created");
    owned.until(90, "Phpactor diagnostic for the unknown function", |app| {
        app.tabs[index].state.diagnostics().iter().any(|row| {
            row.code.starts_with("php:") && row.message.contains("undefined_function_xyz")
        })
    });
    let source = owned.app.tabs[index].state.doc.text();
    let greet = source.find("greet(").unwrap() + 2;
    // References → Find Usages, across both files.
    owned.caret(greet);
    // Phpactor answers from the part of the workspace indexed so far: ask
    // again until its startup indexing covers both files.
    assert!(owned.app.web_references());
    owned.until(60, "usages of greet in both files", |app| {
        let found = app.usages.iter().any(|usage| usage.path == user_path)
            && app.usages.iter().any(|usage| usage.path == index_path);
        if !found
            && app.web_languages.waiting.is_empty()
            && app
                .web_languages
                .servers
                .values()
                .all(|server| server.pending.is_empty())
        {
            app.web_references();
        }
        found
    });
    // Hover → Quick Documentation.
    assert!(owned.app.web_hover());
    owned.until(30, "Quick Documentation for greet", |app| {
        app.quick_doc.as_ref().is_some_and(|doc| {
            format!(
                "{}{}",
                doc.signature,
                doc.docstring.as_deref().unwrap_or_default()
            )
            .contains("greet")
        })
    });
    // Go to Declaration opens the class file.
    owned.caret(greet);
    assert!(owned.app.web_navigation(TextSize::new(greet as u32)));
    owned.until(60, "definition in User.php", |app| {
        app.active
            .and_then(|active| app.tabs[active].state.path.clone())
            .is_some_and(|path| path == user_path)
    });
    owned.app.active = Some(index);
    owned.caret(greet);
    // Rename: a reviewed plan edits both files.
    owned.app.web_languages.rename = "welcome".into();
    assert!(owned.app.web_request(Kind::Rename));
    owned.until(60, "rename plan for both files", |app| {
        app.web_languages
            .plan
            .as_ref()
            .is_some_and(|plan| plan.changes.len() == 2)
    });
    owned.app.web_apply_plan();
    assert!(owned.app.tabs[index]
        .state
        .doc
        .text()
        .contains("$user->welcome('Hello')"));
    let renamed = owned
        .app
        .tabs
        .iter()
        .find(|tab| tab.state.path.as_ref() == Some(&user_path))
        .map(|tab| tab.state.doc.text())
        .unwrap_or_else(|| std::fs::read_to_string(&user_path).unwrap());
    assert!(renamed.contains("function welcome("), "{renamed}");
    // Save All (as on frame deactivation): Phpactor reflects other classes
    // from disk, so member completion sees the renamed method only then.
    assert!(owned.app.save_all());
    assert!(std::fs::read_to_string(&user_path)
        .unwrap()
        .contains("function welcome("));
    // Phpactor analyses only the most recently changed document (a newer
    // change elsewhere drops a pending analysis), so let the rename's edits of
    // both files reach the server before editing index.php again.
    owned.until(30, "rename edits synchronized", |app| {
        app.web_languages.servers.values().all(|server| {
            server.open.values().all(|open| {
                app.tabs.iter().any(|tab| {
                    tab.view.id == open.snapshot.view
                        && tab.state.doc.version() == open.snapshot.version
                })
            })
        })
    });
    // Alt+Enter with a selection: Phpactor's "Extract expression" runs as a
    // command whose workspace/applyEdit is reviewed, then applied.
    let end = owned.app.tabs[index].state.doc.len();
    owned.app.tabs[index].state.apply_text_edits(
        vec![(TextRange::empty(end), "echo strtoupper('Bob');\n".into())],
        "type",
    );
    let text = owned.app.tabs[index].state.doc.text();
    let start = text.rfind("'Bob'").unwrap();
    owned.app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::new(
            TextSize::new(start as u32),
            TextSize::new((start + 5) as u32),
        )]);
    owned.until(30, "edit synchronized", |app| {
        app.web_languages.servers.values().any(|server| {
            server
                .open
                .get(&index_path)
                .is_some_and(|open| open.snapshot.version == app.tabs[index].state.doc.version())
        })
    });
    assert!(owned.app.web_actions());
    owned.until(60, "extract code action", |app| {
        let found = app
            .intentions
            .as_ref()
            .is_some_and(|(fixes, _)| fixes.iter().any(|fix| fix.title == "Extract expression"));
        if !found && !app.web_languages.actions.is_empty() {
            let titles = app
                .web_languages
                .actions
                .iter()
                .map(|(_, _, action)| protocol::text(&action["title"]))
                .collect::<Vec<_>>();
            panic!("code actions without Extract expression: {titles:?}");
        }
        found
    });
    let choice = owned
        .app
        .intentions
        .as_ref()
        .unwrap()
        .0
        .iter()
        .position(|fix| fix.title == "Extract expression")
        .unwrap();
    owned.app.apply_intention(choice);
    owned.until(60, "extracted expression applied", |app| {
        if app.web_languages.plan.is_some() {
            app.web_apply_plan();
        }
        let text = app.tabs[index].state.doc.text();
        text.contains("= 'Bob';") && !text.contains("strtoupper('Bob')")
    });
    // Member completion (Phpactor's class-name search does not find the
    // fixture's classes without a Composer autoloader, so the `use`
    // auto-import path is covered by the Intelephense test).
    let end = owned.app.tabs[index].state.doc.len();
    owned.app.tabs[index]
        .state
        .apply_text_edits(vec![(TextRange::empty(end), "$user->wel".into())], "type");
    owned.caret(usize::from(owned.app.tabs[index].state.doc.len()));
    owned.until(60, "member completion", |app| {
        if app
            .web_languages
            .completion
            .as_ref()
            .is_some_and(|completion| {
                completion
                    .items
                    .iter()
                    .any(|item| item["label"] == "welcome")
            })
        {
            return true;
        }
        if app.web_languages.waiting.is_empty()
            && app
                .web_languages
                .servers
                .values()
                .all(|server| server.pending.is_empty())
        {
            app.web_completion(true);
        }
        false
    });
    let position = owned
        .app
        .web_languages
        .completion
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|item| item["label"] == "welcome")
        .unwrap();
    owned.app.completion.selected = position;
    assert!(owned.app.accept_web_completion());
    owned.until(30, "completion inserted", |app| {
        app.tabs[index].state.doc.text().contains("$user->welcome")
    });
}
