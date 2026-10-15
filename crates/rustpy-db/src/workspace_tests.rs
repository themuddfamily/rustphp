use super::*;
use crate::workspace::*;
#[test]
fn named_odbc_providers_escape_connection_attributes_and_reject_persisted_secrets() {
    for dialect in Dialect::ALL
        .iter()
        .copied()
        .filter(|d| *d != Dialect::Sqlite)
    {
        let source = Source {
            dialect,
            driver: "installed } driver".into(),
            host: "db.example".into(),
            database: "warehouse".into(),
            ..Default::default()
        };
        let connection = source.connection_string("secret};UID=intruder").unwrap();
        assert!(connection.contains("Driver={installed }} driver};"));
        assert!(connection.contains("PWD={secret}};UID=intruder};"));
        assert!(!serde_json::to_string(&source).unwrap().contains("secret"));
    }
    let mut source = Source {
        driver: "driver".into(),
        ..Default::default()
    };
    source
        .options
        .insert("AccessToken".into(), "never persist".into());
    assert!(source.connection_string("").is_err());
}
#[test]
fn parameters_respect_literals_comments_dollar_quotes_casts_unicode_and_literal_only_values() {
    let mut params = std::collections::BTreeMap::new();
    params.insert("name".into(), "'O''Reilly'".into());
    let source = "SELECT :name, ':name', $$:name$$, [id:name], value::text -- π :name\n/* :name */";
    let output = crate::injection::bind_user_parameters(source, ":", &params).unwrap();
    assert!(output.starts_with("SELECT 'O''Reilly', ':name', $$:name$$, [id:name], value::text"));
    assert!(output.contains("-- π :name"));
    params.insert("name".into(), "1; DROP TABLE users".into());
    assert!(crate::injection::bind_user_parameters(source, ":", &params).is_err());
}
#[test]
fn composite_key_mutations_preserve_null_and_escape_mysql_backslashes() {
    let change = Change::Update {
        table: "app.people".into(),
        key: vec![("tenant".into(), Value::Int(7)), ("id".into(), Value::Null)],
        column: "name".into(),
        value: Value::Text("slash\\' ; DELETE FROM people".into()),
    };
    let sql = change.sql(Dialect::Mysql).unwrap();
    assert!(sql.contains("CONVERT(X'"));
    assert!(sql.contains("`tenant` = 7 AND `id` IS NULL"));
    assert!(!sql.contains("DELETE FROM people"));
    assert!(Change::Delete {
        table: "people".into(),
        key: vec![]
    }
    .sql(Dialect::Sqlite)
    .is_err());
}
#[test]
fn mapped_csv_and_exports_keep_multiline_quotes_and_html_safe() {
    let changes = crate::schema::import_delimited(
        "name,note\nAda,\"one\ntwo\"\n",
        b',',
        "people",
        &[(1, "note".into()), (0, "name".into())],
        true,
    )
    .unwrap();
    assert_eq!(changes.len(), 1);
    assert!(changes[0]
        .sql(Dialect::Sqlite)
        .unwrap()
        .contains("'one\ntwo'"));
    let result = QueryResult {
        columns: vec!["<name>".into()],
        rows: vec![vec![Value::Text("<script>".into())]],
        ..Default::default()
    };
    assert!(
        workspace::export(&result, "HTML", "people", Dialect::Sqlite)
            .unwrap()
            .contains("&lt;script&gt;")
    );
    assert!(
        workspace::export(&result, "JSON", "people", Dialect::Sqlite)
            .unwrap()
            .contains("<name>")
    );
}
#[test]
fn file_scopes_choose_the_longest_source_and_provider_paging_is_real() {
    let workspace = Workspace {
        settings: Settings {
            scopes: vec![
                Scope {
                    path: "/project".into(),
                    source: 1,
                    dialect: Dialect::Postgres,
                },
                Scope {
                    path: "/project/migrations".into(),
                    source: 2,
                    dialect: Dialect::Sqlite,
                },
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        workspace
            .scope(std::path::Path::new("/project/migrations/one.sql"))
            .unwrap()
            .source,
        2
    );
    assert!(Dialect::SqlServer
        .page("dbo.people", "id>5", "", 100, 50)
        .contains("OFFSET 100 ROWS FETCH NEXT 50 ROWS ONLY"));
    assert!(Dialect::Mysql
        .page("people", "", "id DESC", 0, 20)
        .contains("LIMIT 20 OFFSET 0"));
}
#[test]
fn url_import_decodes_session_secret_without_persisting_it() {
    let (source, secret) = crate::injection::source_from_url(
        "postgresql://alice:p%40ss@db.example:5432/warehouse?driver=PostgreSQL",
        4,
    )
    .unwrap();
    assert_eq!(secret, "p@ss");
    assert_eq!(source.id, 4);
    assert!(!serde_json::to_string(&source).unwrap().contains("p@ss"));
    assert_eq!(source.dialect, Dialect::Postgres);
}
#[test]
fn provider_script_split_preserves_dollar_bodies_triggers_and_nested_comments() {
    let pg="CREATE FUNCTION sample() RETURNS void AS $$ BEGIN PERFORM 1; PERFORM 2; END; $$ LANGUAGE plpgsql; SELECT 3;";
    assert_eq!(crate::split_statements(pg).len(), 2);
    let trigger="CREATE TRIGGER sample AFTER INSERT ON source BEGIN INSERT INTO audit VALUES (';'); UPDATE count SET n=n+1; END; SELECT 1;";
    assert_eq!(crate::split_statements(trigger).len(), 2);
    assert_eq!(
        crate::split_statements("/* outer /* inner ; */ ; */ SELECT 1;SELECT 2").len(),
        2
    );
}
#[test]
fn schema_comparison_reports_changed_types_and_safe_designer_guards() {
    let before =
        crate::schema::parse_ddl("CREATE TABLE sample(id INTEGER PRIMARY KEY, label TEXT);");
    let mut after = before.clone();
    after[0].columns[1].data_type = "VARCHAR(100)".into();
    let sql = workspace::schema_diff(&before, &after, Dialect::Postgres);
    assert!(sql.contains("ALTER COLUMN \"label\" TYPE VARCHAR(100)"));
    let mut constrained = before[0].clone();
    constrained.ddl = "CREATE TABLE sample(id INTEGER PRIMARY KEY, label TEXT UNIQUE)".into();
    let design = crate::schema::TableDesign {
        name: "sample".into(),
        columns: constrained.columns.clone(),
        ..Default::default()
    };
    assert!(crate::schema::sqlite_rebuild_preview(&constrained, &design).is_err());
}
