//! SQL in PHP against a real SQLite data source detected from a Laravel
//! `.env`: context-aware column completion, placeholders, resolve inspection,
//! "Run SQL from Injected String", plus JSON/XPath strings, `#[Language]`
//! call sites and persisted function + parameter injection rules.
use super::*;
use crate::editor::language_injections::Language as Injected;
use rustphp_highlight::HighlightTag;
use rustphp_settings::editor_pages::InjectionRule;

const CONTROLLER: &str = r#"<?php
use Illuminate\Support\Facades\DB;
$rows = DB::select('SELECT name FROM users WHERE ');
$one = DB::select('SELECT email FROM users WHERE id = ? AND name = :name');
$bad = DB::select('SELECT * FROM missing_table');
$all = DB::select('SELECT email FROM users ORDER BY id');
// language=JSON
$json = '{"a": [1, 2]}';
"#;

fn laravel_sqlite_project() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("artisan"), "<?php\n").unwrap();
    std::fs::write(
        root.path().join(".env"),
        "APP_NAME=x\nDB_CONNECTION=sqlite\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.path().join("database")).unwrap();
    std::fs::create_dir_all(root.path().join("app")).unwrap();
    let file = root.path().join("database/database.sqlite");
    let connection =
        rustphp_db::Connection::open(&rustphp_db::DataSource::sqlite("laravel", &file)).unwrap();
    connection
        .execute_script(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL);\
             INSERT INTO users (name, email) VALUES ('Ada', 'ada@example.test');\
             INSERT INTO users (name, email) VALUES ('Linus', 'linus@example.test');\
             CREATE TABLE posts (id INTEGER PRIMARY KEY, title TEXT, user_id INTEGER);",
        )
        .unwrap();
    drop(connection);
    std::fs::write(root.path().join("app/Users.php"), CONTROLLER).unwrap();
    root
}

fn wait_for(app: &mut IdeApp, what: &str, mut done: impl FnMut(&mut IdeApp) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        app.db_panel.poll_database();
        if done(app) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

fn caret_at(app: &mut IdeApp, offset: usize) {
    let i = app.active.unwrap();
    app.tabs[i]
        .state
        .set_carets(vec![crate::editor::Caret::at((offset as u32).into())]);
}

#[test]
fn laravel_sqlite_source_completes_columns_resolves_and_runs_injected_sql() {
    let root = laravel_sqlite_project();
    let path = root.path().join("app/Users.php");
    let mut settings = Settings::default();
    settings.completion.show_as_you_type = false;
    settings.trust_project(root.path());
    let mut app = IdeApp::new(settings, Some(root.path().to_path_buf()));
    app.open_file(&path);
    let i = app.active.unwrap();

    // Without an introspected source only keywords complete and nothing is
    // reported as unresolved.
    assert!(app.php_sql_diagnostics(i).is_empty());

    app.import_php_data_sources();
    assert!(app.bottom == Some(BottomTool::Database));
    app.db_panel.set_database_execution_allowed(true);
    app.db_panel.test_save_draft_and_connect().unwrap();
    // Connecting introspects without a manual Refresh.
    wait_for(&mut app, "introspection", |app| {
        !app.db_panel
            .sql_completion_items(None, "SELECT * FROM users", 0)
            .iter()
            .all(|c| c.kind == rustphp_db::injection::SqlCompletionKind::Keyword)
    });

    // `WHERE |` completes the columns of `users` first.
    let caret = CONTROLLER.find("WHERE '").unwrap() + "WHERE ".len();
    caret_at(&mut app, caret);
    assert!(app.open_database_completion(true));
    let items = &app.completion.items;
    let labels: Vec<&str> = items.iter().map(|c| c.insert.as_str()).collect();
    assert_eq!(&labels[..3], ["id", "name", "email"], "{labels:?}");
    assert_eq!(items[2].detail, "users.email TEXT");
    assert!(labels.contains(&"posts"));
    assert!(!labels.contains(&"title"), "columns of unreferenced tables");

    // Placeholders are highlighted as SQL variables; resolved tables and
    // placeholders are not reported, the missing table is.
    let spans = app.tabs[i].state.highlight_spans().to_vec();
    for placeholder in ["?", ":name"] {
        let at = CONTROLLER.find(&format!("= {placeholder}")).unwrap() + 2;
        assert!(
            spans.iter().any(|s| usize::from(s.range.start()) == at
                && usize::from(s.range.len()) == placeholder.len()
                && s.tag == HighlightTag::Variable),
            "{placeholder} is a highlighted SQL parameter: {spans:?}"
        );
    }
    let diagnostics = app.php_sql_diagnostics(i);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, "SqlResolveInspection");
    assert!(diagnostics[0].message.contains("missing_table"));

    // `// language=JSON` string is highlighted as JSON.
    let number = CONTROLLER.find("[1").unwrap() + 1;
    assert!(spans
        .iter()
        .any(|s| usize::from(s.range.start()) == number && s.tag == HighlightTag::Number));

    // Run query in console: the decoded string runs in the scoped session.
    caret_at(&mut app, CONTROLLER.find("ORDER BY").unwrap());
    app.run_database_sql();
    wait_for(&mut app, "query results", |app| {
        app.db_panel
            .test_result_text()
            .is_some_and(|text| text == "ada@example.test\nlinus@example.test")
    });
    // Placeholders prompt for values instead of failing.
    caret_at(&mut app, CONTROLLER.find("id = ?").unwrap());
    app.run_database_sql();
    assert!(app.db_panel.test_pending_parameters());
    app.db_panel.stop_all_database();
}

#[test]
fn php_function_rule_from_settings_persists_and_injects_the_parameter() {
    let source = "<?php\n$repo->native('irrelevant', 'SELECT 2');\n";
    let mut settings = Settings::default();
    settings
        .editor
        .preferences
        .injection_rules
        .push(InjectionRule {
            function: "Repo::native".into(),
            parameter: 1,
            ..super::editor_settings_workspace::php_function_injection_rule()
        });
    // The rule survives a settings save/load round trip.
    let json = serde_json::to_string(&settings).unwrap();
    let settings: Settings = serde_json::from_str(&json).unwrap();
    let rule = &settings.editor.preferences.injection_rules[0];
    assert_eq!(
        (
            rule.function.as_str(),
            rule.parameter,
            rule.file_masks.as_str()
        ),
        ("Repo::native", 1, "*.php")
    );
    let mut app = IdeApp::new(settings, None);
    let mut state = EditorState::from_text(source, Language::Php);
    state.path = Some("/project/repo.php".into());
    app.push_tab(state);
    app.sync_editor_preferences();
    caret_at(&mut app, source.find("SELECT").unwrap() + 2);
    let i = app.active.unwrap();
    assert_eq!(
        app.tabs[i].state.current_injection().unwrap().language,
        Injected::Sql
    );
    caret_at(&mut app, source.find("irrelevant").unwrap() + 2);
    assert!(app.tabs[i].state.current_injection().is_none());
    // Removing the rule removes the injection.
    app.settings.editor.preferences.injection_rules.clear();
    app.sync_editor_preferences();
    caret_at(&mut app, source.find("SELECT").unwrap() + 2);
    assert!(app.tabs[i].state.current_injection().is_none());
}

#[test]
fn xpath_json_and_language_attribute_call_sites_are_injected_in_the_editor() {
    let source = r#"<?php
use VENDOR_LANGUAGE;
function render(#[Language('JSON')] string $payload, string $plain) {}
class Finder { public function find(#[Language('XPath')] string $path) {} }
render('{"x": 1}', 'plain');
(new Finder())->find('//item[@id="7"]');
$nodes = $xpath->query('//book/title');
$data = json_decode('[true, null]');
"#
    .replace(
        "VENDOR_LANGUAGE",
        &crate::stub_names::attribute("Language"),
    );
    let source = source.as_str();
    let mut app = IdeApp::new(Settings::default(), None);
    let mut state = EditorState::from_text(source, Language::Php);
    state.path = Some("/project/x.php".into());
    app.push_tab(state);
    let i = app.active.unwrap();
    for (needle, language) in [
        ("{\"x\"", Some(Injected::Json)),
        ("plain'", None),
        ("//item", Some(Injected::XPath)),
        ("//book", Some(Injected::XPath)),
        ("[true", Some(Injected::Json)),
    ] {
        caret_at(&mut app, source.find(needle).unwrap() + 2);
        assert_eq!(
            app.tabs[i].state.current_injection().map(|i| i.language),
            language,
            "{needle}"
        );
    }
}
